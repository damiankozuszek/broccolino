//! The client: detects local changes, uploads them and applies changes from the server.
pub mod api;
pub mod autostart;
#[cfg(windows)]
#[path = "browser_windows.rs"]
mod browser;
#[cfg(windows)]
mod cloud;
#[cfg(windows)]
pub mod explorer;
#[cfg(not(windows))]
#[path = "filemenu.rs"]
pub mod explorer;
#[cfg(not(windows))]
#[path = "no_cloud.rs"]
mod cloud;
pub mod open;
mod pull;
mod push;
#[cfg(windows)]
pub mod registry;
pub mod remote;
mod rejoin;
mod scan;
pub mod settings;
mod transfer;
pub mod update;
mod watch;

pub use crate::net::{find_server, AccessKey};
use crate::proto::*;
use crate::state::{Entry, State};
use crate::util;
use anyhow::{bail, Context, Result};
use scan::Scope;
use std::collections::{BTreeSet, HashMap};
use std::fs::{File, Metadata};
use std::path::{Path, PathBuf};
use cloud::Cloud;
pub use transfer::{forget, login};
use transfer::{Net, Page};

/// Systems on which `File` and `file` are the same file.
const CASE_INSENSITIVE: bool = cfg!(any(windows, target_os = "macos"));

#[derive(Clone)]
pub struct Config {
    pub server: String,
    /// A folder on the server: `/` is the whole tree, `/Home/Photos` a part of it. Folders connected before version
    /// 0.3 have a library name here, without the slash.
    pub remote: String,
    pub device: String,
    pub key: AccessKey,
}

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    pub uploaded_files: usize,
    pub downloaded_files: usize,
    pub deleted_local: usize,
    pub deleted_remote: usize,
    pub conflicts: usize,
    /// Files the account no longer has space for.
    pub over_quota: usize,
    /// Changes in folders shared as read-only; they stay on this computer.
    pub read_only: usize,
    /// Content bytes actually sent (after deduplication, before compression).
    pub bytes_up: u64,
    pub bytes_down: u64,
    /// Bytes of local files read to find out what to upload.
    pub bytes_read: u64,
}

impl Stats {
    /// A description for the user; `None` when nothing changed.
    pub fn summary(&self) -> Option<String> {
        if (Stats { over_quota: 0, read_only: 0, ..*self }) == Stats::default() {
            return None;
        }
        let mb = |b: u64| b as f64 / 1e6;
        Some(format!(
            "uploaded {} files ({:.1} MB), downloaded {} ({:.1} MB), deleted here {}, on the server {}, conflicts {}",
            self.uploaded_files, mb(self.bytes_up), self.downloaded_files, mb(self.bytes_down), self.deleted_local, self.deleted_remote, self.conflicts
        ))
    }
}

pub struct Client {
    root: PathBuf,
    cfg: Config,
    st: State,
    net: Net,
    /// Paths to check again within this cycle.
    dirty: BTreeSet<String>,
    /// Files that are being changed or are locked; we come back to them later.
    retry: BTreeSet<String>,
    /// Files the server has no space for; we check them less often.
    over: BTreeSet<String>,
    denied: BTreeSet<String>,
    stats: Stats,
    /// Changes pushed by the server: the revision they start from, and the content.
    pushed: Option<(u64, Page)>,
    /// The content of small files that came with the list of changes.
    inline: HashMap<Hash, Vec<u8>>,
    /// The server no longer has chunks we know from the state: read moved files from the disk.
    reread: bool,
    /// The virtual drive; without it the folder always has all the files.
    cloud: Option<Cloud>,
    _lock: File,
}

/// Our data should not catch the eye. On Linux the dot in the name is enough.
#[cfg(windows)]
fn hide(dir: &Path) {
    use windows_sys::Win32::Storage::FileSystem::*;
    let p = registry::wide(&dir.to_string_lossy());
    unsafe {
        let a = GetFileAttributesW(p.as_ptr());
        if a != INVALID_FILE_ATTRIBUTES && a & FILE_ATTRIBUTE_HIDDEN == 0 {
            SetFileAttributesW(p.as_ptr(), a | FILE_ATTRIBUTE_HIDDEN);
        }
    }
}
#[cfg(not(windows))]
fn hide(_: &Path) {}

