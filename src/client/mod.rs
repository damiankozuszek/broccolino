//! Klient: wykrywa zmiany lokalne, wysyła je i nanosi zmiany z serwera.
pub mod api;
#[cfg(windows)]
pub mod autostart;
#[cfg(windows)]
pub mod browser;
#[cfg(windows)]
mod cloud;
#[cfg(windows)]
pub mod dialogs;
#[cfg(windows)]
pub mod explorer;
#[cfg(not(windows))]
#[path = "no_cloud.rs"]
mod cloud;
mod pull;
mod push;
pub mod remote;
mod scan;
#[cfg(windows)]
pub mod setup;
mod transfer;
#[cfg(windows)]
pub mod traymenu;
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

/// Systemy, na których `Plik` i `plik` to ten sam plik.
const CASE_INSENSITIVE: bool = cfg!(any(windows, target_os = "macos"));

#[derive(Clone)]
pub struct Config {
    pub server: String,
    /// Folder na serwerze: `/` to całe drzewo, `/Dom/Zdjęcia` jego część. Foldery połączone
    /// przed wersją 0.3 mają tu nazwę biblioteki, bez ukośnika.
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
    /// Pliki, na które na koncie nie ma już miejsca.
    pub over_quota: usize,
    /// Zmiany w folderach udostępnionych tylko do odczytu; zostają na tym komputerze.
    pub read_only: usize,
    /// Bajty treści faktycznie przesłane (po deduplikacji, przed kompresją).
    pub bytes_up: u64,
    pub bytes_down: u64,
    /// Bajty lokalnych plików przeczytane, żeby ustalić, co wysłać.
    pub bytes_read: u64,
}

impl Stats {
    /// Opis dla użytkownika; `None`, gdy nic się nie zmieniło.
    pub fn summary(&self) -> Option<String> {
        if (Stats { over_quota: 0, read_only: 0, ..*self }) == Stats::default() {
            return None;
        }
        let mb = |b: u64| b as f64 / 1e6;
        Some(format!(
            "wysłano {} plików ({:.1} MB), pobrano {} ({:.1} MB), usunięto lokalnie {}, na serwerze {}, konflikty {}",
            self.uploaded_files, mb(self.bytes_up), self.downloaded_files, mb(self.bytes_down), self.deleted_local, self.deleted_remote, self.conflicts
        ))
    }
}

pub struct Client {
    root: PathBuf,
    cfg: Config,
    st: State,
    net: Net,
    /// Ścieżki do ponownego sprawdzenia jeszcze w tym cyklu.
    dirty: BTreeSet<String>,
    /// Pliki, które właśnie się zmieniają albo są zablokowane; wracamy do nich później.
    retry: BTreeSet<String>,
    /// Pliki, na które na serwerze brakuje miejsca; sprawdzamy je rzadziej.
    over: BTreeSet<String>,
    denied: BTreeSet<String>,
    stats: Stats,
    /// Zmiany wypchnięte przez serwer: rewizja, od której się zaczynają, i treść.
    pushed: Option<(u64, Page)>,
    /// Treść małych plików, która przyszła razem z listą zmian.
    inline: HashMap<Hash, Vec<u8>>,
    /// Serwer nie ma już bloków, które znamy ze stanu: czytaj przeniesione pliki z dysku.
    reread: bool,
    /// Dysk wirtualny; bez niego folder ma zawsze komplet plików.
    cloud: Option<Cloud>,
    _lock: File,
}

