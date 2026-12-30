//! WebDAV: the account's own files as a network drive, without installing the program. It signs in with the
//! password of the account or with a separate one, which may allow only reading. Every change is an ordinary commit, so deleted files go to the
//! trash and previous versions stay in the history.
use super::files::{image, Scope};
use super::web::{attachment, common, decode, find, header, refuse, Blocks, Panel, Refuse};
use super::*;
use crate::accounts::may;
use crate::meta::within;
use base64::Engine;
use std::fmt::Write as _;
use tiny_http::{Header, Request, Response};

type Res<T> = std::result::Result<T, Refuse>;

pub(super) const ROOT: &str = "/dav";
const METHODS: &str = "OPTIONS, PROPFIND, PROPPATCH, GET, HEAD, PUT, DELETE, MKCOL, COPY, MOVE, LOCK, UNLOCK";
const MAX_LOCKS: usize = 10_000;

/// A lock made by a program that is editing the file. It concerns only WebDAV.
pub(super) struct Lock {
    space: String,
    path: String,
    deep: bool,
    token: String,
    until: Instant,
}

/// Account passwords checked a moment ago. Programs send the password with every request, and computing its hash takes a
/// fraction of a second, so we compute it once. Only marks made with a key drawn at the start are kept, in memory.
#[derive(Default)]
pub(super) struct Known(Mutex<Marks>, Condvar);

#[derive(Default)]
struct Marks {
    /// The account: the hash from the database with which the password was checked, and the mark of that password.
    good: HashMap<i64, ([u8; 32], blake3::Hash)>,
    /// Wrong passwords. A program with an old password repeats it endlessly, and that is not guessing.
    bad: HashMap<blake3::Hash, [u8; 32]>,
    /// The addresses whose password is being checked now; other requests for the same one wait for the result.
    now: HashSet<String>,
    key: Option<[u8; 32]>,
}

struct Answer {
    code: u16,
    head: Vec<Header>,
    size: u64,
    body: Box<dyn Read + Send>,
}

impl Answer {
    fn new(code: u16, kind: &str, text: String) -> Answer {
        let mut head = common();
        if !text.is_empty() {
            head.push(header("Content-Type", kind));
        }
        Answer { code, head, size: text.len() as u64, body: Box::new(std::io::Cursor::new(text.into_bytes())) }
    }

    fn empty(code: u16) -> Answer {
        Answer::new(code, "", String::new())
    }

    fn xml(code: u16, inner: &str) -> Answer {
        Answer::new(code, "application/xml; charset=utf-8", format!("<?xml version=\"1.0\" encoding=\"utf-8\"?>\n{inner}"))
    }

    fn with(mut self, k: &str, v: &str) -> Answer {
        self.head.push(header(k, v));
        self
    }
}

/// The place an address points to. Existing files are found regardless of letter case, like in Windows.
struct Target {
    path: String,
    entry: Option<(u64, Content)>,
}

impl Target {
    fn dir(&self) -> bool {
        self.entry.as_ref().is_some_and(|e| e.1.kind == Kind::Dir)
    }
}

fn split(p: &str) -> (&str, &str) {
    p.rsplit_once('/').unwrap_or(("", p))
}

/// The file path from an address `/dav/…`.
fn relative(url: &str) -> Res<String> {
    let bad = || Refuse(400, "invalid address".into());
    let rest = url.strip_prefix(ROOT).filter(|r| r.is_empty() || r.starts_with('/')).ok_or_else(bad)?;
    let p = decode(rest).ok_or_else(bad)?;
    let p = p.trim_matches('/');
    if p.is_empty() || valid_path(p) { Ok(p.into()) } else { Err(bad()) }
}

fn href(path: &str, dir: bool) -> String {
    let mut out = format!("{ROOT}/");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { out.push(b as char) } else { let _ = write!(out, "%{b:02X}"); }
    }
    if dir && !path.is_empty() {
        out.push('/');
    }
    out
}