fn state_path(root: &Path) -> PathBuf {
    root.join(META_DIR).join("state.db")
}

/// Connects a folder with the whole tree on the server or a part of it; creates a missing folder.
pub fn init(root: &Path, cfg: &Config) -> Result<()> {
    if state_path(root).exists() {
        bail!("{} is already connected with a server", root.display());
    }
    let path = cfg.remote.replace('\\', "/");
    let path = path.trim_matches('/');
    if !path.is_empty() && (!valid_path(path) || path.split('/').any(ignored)) {
        bail!("invalid folder on the server: {path}");
    }
    let mut cfg = cfg.clone();
    cfg.remote = "/".into();
    let mut c = transfer::connect(&cfg, None)?.0; // a wrong address or key should surface now
    if !path.is_empty() {
        let ends = path.match_indices('/').map(|x| x.0).chain([path.len()]);
        let dir = || Some(Content { kind: Kind::Dir, size: 0, mtime: 0, chunks: vec![] });
        let ops = ends.map(|i| Op { path: path[..i].into(), base: 0, content: dir() }).collect();
        let Resp::Committed { results, .. } = c.call(&Req::Commit(ops))? else { bail!("unexpected answer") };
        if results.contains(&OpResult::Conflict) {
            bail!("the folder \"{path}\" cannot be created on the server: there already is a file, or a folder whose name differs in letter case");
        }
        cfg.remote = format!("/{path}");
    }
    std::fs::create_dir_all(root.join(META_DIR))?;
    hide(&root.join(META_DIR));
    let st = State::open(&state_path(root))?;
    st.set("server", cfg.server.as_bytes())?;
    st.set("library", cfg.remote.as_bytes())?;
    st.set("device", cfg.device.as_bytes())?;
    st.set("key", &cfg.key.to_bytes())
}

/// Like `init`, but files from the server appear without content, which is fetched when they are opened. With
/// `explorer` the folder also gets its own entry with an icon on the left side of Explorer.
pub fn init_virtual(root: &Path, cfg: &Config, explorer: bool) -> Result<()> {
    if half_left(root) {
        leave_virtual(root)?;
    }
    init(root, cfg)?;
    let r = (|| {
        State::open(&state_path(root))?.set("virtual", b"1")?;
        cloud::register(&std::path::absolute(root)?, explorer)
    })();
    if r.is_err() {
        let _ = std::fs::remove_dir_all(root.join(META_DIR)); // otherwise a second attempt would take the folder for a connected one
    }
    r
}

const KEEP_ALL: &str = "keep-all";

/// Should the virtual drive keep everything on this computer, including what is yet to appear?
pub fn keeps_all(root: &Path) -> bool {
    root.join(META_DIR).join(KEEP_ALL).exists()
}

/// Changes this setting. A running synchronization notices it by itself. Turning it off does not remove anything
/// from the disk.
pub fn set_keep_all(root: &Path, on: bool) -> Result<()> {
    let p = root.join(META_DIR).join(KEEP_ALL);
    if on {
        std::fs::write(p, b"")?;
    } else if p.exists() {
        std::fs::remove_file(p)?;
    }
    Ok(())
}

pub fn is_virtual(root: &Path) -> bool {
    let db = state_path(root);
    let has = |db: rusqlite::Connection| db.query_row("SELECT 1 FROM kv WHERE k='virtual'", [], |_| Ok(())).is_ok();
    db.exists() && rusqlite::Connection::open(db).is_ok_and(has)
}

/// A key in the database: disconnecting the virtual drive is in progress.
const LEAVING: &str = "leaving";

/// Disconnects a folder for good. All the files that are on this computer stay in it.
pub fn leave(root: &Path) -> Result<()> {
    if is_virtual(root) || half_left(root) {
        return leave_virtual(root);
    }
    if !state_path(root).exists() {
        return Ok(()); // somebody has already cleaned up
    }
    let cfg = Client::open_any(root)?.cfg.clone(); // nobody else may be using it now
    forget(&cfg);
    clear_meta(root)
}

