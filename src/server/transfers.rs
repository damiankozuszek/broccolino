//! Large files from the browser in parts, and download progress. A broken connection costs at most one part, and a
//! proxy never sees a request larger than `PART`.
use super::files::{Res, Scope};
use super::web::{refuse, Panel, Refuse, Reply};
use crate::proto::Hash;
use super::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use tiny_http::Request;

pub(super) const PART: u64 = 4 << 20;
/// This many parts may be ahead of the earliest missing one; they wait in memory.
const AHEAD: u64 = 8;
/// After such a pause an upload is lost, and when there is no room for new ones, already after a shorter one.
const IDLE: Duration = Duration::from_secs(6 * 3600);
const QUIET: Duration = Duration::from_secs(120);
const MAX_UPLOADS: usize = 64;
const MAX_TRACKS: usize = 1000;

struct Upload {
    who: String,
    space: String,
    /// The path from the request; the rights and the name are checked once more when saving.
    path: String,
    size: u64,
    time: Option<i64>,
    used: Mutex<Instant>,
    data: Mutex<Data>,
}

#[derive(Default)]
struct Data {
    feed: chunk::Feed,
    /// The number of the part `feed` is waiting for, and those that came before it.
    next: u64,
    early: BTreeMap<u64, Vec<u8>>,
    failed: Option<String>,
}

#[derive(Default)]
pub(super) struct Transfers {
    uploads: Mutex<HashMap<String, Arc<Upload>>>,
    /// The results of saved files: a repeated request will not save them a second time.
    done: Mutex<HashMap<String, (Value, Instant)>>,
    tracks: Mutex<HashMap<String, Arc<Track>>>,
}

/// A download whose progress the panel shows.
pub(super) struct Track {
    sent: AtomicU64,
    size: AtomicU64,
    ended: AtomicBool,
    stopped: AtomicBool,
    made: Instant,
}

/// The body of an answer that counts how much was sent and can be interrupted.
struct Tracked {
    body: Box<dyn Read + Send>,
    t: Arc<Track>,
}

impl Read for Tracked {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        if self.t.stopped.load(Relaxed) {
            return Err(std::io::Error::other("pobieranie anulowane"));
        }
        let n = self.body.read(b)?;
        self.t.sent.fetch_add(n as u64, Relaxed);
        Ok(n)
    }
}

impl Drop for Tracked {
    fn drop(&mut self) {
        self.t.ended.store(true, Relaxed);
    }
}

fn who(s: &Scope) -> String {
    format!("{}/{}", s.user.as_ref().map_or(0, |u| u.id), s.token())
}

impl Panel {
    pub(super) fn upload_start(&self, s: &Scope, path: &str, body: &Value) -> Reply {
        let (Some(size), who) = (body["size"].as_u64(), who(s)) else { return refuse(400, "no file size") };
        let (dir, name) = self.new_name(s, path)?;
        let all = &self.transfers.uploads;
        let mut g = all.lock().unwrap();
        g.retain(|_, u| u.used.lock().unwrap().elapsed() < IDLE);
        if g.len() >= MAX_UPLOADS {
            g.retain(|_, u| u.used.lock().unwrap().elapsed() < QUIET);
        }
        if g.len() >= MAX_UPLOADS {
            return refuse(429, "the server is receiving too many files now");
        }
        // Files on their way need space too, as long as somebody is still sending them.
        let coming: u64 = g.values().filter(|u| u.space == s.space.name && u.used.lock().unwrap().elapsed() < QUIET).map(|u| u.size).sum();
        let real = if dir.is_empty() { name } else { format!("{dir}/{name}") };
        if s.room(&self.sh, &real)?.unwrap_or(1 << 42).saturating_sub(coming) < size {
            return refuse(413, "there is not enough space on the server");
        }
        let id = util::to_hex(&util::random::<16>());
        let u = Upload { who, space: s.space.name.clone(), path: path.into(), size, time: body["time"].as_i64(), used: Mutex::new(Instant::now()), data: Mutex::default() };
        g.insert(id.clone(), Arc::new(u));
        Ok(json!({ "id": id, "part": PART }))
    }

    fn upload(&self, s: &Scope, id: &str) -> Res<Arc<Upload>> {
        let g = self.transfers.uploads.lock().unwrap();
        let Some(u) = g.get(id).filter(|u| u.who == who(s)) else { return refuse(410, "the server no longer remembers this upload; start it again") };
        *u.used.lock().unwrap() = Instant::now();
        Ok(u.clone())
    }

    /// One part of a file. A repeated one does no harm: the first that arrived whole counts.
    pub(super) fn upload_part(&self, rq: &mut Request, s: &Scope, id: &str, n: u64) -> Reply {
        let u = self.upload(s, id)?;
        let want = u.size.saturating_sub(n.saturating_mul(PART)).min(PART);
        if want == 0 || rq.body_length().is_some_and(|l| l as u64 != want) {
            return refuse(400, "invalid part of the file");
        }
        let mut b = Vec::with_capacity(want as usize);
        rq.as_reader().take(want + 1).read_to_end(&mut b).map_err(|_| Refuse(400, "the connection was interrupted".into()))?;
        if b.len() as u64 != want {
            return refuse(400, "the connection was interrupted");
        }
        let mut g = u.data.lock().unwrap();
        if let Some(e) = &g.failed {
            return refuse(500, e);
        }
        if n >= g.next + AHEAD {
            return refuse(429, "the earlier parts have not arrived yet");
        }
        if n >= g.next {
            g.early.insert(n, b);
        }
        while let Some(b) = { let k = g.next; g.early.remove(&k) } {
            g.next += 1;
            if let Err(e) = g.feed.push(&b, |v| self.keep(&s.space, v)) {
                return Err(self.broken(&mut g, e));
            }
        }
        *u.used.lock().unwrap() = Instant::now();
        Ok(json!({}))
    }

