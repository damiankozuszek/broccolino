//! A backup server: a second computer that keeps an always current copy of the whole server. It connects like a device,
//! with the key of the server, and the server sends it every change within a second.
//!
//! Chunks travel only when the copy does not have them yet, so they are compressed and never repeated, as on the server.
//! Databases travel as single rows. The server notes which rows changed in temporary tables; after its restart it sends
//! the databases whole, which is little compared with the files.
use super::*;
use crate::client::update;
use crate::{look, net};
use crate::proto::MirrorPart as Part;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Raise it when the messages change, or the layout of the databases so that an older program could not go on with them.
/// Copies with the previous number do not know `look.db` yet and do not get it.
const FORMAT: u32 = 2;
const OLDEST: u32 = 1;
/// In the data directory of the copy: how far it got. Without it the directory belongs to an ordinary server.
const MARK: &str = "copy.json";
/// In the data directory of the server: when the copy was last complete.
const SEEN: &str = "backup-server.json";
const PIECE: usize = 4 << 20;
/// So often both sides check whether they still hear each other.
const PULSE: Duration = Duration::from_secs(10);
/// After this time without a complete copy the owner gets a message, and changes are no longer noted down for it.
const LONG: i64 = 86400;

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Seen {
    id: [u8; 16],
    /// Seconds since the epoch; 0: never complete yet.
    last: i64,
    lang: String,
    warned: bool,
}

/// What the server knows about its copy.
pub(super) struct Copying {
    file: PathBuf,
    seen: Option<Seen>,
    /// Which connection serves the copy now.
    online: Option<u64>,
    connections: u64,
    /// The numbers of changes are valid only together with this one, drawn at the start.
    boot: u64,
    seq: u64,
    /// Up to this number the copy has everything.
    acked: u64,
    /// Bytes still to be sent.
    left: u64,
    current: bool,
    /// The state of the accounts sent last, and with which number.
    accounts: (u64, u64),
    /// The same for the look.
    look: (u64, u64),
    /// The version of the copy and its trouble with the update. Empty before 0.5.7.
    program: (String, String),
}

impl Copying {
    pub fn load(data: &Path) -> Copying {
        let file = data.join(SEEN);
        let seen = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok());
        Copying { file, seen, online: None, connections: 0, boot: u64::from_le_bytes(util::random()), seq: 0, acked: 0, left: 0, current: false, accounts: (0, 0), look: (0, 0), program: Default::default() }
    }

    fn save(&self) {
        let r = match &self.seen {
            Some(s) => serde_json::to_vec(s).map_err(Into::into).and_then(|b| std::fs::write(&self.file, b)),
            None => std::fs::remove_file(&self.file),
        };
        if let Err(e) = r.or_else(|e| if e.kind() == std::io::ErrorKind::NotFound { Ok(()) } else { Err(e) }) {
            eprintln!("{}: {e}", self.file.display());
        }
    }
}

/// The names of the directories with the data of accounts, and the empty one of the owner.
fn spaces(data: &Path) -> Result<Vec<String>> {
    let mut names = vec![String::new()];
    let dir = data.join("spaces");
    if dir.exists() {
        for e in std::fs::read_dir(dir)? {
            names.push(e?.file_name().into_string().ok().context("foreign file in the spaces directory")?);
        }
    }
    Ok(names)
}

fn db_of(space: &str) -> String {
    if space.is_empty() { "meta.db".into() } else { format!("spaces/{space}/meta.db") }
}

/// Sends a whole database. It may be large, so it goes through a temporary file and in pieces.
fn send_db(c: &mut Conn, data: &Path, db: &str, pinned: rusqlite::Connection) -> Result<()> {
    std::fs::create_dir_all(data.join("tmp"))?;
    let tmp = data.join("tmp").join(util::to_hex(&util::random::<8>()));
    let r = (|| {
        util::write_private(&tmp, b"")?;
        util::copy_db(pinned, &tmp)?;
        let mut f = File::open(&tmp)?;
        loop {
            let mut b = Vec::new();
            (&mut f).take(PIECE as u64).read_to_end(&mut b)?;
            if b.is_empty() {
                return Ok(());
            }
            c.msg(&Resp::Mirror(Part::File { db: db.into(), data: zstd::encode_all(&b[..], 1)? }))?;
        }
    })();
    let _ = std::fs::remove_file(&tmp);
    r
}

