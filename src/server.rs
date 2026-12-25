mod shares;
mod dav;
mod files;
mod search;
mod transfers;
mod web;
mod zip;

use crate::accounts::{self, Accounts, User};
use crate::accounts::Member;
use crate::meta::{Committed, Meta, Mount, Total};
use crate::net::{read_head, Accepted, Conn, Frame, TUNNEL};
use crate::proto::*;
use crate::store::{Store, PACK_SIZE};
use crate::{chunk, util};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::time::{Duration, Instant};

struct Shared {
    key: [u8; 32],
    accounts: Accounts,
    /// Otwarte dane kont, według `User::space`.
    spaces: Mutex<HashMap<String, Arc<Space>>>,
    data: PathBuf,
    /// Udostępnione foldery. Zapis trzyma blokadę do końca, żeby kopie zawsze były zgodne.
    shares: RwLock<Vec<Member>>,
    tries: Tries,
    store: Store,
    /// Budzi połączenia czekające na zmiany.
    news: Mutex<()>,
    changed: Condvar,
    keep: Keep,
    started: Instant,
    clean: Sender<()>,
    online: Mutex<HashMap<u64, Online>>,
    /// Jednorazowe wejścia do panelu dla okien programu: konto, urządzenie i czas wydania.
    windows: Mutex<HashMap<blake3::Hash, (i64, Option<[u8; 16]>, Instant)>>,
    web_port: AtomicU16,
    /// Połączenia przekaźnika z serwerem HTTP, według adresu, który ten serwer widzi.
    relays: Mutex<HashMap<SocketAddr, TcpStream>>,
    _lock: File,
}

/// Dane jednego konta: własne drzewo plików, historia i kosz.
struct Space {
    name: String,
    meta: Meta,
    /// Bloki, które to konto zna: z jego plików albo przez nie wysłane. O innych serwer milczy,
    /// więc nie da się sprawdzić, czy ktoś inny ma dany plik, ani dostać jego treści.
    known: Mutex<Option<HashSet<Hash>>>,
    /// Podsumowanie folderów i rewizja, dla której je policzono.
    totals: Mutex<Option<(u64, Arc<HashMap<String, Total>>)>>,
}

impl Space {
    fn with_known<T>(&self, f: impl FnOnce(&mut HashSet<Hash>) -> T) -> Result<T> {
        let mut g = self.known.lock().unwrap();
        if g.is_none() {
            *g = Some(self.meta.live_blocks()?);
        }
        Ok(f(g.as_mut().unwrap()))
    }

    fn totals(&self) -> Result<Arc<HashMap<String, Total>>> {
        // Rewizja sprzed liczenia: późniejsza zmiana najwyżej każe policzyć jeszcze raz.
        let rev = self.meta.last("")?;
        // Pod blokadą: dwie karty naraz nie liczą tego samego.
        let mut known = self.totals.lock().unwrap();
        if known.as_ref().is_none_or(|k| k.0 != rev) {
            *known = Some((rev, Arc::new(self.meta.totals()?)));
        }
        Ok(known.as_ref().unwrap().1.clone())
    }
}

/// Otwarte połączenie urządzenia.
struct Online {
    space: String,
    device: Option<[u8; 16]>,
    socket: TcpStream,
}

/// Hamuje zgadywanie haseł: po 10 nieudanych próbach dla adresu e-mail trzeba odczekać.
#[derive(Default)]
struct Tries {
    failed: Mutex<HashMap<String, (u32, Instant)>>,
    /// Ile skrótów liczy się właśnie teraz; każdy to ułamek sekundy pracy procesora.
    busy: AtomicU64,
}

const TRIES: u32 = 10;
const TRIES_TIME: Duration = Duration::from_secs(15 * 60);

