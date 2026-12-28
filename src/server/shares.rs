//! Sharing folders. A folder lies in the tree of every participant, and the server carries changes between the
//! trees right after each one, under a single lock. So the participants always see the same thing, and the trash,
//! versions and all programs work as with ordinary folders. The content of files is on the server once. Single
//! files and folders that may not be downloaded are handled by the panel (`Link`).
use super::*;
use crate::accounts::{may, Member};
use crate::meta::{within, Rules, Zone};

pub(super) const LOCAL: &str = "sharing";

/// A change that removes the shared folder itself from the tree: that is a rename, a move or giving it up, not an
/// order to delete the files for everybody.
struct Leaving {
    share: i64,
    user: i64,
    to: Option<String>,
}

fn overlap(a: &str, b: &str) -> bool {
    within(a, b) || within(b, a)
}

/// Where did the folder `root` go? It must appear in the same commit and contain the same files.
fn moved_to(meta: &Meta, root: &str, ops: &[Op]) -> Result<Option<String>> {
    let made: HashSet<&str> = ops.iter().filter(|o| matches!(&o.content, Some(c) if c.kind == Kind::Dir)).map(|o| o.path.as_str()).collect();
    let fresh = |p: &str| anyhow::Ok(made.contains(p) && !within(p, root) && meta.content(p, None)?.is_none());
    let mut files = HashMap::new();
    for o in ops.iter().filter(|o| o.content.is_none() && o.path != root && within(&o.path, root)) {
        if let Some(c) = meta.content(&o.path, None)?.filter(|c| c.kind == Kind::File) {
            files.insert(&o.path[root.len() + 1..], c);
        }
    }
    if files.is_empty() {
        // An empty folder: we recognize it only when exactly one new folder was created.
        let mut tops = made.iter().filter(|p| !p.rsplit_once('/').is_some_and(|(d, _)| made.contains(d)));
        return Ok(match (tops.next(), tops.next()) {
            (Some(p), None) if fresh(p)? => Some(p.to_string()),
            _ => None,
        });
    }
    for o in ops {
        let Some(c) = o.content.as_ref().filter(|c| c.kind == Kind::File) else { continue };
        for (i, _) in o.path.match_indices('/') {
            if files.get(&o.path[i + 1..]).is_some_and(|f| f.same(c.kind, &c.chunks)) && fresh(&o.path[..i])? {
                return Ok(Some(o.path[..i].into()));
            }
        }
    }
    Ok(None)
}

impl Shared {
    /// Loads the shares and finishes what a stop of the server interrupted.
    pub(super) fn open_shares(&self) -> Result<()> {
        let mut g = self.shares.write().unwrap();
        *g = self.accounts.members()?;
        let all = g.clone();
        for m in &all {
            self.space(&m.space)?;
        }
        self.tell_spaces(&g)?;
        for m in all.iter().filter(|m| m.owner) {
            if !self.space(&m.space)?.meta.is_dir(&m.path)? {
                self.end(&mut g, m.share)?;
            }
        }
        for m in all.iter().filter(|m| !m.owner) {
            if !g.iter().any(|x| x.share == m.share && x.user == m.user) {
                continue;
            }
            if m.seen == 0 {
                self.fill(&mut g, m.share, m.user, LOCAL)?;
            } else if !self.space(&m.space)?.meta.is_dir(&m.path)? {
                self.leave(&mut g, m.share, m.user)?;
            }
        }
        self.settle(&mut g, LOCAL)
    }

    /// Tells the account databases which folders take up somebody else's space.
    fn tell_spaces(&self, g: &[Member]) -> Result<()> {
        for m in g {
            self.tell(g, &m.space)?;
        }
        Ok(())
    }

    fn tell(&self, g: &[Member], space: &str) -> Result<()> {
        let guest = g.iter().filter(|m| m.space == space && !m.owner).map(|m| m.path.clone()).collect();
        self.space(space)?.meta.set_guest(guest);
        Ok(())
    }