impl Shared {
    /// Serves the copy until the connection ends.
    pub(super) fn serve_copy(&self, c: &mut Conn, format: u32, id: [u8; 16], at: Option<(u64, u64)>) -> Result<()> {
        if !(OLDEST..=FORMAT).contains(&format) {
            bail!("the backup server has a different version than the main one; update both");
        }
        let mine = {
            let mut g = self.copying.lock().unwrap();
            if g.online.is_some() && g.seen.as_ref().is_some_and(|s| s.id != id) {
                bail!("another backup server is already connected");
            }
            if g.seen.as_ref().is_none_or(|s| s.id != id) {
                g.seen = Some(Seen { id, ..Default::default() });
                g.save();
            }
            g.connections += 1;
            g.online = Some(g.connections);
            (g.acked, g.current, g.left) = (at.filter(|a| a.0 == g.boot).map_or(0, |a| a.1), false, 0);
            g.program = Default::default();
            g.connections
        };
        let r = self.mirror_loop(c, mine, format);
        let mut g = self.copying.lock().unwrap();
        if g.online == Some(mine) {
            (g.online, g.current) = (None, false);
            g.save();
        }
        r
    }

    fn mirror_loop(&self, c: &mut Conn, mine: u64, format: u32) -> Result<()> {
        c.set_read_timeout(Duration::from_secs(900))?; // the copy may be writing a lot of data to a slow disk
        let (mut sent, mut saved) = (None::<Instant>, None::<Instant>);
        loop {
            let (seq, acked) = {
                let mut g = self.copying.lock().unwrap();
                if g.online != Some(mine) {
                    bail!("another backup server is already connected");
                }
                g.seq += 1;
                (g.seq, g.acked)
            };
            // The time of this picture: what comes later is not in it.
            let time = accounts::now();
            let (mut whole, mut rows) = (Vec::new(), Vec::new());
            let names = {
                // With this lock nobody is copying changes between shared folders, so the accounts agree with each other.
                let _still = self.shares.write().unwrap();
                let names = spaces(&self.data)?;
                for n in &names {
                    match self.space(n)?.meta.collect(seq, acked)? {
                        Collected::Whole(p) => whole.push((db_of(n), p)),
                        Collected::Rows(r) if !r.is_empty() => rows.push((db_of(n), r)),
                        _ => {}
                    }
                }
                let mut g = self.copying.lock().unwrap();
                if acked < g.accounts.1 || g.accounts.1 == 0 || self.accounts.changes() != g.accounts.0 {
                    let (n, p) = self.accounts.pin()?;
                    g.accounts = (n, seq);
                    whole.push(("accounts.db".into(), p));
                }
                if format >= 2 && (acked < g.look.1 || g.look.1 == 0 || self.look.changes() != g.look.0) {
                    let (n, p) = self.look.pin()?;
                    g.look = (n, seq);
                    whole.push(("look.db".into(), p));
                }
                names
            };
            if whole.is_empty() && rows.is_empty() && sent.is_some_and(|t| t.elapsed() < PULSE) {
                let g = self.news.lock().unwrap();
                // Not every change wakes us up, e.g. emptying the trash does not.
                drop(self.changed.wait_timeout(g, Duration::from_secs(1)).unwrap());
                continue;
            }
            if !whole.is_empty() || !rows.is_empty() {
                self.copying.lock().unwrap().current = false;
            }
            for (db, p) in whole {
                send_db(c, &self.data, &db, p)?;
            }
            for (db, r) in rows {
                for part in r.chunks(1000) {
                    c.msg(&Resp::Mirror(Part::Rows { db: db.clone(), rows: part.to_vec() }))?;
                }
            }
            c.msg(&Resp::Mirror(Part::End { boot: self.copying.lock().unwrap().boot, seq, spaces: names }))?;
            c.flush()?;
            loop {
                let Frame::Msg(b) = c.frame()? else { bail!("unexpected data chunk") };
                match postcard::from_bytes(&b)? {
                    Req::Fetch { chunks, left } => {
                        self.copying.lock().unwrap().left = left;
                        // Something may have been deleted in the meantime; the next changes will tell the copy so.
                        let found: Vec<Option<Packed>> = chunks.iter().map(|h| if self.store.has(h) { self.store.get(h).map(Some) } else { Ok(None) }).collect::<Result<_>>()?;
                        c.msg(&Resp::Have(found.iter().map(Option::is_some).collect()))?;
                        found.iter().flatten().try_for_each(|p| c.chunk(p))?;
                        c.flush()?;
                    }
                    Req::Copied(n) if n == seq => break,
                    Req::Program { version, trouble } => self.copying.lock().unwrap().program = (version, trouble),
                    _ => bail!("unexpected answer"),
                }
            }
            sent = Some(Instant::now());
            let mut g = self.copying.lock().unwrap();
            if g.online != Some(mine) {
                bail!("another backup server is already connected");
            }
            (g.acked, g.left, g.current) = (seq, 0, true);
            if let Some(s) = &mut g.seen {
                (s.last, s.warned) = (time, false);
            }
            if saved.is_none_or(|t| t.elapsed() > Duration::from_secs(60)) {
                g.save();
                saved = Some(Instant::now());
            }
        }
    }

