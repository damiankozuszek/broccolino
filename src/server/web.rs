//! The web panel: files, versions and the trash of the signed-in user, their account and the administration. A
//! separate port.
use super::*;
use crate::accounts::{self, Mail, User};
use crate::i18n::{self, Lang};
use crate::look::{self, Brand, PLACES};
use crate::palette;
use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use tiny_http::{Header, Method, Request, Response};

const COOKIE: &str = "broccolino";
const SESSION: Duration = Duration::from_secs(30 * 86400);
/// How long a link for setting a password works: one ordered by oneself and one from an administrator.
const RESET_SECS: i64 = 3600;
const INVITE_SECS: i64 = 7 * 86400;
const MAX_REQUESTS: usize = 64;

pub struct Panel {
    pub(super) sh: Arc<Shared>,
    /// Signed-in browsers by the hashes of the cookies issued.
    sessions: Mutex<HashMap<blake3::Hash, Login>>,
    /// When a link was last sent to a given address.
    mailed: Mutex<HashMap<String, Instant>>,
    busy: AtomicUsize,
    /// File selections prepared for download.
    pub(super) picks: Mutex<HashMap<String, files::Pick>>,
    pub(super) locks: Mutex<Vec<dav::Lock>>,
    pub(super) known: dav::Known,
    pub(super) searching: Mutex<()>,
    pub(super) sheets: sheets::Sheets,
    pub(super) transfers: transfers::Transfers,
}

#[derive(Clone, Copy)]
struct Login {
    user: i64,
    used: Instant,
    /// A window opened by the program on a computer: it has access to the files, but not to the account or the
    /// administration, because the device key alone does not give it either. Disconnecting the device closes its
    /// windows too.
    window: Option<Option<[u8; 16]>>,
}

/// A refusal: the HTTP code and a message for the user.
pub(super) struct Refuse(pub u16, pub String);
pub(super) type Reply = std::result::Result<Value, Refuse>;

impl<E: Into<anyhow::Error>> From<E> for Refuse {
    fn from(e: E) -> Refuse {
        Refuse(500, format!("{:#}", e.into()))
    }
}

pub(super) fn refuse<T>(code: u16, text: &str) -> std::result::Result<T, Refuse> {
    Err(Refuse(code, text.into()))
}

pub(super) fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k, v).unwrap()
}

fn local_address(ip: std::net::IpAddr) -> bool {
    match ip.to_canonical() {
        // 100.64.0.0/10 belongs to private networks like Tailscale.
        std::net::IpAddr::V4(a) => a.is_private() || a.is_loopback() || a.is_link_local() || a.octets()[0] == 100 && a.octets()[1] & 0xc0 == 64,
        std::net::IpAddr::V6(a) => a.is_loopback() || a.is_unique_local() || a.is_unicast_link_local(),
    }
}

/// Whether a host is typed the way it is in one's own network: a local IP address or a name that the internet does not know.
fn local_host(host: &str) -> bool {
    if let Ok(a) = host.parse::<std::net::SocketAddr>() {
        return local_address(a.ip());
    }
    let name = host.split(':').next().unwrap_or("").to_ascii_lowercase();
    if let Ok(ip) = host.trim_matches(['[', ']']).parse().or_else(|_| name.parse()) {
        return local_address(ip);
    }
    !name.is_empty() && (!name.contains('.') || [".local", ".lan", ".home", ".internal", ".home.arpa"].iter().any(|e| name.ends_with(e)))
}

/// The browser is in the network of the server. Behind a proxy its headers have to say the same.
fn from_own_network(rq: &Request) -> bool {
    let through = rq.headers().iter().filter(|h| ["x-forwarded-for", "x-real-ip", "cf-connecting-ip", "forwarded"].iter().any(|n| h.field.as_str().as_str().eq_ignore_ascii_case(n)));
    rq.remote_addr().is_some_and(|a| local_address(a.ip()))
        && find(rq, "Host").is_some_and(local_host)
        && through.flat_map(|h| h.value.as_str().split(',')).all(|a| a.trim().parse().is_ok_and(local_address))
}

/// The language chosen in the panel, or else the one the browser asks for.
pub(super) fn lang(rq: &Request) -> Lang {
    let chosen = find(rq, "Cookie").and_then(|c| c.split(';').find_map(|c| c.trim().strip_prefix("lang="))).and_then(Lang::from_code);
    chosen.unwrap_or_else(|| Lang::from_header(find(rq, "Accept-Language").unwrap_or("")))
}

/// The names of devices in an answer, or in every item of a list.
fn translate_devices(v: &mut Value, lang: Lang) {
    match v {
        Value::Array(a) => a.iter_mut().for_each(|v| translate_devices(v, lang)),
        Value::Object(o) => {
            if let Some(Value::String(d)) = o.get_mut("device") {
                *d = lang.device(d);
            }
            if let Some(items) = o.get_mut("items") {
                translate_devices(items, lang);
            }
        }
        _ => {}
    }
}