    /// Where these changes move files from links. It must be checked before they happen.
    fn moving_links(&self, space: &Space, ops: &[Op]) -> Result<Vec<(i64, Vec<String>)>> {
        let gone: HashSet<&str> = ops.iter().filter(|o| o.content.is_none()).map(|o| o.path.as_str()).collect();
        let mut out = Vec::new();
        if gone.is_empty() {
            return Ok(out);
        }
        for l in self.accounts.links_in(&space.name)? {
            let mut paths = l.paths.clone();
            for p in paths.iter_mut().filter(|p| gone.contains(p.as_str())) {
                let to = match space.meta.content(p, None)? {
                    Some(c) if c.kind == Kind::Dir => moved_to(&space.meta, p, ops)?,
                    Some(c) if c.size > 0 => ops.iter().find(|o| o.content.as_ref().is_some_and(|n| n.same(c.kind, &c.chunks))).map(|o| o.path.clone()),
                    _ => None,
                };
                if let Some(to) = to {
                    *p = to;
                }
            }
            if paths != l.paths {
                out.push((l.id, paths));
            }
        }
        Ok(out)
    }

    fn move_links(&self, space: &Space, links: Vec<(i64, Vec<String>)>) -> Result<()> {
        for (id, paths) in links {
            if paths.iter().map(|p| space.meta.content(p, None)).collect::<Result<Vec<_>>>()?.iter().any(|c| c.is_some()) {
                self.accounts.move_link(id, &paths)?;
            }
        }
        Ok(())
    }

    /// Accepts the changes of an account.
    pub(super) fn apply(&self, space: &Space, m: &Mount, device: &str, ops: &[Op], room: Option<u64>) -> Result<Committed> {
        let links = self.moving_links(space, ops)?;
        let r = self.apply_all(space, m, device, ops, room)?;
        self.move_links(space, links)?;
        Ok(r)
    }

    /// Without shared folders it waits for nobody.
    fn apply_all(&self, space: &Space, m: &Mount, device: &str, ops: &[Op], room: Option<u64>) -> Result<Committed> {
        {
            let g = self.shares.read().unwrap();
            if !g.iter().any(|x| x.space == space.name) {
                return space.meta.commit_within(m, device, ops, Rules { room, ..Default::default() });
            }
        }
        let mut g = self.shares.write().unwrap();
        // Arrears after an error, e.g. a full disk: unless they are made up, the trees could drift apart.
        self.settle(&mut g, LOCAL)?;
        let mine: Vec<Member> = g.iter().filter(|x| x.space == space.name).cloned().collect();
        let mut leaving = Vec::new();
        let mut zones = Vec::new();
        for x in &mine {
            let gone = ops.iter().any(|o| o.path == x.path && !matches!(&o.content, Some(c) if c.kind == Kind::Dir));
            let to = if gone { moved_to(&space.meta, &x.path, ops)? } else { None };
            // A folder moved into another shared one becomes an ordinary folder there.
            let to = to.filter(|t| !mine.iter().any(|y| y.path != x.path && (!x.owner || !y.owner) && overlap(t, &y.path)));
            if !x.owner {
                let hub = g.iter().find(|h| h.share == x.share && h.owner).context("share without an owner")?;
                zones.push(Zone {
                    paths: std::iter::once(x.path.clone()).chain(to.clone()).collect(),
                    edit: x.perms & may::EDIT != 0 || gone,
                    add: x.perms & may::UPLOAD != 0,
                    room: self.room_of(hub)?,
                });
            }
            if gone {
                leaving.push(Leaving { share: x.share, user: x.user, to });
            }
        }
        let r = space.meta.commit_within(m, device, ops, Rules { room, zones, force: false })?;
        let who = mine.first().map(|x| x.user).and_then(|id| self.accounts.get(id).ok()?).map_or(String::new(), |u| format!(" · {}", u.name));
        let label = format!("{device}{who}");
        for l in leaving {
            self.after_leaving(&mut g, space, l, &label)?;
        }
        self.settle(&mut g, &label)?;
        Ok(r)
    }

    /// How much space the folder's owner has left.
    fn room_of(&self, hub: &Member) -> Result<Option<u64>> {
        let limit = self.accounts.get(hub.user)?.and_then(|u| u.limit());
        limit.map(|l| Ok(l.saturating_sub(self.space(&hub.space)?.meta.used()?))).transpose()
    }