fn escape(s: &str) -> String {
    // XML does not allow control characters even written as codes.
    s.chars().filter(|c| !c.is_control()).fold(String::new(), |mut o, c| {
        match c {
            '&' => o.push_str("&amp;"),
            '<' => o.push_str("&lt;"),
            '>' => o.push_str("&gt;"),
            '"' => o.push_str("&quot;"),
            c => o.push(c),
        }
        o
    })
}

/// The content tag: the same for the same content.
fn etag(c: &Content) -> String {
    let mut h = blake3::Hasher::new();
    for x in &c.chunks {
        h.update(&x.hash);
    }
    format!("\"{}\"", util::to_hex(&h.finalize().as_bytes()[..12]))
}

fn http_date(ns: i64) -> Option<String> {
    let t = chrono::DateTime::from_timestamp(ns.div_euclid(1_000_000_000), 0).filter(|_| ns > 0)?;
    Some(t.format("%a, %d %b %Y %H:%M:%S GMT").to_string())
}

/// The range from the `Range` header; `Err` means a range outside the file, and `None` no intelligible one.
fn range(h: &str, size: u64) -> std::result::Result<Option<(u64, u64)>, ()> {
    let Some((a, b)) = h.strip_prefix("bytes=").filter(|r| !r.contains(',')).and_then(|r| r.split_once('-')) else { return Ok(None) };
    let (a, b) = (a.trim().parse::<u64>().ok(), b.trim().parse::<u64>().ok());
    let r = match (a, b) {
        (Some(a), Some(b)) if a > b => return Ok(None),
        (Some(a), b) => (a, b.map_or(size, |b| b.saturating_add(1).min(size))),
        (None, Some(n)) => (size - n.min(size), size),
        _ => return Ok(None),
    };
    if r.0 < r.1 { Ok(Some(r)) } else { Err(()) }
}

/// Properties from a PROPPATCH request as (namespace, name).
fn asked_props(xml: &str) -> Vec<(String, String)> {
    let space = |tag: &str, prefix: &str| {
        let key = if prefix.is_empty() { "xmlns=".to_string() } else { format!("xmlns:{prefix}=") };
        [tag, xml].iter().find_map(|s| {
            let rest = &s[s.find(&key)? + key.len()..];
            let q = rest.chars().next().filter(|c| "\"'".contains(*c))?;
            Some(rest[1..].split(q).next()?.to_string())
        })
    };
    // `depth`: how many tags are open inside `prop`.
    let (mut out, mut depth) = (Vec::new(), None::<usize>);
    for t in xml.split('<').skip(1) {
        let Some(tag) = t.split('>').next().filter(|t| !t.starts_with(['?', '!'])) else { continue };
        let name = tag.trim_start_matches('/').split([' ', '\t', '\r', '\n', '/']).next().unwrap_or("");
        let (prefix, local) = name.split_once(':').unwrap_or(("", name));
        let (closing, single) = (tag.starts_with('/'), tag.ends_with('/'));
        match (depth, closing) {
            (None, false) if local == "prop" && !single => depth = Some(0),
            (Some(0), true) => depth = None,
            (Some(n), true) => depth = Some(n - 1),
            (Some(n), false) => {
                if n == 0 {
                    out.push((space(tag, prefix).unwrap_or_default(), local.to_string()));
                }
                depth = Some(n + usize::from(!single));
            }
            _ => {}
        }
    }
    out
}

fn active_lock(l: &Lock) -> String {
    format!(
        "<D:activelock><D:locktype><D:write/></D:locktype><D:lockscope><D:exclusive/></D:lockscope><D:depth>{}</D:depth><D:timeout>Second-{}</D:timeout><D:locktoken><D:href>{}</D:href></D:locktoken><D:lockroot><D:href>{}</D:href></D:lockroot></D:activelock>",
        if l.deep { "infinity" } else { "0" }, l.until.saturating_duration_since(Instant::now()).as_secs(), l.token, href(&l.path, false)
    )
}