/// Libraries for viewing documents, packed with gzip; tools/editor/build.py assembles them.
const LIBRARY: &[(&str, &[u8])] = &[
    ("/pdf/FoxitDingbats.pfb", include_bytes!("panel/lib/FoxitDingbats.pfb.gz")),
    ("/pdf/FoxitFixed.pfb", include_bytes!("panel/lib/FoxitFixed.pfb.gz")),
    ("/pdf/FoxitFixedBold.pfb", include_bytes!("panel/lib/FoxitFixedBold.pfb.gz")),
    ("/pdf/FoxitFixedBoldItalic.pfb", include_bytes!("panel/lib/FoxitFixedBoldItalic.pfb.gz")),
    ("/pdf/FoxitFixedItalic.pfb", include_bytes!("panel/lib/FoxitFixedItalic.pfb.gz")),
    ("/pdf/FoxitSerif.pfb", include_bytes!("panel/lib/FoxitSerif.pfb.gz")),
    ("/pdf/FoxitSerifBold.pfb", include_bytes!("panel/lib/FoxitSerifBold.pfb.gz")),
    ("/pdf/FoxitSerifBoldItalic.pfb", include_bytes!("panel/lib/FoxitSerifBoldItalic.pfb.gz")),
    ("/pdf/FoxitSerifItalic.pfb", include_bytes!("panel/lib/FoxitSerifItalic.pfb.gz")),
    ("/pdf/FoxitSymbol.pfb", include_bytes!("panel/lib/FoxitSymbol.pfb.gz")),
    ("/pdf/LiberationSans-Bold.ttf", include_bytes!("panel/lib/LiberationSans-Bold.ttf.gz")),
    ("/pdf/LiberationSans-BoldItalic.ttf", include_bytes!("panel/lib/LiberationSans-BoldItalic.ttf.gz")),
    ("/pdf/LiberationSans-Italic.ttf", include_bytes!("panel/lib/LiberationSans-Italic.ttf.gz")),
    ("/pdf/LiberationSans-Regular.ttf", include_bytes!("panel/lib/LiberationSans-Regular.ttf.gz")),
    ("/docx/docx-preview.js", include_bytes!("panel/lib/docx-preview.js.gz")),
    ("/pdf/jbig2_nowasm_fallback.js", include_bytes!("panel/lib/jbig2_nowasm_fallback.js.gz")),
    ("/docx/jszip.js", include_bytes!("panel/lib/jszip.js.gz")),
    ("/pdf/openjpeg_nowasm_fallback.js", include_bytes!("panel/lib/openjpeg_nowasm_fallback.js.gz")),
    ("/pdf/pdf.mjs", include_bytes!("panel/lib/pdf.mjs.gz")),
    ("/pdf/pdf.worker.mjs", include_bytes!("panel/lib/pdf.worker.mjs.gz")),
];

/// Headers of every answer: the browser will not run anything from outside the panel.
pub(super) fn common() -> Vec<Header> {
    vec![
        header("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob:; font-src 'self'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'"),
        header("X-Content-Type-Options", "nosniff"),
        header("Referrer-Policy", "no-referrer"),
        header("Cache-Control", "no-store"),
    ]
}

pub(super) fn find<'a>(rq: &'a Request, name: &str) -> Option<&'a str> {
    rq.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str())
}

pub(super) fn decode(s: &str) -> Option<String> {
    let (b, mut out, mut i) = (s.as_bytes(), Vec::with_capacity(s.len()), 0);
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// A name in a download header, written so that no character leaves its field.
pub(super) fn attachment(name: &str) -> String {
    let enc: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("attachment; filename*=UTF-8''{enc}")
}

/// Reads the rest of a refused request. An answer sent while the browser is still sending would break the
/// connection, and instead of the reason the browser would see a network error and try again from the start.
pub(super) fn drain(rq: &mut Request) {
    if find(rq, "Expect").is_some() {
        return; // this program waits for permission before sending the data
    }
    let _ = std::io::copy(&mut rq.as_reader().take(64 << 20), &mut std::io::sink());
}

fn respond(rq: Request, kind: &str, body: &[u8]) -> std::io::Result<()> {
    let mut h = common();
    h.push(header("Content-Type", kind));
    rq.respond(Response::new(200.into(), h, body, Some(body.len()), None).with_chunked_threshold(usize::MAX))
}

fn send(sh: &Shared, rq: Request, f: files::File) -> std::io::Result<()> {
    // By default large answers go without a size: without a progress bar and without detecting a break.
    let r = Response::new(200.into(), f.head, f.body, usize::try_from(f.size).ok(), None);
    let at = rq.remote_addr().copied();
    rq.respond(r.with_chunked_threshold(usize::MAX)).inspect_err(|_| sh.cut(at))
}

/// The content of a file read from the packs chunk by chunk.
pub(super) struct Blocks {
    sh: Arc<Shared>,
    left: std::vec::IntoIter<ChunkRef>,
    cur: std::io::Cursor<Vec<u8>>,
}

impl Blocks {
    pub fn new(sh: Arc<Shared>, chunks: Vec<ChunkRef>) -> Blocks {
        Blocks { sh, left: chunks.into_iter(), cur: Default::default() }
    }

    /// Only the bytes from `from` to `to`. Earlier chunks are not read at all.
    pub fn part(sh: Arc<Shared>, mut chunks: Vec<ChunkRef>, from: u64, to: u64) -> std::io::Result<std::io::Take<Blocks>> {
        let (mut skip, mut n) = (from, 0);
        while n < chunks.len() && skip >= chunks[n].len as u64 {
            skip -= chunks[n].len as u64;
            n += 1;
        }
        let mut b = Blocks::new(sh, chunks.split_off(n));
        std::io::copy(&mut (&mut b).take(skip), &mut std::io::sink())?;
        Ok(b.take(to - from))
    }
}

impl Read for Blocks {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        loop {
            let n = self.cur.read(b)?;
            if n > 0 || b.is_empty() {
                return Ok(n);
            }
            let Some(c) = self.left.next() else { return Ok(0) };
            let raw = self.sh.store.get(&c.hash).and_then(chunk::unpack);
            self.cur = std::io::Cursor::new(raw.map_err(|e| {
                eprintln!("panel: {e:#}");
                std::io::Error::other(e)
            })?);
        }
    }
}

