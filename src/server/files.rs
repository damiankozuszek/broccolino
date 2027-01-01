//! Files in the panel: the own tree of the signed-in person, or what a link covers. Both ways have the same actions
//! and differ only in where the files are and what may be done with them (`Scope`).
use super::web::{attachment, common, find, header, refuse, Blocks, Panel, Refuse, Reply};
use super::*;
use crate::accounts::{self, may, Link};
use crate::meta::within;
use serde_json::{json, Value};
use tiny_http::{Header, Request};

pub(super) type Res<T> = std::result::Result<T, Refuse>;

/// The editor gets this much content at once; it reads more in pieces.
const TEXT_MAX: u64 = 8 << 20;
/// How long a selection prepared once can be downloaded.
const PICK_TIME: Duration = Duration::from_secs(3600);

/// Where the files come from and what may be done with them.
pub(super) struct Scope {
    /// Whose tree the files are in.
    pub owner: User,
    pub space: Arc<Space>,
    /// Who is looking, if signed in.
    pub user: Option<User>,
    pub link: Option<Link>,
    pub perms: i64,
    /// A link to a single folder shows its contents right away.
    pub folder: Option<String>,
    /// In other links: the name on the list and the real place.
    pub roots: Vec<(String, String)>,
    /// The signature in the history, if it is not the panel.
    pub via: Option<String>,
}

/// Selected files collected before a download, because hundreds of names would not fit in an address.
pub(super) struct Pick {
    link: String,
    user: Option<i64>,
    paths: Vec<String>,
    made: Instant,
}

fn base(p: &str) -> &str {
    p.rsplit('/').next().unwrap()
}

/// Gives different names to files from different folders.
fn unique(paths: &[String]) -> Vec<(String, String)> {
    let mut used = HashSet::new();
    paths.iter().map(|p| {
        let n = (1..).map(|i| numbered(base(p), i)).find(|n| used.insert(n.to_lowercase())).unwrap();
        (n, p.clone())
    }).collect()
}

/// `file.txt`, `file (2).txt`, `file (3).txt`…
fn numbered(name: &str, i: u32) -> String {
    match name.rsplit_once('.').filter(|x| !x.0.is_empty()) {
        _ if i < 2 => name.into(),
        Some((a, b)) => format!("{a} ({i}).{b}"),
        None => format!("{name} ({i})"),
    }
}

/// Images a browser may show. SVG is a document that can contain scripts, so it is not here.
pub(super) fn image(name: &str) -> Option<&'static str> {
    Some(match name.rsplit_once('.')?.1.to_ascii_lowercase().as_str() {
        "png" | "apng" => "image/png",
        "jpg" | "jpeg" | "jfif" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "bmp" => "image/bmp",
        "ico" => "image/x-icon",
        _ => return None,
    })
}

/// An answer with the content of a file instead of JSON.
pub(super) struct File {
    pub head: Vec<Header>,
    pub size: u64,
    pub body: Box<dyn Read + Send>,
}

/// Paths from a request: `paths` or a single `path`.
fn paths(body: &Value) -> Vec<String> {
    match body["paths"].as_array() {
        Some(v) => v.iter().filter_map(|p| Some(p.as_str()?.to_string())).collect(),
        None => body["path"].as_str().map(String::from).into_iter().collect(),
    }
}

impl Scope {
    /// The real place of a path seen in the panel.
    fn real(&self, rel: &str) -> Option<String> {
        if !rel.is_empty() && !valid_path(rel) {
            return None;
        }
        if self.link.is_none() {
            return Some(rel.into());
        }
        if let Some(f) = &self.folder {
            return Some(if rel.is_empty() { f.clone() } else { format!("{f}/{rel}") });
        }
        let (top, rest) = rel.split_once('/').map_or((rel, None), |x| (x.0, Some(x.1)));
        let p = &self.roots.iter().find(|r| r.0 == top)?.1;
        Some(rest.map_or(p.clone(), |r| format!("{p}/{r}")))
    }

    /// What is allowed in this place. The rights of a person who shares further are checked on every use, so taking
    /// them away works at once on their links too.
    fn may(&self, sh: &Shared, real: &str) -> i64 {
        let r = sh.rights(self.owner.id, real);
        if self.link.is_some() && r & may::SHARE == 0 { 0 } else { r & self.perms }
    }

    pub(super) fn need(&self, sh: &Shared, rel: &str, perm: i64) -> Res<String> {
        let Some(p) = self.real(rel) else { return refuse(404, "there is no such file") };
        if self.may(sh, &p) & perm != perm { refuse(403, "you are not allowed to do that") } else { Ok(p) }
    }

    pub(super) fn token(&self) -> String {
        self.link.as_ref().map_or(String::new(), |l| l.token.clone())
    }

    /// The signature of changes in the file history.
    pub(super) fn device(&self) -> String {
        match (&self.link, &self.user) {
            (None, _) => self.via.clone().unwrap_or("Web panel".into()),
            (Some(l), Some(u)) if l.guest.is_some() => format!("Web panel · {}", u.name),
            _ => "Public link".into(),
        }
    }