/// Shuts the virtual drive down. Files downloaded to the disk stay in the folder as ordinary ones; of the others,
/// which are only on the server, the entries without content disappear.
pub fn leave_virtual(root: &Path) -> Result<()> {
    use rayon::prelude::*;
    let root = std::path::absolute(root)?;
    if half_left(&root) && State::open(&state_path(&root))?.get(LEAVING)?.as_deref() == Some(b"2") {
        return clear_meta(&root);
    }
    // Nobody else may use this folder until the end.
    let c = match Client::open_any(&root) {
        // Interrupted right after unregistering: Windows no longer knows this folder as a drive.
        Err(e) if half_left(&root) && e.chain().any(|x| x.downcast_ref::<std::io::Error>().is_some_and(|x| x.raw_os_error() == Some(390))) => return clear_meta(&root),
        c => c?,
    };
    fn walk(d: &Path, f: &(dyn Fn(&Path) -> Result<()> + Sync)) -> Result<()> {
        std::fs::read_dir(d)?.collect::<Vec<_>>().into_par_iter().try_for_each(|e| {
            let e = e?;
            let m = e.metadata()?;
            if cloud::is_online_only(&m) {
                f(&e.path())?;
            } else if m.is_dir() && !e.file_name().eq_ignore_ascii_case(META_DIR) {
                walk(&e.path(), f)?;
                let _ = std::fs::remove_dir(e.path()); // succeeds only for an empty one
            }
            Ok(())
        })
    }
    let cfg = c.cfg.clone();
    if c.st.get(LEAVING)?.is_none() {
        for (p, e) in &c.st.map {
            let at = c.abs(p);
            if e.kind == Kind::File && std::fs::symlink_metadata(&at).is_ok_and(|m| cloud::is_online_only(&m)) && cloud::changed(&at) {
                bail!("{p} has changes the server has not received yet; wait for the synchronization");
            }
        }
        // From now on, missing files in the folder do not mean somebody deleted them. Without this mark, a
        // synchronization after an interrupted disconnecting would delete them from the server.
        c.st.set(LEAVING, b"1")?;
    }
    walk(&root, &|p| Ok(patiently(|| std::fs::remove_file(p))?))?;
    drop(c);
    cloud::unregister(&root)?;
    State::open(&state_path(&root))?.set(LEAVING, b"2")?;
    forget(&cfg);
    clear_meta(&root)
}

/// Removes our data from a folder that is already disconnected. The database goes last, because it tells the next
/// attempt that only the cleanup is left.
fn clear_meta(root: &Path) -> Result<()> {
    let (dir, db) = (root.join(META_DIR), state_path(root));
    let base = db.file_name().unwrap_or_default().to_string_lossy().into_owned();
    for e in std::fs::read_dir(&dir)? {
        let e = e?;
        if e.file_type()?.is_dir() {
            patiently(|| std::fs::remove_dir_all(e.path()))?;
        } else if !e.file_name().to_string_lossy().starts_with(&base) {
            patiently(|| std::fs::remove_file(e.path()))?;
        }
    }
    Ok(patiently(|| std::fs::remove_dir_all(&dir))?)
}

/// An antivirus or indexing may hold a file for a moment, so we keep trying for 5 s.
fn patiently(mut f: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let start = std::time::Instant::now();
    loop {
        match f() {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound && start.elapsed().as_secs() < 5 => std::thread::sleep(std::time::Duration::from_millis(50)),
            r => return r,
        }
    }
}

/// Whether the folder is connected with a server.
pub fn is_connected(root: &Path) -> bool {
    state_path(root).exists() && !half_left(root)
}

/// Whether disconnecting this folder was interrupted halfway.
fn half_left(root: &Path) -> bool {
    let db = state_path(root);
    db.exists() && State::open(&db).and_then(|s| s.get(LEAVING)).is_ok_and(|v| v.is_some())
}

/// The server address and the name of this device.
pub fn connection(root: &Path) -> Result<(String, String)> {
    load_config(root).map(|c| (c.server, c.device))
}

/// Reads just the settings, also while the folder is being synchronized.
fn load_config(root: &Path) -> Result<Config> {
    let db = rusqlite::Connection::open(state_path(root))?;
    let get = |k: &str| -> Result<Vec<u8>> {
        db.query_row("SELECT v FROM kv WHERE k=?", [k], |r| r.get(0)).with_context(|| format!("missing setting {k}"))
    };
    let text = |k: &str| anyhow::Ok(String::from_utf8(get(k)?)?);
    Ok(Config {
        server: text("server")?,
        remote: text("library")?,
        device: text("device")?,
        key: AccessKey::from_bytes(&get("key")?).context("damaged key")?,
    })
}