impl Panel {
    pub fn new(sh: Arc<Shared>) -> Panel {
        Panel { sh, sessions: Mutex::default(), mailed: Mutex::default(), busy: AtomicUsize::new(0), picks: Mutex::default(), locks: Mutex::default(), known: Default::default(), searching: Mutex::default(), sheets: Default::default(), transfers: Default::default() }
    }

    pub fn run(self: Arc<Self>, http: tiny_http::Server) {
        for rq in http.incoming_requests() {
            let p = self.clone();
            if p.busy.fetch_add(1, Relaxed) >= MAX_REQUESTS {
                p.busy.fetch_sub(1, Relaxed);
                let _ = rq.respond(Response::empty(503));
                continue;
            }
            std::thread::spawn(move || {
                let _ = p.handle(rq); // a broken connection is an everyday thing
                p.busy.fetch_sub(1, Relaxed);
            });
        }
    }

    fn handle(&self, mut rq: Request) -> std::io::Result<()> {
        let url = rq.url().to_string();
        let (path, query) = url.split_once('?').unwrap_or((&url, ""));
        if path.strip_prefix(dav::ROOT).is_some_and(|r| r.is_empty() || r.starts_with('/')) {
            return self.dav(rq);
        }
        if *rq.method() == Method::Options {
            return self.dav_options(rq);
        }
        if (path, rq.method()) == ("/lang.js", &Method::Get) {
            let body = (lang(&rq).script() + &self.brand_script() + include_str!("panel/lang.js")).into_bytes();
            let mut h = common();
            h.push(header("Content-Type", "text/javascript; charset=utf-8"));
            return rq.respond(Response::new(200.into(), h, &body[..], Some(body.len()), None).with_chunked_threshold(usize::MAX));
        }
        if (path, rq.method()) == ("/", &Method::Get) {
            return self.page(rq);
        }
        if let (Some(name), Method::Get) = (path.strip_prefix("/pic/"), rq.method()) {
            return self.picture(rq, name);
        }
        let asset: Option<(&str, &[u8])> = match path {
            "/app.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/app.js"))),
            "/broccoli.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/broccoli.js"))),
            "/look.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/look.js"))),
            "/share.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/share.js"))),
            "/search.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/search.js"))),
            "/move.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/move.js"))),
            "/photo.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/photo.js"))),
            "/formats.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/formats.js"))),
            "/transfers.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/transfers.js"))),
            "/window.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/window.js"))),
            "/view.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/view.js"))),
            "/theme.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/theme.js"))),
            "/app.css" => Some(("text/css; charset=utf-8", include_bytes!("panel/app.css"))),
            "/office.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/office.js"))),
            "/editor.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/editor.js.gz"))),
            "/LICENSES.txt" => Some(("text/plain; charset=utf-8", include_bytes!("panel/LICENSES.txt"))),
            "/icon.svg" => Some(("image/svg+xml", include_bytes!("panel/icon.svg"))),
            "/mono.woff2" => Some(("font/woff2", include_bytes!("panel/mono.woff2"))),
            "/mono-ext.woff2" => Some(("font/woff2", include_bytes!("panel/mono-ext.woff2"))),
            "/OFL.txt" => Some(("text/plain; charset=utf-8", include_bytes!("panel/OFL.txt"))),
            _ => LIBRARY.iter().find(|x| x.0 == path).map(|x| (if path.ends_with("js") { "text/javascript; charset=utf-8" } else { "application/octet-stream" }, x.1)),
        };
        let library = asset.is_some_and(|a| LIBRARY.iter().any(|x| std::ptr::eq(x.1, a.1)));
        if let (Some((kind, body)), Method::Get) = (asset, rq.method()) {
            let mut h = common();
            if kind == "font/woff2" || path == "/editor.js" || library {
                h.retain(|x| !x.field.equiv("Cache-Control"));
                h.push(header("Cache-Control", if query.is_empty() { "max-age=604800" } else { "max-age=31536000, immutable" }));
            }
            if path == "/editor.js" || library {
                h.push(header("Content-Encoding", "gzip")); // every browser the panel works in can do it
            }
            h.push(header("Content-Type", kind));
            let r = Response::new(200.into(), h, body, Some(body.len()), None);
            return rq.respond(r.with_chunked_threshold(usize::MAX));
        }
        let list: Vec<(String, String)> = query.split('&').filter_map(|p| p.split_once('=')).filter_map(|(k, v)| Some((decode(k)?, decode(v)?))).collect();
        let args: HashMap<String, String> = list.iter().cloned().collect();
        // An address from a link: the page with files, or the file itself right away.
        if let (Some(rest), Method::Get) = (path.strip_prefix("/s/"), rq.method()) {
            let mut parts = rest.splitn(3, '/');
            let (token, what, name) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
            let direct = match what {
                "get" | "open" => self.direct(&rq, token, what == "get", &decode(name).unwrap_or_default()).ok(),
                _ => None,
            };
            if let Some(f) = direct {
                return send(&self.sh, rq, f);
            }
            let mut h = common();
            if !what.is_empty() {
                // The link's page will explain what happened or ask for the password.
                let token: String = token.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                h.push(header("Location", &format!("/s/{token}")));
                return rq.respond(Response::new(303.into(), h, &b""[..], Some(0), None));
            }
            return self.page(rq);
        }
        if (path, rq.method()) == ("/brand.css", &Method::Get) {
            // With colours in the address it shows how they would look, before they are saved.
            let given = args.get("main").and_then(|c| palette::parse(c)).zip(args.get("tint").and_then(|c| palette::parse(c)));
            let colors = given.or_else(|| self.sh.look.brand().ok()?.colors()).filter(|_| !args.contains_key("none"));
            return respond(rq, "text/css; charset=utf-8", colors.map_or(String::new(), |c| palette::css(c.0, c.1)).as_bytes());
        }
        let mut extra = common();
        let token = args.get("link").map_or("", String::as_str);
        let file = match (path, rq.method()) {
            ("/api/download", Method::Get) => Some(self.scope(&rq, token).and_then(|s| {
                let paths = match args.get("pick") {
                    Some(id) => self.picked(&s, id)?,
                    None => vec![args.get("path").cloned().unwrap_or_default()],
                };
                let mut f = self.download(&s, &paths, args.get("rev").map(|r| r.parse()).transpose()?)?;
                if let Some(id) = args.get("track") {
                    // Without this nginx would collect the file on its side and the progress would run ahead of the
                    // download.
                    f.head.push(header("X-Accel-Buffering", "no"));
                    self.track(id, &mut f)?;
                }
                Ok(f)
            })),
            ("/api/view", Method::Get) => Some(self.scope(&rq, token).and_then(|s| {
                let n = |k: &str| args.get(k).map(|v| v.parse()).transpose();
                self.view(&s, args.get("path").map_or("", String::as_str), n("from")?.zip(n("len")?))
            })),
            ("/api/sheet", Method::Get) => Some(self.scope(&rq, token).and_then(|s| {
                fn n<T: std::str::FromStr>(args: &HashMap<String, String>, k: &str) -> files::Res<T> {
                    args.get(k).and_then(|v| v.parse().ok()).map_or_else(|| refuse(400, "this page could not be drawn"), Ok)
                }
                let part = sheets::Part { scale: n(&args, "scale")?, x: n(&args, "x")?, y: n(&args, "y")?, w: n(&args, "w")?, h: n(&args, "h")? };
                self.sheet(&s, args.get("path").map_or("", String::as_str), n(&args, "page")?, part)
            })),
            _ => None,
        };
        let r = match file {
            Some(Ok(f)) => return send(&self.sh, rq, f),
            Some(Err(e)) => Err(e),
            None if matches!(path, "/api/put" | "/api/part") && *rq.method() == Method::Put => {
                let r = if find(&rq, "X-Broccolino").is_none() {
                    refuse(403, "a request from outside the panel")
                } else {
                    self.scope(&rq, token).and_then(|s| match path {
                        "/api/put" => self.put(&mut rq, &s, &args),
                        _ => self.upload_part(&mut rq, &s, args.get("id").map_or("", String::as_str), args.get("n").and_then(|n| n.parse().ok()).unwrap_or(u64::MAX)),
                    })
                };
                if r.is_err() {
                    drain(&mut rq);
                }
                r
            }
            None => self.api(&mut rq, path, &args, &mut extra),
        };
        let (code, body) = match r {
            Ok(mut v) => {
                translate_devices(&mut v, lang(&rq));
                (200, v)
            }
            Err(Refuse(code, text)) => (code, json!({ "error": lang(&rq).tr(&text) })),
        };
        extra.push(header("Content-Type", "application/json; charset=utf-8"));
        let body = body.to_string().into_bytes();
        rq.respond(Response::new(code.into(), extra, &body[..], Some(body.len()), None))
    }

    /// The page of the panel with the name and the icon of this installation.
    fn page(&self, rq: Request) -> std::io::Result<()> {
        let (brand, pictures) = (self.sh.look.brand().unwrap_or_default(), self.sh.look.pictures().unwrap_or_default());
        let name = brand.title().replace('&', "&amp;").replace('<', "&lt;");
        let mut html = include_str!("panel/index.html").replacen("<title>Broccolino<", &format!("<title>{name}<"), 1);
        let [logo, _, icon] = pictures;
        if let Some(i) = icon.or(logo) {
            html = html.replacen("/icon.svg", &format!("/pic/{i}"), 1);
        }
        respond(rq, "text/html; charset=utf-8", html.as_bytes())
    }

    /// What the scripts of the panel have to know about the look of this installation.
    fn brand_script(&self) -> String {
        let b = self.sh.look.brand().unwrap_or_default();
        let [logo, logo_dark, icon] = self.sh.look.pictures().unwrap_or_default();
        let v = json!({ "name": b.name, "main": b.main, "tint": b.tint, "theme": b.theme, "logo": logo, "logo_dark": logo_dark, "icon": icon });
        format!("const BRAND = {v};\n")
    }

    fn picture(&self, rq: Request, name: &str) -> std::io::Result<()> {
        let found = self.sh.look.find(name).ok().flatten().filter(|p| p.1 || self.user(&rq).is_ok_and(|u| u.is_some()));
        let Some((data, _)) = found else { return rq.respond(Response::empty(404)) };
        let mut h = common();
        h.retain(|x| !x.field.equiv("Cache-Control"));
        h.extend([header("Cache-Control", "private, max-age=31536000, immutable"), header("Content-Type", "image/png")]);
        rq.respond(Response::new(200.into(), h, &data[..], Some(data.len()), None).with_chunked_threshold(usize::MAX))
    }

    /// A text for an e-mail, with the name of this installation in place of ours.
    fn named(&self, text: String, values: &[&str]) -> Result<String> {
        Ok(i18n::put(&text.replace(look::NAME, self.sh.look.brand()?.title()), &values.iter().map(|v| v.to_string()).collect::<Vec<_>>()))
    }

    fn token(rq: &Request) -> Option<blake3::Hash> {
        let c = find(rq, "Cookie")?.split(';').find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))?;
        Some(blake3::hash(c.as_bytes()))
    }

    /// The signed-in user. The account is read from the database every time, so blocking it or taking rights away
    /// works at once.
    pub(super) fn user(&self, rq: &Request) -> Result<Option<User>> {
        let Some(t) = Self::token(rq) else { return Ok(None) };
        let l = match self.sessions.lock().unwrap().get_mut(&t) {
            Some(l) if l.used.elapsed() < SESSION => {
                l.used = Instant::now();
                *l
            }
            _ => return Ok(None),
        };
        if let Some(Some(d)) = l.window {
            if self.sh.accounts.device(&d)?.is_none() {
                return Ok(None);
            }
        }
        Ok(self.sh.accounts.get(l.user)?.filter(|u| !u.blocked))
    }

    /// Is this a window opened by the program and not a signed-in browser?
    fn is_window(&self, rq: &Request) -> bool {
        Self::token(rq).is_some_and(|t| self.sessions.lock().unwrap().get(&t).is_some_and(|l| l.window.is_some()))
    }

    fn space(&self, u: &User) -> Result<Arc<Space>> {
        self.sh.space(&u.space)
    }

    fn cookie(rq: &Request, value: &str, age: u64) -> Header {
        let secure = if find(rq, "X-Forwarded-Proto") == Some("https") { "; Secure" } else { "" };
        header("Set-Cookie", &format!("{COOKIE}={value}; Path=/; Max-Age={age}; HttpOnly; SameSite=Strict{secure}"))
    }

    fn open_session(&self, rq: &Request, user: i64, window: Option<Option<[u8; 16]>>, extra: &mut Vec<Header>) {
        let t = util::to_hex(&util::random::<32>());
        let mut s = self.sessions.lock().unwrap();
        s.retain(|_, l| l.used.elapsed() < SESSION);
        s.insert(blake3::hash(t.as_bytes()), Login { user, used: Instant::now(), window });
        extra.push(Self::cookie(rq, &t, SESSION.as_secs()));
    }

    /// A new password invalidates all previous sign-ins to the panel.
    fn set_password(&self, user: i64, password: &str) -> Result<()> {
        self.sh.accounts.set_password(user, password)?;
        self.sessions.lock().unwrap().retain(|_, l| l.user != user);
        Ok(())
    }

    /// On a new, empty server the first person in its own network creates the administrator account without the key. From
    /// the internet a stranger could be faster, and files that are already here must not go to just anybody.
    fn open_setup(&self, rq: &Request) -> Result<bool> {
        let new = self.sh.accounts.owner()?.is_none() && !self.sh.data.join("panel.json").exists() && self.sh.space("")?.meta.last("")? == 0;
        Ok(new && from_own_network(rq))
    }

    /// The server key, or the panel password from before accounts existed.
    fn is_server_owner(&self, secret: &str) -> Result<bool> {
        if util::parse_key(secret).is_ok_and(|k| blake3::hash(&k) == blake3::hash(&self.sh.key)) {
            return Ok(true);
        }
        let old = self.sh.data.join("panel.json");
        if !old.exists() || self.sh.accounts.owner()?.is_some() {
            return Ok(false);
        }
        let v: Value = serde_json::from_slice(&std::fs::read(&old)?)?;
        let bytes = |k: &str| -> Option<Vec<u8>> {
            let s = v[k].as_str()?;
            (0..s.len() / 2).map(|i| u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()).collect()
        };
        let hash: Option<[u8; 32]> = bytes("hash").and_then(|h| h.try_into().ok());
        let (Some(salt), Some(hash), Some(n)) = (bytes("salt"), hash, v["iterations"].as_u64()) else { bail!("damaged panel.json file") };
        Ok(blake3::Hash::from(accounts::stretch(secret, &salt, n as u32)) == blake3::Hash::from(hash))
    }

    /// Requests that do not need signing in. `None`: this is not one of them.
    fn open_api(&self, rq: &Request, path: &str, body: &Value, extra: &mut Vec<Header>) -> std::result::Result<Option<Value>, Refuse> {
        let text = |k: &str| body[k].as_str().unwrap_or("");
        let acc = &self.sh.accounts;
        let password = || accounts::password_rules(text("password")).map_err(|e| Refuse(400, e.to_string()));
        let tried = |r: Result<Option<User>>, wrong: &str| match r {
            Ok(Some(u)) => Ok(u),
            Ok(None) => refuse(403, wrong),
            Err(e) => refuse(429, &format!("{e:#}")),
        };
        match path {
            // The first administrator account, and later recovering it with the server key.
            "/api/setup" => {
                password()?;
                let owner = acc.owner()?;
                let email = match &owner {
                    Some(u) => u.email.clone(),
                    None => accounts::email(text("email")).map_err(|e| Refuse(400, e.to_string()))?,
                };
                let u = tried(
                    self.sh.tries.guard("server key", || {
                        Ok(if !self.open_setup(rq)? && !self.is_server_owner(text("key"))? {
                            None
                        } else if owner.is_some() {
                            acc.owner()?
                        } else {
                            Some(acc.create(&email, text("name"), true, None, true)?)
                        })
                    }),
                    "this is not the access key of this server",
                )?;
                self.set_password(u.id, text("password"))?;
                let _ = std::fs::remove_file(self.sh.data.join("panel.json"));
                self.open_session(rq, u.id, None, extra);
            }
            "/api/login" => {
                let u = tried(self.sh.tries.guard(text("email"), || acc.check_password(text("email"), text("password"))), "wrong e-mail or password")?;
                self.open_session(rq, u.id, None, extra);
            }
            // A window opened by the program on a computer.
            "/api/window" => {
                let w = self.sh.windows.lock().unwrap().remove(&blake3::hash(text("code").as_bytes()));
                let Some((user, device, _)) = w.filter(|w| w.2.elapsed() < WINDOW_TIME) else { return refuse(410, "this window has expired; open it again") };
                self.open_session(rq, user, Some(device), extra);
            }
            "/api/forgot" => {
                let Some(mail) = acc.mail()? else { return refuse(409, "the server does not send e-mails; ask the administrator for a link to set a password") };
                // The answer is always the same and immediate: it does not reveal whether the account exists.
                if let Some(u) = acc.by_email(text("email"))?.filter(|u| !u.blocked) {
                    let mut g = self.mailed.lock().unwrap();
                    g.retain(|_, t| t.elapsed() < Duration::from_secs(120));
                    if g.insert(u.email.clone(), Instant::now()).is_none() {
                        let (link, lang) = (mail.link(&acc.new_code(u.id, RESET_SECS)?), lang(rq));
                        let subject = self.named(lang.tr("A new password for Broccolino"), &[])?;
                        let text = self.named(lang.tr("Hello {},\n\nset a new password for Broccolino by opening this link:\n{}\n\nIt works for an hour and only once. If you did not ask for it, ignore this message; your current password still works.\n"), &[&u.name, &link])?;
                        std::thread::spawn(move || {
                            if let Err(e) = mail.send(&u.email, &subject, text) {
                                eprintln!("the link for setting a password could not be sent: {e:#}");
                            }
                        });
                    }
                }
            }
            "/api/code" | "/api/use_code" => {
                let Some(u) = acc.code_user(text("code"))? else { return refuse(410, "this link no longer works; ask for a new one") };
                if path == "/api/code" {
                    return Ok(Some(json!({ "email": u.email, "name": u.name, "first": !u.has_password })));
                }
                password()?;
                self.set_password(u.id, text("password"))?;
                self.open_session(rq, u.id, None, extra);
            }
            _ => return Ok(None),
        }
        Ok(Some(json!({})))
    }

    fn api(&self, rq: &mut Request, path: &str, args: &HashMap<String, String>, extra: &mut Vec<Header>) -> Reply {
        let post = *rq.method() == Method::Post;
        if !post && *rq.method() != Method::Get {
            return refuse(405, "unsupported method");
        }
        // A foreign site cannot add this header without the server's consent, so it will not do anything on the
        // user's behalf.
        if post && find(rq, "X-Broccolino").is_none() {
            return refuse(403, "a request from outside the panel");
        }
        let mut body = Vec::new();
        if post {
            rq.as_reader().take(4 << 20).read_to_end(&mut body)?;
        }
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let text = |k: &str| body[k].as_str().unwrap_or("");
        let user = self.user(rq)?;
        if path == "/api/state" && !post {
            let me = user.as_ref().map(|u| json!({ "email": u.email, "name": u.name, "admin": u.admin, "owner": u.owner(), "avatar": self.sh.look.avatar(u) }));
            return Ok(json!({
                "setup": self.sh.accounts.owner()?.is_none(),
                "setup_key": !self.open_setup(rq)?,
                "old_password": self.sh.data.join("panel.json").exists(),
                "mail": self.sh.accounts.mail()?.is_some(),
                "user": me,
                "version": crate::VERSION,
                "window": self.is_window(rq),
            }));
        }
        if post {
            if let Some(v) = self.open_api(rq, path, &body, extra)? {
                return Ok(v);
            }
        }
        let token = args.get("link").map_or(text("link"), String::as_str);
        match (post, path) {
            (false, "/api/link") => return self.link_info(rq, token),
            (true, "/api/unlock") => return self.unlock(rq, token, text("password"), extra),
            _ => {}
        }
        let at = args.get("path").map_or(text("path"), String::as_str);
        if let Some(v) = self.file_api(rq, post, path, token, at, args, &body)? {
            return Ok(v);
        }
        let Some(user) = user else { return refuse(401, "sign in") };
        if self.is_window(rq) && (path.starts_with("/api/admin/") || matches!(path, "/api/password" | "/api/avatar" | "/api/add_dav" | "/api/remove_dav" | "/api/remove_device")) {
            return refuse(403, "this can be changed only after signing in with a browser");
        }
        if let Some(p) = path.strip_prefix("/api/admin/") {
            return if user.admin { self.admin(&user, post, p, &body, lang(rq)) } else { refuse(403, "only an administrator can do this") };
        }
        let space = self.space(&user)?;
        let meta = &space.meta;
        match (post, path) {
            (true, "/api/logout") => {
                if let Some(t) = Self::token(rq) {
                    self.sessions.lock().unwrap().remove(&t);
                }
                extra.push(Self::cookie(rq, "", 0));
                Ok(json!({}))
            }
            (false, "/api/overview") => self.overview(&user, &space),
            (false, "/api/me") => {
                let active: HashSet<[u8; 16]> = self.sh.online.lock().unwrap().values().filter_map(|o| o.device).collect();
                let devices: Vec<Value> = self.sh.accounts.devices(user.id)?.iter().map(|d| {
                    json!({ "id": util::to_hex(&d.id), "name": d.name, "created": d.created, "seen": d.seen, "online": active.contains(&d.id) })
                }).collect();
                let dav: Vec<Value> = self.sh.accounts.dav_list(user.id)?.iter().map(|d| json!({ "id": d.id, "name": d.name, "read_only": d.read_only, "created": d.created, "seen": d.seen })).collect();
                Ok(json!({ "used": meta.used()?, "limit": user.limit(), "devices": devices, "dav": dav }))
            }
            (true, "/api/password") => {
                if let Err(e) = accounts::password_rules(text("password")) {
                    return refuse(400, &e.to_string());
                }
                match self.sh.tries.guard(&user.email, || self.sh.accounts.check_password(&user.email, text("old"))) {
                    Ok(Some(_)) => {}
                    Ok(None) => return refuse(403, "the current password is different"),
                    Err(e) => return refuse(429, &format!("{e:#}")),
                }
                self.set_password(user.id, text("password"))?;
                self.open_session(rq, user.id, None, extra);
                Ok(json!({}))
            }
            // A picture, the seed of a drawing, or neither: back to the drawing the account got at the start.
            (true, "/api/avatar") => {
                let look = &self.sh.look;
                match (body["picture"].as_str(), body["seed"].as_str()) {
                    (Some(p), _) => look::picture(p).and_then(|p| look.set_avatar(user.id, Some(&p))),
                    (_, Some(s)) => look.set_seed(user.id, s),
                    _ => look.set_avatar(user.id, None),
                }.map_err(|e| Refuse(400, format!("{e:#}")))?;
                Ok(json!({ "avatar": look.avatar(&user) }))
            }
            (true, "/api/remove_device") => {
                let list = self.sh.accounts.devices(user.id)?;
                let Some(d) = list.iter().find(|d| util::to_hex(&d.id) == text("id")) else { return refuse(404, "this device is no longer there") };
                self.sh.accounts.remove_device(user.id, &d.id)?;
                self.sh.hang_up(|o| o.device == Some(d.id));
                Ok(json!({}))
            }
            // The password is shown only once; the server remembers just its hash.
            (true, "/api/add_dav") => Ok(json!({ "email": user.email, "password": self.sh.accounts.add_dav(user.id, text("name"), body["read_only"] == true)? })),
            (true, "/api/remove_dav") => {
                self.sh.accounts.remove_dav(user.id, body["id"].as_i64().unwrap_or(0))?;
                Ok(json!({}))
            }
            (false, "/api/recent") => Ok(meta.recent(at, 100)?.iter().map(|r| json!({ "path": r.path, "time": r.time, "device": r.device, "size": r.size, "from": r.from })).collect()),
            (false, "/api/versions") => Ok(versions(&meta.versions(at)?, self.sh.keep.versions)),
            (false, "/api/trash") => Ok(versions(&meta.trash(at)?, self.sh.keep.deleted)),
            (true, "/api/restore") => {
                if !valid_path(at) {
                    return refuse(400, "choose a file or folder to restore");
                }
                match self.sh.restore(&space, "Web panel", at, body["rev"].as_u64()) {
                    Ok(n) => Ok(json!({ "count": n })),
                    Err(e) => refuse(409, &format!("{e:#}")),
                }
            }
            (true, "/api/empty_trash") => {
                let n = meta.empty_trash(at)?;
                let _ = self.sh.clean.send(());
                Ok(json!({ "count": n }))
            }
            (false, "/api/shares") => self.shares(&user),
            (false, "/api/links") => self.links(&user),
            (true, "/api/unlink") => self.unlink(&user, body["id"].as_i64().unwrap_or(0)),
            (false, "/api/people") => {
                let v = self.sh.accounts.find(args.get("q").map_or("", String::as_str), user.id)?;
                Ok(v.iter().map(|u| json!({ "id": u.id, "name": u.name, "email": accounts::masked(&u.email), "avatar": self.sh.look.avatar(u) })).collect())
            }
            (true, "/api/unshare") => {
                // Without `user`: giving up a folder somebody else shared.
                let guest = body["user"].as_i64().unwrap_or(user.id);
                self.sh.unshare(&user, body["id"].as_i64().unwrap_or(0), guest).map_err(|e| Refuse(409, format!("{e:#}")))?;
                Ok(json!({}))
            }
            _ => refuse(404, "there is no such address"),
        }
    }

    /// Managing accounts and mail. An administrator will not see other people's files here.
    fn admin(&self, me: &User, post: bool, path: &str, body: &Value, lang: Lang) -> Reply {
        let text = |k: &str| body[k].as_str().unwrap_or("");
        let acc = &self.sh.accounts;
        // The account from the request; only the server owner may change the owner's account.
        let target = || -> std::result::Result<User, Refuse> {
            let Some(u) = acc.get(body["id"].as_i64().unwrap_or(0))? else { return refuse(404, "there is no such account") };
            if u.owner() && me.id != u.id { refuse(403, "only the server owner can change the owner's account") } else { Ok(u) }
        };
        let quota = || body["quota"].as_u64().filter(|q| *q <= i64::MAX as u64);
        let bad = |e: anyhow::Error| Refuse(400, format!("{e:#}"));
        // A link for setting a password. We send it if the server can, and the administrator can copy it anyway.
        let invite = |u: &User| -> Reply {
            let code = acc.new_code(u.id, INVITE_SECS)?;
            let sent = match acc.mail()? {
                None => Value::Null,
                Some(m) => {
                    let what = self.named(lang.tr("Hello {},\n\n{} invites you to Broccolino. Set your password by opening this link:\n{}\n\nIt works for 7 days and only once. Sign in with the address {}.\n"), &[&u.name, &me.name, &m.link(&code), &u.email])?;
                    match m.send(&u.email, &self.named(lang.tr("Your Broccolino account"), &[])?, what) {
                        Ok(()) => json!(true),
                        Err(e) => json!(lang.error(&e)),
                    }
                }
            };
            Ok(json!({ "code": code, "sent": sent }))
        };
        match (post, path) {
            (false, "users") => {
                let users = acc.list()?.iter().map(|u| {
                    let used = self.sh.space(&u.space)?.meta.used()?;
                    let seen = acc.devices(u.id)?.iter().map(|d| d.seen).max();
                    Ok(json!({ "id": u.id, "email": u.email, "name": u.name, "admin": u.admin, "owner": u.owner(), "quota": u.quota, "blocked": u.blocked,
                        "avatar": self.sh.look.avatar(u), "used": used, "created": u.created, "active": u.has_password, "seen": seen }))
                }).collect::<Result<Vec<Value>>>()?;
                Ok(json!({ "users": users, "me": me.id, "disk": self.sh.store.disk_bytes(), "backup": self.sh.copy_state(lang.code()) }))
            }
            (true, "add_user") => {
                let u = acc.create(text("email"), text("name"), body["admin"] == true, quota(), false).map_err(bad)?;
                invite(&u)
            }
            (true, "link") => invite(&target()?),
            (true, "edit_user") => {
                let old = target()?;
                let u = User { email: text("email").into(), name: text("name").into(), admin: body["admin"] == true, quota: quota(), blocked: body["blocked"] == true, ..old.clone() };
                if (old.owner() || old.id == me.id) && (!u.admin || u.blocked) {
                    return refuse(400, "you cannot take the rights away from your own account or block it");
                }
                acc.update(&u).map_err(bad)?;
                if u.blocked {
                    self.sh.hang_up(|o| o.space == u.space);
                }
                Ok(json!({}))
            }
            (true, "delete_user") => {
                let u = target()?;
                if u.id == me.id {
                    return refuse(400, "you cannot delete your own account");
                }
                self.sh.delete_user(&u)?;
                Ok(json!({}))
            }
            (false, "mail") => Ok(match acc.mail()? {
                // The mail password does not go back to the browser.
                Some(m) => json!({ "host": m.host, "port": m.port, "security": m.security, "user": m.user, "from": m.from, "address": m.address, "has_password": !m.password.is_empty() }),
                None => Value::Null,
            }),
            (true, "brand") => {
                let brand: Brand = serde_json::from_value(body.clone()).map_err(|e| bad(e.into()))?;
                let mut pictures = Vec::new();
                for p in PLACES {
                    match &body[p] {
                        Value::String(s) => pictures.push((p, Some(look::picture(s).map_err(bad)?))),
                        // Not mentioned: stays as it is.
                        Value::Null if body.get(p).is_some() => pictures.push((p, None)),
                        _ => {}
                    }
                }
                self.sh.look.set_brand(brand, &pictures).map_err(bad)?;
                Ok(json!({}))
            }
            (true, "forget_backup") => {
                self.sh.forget_copy().map_err(|e| Refuse(409, format!("{e:#}")))?;
                Ok(json!({}))
            }
            (true, "mail") => {
                if body["off"] == true {
                    acc.set_mail(None)?;
                    return Ok(json!({}));
                }
                let mut m: Mail = Mail {
                    host: text("host").trim().into(),
                    port: body["port"].as_u64().and_then(|p| p.try_into().ok()).unwrap_or(0),
                    security: text("security").into(),
                    user: text("user").trim().into(),
                    password: text("password").into(),
                    from: text("from").trim().into(),
                    address: text("address").trim().into(),
                };
                if let Some(old) = acc.mail()?.filter(|o| m.password.is_empty() && o.host == m.host && o.user == m.user) {
                    m.password = old.password;
                }
                m.check().map_err(bad)?;
                // Only settings that really work are saved.
                if let Err(e) = m.send(&me.email, &lang.tr("Broccolino: mail works"), lang.tr("This is a test message. The Broccolino server can now send links for setting passwords.\n")) {
                    return refuse(400, &format!("the test message could not be sent: {e:#}"));
                }
                acc.set_mail(Some(&m))?;
                Ok(json!({ "to": me.email }))
            }
            _ => refuse(404, "there is no such address"),
        }
    }

    fn overview(&self, user: &User, space: &Space) -> Reply {
        Ok(json!({
            "used": space.meta.used()?,
            "limit": user.limit(),
            "keep": { "deleted": self.sh.keep.deleted.as_secs(), "versions": self.sh.keep.versions.as_secs() },
        }))
    }
}