    /// Free space where the file will go.
    pub(super) fn room(&self, sh: &Shared, real: &str) -> Result<Option<u64>> {
        if let Some(z) = sh.rooms(&self.space, &Mount::default())?.into_iter().find(|z| within(real, &z.0)) {
            return Ok(z.2);
        }
        self.own_room()
    }

    pub(super) fn own_room(&self) -> Result<Option<u64>> {
        self.owner.limit().map(|l| Ok(l.saturating_sub(self.space.meta.used()?))).transpose()
    }
}

/// The answer after saving a file: the revision and the path as seen by the one who asks.
fn saved(rel: &str, rev: u64, name: &str) -> Reply {
    let dir = rel.rsplit_once('/').map_or("", |x| x.0);
    Ok(json!({ "rev": rev, "path": if dir.is_empty() { name.to_string() } else { format!("{dir}/{name}") } }))
}

impl Panel {
    fn unlock_cookie(&self, l: &Link) -> (String, String) {
        let mut b = l.token.clone().into_bytes();
        b.extend(l.password.unwrap_or_default().1);
        (format!("link_{}", &l.token[..8]), blake3::keyed_hash(&self.sh.key, &b).to_hex().to_string())
    }

    fn unlocked(&self, rq: &Request, l: &Link) -> bool {
        let (name, value) = self.unlock_cookie(l);
        let got = find(rq, "Cookie").and_then(|c| c.split(';').find_map(|c| c.trim().strip_prefix(&name)?.strip_prefix('=')));
        l.password.is_none() || got.is_some_and(|g| blake3::hash(g.as_bytes()) == blake3::hash(value.as_bytes()))
    }

    /// A working link and what it allows together with the links it was made from.
    fn live_link(&self, token: &str, user: Option<&User>) -> Res<(Link, i64)> {
        let acc = &self.sh.accounts;
        let gone = || Refuse(410, "this link no longer works".into());
        let l = acc.link_by_token(token)?.ok_or_else(gone)?;
        if l.guest.is_some() && l.guest != user.map(|u| u.id) {
            return if user.is_none() { refuse(401, "sign in") } else { Err(gone()) };
        }
        let (mut perms, mut cur) = (l.perms, l.clone());
        loop {
            for id in [cur.owner, cur.maker] {
                acc.get(id)?.filter(|u| !u.blocked).ok_or_else(gone)?;
            }
            if cur.until.is_some_and(|t| t <= accounts::now()) {
                return Err(gone());
            }
            let Some(up) = cur.parent else { return Ok((l, perms)) };
            cur = acc.link(up)?.filter(|p| p.perms & may::SHARE != 0).ok_or_else(gone)?;
            perms &= cur.perms;
        }
    }

    pub(super) fn scope(&self, rq: &Request, token: &str) -> Res<Scope> {
        let user = self.user(rq)?;
        if token.is_empty() {
            let Some(u) = user else { return refuse(401, "sign in") };
            return Ok(Scope { space: self.sh.space(&u.space)?, owner: u.clone(), user: Some(u), link: None, perms: may::ALL, folder: None, roots: vec![], via: None });
        }
        let (l, perms) = self.live_link(token, user.as_ref())?;
        if !self.unlocked(rq, &l) {
            return refuse(423, "this link requires a password");
        }
        let owner = self.sh.accounts.get(l.owner)?.context("no account")?;
        let space = self.sh.space(&owner.space)?;
        let mut there = Vec::new();
        for p in &l.paths {
            if space.meta.content(p, None)?.is_some() {
                there.push(p.clone());
            }
        }
        if there.is_empty() {
            return refuse(410, "these files are no longer here");
        }
        let folder = if l.paths.len() == 1 && space.meta.is_dir(&there[0])? { there.pop() } else { None };
        Ok(Scope { owner, space, user, link: Some(l), perms, folder, roots: unique(&there), via: None })
    }

    fn person(&self, id: i64) -> Result<Value> {
        Ok(self.sh.accounts.get(id)?.map_or(json!({}), |u| json!({ "id": id, "name": u.name, "email": accounts::masked(&u.email), "avatar": self.sh.look.avatar(&u) })))
    }

    fn link_json(&self, l: &Link, me: &User) -> Result<Value> {
        let meta = &self.sh.space(&self.sh.accounts.get(l.owner)?.context("no account")?.space)?.meta;
        let mut items = Vec::new();
        for p in &l.paths {
            let c = meta.content(p, None)?;
            // We do not reveal other people's paths, the name alone is enough.
            let path = (l.owner == me.id).then_some(p);
            items.push(json!({ "name": base(p), "path": path, "dir": c.as_ref().is_some_and(|c| c.kind == Kind::Dir), "gone": c.is_none() }));
        }
        let guest = l.guest.map(|g| self.person(g)).transpose()?;
        let from = if l.maker == me.id { None } else { Some(self.person(l.maker)?) };
        Ok(json!({
            "id": l.id, "token": l.token, "items": items, "perms": l.perms, "password": l.password.is_some(), "until": l.until, "created": l.created,
            "guest": guest, "from": from, "incoming": l.guest == Some(me.id), "dead": l.until.is_some_and(|t| t <= accounts::now()),
        }))
    }

