//! Pula połączeń oraz równoległe wysyłanie i pobieranie bloków.
use super::Config;
use crate::chunk::{self, Piece};
use crate::net::{Conn, Frame};
use crate::proto::*;
use anyhow::{bail, Context, Result};
use std::collections::{HashSet, VecDeque};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

const CONNS: usize = 4;
/// Tyle danych prosimy naraz; dwa takie żądania są zawsze w drodze.
const GET_BYTES: u64 = 4 << 20;

pub fn connect(cfg: &Config) -> Result<(Conn, [u8; 16], u64)> {
    let addrs = cfg.server.to_socket_addrs().with_context(|| format!("nieznany adres {}", cfg.server))?;
    let mut err = None;
    for a in addrs {
        match TcpStream::connect_timeout(&a, Duration::from_secs(5)) {
            Ok(s) => {
                let mut c = Conn::client(s, &cfg.key)?;
                c.set_read_timeout(Duration::from_secs(90))?;
                let hello = Req::Hello { proto: PROTO, library: cfg.library.clone(), device: cfg.device.clone() };
                let Resp::Hello { library_id, rev } = c.call(&hello)? else { bail!("nieoczekiwana odpowiedź") };
                return Ok((c, library_id, rev));
            }
            Err(e) => err = Some(e),
        }
    }
    Err(err.context("adres nie wskazuje żadnego hosta")?).with_context(|| format!("brak połączenia z {}", cfg.server))
}

pub struct Net {
    cfg: Config,
    conns: Vec<Conn>,
    used: Instant,
    old_wire: (u64, u64),
}

impl Net {
    pub fn new(cfg: Config) -> Net {
        Net { cfg, conns: vec![], used: Instant::now(), old_wire: (0, 0) }
    }

    pub fn wire(&self) -> (u64, u64) {
        self.conns.iter().fold(self.old_wire, |a, c| (a.0 + c.sent, a.1 + c.received))
    }

    fn reset(&mut self) {
        self.old_wire = self.wire();
        self.conns.clear();
    }

    /// Zapewnia świeże połączenie; zwraca dane serwera, jeśli było nawiązywane.
    pub fn hello(&mut self) -> Result<Option<([u8; 16], u64)>> {
        if self.used.elapsed() > Duration::from_secs(60) {
            self.reset();
        }
        self.used = Instant::now();
        if !self.conns.is_empty() {
            return Ok(None);
        }
        let (c, id, rev) = connect(&self.cfg)?;
        self.conns.push(c);
        Ok(Some((id, rev)))
    }

