//! Pula połączeń oraz równoległe wysyłanie i pobieranie bloków.
use super::Config;
use crate::chunk;
use crate::net::{Conn, Frame};
use crate::proto::*;
use anyhow::{bail, Context, Result};
use std::collections::VecDeque;
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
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

    /// Wysyła bloki bez czekania na potwierdzenia; `read` dostarcza treść
    /// albo `None`, gdy plik zdążył się zmienić.
    pub fn upload(&mut self, hashes: &[(Hash, u32)], read: impl Fn(usize) -> Option<Vec<u8>> + Sync) -> Result<()> {
        let next = AtomicUsize::new(0);
        self.parallel(hashes.iter().map(|h| h.1 as u64).sum(), |c| {
            while let Some(i) = Some(next.fetch_add(1, Relaxed)).filter(|i| *i < hashes.len()) {
                if let Some(raw) = read(i) {
                    c.chunk(&chunk::pack(hashes[i].0, raw))?;
                }
            }
            match c.call(&Req::Barrier)? {
                Resp::Done => Ok(()),
                _ => bail!("nieoczekiwana odpowiedź"),
            }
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