    /// The state for the panel.
    pub(super) fn copy_state(&self, lang: &str) -> serde_json::Value {
        let mut g = self.copying.lock().unwrap();
        let (online, mut current, left) = (g.online.is_some(), g.current, g.left);
        let (version, trouble) = g.program.clone();
        let Some(s) = &mut g.seen else { return serde_json::Value::Null };
        let last = s.last;
        current &= accounts::now() - last < 60; // a computer that lost power does not say goodbye
        if s.lang != lang {
            s.lang = lang.into(); // for the message about trouble
            g.save();
        }
        serde_json::json!({ "online": online, "current": current, "left": left, "last": last, "version": version, "trouble": crate::i18n::Lang::from_code(lang).unwrap_or_default().tr(&trouble) })
    }

    /// The copy is not used any more.
    pub(super) fn forget_copy(&self) -> Result<()> {
        let mut g = self.copying.lock().unwrap();
        if g.online.is_some() {
            bail!("the backup server is connected; stop it first");
        }
        g.seen = None;
        g.save();
        Ok(())
    }

    /// A backup that silently stopped working is worse than none, so the owner gets a message.
    pub(super) fn watch_copy(&self) {
        loop {
            std::thread::sleep(Duration::from_secs(600));
            let lang = {
                let mut g = self.copying.lock().unwrap();
                let quiet = g.online.is_none();
                let Some(s) = &mut g.seen else { continue };
                if s.last == 0 || accounts::now() - s.last < LONG {
                    continue;
                }
                let (lang, warned) = (s.lang.clone(), std::mem::replace(&mut s.warned, true));
                if quiet {
                    for s in self.spaces.lock().unwrap().values() {
                        s.meta.stop_collecting();
                    }
                    g.boot = u64::from_le_bytes(util::random());
                }
                if warned {
                    continue;
                }
                g.save();
                crate::i18n::Lang::from_code(&lang).unwrap_or_default()
            };
            eprintln!("WARNING: the backup server has had no complete copy for over a day");
            let r = (|| {
                let (Some(mail), Some(u)) = (self.accounts.mail()?, self.accounts.owner()?) else { return Ok(()) };
                mail.send(&u.email, &lang.tr("Broccolino: no connection with the backup server").replace(look::NAME, self.look.brand()?.title()), lang.tr("The backup server has had no complete copy of the files for over a day. Check whether it is running and connected with the network.\n"))
            })();
            if let Err(e) = r {
                eprintln!("the message about the backup server could not be sent: {e:#}");
            }
        }
    }
}

// ---- the copy ----

#[derive(Serialize, Deserialize)]
struct Mark {
    id: [u8; 16],
    at: Option<(u64, u64)>,
    /// `FORMAT` of the program that wrote the copy.
    #[serde(default)]
    format: u32,
}

impl Mark {
    fn read(data: &Path) -> Result<Option<Mark>> {
        let p = data.join(MARK);
        Ok(if p.exists() { Some(serde_json::from_slice(&std::fs::read(p)?)?) } else { None })
    }