/// Nasze dane nie mają rzucać się w oczy. W Linuksie wystarcza kropka w nazwie.
#[cfg(windows)]
fn hide(dir: &Path) {
    use windows_sys::Win32::Storage::FileSystem::*;
    let p = autostart::wide(&dir.to_string_lossy());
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

/// Łączy folder z całym drzewem na serwerze albo z jego częścią; brakujący folder zakłada.
pub fn init(root: &Path, cfg: &Config) -> Result<()> {
    if state_path(root).exists() {
        bail!("{} jest już połączony z serwerem", root.display());
    }
    let path = cfg.remote.replace('\\', "/");
    let path = path.trim_matches('/');
    if !path.is_empty() && (!valid_path(path) || path.split('/').any(ignored)) {
        bail!("nieprawidłowy folder na serwerze: {path}");
    }
    let mut cfg = cfg.clone();
    cfg.remote = "/".into();
    let mut c = transfer::connect(&cfg, None)?.0; // błędny adres lub klucz ma wyjść teraz
    if !path.is_empty() {
        let ends = path.match_indices('/').map(|x| x.0).chain([path.len()]);
        let dir = || Some(Content { kind: Kind::Dir, size: 0, mtime: 0, chunks: vec![] });
        let ops = ends.map(|i| Op { path: path[..i].into(), base: 0, content: dir() }).collect();
        let Resp::Committed { results, .. } = c.call(&Req::Commit(ops))? else { bail!("nieoczekiwana odpowiedź") };
        if results.contains(&OpResult::Conflict) {
            bail!("nie można założyć na serwerze folderu „{path}”: jest tam już plik albo folder o nazwie z inną wielkością liter");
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

/// Jak `init`, ale pliki z serwera pojawią się bez treści, pobieranej dopiero przy otwarciu.
/// Z `explorer` folder dostaje też własną pozycję z ikoną po lewej stronie Eksploratora.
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
        let _ = std::fs::remove_dir_all(root.join(META_DIR)); // inaczej druga próba uznałaby folder za połączony
    }
    r
}

const KEEP_ALL: &str = "keep-all";

/// Czy dysk wirtualny ma trzymać na tym komputerze wszystko, także to, co dopiero się pojawi?
pub fn keeps_all(root: &Path) -> bool {
    root.join(META_DIR).join(KEEP_ALL).exists()
}

/// Zmienia to ustawienie. Trwająca synchronizacja zauważy je sama. Wyłączenie niczego nie usuwa z dysku.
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

/// Klucz w bazie: trwa odłączanie dysku wirtualnego.
const LEAVING: &str = "leaving";

/// Kończy pracę dysku wirtualnego. Pliki pobrane na dysk zostają w folderze jako zwykłe,
/// a z pozostałych, które są tylko na serwerze, znikają ich odpowiedniki bez treści.
pub fn leave_virtual(root: &Path) -> Result<()> {
    use rayon::prelude::*;
    let root = std::path::absolute(root)?;
    if half_left(&root) && State::open(&state_path(&root))?.get(LEAVING)?.as_deref() == Some(b"2") {
        return clear_meta(&root);
    }
    // Do końca nikt inny nie może używać tego folderu.
    let c = match Client::open_any(&root) {
        // Przerwane tuż po wyrejestrowaniu: Windows nie zna już tego folderu jako dysku.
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
                let _ = std::fs::remove_dir(e.path()); // uda się tylko dla pustego
            }
            Ok(())
        })
    }
    let cfg = c.cfg.clone();
    if c.st.get(LEAVING)?.is_none() {
        for (p, e) in &c.st.map {
            let at = c.abs(p);
            if e.kind == Kind::File && std::fs::symlink_metadata(&at).is_ok_and(|m| cloud::is_online_only(&m)) && cloud::changed(&at) {
                bail!("{p} ma zmiany, których serwer jeszcze nie dostał; poczekaj na synchronizację");
            }
        }
        // Od tej chwili braki w folderze nie znaczą, że ktoś skasował pliki. Bez tego znacznika
        // synchronizacja po przerwanym odłączaniu usunęłaby je z serwera.
        c.st.set(LEAVING, b"1")?;
    }
    walk(&root, &|p| Ok(patiently(|| std::fs::remove_file(p))?))?;
    drop(c);
    cloud::unregister(&root)?;
    State::open(&state_path(&root))?.set(LEAVING, b"2")?;
    forget(&cfg);
    clear_meta(&root)
}

/// Usuwa nasze dane z odłączonego już folderu. Baza idzie na końcu, bo to z niej ponowna
/// próba wie, że zostało tylko sprzątanie.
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

/// Antywirus albo indeksowanie potrafi przytrzymać plik na chwilę, więc próbujemy przez 5 s.
fn patiently(mut f: impl FnMut() -> std::io::Result<()>) -> std::io::Result<()> {
    let start = std::time::Instant::now();
    loop {
        match f() {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound && start.elapsed().as_secs() < 5 => std::thread::sleep(std::time::Duration::from_millis(50)),
            r => return r,
        }
    }
}

/// Czy odłączanie tego folderu zostało przerwane w połowie.
fn half_left(root: &Path) -> bool {
    let db = state_path(root);
    db.exists() && State::open(&db).and_then(|s| s.get(LEAVING)).is_ok_and(|v| v.is_some())
}

/// Adres serwera i nazwa tego urządzenia.
pub fn connection(root: &Path) -> Result<(String, String)> {
    load_config(root).map(|c| (c.server, c.device))
}

/// Czyta same ustawienia, także gdy folder jest właśnie synchronizowany.
fn load_config(root: &Path) -> Result<Config> {
    let db = rusqlite::Connection::open(state_path(root))?;
    let get = |k: &str| -> Result<Vec<u8>> {
        db.query_row("SELECT v FROM kv WHERE k=?", [k], |r| r.get(0)).with_context(|| format!("brak ustawienia {k}"))
    };
    let text = |k: &str| anyhow::Ok(String::from_utf8(get(k)?)?);
    Ok(Config {
        server: text("server")?,
        remote: text("library")?,
        device: text("device")?,
        key: AccessKey::from_bytes(&get("key")?).context("uszkodzony klucz")?,
    })
}

impl Client {
    pub fn open(root: &Path) -> Result<Client> {
        let c = Client::open_any(root)?;
        if c.st.get(LEAVING)?.is_some() {
            bail!("odłączanie tego folderu zostało przerwane; odłącz go jeszcze raz");
        }
        Ok(c)
    }