    fn after_leaving(&self, g: &mut Vec<Member>, space: &Space, l: Leaving, label: &str) -> Result<()> {
        let Some(i) = g.iter().position(|x| x.share == l.share && x.user == l.user) else { return Ok(()) };
        let x = g[i].clone();
        if space.meta.is_dir(&x.path)? {
            // The folder stayed, because somebody has just added something in it. The other deletions were a part
            // of the same failed giving up, so we give the files back.
            return if x.owner { Ok(()) } else { self.fill(g, x.share, x.user, label) };
        }
        match l.to {
            Some(to) if space.meta.is_dir(&to)? => {
                g[i].path = to;
                self.accounts.save_member(&g[i])?;
                self.tell(g, &x.space)?;
                if !x.owner {
                    // Under the old name somebody else's files would stay in the trash; the owner has them in
                    // theirs.
                    space.meta.forget(&x.path, false)?;
                }
                if x.perms & may::EDIT != 0 {
                    self.spread(g, i, None, label)
                } else {
                    self.fill(g, x.share, x.user, label)
                }
            }
            _ if x.owner => self.end(g, x.share),
            _ => self.leave(g, x.share, x.user),
        }
    }

    /// Spreads changes until all copies are the same. A folder shared inside another shared one belongs to both,
    /// hence the loop.
    fn settle(&self, g: &mut [Member], label: &str) -> Result<()> {
        loop {
            let mut next = None;
            for (i, m) in g.iter().enumerate() {
                if self.space(&m.space)?.meta.last(&m.path)? > m.seen {
                    next = Some(i);
                    break;
                }
            }
            let Some(i) = next else { return Ok(()) };
            self.spread(g, i, Some(g[i].seen), label)?;
        }
    }

    /// Carries the changes of one participant to the others; without `since` it compares whole folders.
    fn spread(&self, g: &mut [Member], i: usize, since: Option<u64>, label: &str) -> Result<()> {
        let from = g[i].clone();
        let upto = self.space(&from.space)?.meta.last(&from.path)?;
        for j in 0..g.len() {
            if g[j].share == from.share && j != i {
                self.mirror(&from, &g[j], since, label)?;
                self.saw(&mut g[j])?;
            }
        }
        g[i].seen = upto.max(1);
        self.accounts.save_member(&g[i])
    }

    fn saw(&self, m: &mut Member) -> Result<()> {
        m.seen = self.space(&m.space)?.meta.last(&m.path)?.max(1); // zero means: not filled yet
        self.accounts.save_member(m)
    }

    /// Brings the folder of one participant to the state of the owner's.
    fn fill(&self, g: &mut [Member], share: i64, user: i64, label: &str) -> Result<()> {
        let hub = g.iter().find(|x| x.share == share && x.owner).context("share without an owner")?.clone();
        let Some(m) = g.iter_mut().find(|x| x.share == share && x.user == user) else { return Ok(()) };
        self.space(&m.space)?.meta.make_dir(&m.path, label)?;
        self.mirror(&hub, m, None, label)?;
        self.saw(m)
    }

    fn mirror(&self, from: &Member, to: &Member, since: Option<u64>, label: &str) -> Result<()> {
        let (a, b) = (self.space(&from.space)?, self.space(&to.space)?);
        let changes: Vec<(String, Option<Content>)> = match since {
            Some(since) => a.meta.changed(&from.path, since)?,
            None => {
                let (new, old) = (a.meta.tree(&from.path)?, b.meta.tree(&to.path)?);
                let gone = old.keys().rev().filter(|p| !new.contains_key(*p)).map(|p| (p.clone(), None)).collect::<Vec<_>>();
                let differs = |p: &String, c: &Content| !old.get(p).is_some_and(|o| o.same(c.kind, &c.chunks));
                gone.into_iter().chain(new.into_iter().filter(|(p, c)| differs(p, c)).map(|(p, c)| (p, Some(c)))).collect()
            }
        };
        if changes.is_empty() {
            return Ok(());
        }
        let hashes = || changes.iter().filter_map(|c| c.1.as_ref()).flat_map(|c| &c.chunks).map(|c| c.hash);
        self.store.touch(&hashes().collect::<Vec<_>>());
        // Before the write: the receiver's device may ask for the chunks immediately.
        if let Some(k) = b.known.lock().unwrap().as_mut() {
            k.extend(hashes());
        }
        let ops: Vec<Op> = changes.into_iter().map(|(p, content)| Op { path: format!("{}/{p}", to.path), base: 0, content }).collect();
        let links = self.moving_links(&b, &ops)?;
        let r = b.meta.commit_within(&Mount::default(), label, &ops, Rules { force: true, ..Default::default() })?;
        if r.results.contains(&OpResult::Conflict) {
            if since.is_some() {
                return self.mirror(from, to, None, label);
            }
            eprintln!("the shared folder \"{}\" differs for one of the participants", from.path);
        }
        self.move_links(&b, links)
    }

