//! The connection pool and parallel upload and download of chunks.
use super::{AccessKey, Config};
use crate::chunk::{self, Piece};
use crate::net::{open, Conn, Frame};
use crate::proto::*;
use anyhow::{bail, Result};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};

const CONNS: usize = 4;
const TIMEOUT: Duration = Duration::from_secs(90);
/// This much data is requested at once; two such requests are always in flight.
const GET_BYTES: u64 = 4 << 20;

/// Changes from the server together with the content of small files.
pub struct Page {
    pub items: Vec<Change>,
    pub more: bool,
    pub inline: HashMap<Hash, Vec<u8>>,
}

pub fn read_page(c: &mut Conn, r: Resp) -> Result<Page> {
    let Resp::Changes { items, more, inline: n } = r else { bail!("unexpected answer") };
    let mut inline = HashMap::new();
    for _ in 0..n {
        let Frame::Chunk(p) = c.frame()? else { bail!("the announced file content is missing") };
        inline.insert(p.hash, chunk::unpack(p)?);
    }
    Ok(Page { items, more, inline })
}

/// Signs this device in to an account and returns its own key. The password is not stored anywhere.
pub fn login(server: &str, email: &str, password: &str, device: &str) -> Result<AccessKey> {
    Conn::login(open(server)?, email, password, device)
}

/// Tells the server that this device disconnects for good. Without a connection it stays on the list in the panel.
pub fn forget(cfg: &Config) {
    if cfg.key.id.is_some() {
        let _ = connect(cfg, None).and_then(|(mut c, _, _)| c.call(&Req::Forget));
    }
}

/// With `since` it asks for changes right away; that answer must then be read first.
pub fn connect(cfg: &Config, since: Option<u64>) -> Result<(Conn, [u8; 16], u64)> {
    let hello = Req::Hello { proto: PROTO, folder: cfg.remote.clone(), device: cfg.device.clone(), since };
    let (c, Resp::Hello { folder_id, rev }) = Conn::client(|| open(&cfg.server), &cfg.key, &hello)? else {
        bail!("unexpected answer")
    };
    c.set_read_timeout(TIMEOUT)?;
    Ok((c, folder_id, rev))
}

pub struct Net {
    cfg: Config,
    conns: Vec<Conn>,
    used: Instant,
    old_wire: (u64, u64),
    /// The answer to the question about changes from the greeting is already on its way.
    asked: bool,
}

impl Net {
    pub fn new(cfg: Config) -> Net {
        Net { cfg, conns: vec![], used: Instant::now(), old_wire: (0, 0), asked: false }
    }

    pub fn wire(&self) -> (u64, u64) {
        self.conns.iter().fold(self.old_wire, |a, c| (a.0 + c.sent, a.1 + c.received))
    }

    pub fn reset(&mut self) {
        self.old_wire = self.wire();
        self.asked = false;
        self.conns.clear();
    }

    /// Ensures a fresh connection; returns the server's data if a new one was made. `since` is needed when
    /// `changes` is called right after.
    pub fn hello(&mut self, since: Option<u64>) -> Result<Option<([u8; 16], u64)>> {
        if self.used.elapsed() > Duration::from_secs(60) {
            self.reset();
        }
        self.used = Instant::now();
        if !self.conns.is_empty() {
            return Ok(None);
        }
        let (c, id, rev) = connect(&self.cfg, since)?;
        self.conns.push(c);
        self.asked = since.is_some();
        Ok(Some((id, rev)))
    }

    /// After any error the state of the protocol is unknown, so we drop the connections.
    fn guard<T>(&mut self, f: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.conns.is_empty() {
            self.conns.push(connect(&self.cfg, None)?.0);
        }
        let r = f(self);
        self.used = Instant::now();
        if r.is_err() {
            self.reset();
        }
        r
    }

    /// Sends chunks and a request in one go, without waiting in between.
    pub fn call(&mut self, first: &[Packed], r: &Req) -> Result<Resp> {
        self.guard(|n| {
            first.iter().try_for_each(|p| n.conns[0].chunk(p))?;
            n.conns[0].call(r)
        })
    }

    pub fn changes(&mut self, since: u64) -> Result<Page> {
        self.guard(|n| {
            let c = &mut n.conns[0];
            let r = if std::mem::take(&mut n.asked) { c.resp()? } else { c.call(&Req::Changes { since })? };
            read_page(c, r)
        })
    }

    /// Keeps one connection alive, so the next change does not wait for a new one to be made.
    pub fn keep_alive(&mut self) {
        if self.conns.is_empty() || self.used.elapsed() < Duration::from_secs(30) {
            return;
        }
        let ok = self.guard(|n| {
            let extra: Vec<Conn> = n.conns.drain(1..).collect();
            n.old_wire = extra.iter().fold(n.old_wire, |a, c| (a.0 + c.sent, a.1 + c.received));
            n.conns[0].set_read_timeout(Duration::from_secs(5))?;
            n.conns[0].call(&Req::Barrier)?;
            n.conns[0].set_read_timeout(TIMEOUT)
        });
        drop(ok); // after an error the connections are already dropped
    }