    fn open_any(root: &Path) -> Result<Client> {
        let p = state_path(root);
        if !p.exists() {
            bail!("{} nie jest połączony z serwerem; użyj najpierw `broc init`", root.display());
        }
        let root = std::path::absolute(root)?;
        let lock = File::create(root.join(META_DIR).join("lock"))?;
        hide(&root.join(META_DIR)); // foldery połączone starszym programem
        lock.try_lock().ok().context("ten folder jest już synchronizowany przez inny proces")?;
        let st = State::open(&p)?;
        let cfg = load_config(&root)?;
        std::fs::create_dir_all(root.join(META_DIR).join("tmp"))?;
        let net = Net::new(cfg.clone());
        let cloud = st.get("virtual")?.map(|_| Cloud::connect(&root, cfg.clone())).transpose()?;
        Ok(Client { root, cfg, st, net, dirty: BTreeSet::new(), retry: BTreeSet::new(), over: BTreeSet::new(), denied: BTreeSet::new(), stats: Stats::default(), pushed: None, inline: HashMap::new(), reread: false, cloud, _lock: lock })
    }

    /// Pełna synchronizacja w obie strony.
    pub fn sync(&mut self) -> Result<Stats> {
        self.cycle(true, Scope::Full)
    }

    /// Ścieżki, których nie udało się teraz zsynchronizować.
    pub fn pending(&self) -> Vec<&str> {
        let s: BTreeSet<&str> = self.retry.iter().chain(&self.over).chain(&self.denied).chain(self.st.deferred.keys()).map(String::as_str).collect();
        s.into_iter().collect()
    }

    /// Bajty faktycznie przesłane siecią: (wysłane, odebrane).
    pub fn wire_bytes(&self) -> (u64, u64) {
        self.net.wire()
    }

    fn cycle(&mut self, mut pull: bool, mut scope: Scope) -> Result<Stats> {
        self.stats = Stats::default();
        if let Err(e) = self.check_server(pull) {
            self.net.reset();
            return Err(e);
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
            util::trace("skanowanie folderu");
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
            // Ktoś nas wyprzedził: pobierz jego wersję i rozstrzygnij konflikt lokalnie.
            pull = true;
            scope = Scope::Paths(BTreeSet::new());
        }
        // Reszta drzewa jest zsynchronizowana; sporne ścieżki zgłaszamy jako oczekujące.
        self.retry.append(&mut self.dirty);
        Ok(self.stats)
    }

    /// Nie synchronizuj z serwerem, który stracił dane lub został podmieniony:
    /// jego puste metadane mogłyby zostać uznane za prawdę.
    fn check_server(&mut self, pull: bool) -> Result<()> {
        let since = (pull && self.pushed.is_none()).then_some(self.st.cursor);
        let Some((id, rev)) = self.net.hello(since)? else { return Ok(()) };
        match self.st.get("library_id")? {
            None => self.st.set("library_id", &id)?,
            Some(old) if old != id => bail!("to nie jest ten sam folder na serwerze, z którym był połączony ten (usunięty i założony od nowa?); pliki na tym urządzeniu zostają. Aby połączyć je ponownie, usuń stąd katalog {META_DIR} i użyj broc init"),
            _ => {}
        }
        if rev < self.st.cursor {
            bail!("serwer ma starsze dane niż ten folder (przywrócony z kopii?); wstrzymuję synchronizację");
        }
        Ok(())
    }

    /// Pobiera lub zwalnia treść plików zgodnie z wyborem w menu Eksploratora.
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
                self.retry.insert(p); // np. plik jest właśnie otwarty
            }
        }
    }

    /// Ile plików dysku wirtualnego jeszcze się pobiera na stałe.
    pub fn filling(&self) -> usize {
        self.cloud.as_ref().map_or(0, |c| c.filling())
    }

    /// Jak `filling`, ale do użycia z innego wątku w trakcie `watch`.
    pub fn filling_counter(&self) -> Box<dyn Fn() -> usize + Send + Sync> {
        self.cloud.as_ref().map_or_else(|| Box::new(|| 0usize) as Box<dyn Fn() -> usize + Send + Sync>, |c| c.counter())
    }

    /// Mówi systemowi, że te pliki są zgodne z serwerem. Niepowodzenie jest niegroźne: plik
    /// pozostanie na dysku z oznaczeniem „w trakcie synchronizacji”.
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

/// Czy plik na dysku jest dokładnie tym, co ostatnio zsynchronizowano? Sam rozmiar i czas
/// nie wystarczą: pliki z jednego archiwum miewają oba takie same. `id` to jego identyfikator.
fn is_clean(e: Option<&Entry>, m: &Metadata, id: impl FnOnce() -> i64) -> bool {
    e.is_some_and(|e| {
        let looks = e.kind == Kind::File && m.is_file() && e.size == m.len() && e.mtime == util::mtime_ns(m);
        looks && (e.fid == 0 || [0, e.fid].contains(&id()))
    })
}

/// Brak pliku to `None`; każdy inny błąd jest błędem, nie „usunięciem".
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

/// Pliki systemowe i blokady pakietu Office nie są synchronizowane.
pub(crate) fn ignored(name: &str) -> bool {
    is_junk(name) || name.starts_with("~$") || name.eq_ignore_ascii_case(META_DIR)
}

/// Czy ścieżkę da się utworzyć na tym systemie?
fn creatable(p: &str) -> bool {
    !cfg!(windows) || util::windows_name(p)
}
