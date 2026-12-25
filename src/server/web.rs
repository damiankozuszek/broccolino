//! Panel WWW: drzewo folderów, pobieranie plików, wersje i kosz. Osobny port, własne hasło.
use super::*;
use crate::meta::Total;
use ring::pbkdf2;
use serde_json::{json, Value};
use std::io::Read;
use std::num::NonZeroU32;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use tiny_http::{Header, Method, Request, Response};

const COOKIE: &str = "broccolino";
const SESSION: Duration = Duration::from_secs(30 * 86400);
const MIN_PASSWORD: usize = 10;
/// Celowo wolne sprawdzanie hasła: zgadywanie ma się nie opłacać.
const ITERATIONS: u32 = if cfg!(debug_assertions) { 1000 } else { 600_000 };
const MAX_REQUESTS: usize = 64;

pub struct Panel {
    sh: Arc<Shared>,
    /// Skrót hasła; samo hasło nigdzie nie jest zapisywane.
    file: PathBuf,
    /// Skróty wydanych ciasteczek i czas ostatniego użycia.
    sessions: Mutex<HashMap<blake3::Hash, Instant>>,
    /// Jedna próba logowania naraz.
    login: Mutex<()>,
    /// Podsumowanie folderów głównych i rewizja, dla której je policzono.
    totals: Mutex<Option<(u64, Vec<Total>)>>,
    busy: AtomicUsize,
}

/// Odpowiedź odmowna: kod HTTP i komunikat dla użytkownika.
struct Refuse(u16, String);
type Reply = std::result::Result<Value, Refuse>;

impl<E: Into<anyhow::Error>> From<E> for Refuse {
    fn from(e: E) -> Refuse {
        Refuse(500, format!("{:#}", e.into()))
    }
}

fn refuse<T>(code: u16, text: &str) -> std::result::Result<T, Refuse> {
    Err(Refuse(code, text.into()))
}

fn header(k: &str, v: &str) -> Header {
    Header::from_bytes(k, v).unwrap()
}

/// Nagłówki każdej odpowiedzi: przeglądarka nie uruchomi niczego spoza panelu.
fn common() -> Vec<Header> {
    vec![
        header("Content-Security-Policy", "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self'; font-src 'self'; connect-src 'self'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'"),
        header("X-Content-Type-Options", "nosniff"),
        header("Referrer-Policy", "no-referrer"),
        header("Cache-Control", "no-store"),
    ]
}

fn find<'a>(rq: &'a Request, name: &str) -> Option<&'a str> {
    rq.headers().iter().find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name)).map(|h| h.value.as_str())
}