    fn keep(&self, space: &Space, v: &[(Hash, &[u8])]) -> Result<()> {
        use rayon::prelude::*;
        v.par_iter().try_for_each(|(h, b)| self.sh.store.put(&chunk::pack(*h, b)).map(drop))?;
        space.with_known(|k| k.extend(v.iter().map(|x| x.0)))
    }

    /// A disk error: further parts will not help any more.
    fn broken(&self, d: &mut Data, e: anyhow::Error) -> Refuse {
        eprintln!("upload from the panel: {e:#}");
        let text = "the server cannot save the data; check the free space on its disk";
        *d = Data { failed: Some(text.into()), ..Data::default() };
        Refuse(500, text.into())
    }

    pub(super) fn upload_done(&self, s: &Scope, id: &str) -> Reply {
        let key = format!("{}:{id}", who(s));
        if let Some(v) = self.finished(&key) {
            return Ok(v);
        }
        let u = self.upload(s, id)?;
        let mut g = u.data.lock().unwrap();
        // While waiting for the lock we may have missed the same request.
        if let Some(v) = self.finished(&key) {
            return Ok(v);
        }
        if let Some(e) = &g.failed {
            return refuse(500, e);
        }
        if g.next < u.size.div_ceil(PART) {
            return refuse(409, "not all parts have arrived yet");
        }
        if let Err(e) = g.feed.end(|v| self.keep(&s.space, v)) {
            return Err(self.broken(&mut g, e));
        }
        let c = Content { kind: Kind::File, size: g.feed.size, mtime: self.mtime(u.time), chunks: g.feed.chunks.clone() };
        let v = self.save_new(s, &u.path, c)?;
        self.remember(key, &v);
        drop(g);
        self.transfers.uploads.lock().unwrap().remove(id);
        Ok(v)
    }

    pub(super) fn upload_cancel(&self, s: &Scope, id: &str) -> Reply {
        self.transfers.uploads.lock().unwrap().retain(|k, u| k != id || u.who != who(s));
        Ok(json!({}))
    }

    /// The result of a request that already succeeded, though the answer may not have arrived.
    pub(super) fn finished(&self, key: &str) -> Option<Value> {
        self.transfers.done.lock().unwrap().get(key).map(|v| v.0.clone())
    }

    pub(super) fn remember(&self, key: String, v: &Value) {
        let mut g = self.transfers.done.lock().unwrap();
        g.retain(|_, x| x.1.elapsed() < Duration::from_secs(3600));
        g.insert(key, (v.clone(), Instant::now()));
    }

    pub(super) fn once(s: &Scope, id: &str) -> String {
        format!("{}:once:{id}", who(s))
    }

    /// Attaches a counter to a download. The browser draws the number at random, so nobody else knows it.
    pub(super) fn track(&self, id: &str, f: &mut super::files::File) -> Res<()> {
        if id.len() != 32 {
            return refuse(400, "invalid download");
        }
        let mut g = self.transfers.tracks.lock().unwrap();
        self.tidy(&mut g);
        // The browser retries a broken download by itself; it will not get a cancelled one any more.
        if g.get(id).is_some_and(|t| t.stopped.load(Relaxed)) {
            return refuse(410, "this download was cancelled");
        }
        let t = Arc::new(Track { sent: AtomicU64::new(0), size: AtomicU64::new(f.size), ended: AtomicBool::new(false), stopped: AtomicBool::new(false), made: Instant::now() });
        g.insert(id.into(), t.clone());
        let body = std::mem::replace(&mut f.body, Box::new(std::io::empty()));
        f.body = Box::new(Tracked { body, t });
        Ok(())
    }

    fn tidy(&self, g: &mut HashMap<String, Arc<Track>>) {
        let old = if g.len() < MAX_TRACKS { 86400 } else { 600 };
        g.retain(|_, t| !(t.ended.load(Relaxed) || t.stopped.load(Relaxed)) || t.made.elapsed().as_secs() < old);
    }

    pub(super) fn tracks(&self, ids: &str) -> Reply {
        let g = self.transfers.tracks.lock().unwrap();
        let one = |t: &Arc<Track>| json!({ "sent": t.sent.load(Relaxed), "size": t.size.load(Relaxed), "ended": t.ended.load(Relaxed) });
        Ok(Value::Object(ids.split(',').take(100).filter_map(|i| Some((i.to_string(), one(g.get(i)?)))).collect()))
    }

    pub(super) fn track_stop(&self, id: &str) -> Reply {
        let mut g = self.transfers.tracks.lock().unwrap();
        self.tidy(&mut g);
        if id.len() == 32 && (g.contains_key(id) || g.len() < 2 * MAX_TRACKS) {
            let new = || Arc::new(Track { sent: AtomicU64::new(0), size: AtomicU64::new(0), ended: AtomicBool::new(true), stopped: AtomicBool::new(true), made: Instant::now() });
            g.entry(id.into()).or_insert_with(new).stopped.store(true, Relaxed);
        }
        Ok(json!({}))
    }
}