    /// Disconnects a participant. Their copy disappears together with its history, because these are the owner's
    /// files.
    fn leave(&self, g: &mut Vec<Member>, share: i64, user: i64) -> Result<()> {
        let Some(m) = g.iter().find(|x| x.share == share && x.user == user && !x.owner).cloned() else { return Ok(()) };
        let hub = g.iter().find(|x| x.share == share && x.owner).cloned();
        let s = self.space(&m.space)?;
        let ops = s.meta.delete_ops(&m.path)?;
        if !ops.is_empty() {
            s.meta.commit_within(&Mount::default(), LOCAL, &ops, Rules { force: true, ..Default::default() })?;
        }
        s.meta.forget(&m.path, true)?;
        self.accounts.remove_member(share, user)?;
        // Links to files that are now somebody else's must not come alive when another folder of this name appears
        // here.
        for l in self.accounts.links_of(user)?.iter().filter(|l| l.owner == user && l.paths.iter().any(|p| within(p, &m.path))) {
            self.accounts.remove_link(l.id)?;
        }
        g.retain(|x| !(x.share == share && x.user == user));
        self.tell(g, &m.space)?;
        if let Some(h) = hub {
            self.trim(g, &h, user, 0)?;
        }
        // The last receiver gave up: the folder is ordinary again.
        if !g.iter().any(|x| x.share == share && !x.owner) {
            self.accounts.remove_share(share)?;
            g.retain(|x| x.share != share);
        }
        Ok(())
    }

    /// Somebody has fewer rights now: people they shared further with cannot have more than they do.
    fn trim(&self, g: &mut Vec<Member>, hub: &Member, maker: i64, perms: i64) -> Result<()> {
        let inside: HashSet<i64> = g.iter().filter(|h| h.owner && h.user == hub.user && within(&h.path, &hub.path)).map(|h| h.share).collect();
        for x in g.clone().iter().filter(|x| !x.owner && x.maker == maker && inside.contains(&x.share)) {
            if perms & may::SHARE == 0 {
                self.leave(g, x.share, x.user)?;
            } else if x.perms & !perms != 0 {
                let Some(y) = g.iter_mut().find(|y| y.share == x.share && y.user == x.user) else { continue };
                y.perms &= perms;
                self.accounts.save_member(y)?;
                self.trim(g, hub, x.user, x.perms & perms)?;
            }
        }
        Ok(())
    }

    fn end(&self, g: &mut Vec<Member>, share: i64) -> Result<()> {
        let guests: Vec<i64> = g.iter().filter(|x| x.share == share && !x.owner).map(|x| x.user).collect();
        for u in guests {
            self.leave(g, share, u)?;
        }
        self.accounts.remove_share(share)?;
        g.retain(|x| x.share != share);
        Ok(())
    }

    fn announce(&self) {
        let _g = self.news.lock().unwrap();
        self.changed.notify_all();
    }

    /// What may this account do in this place of its tree? With its own files, everything.
    pub(super) fn rights(&self, user: i64, path: &str) -> i64 {
        let g = self.shares.read().unwrap();
        g.iter().filter(|m| m.user == user && !m.owner && within(path, &m.path)).fold(may::ALL, |a, m| a & m.perms)
    }