impl Tries {
    /// Wykonuje sprawdzenie hasła. `None` w wyniku to nieudana próba.
    fn guard<T>(&self, email: &str, f: impl FnOnce() -> Result<Option<T>>) -> Result<Option<T>> {
        let email = email.trim().to_lowercase();
        {
            let mut g = self.failed.lock().unwrap();
            g.retain(|_, v| v.1.elapsed() < TRIES_TIME);
            if g.get(&email).is_some_and(|v| v.0 >= TRIES) || g.len() > 10_000 {
                bail!("za dużo nieudanych prób; odczekaj kwadrans");
            }
        }
        if self.busy.fetch_add(1, Relaxed) >= 8 {
            self.busy.fetch_sub(1, Relaxed);
            bail!("trwa zbyt wiele logowań naraz; spróbuj za chwilę");
        }
        let r = f();
        self.busy.fetch_sub(1, Relaxed);
        match &r {
            Ok(Some(_)) => {
                self.failed.lock().unwrap().remove(&email);
            }
            Ok(None) => {
                let mut g = self.failed.lock().unwrap();
                let v = g.entry(email).or_insert((0, Instant::now()));
                *v = (v.0 + 1, Instant::now());
                drop(g);
                eprintln!("nieudana próba logowania");
                std::thread::sleep(Duration::from_secs(1));
            }
            Err(_) => {}
        }
        r
    }
}

/// Kto łączy się z serwerem.
struct Who {
    user: Option<User>,
    device: Option<[u8; 16]>,
}

/// Jak długo serwer przechowuje dane, których nie ma już w bieżących plikach.
#[derive(Clone, Copy)]
pub struct Keep {
    pub deleted: Duration,
    pub versions: Duration,
    /// Ochrona bloków w trakcie wysyłania.
    pub uploads: Duration,
    /// Odstęp między czyszczeniami; pierwsze jest godzinę po starcie.
    pub interval: Duration,
    pub pack_size: u64,
}

const DAY: Duration = Duration::from_secs(86400);

impl Default for Keep {
    fn default() -> Keep {
        Keep { deleted: 30 * DAY, versions: 30 * DAY, uploads: 2 * DAY, interval: DAY, pack_size: PACK_SIZE }
    }
}

struct Session {
    proto: u32,
    space: Arc<Space>,
    who: Who,
    /// Klient podaje ścieżki i rewizje względem tego folderu.
    at: Mount,
    device: String,
    since: Option<u64>,
}

pub struct Server {
    listener: TcpListener,
    sh: Arc<Shared>,
    clean: Receiver<()>,
}

/// Wczytuje klucz dostępu, a przy pierwszym uruchomieniu go tworzy.
fn load_key(p: &Path) -> Result<[u8; 32]> {
    if !p.exists() {
        util::write_private(p, util::to_hex(&util::random::<32>()).as_bytes())?;
    }
    util::parse_key(&std::fs::read_to_string(p)?)
}

impl Server {
    pub fn bind(data: &Path, addr: &str, keep: Keep) -> Result<Server> {
        let (tx, clean) = channel();
        std::fs::create_dir_all(data)?;
        let lock = File::create(data.join("lock"))?;
        lock.try_lock().ok().context("katalog danych jest używany przez inny proces serwera")?;
        let _ = std::fs::remove_dir_all(data.join("tmp")); // niedokończone wysyłania z panelu
        let sh = Shared {
            key: load_key(&data.join("key.txt"))?,
            accounts: Accounts::open(&data.join("accounts.db"))?,
            spaces: Mutex::default(),
            data: data.into(),
            shares: RwLock::default(),
            tries: Tries::default(),
            store: Store::open_sized(&data.join("packs"), keep.pack_size)?,
            news: Mutex::default(),
            changed: Condvar::new(),
            keep,
            started: Instant::now(),
            clean: tx,
            online: Mutex::default(),
            windows: Mutex::default(),
            web_port: AtomicU16::new(0),
            relays: Mutex::default(),
            _lock: lock,
        };
        sh.space("")?; // zmiana układu bazy i ewentualne błędy mają wyjść od razu przy starcie
        sh.open_shares()?;
        let listener = TcpListener::bind(addr).with_context(|| format!("nie można nasłuchiwać na {addr}"))?;
        Ok(Server { listener, sh: Arc::new(sh), clean })
    }

    pub fn addr(&self) -> SocketAddr {
        self.listener.local_addr().unwrap()
    }

    pub fn key(&self) -> [u8; 32] {
        self.sh.key
    }

    /// Zleca czyszczenie od razu po starcie.
    pub fn clean_now(&self) {
        let _ = self.sh.clean.send(());
    }