impl Client {
    pub fn open(root: &Path) -> Result<Client> {
        let c = Client::open_any(root)?;
        if c.st.get(LEAVING)?.is_some() {
            bail!("disconnecting this folder was interrupted; disconnect it once more");
        }
        Ok(c)
    }

    fn open_any(root: &Path) -> Result<Client> {
        let p = state_path(root);
        if !p.exists() {
            bail!("{} is not connected with a server; use `broc init` first", root.display());
        }
        let root = std::path::absolute(root)?;
        let lock = File::create(root.join(META_DIR).join("lock"))?;
        hide(&root.join(META_DIR)); // folders connected by an older program
        // On Linux and macOS a program just being started by ours holds the lock too, for a moment.
        let end = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while lock.try_lock().is_err() {
            if std::time::Instant::now() > end {
                bail!("this folder is already being synchronized by another process");
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        let st = State::open(&p)?;
        let cfg = load_config(&root)?;
        std::fs::create_dir_all(root.join(META_DIR).join("tmp"))?;
        let net = Net::new(cfg.clone());
        let cloud = st.get("virtual")?.map(|_| Cloud::connect(&root, cfg.clone())).transpose()?;
        Ok(Client { root, cfg, st, net, dirty: BTreeSet::new(), retry: BTreeSet::new(), over: BTreeSet::new(), denied: BTreeSet::new(), stats: Stats::default(), pushed: None, inline: HashMap::new(), reread: false, cloud, _lock: lock })
    }

    /// A full synchronization in both directions.
    pub fn sync(&mut self) -> Result<Stats> {
        self.cycle(true, Scope::Full)
    }

    /// Paths that could not be synchronized now.
    pub fn pending(&self) -> Vec<&str> {
        let s: BTreeSet<&str> = self.retry.iter().chain(&self.over).chain(&self.denied).chain(self.st.deferred.keys()).map(String::as_str).collect();
        s.into_iter().collect()
    }

    /// Bytes actually sent over the network: (sent, received).
    pub fn wire_bytes(&self) -> (u64, u64) {
        self.net.wire()
    }

    fn cycle(&mut self, mut pull: bool, mut scope: Scope) -> Result<Stats> {
        self.stats = Stats::default();
        match self.check_server(pull) {
            Ok(false) => {}
            Ok(true) => (pull, scope) = (true, Scope::Full),
            Err(e) => {
                self.net.reset();
                return Err(e);
            }
        }
        if let Some(c) = &self.cloud {
            c.keep_all(keeps_all(&self.root));
        }
        if matches!(scope, Scope::Full) {
            self.over.clear();
            self.denied.clear();
        }
        for _ in 0..10 {
            if pull {
                self.pull()?;
            }
            scope.add(std::mem::take(&mut self.dirty));
            scope.add(std::mem::take(&mut self.retry));
            util::trace("start");
            let mut found = self.scan(&scope)?;
            let wishes = std::mem::take(&mut found.wishes);
            util::trace("scanning the folder");
            let conflict = self.push(found)?;
            self.fulfil(wishes);
            if !conflict {
                self.reread = false;
                self.stats.over_quota = self.over.len();
                self.stats.read_only = self.denied.len();
                if self.st.deferred.is_empty() {
                    self.clear_tmp();
                }
                return Ok(self.stats);
            }
            // Somebody was faster: fetch their version and resolve the conflict here.
            pull = true;
            scope = Scope::Paths(BTreeSet::new());
        }
        // The rest of the tree is synchronized; the disputed paths are reported as pending.
        self.retry.append(&mut self.dirty);
        Ok(self.stats)
    }

    /// Do not synchronize with a server that lost its data or was replaced: its empty metadata could be taken for
    /// the truth. `true`: it was restored from a backup and everything has to be compared.
    fn check_server(&mut self, pull: bool) -> Result<bool> {
        let since = (pull && self.pushed.is_none()).then_some(self.st.cursor);
        let Some((id, rev)) = self.net.hello(since)? else { return Ok(false) };
        match self.st.get("library_id")? {
            None => self.st.set("library_id", &id)?,
            // Restored from a backup.
            Some(old) if old != id && old.len() == 16 && old[..12] == id[..12] => return self.rejoin(old.try_into().unwrap(), id),
            Some(old) if old != id => bail!("this is not the same folder on the server that this one was connected with (deleted and created again?); the files on this device stay. To connect them again, delete the {META_DIR} directory from here and use broc init"),
            _ => {}
        }
        if rev < self.st.cursor {
            bail!("the server has older data than this folder (restored from a backup?); synchronization is paused");
        }
        Ok(false)
    }

    /// Fetches or releases the content of files according to the choice in Explorer's menu.
    fn fulfil(&mut self, wishes: Vec<(String, bool)>) {
        let Some(c) = &self.cloud else { return };
        for p in c.take_failed() {
            if let Some(p) = p.strip_prefix(&self.root).ok().and_then(|p| p.to_str()) {
                self.retry.insert(p.replace('\\', "/"));
            }
        }
        for (p, want) in wishes {
            if want {
                c.fill(self.abs(&p));
            } else if c.free(&self.abs(&p)).is_err() {
                self.retry.insert(p); // e.g. the file is open right now
            }
        }
    }

    /// How many files of the virtual drive are still being downloaded to stay.
    pub fn filling(&self) -> usize {
        self.cloud.as_ref().map_or(0, |c| c.filling())
    }

    /// Like `filling`, but usable from another thread while `watch` is running.
    pub fn filling_counter(&self) -> Box<dyn Fn() -> usize + Send + Sync> {
        self.cloud.as_ref().map_or_else(|| Box::new(|| 0usize) as Box<dyn Fn() -> usize + Send + Sync>, |c| c.counter())
    }

    /// Tells the system that these files match the server. A failure is harmless: the file stays on the disk marked
    /// as "sync pending".
    fn mark(&self, entries: &[(String, Option<Entry>)]) {
        let Some(c) = &self.cloud else { return };
        util::par_by_dir(entries, |e| &e.0, |(p, e)| match e {
            Some(e) if e.kind == Kind::Dir => c.mark_dir(&self.abs(p)).is_ok(),
            Some(e) => c.mark(&self.abs(p), &e.chunks, e.size, Some(e.mtime)).is_ok(),
            None => true,
        });
    }

    fn clear_tmp(&self) {
        if let Ok(d) = std::fs::read_dir(self.tmp_dir()) {
            for e in d.flatten() {
                let dir = e.file_type().is_ok_and(|t| t.is_dir());
                let _ = if dir { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) };
            }
        }
    }

    fn tmp_dir(&self) -> PathBuf {
        self.root.join(META_DIR).join("tmp")
    }

    fn abs(&self, p: &str) -> PathBuf {
        join(&self.root, p)
    }
}

fn join(root: &Path, p: &str) -> PathBuf {
    let mut r = root.to_path_buf();
    r.extend(p.split('/'));
    r
}

/// Is the file on the disk exactly what was last synchronized? Size and time alone are not enough: files from one
/// archive may have both the same. `id` is its identifier.
fn is_clean(e: Option<&Entry>, m: &Metadata, id: impl FnOnce() -> i64) -> bool {
    e.is_some_and(|e| {
        let looks = e.kind == Kind::File && m.is_file() && e.size == m.len() && e.mtime == util::mtime_ns(m);
        looks && (e.fid == 0 || [0, e.fid].contains(&id()))
    })
}

/// A missing file is `None`; any other error is an error, not a "deletion".
fn lstat(p: &Path) -> std::io::Result<Option<Metadata>> {
    use std::io::ErrorKind::*;
    match std::fs::symlink_metadata(p) {
        Ok(m) => Ok(Some(m)),
        Err(e) if matches!(e.kind(), NotFound | NotADirectory) => Ok(None),
        Err(e) => Err(e),
    }
}

fn is_junk(name: &str) -> bool {
    ["thumbs.db", "desktop.ini", ".ds_store"].iter().any(|j| name.eq_ignore_ascii_case(j))
}

/// System files and Office lock files are not synchronized.
pub(crate) fn ignored(name: &str) -> bool {
    is_junk(name) || name.starts_with("~$") || name.eq_ignore_ascii_case(META_DIR)
}

/// Can this path be created on this system?
fn creatable(p: &str) -> bool {
    !cfg!(windows) || util::windows_name(p)
}
