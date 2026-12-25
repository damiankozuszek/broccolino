//! Udostępnianie folderów. Folder leży w drzewie każdego uczestnika, a serwer przenosi zmiany
//! między drzewami od razu po każdej z nich, pod jedną blokadą. Uczestnicy widzą więc zawsze to
//! samo, a kosz, wersje i wszystkie programy działają jak przy zwykłych folderach. Treść plików
//! leży na serwerze raz.
use super::*;
use crate::accounts::Member;
use crate::meta::{within, Rules, Zone};

pub(super) const LOCAL: &str = "udostępnianie";

/// Zmiana, która usuwa z drzewa sam udostępniony folder: to zmiana jego nazwy, przeniesienie
/// albo rezygnacja, a nie polecenie skasowania plików wszystkim.
struct Leaving {
    share: i64,
    user: i64,
    to: Option<String>,
}

fn overlap(a: &str, b: &str) -> bool {
    within(a, b) || within(b, a)
}

/// Dokąd trafił folder `root`? Musi powstać w tym samym commicie i zawierać te same pliki.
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
        // Pusty folder: rozpoznajemy go tylko wtedy, gdy powstał dokładnie jeden nowy.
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
    /// Wczytuje udostępnienia i kończy to, co przerwało zatrzymanie serwera.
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

    /// Przekazuje bazom kont, które foldery zajmują miejsce u kogoś innego.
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

    /// Przyjmuje zmiany konta. Bez udostępnionych folderów nie czeka na nikogo.
    pub(super) fn apply(&self, space: &Space, m: &Mount, device: &str, ops: &[Op], room: Option<u64>) -> Result<Committed> {
        {
            let g = self.shares.read().unwrap();
            if !g.iter().any(|x| x.space == space.name) {
                return space.meta.commit_within(m, device, ops, Rules { room, ..Default::default() });
            }
        }
        let mut g = self.shares.write().unwrap();
        // Zaległości po błędzie, np. pełnym dysku: bez ich nadrobienia drzewa mogłyby się rozejść.
        self.settle(&mut g, LOCAL)?;
        let mine: Vec<Member> = g.iter().filter(|x| x.space == space.name).cloned().collect();
        let mut leaving = Vec::new();
        let mut zones = Vec::new();
        for x in &mine {
            let gone = ops.iter().any(|o| o.path == x.path && !matches!(&o.content, Some(c) if c.kind == Kind::Dir));
            let to = if gone { moved_to(&space.meta, &x.path, ops)? } else { None };
            // Folder przeniesiony do innego udostępnionego staje się tam zwykłym folderem.
            let to = to.filter(|t| !mine.iter().any(|y| y.path != x.path && (!x.owner || !y.owner) && overlap(t, &y.path)));
            if !x.owner {
                let hub = g.iter().find(|h| h.share == x.share && h.owner).context("udostępnienie bez właściciela")?;
                zones.push(Zone {
                    paths: std::iter::once(x.path.clone()).chain(to.clone()).collect(),
                    write: x.write || gone,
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

    /// Ile miejsca zostało właścicielowi folderu.
    fn room_of(&self, hub: &Member) -> Result<Option<u64>> {
        let limit = self.accounts.get(hub.user)?.and_then(|u| u.limit());
        limit.map(|l| Ok(l.saturating_sub(self.space(&hub.space)?.meta.used()?))).transpose()
    }

    fn after_leaving(&self, g: &mut Vec<Member>, space: &Space, l: Leaving, label: &str) -> Result<()> {
        let Some(i) = g.iter().position(|x| x.share == l.share && x.user == l.user) else { return Ok(()) };
        let x = g[i].clone();
        if space.meta.is_dir(&x.path)? {
            // Folder został, bo ktoś właśnie coś w nim dodał. Reszta usunięć była częścią tej
            // samej, nieudanej rezygnacji, więc oddajemy pliki.
            return if x.owner { Ok(()) } else { self.fill(g, x.share, x.user, label) };
        }
        match l.to {
            Some(to) if space.meta.is_dir(&to)? => {
                g[i].path = to;
                self.accounts.save_member(&g[i])?;
                self.tell(g, &x.space)?;
                if !x.owner {
                    // Pod starą nazwą zostałyby w koszu cudze pliki; właściciel ma je w swoim.
                    space.meta.forget(&x.path, false)?;
                }
                if x.owner || x.write {
                    self.spread(g, i, None, label)
                } else {
                    self.fill(g, x.share, x.user, label)
                }
            }
            _ if x.owner => self.end(g, x.share),
            _ => self.leave(g, x.share, x.user),
        }
    }

    /// Roznosi zmiany, dopóki wszystkie kopie nie są takie same. Folder udostępniony wewnątrz
    /// innego udostępnionego należy do obu, stąd pętla.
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

    /// Przenosi zmiany jednego uczestnika do pozostałych; bez `since` porównuje całe foldery.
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
        m.seen = self.space(&m.space)?.meta.last(&m.path)?.max(1); // zero oznacza: jeszcze niewypełniony
        self.accounts.save_member(m)
    }

    /// Doprowadza folder jednego uczestnika do stanu u właściciela.
    fn fill(&self, g: &mut [Member], share: i64, user: i64, label: &str) -> Result<()> {
        let hub = g.iter().find(|x| x.share == share && x.owner).context("udostępnienie bez właściciela")?.clone();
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
        // Przed zapisem: urządzenie odbiorcy może zapytać o bloki natychmiast.
        if let Some(k) = b.known.lock().unwrap().as_mut() {
            k.extend(hashes());
        }
        let ops: Vec<Op> = changes.into_iter().map(|(p, content)| Op { path: format!("{}/{p}", to.path), base: 0, content }).collect();
        let r = b.meta.commit_within(&Mount::default(), label, &ops, Rules { force: true, ..Default::default() })?;
        if r.results.contains(&OpResult::Conflict) {
            if since.is_some() {
                return self.mirror(from, to, None, label);
            }
            eprintln!("udostępniony folder „{}” różni się u jednego z uczestników", from.path);
        }
        Ok(())
    }

    /// Odłącza uczestnika. Jego kopia znika razem z historią, bo to pliki właściciela.
    fn leave(&self, g: &mut Vec<Member>, share: i64, user: i64) -> Result<()> {
        let Some(m) = g.iter().find(|x| x.share == share && x.user == user && !x.owner).cloned() else { return Ok(()) };
        let s = self.space(&m.space)?;
        let ops = s.meta.delete_ops(&m.path)?;
        if !ops.is_empty() {
            s.meta.commit_within(&Mount::default(), LOCAL, &ops, Rules { force: true, ..Default::default() })?;
        }
        s.meta.forget(&m.path, true)?;
        self.accounts.remove_member(share, user)?;
        g.retain(|x| !(x.share == share && x.user == user));
        self.tell(g, &m.space)?;
        // Ostatni odbiorca zrezygnował: folder jest znowu zwykły.
        if !g.iter().any(|x| x.share == share && !x.owner) {
            self.accounts.remove_share(share)?;
            g.retain(|x| x.share != share);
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

    /// Udostępnia folder albo zmienia uprawnienia osoby, która już go ma.
    pub(super) fn share(&self, owner: &User, path: &str, guest: &User, write: bool) -> Result<()> {
        let mut g = self.shares.write().unwrap();
        let space = self.space(&owner.space)?;
        if !space.meta.is_dir(path)? {
            bail!("nie ma już folderu „{path}”");
        }
        if owner.id == guest.id {
            bail!("to Twój własny adres");
        }
        if g.iter().any(|x| x.user == owner.id && !x.owner && overlap(&x.path, path)) {
            bail!("ten folder zawiera pliki udostępnione przez kogoś innego; udostępnić może je tylko ich właściciel");
        }
        let share = match g.iter().find(|x| x.user == owner.id && x.owner && x.path == path) {
            Some(x) => x.share,
            None => g.iter().map(|x| x.share).max().unwrap_or(0) + 1,
        };
        if let Some(x) = g.iter_mut().find(|x| x.share == share && x.user == guest.id) {
            x.write = write;
            return self.accounts.save_member(x);
        }
        if !g.iter().any(|x| x.share == share) {
            let hub = Member { share, user: owner.id, space: owner.space.clone(), path: path.into(), owner: true, write: true, seen: space.meta.last(path)?.max(1) };
            self.accounts.save_member(&hub)?;
            g.push(hub);
        }
        let to = self.space(&guest.space)?;
        let taken: HashSet<String> = to.meta.list("")?.unwrap_or_default().into_iter().map(|x| x.0.to_lowercase()).collect();
        let base = path.rsplit('/').next().unwrap();
        let from = crate::meta::folder_name(&format!("{base} ({})", owner.name));
        let names = [base.to_string(), from.clone()].into_iter().chain((2..).map(|i| format!("{from} {i}")));
        let name = names.into_iter().find(|n| !taken.contains(&n.to_lowercase())).unwrap();
        let m = Member { share, user: guest.id, space: guest.space.clone(), path: name, owner: false, write, seen: 0 };
        self.accounts.save_member(&m)?;
        g.push(m);
        self.tell(&g, &guest.space)?;
        self.fill(&mut g, share, guest.id, &owner.name)?;
        self.announce();
        Ok(())
    }

    /// Kończy udostępnianie jednej osobie: robi to właściciel albo ona sama.
    pub(super) fn unshare(&self, by: &User, share: i64, guest: i64) -> Result<()> {
        let mut g = self.shares.write().unwrap();
        if by.id != guest && !g.iter().any(|x| x.share == share && x.owner && x.user == by.id) {
            bail!("tego folderu nie udostępniasz");
        }
        self.settle(&mut g, LOCAL)?;
        self.leave(&mut g, share, guest)?;
        self.announce();
        Ok(())
    }

    /// Przed usunięciem konta.
    pub(super) fn drop_shares(&self, user: i64) -> Result<()> {
        let mut g = self.shares.write().unwrap();
        for m in g.clone().iter().filter(|m| m.user == user) {
            if m.owner { self.end(&mut g, m.share)? } else { self.leave(&mut g, m.share, user)? }
        }
        self.announce();
        Ok(())
    }

    /// Udostępnione foldery widoczne z `m`: ścieżka, prawo zapisu i wolne miejsce właściciela.
    pub(super) fn rooms(&self, space: &Space, m: &Mount) -> Result<Vec<(String, bool, Option<u64>)>> {
        let g = self.shares.read().unwrap();
        let mut out = Vec::new();
        for x in g.iter().filter(|x| x.space == space.name && !x.owner && overlap(&x.path, &m.path)) {
            let hub = g.iter().find(|h| h.share == x.share && h.owner).context("udostępnienie bez właściciela")?;
            let path = if within(&m.path, &x.path) { String::new() } else { m.relative(&x.path) };
            out.push((path, x.write, self.room_of(hub)?));
        }
        Ok(out)
    }
}
