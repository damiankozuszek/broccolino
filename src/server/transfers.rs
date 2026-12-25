//! Duże pliki z przeglądarki w częściach i postęp pobierania. Zerwane połączenie kosztuje najwyżej
//! jedną część, a pośrednik (proxy) nigdy nie widzi żądania większego niż `PART`.
use super::files::{Res, Scope};
use super::web::{refuse, Panel, Refuse, Reply};
use crate::proto::Hash;
use super::*;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use tiny_http::Request;

pub(super) const PART: u64 = 4 << 20;
/// Tyle części może wyprzedzić najwcześniejszą brakującą; czekają w pamięci.
const AHEAD: u64 = 8;
/// Po takiej przerwie wysyłanie przepada, a gdy brakuje miejsca na nowe, już po krótszej.
const IDLE: Duration = Duration::from_secs(6 * 3600);
const QUIET: Duration = Duration::from_secs(120);
const MAX_UPLOADS: usize = 64;
const MAX_TRACKS: usize = 1000;

struct Upload {
    who: String,
    space: String,
    /// Ścieżka z żądania; prawa i nazwę sprawdzamy jeszcze raz przy zapisie.
    path: String,
    size: u64,
    time: Option<i64>,
    used: Mutex<Instant>,
    data: Mutex<Data>,
}

#[derive(Default)]
struct Data {
    feed: chunk::Feed,
    /// Numer części, na którą czeka `feed`, i te, które przyszły przed nią.
    next: u64,
    early: BTreeMap<u64, Vec<u8>>,
    failed: Option<String>,
}

#[derive(Default)]
pub(super) struct Transfers {
    uploads: Mutex<HashMap<String, Arc<Upload>>>,
    /// Wyniki zapisanych plików: powtórzone żądanie nie zapisze ich drugi raz.
    done: Mutex<HashMap<String, (Value, Instant)>>,
    tracks: Mutex<HashMap<String, Arc<Track>>>,
}

/// Pobieranie, którego postęp pokazuje panel.
pub(super) struct Track {
    sent: AtomicU64,
    size: AtomicU64,
    ended: AtomicBool,
    stopped: AtomicBool,
    made: Instant,
}

/// Treść odpowiedzi, która liczy, ile już wysłano, i daje się przerwać.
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
        let (Some(size), who) = (body["size"].as_u64(), who(s)) else { return refuse(400, "brak rozmiaru pliku") };
        let (dir, name) = self.new_name(s, path)?;
        let all = &self.transfers.uploads;
        let mut g = all.lock().unwrap();
        g.retain(|_, u| u.used.lock().unwrap().elapsed() < IDLE);
        if g.len() >= MAX_UPLOADS {
            g.retain(|_, u| u.used.lock().unwrap().elapsed() < QUIET);
        }
        if g.len() >= MAX_UPLOADS {
            return refuse(429, "serwer odbiera teraz zbyt wiele plików");
        }
        // Pliki w drodze też potrzebują miejsca, o ile ktoś je jeszcze wysyła.
        let coming: u64 = g.values().filter(|u| u.space == s.space.name && u.used.lock().unwrap().elapsed() < QUIET).map(|u| u.size).sum();
        let real = if dir.is_empty() { name } else { format!("{dir}/{name}") };
        if s.room(&self.sh, &real)?.unwrap_or(1 << 42).saturating_sub(coming) < size {
            return refuse(413, "brakuje miejsca na serwerze");
        }
        let id = util::to_hex(&util::random::<16>());
        let u = Upload { who, space: s.space.name.clone(), path: path.into(), size, time: body["time"].as_i64(), used: Mutex::new(Instant::now()), data: Mutex::default() };
        g.insert(id.clone(), Arc::new(u));
        Ok(json!({ "id": id, "part": PART }))
    }

    fn upload(&self, s: &Scope, id: &str) -> Res<Arc<Upload>> {
        let g = self.transfers.uploads.lock().unwrap();
        let Some(u) = g.get(id).filter(|u| u.who == who(s)) else { return refuse(410, "serwer nie pamięta już tego wysyłania; zacznij je od nowa") };
        *u.used.lock().unwrap() = Instant::now();
        Ok(u.clone())
    }

    /// Jedna część pliku. Powtórzona nie szkodzi: liczy się pierwsza, która doszła w całości.
    pub(super) fn upload_part(&self, rq: &mut Request, s: &Scope, id: &str, n: u64) -> Reply {
        let u = self.upload(s, id)?;
        let want = u.size.saturating_sub(n.saturating_mul(PART)).min(PART);
        if want == 0 || rq.body_length().is_some_and(|l| l as u64 != want) {
            return refuse(400, "nieprawidłowa część pliku");
        }
        let mut b = Vec::with_capacity(want as usize);
        rq.as_reader().take(want + 1).read_to_end(&mut b).map_err(|_| Refuse(400, "połączenie zostało przerwane".into()))?;
        if b.len() as u64 != want {
            return refuse(400, "połączenie zostało przerwane");
        }
        let mut g = u.data.lock().unwrap();
        if let Some(e) = &g.failed {
            return refuse(500, e);
        }
        if n >= g.next + AHEAD {
            return refuse(429, "wcześniejsze części jeszcze nie doszły");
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

    /// Błąd dysku: dalsze części nic już nie dadzą.
    fn broken(&self, d: &mut Data, e: anyhow::Error) -> Refuse {
        eprintln!("wysyłanie z panelu: {e:#}");
        let text = "serwer nie może zapisać danych; sprawdź wolne miejsce na jego dysku";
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
        // Czekając na blokadę, mogliśmy minąć się z tym samym żądaniem.
        if let Some(v) = self.finished(&key) {
            return Ok(v);
        }
        if let Some(e) = &g.failed {
            return refuse(500, e);
        }
        if g.next < u.size.div_ceil(PART) {
            return refuse(409, "nie doszły jeszcze wszystkie części");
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

    /// Wynik żądania, które już się udało, choć odpowiedź mogła nie dojść.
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

    /// Dopina licznik do pobierania. Numer losuje przeglądarka, więc nikt inny go nie zna.
    pub(super) fn track(&self, id: &str, f: &mut super::files::File) -> Res<()> {
        if id.len() != 32 {
            return refuse(400, "nieprawidłowe pobieranie");
        }
        let mut g = self.transfers.tracks.lock().unwrap();
        self.tidy(&mut g);
        // Przeglądarka sama ponawia zerwane pobieranie; anulowanego już nie dostanie.
        if g.get(id).is_some_and(|t| t.stopped.load(Relaxed)) {
            return refuse(410, "to pobieranie zostało anulowane");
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