    /// Uruchamia panel WWW pod podanym adresem.
    pub fn web(&self, addr: &str) -> Result<SocketAddr> {
        let front = TcpListener::bind(addr).with_context(|| format!("panel nie może nasłuchiwać na {addr}"))?;
        // Ten sam port przyjmuje przeglądarki i programy łączące się przez proxy z HTTPS. Serwer
        // HTTP nie oddaje swoich gniazd, więc stoi za przekaźnikiem, widoczny tylko lokalnie.
        let http = tiny_http::Server::http("127.0.0.1:0").map_err(|e| anyhow!("panel nie działa: {e}"))?;
        let inner = http.server_addr().to_ip().context("nieobsługiwany adres")?;
        let at = front.local_addr()?;
        self.sh.web_port.store(at.port(), Relaxed);
        let panel = Arc::new(web::Panel::new(self.sh.clone()));
        std::thread::spawn(move || panel.run(http));
        let sh = self.sh.clone();
        std::thread::spawn(move || accept(&front, |s, peer| {
            static OPEN: AtomicUsize = AtomicUsize::new(0);
            if OPEN.fetch_add(1, Relaxed) < MAX_WEB {
                let sh = sh.clone();
                std::thread::spawn(move || {
                    let _ = sh.front(s, peer, inner); // zerwane połączenie to codzienność
                    OPEN.fetch_sub(1, Relaxed);
                });
            } else {
                OPEN.fetch_sub(1, Relaxed);
            }
        }));
        Ok(at)
    }

    pub fn run(self) -> Result<()> {
        let (sh, clean) = (self.sh.clone(), self.clean);
        std::thread::spawn(move || {
            let mut wait = sh.keep.interval.min(Duration::from_secs(3600));
            loop {
                let _ = clean.recv_timeout(wait);
                wait = sh.keep.interval;
                if let Err(e) = sh.clean() {
                    eprintln!("czyszczenie nie powiodło się: {e:#}");
                }
            }
        });
        accept(&self.listener, |s, peer| {
            let sh = self.sh.clone();
            std::thread::spawn(move || sh.welcome(s, peer));
        })
    }
}

/// Tyle czasu ma okno programu na wejście do panelu.
const WINDOW_TIME: Duration = Duration::from_secs(60);
/// Ile połączeń naraz przyjmuje port panelu.
const MAX_WEB: usize = 1000;

fn accept(l: &TcpListener, f: impl Fn(TcpStream, SocketAddr)) -> ! {
    loop {
        match l.accept() {
            Ok((s, peer)) => f(s, peer),
            Err(e) => {
                eprintln!("accept: {e}");
                std::thread::sleep(Duration::from_millis(100));
            }
        }
    }
}

/// Przekazuje dane w jedną stronę aż do końca.
fn pump(mut from: &TcpStream, mut to: &TcpStream) {
    let mut b = vec![0; 64 << 10];
    while let Ok(n @ 1..) = from.read(&mut b) {
        if to.write_all(&b[..n]).is_err() {
            break;
        }
    }
    let _ = to.shutdown(std::net::Shutdown::Write);
}

/// Odróżnia błąd dysku serwera (np. brak miejsca) od zerwanego połączenia: ten pierwszy
/// musi trafić do dziennika i do klienta.
fn disk<T>(r: Result<T>) -> Result<T> {
    r.map_err(|e| if e.is::<std::io::Error>() { anyhow!("błąd dysku serwera: {e:#}") } else { e })
}

impl Shared {
    fn welcome(&self, s: TcpStream, peer: SocketAddr) {
        if let Err(e) = self.serve(s) {
            // Zerwane i bezczynne połączenia to codzienność, nie błąd.
            if e.downcast_ref::<std::io::Error>().is_none() {
                eprintln!("{peer}: {e:#}");
            }
        }
    }

    /// Port panelu: rozpoznaje program po pierwszym wierszu, a przeglądarki przekazuje serwerowi HTTP.
    fn front(&self, mut s: TcpStream, peer: SocketAddr, inner: SocketAddr) -> Result<()> {
        let ask = format!("GET {TUNNEL} ");
        let mut b = vec![0; ask.len()];
        s.set_nodelay(true)?;
        s.set_read_timeout(Some(Duration::from_secs(60)))?;
        let tunnel = loop {
            let n = s.peek(&mut b)?;
            if n == 0 {
                return Ok(());
            }
            if !ask.as_bytes().starts_with(&b[..n]) {
                break false;
            }
            if n == b.len() {
                break true;
            }
            std::thread::sleep(Duration::from_millis(2));
        };
        if tunnel {
            s.set_read_timeout(Some(Duration::from_secs(10)))?;
            if !read_head(&mut s)?.to_ascii_lowercase().contains("\r\nupgrade: broccolino\r\n") {
                s.write_all(b"HTTP/1.1 426 Upgrade Required\r\nUpgrade: broccolino\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")?;
                return Ok(());
            }
            s.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: broccolino\r\nConnection: Upgrade\r\n\r\n")?;
            self.welcome(s, peer);
            return Ok(());
        }
        s.set_read_timeout(None)?;
        let t = TcpStream::connect(inner)?;
        t.set_nodelay(true)?;
        let at = t.local_addr()?;
        self.relays.lock().unwrap().insert(at, t.try_clone()?);
        std::thread::scope(|x| {
            x.spawn(|| pump(&s, &t));
            pump(&t, &s);
            let _ = s.shutdown(std::net::Shutdown::Both);
        });
        self.relays.lock().unwrap().remove(&at);
        Ok(())
    }