    /// Shares a folder or changes the rights of a person who already has it. `by` is the owner or a person the
    /// owner allowed to share further.
    pub(super) fn share(&self, by: &User, path: &str, guest: &User, perms: i64) -> Result<()> {
        let mut g = self.shares.write().unwrap();
        let (mut owner, mut path) = (by.clone(), path.to_string());
        if let Some(x) = g.iter().find(|x| x.user == by.id && !x.owner && within(&path, &x.path)) {
            if x.perms & may::SHARE == 0 {
                bail!("the owner of this folder did not allow sharing it further");
            }
            if perms & !x.perms != 0 {
                bail!("you cannot give more rights than you have");
            }
            let hub = g.iter().find(|h| h.share == x.share && h.owner).context("share without an owner")?;
            path = format!("{}{}", hub.path, &path[x.path.len()..]);
            owner = self.accounts.get(hub.user)?.context("the owner is no longer there")?;
        }
        let (owner, path) = (&owner, path.as_str());
        if by.id == guest.id {
            bail!("this is your own address");
        }
        if owner.id == guest.id {
            bail!("this person owns this folder");
        }
        let space = self.space(&owner.space)?;
        if !space.meta.is_dir(path)? {
            bail!("the folder \"{path}\" is no longer there");
        }
        if g.iter().any(|x| x.user == owner.id && !x.owner && overlap(&x.path, path)) {
            bail!("this folder contains files shared by somebody else; only their owner can share them");
        }
        let share = match g.iter().find(|x| x.user == owner.id && x.owner && x.path == path) {
            Some(x) => x.share,
            None => g.iter().map(|x| x.share).max().unwrap_or(0) + 1,
        };
        if let Some(x) = g.iter_mut().find(|x| x.share == share && x.user == guest.id) {
            if by.id != owner.id && x.maker != by.id {
                bail!("this person already has this folder");
            }
            x.perms = perms;
            self.accounts.save_member(x)?;
            let hub = g.iter().find(|h| h.share == share && h.owner).context("share without an owner")?.clone();
            return self.trim(&mut g, &hub, guest.id, perms);
        }
        if !g.iter().any(|x| x.share == share) {
            let hub = Member { share, user: owner.id, space: owner.space.clone(), path: path.into(), owner: true, perms: may::ALL, maker: owner.id, seen: space.meta.last(path)?.max(1) };
            self.accounts.save_member(&hub)?;
            g.push(hub);
        }
        let to = self.space(&guest.space)?;
        let taken: HashSet<String> = to.meta.list("")?.unwrap_or_default().into_iter().map(|x| x.0.to_lowercase()).collect();
        let base = path.rsplit('/').next().unwrap();
        let from = crate::meta::folder_name(&format!("{base} ({})", owner.name));
        let names = [base.to_string(), from.clone()].into_iter().chain((2..).map(|i| format!("{from} {i}")));
        let name = names.into_iter().find(|n| !taken.contains(&n.to_lowercase())).unwrap();
        let m = Member { share, user: guest.id, space: guest.space.clone(), path: name, owner: false, perms, maker: by.id, seen: 0 };
        self.accounts.save_member(&m)?;
        g.push(m);
        self.tell(&g, &guest.space)?;
        self.fill(&mut g, share, guest.id, &owner.name)?;
        self.announce();
        Ok(())
    }

    /// Ends sharing with one person: done by the owner or by that person.
    pub(super) fn unshare(&self, by: &User, share: i64, guest: i64) -> Result<()> {
        let mut g = self.shares.write().unwrap();
        if by.id != guest && !g.iter().any(|x| x.share == share && (x.owner && x.user == by.id || x.user == guest && x.maker == by.id)) {
            bail!("you do not share this folder");
        }
        self.settle(&mut g, LOCAL)?;
        self.leave(&mut g, share, guest)?;
        self.announce();
        Ok(())
    }

    /// Before an account is deleted.
    pub(super) fn drop_shares(&self, user: i64) -> Result<()> {
        let mut g = self.shares.write().unwrap();
        for m in g.clone().iter().filter(|m| m.user == user) {
            if m.owner { self.end(&mut g, m.share)? } else { self.leave(&mut g, m.share, user)? }
        }
        self.announce();
        Ok(())
    }

    /// Shared folders visible from `m`: the path, the right to write and the owner's free space.
    pub(super) fn rooms(&self, space: &Space, m: &Mount) -> Result<Vec<(String, bool, Option<u64>)>> {
        let g = self.shares.read().unwrap();
        let mut out = Vec::new();
        for x in g.iter().filter(|x| x.space == space.name && !x.owner && overlap(&x.path, &m.path)) {
            let hub = g.iter().find(|h| h.share == x.share && h.owner).context("share without an owner")?;
            let path = if within(&m.path, &x.path) { String::new() } else { m.relative(&x.path) };
            out.push((path, x.perms & may::UPLOAD != 0, self.room_of(hub)?));
        }
        Ok(out)
    }
}