    pub(super) fn shares(&self, user: &User) -> Reply {
        let g = self.sh.shares.read().unwrap().clone();
        let mut out = Vec::new();
        for m in g.iter().filter(|m| m.user == user.id) {
            let mut v = json!({ "id": m.share, "path": m.path, "mine": m.owner, "perms": m.perms });
            // A person who shares further sees only those they added.
            let guests = g.iter().filter(|x| x.share == m.share && !x.owner && x.user != user.id && (m.owner || x.maker == user.id)).map(|x| {
                let mut p = self.person(x.user)?;
                p["perms"] = json!(x.perms);
                Ok(p)
            });
            v["guests"] = guests.collect::<Result<Vec<Value>>>()?.into();
            if let Some(o) = g.iter().find(|x| !m.owner && x.share == m.share && x.owner) {
                v["from"] = self.person(o.user)?;
            }
            out.push(v);
        }
        Ok(json!(out))
    }

    pub(super) fn links(&self, user: &User) -> Reply {
        Ok(self.sh.accounts.links_of(user.id)?.iter().map(|l| self.link_json(l, user)).collect::<Result<Vec<_>>>()?.into())
    }

    /// What a person who opened a link sees.
    pub(super) fn link_info(&self, rq: &Request, token: &str) -> Reply {
        let user = self.user(rq)?;
        let (l, _) = self.live_link(token, user.as_ref())?;
        if !self.unlocked(rq, &l) {
            return Ok(json!({ "locked": true }));
        }
        let s = self.scope(rq, token)?;
        let first = s.folder.as_ref().unwrap_or_else(|| &s.roots[0].1);
        let perms = s.may(&self.sh, first);
        let title = if s.folder.is_some() || s.roots.len() == 1 { base(first).to_string() } else { web::lang(rq).tr("Shared files") };
        Ok(json!({ "title": title, "folder": s.folder.is_some(), "count": s.roots.len(), "perms": perms, "from": self.person(l.maker)?["name"], "guest": l.guest.is_some(), "until": l.until }))
    }

    pub(super) fn unlock(&self, rq: &Request, token: &str, password: &str, extra: &mut Vec<Header>) -> Reply {
        let (l, _) = self.live_link(token, None)?;
        let Some((salt, hash)) = l.password else { return Ok(json!({})) };
        let ok = self.sh.tries.guard(&format!("link {token}"), || {
            Ok((password.len() <= 1000 && blake3::Hash::from(accounts::stretch(password, &salt, accounts::ITERATIONS)) == blake3::Hash::from(hash)).then_some(()))
        });
        match ok {
            Ok(Some(())) => {
                let (name, value) = self.unlock_cookie(&l);
                let secure = if find(rq, "X-Forwarded-Proto") == Some("https") { "; Secure" } else { "" };
                extra.push(header("Set-Cookie", &format!("{name}={value}; Path=/; Max-Age=86400; HttpOnly; SameSite=Lax{secure}")));
                Ok(json!({}))
            }
            Ok(None) => refuse(403, "wrong password"),
            Err(e) => refuse(429, &format!("{e:#}")),
        }
    }

    pub(super) fn list(&self, s: &Scope, rel: &str) -> Reply {
        let meta = &s.space.meta;
        let items: Vec<(String, String, Content)> = if s.link.is_some() && s.folder.is_none() && rel.is_empty() {
            let mut v = Vec::new();
            for (n, p) in &s.roots {
                if s.may(&self.sh, p) & may::VIEW != 0 {
                    v.extend(meta.content(p, None)?.map(|c| (n.clone(), p.clone(), c)));
                }
            }
            v
        } else {
            let real = s.need(&self.sh, rel, may::VIEW)?;
            let Some(items) = meta.list(&real)? else { return refuse(404, "there is no such folder") };
            items.into_iter().map(|(n, c)| (n.clone(), if real.is_empty() { n } else { format!("{real}/{n}") }, c)).collect()
        };
        let totals = if items.iter().any(|x| x.2.kind == Kind::Dir) { s.space.totals()? } else { Default::default() };
        Ok(items.iter().map(|(n, p, c)| {
            if c.kind == Kind::Dir {
                let t = totals.get(p).copied().unwrap_or_default();
                json!({ "name": n, "dir": true, "size": t.bytes, "files": t.files, "time": t.time })
            } else {
                json!({ "name": n, "dir": false, "size": c.size, "time": c.mtime.div_euclid(1_000_000_000) })
            }
        }).collect())
    }