    /// Po każdym błędzie stan protokołu jest nieznany, więc porzucamy połączenia.
    fn guard<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.conns.is_empty() {
            self.conns.push(connect(&self.cfg)?.0);
        }
        let r = f(self);
        self.used = Instant::now();
        if r.is_err() {
            self.reset();
        }
        r
    }

    pub fn call(&mut self, r: &Req) -> Result<Resp> {
        self.guard(|n| n.conns[0].call(r))
    }

    /// Uruchamia `f` równolegle na tylu połączeniach, ile uzasadnia ilość danych.
    fn parallel(&mut self, bytes: u64, f: impl Fn(&mut Conn) -> Result<()> + Sync) -> Result<()> {
        let n = (bytes.div_ceil(1 << 20) as usize).clamp(1, CONNS);
        self.guard(|net| {
            let (cfg, missing) = (&net.cfg, n.saturating_sub(net.conns.len()));
            let new: Vec<Result<Conn>> = std::thread::scope(|s| {
                let h: Vec<_> = (0..missing).map(|_| s.spawn(|| connect(cfg).map(|c| c.0))).collect();
                h.into_iter().map(|h| h.join().unwrap()).collect()
            });
            for c in new {
                net.conns.push(c?);
            }
            std::thread::scope(|s| {
                let h: Vec<_> = net.conns[..n].iter_mut().map(|c| s.spawn(|| f(c))).collect();
                h.into_iter().try_for_each(|h| h.join().unwrap())
            })
        })
    }

    /// Wysyła bloki w miarę, jak `produce` wkłada je do kolejki, więc czytanie plików
    /// i transfer trwają jednocześnie. Zwraca też liczbę bajtów, których serwer nie miał.
    pub fn upload<T: Send>(&mut self, bytes: u64, produce: impl FnOnce(&Queue) -> T + Send) -> Result<(T, u64)> {
        let q = Queue::default();
        let (seen, sent) = (Mutex::new(HashSet::new()), AtomicU64::new(0));
        std::thread::scope(|s| {
            let q = &q;
            let producer = s.spawn(move || {
                let _end = Close(q); // zamknij kolejkę także przy panice
                produce(q)
            });
            let r = self.parallel(bytes, |c| {
                let r = (|| {
                    while let Some(mut job) = q.take() {
                        job.retain(|p| seen.lock().unwrap().insert(p.id.hash));
                        if job.is_empty() {
                            continue;
                        }
                        let Resp::Have(have) = c.call(&Req::Have(job.iter().map(|p| p.id.hash).collect()))? else {
                            bail!("nieoczekiwana odpowiedź")
                        };
                        if have.len() != job.len() {
                            bail!("niepełna odpowiedź serwera");
                        }
                        for (p, _) in job.into_iter().zip(have).filter(|x| !x.1) {
                            c.chunk(&chunk::pack(p.id.hash, p.bytes()))?;
                            sent.fetch_add(p.id.len as u64, Relaxed);
                        }
                    }
                    match c.call(&Req::Barrier)? {
                        Resp::Done => Ok(()),
                        _ => bail!("nieoczekiwana odpowiedź"),
                    }
                })();
                if r.is_err() {
                    q.abort();
                }
                r
            });
            q.abort(); // gdy połączenie w ogóle nie powstało, producent nie może czekać
            let out = producer.join().unwrap();
            r.map(|_| (out, sent.load(Relaxed)))
        })
    }

    /// Pobiera bloki; `sink` dostaje treść po weryfikacji hasha.
    pub fn download(&mut self, want: &[(Hash, u32)], sink: impl Fn(Hash, &[u8]) -> Result<()> + Sync) -> Result<()> {
        let (mut jobs, mut start, mut sum) = (Vec::new(), 0, 0);
        for (i, w) in want.iter().enumerate() {
            sum += w.1 as u64;
            if sum >= GET_BYTES || i + 1 - start >= 512 {
                jobs.push(&want[start..=i]);
                (start, sum) = (i + 1, 0);
            }
        }
        if start < want.len() {
            jobs.push(&want[start..]);
        }
        let next = AtomicUsize::new(0);
        self.parallel(want.iter().map(|h| h.1 as u64).sum(), |c| {
            let mut fly: VecDeque<&[(Hash, u32)]> = VecDeque::new();
            loop {
                while fly.len() < 2 {
                    let Some(j) = jobs.get(next.fetch_add(1, Relaxed)) else { break };
                    c.msg(&Req::Get(j.iter().map(|x| x.0).collect()))?;
                    c.flush()?;
                    fly.push_back(j);
                }
                let Some(j) = fly.pop_front() else { return Ok(()) };
                for (h, _) in j {
                    match c.frame()? {
                        Frame::Chunk(p) if p.hash == *h => sink(*h, &chunk::unpack(p)?)?,
                        Frame::Chunk(_) => bail!("serwer przysłał inny blok niż żądany"),
                        Frame::Msg(b) => match postcard::from_bytes(&b)? {
                            Resp::Err(e) => bail!("serwer: {e}"),
                            _ => bail!("nieoczekiwana odpowiedź"),
                        },
                    }
                }
            }
        })
    }
}

/// Kolejka bloków do wysłania ograniczona rozmiarem, żeby szybki dysk nie zapełnił pamięci.
#[derive(Default)]
pub struct Queue {
    q: Mutex<QueueState>,
    changed: Condvar,
}

#[derive(Default)]
struct QueueState {
    items: VecDeque<Piece>,
    bytes: usize,
    closed: bool,
    aborted: bool,
}

const QUEUE_BYTES: usize = 32 << 20;
const JOB_BYTES: usize = 8 << 20;
const JOB_ITEMS: usize = 1000;

impl Queue {
    /// Czeka na miejsce w kolejce; błąd oznacza przerwane wysyłanie.
    pub fn put(&self, pieces: Vec<Piece>) -> Result<()> {
        if pieces.is_empty() {
            return Ok(());
        }
        let mut g = self.changed.wait_while(self.q.lock().unwrap(), |s| s.bytes >= QUEUE_BYTES && !s.aborted).unwrap();
        if g.aborted {
            bail!("wysyłanie przerwane");
        }
        g.bytes += pieces.iter().map(|p| p.id.len as usize).sum::<usize>();
        g.items.extend(pieces);
        self.changed.notify_all();
        Ok(())
    }

    /// Zabiera tyle bloków, ile czeka: im wolniejsza sieć, tym większe paczki pytań.
    fn take(&self) -> Option<Vec<Piece>> {
        let mut g = self.changed.wait_while(self.q.lock().unwrap(), |s| s.items.is_empty() && !s.closed && !s.aborted).unwrap();
        let (mut out, mut bytes) = (Vec::new(), 0);
        while bytes < JOB_BYTES && out.len() < JOB_ITEMS && !g.aborted {
            let Some(p) = g.items.pop_front() else { break };
            bytes += p.id.len as usize;
            out.push(p);
        }
        g.bytes -= bytes;
        self.changed.notify_all();
        (!out.is_empty()).then_some(out)
    }

    fn abort(&self) {
        let mut g = self.q.lock().unwrap();
        g.aborted = true;
        g.items.clear();
        self.changed.notify_all();
    }
}

struct Close<'a>(&'a Queue);
impl Drop for Close<'_> {
    fn drop(&mut self) {
        self.0.q.lock().unwrap().closed = true;
        self.0.changed.notify_all();
    }
}