impl Panel {
    pub(super) fn dav(&self, mut rq: Request) -> std::io::Result<()> {
        let r = self.dav_answer(&mut rq).unwrap_or_else(|Refuse(code, text)| {
            super::web::drain(&mut rq);
            let a = Answer::new(code, "text/plain; charset=utf-8", text);
            if code == 401 { a.with("WWW-Authenticate", "Basic realm=\"Broccolino\", charset=\"UTF-8\"") } else { a }
        });
        let at = rq.remote_addr().copied();
        rq.respond(Response::new(r.code.into(), r.head, r.body, usize::try_from(r.size).ok(), None).with_chunked_threshold(usize::MAX)).inspect_err(|_| self.sh.cut(at))
    }

    /// Windows asks about the server's abilities outside the WebDAV directory too.
    pub(super) fn dav_options(&self, rq: Request) -> std::io::Result<()> {
        let a = Answer::empty(200).with("DAV", "1, 2").with("MS-Author-Via", "DAV").with("Allow", METHODS);
        rq.respond(Response::new(a.code.into(), a.head, a.body, Some(0), None))
    }

    /// Who is asking and what they may do. The panel cookie is not enough here, so a foreign site can do nothing
    /// this way.
    fn dav_scope(&self, rq: &Request) -> Res<Scope> {
        let ask = || Refuse(401, "enter the e-mail and password of your account, or a separate password created in the panel, on the \"Account\" page".into());
        let given = find(rq, "Authorization").ok_or_else(ask)?;
        let pair = given.split_once(' ').filter(|x| x.0.eq_ignore_ascii_case("basic")).and_then(|x| base64::engine::general_purpose::STANDARD.decode(x.1.trim()).ok());
        let pair = pair.and_then(|b| String::from_utf8(b).ok()).unwrap_or_default();
        let (email, password) = pair.split_once(':').unwrap_or_default();
        let (user, perms, via) = if let Some((user, access)) = self.sh.accounts.dav_user(email, password)? {
            (user, if access.read_only { may::VIEW | may::DOWNLOAD } else { may::ALL }, format!("WebDAV · {}", access.name))
        } else if let Some(user) = self.by_account_password(email, password)? {
            (user, may::ALL, "WebDAV".into())
        } else {
            // Cools down badly configured programs.
            std::thread::sleep(Duration::from_millis(500));
            return Err(ask());
        };
        Ok(Scope { space: self.sh.space(&user.space)?, owner: user.clone(), user: Some(user), link: None, perms, folder: None, roots: vec![], via: Some(via) })
    }

    fn by_account_password(&self, email: &str, password: &str) -> Res<Option<User>> {
        let email = email.trim().to_lowercase();
        if email.is_empty() || password.is_empty() {
            return Ok(None);
        }
        let Known(marks, done) = &self.known;
        let mut g = marks.lock().unwrap();
        let key = *g.key.get_or_insert_with(util::random);
        let mark = blake3::keyed_hash(&key, format!("{email}\0{password}").as_bytes());
        let hash = loop {
            // Asked every time, so a changed password and a blocked account work at once.
            let (_, _, hash, user) = self.sh.accounts.secrets(&email)?;
            // The hash of an unknown address is different every time, and such addresses are to look like the known ones.
            let hash = if user.is_some() { hash } else { [0; 32] };
            if let Some(u) = user.filter(|u| g.good.get(&u.id) == Some(&(hash, mark))) {
                return Ok(Some(u));
            }
            if g.bad.get(&mark) == Some(&hash) {
                return Ok(None);
            }
            if g.now.insert(email.clone()) {
                break hash;
            }
            g = done.wait(g).unwrap();
        };
        drop(g);
        // Counted apart from the panel: a drive with an old password must not lock its owner out of the panel.
        let r = self.sh.tries.guard(&format!("drive {email}"), || self.sh.accounts.check_password(&email, password));
        let mut g = marks.lock().unwrap();
        g.now.remove(&email);
        match &r {
            Ok(Some(u)) => {
                g.good.insert(u.id, (hash, mark));
            }
            Ok(None) => {
                if g.bad.len() >= 1000 {
                    g.bad.clear();
                }
                g.bad.insert(mark, hash);
            }
            Err(_) => {}
        }
        done.notify_all();
        r.or_else(|e| refuse(429, &format!("{e:#}")))
    }