    /// Zamyka połączenie, w którym odpowiedź urwała się w połowie. Serwer HTTP tego nie robi,
    /// więc przeglądarka czekałaby na resztę bez końca.
    fn cut(&self, at: Option<SocketAddr>) {
        if let Some(t) = at.and_then(|a| self.relays.lock().unwrap().remove(&a)) {
            let _ = t.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Zapomina przeterminowane wersje i zwalnia miejsce po blokach, których nikt nie używa.
    fn clean(&self) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        let mut pruned = 0;
        // Chwila przed odczytem baz: późniejsze commity chroni `touch`.
        let cutoff = Instant::now().checked_sub(self.keep.uploads).unwrap_or(self.started);
        // Konta bierzemy z katalogów, nie z listy kont: gdyby ta zaginęła, dane mają przetrwać.
        // Błąd przy którymkolwiek przerywa całość, bo jego bloki wyglądałyby na niepotrzebne.
        let mut names = vec![String::new()];
        let dir = self.data.join("spaces");
        if dir.exists() {
            for e in std::fs::read_dir(dir)? {
                names.push(e?.file_name().into_string().ok().context("obcy plik w katalogu spaces")?);
            }
        }
        let (mut live, mut sane) = (HashSet::new(), true);
        for n in &names {
            let s = self.space(n)?;
            if s.meta.clock_is_sane(now)? {
                pruned += s.meta.prune(now, self.keep.deleted.as_secs(), self.keep.versions.as_secs())?;
            } else {
                sane = false;
            }
            live.extend(s.meta.live_blocks()?);
        }
        if !sane {
            println!("zegar przeskoczył o ponad tydzień; stare wersje zostają do następnego czyszczenia");
        }
        let freed = self.store.sweep(&live, cutoff)?;
        if pruned > 0 || freed > 0 {
            println!("czyszczenie: usunięto {pruned} wersji, zwolniono {:.1} MB, dane zajmują {:.1} MB", freed as f64 / 1e6, self.store.disk_bytes() as f64 / 1e6);
        }
        Ok(())
    }

    /// Otwiera dane konta, a przy pierwszym użyciu je zakłada.
    fn space(&self, name: &str) -> Result<Arc<Space>> {
        let mut g = self.spaces.lock().unwrap();
        if let Some(s) = g.get(name) {
            return Ok(s.clone());
        }
        let dir = match name {
            "" => self.data.clone(),
            n if n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit()) => self.data.join("spaces").join(n),
            n => bail!("nieprawidłowy katalog konta: {n}"),
        };
        std::fs::create_dir_all(&dir)?;
        let s = Arc::new(Space { name: name.into(), meta: Meta::open(&dir.join("meta.db"))?, known: Mutex::default(), totals: Mutex::default() });
        g.insert(name.into(), s.clone());
        Ok(s)
    }

    /// Zrywa połączenia urządzeń pasujących do warunku.
    fn hang_up(&self, hit: impl Fn(&Online) -> bool) {
        for o in self.online.lock().unwrap().values().filter(|o| hit(o)) {
            let _ = o.socket.shutdown(std::net::Shutdown::Both);
        }
    }