    /// Content to show in the panel: an image, or text for the editor.
    pub(super) fn view(&self, s: &Scope, rel: &str, part: Option<(u64, u64)>) -> Res<File> {
        let p = s.need(&self.sh, rel, may::VIEW)?;
        let Some((rev, c)) = s.space.meta.entry(&p)?.filter(|e| e.1.kind == Kind::File) else { return refuse(404, "there is no such file") };
        let mut head = common();
        head.push(header("X-Rev", &rev.to_string()));
        if let Some((from, len)) = part {
            let from = from.min(c.size);
            let to = from.saturating_add(len.min(TEXT_MAX)).min(c.size);
            head.push(header("X-Size", &c.size.to_string()));
            head.push(header("Content-Type", "application/octet-stream"));
            self.hold(std::iter::once(&c))?;
            return Ok(File { head, size: to - from, body: Box::new(Blocks::part(self.sh.clone(), c.chunks, from, to)?) });
        }
        match image(&p) {
            Some(t) => head.push(header("Content-Type", t)),
            // Never a type guessed from the content: somebody else's HTML must not work as a part of the panel.
            None if c.size > TEXT_MAX => return refuse(413, "this file is too large to be opened here"),
            None => head.push(header("Content-Type", "application/octet-stream")),
        }
        self.hold(std::iter::once(&c))?;
        Ok(File { head, size: c.size, body: Box::new(Blocks::new(self.sh.clone(), c.chunks)) })
    }