    fn target(&self, s: &Scope, rel: &str) -> Result<Target> {
        let meta = &s.space.meta;
        if rel.is_empty() {
            return Ok(Target { path: String::new(), entry: Some((0, Content { kind: Kind::Dir, size: 0, mtime: 0, chunks: vec![] })) });
        }
        if let Some((path, rev, c)) = meta.find(rel)? {
            return Ok(Target { path, entry: Some((rev, c)) });
        }
        let (dir, name) = split(rel);
        let dir = if dir.is_empty() { None } else { meta.find(dir)? };
        Ok(Target { path: dir.map_or(rel.to_string(), |d| format!("{}/{name}", d.0)), entry: None })
    }

    fn there(&self, s: &Scope, rel: &str) -> Res<(String, u64, Content)> {
        let t = self.target(s, rel)?;
        t.entry.map(|(rev, c)| (t.path, rev, c)).ok_or(Refuse(404, "there is no such file".into()))
    }

    /// May something new be created in this place?
    fn may_create(&self, s: &Scope, path: &str) -> Res<()> {
        let (dir, name) = split(path);
        if name.is_empty() || name.len() > 250 || !util::windows_name(name) || crate::client::ignored(name) {
            return refuse(403, "this name cannot be used");
        }
        if !dir.is_empty() && !s.space.meta.is_dir(dir)? {
            return refuse(409, "the parent folder does not exist");
        }
        s.need(&self.sh, dir, may::UPLOAD).map(|_| ())
    }

    /// Refuses when another program holds a lock. `deep`: the change also covers the contents of the folder.
    fn unlocked_for(&self, rq: &Request, s: &Scope, path: &str, deep: bool) -> Res<()> {
        let mine = [find(rq, "If"), find(rq, "Lock-Token")].map(Option::unwrap_or_default).concat();
        let p = path.to_lowercase();
        let mut g = self.locks.lock().unwrap();
        g.retain(|l| l.until > Instant::now());
        let hit = g.iter().filter(|l| l.space == s.space.name).any(|l| {
            let q = l.path.to_lowercase();
            (p == q || l.deep && within(&p, &q) || deep && within(&q, &p)) && !mine.contains(&l.token)
        });
        if hit { refuse(423, "another program is editing this file now") } else { Ok(()) }
    }

    fn drop_locks(&self, s: &Scope, path: &str) {
        self.locks.lock().unwrap().retain(|l| l.space != s.space.name || !within(&l.path, path));
    }

    fn dav_commit(&self, s: &Scope, ops: &[Op]) -> Res<()> {
        match self.sh.commit(&s.space, &Mount::default(), &s.device(), ops, s.own_room()?)? {
            Resp::Committed { results, .. } if results.contains(&OpResult::Denied) => refuse(403, "you are not allowed to do that"),
            Resp::Committed { results, .. } if results.contains(&OpResult::Full) => refuse(507, "there is not enough space on the server"),
            Resp::Committed { results, .. } if !results.contains(&OpResult::Conflict) => Ok(()),
            _ => refuse(409, "something has just changed here; try again"),
        }
    }

