mod web;

use crate::meta::{Meta, Mount};
use crate::net::{Conn, Frame};
use crate::proto::*;
use crate::store::{Store, PACK_SIZE};
use crate::{chunk, util};
use anyhow::{anyhow, bail, Context, Result};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

struct Shared {
    key: [u8; 32],
    meta: Meta,
    store: Store,
    /// Budzi połączenia czekające na zmiany.
    news: Mutex<()>,
    changed: Condvar,
    keep: Keep,
    started: Instant,
    clean: Sender<()>,
    /// Otwarte połączenia: folder na serwerze i nazwa urządzenia.
    online: Mutex<HashMap<u64, (String, String)>>,
    _lock: File,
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
    /// Klient podaje ścieżki i rewizje względem tego folderu.
    at: Mount,
    device: String,
    since: Option<u64>,
}

pub struct Server {
    listener: TcpListener,
    sh: Arc<Shared>,
    clean: Receiver<()>,
    data: PathBuf,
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
        let sh = Shared {
            key: load_key(&data.join("key.txt"))?,
            meta: Meta::open(&data.join("meta.db"))?,
            store: Store::open_sized(&data.join("packs"), keep.pack_size)?,
            news: Mutex::default(),
            changed: Condvar::new(),
            keep,
            started: Instant::now(),
            clean: tx,
            online: Mutex::default(),
            _lock: lock,
        };
        let listener = TcpListener::bind(addr).with_context(|| format!("nie można nasłuchiwać na {addr}"))?;
        Ok(Server { listener, sh: Arc::new(sh), clean, data: data.into() })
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
        let http = tiny_http::Server::http(addr).map_err(|e| anyhow!("panel nie może nasłuchiwać na {addr}: {e}"))?;
        let at = http.server_addr().to_ip().context("nieobsługiwany adres")?;
        let panel = Arc::new(web::Panel::new(self.sh.clone(), &self.data));
        std::thread::spawn(move || panel.run(http));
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
        loop {
            let (s, peer) = match self.listener.accept() {
                Ok(x) => x,
                Err(e) => {
                    eprintln!("accept: {e}");
                    std::thread::sleep(Duration::from_millis(100));
                    continue;
                }
            };
            let sh = self.sh.clone();
            std::thread::spawn(move || {
                if let Err(e) = sh.serve(s) {
                    // Zerwane i bezczynne połączenia to codzienność, nie błąd.
                    if e.downcast_ref::<std::io::Error>().is_none() {
                        eprintln!("{peer}: {e:#}");
                    }
                }
            });
        }
    }
}

/// Odróżnia błąd dysku serwera (np. brak miejsca) od zerwanego połączenia: ten pierwszy
/// musi trafić do dziennika i do klienta.
fn disk<T>(r: Result<T>) -> Result<T> {
    r.map_err(|e| if e.is::<std::io::Error>() { anyhow!("błąd dysku serwera: {e:#}") } else { e })
}

impl Shared {
    /// Zapomina przeterminowane wersje i zwalnia miejsce po blokach, których nikt nie używa.
    fn clean(&self) -> Result<()> {
        let now = chrono::Utc::now().timestamp();
        let mut pruned = 0;
        if self.meta.clock_is_sane(now)? {
            pruned = self.meta.prune(now, self.keep.deleted.as_secs(), self.keep.versions.as_secs())?;
        } else {
            println!("zegar przeskoczył o ponad tydzień; stare wersje zostają do następnego czyszczenia");
        }
        // Chwila przed odczytem bazy: późniejsze commity chroni `touch`.
        let cutoff = Instant::now().checked_sub(self.keep.uploads).unwrap_or(self.started);
        let live = self.meta.live_blocks()?;
        let freed = self.store.sweep(&live, cutoff)?;
        if pruned > 0 || freed > 0 {
            println!("czyszczenie: usunięto {pruned} wersji, zwolniono {:.1} MB, dane zajmują {:.1} MB", freed as f64 / 1e6, self.store.disk_bytes() as f64 / 1e6);
        }
        Ok(())
    }