fn decode(s: &str) -> Option<String> {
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

/// Nazwa w nagłówku pobierania, zapisana tak, by żaden znak nie wyszedł poza swoje pole.
fn attachment(name: &str) -> String {
    let enc: String = name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
    format!("attachment; filename*=UTF-8''{enc}")
}

/// Tylko wersja robocza: plik panelu prosto z katalogu źródeł, żeby poprawkę było widać po
/// odświeżeniu strony (tools/podglad.py). Nazwa pochodzi zawsze z listy zasobów panelu.
fn draft(name: &str) -> Option<Vec<u8>> {
    let dir = std::env::var_os("BROC_PANEL").filter(|_| cfg!(debug_assertions))?;
    std::fs::read(Path::new(&dir).join(name)).ok()
}

/// Treść pliku czytana z paczek blok po bloku.
struct Blocks {
    sh: Arc<Shared>,
    left: std::vec::IntoIter<ChunkRef>,
    cur: std::io::Cursor<Vec<u8>>,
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
    pub fn new(sh: Arc<Shared>, data: &Path) -> Panel {
        Panel {
            sh,
            file: data.join("panel.json"),
            sessions: Mutex::default(),
            login: Mutex::new(()),
            totals: Mutex::default(),
            busy: AtomicUsize::new(0),
        }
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
                let _ = p.handle(rq); // zerwane połączenie to codzienność
                p.busy.fetch_sub(1, Relaxed);
            });
        }
    }

    fn handle(&self, mut rq: Request) -> std::io::Result<()> {
        let url = rq.url().to_string();
        let (path, query) = url.split_once('?').unwrap_or((&url, ""));
        let asset: Option<(&str, &[u8])> = match path {
            "/" => Some(("text/html; charset=utf-8", include_bytes!("panel/index.html"))),
            "/app.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/app.js"))),
            "/theme.js" => Some(("text/javascript; charset=utf-8", include_bytes!("panel/theme.js"))),
            "/app.css" => Some(("text/css; charset=utf-8", include_bytes!("panel/app.css"))),
            "/icon.svg" => Some(("image/svg+xml", include_bytes!("panel/icon.svg"))),
            "/mono.woff2" => Some(("font/woff2", include_bytes!("panel/mono.woff2"))),
            "/mono-ext.woff2" => Some(("font/woff2", include_bytes!("panel/mono-ext.woff2"))),
            "/OFL.txt" => Some(("text/plain; charset=utf-8", include_bytes!("panel/OFL.txt"))),
            _ => None,
        };
        if let (Some((kind, body)), Method::Get) = (asset, rq.method()) {
            let fresh = draft(if path == "/" { "index.html" } else { &path[1..] });
            let body = fresh.as_deref().unwrap_or(body);
            let mut h = common();
            if kind == "font/woff2" {
                h.retain(|x| !x.field.equiv("Cache-Control"));
                h.push(header("Cache-Control", "max-age=604800"));
            }
            h.push(header("Content-Type", kind));
            let r = Response::new(200.into(), h, body, Some(body.len()), None);
            return rq.respond(r.with_chunked_threshold(usize::MAX));
        }
        let args: HashMap<String, String> =
            query.split('&').filter_map(|p| p.split_once('=')).filter_map(|(k, v)| Some((decode(k)?, decode(v)?))).collect();
        let mut extra = common();
        let r = if path == "/api/download" && *rq.method() == Method::Get {
            match self.download(&rq, &args) {
                Ok((name, size, body)) => {
                    extra.push(header("Content-Disposition", &attachment(&name)));
                    // Nigdy typ zgadnięty z treści: cudzy HTML nie może działać jako część panelu.
                    extra.push(header("Content-Type", "application/octet-stream"));
                    // Domyślnie duże odpowiedzi idą bez podanego rozmiaru: bez paska postępu i bez wykrycia urwania.
                    let r = Response::new(200.into(), extra, body, Some(size as usize), None);
                    return rq.respond(r.with_chunked_threshold(usize::MAX));
                }
                Err(e) => Err(e),
            }
        } else {
            self.api(&mut rq, path, &args, &mut extra)
        };
        let (code, body) = match r {
            Ok(v) => (200, v),
            Err(Refuse(code, text)) => (code, json!({ "error": text })),
        };
        extra.push(header("Content-Type", "application/json; charset=utf-8"));
        let body = body.to_string().into_bytes();
        rq.respond(Response::new(code.into(), extra, &body[..], Some(body.len()), None))
    }

    fn token(rq: &Request) -> Option<blake3::Hash> {
        let c = find(rq, "Cookie")?.split(';').find_map(|c| c.trim().strip_prefix(COOKIE)?.strip_prefix('='))?;
        Some(blake3::hash(c.as_bytes()))
    }

    fn logged_in(&self, rq: &Request) -> bool {
        let Some(t) = Self::token(rq) else { return false };
        let mut s = self.sessions.lock().unwrap();
        match s.get_mut(&t) {
            Some(used) if used.elapsed() < SESSION => {
                *used = Instant::now();
                true
            }
            _ => false,
        }
    }

    fn cookie(rq: &Request, value: &str, age: u64) -> Header {
        let secure = if find(rq, "X-Forwarded-Proto") == Some("https") { "; Secure" } else { "" };
        header("Set-Cookie", &format!("{COOKIE}={value}; Path=/; Max-Age={age}; HttpOnly; SameSite=Strict{secure}"))
    }

    fn open_session(&self, rq: &Request, extra: &mut Vec<Header>) {
        let t = util::to_hex(&util::random::<32>());
        let mut s = self.sessions.lock().unwrap();
        s.retain(|_, used| used.elapsed() < SESSION);
        s.insert(blake3::hash(t.as_bytes()), Instant::now());
        extra.push(Self::cookie(rq, &t, SESSION.as_secs()));
    }

    fn set_password(&self, password: &str) -> Result<()> {
        let (salt, mut hash) = (util::random::<16>(), [0; 32]);
        pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(ITERATIONS).unwrap(), &salt, password.as_bytes(), &mut hash);
        let text = json!({ "iterations": ITERATIONS, "salt": util::to_hex(&salt), "hash": util::to_hex(&hash) }).to_string();
        let tmp = self.file.with_extension("tmp");
        let _ = std::fs::remove_file(&tmp);
        util::write_private(&tmp, text.as_bytes())?;
        Ok(std::fs::rename(tmp, &self.file)?)
    }

    fn password_ok(&self, password: &str) -> Result<bool> {
        let v: Value = serde_json::from_slice(&std::fs::read(&self.file)?)?;
        let bytes = |k: &str| -> Option<Vec<u8>> {
            let s = v[k].as_str()?;
            (0..s.len() / 2).map(|i| u8::from_str_radix(s.get(i * 2..i * 2 + 2)?, 16).ok()).collect()
        };
        let n = v["iterations"].as_u64().and_then(|n| NonZeroU32::new(n as u32));
        let (Some(salt), Some(hash), Some(n)) = (bytes("salt"), bytes("hash"), n) else { bail!("uszkodzony plik panel.json") };
        Ok(pbkdf2::verify(pbkdf2::PBKDF2_HMAC_SHA256, n, &salt, password.as_bytes(), &hash).is_ok())
    }

    fn api(&self, rq: &mut Request, path: &str, args: &HashMap<String, String>, extra: &mut Vec<Header>) -> Reply {
        let post = *rq.method() == Method::Post;
        if !post && *rq.method() != Method::Get {
            return refuse(405, "nieobsługiwana metoda");
        }
        // Obca strona nie doda tego nagłówka bez zgody serwera, więc nie wykona nic w imieniu użytkownika.
        if post && find(rq, "X-Broccolino").is_none() {
            return refuse(403, "żądanie spoza panelu");
        }
        let mut body = Vec::new();
        if post {
            rq.as_reader().take(64 << 10).read_to_end(&mut body)?;
        }
        let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
        let text = |k: &str| body[k].as_str().unwrap_or("");
        let configured = self.file.exists();
        match (post, path) {
            (false, "/api/state") => return Ok(json!({ "configured": configured, "login": self.logged_in(rq), "version": crate::VERSION })),
            (true, "/api/setup" | "/api/login") => {
                // Zajęte logowanie odrzucamy, zamiast ustawiać próby w kolejce.
                let Ok(_one) = self.login.try_lock() else { return refuse(429, "trwa inna próba logowania; spróbuj za chwilę") };
                let ok = if path == "/api/setup" {
                    if text("password").chars().count() < MIN_PASSWORD {
                        return refuse(400, "hasło musi mieć co najmniej 10 znaków");
                    }
                    util::parse_key(text("key")).is_ok_and(|k| blake3::hash(&k) == blake3::hash(&self.sh.key))
                } else {
                    configured && self.password_ok(text("password"))?
                };
                if !ok {
                    std::thread::sleep(Duration::from_secs(1));
                    eprintln!("panel: nieudana próba logowania");
                    return refuse(403, if path == "/api/setup" { "to nie jest klucz dostępu tego serwera" } else { "nieprawidłowe hasło" });
                }
                if path == "/api/setup" {
                    self.set_password(text("password"))?;
                    self.sessions.lock().unwrap().clear();
                }
                self.open_session(rq, extra);
                return Ok(json!({}));
            }
            _ => {}
        }
        if !self.logged_in(rq) {
            return refuse(401, "zaloguj się");
        }
        let at = args.get("path").map_or(text("path"), String::as_str);
        let meta = &self.sh.meta;
        match (post, path) {
            (true, "/api/logout") => {
                if let Some(t) = Self::token(rq) {
                    self.sessions.lock().unwrap().remove(&t);
                }
                extra.push(Self::cookie(rq, "", 0));
                Ok(json!({}))
            }
            (false, "/api/overview") => self.overview(),
            (false, "/api/list") => {
                let Some(items) = meta.list(at)? else { return refuse(404, "nie ma takiego folderu") };
                Ok(items.iter().map(|(n, c)| json!({ "name": n, "dir": c.kind == Kind::Dir, "size": c.size, "time": c.mtime / 1_000_000_000 })).collect())
            }
            (false, "/api/recent") => Ok(meta.recent(at, 100)?.iter().map(|r| json!({ "path": r.path, "time": r.time, "device": r.device, "size": r.size, "from": r.from })).collect()),
            (false, "/api/versions") => Ok(versions(&meta.versions(at)?, self.sh.keep.versions)),
            (false, "/api/trash") => Ok(versions(&meta.trash(at)?, self.sh.keep.deleted)),
            (true, "/api/restore") => {
                if !valid_path(at) {
                    return refuse(400, "wskaż plik lub folder do przywrócenia");
                }
                match self.sh.restore("Panel WWW", at, body["rev"].as_u64()) {
                    Ok(n) => Ok(json!({ "count": n })),
                    Err(e) => refuse(409, &format!("{e:#}")),
                }
            }
            (true, "/api/empty_trash") => {
                let n = meta.empty_trash(at)?;
                let _ = self.sh.clean.send(());
                Ok(json!({ "count": n }))
            }
            (true, "/api/delete") => {
                if !valid_path(at) {
                    return refuse(400, "wskaż plik lub folder do usunięcia");
                }
                let ops = meta.delete_ops(at)?;
                match self.sh.commit(&Mount::default(), "Panel WWW", &ops)? {
                    Resp::Committed { results, .. } if !results.contains(&OpResult::Conflict) => Ok(json!({})),
                    _ => refuse(409, "coś się tu właśnie zmieniło; sprawdź zawartość i spróbuj ponownie"),
                }
            }
            _ => refuse(404, "nie ma takiego adresu"),
        }
    }

    fn overview(&self) -> Reply {
        let online: Vec<(String, String)> = self.sh.online.lock().unwrap().values().cloned().collect();
        let names = |hit: &dyn Fn(&str) -> bool| {
            let mut v: Vec<&str> = online.iter().filter(|o| hit(&o.0)).map(|o| o.1.as_str()).collect();
            v.sort();
            v.dedup();
            v
        };
        let rev = self.sh.meta.last("")?;
        // Pod blokadą: dwie karty naraz nie liczą tego samego.
        let mut known = self.totals.lock().unwrap();
        if known.as_ref().is_none_or(|k| k.0 != rev) {
            *known = Some((rev, self.sh.meta.totals()?));
        }
        let folders: Vec<Value> = known.as_ref().unwrap().1.iter().map(|t| {
            let last = t.last.as_ref().map(|(time, device)| json!({ "time": time, "device": device }));
            let devices = names(&|p| p.is_empty() || p.split('/').next() == Some(&t.name));
            json!({ "name": t.name, "files": t.files, "bytes": t.bytes, "last": last, "devices": devices })
        }).collect();
        Ok(json!({
            "folders": folders,
            "devices": names(&|_| true),
            "disk": self.sh.store.disk_bytes(),
            "keep": { "deleted": self.sh.keep.deleted.as_secs(), "versions": self.sh.keep.versions.as_secs() },
        }))
    }

    fn download(&self, rq: &Request, args: &HashMap<String, String>) -> std::result::Result<(String, u64, Blocks), Refuse> {
        if !self.logged_in(rq) {
            return refuse(401, "zaloguj się");
        }
        let path = args.get("path").map_or("", String::as_str);
        let rev = args.get("rev").map(|r| r.parse()).transpose()?;
        let ct = self.sh.meta.content(path, rev)?.filter(|c| c.kind == Kind::File);
        let Some(ct) = ct else { return refuse(404, "nie ma takiego pliku") };
        // Czyszczenie nie zabierze bloków w trakcie pobierania.
        self.sh.store.touch(ct.chunks.iter().map(|c| &c.hash));
        if !ct.chunks.iter().all(|c| self.sh.store.has(&c.hash)) {
            return refuse(410, "serwer nie ma już danych tej wersji");
        }
        let name = path.rsplit('/').next().unwrap().to_string();
        Ok((name, ct.size, Blocks { sh: self.sh.clone(), left: ct.chunks.into_iter(), cur: Default::default() }))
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
    use super::*;

    #[test]
    fn names_stay_inside_their_header() {
        assert_eq!(attachment("ż\r\n\"a;.txt"), "attachment; filename*=UTF-8''%C5%BC%0D%0A%22a%3B.txt");
        assert_eq!(decode("a%20%C5%BC%2Fb").unwrap(), "a ż/b");
        assert!(decode("%").is_none() && decode("%zz").is_none() && decode("%ff").is_none());
    }
}