    fn dav_answer(&self, rq: &mut Request) -> Res<Answer> {
        let method = rq.method().to_string();
        let url = rq.url().split(['?', '#']).next().unwrap_or("").to_string();
        let s = self.dav_scope(rq)?;
        let rel = relative(&url)?;
        if s.perms & may::EDIT == 0 && !matches!(method.as_str(), "OPTIONS" | "PROPFIND" | "GET" | "HEAD") {
            return refuse(403, "this password allows only reading");
        }
        match method.as_str() {
            "OPTIONS" => Ok(Answer::empty(200).with("DAV", "1, 2").with("MS-Author-Via", "DAV").with("Allow", METHODS)),
            "PROPFIND" => self.dav_list(rq, &s, &rel),
            "PROPPATCH" => self.dav_props(rq, &s, &rel),
            "GET" | "HEAD" => self.dav_get(rq, &s, &rel),
            "PUT" => self.dav_put(rq, &s, &rel),
            "MKCOL" => {
                if rq.body_length().is_some_and(|n| n > 0) {
                    return refuse(415, "a folder is created without content");
                }
                let t = self.target(&s, &rel)?;
                if t.entry.is_some() {
                    return refuse(405, "something with this name is already here");
                }
                self.may_create(&s, &t.path)?;
                self.unlocked_for(rq, &s, &t.path, false)?;
                self.dav_commit(&s, &[Op { path: t.path, base: 0, content: Some(Content { kind: Kind::Dir, size: 0, mtime: 0, chunks: vec![] }) }])?;
                Ok(Answer::empty(201))
            }
            "DELETE" => {
                let (path, ..) = self.there(&s, &rel)?;
                s.need(&self.sh, &path, may::EDIT)?;
                // Deleting somebody else's folder would mean giving it up; that is done in the panel.
                if path.is_empty() || self.sh.rooms(&s.space, &Mount::default())?.iter().any(|z| z.0 == path) {
                    return refuse(403, "this folder cannot be deleted here");
                }
                self.unlocked_for(rq, &s, &path, true)?;
                self.dav_commit(&s, &s.space.meta.delete_ops(&path)?)?;
                self.drop_locks(&s, &path);
                Ok(Answer::empty(204))
            }
            "COPY" | "MOVE" => self.dav_move(rq, &s, &rel, method == "MOVE"),
            "LOCK" => self.dav_lock(rq, &s, &rel),
            "UNLOCK" => {
                let (given, mut g) = (find(rq, "Lock-Token").unwrap_or(""), self.locks.lock().unwrap());
                let before = g.len();
                g.retain(|l| l.space != s.space.name || !given.contains(&l.token));
                if g.len() < before { Ok(Answer::empty(204)) } else { refuse(409, "there is no such lock") }
            }
            _ => Ok(Answer::empty(405).with("Allow", METHODS)),
        }
    }

    fn describe(&self, s: &Scope, path: &str, c: &Content, top: bool) -> Result<String> {
        let dir = c.kind == Kind::Dir;
        let mut o = format!("<D:response><D:href>{}</D:href><D:propstat><D:prop><D:displayname>{}</D:displayname>", href(path, dir), escape(if path.is_empty() { "Broccolino" } else { split(path).1 }));
        if dir {
            o.push_str("<D:resourcetype><D:collection/></D:resourcetype>");
            if top {
                let _ = write!(o, "<D:quota-used-bytes>{}</D:quota-used-bytes>", s.space.meta.used()?);
                if let Some(n) = s.room(&self.sh, path)? {
                    let _ = write!(o, "<D:quota-available-bytes>{n}</D:quota-available-bytes>");
                }
            }
        } else {
            let _ = write!(o, "<D:resourcetype/><D:getcontentlength>{}</D:getcontentlength><D:getetag>{}</D:getetag><D:getcontenttype>{}</D:getcontenttype>", c.size, escape(&etag(c)), image(path).unwrap_or("application/octet-stream"));
        }
        if let Some(t) = http_date(c.mtime) {
            let _ = write!(o, "<D:getlastmodified>{t}</D:getlastmodified>");
        }
        o.push_str("<D:supportedlock><D:lockentry><D:lockscope><D:exclusive/></D:lockscope><D:locktype><D:write/></D:locktype></D:lockentry></D:supportedlock><D:lockdiscovery>");
        for l in self.locks.lock().unwrap().iter().filter(|l| l.space == s.space.name && l.path == path && l.until > Instant::now()) {
            o.push_str(&active_lock(l));
        }
        o.push_str("</D:lockdiscovery></D:prop><D:status>HTTP/1.1 200 OK</D:status></D:propstat></D:response>");
        Ok(o)
    }

