//! Panel WWW: pliki, wersje i kosz zalogowanego użytkownika, jego konto oraz administracja. Osobny port.
use super::*;
use crate::accounts::{self, Mail, User};
use serde_json::{json, Value};
use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use tiny_http::{Header, Method, Request, Response};

const COOKIE: &str = "broccolino";
const SESSION: Duration = Duration::from_secs(30 * 86400);
/// Jak długo działa link do ustawienia hasła: zamówiony samodzielnie i od administratora.
const RESET_SECS: i64 = 3600;
const INVITE_SECS: i64 = 7 * 86400;
const MAX_REQUESTS: usize = 64;

pub struct Panel {
    sh: Arc<Shared>,
    /// Skróty wydanych ciasteczek, konto i czas ostatniego użycia.
    sessions: Mutex<HashMap<blake3::Hash, (i64, Instant)>>,
    /// Kiedy ostatnio wysłano link na dany adres.
    mailed: Mutex<HashMap<String, Instant>>,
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
    pub fn new(sh: Arc<Shared>) -> Panel {
        Panel { sh, sessions: Mutex::default(), mailed: Mutex::default(), busy: AtomicUsize::new(0) }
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

    /// Zalogowany użytkownik. Konto czytamy z bazy za każdym razem, więc zablokowanie albo
    /// odebranie uprawnień działa od razu.
    fn user(&self, rq: &Request) -> Result<Option<User>> {
        let Some(t) = Self::token(rq) else { return Ok(None) };
        let id = match self.sessions.lock().unwrap().get_mut(&t) {
            Some((id, used)) if used.elapsed() < SESSION => {
                *used = Instant::now();
                *id
            }
            _ => return Ok(None),
        };
        Ok(self.sh.accounts.get(id)?.filter(|u| !u.blocked))
    }

    fn space(&self, u: &User) -> Result<Arc<Space>> {
        self.sh.space(&u.space)
    }

    fn cookie(rq: &Request, value: &str, age: u64) -> Header {
        let secure = if find(rq, "X-Forwarded-Proto") == Some("https") { "; Secure" } else { "" };
        header("Set-Cookie", &format!("{COOKIE}={value}; Path=/; Max-Age={age}; HttpOnly; SameSite=Strict{secure}"))
    }

    fn open_session(&self, rq: &Request, user: i64, extra: &mut Vec<Header>) {
        let t = util::to_hex(&util::random::<32>());
        let mut s = self.sessions.lock().unwrap();
        s.retain(|_, v| v.1.elapsed() < SESSION);
        s.insert(blake3::hash(t.as_bytes()), (user, Instant::now()));
        extra.push(Self::cookie(rq, &t, SESSION.as_secs()));
    }

    /// Nowe hasło unieważnia wszystkie dotychczasowe logowania do panelu.
    fn set_password(&self, user: i64, password: &str) -> Result<()> {
        self.sh.accounts.set_password(user, password)?;
        self.sessions.lock().unwrap().retain(|_, v| v.0 != user);
        Ok(())
    }

    /// Klucz serwera albo hasło panelu sprzed wprowadzenia kont.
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
        let (Some(salt), Some(hash), Some(n)) = (bytes("salt"), hash, v["iterations"].as_u64()) else { bail!("uszkodzony plik panel.json") };
        Ok(blake3::Hash::from(accounts::stretch(secret, &salt, n as u32)) == blake3::Hash::from(hash))
    }