    /// Usuwa konto razem z jego plikami. Miejsce po blokach zwolni najbliższe czyszczenie.
    fn delete_user(&self, u: &User) -> Result<()> {
        if u.owner() {
            bail!("konta właściciela serwera nie można usunąć");
        }
        self.drop_shares(u.id)?;
        self.accounts.delete(u.id)?;
        self.hang_up(|o| o.space == u.space);
        let dir = self.data.join("spaces").join(&u.space);
        // Kończące się właśnie połączenia mogą jeszcze przez chwilę trzymać bazę.
        for _ in 0..50 {
            let mut g = self.spaces.lock().unwrap();
            if let Some(s) = g.remove(&u.space) {
                s.meta.close()?;
            }
            if !dir.exists() || std::fs::remove_dir_all(&dir).is_ok() {
                let _ = self.clean.send(());
                return Ok(());
            }
            drop(g);
            std::thread::sleep(Duration::from_millis(100));
        }
        bail!("konto usunięte, ale jego danych nie udało się skasować; pozostały w {}", dir.display())
    }

    fn find_key(&self, id: Option<[u8; 16]>) -> Result<Option<([u8; 32], Who)>> {
        let Some(id) = id else {
            return Ok(Some((self.key, Who { user: self.accounts.owner()?, device: None })));
        };
        Ok(self.accounts.device(&id)?.map(|(key, u)| (key, Who { user: Some(u), device: Some(id) })))
    }

    /// Nowe urządzenie: sprawdza hasło i wydaje klucz.
    fn login(&self, mut c: Conn, channel: Vec<u8>) -> Result<()> {
        let r = (|| {
            let (proto, email, device) = c.login_start()?;
            if proto > PROTO {
                bail!("ten klient jest nowszy niż serwer; zaktualizuj najpierw serwer");
            }
            let (mut other, mut sent) = (None, false);
            let ok = self.tries.guard(&email, || {
                let (salt, iterations, hash, user) = self.accounts.secrets(&email)?;
                c.msg(&LoginReply::Salt { salt, iterations })?;
                c.flush()?;
                let good = c.check_login(&channel, &hash, || {
                    sent = true;
                    self.accounts.add_device(user.context("nieznane konto")?.id, &device)
                });
                match good {
                    Ok(()) => Ok(Some(())),
                    Err(e) if sent || e.downcast_ref::<std::io::Error>().is_some() => {
                        other = Some(e);
                        Ok(Some(()))
                    }
                    Err(_) => Ok(None),
                }
            })?;
            match (ok, other) {
                (_, Some(e)) => Err(e),
                (None, _) => bail!("nieprawidłowy e-mail lub hasło"),
                _ => Ok(()),
            }
        })();
        if let Err(e) = &r {
            let _ = c.finish(&LoginReply::Refused(format!("{e:#}")));
        }
        r
    }