    /// Runs `f` in parallel on as many connections as the amount of data justifies. Work starts at once on the
    /// existing ones and new ones join when they are made. The second argument of `f` tells whether it is the main
    /// connection, which will carry the next request.
    fn parallel(&mut self, bytes: u64, f: impl Fn(&mut Conn, bool) -> Result<()> + Sync) -> Result<()> {
        let n = (bytes.div_ceil(1 << 20) as usize).clamp(1, CONNS);
        self.guard(|net| {
            let (cfg, missing) = (&net.cfg, n.saturating_sub(net.conns.len()));
            let used = n.min(net.conns.len());
            let done = AtomicBool::new(false);
            let new: Vec<Conn> = std::thread::scope(|s| {
                let (f, done) = (&f, &done);
                let extra: Vec<_> = (0..missing)
                    .map(|_| {
                        s.spawn(move || -> Result<Option<Conn>> {
                            // It works without the extra connection too, just slower.
                            let Ok((mut c, _, _)) = connect(cfg, None) else { return Ok(None) };
                            if !done.load(Relaxed) {
                                f(&mut c, false)?;
                            }
                            Ok(Some(c))
                        })
                    })
                    .collect();
                let old: Vec<_> = net.conns[..used].iter_mut().enumerate().map(|(i, c)| s.spawn(move || f(c, i == 0))).collect();
                let r = old.into_iter().map(|h| h.join().unwrap()).collect::<Vec<_>>().into_iter().collect::<Result<()>>();
                done.store(true, Relaxed);
                let new = extra.into_iter().map(|h| h.join().unwrap()).collect::<Result<Vec<_>>>();
                r.and(new)
            })?
            .into_iter()
            .flatten()
            .collect();
            net.conns.extend(new);
            Ok(())
        })
    }

    /// Sends chunks as `produce` puts them in the queue, so reading files and the transfer go on at the same time.
    /// Also returns the number of bytes the server did not have.
    pub fn upload<T: Send>(&mut self, bytes: u64, produce: impl FnOnce(&Queue) -> T + Send) -> Result<(T, u64)> {
        let q = Queue::default();
        let (seen, sent) = (Mutex::new(HashSet::new()), AtomicU64::new(0));
        std::thread::scope(|s| {
            let q = &q;
            let producer = s.spawn(move || {
                let _end = Close(q); // close the queue on a panic too
                produce(q)
            });
            let r = self.parallel(bytes, |c, main| {
                let r = (|| {
                    while let Some(mut job) = q.take() {
                        job.retain(|p| seen.lock().unwrap().insert(p.id.hash));
                        if job.is_empty() {
                            continue;
                        }
                        let Resp::Have(have) = c.call(&Req::Have(job.iter().map(|p| p.id.hash).collect()))? else {
                            bail!("unexpected answer")
                        };
                        if have.len() != job.len() {
                            bail!("incomplete answer from the server");
                        }
                        for (p, _) in job.into_iter().zip(have).filter(|x| !x.1) {
                            c.chunk(&chunk::pack(p.id.hash, p.bytes()))?;
                            sent.fetch_add(p.id.len as u64, Relaxed);
                        }
                    }
                    if main {
                        return c.flush(); // the commit goes through the same connection, after these chunks
                    }
                    match c.call(&Req::Barrier)? {
                        Resp::Done => Ok(()),
                        _ => bail!("unexpected answer"),
                    }
                })();
                if r.is_err() {
                    q.abort();
                }
                r
            });
            q.abort(); // when no connection was made at all, the producer must not wait
            let out = producer.join().unwrap();
            r.map(|_| (out, sent.load(Relaxed)))
        })
    }

    /// Downloads chunks; `sink` gets the content after its hash was verified.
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
        self.parallel(want.iter().map(|h| h.1 as u64).sum(), |c, _| {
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
                        Frame::Chunk(_) => bail!("the server sent a different chunk than requested"),
                        Frame::Msg(b) => match postcard::from_bytes(&b)? {
                            Resp::Err(e) => bail!("server: {e}"),
                            _ => bail!("unexpected answer"),
                        },
                    }
                }
            }
        })
    }
}

/// The queue of chunks to upload, limited in size so that a fast disk does not fill the memory.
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
    /// Waits for room in the queue; an error means the upload was interrupted.
    pub fn put(&self, pieces: Vec<Piece>) -> Result<()> {
        if pieces.is_empty() {
            return Ok(());
        }
        let mut g = self.changed.wait_while(self.q.lock().unwrap(), |s| s.bytes >= QUEUE_BYTES && !s.aborted).unwrap();
        if g.aborted {
            bail!("upload interrupted");
        }
        g.bytes += pieces.iter().map(|p| p.id.len as usize).sum::<usize>();
        g.items.extend(pieces);
        self.changed.notify_all();
        Ok(())
    }

    /// Takes as many chunks as are waiting: the slower the network, the larger the batches of questions.
    pub fn take(&self) -> Option<Vec<Piece>> {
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

pub struct Close<'a>(pub &'a Queue);
impl Drop for Close<'_> {
    fn drop(&mut self) {
        self.0.q.lock().unwrap().closed = true;
        self.0.changed.notify_all();
    }
}