    /// Żądania, które nie wymagają zalogowania. `None`: to nie jest żadne z nich.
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
            // Pierwsze konto administratora, a potem odzyskanie go kluczem serwera.
            "/api/setup" => {
                password()?;
                let owner = acc.owner()?;
                let email = match &owner {
                    Some(u) => u.email.clone(),
                    None => accounts::email(text("email")).map_err(|e| Refuse(400, e.to_string()))?,
                };
                let u = tried(
                    self.sh.tries.guard("klucz serwera", || {
                        Ok(if !self.is_server_owner(text("key"))? {
                            None
                        } else if owner.is_some() {
                            acc.owner()?
                        } else {
                            Some(acc.create(&email, text("name"), true, None, true)?)
                        })
                    }),
                    "to nie jest klucz dostępu tego serwera",
                )?;
                self.set_password(u.id, text("password"))?;
                let _ = std::fs::remove_file(self.sh.data.join("panel.json"));
                self.open_session(rq, u.id, extra);
            }
            "/api/login" => {
                let u = tried(self.sh.tries.guard(text("email"), || acc.check_password(text("email"), text("password"))), "nieprawidłowy e-mail lub hasło")?;
                self.open_session(rq, u.id, extra);
            }
            "/api/forgot" => {
                let Some(mail) = acc.mail()? else { return refuse(409, "serwer nie wysyła e-maili; poproś administratora o link do ustawienia hasła") };
                // Odpowiedź jest zawsze taka sama i od razu: nie zdradza, czy konto istnieje.
                if let Some(u) = acc.by_email(text("email"))?.filter(|u| !u.blocked) {
                    let mut g = self.mailed.lock().unwrap();
                    g.retain(|_, t| t.elapsed() < Duration::from_secs(120));
                    if g.insert(u.email.clone(), Instant::now()).is_none() {
                        let link = mail.link(&acc.new_code(u.id, RESET_SECS)?);
                        std::thread::spawn(move || {
                            let text = format!("Cześć {},\n\nustaw nowe hasło do Broccolino, otwierając ten link:\n{link}\n\nDziała przez godzinę i tylko raz. Jeśli to nie Twoja prośba, zignoruj tę wiadomość; dotychczasowe hasło nadal działa.\n", u.name);
                            if let Err(e) = mail.send(&u.email, "Nowe hasło do Broccolino", text) {
                                eprintln!("nie udało się wysłać linku do ustawienia hasła: {e:#}");
                            }
                        });
                    }
                }
            }
            "/api/code" | "/api/use_code" => {
                let Some(u) = acc.code_user(text("code"))? else { return refuse(410, "ten link już nie działa; poproś o nowy") };
                if path == "/api/code" {
                    return Ok(Some(json!({ "email": u.email, "name": u.name, "first": !u.has_password })));
                }
                password()?;
                self.set_password(u.id, text("password"))?;
                self.open_session(rq, u.id, extra);
            }
            _ => return Ok(None),
        }
        Ok(Some(json!({})))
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
        let user = self.user(rq)?;
        if path == "/api/state" && !post {
            let me = user.as_ref().map(|u| json!({ "email": u.email, "name": u.name, "admin": u.admin, "owner": u.owner(), "avatar": accounts::avatar(u) }));
            return Ok(json!({
                "setup": self.sh.accounts.owner()?.is_none(),
                "old_password": self.sh.data.join("panel.json").exists(),
                "mail": self.sh.accounts.mail()?.is_some(),
                "user": me,
                "version": crate::VERSION,
            }));
        }
        if post {
            if let Some(v) = self.open_api(rq, path, &body, extra)? {
                return Ok(v);
            }
        }
        let Some(user) = user else { return refuse(401, "zaloguj się") };
        if let Some(p) = path.strip_prefix("/api/admin/") {
            return if user.admin { self.admin(&user, post, p, &body) } else { refuse(403, "to może zrobić tylko administrator") };
        }
        let at = args.get("path").map_or(text("path"), String::as_str);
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
                Ok(json!({ "used": meta.used()?, "limit": user.limit(), "devices": devices }))
            }
            (true, "/api/password") => {
                if let Err(e) = accounts::password_rules(text("password")) {
                    return refuse(400, &e.to_string());
                }
                match self.sh.tries.guard(&user.email, || self.sh.accounts.check_password(&user.email, text("old"))) {
                    Ok(Some(_)) => {}
                    Ok(None) => return refuse(403, "obecne hasło jest inne"),
                    Err(e) => return refuse(429, &format!("{e:#}")),
                }
                self.set_password(user.id, text("password"))?;
                self.open_session(rq, user.id, extra);
                Ok(json!({}))
            }
            (true, "/api/remove_device") => {
                let list = self.sh.accounts.devices(user.id)?;
                let Some(d) = list.iter().find(|d| util::to_hex(&d.id) == text("id")) else { return refuse(404, "tego urządzenia już nie ma") };
                self.sh.accounts.remove_device(user.id, &d.id)?;
                self.sh.hang_up(|o| o.device == Some(d.id));
                Ok(json!({}))
            }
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
                match self.sh.restore(&space, "Panel WWW", at, body["rev"].as_u64()) {
                    Ok(n) => Ok(json!({ "count": n })),
                    Err(e) => refuse(409, &format!("{e:#}")),
                }
            }
            (true, "/api/empty_trash") => {
                let n = meta.empty_trash(at)?;
                let _ = self.sh.clean.send(());
                Ok(json!({ "count": n }))
            }
            (false, "/api/shares") => {
                let g = self.sh.shares.read().unwrap().clone();
                let person = |id: i64| anyhow::Ok(self.sh.accounts.get(id)?.map_or(json!({}), |u| json!({ "id": id, "name": u.name, "email": accounts::masked(&u.email), "avatar": accounts::avatar(&u) })));
                let mut out = Vec::new();
                for m in g.iter().filter(|m| m.user == user.id) {
                    let mut v = json!({ "id": m.share, "path": m.path, "mine": m.owner, "write": m.write });
                    if m.owner {
                        let guests = g.iter().filter(|x| x.share == m.share && !x.owner).map(|x| {
                            let mut p = person(x.user)?;
                            p["write"] = json!(x.write);
                            Ok(p)
                        });
                        v["guests"] = guests.collect::<Result<Vec<Value>>>()?.into();
                    } else if let Some(o) = g.iter().find(|x| x.share == m.share && x.owner) {
                        v["from"] = person(o.user)?;
                    }
                    out.push(v);
                }
                Ok(json!(out))
            }
            (false, "/api/people") => {
                let v = self.sh.accounts.find(args.get("q").map_or("", String::as_str), user.id)?;
                Ok(v.iter().map(|u| json!({ "id": u.id, "name": u.name, "email": accounts::masked(&u.email), "avatar": accounts::avatar(u) })).collect())
            }
            (true, "/api/share") => {
                if !valid_path(at) {
                    return refuse(400, "wskaż folder do udostępnienia");
                }
                let guest = match body["user"].as_i64() {
                    Some(id) => self.sh.accounts.get(id)?,
                    None => self.sh.accounts.by_email(text("email"))?,
                };
                let Some(guest) = guest else { return refuse(404, "na tym serwerze nie ma takiej osoby") };
                self.sh.share(&user, at, &guest, body["write"] == true).map_err(|e| Refuse(409, format!("{e:#}")))?;
                Ok(json!({ "name": guest.name }))
            }
            (true, "/api/unshare") => {
                // Bez `user`: rezygnacja z folderu, który udostępnił ktoś inny.
                let guest = body["user"].as_i64().unwrap_or(user.id);
                self.sh.unshare(&user, body["id"].as_i64().unwrap_or(0), guest).map_err(|e| Refuse(409, format!("{e:#}")))?;
                Ok(json!({}))
            }
            (true, "/api/delete") => {
                if !valid_path(at) {
                    return refuse(400, "wskaż plik lub folder do usunięcia");
                }
                let ops = meta.delete_ops(at)?;
                match self.sh.commit(&space, &Mount::default(), "Panel WWW", &ops, None)? {
                    Resp::Committed { results, .. } if results.contains(&OpResult::Denied) => refuse(403, "ten folder jest udostępniony tylko do odczytu"),
                    Resp::Committed { results, .. } if !results.contains(&OpResult::Conflict) => Ok(json!({})),
                    _ => refuse(409, "coś się tu właśnie zmieniło; sprawdź zawartość i spróbuj ponownie"),
                }
            }
            _ => refuse(404, "nie ma takiego adresu"),
        }
    }

    /// Zarządzanie kontami i pocztą. Cudzych plików administrator tu nie zobaczy.
    fn admin(&self, me: &User, post: bool, path: &str, body: &Value) -> Reply {
        let text = |k: &str| body[k].as_str().unwrap_or("");
        let acc = &self.sh.accounts;
        // Konto z żądania; właściciela serwera może zmieniać tylko on sam.
        let target = || -> std::result::Result<User, Refuse> {
            let Some(u) = acc.get(body["id"].as_i64().unwrap_or(0))? else { return refuse(404, "nie ma takiego konta") };
            if u.owner() && me.id != u.id { refuse(403, "konto właściciela serwera może zmienić tylko on sam") } else { Ok(u) }
        };
        let quota = || body["quota"].as_u64().filter(|q| *q <= i64::MAX as u64);
        let bad = |e: anyhow::Error| Refuse(400, format!("{e:#}"));
        // Link do ustawienia hasła. Wysyłamy go, jeśli serwer umie, a administrator i tak może go skopiować.
        let invite = |u: &User| -> Reply {
            let code = acc.new_code(u.id, INVITE_SECS)?;
            let sent = match acc.mail()? {
                None => Value::Null,
                Some(m) => {
                    let what = format!("Cześć {},\n\n{} zaprasza Cię do Broccolino. Ustaw hasło, otwierając ten link:\n{}\n\nDziała przez 7 dni i tylko raz. Loguj się adresem {}.\n", u.name, me.name, m.link(&code), u.email);
                    match m.send(&u.email, "Twoje konto w Broccolino", what) {
                        Ok(()) => json!(true),
                        Err(e) => json!(format!("{e:#}")),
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
                        "avatar": accounts::avatar(u), "used": used, "created": u.created, "active": u.has_password, "seen": seen }))
                }).collect::<Result<Vec<Value>>>()?;
                Ok(json!({ "users": users, "me": me.id, "disk": self.sh.store.disk_bytes() }))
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
                    return refuse(400, "nie możesz odebrać uprawnień ani zablokować własnego konta");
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
                    return refuse(400, "nie możesz usunąć własnego konta");
                }
                self.sh.delete_user(&u)?;
                Ok(json!({}))
            }
            (false, "mail") => Ok(match acc.mail()? {
                // Hasło poczty nie wraca do przeglądarki.
                Some(m) => json!({ "host": m.host, "port": m.port, "security": m.security, "user": m.user, "from": m.from, "address": m.address, "has_password": !m.password.is_empty() }),
                None => Value::Null,
            }),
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
                // Zapisujemy dopiero ustawienia, które naprawdę działają.
                if let Err(e) = m.send(&me.email, "Broccolino: poczta działa", "To wiadomość próbna. Serwer Broccolino może już wysyłać linki do ustawiania haseł.\n".into()) {
                    return refuse(400, &format!("nie udało się wysłać wiadomości próbnej: {e:#}"));
                }
                acc.set_mail(Some(&m))?;
                Ok(json!({ "to": me.email }))
            }
            _ => refuse(404, "nie ma takiego adresu"),
        }
    }

    fn overview(&self, user: &User, space: &Space) -> Reply {
        let online: Vec<(String, String)> = self.sh.online.lock().unwrap().values().filter(|o| o.space == user.space).map(|o| (o.path.clone(), o.name.clone())).collect();
        let names = |hit: &dyn Fn(&str) -> bool| {
            let mut v: Vec<&str> = online.iter().filter(|o| hit(&o.0)).map(|o| o.1.as_str()).collect();
            v.sort();
            v.dedup();
            v
        };
        let rev = space.meta.last("")?;
        // Pod blokadą: dwie karty naraz nie liczą tego samego.
        let mut known = space.totals.lock().unwrap();
        if known.as_ref().is_none_or(|k| k.0 != rev) {
            *known = Some((rev, space.meta.totals()?));
        }
        let folders: Vec<Value> = known.as_ref().unwrap().1.iter().map(|t| {
            let last = t.last.as_ref().map(|(time, device)| json!({ "time": time, "device": device }));
            let devices = names(&|p| p.is_empty() || p.split('/').next() == Some(&t.name));
            json!({ "name": t.name, "files": t.files, "bytes": t.bytes, "last": last, "devices": devices })
        }).collect();
        Ok(json!({
            "folders": folders,
            "devices": names(&|_| true),
            "used": space.meta.used()?,
            "limit": user.limit(),
            "keep": { "deleted": self.sh.keep.deleted.as_secs(), "versions": self.sh.keep.versions.as_secs() },
        }))
    }

    fn download(&self, rq: &Request, args: &HashMap<String, String>) -> std::result::Result<(String, u64, Blocks), Refuse> {
        let Some(user) = self.user(rq)? else { return refuse(401, "zaloguj się") };
        let path = args.get("path").map_or("", String::as_str);
        let rev = args.get("rev").map(|r| r.parse()).transpose()?;
        let ct = self.space(&user)?.meta.content(path, rev)?.filter(|c| c.kind == Kind::File);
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