    fn serve(&self, s: TcpStream) -> Result<()> {
        let (mut c, hello) = Conn::server(s, &self.key, |r| self.greet(r))?;
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Relaxed);
        self.online.lock().unwrap().insert(id, (hello.at.path.clone(), hello.device.clone()));
        let r = self.session(&mut c, hello);
        self.online.lock().unwrap().remove(&id);
        if let Err(e) = &r {
            if e.downcast_ref::<std::io::Error>().is_none() {
                let _ = c.finish(&Resp::Err(format!("{e:#}")));
            }
        }
        r
    }

    fn greet(&self, r: Req) -> Result<(Resp, Session)> {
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
        let (at, rev) = self.meta.mount(&folder)?;
        Ok((Resp::Hello { folder_id: at.id, rev: rev.saturating_sub(at.offset) }, Session { at, device, since }))
    }

    fn session(&self, c: &mut Conn, s: Session) -> Result<()> {
        if let Some(since) = s.since {
            self.send_changes(c, self.changes(&s.at, since)?)?;
            c.flush()?;
        }
        c.set_read_timeout(Duration::from_secs(600))?;
        loop {
            let m = match c.frame()? {
                Frame::Chunk(p) => {
                    self.receive(p)?;
                    continue;
                }
                Frame::Msg(b) => postcard::from_bytes::<Req>(&b)?,
            };
            match m {
                Req::Have(h) => {
                    self.store.touch(&h);
                    c.msg(&Resp::Have(h.iter().map(|h| self.store.has(h)).collect()))?
                }
                Req::Barrier => c.msg(&Resp::Done)?,
                Req::Get(h) => {
                    for h in &h {
                        c.chunk(&disk(self.store.get(h))?)?;
                    }
                }
                Req::Changes { since } => self.send_changes(c, self.changes(&s.at, since)?)?,
                Req::Commit(ops) => {
                    c.msg(&self.client_commit(&s, ops)?)?;
                }
                Req::Watch { since } => return self.watch(c, &s, since),
                Req::Versions(p) => {
                    let items = self.seen_from(&s.at, self.meta.versions(&self.meta.resolve(&s.at.full(&p))?)?);
                    c.msg(&Resp::Versions { items, keep_secs: self.keep.versions.as_secs() })?;
                }
                Req::Trash => c.msg(&Resp::Versions { items: self.seen_from(&s.at, self.meta.trash(&s.at.path)?), keep_secs: self.keep.deleted.as_secs() })?,
                Req::Restore { path, rev } => {
                    let n = self.restore(&s.device, &self.meta.resolve(&s.at.full(&path))?, rev)?;
                    c.msg(&Resp::Count(n))?;
                }
                Req::EmptyTrash => {
                    let n = self.meta.empty_trash(&s.at.path)?;
                    let _ = self.clean.send(());
                    c.msg(&Resp::Count(n))?;
                }
                Req::Hello { .. } => bail!("powtórzone Hello"),
            }
            c.flush()?;
        }
    }

    /// Zmiany w folderze klienta, ze ścieżkami i rewizjami po jego stronie.
    fn changes(&self, m: &Mount, since: u64) -> Result<(Vec<Change>, bool)> {
        let (mut items, more) = self.meta.changes(m, since.saturating_add(m.offset))?;
        for i in &mut items {
            i.path = m.relative(&i.path);
            i.rev -= m.offset;
        }
        Ok((items, more))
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
        let mut r = self.commit(m, &s.device, &ops)?;
        if let Resp::Committed { before, after, results } = &mut r {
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
    fn restore(&self, device: &str, path: &str, rev: Option<u64>) -> Result<u64> {
        let ops = self.meta.restore_ops(path, rev)?;
        if ops.is_empty() {
            return Ok(0);
        }
        match self.commit(&Mount::default(), device, &ops)? {
            Resp::Committed { results, .. } => {
                let done = |(o, r): &(&Op, &OpResult)| matches!(r, OpResult::Accepted(_)) && o.content.as_ref().unwrap().kind == Kind::File;
                if results.iter().all(|r| *r == OpResult::Conflict) {
                    bail!("w tym miejscu jest teraz coś innego; zmień temu nazwę i spróbuj ponownie");
                }
                Ok(ops.iter().zip(&results).filter(done).count() as u64)
            }
            _ => bail!("na serwerze brakuje danych tej wersji"),
        }
    }

    fn commit(&self, m: &Mount, device: &str, ops: &[Op]) -> Result<Resp> {
        // Od tej chwili czyszczenie nie ruszy bloków, na które wskażą nowe metadane.
        let contents = || ops.iter().filter_map(|o| o.content.as_ref());
        self.store.touch(contents().flat_map(|c| &c.chunks).map(|c| &c.hash));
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
        let r = self.meta.commit(m, device, ops)?;
        if r.after > r.before {
            let _g = self.news.lock().unwrap();
            self.changed.notify_all();
        }
        Ok(Resp::Committed { before: r.before, after: r.after, results: r.results })
    }

    /// Zgłasza nowe rewizje. Niewielkie zmiany innych urządzeń wysyła od razu w całości,
    /// więc odbiorca nie musi o nic pytać.
    fn watch(&self, c: &mut Conn, s: &Session, since: u64) -> Result<()> {
        let m = &s.at;
        let seen = |rev: u64| Resp::Rev(rev.saturating_sub(m.offset));
        let mut last = self.meta.last(&m.path)?.max(since.saturating_add(m.offset));
        c.msg(&seen(last))?;
        c.flush()?;
        loop {
            let (start, wait) = (Instant::now(), Duration::from_secs(30));
            let mut g = self.news.lock().unwrap();
            let rev = loop {
                let rev = self.meta.last(&m.path)?.max(last);
                let left = wait.saturating_sub(start.elapsed());
                if rev > last || left.is_zero() {
                    break rev;
                }
                g = self.changed.wait_timeout(g, left).unwrap().0;
            };
            drop(g);
            let page = if rev > last && self.meta.foreign(&m.path, last, &s.device)? {
                Some(self.changes(m, last - m.offset)?).filter(|p| !p.1)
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