    fn save(&self, data: &Path) -> Result<()> {
        let tmp = data.join("copy.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(self)?)?;
        File::options().write(true).open(&tmp)?.sync_all()?;
        Ok(std::fs::rename(tmp, data.join(MARK))?)
    }
}

/// A copy started as an ordinary server takes the place of the main one.
pub(super) fn take_over(data: &Path) -> Result<()> {
    let Some(m) = Mark::read(data)? else { return Ok(()) };
    if m.at.is_none() {
        bail!("this copy of the main server was never finished; it cannot take its place");
    }
    if m.format > FORMAT {
        bail!("this copy was made by a newer version; update Broccolino on this computer first");
    }
    // The copy may be a moment behind. Devices recognize by this that they have to compare everything.
    for n in spaces(data)? {
        let meta = Meta::open(&data.join(db_of(&n)))?;
        meta.mark_restored()?;
        meta.close()?;
    }
    std::fs::remove_file(data.join(MARK))?;
    let _ = std::fs::remove_dir_all(data.join("program"));
    println!("this copy now takes the place of the main server");
    Ok(())
}

/// The program of the backup server.
pub struct Copy {
    data: PathBuf,
    server: String,
    key: [u8; 32],
    mark: Mark,
    store: Store,
    cleaned: Instant,
    clean_every: Duration,
    renewal: renew::Renewal,
    _lock: File,
}

impl Copy {
    /// `server`: the address of the main server. Its `key.txt` has to be in the data directory already.
    pub fn open(data: &Path, server: &str, keep: Keep) -> Result<Copy> {
        std::fs::create_dir_all(data)?;
        let lock = File::create(data.join("lock"))?;
        // The previous program may still be closing.
        (0..40).any(|n| lock.try_lock().is_ok() || { std::thread::sleep(Duration::from_millis(n * 10)); false }).then_some(()).context("the data directory is used by another server process")?;
        let key = std::fs::read_to_string(data.join("key.txt")).ok().context("the key of the main server is missing; copy its file key.txt into the data directory of the backup server")?;
        let mark = match Mark::read(data)? {
            Some(m) if m.format > FORMAT => bail!("this copy was made by a newer version; update Broccolino on this computer first"),
            Some(m) => Mark { format: FORMAT, ..m },
            None if data.join("meta.db").exists() || data.join("accounts.db").exists() => bail!("this data directory belongs to an ordinary server; a backup server needs an empty one"),
            None => {
                let m = Mark { id: util::random(), at: None, format: FORMAT };
                m.save(data)?;
                m
            }
        };
        let store = Store::open_sized(&data.join("packs"), keep.pack_size)?;
        Ok(Copy { data: data.into(), server: server.into(), key: util::parse_key(&key)?, mark, store, cleaned: Instant::now(), clean_every: keep.interval, renewal: renew::Renewal::new(data), _lock: lock })
    }

    /// Follows the main server for ever.
    pub fn run(mut self) -> ! {
        let mut said = String::new();
        loop {
            let e = match self.follow(&mut said) {
                Ok(()) => continue,
                Err(e) => format!("{e:#}"),
            };
            self.renewal.pass_on();
            if e != said {
                eprintln!("{e}");
                said = e;
            }
            std::thread::sleep(Duration::from_secs(3));
        }
    }

    fn follow(&mut self, said: &mut String) -> Result<()> {
        let server = net::find_server(&self.server)?;
        let hello = Req::Hello { proto: PROTO, folder: "/".into(), device: "backup server".into(), since: None };
        let (mut c, _) = Conn::client(|| net::open(&server), &self.key.into(), &hello)?;
        c.set_read_timeout(Duration::from_secs(600))?;
        // Asked before the copying starts, because an old program may not be able to copy any more.
        c.msg(&Req::Look)?;
        c.flush()?;
        let Resp::Look { version: main, .. } = c.resp()? else { bail!("unexpected answer") };
        self.renewal.want(&main);
        let (listens, mut told) = (update::numbers(&main) >= Some([0, 5, 7]), None);
        c.msg(&Req::Mirror { format: FORMAT, id: self.mark.id, at: self.mark.at })?;
        c.flush()?;
        let tmp = self.data.join("tmp");
        let _ = std::fs::remove_dir_all(&tmp);
        std::fs::create_dir_all(&tmp)?;
        loop {
            let (mut files, mut rows) = (BTreeMap::<String, PathBuf>::new(), BTreeMap::<String, Vec<RowChange>>::new());
            let (boot, seq, names) = loop {
                let Resp::Mirror(part) = c.resp()? else { bail!("unexpected answer") };
                match part {
                    Part::File { db, data } => {
                        check_name(&db)?;
                        let n = files.len();
                        let p = files.entry(db).or_insert_with(|| tmp.join(n.to_string()));
                        if !p.exists() {
                            util::write_private(p, b"")?;
                        }
                        File::options().append(true).open(p)?.write_all(&zstd::decode_all(&data[..])?)?;
                    }
                    Part::Rows { db, rows: r } => {
                        check_name(&db)?;
                        rows.entry(db).or_default().extend(r);
                    }
                    Part::End { boot, seq, spaces } => break (boot, seq, spaces),
                }
            };
            if !files.is_empty() || !rows.is_empty() {
                self.fetch(&mut c, &files, &rows)?;
                self.apply(files, rows, &names)?;
            }
            self.mark.at = Some((boot, seq));
            self.mark.save(&self.data)?;
            self.renewal.want(&main);
            let report = self.renewal.report();
            if listens && told.as_ref() != Some(&report) {
                c.msg(&Req::Program { version: report.0.clone(), trouble: report.1.clone() })?;
                told = Some(report);
            }
            c.msg(&Req::Copied(seq))?;
            c.flush()?;
            self.renewal.pass_on();
            if !std::mem::take(said).eq("ok") {
                println!("the copy of {server} is up to date");
            }
            *said = "ok".into();
            // Here nothing is on the way, so the databases tell exactly which chunks are needed.
            if self.cleaned.elapsed() > self.clean_every {
                self.cleaned = Instant::now();
                let mut live = HashSet::new();
                for n in spaces(&self.data)? {
                    live.extend(contents(&self.data.join(db_of(&n)))?.into_iter().map(|c| c.hash));
                }
                let freed = self.store.sweep(&live, Instant::now())?;
                if freed > 0 {
                    println!("cleanup: {:.1} MB freed, the data takes {:.1} MB", freed as f64 / 1e6, self.store.disk_bytes() as f64 / 1e6);
                }
            }
        }
    }