    fn serve(&self, s: TcpStream) -> Result<()> {
        let (mut c, hello) = match Conn::server(s, |id| self.find_key(id), |w, r| self.greet(w, r))? {
            Accepted::Session(c, hello) => (c, hello),
            Accepted::Login(c, channel) => return self.login(c, channel),
        };
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Relaxed);
        let space = hello.who.user.as_ref().map_or(String::new(), |u| u.space.clone());
        let o = Online { space, device: hello.who.device, socket: c.socket()? };
        self.online.lock().unwrap().insert(id, o);
        let r = match hello.who.device {
            // Odłączone w chwili, gdy się łączyło: nie zdążyło trafić na listę do zerwania.
            Some(d) if self.accounts.device(&d)?.is_none() => Err(anyhow!("to urządzenie zostało odłączone")),
            Some(d) => self.accounts.seen(&d).and_then(|_| self.session(&mut c, hello)),
            None => self.session(&mut c, hello),
        };
        self.online.lock().unwrap().remove(&id);
        if let Err(e) = &r {
            if e.downcast_ref::<std::io::Error>().is_none() {
                let _ = c.finish(&Resp::Err(format!("{e:#}")));
            }
        }
        r
    }

    fn greet(&self, who: Who, r: Req) -> Result<(Resp, Session)> {
        let Req::Hello { proto, folder, device, since } = r else { bail!("oczekiwano Hello") };
        if proto < MIN_PROTO {
            bail!("ten klient jest za stary dla serwera; zaktualizuj Broccolino na tym urządzeniu");
        }
        if proto > PROTO {
            bail!("ten klient jest nowszy niż serwer; zaktualizuj najpierw serwer");
        }
        if folder.is_empty() || folder.len() > 5000 {
            bail!("nieprawidłowy folder na serwerze");
        }
        let space = self.space(who.user.as_ref().map_or("", |u| &u.space))?;
        let (at, rev) = space.meta.mount(&folder)?;
        Ok((Resp::Hello { folder_id: at.id, rev: rev.saturating_sub(at.offset) }, Session { proto, space, who, at, device, since }))
    }

    fn session(&self, c: &mut Conn, s: Session) -> Result<()> {
        if let Some(since) = s.since {
            self.send_changes(c, self.changes(&s, since)?)?;
            c.flush()?;
        }
        c.set_read_timeout(Duration::from_secs(600))?;
        loop {
            let m = match c.frame()? {
                Frame::Chunk(p) => {
                    let h = p.hash;
                    self.receive(p)?;
                    s.space.with_known(|k| k.insert(h))?;
                    continue;
                }
                Frame::Msg(b) => postcard::from_bytes::<Req>(&b)?,
            };
            match m {
                Req::Have(h) => {
                    let mine: Vec<bool> = s.space.with_known(|k| h.iter().map(|h| k.contains(h)).collect())?;
                    self.store.touch(h.iter().zip(&mine).filter(|x| *x.1).map(|x| x.0));
                    c.msg(&Resp::Have(h.iter().zip(mine).map(|(h, m)| m && self.store.has(h)).collect()))?
                }
                Req::Barrier => c.msg(&Resp::Done)?,
                Req::Get(h) => {
                    if !s.space.with_known(|k| h.iter().all(|h| k.contains(h)))? {
                        bail!("tych danych nie ma na tym koncie");
                    }
                    for h in &h {
                        c.chunk(&disk(self.store.get(h))?)?;
                    }
                }
                Req::Changes { since } => self.send_changes(c, self.changes(&s, since)?)?,
                Req::Commit(ops) => {
                    c.msg(&self.client_commit(&s, ops)?)?;
                }
                Req::Watch { since } => return self.watch(c, &s, since),
                Req::Versions(p) => {
                    let items = self.seen_from(&s.at, s.space.meta.versions(&s.space.meta.resolve(&s.at.full(&p))?)?);
                    c.msg(&Resp::Versions { items, keep_secs: self.keep.versions.as_secs() })?;
                }
                Req::Trash => c.msg(&Resp::Versions { items: self.seen_from(&s.at, s.space.meta.trash(&s.at.path)?), keep_secs: self.keep.deleted.as_secs() })?,
                Req::Restore { path, rev } => {
                    let n = self.restore(&s.space, &s.device, &s.space.meta.resolve(&s.at.full(&path))?, rev)?;
                    c.msg(&Resp::Count(n))?;
                }
                Req::EmptyTrash => {
                    let n = s.space.meta.empty_trash(&s.at.path)?;
                    let _ = self.clean.send(());
                    c.msg(&Resp::Count(n))?;
                }
                Req::Room => c.msg(&Resp::Room { room: self.room(&s)?, shared: self.rooms(&s.space, &s.at)? })?,
                Req::Forget => {
                    if let (Some(u), Some(d)) = (&s.who.user, &s.who.device) {
                        self.accounts.remove_device(u.id, d)?;
                    }
                    c.msg(&Resp::Done)?
                }
                Req::Me => {
                    let u = self.member(&s)?;
                    c.msg(&Resp::Me { used: s.space.meta.used()?, limit: u.limit(), avatar: accounts::avatar(&u), name: u.name, email: u.email })?
                }
                Req::Window => {
                    let code = util::to_hex(&util::random::<32>());
                    let mut g = self.windows.lock().unwrap();
                    g.retain(|_, w| w.2.elapsed() < WINDOW_TIME);
                    g.insert(blake3::hash(code.as_bytes()), (self.member(&s)?.id, s.who.device, Instant::now()));
                    drop(g);
                    let address = self.accounts.mail()?.map(|m| m.address);
                    c.msg(&Resp::Window { code, path: s.at.path.clone(), port: self.web_port.load(Relaxed), address })?
                }
                Req::Hello { .. } => bail!("powtórzone Hello"),
            }
            c.flush()?;
        }
    }

    /// Zmiany w folderze klienta, ze ścieżkami i rewizjami po jego stronie.
    fn changes(&self, s: &Session, since: u64) -> Result<(Vec<Change>, bool)> {
        let m = &s.at;
        let (mut items, more) = s.space.meta.changes(m, since.saturating_add(m.offset))?;
        for i in &mut items {
            i.path = m.relative(&i.path);
            i.rev -= m.offset;
        }
        Ok((items, more))
    }

    /// Aktualny limit miejsca; administrator mógł go zmienić w trakcie połączenia. Klucz serwera
    /// znają też starsze klienty, które nie rozumieją odmowy, ale to konto właściciela, bez limitu.
    fn member(&self, s: &Session) -> Result<User> {
        let id = s.who.user.as_ref().context("na serwerze nie założono jeszcze konta")?.id;
        self.accounts.get(id)?.context("to konto już nie istnieje")
    }

    fn limit(&self, s: &Session) -> Result<Option<u64>> {
        let Some(u) = s.who.user.as_ref().filter(|_| s.who.device.is_some()) else { return Ok(None) };
        Ok(self.accounts.get(u.id)?.context("to konto już nie istnieje")?.limit())
    }

    fn room(&self, s: &Session) -> Result<Option<u64>> {
        self.limit(s)?.map(|l| Ok(l.saturating_sub(s.space.meta.used()?))).transpose()
    }

    fn client_commit(&self, s: &Session, mut ops: Vec<Op>) -> Result<Resp> {
        let m = &s.at;
        for op in &mut ops {
            if !valid_path(&op.path) {
                bail!("niedozwolona ścieżka: {:?}", op.path);
            }
            op.path = m.full(&op.path);
            op.base = if op.base == 0 { 0 } else { op.base.saturating_add(m.offset) };
        }
        let mut r = self.commit(&s.space, m, &s.device, &ops, self.room(s)?)?;
        if let Resp::Committed { before, after, results } = &mut r {
            // Starsze programy nie znają tych odpowiedzi.
            if s.proto < 5 && results.iter().any(|r| matches!(r, OpResult::Full | OpResult::Denied)) {
                bail!("zmiana w folderze udostępnionym tylko do odczytu albo bez wolnego miejsca; zaktualizuj Broccolino na tym urządzeniu");
            }
            *before = before.saturating_sub(m.offset);
            *after = after.saturating_sub(m.offset);
            for r in results {
                if let OpResult::Accepted(rev) = r {
                    *rev = rev.saturating_sub(m.offset);
                }
            }
        }
        Ok(r)
    }

    /// Numery wersji zostają takie jak w panelu; klient tylko je odsyła.
    fn seen_from(&self, m: &Mount, mut items: Vec<Version>) -> Vec<Version> {
        items.iter_mut().for_each(|v| v.path = m.relative(&v.path));
        items
    }

    /// Wysyła listę zmian razem z treścią małych plików.
    fn send_changes(&self, c: &mut Conn, (items, more): (Vec<Change>, bool)) -> Result<()> {
        let (mut small, mut total) = (HashSet::new(), 0);
        for ct in items.iter().filter_map(|i| i.content.as_ref()).filter(|c| c.size <= INLINE_FILE) {
            total += ct.size;
            if total > INLINE_TOTAL {
                break;
            }
            small.extend(ct.chunks.iter().map(|c| c.hash));
        }
        c.msg(&Resp::Changes { items, more, inline: small.len() as u32 })?;
        for h in &small {
            c.chunk(&disk(self.store.get(h))?)?;
        }
        Ok(())
    }

    fn receive(&self, p: Packed) -> Result<()> {
        // Weryfikujemy przed zapisem: pod danym hashem nigdy nie leży zła treść.
        chunk::verify(&p)?;
        disk(self.store.put(&p))
    }

    /// Przywrócenie to zwykła zmiana: trafia do historii i na wszystkie urządzenia.
    fn restore(&self, space: &Space, device: &str, path: &str, rev: Option<u64>) -> Result<u64> {
        let ops = space.meta.restore_ops(path, rev)?;
        if ops.is_empty() {
            return Ok(0);
        }
        match self.commit(space, &Mount::default(), device, &ops, None)? {
            Resp::Committed { results, .. } => {
                let done = |(o, r): &(&Op, &OpResult)| matches!(r, OpResult::Accepted(_)) && o.content.as_ref().unwrap().kind == Kind::File;
                if results.contains(&OpResult::Denied) {
                    bail!("ten folder jest udostępniony tylko do odczytu");
                }
                if results.contains(&OpResult::Full) {
                    bail!("właściciel udostępnionego folderu nie ma już miejsca");
                }
                if results.iter().all(|r| *r == OpResult::Conflict) {
                    bail!("w tym miejscu jest teraz coś innego; zmień temu nazwę i spróbuj ponownie");
                }
                Ok(ops.iter().zip(&results).filter(done).count() as u64)
            }
            _ => bail!("na serwerze brakuje danych tej wersji"),
        }
    }

    fn commit(&self, space: &Space, m: &Mount, device: &str, ops: &[Op], room: Option<u64>) -> Result<Resp> {
        // Od tej chwili czyszczenie nie ruszy bloków, na które wskażą nowe metadane.
        let contents = || ops.iter().filter_map(|o| o.content.as_ref());
        self.store.touch(contents().flat_map(|c| &c.chunks).map(|c| &c.hash));
        if !space.with_known(|k| contents().flat_map(|c| &c.chunks).all(|c| k.contains(&c.hash)))? {
            return Ok(Resp::Missing);
        }
        for op in ops {
            let Some(ct) = &op.content else { continue };
            let mut size = 0;
            for ch in &ct.chunks {
                match self.store.raw_len(&ch.hash) {
                    None => return Ok(Resp::Missing),
                    Some(n) if n != ch.len => bail!("niespójna długość bloku: {}", op.path),
                    _ => {}
                }
                size += ch.len as u64;
            }
            if size != ct.size || (ct.kind == Kind::Dir && size > 0) {
                bail!("niespójny rozmiar: {}", op.path);
            }
        }
        // Najpierw dane na dysk, dopiero potem metadane, które na nie wskazują.
        disk(self.store.sync())?;
        let r = self.apply(space, m, device, ops, room)?;
        if r.after > r.before {
            let _g = self.news.lock().unwrap();
            self.changed.notify_all();
        }
        Ok(Resp::Committed { before: r.before, after: r.after, results: r.results })
    }

    /// Zapisuje na serwerze treść przysłaną z przeglądarki i zwraca jej opis. Pliku jeszcze nie tworzy.
    fn receive_file(&self, space: &Space, body: &mut dyn Read, limit: u64) -> Result<Option<Content>> {
        let dir = self.data.join("tmp");
        std::fs::create_dir_all(&dir)?;
        let p = dir.join(util::to_hex(&util::random::<8>()));
        let r = (|| {
            let mut f = File::create(&p)?;
            let n = std::io::copy(&mut body.take(limit.saturating_add(1)), &mut f)?;
            drop(f);
            if n > limit {
                return Ok(None);
            }
            let c = chunk::chunk_stream(&p, |v| {
                for x in &v {
                    self.store.put(&chunk::pack(x.id.hash, x.bytes()))?;
                }
                space.with_known(|k| k.extend(v.iter().map(|x| x.id.hash)))
            })?;
            Ok(Some(Content { kind: Kind::File, size: c.size, mtime: chrono::Utc::now().timestamp_nanos_opt().unwrap_or(0), chunks: c.chunks }))
        })();
        let _ = std::fs::remove_file(&p);
        disk(r)
    }

    /// Zgłasza nowe rewizje. Niewielkie zmiany innych urządzeń wysyła od razu w całości,
    /// więc odbiorca nie musi o nic pytać.
    fn watch(&self, c: &mut Conn, s: &Session, since: u64) -> Result<()> {
        let m = &s.at;
        let seen = |rev: u64| Resp::Rev(rev.saturating_sub(m.offset));
        let mut last = s.space.meta.last(&m.path)?.max(since.saturating_add(m.offset));
        c.msg(&seen(last))?;
        c.flush()?;
        loop {
            let (start, wait) = (Instant::now(), Duration::from_secs(30));
            let mut g = self.news.lock().unwrap();
            let rev = loop {
                let rev = s.space.meta.last(&m.path)?.max(last);
                let left = wait.saturating_sub(start.elapsed());
                if rev > last || left.is_zero() {
                    break rev;
                }
                g = self.changed.wait_timeout(g, left).unwrap().0;
            };
            drop(g);
            let page = if rev > last && s.space.meta.foreign(&m.path, last, &s.device)? {
                Some(self.changes(s, last - m.offset)?).filter(|p| !p.1)
            } else {
                None
            };
            last = rev;
            match page {
                Some(p) => {
                    last = p.0.last().map_or(last, |c| (c.rev + m.offset).max(last));
                    self.send_changes(c, p)?;
                }
                // Własne zmiany, bardzo duża lista albo znak życia co 30 s.
                None => c.msg(&seen(last))?,
            }
            c.flush()?;
        }
    }
}