fn versions(v: &[Version], keep: Duration) -> Value {
    let items: Vec<_> = v
        .iter()
        .map(|v| json!({ "path": v.path, "rev": v.rev, "size": v.size, "time": v.time, "device": v.device, "until": v.until }))
        .collect();
    json!({ "items": items, "keep": keep.as_secs() })
}

#[cfg(test)]
mod tests {
    #[test]
    fn own_network_is_recognized() {
        for h in ["192.168.1.10:7421", "10.0.0.2", "localhost:7421", "nas", "nas.local:7421", "[fd00::1]:7421", "[::1]", "100.100.1.2"] {
            assert!(super::local_host(h), "{h}");
        }
        for h in ["files.example.com", "8.8.8.8:7421", "172.32.0.1", "[2001:db8::1]:443", "100.128.0.1", ""] {
            assert!(!super::local_host(h), "{h}");
        }
    }

    use super::*;

    #[test]
    fn names_stay_inside_their_header() {
        assert_eq!(attachment("ż\r\n\"a;.txt"), "attachment; filename*=UTF-8''%C5%BC%0D%0A%22a%3B.txt");
        assert_eq!(decode("a%20%C5%BC%2Fb").unwrap(), "a ż/b");
        assert!(decode("%").is_none() && decode("%zz").is_none() && decode("%ff").is_none());
    }
}