    /// Downloads the chunks the new databases point to. They have to be on the disk before the databases.
    fn fetch(&self, c: &mut Conn, files: &BTreeMap<String, PathBuf>, rows: &BTreeMap<String, Vec<RowChange>>) -> Result<()> {
        let mut need: HashMap<Hash, u32> = HashMap::new();
        for (_, p) in files.iter().filter(|f| f.0.ends_with("meta.db")) {
            need.extend(contents(p)?.into_iter().map(|c| (c.hash, c.len)));
        }
        for r in rows.values().flatten().filter_map(|r| r.row.as_ref()) {
            // The content of a file is the only blob in these tables, apart from the identifiers of folders.
            for b in r.iter().filter_map(|x| if let Cell::Blob(b) = x { Some(b) } else { None }) {
                if let Ok(ct) = postcard::from_bytes::<Content>(b) {
                    need.extend(ct.chunks.iter().map(|c| (c.hash, c.len)));
                }
            }
        }
        need.retain(|h, _| !self.store.has(h));
        let mut left: u64 = need.values().map(|l| *l as u64).sum();
        let mut jobs: Vec<(Vec<Hash>, u64)> = Vec::new();
        for (h, len) in need {
            match jobs.last_mut().filter(|j| j.1 < PIECE as u64 && j.0.len() < 5000) {
                Some(j) => {
                    j.0.push(h);
                    j.1 += len as u64;
                }
                None => jobs.push((vec![h], len as u64)),
            }
        }
        // Three requests are always on the way, so a slow network does not make the disk wait.
        let (mut asked, mut done) = (0, 0);
        while done < jobs.len() {
            while asked < jobs.len().min(done + 3) {
                c.msg(&Req::Fetch { chunks: jobs[asked].0.clone(), left })?;
                asked += 1;
            }
            c.flush()?;
            let Resp::Have(have) = c.resp()? else { bail!("unexpected answer") };
            for _ in have.iter().filter(|h| **h) {
                let Frame::Chunk(p) = c.frame()? else { bail!("unexpected answer") };
                match chunk::verify(&p) {
                    Ok(()) => self.store.put(&p)?,
                    Err(e) => eprintln!("WARNING: a chunk is damaged on the main server: {e:#}"),
                }
            }
            left -= jobs[done].1;
            done += 1;
        }
        self.store.sync()
    }

    /// Interrupted, it is repeated after connecting again, because the mark still says the previous number.
    fn apply(&self, files: BTreeMap<String, PathBuf>, rows: BTreeMap<String, Vec<RowChange>>, names: &[String]) -> Result<()> {
        for (db, from) in files {
            let to = self.data.join(&db);
            std::fs::create_dir_all(to.parent().unwrap())?;
            File::options().write(true).open(&from)?.sync_all()?;
            for end in ["-wal", "-shm", "-journal"] {
                let _ = std::fs::remove_file(self.data.join(format!("{db}{end}")));
            }
            std::fs::rename(from, to)?;
        }
        for (db, rows) in rows {
            crate::meta::put_rows(&self.data.join(&db), &rows)?;
        }
        for n in spaces(&self.data)?.iter().filter(|n| !names.contains(n)) {
            std::fs::remove_dir_all(self.data.join("spaces").join(n))?; // a deleted account
        }
        Ok(())
    }
}

fn check_name(db: &str) -> Result<()> {
    let space = db.strip_prefix("spaces/").and_then(|d| d.strip_suffix("/meta.db"));
    if !["meta.db", "accounts.db", "look.db"].contains(&db) && !space.is_some_and(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit())) {
        bail!("unexpected answer");
    }
    Ok(())
}

/// All the chunks a database points to.
fn contents(db: &Path) -> Result<HashSet<ChunkRef>> {
    crate::meta::blocks(db)
}
