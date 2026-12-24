use crate::meta::Meta;
use crate::net::{Conn, Frame};
use crate::proto::*;
use crate::store::Store;
use crate::{chunk, util};
use anyhow::{bail, Context, Result};
use std::collections::HashMap;
use std::fs::File;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

struct Shared {
    key: [u8; 32],
    meta: Meta,
    store: Store,
    revs: Mutex<HashMap<i64, u64>>,
    changed: Condvar,
    _lock: File,
}

pub struct Server {
    listener: TcpListener,
    sh: Arc<Shared>,
}

/// Wczytuje klucz dostępu, a przy pierwszym uruchomieniu go tworzy.
fn load_key(p: &Path) -> Result<[u8; 32]> {
    if !p.exists() {
        let mut o = std::fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        use std::io::Write;
        let mut f = o.open(p)?;
        f.write_all(util::to_hex(&util::random::<32>()).as_bytes())?;
        f.sync_all()?;
    }
    util::parse_key(&std::fs::read_to_string(p)?)
}

impl Server {
    pub fn bind(data: &Path, addr: &str) -> Result<Server> {
        std::fs::create_dir_all(data)?;
        let lock = File::create(data.join("lock"))?;
        lock.try_lock().ok().context("katalog danych jest używany przez inny proces serwera")?;
        let sh = Shared {
            key: load_key(&data.join("key.txt"))?,
            meta: Meta::open(&data.join("meta.db"))?,
            store: Store::open(&data.join("packs"))?,
            revs: Mutex::default(),
            changed: Condvar::new(),
            _lock: lock,
        };
        let listener = TcpListener::bind(addr).with_context(|| format!("nie można nasłuchiwać na {addr}"))?;
        Ok(Server { listener, sh: Arc::new(sh) })
    }

    pub fn addr(&self) -> SocketAddr {
        self.listener.local_addr().unwrap()
    }

    pub fn key(&self) -> [u8; 32] {
        self.sh.key
    }

    pub fn run(self) -> Result<()> {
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

impl Shared {
    fn serve(&self, s: TcpStream) -> Result<()> {
        let mut c = Conn::server(s, &self.key)?;
        let r = self.session(&mut c);
        if let Err(e) = &r {
            if e.downcast_ref::<std::io::Error>().is_none() {
                let _ = c.msg(&Resp::Err(format!("{e:#}"))).and_then(|_| c.flush());
            }
        }
        r
    }

    fn session(&self, c: &mut Conn) -> Result<()> {
        let Frame::Msg(b) = c.frame()? else { bail!("oczekiwano Hello") };
        let Req::Hello { proto, library, device } = postcard::from_bytes(&b)? else { bail!("oczekiwano Hello") };
        if proto != PROTO {
            bail!("niezgodna wersja protokołu: klient {proto}, serwer {PROTO}");
        }
        if library.is_empty() || library.len() > 200 {
            bail!("nieprawidłowa nazwa biblioteki");
        }
        let (lib, library_id, rev) = self.meta.library(&library)?;
        c.msg(&Resp::Hello { library_id, rev })?;
        c.flush()?;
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
                Req::Have(h) => c.msg(&Resp::Have(h.iter().map(|h| self.store.has(h)).collect()))?,
                Req::Barrier => c.msg(&Resp::Done)?,
                Req::Get(h) => {
                    for h in &h {
                        c.chunk(&self.store.get(h)?)?;
                    }
                }
                Req::Changes { since } => {
                    let (items, more) = self.meta.changes(lib, since)?;
                    c.msg(&Resp::Changes { items, more })?;
                }
                Req::Commit(ops) => {
                    let r = self.commit(lib, &device, &ops)?;
                    c.msg(&r)?;
                }
                Req::Watch { since } => return self.watch(c, lib, since.max(rev)),
                Req::Hello { .. } => bail!("powtórzone Hello"),
            }
            c.flush()?;
        }
    }

    fn receive(&self, p: Packed) -> Result<()> {
        // Weryfikujemy przed zapisem: pod danym hashem nigdy nie leży zła treść.
        chunk::verify(&p)?;
        self.store.put(&p)
    }

    fn commit(&self, lib: i64, device: &str, ops: &[Op]) -> Result<Resp> {
        for op in ops {
            let Some(ct) = &op.content else { continue };
            let mut size = 0;
            for ch in &ct.chunks {
                if self.store.raw_len(&ch.hash) != Some(ch.len) {
                    bail!("commit odwołuje się do bloku, którego serwer nie ma");
                }
                size += ch.len as u64;
            }
            if size != ct.size || (ct.kind == Kind::Dir && size > 0) {
                bail!("niespójny rozmiar: {}", op.path);
            }
        }
        // Najpierw dane na dysk, dopiero potem metadane, które na nie wskazują.
        self.store.sync()?;
        let r = self.meta.commit(lib, device, ops)?;
        if r.after > r.before {
            let mut g = self.revs.lock().unwrap();
            let e = g.entry(lib).or_default();
            *e = r.after.max(*e);
            self.changed.notify_all();
        }
        Ok(Resp::Committed { before: r.before, after: r.after, results: r.results })
    }

    fn watch(&self, c: &mut Conn, lib: i64, mut last: u64) -> Result<()> {
        loop {
            // Co 30 s wysyłamy znak życia, żeby wykryć martwe połączenie.
            c.msg(&Resp::Rev(last))?;
            c.flush()?;
            let g = self.revs.lock().unwrap();
            let (g, _) = self
                .changed
                .wait_timeout_while(g, Duration::from_secs(30), |g| g.get(&lib).is_none_or(|r| *r <= last))
                .unwrap();
            last = g.get(&lib).copied().unwrap_or(0).max(last);
        }
    }
}