    fn dav_list(&self, rq: &Request, s: &Scope, rel: &str) -> Res<Answer> {
        let (path, _, c) = self.there(s, rel)?;
        let depth = find(rq, "Depth").unwrap_or("infinity");
        if depth != "0" && depth != "1" {
            // The whole tree at once may have hundreds of thousands of files.
            return Ok(Answer::xml(403, "<D:error xmlns:D=\"DAV:\"><D:propfind-finite-depth/></D:error>"));
        }
        let mut o = String::from("<D:multistatus xmlns:D=\"DAV:\">");
        o.push_str(&self.describe(s, &path, &c, true)?);
        if depth == "1" && c.kind == Kind::Dir {
            for (n, c) in s.space.meta.list(&path)?.unwrap_or_default() {
                o.push_str(&self.describe(s, &if path.is_empty() { n } else { format!("{path}/{n}") }, &c, false)?);
            }
        }
        o.push_str("</D:multistatus>");
        Ok(Answer::xml(207, &o))
    }

    /// We do not store extra properties. Windows uses them to set dates after every write and reports an error if
    /// refused, so we accept those without any effect.
    fn dav_props(&self, rq: &mut Request, s: &Scope, rel: &str) -> Res<Answer> {
        let (path, _, c) = self.there(s, rel)?;
        self.unlocked_for(rq, s, &path, false)?;
        let mut body = String::new();
        rq.as_reader().take(1 << 20).read_to_string(&mut body)?;
        let mut o = format!("<D:multistatus xmlns:D=\"DAV:\"><D:response><D:href>{}</D:href>", href(&path, c.kind == Kind::Dir));
        for (ns, name) in asked_props(&body) {
            let status = if ns == "urn:schemas-microsoft-com:" { "200 OK" } else { "403 Forbidden" };
            if name.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c)) && !name.is_empty() {
                let _ = write!(o, "<D:propstat><D:prop><x:{name} xmlns:x=\"{}\"/></D:prop><D:status>HTTP/1.1 {status}</D:status></D:propstat>", escape(&ns));
            }
        }
        o.push_str("</D:response></D:multistatus>");
        Ok(Answer::xml(207, &o))
    }

    fn dav_get(&self, rq: &Request, s: &Scope, rel: &str) -> Res<Answer> {
        let (path, _, c) = self.there(s, rel)?;
        if c.kind == Kind::Dir {
            return Ok(Answer::new(405, "text/plain; charset=utf-8", "This is the address of a WebDAV network drive. Enter it in a program that supports such drives.".into()).with("Allow", METHODS));
        }
        s.need(&self.sh, &path, may::DOWNLOAD)?;
        let tag = etag(&c);
        let mut a = Answer::empty(200).with("ETag", &tag).with("Accept-Ranges", "bytes");
        // Always as a download: an HTML page from the drive must not work under the panel's address.
        a = a.with("Content-Type", image(&path).unwrap_or("application/octet-stream")).with("Content-Disposition", &attachment(split(&path).1));
        if let Some(t) = http_date(c.mtime) {
            a = a.with("Last-Modified", &t);
        }
        if find(rq, "If-None-Match").is_some_and(|h| h.contains(&tag)) {
            a.code = 304;
            return Ok(a);
        }
        let part = find(rq, "Range").filter(|_| find(rq, "If-Range").is_none_or(|h| h == tag)).map_or(Ok(None), |h| range(h, c.size));
        let (from, to) = match part {
            Err(()) => return Ok(Answer::empty(416).with("Content-Range", &format!("bytes */{}", c.size))),
            Ok(Some((x, y))) => {
                a.code = 206;
                a = a.with("Content-Range", &format!("bytes {x}-{}/{}", y - 1, c.size));
                (x, y)
            }
            Ok(None) => (0, c.size),
        };
        self.hold(std::iter::once(&c))?;
        a.size = to - from;
        a.body = Box::new(Blocks::part(self.sh.clone(), c.chunks, from, to)?);
        Ok(a)
    }

    fn dav_put(&self, rq: &mut Request, s: &Scope, rel: &str) -> Res<Answer> {
        let t = self.target(s, rel)?;
        if t.dir() {
            return refuse(405, "there is a folder in this place");
        }
        match &t.entry {
            Some(_) => {
                s.need(&self.sh, &t.path, may::EDIT)?;
            }
            None => self.may_create(s, &t.path)?,
        }
        self.unlocked_for(rq, s, &t.path, false)?;
        let tag = t.entry.as_ref().map(|e| etag(&e.1));
        let ok = |h: &str| h.trim() == "*" && tag.is_some() || tag.as_ref().is_some_and(|t| h.contains(t));
        if find(rq, "If-Match").is_some_and(|h| !ok(h)) || find(rq, "If-None-Match").is_some_and(ok) {
            return refuse(412, "this file has changed in the meantime");
        }
        let (base, old) = t.entry.as_ref().map_or((0, 0), |e| (e.0, e.1.size));
        let room = s.room(&self.sh, &t.path)?.map_or(1 << 42, |r| r.saturating_add(old));
        let full = || Refuse(507, "there is not enough space on the server".into());
        let expected = rq.body_length().map(|n| n as u64);
        if expected.is_some_and(|n| n > room) {
            return Err(full());
        }
        let time = find(rq, "X-OC-Mtime").and_then(|t| t.split('.').next()?.parse::<i64>().ok()).filter(|t| (0..=crate::accounts::now() + 86400).contains(t));
        let mut c = self.sh.receive_file(&s.space, rq.as_reader(), room)?.ok_or_else(full)?;
        // An interrupted upload must not save half a file.
        if expected.is_some_and(|n| n != c.size) {
            return refuse(400, "the upload was interrupted");
        }
        if let Some(t) = time {
            c.mtime = t * 1_000_000_000;
        }
        let tag = etag(&c);
        self.dav_commit(s, &[Op { path: t.path, base, content: Some(c) }])?;
        let a = Answer::empty(if base == 0 { 201 } else { 204 }).with("ETag", &tag);
        Ok(if time.is_some() { a.with("X-OC-Mtime", "accepted") } else { a })
    }

    fn dav_move(&self, rq: &Request, s: &Scope, rel: &str, moving: bool) -> Res<Answer> {
        let meta = &s.space.meta;
        let (from, _, c) = self.there(s, rel)?;
        let given = find(rq, "Destination").unwrap_or("");
        // Behind a proxy the name and the protocol may differ, only the path counts.
        let path = given.split_once("://").map_or(given, |x| x.1.find('/').map_or("", |i| &x.1[i..]));
        let want = relative(path)?;
        let mut t = self.target(s, &want)?;
        if t.path.to_lowercase() == from.to_lowercase() {
            // A change of letter case only.
            let (dir, name) = (split(&from).0, split(&want).1);
            t = Target { path: if dir.is_empty() { name.into() } else { format!("{dir}/{name}") }, entry: None };
        }
        if from.is_empty() || t.path == from || within(&t.path, &from) || within(&from, &t.path) {
            return refuse(403, "it cannot be moved to this place");
        }
        if moving {
            self.unlocked_for(rq, s, &from, true)?;
        }
        let mut ops = Vec::new();
        if t.entry.is_some() {
            if find(rq, "Overwrite").is_some_and(|o| o.eq_ignore_ascii_case("F")) {
                return refuse(412, "something with this name is already here");
            }
            s.need(&self.sh, &t.path, may::EDIT)?;
            if self.sh.rooms(&s.space, &Mount::default())?.iter().any(|z| within(&z.0, &t.path)) {
                return refuse(403, "this folder cannot be replaced");
            }
            ops.extend(meta.delete_ops(&t.path)?);
        }
        self.may_create(s, &t.path)?;
        self.unlocked_for(rq, s, &t.path, true)?;
        let deep = moving || find(rq, "Depth") != Some("0");
        ops.extend(self.relocate(s, &[(from.clone(), c, t.path.clone())], moving, deep)?);
        self.dav_commit(s, &ops)?;
        if moving {
            self.drop_locks(s, &from);
        }
        Ok(Answer::empty(if t.entry.is_some() { 204 } else { 201 }))
    }

    fn dav_lock(&self, rq: &mut Request, s: &Scope, rel: &str) -> Res<Answer> {
        let secs = find(rq, "Timeout").and_then(|t| t.split(',').find_map(|x| x.trim().strip_prefix("Second-")?.parse::<u64>().ok())).unwrap_or(3600).clamp(60, 3600);
        let until = Instant::now() + Duration::from_secs(secs);
        let mut body = Vec::new();
        rq.as_reader().take(1 << 20).read_to_end(&mut body)?;
        let done = |code, l: &Lock| Ok(Answer::xml(code, &format!("<D:prop xmlns:D=\"DAV:\"><D:lockdiscovery>{}</D:lockdiscovery></D:prop>", active_lock(l))).with("Lock-Token", &format!("<{}>", l.token)));
        if body.is_empty() {
            // An extension of an earlier lock.
            let given = find(rq, "If").unwrap_or("");
            let mut g = self.locks.lock().unwrap();
            let Some(l) = g.iter_mut().find(|l| l.space == s.space.name && l.until > Instant::now() && given.contains(&l.token)) else { return refuse(412, "this lock has expired") };
            l.until = until;
            return done(200, l);
        }
        let t = self.target(s, rel)?;
        let deep = t.dir() && find(rq, "Depth") != Some("0");
        self.unlocked_for(rq, s, &t.path, deep)?;
        let fresh = t.entry.is_none();
        if fresh {
            self.may_create(s, &t.path)?;
            let empty = Content { kind: Kind::File, size: 0, mtime: chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0), chunks: vec![] };
            self.dav_commit(s, &[Op { path: t.path.clone(), base: 0, content: Some(empty) }])?;
        } else {
            s.need(&self.sh, &t.path, may::EDIT)?;
        }
        let r = util::random::<16>();
        let h = util::to_hex(&r);
        let token = format!("opaquelocktoken:{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..]);
        let l = Lock { space: s.space.name.clone(), path: t.path, deep, token, until };
        let a = done(if fresh { 201 } else { 200 }, &l);
        let mut g = self.locks.lock().unwrap();
        if g.len() >= MAX_LOCKS {
            return refuse(503, "too many locks at once");
        }
        g.push(l);
        a
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_and_ranges() {
        assert_eq!(relative("/dav/a%20b/%C5%BC/").ok().unwrap(), "a b/ż");
        assert_eq!(relative("/dav").ok().unwrap(), "");
        for bad in ["/davx", "/dav/../x", "/dav/a/%2e%2e/b", "/dav/%ff"] {
            assert!(relative(bad).is_err(), "{bad}");
        }
        assert_eq!(href("a b/ż", true), "/dav/a%20b/%C5%BC/");
        assert_eq!((range("bytes=0-3", 10), range("bytes=8-", 10), range("bytes=-3", 10), range("bytes=5-99", 10)), (Ok(Some((0, 4))), Ok(Some((8, 10))), Ok(Some((7, 10))), Ok(Some((5, 10)))));
        assert_eq!((range("bytes=10-", 10), range("bytes=-0", 10), range("bytes=1-2,4-5", 10), range("x", 10)), (Err(()), Err(()), Ok(None), Ok(None)));
    }

    #[test]
    fn property_names() {
        let v = asked_props("<?xml version=\"1.0\"?><D:propertyupdate xmlns:D=\"DAV:\" xmlns:Z=\"urn:schemas-microsoft-com:\"><D:set><D:prop><Z:Win32LastModifiedTime>x</Z:Win32LastModifiedTime><a xmlns='u'><b/></a><Z:c/></D:prop></D:set></D:propertyupdate>");
        let v: Vec<(&str, &str)> = v.iter().map(|x| (x.0.as_str(), x.1.as_str())).collect();
        assert_eq!(v, [("urn:schemas-microsoft-com:", "Win32LastModifiedTime"), ("u", "a"), ("urn:schemas-microsoft-com:", "c")]);
        assert!(asked_props("<<prop><//").len() < 3);
    }
}