    /// The cleanup will not take the chunks away during the download.
    pub(super) fn hold<'a>(&self, all: impl Iterator<Item = &'a Content> + Clone) -> Res<()> {
        let hashes = || all.clone().flat_map(|c| &c.chunks).map(|c| &c.hash);
        self.sh.store.touch(hashes());
        if hashes().all(|h| self.sh.store.has(h)) { Ok(()) } else { refuse(410, "the server no longer has the data of this version") }
    }

    /// One file unchanged, and a folder or several items as a ZIP archive.
    pub(super) fn download(&self, s: &Scope, rels: &[String], rev: Option<u64>) -> Res<File> {
        let meta = &s.space.meta;
        let whole = s.link.is_some() && s.folder.is_none() && rels.iter().any(|r| r.is_empty());
        let mut real = Vec::new();
        if whole {
            real.extend(s.roots.iter().map(|r| r.1.clone()));
        } else {
            for r in rels {
                real.push(s.real(r).filter(|p| !p.is_empty()).ok_or(Refuse(404, "there is no such file".into()))?);
            }
        }
        if real.iter().any(|p| s.may(&self.sh, p) & may::DOWNLOAD == 0) {
            return refuse(403, "the person who shares this did not allow downloading");
        }
        let mut head = common();
        head.push(header("Content-Type", "application/octet-stream"));
        if let [one] = &real[..] {
            let Some(c) = meta.content(one, rev)? else { return refuse(404, "there is no such file") };
            if c.kind == Kind::File {
                self.hold(std::iter::once(&c))?;
                head.push(header("Content-Disposition", &attachment(base(one))));
                return Ok(File { head, size: c.size, body: Box::new(Blocks::new(self.sh.clone(), c.chunks)) });
            }
        }
        let mut all = Vec::new();
        for (name, p) in unique(&real) {
            let Some(c) = meta.content(&p, None)? else { continue };
            if c.kind == Kind::File {
                all.push((name, c));
                continue;
            }
            all.push((format!("{name}/"), c));
            all.extend(meta.tree(&p)?.into_iter().map(|(r, c)| (format!("{name}/{r}{}", if c.kind == Kind::Dir { "/" } else { "" }), c)));
        }
        if all.is_empty() {
            return refuse(404, "these files are no longer here");
        }
        self.hold(all.iter().map(|x| &x.1))?;
        let name = if let [one] = &real[..] { base(one) } else { "Broccolino" };
        head.push(header("Content-Disposition", &attachment(&format!("{name}.zip"))));
        let z = zip::Zip::new(self.sh.clone(), all);
        Ok(File { head, size: z.size, body: Box::new(z) })
    }

    pub(super) fn pick(&self, s: &Scope, paths: Vec<String>) -> Reply {
        let id = util::to_hex(&util::random::<16>());
        let mut g = self.picks.lock().unwrap();
        g.retain(|_, p| p.made.elapsed() < PICK_TIME);
        if g.len() > 1000 || paths.is_empty() {
            return refuse(429, "the download cannot be prepared now; try again later");
        }
        g.insert(id.clone(), Pick { link: s.token(), user: s.user.as_ref().map(|u| u.id), paths, made: Instant::now() });
        Ok(json!({ "pick": id }))
    }

    pub(super) fn picked(&self, s: &Scope, id: &str) -> Res<Vec<String>> {
        let g = self.picks.lock().unwrap();
        match g.get(id).filter(|p| p.link == s.token() && p.user == s.user.as_ref().map(|u| u.id)) {
            Some(p) => Ok(p.paths.clone()),
            None => refuse(410, "this download has expired; select the files again"),
        }
    }

    /// Checks a name somebody typed: it must be possible to save it in Windows too.
    pub(super) fn new_name(&self, s: &Scope, rel: &str) -> Res<(String, String)> {
        let name = base(rel);
        if name.is_empty() || name.len() > 250 || !valid_path(rel) || !util::windows_name(name) || crate::client::ignored(name) {
            return refuse(400, "this name cannot be used");
        }
        let dir = rel.rsplit_once('/').map_or("", |x| x.0);
        let dir = s.need(&self.sh, dir, may::UPLOAD)?;
        if !dir.is_empty() && !s.space.meta.is_dir(&dir)? {
            return refuse(404, "this folder is no longer there");
        }
        Ok((dir, name.into()))
    }

    fn commit_one(&self, s: &Scope, op: Op) -> Res<OpResult> {
        match self.sh.commit(&s.space, &Mount::default(), &s.device(), &[op], s.own_room()?)? {
            Resp::Committed { results, .. } => match results[0] {
                OpResult::Full => refuse(413, "there is not enough space on the server"),
                OpResult::Denied => refuse(403, "you are not allowed to do that"),
                r => Ok(r),
            },
            _ => refuse(409, "it could not be saved; try again"),
        }
    }

    /// Saves the content of a request: with `base` as a new version of a file, without it as a new file.
    pub(super) fn put(&self, rq: &mut Request, s: &Scope, args: &HashMap<String, String>) -> Reply {
        let rel = args.get("path").map_or("", String::as_str);
        let once = args.get("once").map(|id| Panel::once(s, id));
        if let Some(v) = once.as_ref().and_then(|k| self.finished(k)) {
            return Ok(v);
        }
        let base: Option<u64> = args.get("base").map(|b| b.parse()).transpose()?;
        let (dir, name, old) = match base {
            None => {
                let (dir, name) = self.new_name(s, rel)?;
                (dir, name, 0)
            }
            Some(_) => {
                let p = s.need(&self.sh, rel, may::EDIT)?;
                let Some(c) = s.space.meta.content(&p, None)?.filter(|c| c.kind == Kind::File) else { return refuse(409, "this file is no longer there") };
                let (dir, name) = p.rsplit_once('/').unwrap_or(("", &p));
                (dir.to_string(), name.to_string(), c.size)
            }
        };
        let place = |n: &str| if dir.is_empty() { n.to_string() } else { format!("{dir}/{n}") };
        let room = s.room(&self.sh, &place(&name))?.map_or(1 << 42, |r| r.saturating_add(old));
        let full = || Refuse(413, "there is not enough space on the server".into());
        if rq.body_length().is_some_and(|n| n as u64 > room) {
            return Err(full());
        }
        let expected = rq.body_length();
        let mut c = self.sh.receive_file(&s.space, rq.as_reader(), room)?.ok_or_else(full)?;
        // An interrupted upload must not save half a file.
        if expected.is_some_and(|n| n as u64 != c.size) {
            return refuse(400, "the upload was interrupted");
        }
        c.mtime = self.mtime(args.get("time").and_then(|t| t.parse().ok()));
        if let Some(base) = base {
            return match self.commit_one(s, Op { path: place(&name), base, content: Some(c) })? {
                OpResult::Accepted(rev) => saved(rel, rev, &name),
                _ => refuse(409, "this file has changed in the meantime"),
            };
        }
        let v = self.save_new(s, rel, c)?;
        if let Some(k) = once {
            self.remember(k, &v);
        }
        Ok(v)
    }

    /// The file time given by the browser, if it makes sense; otherwise now.
    pub(super) fn mtime(&self, t: Option<i64>) -> i64 {
        match t.filter(|t| (0..=accounts::now() + 86400).contains(t)) {
            Some(t) => t * 1_000_000_000,
            None => chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0),
        }
    }

    /// Saves a new file; a taken name gets a number.
    pub(super) fn save_new(&self, s: &Scope, rel: &str, c: Content) -> Reply {
        let (dir, name) = self.new_name(s, rel)?;
        let place = |n: &str| if dir.is_empty() { n.to_string() } else { format!("{dir}/{n}") };
        for i in 1..1000 {
            let n = numbered(&name, i);
            if s.space.meta.entry(&place(&n))?.is_some() {
                continue;
            }
            // A conflict here means a name that differs in letter case.
            if let OpResult::Accepted(rev) = self.commit_one(s, Op { path: place(&n), base: 0, content: Some(c.clone()) })? {
                return saved(rel, rev, &n);
            }
        }
        refuse(409, "there are too many files with this name here already")
    }

    pub(super) fn mkdir(&self, s: &Scope, rel: &str) -> Reply {
        let (dir, name) = self.new_name(s, rel)?;
        let path = if dir.is_empty() { name } else { format!("{dir}/{name}") };
        if s.space.meta.content(&path, None)?.is_some() {
            return refuse(409, "something with this name is already here");
        }
        let content = Some(Content { kind: Kind::Dir, size: 0, mtime: 0, chunks: vec![] });
        match self.commit_one(s, Op { path, base: 0, content })? {
            OpResult::Accepted(_) => Ok(json!({})),
            _ => refuse(409, "something with this name is already here"),
        }
    }

    /// Changes that move or copy files and folders to new places, all into the same folder. A deletion and a write
    /// in one commit make the history follow the file.
    pub(super) fn relocate(&self, s: &Scope, items: &[(String, Content, String)], moving: bool, deep: bool) -> Res<Vec<Op>> {
        let meta = &s.space.meta;
        let zones = self.sh.rooms(&s.space, &Mount::default())?;
        let zone = |p: &str| zones.iter().find(|z| within(p, &z.0)).map(|z| z.0.as_str());
        let (mut ops, mut new, mut need) = (Vec::new(), Vec::new(), 0);
        for (from, c, to) in items {
            // Somebody else's folder as a whole: it changes its place in my tree, not the content.
            let whole = zones.iter().any(|z| z.0 == *from);
            let right = if moving { may::EDIT } else { may::VIEW | may::DOWNLOAD };
            if !(moving && whole) && s.may(&self.sh, from) & right != right {
                return refuse(403, "you are not allowed to do that");
            }
            let first = new.len();
            new.push((to.clone(), c.clone()));
            if c.kind == Kind::Dir && deep {
                new.extend(meta.tree(from)?.into_iter().map(|(r, c)| (format!("{to}/{r}"), c)));
            }
            if !moving || !whole && zone(from) != zone(to) {
                need += new[first..].iter().map(|x| x.1.size).sum::<u64>();
            }
            if moving {
                ops.extend(meta.delete_ops(from)?);
            }
        }
        // Checked beforehand: if space ran out halfway, some of the files would remain only in the trash.
        if need > 0 && s.room(&self.sh, &items[0].2)?.is_some_and(|r| r < need) {
            return refuse(507, "there is not enough space on the server");
        }
        ops.extend(new.into_iter().map(|(path, c)| Op { path, base: 0, content: Some(c) }));
        Ok(ops)
    }

    /// The place of something that is to be moved. Top-level items shared through a link are not touched.
    fn taken(&self, s: &Scope, rel: &str) -> Res<(String, Content)> {
        let p = s.need(&self.sh, rel, 0)?;
        if p.is_empty() || s.link.as_ref().is_some_and(|l| l.paths.contains(&p)) {
            return refuse(400, "this cannot be moved from here");
        }
        let Some(c) = s.space.meta.content(&p, None)? else { return refuse(404, "this is no longer here") };
        Ok((p, c))
    }

    fn apply_moves(&self, s: &Scope, items: &[(String, Content, String)], moving: bool) -> Res<()> {
        let ops = self.relocate(s, items, moving, true)?;
        match self.sh.commit(&s.space, &Mount::default(), &s.device(), &ops, s.own_room()?)? {
            Resp::Committed { results, .. } if results.contains(&OpResult::Denied) => refuse(403, "you are not allowed to do that"),
            Resp::Committed { results, .. } if results.contains(&OpResult::Full) => refuse(507, "there is not enough space on the server"),
            Resp::Committed { results, .. } if !results.contains(&OpResult::Conflict) => Ok(()),
            _ => refuse(409, "something has just changed here; check the contents and try again"),
        }
    }

    /// Moves or copies into a folder. It replaces nothing: a taken name gets "(2)" added.
    pub(super) fn paste(&self, s: &Scope, rels: &[String], to: &str, moving: bool) -> Reply {
        let dir = s.need(&self.sh, to, may::UPLOAD)?;
        if !dir.is_empty() && !s.space.meta.is_dir(&dir)? {
            return refuse(404, "this folder is no longer there");
        }
        let (mut items, mut done, mut used) = (Vec::new(), Vec::new(), HashSet::new());
        for r in rels {
            // A selected folder and something inside it are one move.
            if rels.iter().any(|q| q != r && within(r, q)) {
                continue;
            }
            let (from, c) = self.taken(s, r)?;
            if within(&dir, &from) {
                return refuse(400, "a folder cannot be put inside itself");
            }
            let at = |n: &str| if dir.is_empty() { n.to_string() } else { format!("{dir}/{n}") };
            if moving && at(base(&from)) == from {
                continue; // already here
            }
            let name = (1..1000).map(|i| numbered(base(&from), i)).find_map(|n| match s.space.meta.find(&at(&n)) {
                Ok(None) if used.insert(n.to_lowercase()) => Some(Ok(n)),
                Ok(_) => None,
                Err(e) => Some(Err(e)),
            });
            let Some(name) = name.transpose()? else { return refuse(409, "there are too many files with this name here already") };
            done.push(json!([r, if to.is_empty() { name.clone() } else { format!("{to}/{name}") }]));
            items.push((from, c, at(&name)));
        }
        if !items.is_empty() {
            self.apply_moves(s, &items, moving)?;
        }
        Ok(json!({ "items": done }))
    }

    pub(super) fn rename(&self, s: &Scope, rel: &str, name: &str) -> Reply {
        let (from, c) = self.taken(s, rel)?;
        if name.is_empty() || name.len() > 250 || name.contains('/') || !valid_path(name) || !util::windows_name(name) || crate::client::ignored(name) {
            return refuse(400, "this name cannot be used");
        }
        let near = |p: &str| p.rsplit_once('/').map_or(name.to_string(), |x| format!("{}/{name}", x.0));
        let to = near(&from);
        if to != from {
            if s.space.meta.find(&to)?.is_some_and(|f| f.0 != from) {
                return refuse(409, "something with this name is already here");
            }
            self.apply_moves(s, &[(from, c, to)], true)?;
        }
        Ok(json!({ "items": [[rel, near(rel)]] }))
    }

    pub(super) fn delete(&self, s: &Scope, rels: &[String]) -> Reply {
        let mut real = Vec::new();
        for r in rels {
            let p = s.need(&self.sh, r, if s.link.is_some() { may::EDIT } else { 0 })?;
            if p.is_empty() || s.link.as_ref().is_some_and(|l| l.paths.contains(&p)) {
                return refuse(400, "choose a file or folder to delete");
            }
            real.push(p);
        }
        // A selected folder and something inside it are one deletion.
        real.sort();
        real.dedup();
        let tops: Vec<&String> = real.iter().filter(|p| !real.iter().any(|q| q != *p && within(p, q))).collect();
        let mut ops = Vec::new();
        for p in &tops {
            ops.extend(s.space.meta.delete_ops(p)?);
        }
        match self.sh.commit(&s.space, &Mount::default(), &s.device(), &ops, None)? {
            Resp::Committed { results, .. } if results.contains(&OpResult::Denied) => refuse(403, "you are not allowed to delete these files"),
            Resp::Committed { results, .. } if !results.contains(&OpResult::Conflict) => Ok(json!({ "count": tops.len() })),
            _ => refuse(409, "something has just changed here; check the contents and try again"),
        }
    }

    /// The real places of the files to share, checked together with the right to do so.
    fn to_share(&self, s: &Scope, rels: &[String], perms: i64) -> Res<Vec<String>> {
        if perms & (may::VIEW | may::UPLOAD) == 0 {
            return refuse(400, "select what you want to allow");
        }
        if rels.is_empty() || rels.len() > 1000 {
            return refuse(400, "choose from 1 to 1000 items to share");
        }
        let mut out = Vec::new();
        for r in rels {
            let p = s.need(&self.sh, r, may::SHARE)?;
            if p.is_empty() || s.space.meta.content(&p, None)?.is_none() {
                return refuse(404, "what you want to share is no longer there");
            }
            if perms & !s.may(&self.sh, &p) != 0 {
                return refuse(409, "you cannot give more rights than you have");
            }
            out.push(p);
        }
        Ok(out)
    }

    /// Shares with a person. Folders that may be downloaded appear in their tree and on their computers; they see
    /// other things in the panel.
    pub(super) fn share_with(&self, s: &Scope, me: &User, guest: &User, rels: &[String], perms: i64) -> Reply {
        let perms = may::tidy(perms);
        if guest.id == me.id {
            return refuse(409, "this is your own address");
        }
        if guest.id == s.owner.id {
            return refuse(409, "this person owns these files");
        }
        let acc = &self.sh.accounts;
        let mut rest = Vec::new();
        for p in self.to_share(s, rels, perms)? {
            let full = perms & (may::VIEW | may::DOWNLOAD) == may::VIEW | may::DOWNLOAD;
            if s.link.is_none() && full && s.space.meta.is_dir(&p)? {
                self.sh.share(me, &p, guest, perms).map_err(|e| Refuse(409, format!("{e:#}")))?;
                // The same folder may so far have been view-only, in the panel.
                for l in acc.links_of(me.id)?.iter().filter(|l| l.maker == me.id && l.guest == Some(guest.id) && l.paths == [p.clone()]) {
                    acc.remove_link(l.id)?;
                }
                continue;
            }
            let g = self.sh.shares.read().unwrap().clone();
            if let Some(m) = g.iter().find(|m| m.user == me.id && m.path == p).and_then(|h| g.iter().find(|m| m.share == h.share && m.user == guest.id)) {
                self.sh.unshare(me, m.share, guest.id).map_err(|e| Refuse(409, format!("{e:#}")))?;
            }
            rest.push(p);
        }
        if !rest.is_empty() {
            let old = acc.links_of(me.id)?.into_iter().find(|l| l.maker == me.id && l.guest == Some(guest.id) && l.paths == rest);
            let l = old.unwrap_or(Link { id: 0, token: String::new(), owner: s.owner.id, maker: me.id, parent: s.link.as_ref().map(|l| l.id), guest: Some(guest.id), paths: rest, perms, password: None, until: None, created: 0 });
            acc.save_link(&Link { perms, ..l })?;
        }
        Ok(json!({ "name": guest.name }))
    }

    fn password(text: &str) -> Res<Option<([u8; 16], [u8; 32])>> {
        if text.is_empty() {
            return Ok(None);
        }
        if text.chars().count() > 200 {
            return refuse(400, "the password can have at most 200 characters");
        }
        let salt = util::random::<16>();
        Ok(Some((salt, accounts::stretch(text, &salt, accounts::ITERATIONS))))
    }

    /// Creates a public link or changes an existing one (`id`).
    pub(super) fn save_public(&self, s: &Scope, me: &User, body: &Value) -> Reply {
        // Whoever has the link can pass it on anyway; a separate right for that would mean nothing.
        let perms = may::tidy(body["perms"].as_i64().unwrap_or(0)) & !may::SHARE;
        let password = body["password"].as_str().map(Self::password).transpose()?;
        let until = body["until"].as_i64();
        let acc = &self.sh.accounts;
        let l = match body["id"].as_i64() {
            Some(id) => {
                let Some(l) = acc.link(id)?.filter(|l| l.maker == me.id && l.guest.is_none()) else { return refuse(404, "this link is no longer there") };
                if perms & (may::VIEW | may::UPLOAD) == 0 {
                    return refuse(400, "select what you want to allow");
                }
                Link { perms, until, password: password.unwrap_or(l.password), ..l }
            }
            None => {
                let paths = self.to_share(s, &paths(body), perms)?;
                Link { id: 0, token: String::new(), owner: s.owner.id, maker: me.id, parent: s.link.as_ref().map(|l| l.id), guest: None, paths, perms, password: password.flatten(), until, created: 0 }
            }
        };
        Ok(self.link_json(&acc.save_link(&l)?, me)?)
    }

    pub(super) fn unlink(&self, me: &User, id: i64) -> Reply {
        let Some(l) = self.sh.accounts.link(id)?.filter(|l| [Some(l.owner), Some(l.maker), l.guest].contains(&Some(me.id))) else { return refuse(404, "this link is no longer there") };
        self.sh.accounts.remove_link(l.id)?;
        Ok(json!({}))
    }

    /// The direct address of a file from a link: `/s/TOKEN/open/name` shows an image, and `/s/TOKEN/get/name`
    /// downloads.
    pub(super) fn direct(&self, rq: &Request, token: &str, get: bool, rel: &str) -> Res<File> {
        let s = self.scope(rq, token)?;
        // With a single file the name in the address is only for the reader, so renaming it breaks nothing.
        let single = s.folder.is_none() && s.roots.len() == 1;
        let known = s.real(rel).filter(|_| !single).map(|p| s.space.meta.content(&p, None)).transpose()?.flatten().is_some();
        if get {
            return self.download(&s, &[if known { rel.into() } else { String::new() }], None);
        }
        let rel = if single { s.roots[0].0.clone() } else { rel.into() };
        if image(&rel).is_none() && !s.real(&rel).is_some_and(|p| image(&p).is_some()) {
            return refuse(404, "this is not an image");
        }
        self.view(&s, &rel, None)
    }

    /// Actions on files shared by the own tree and links. `None`: this is not one of them.
    pub(super) fn file_api(&self, rq: &Request, post: bool, path: &str, token: &str, at: &str, args: &HashMap<String, String>, body: &Value) -> Res<Option<Value>> {
        let known = matches!((post, path), (false, "/api/list" | "/api/search" | "/api/tracks" | "/api/sheets" | "/api/sheet_text") | (true, "/api/pick" | "/api/upload" | "/api/upload_done" | "/api/upload_cancel" | "/api/track_stop" | "/api/mkdir" | "/api/paste" | "/api/rename" | "/api/delete" | "/api/share" | "/api/link"));
        if !known {
            return Ok(None);
        }
        let s = self.scope(rq, token)?;
        let me = || s.user.clone().ok_or(Refuse(401, "sign in".into()));
        Ok(Some(match path {
            "/api/list" => self.list(&s, at)?,
            "/api/search" if s.link.is_some() => return refuse(400, "searching is not possible here"),
            "/api/search" => self.search(&s, args.get("q").map_or("", String::as_str), args.contains_key("inside"))?,
            "/api/sheets" => self.sheets(&s, at)?,
            "/api/sheet_text" => {
                let page = args.get("page").and_then(|n| n.parse().ok()).unwrap_or(usize::MAX);
                self.sheet_text(&s, at, page, args.get("q").map(|q| (q.clone(), args.contains_key("back"))))?
            }
            "/api/pick" => self.pick(&s, paths(body))?,
            "/api/upload" => self.upload_start(&s, at, body)?,
            "/api/upload_done" => self.upload_done(&s, body["id"].as_str().unwrap_or(""))?,
            "/api/upload_cancel" => self.upload_cancel(&s, body["id"].as_str().unwrap_or(""))?,
            "/api/tracks" => self.tracks(args.get("ids").map_or("", String::as_str))?,
            "/api/track_stop" => self.track_stop(body["id"].as_str().unwrap_or(""))?,
            "/api/mkdir" => self.mkdir(&s, at)?,
            "/api/paste" => self.paste(&s, &paths(body), body["to"].as_str().unwrap_or(""), body["copy"] != true)?,
            "/api/rename" => self.rename(&s, at, body["name"].as_str().unwrap_or("").trim())?,
            "/api/delete" => self.delete(&s, &paths(body))?,
            "/api/link" => self.save_public(&s, &me()?, body)?,
            _ => {
                let me = me()?;
                let guest = match body["user"].as_i64() {
                    Some(id) => self.sh.accounts.get(id)?,
                    None => self.sh.accounts.by_email(body["email"].as_str().unwrap_or(""))?,
                };
                let Some(guest) = guest else { return refuse(404, "there is no such person on this server") };
                self.share_with(&s, &me, &guest, &paths(body), body["perms"].as_i64().unwrap_or(0))?
            }
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        assert_eq!(numbered("a.tar.gz", 2), "a.tar (2).gz");
        assert_eq!((numbered(".hidden", 3), numbered("x.y", 1)), (".hidden (3)".into(), "x.y".into()));
        let v = unique(&["a/x.png".into(), "b/X.png".into()]);
        assert_eq!((v[0].0.as_str(), v[1].0.as_str()), ("x.png", "X (2).png"));
        assert!(image("a.PNG").is_some() && image("a.svg").is_none() && image("a.html").is_none());
    }
}
