//! Klient: wykrywa zmiany lokalne, wysyła je i nanosi zmiany z serwera.
#[cfg(windows)]
pub mod autostart;
mod pull;
mod push;
pub mod remote;
mod scan;
mod transfer;
mod watch;

use crate::proto::*;
use crate::state::{Entry, State};
use crate::util;
use anyhow::{bail, Context, Result};
use scan::Scope;
use std::collections::{BTreeSet, HashMap};
use std::fs::{File, Metadata};
use std::path::{Path, PathBuf};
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
    pub key: [u8; 32],
}

#[derive(Default, Debug, Clone, Copy, PartialEq)]
pub struct Stats {
    pub uploaded_files: usize,
    pub downloaded_files: usize,
    pub deleted_local: usize,
    pub deleted_remote: usize,
    pub conflicts: usize,
    /// Bajty treści faktycznie przesłane (po deduplikacji, przed kompresją).
    pub bytes_up: u64,
    pub bytes_down: u64,
    /// Bajty lokalnych plików przeczytane, żeby ustalić, co wysłać.
    pub bytes_read: u64,
}

impl Stats {
    /// Opis dla użytkownika; `None`, gdy nic się nie zmieniło.
    pub fn summary(&self) -> Option<String> {
        if *self == Stats::default() {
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
    stats: Stats,
    /// Zmiany wypchnięte przez serwer: rewizja, od której się zaczynają, i treść.
    pushed: Option<(u64, Page)>,
    /// Treść małych plików, która przyszła razem z listą zmian.
    inline: HashMap<Hash, Vec<u8>>,
    /// Serwer nie ma już bloków, które znamy ze stanu: czytaj przeniesione pliki z dysku.
    reread: bool,
    _lock: File,
}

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
    let st = State::open(&state_path(root))?;
    st.set("server", cfg.server.as_bytes())?;
    st.set("library", cfg.remote.as_bytes())?;
    st.set("device", cfg.device.as_bytes())?;
    st.set("key", &cfg.key)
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
        key: get("key")?.try_into().ok().context("uszkodzony klucz")?,
    })
}

impl Client {
    pub fn open(root: &Path) -> Result<Client> {
        let p = state_path(root);
        if !p.exists() {
            bail!("{} nie jest połączony z serwerem; użyj najpierw `broc init`", root.display());
        }
        let root = std::path::absolute(root)?;
        let lock = File::create(root.join(META_DIR).join("lock"))?;
        lock.try_lock().ok().context("ten folder jest już synchronizowany przez inny proces")?;
        let st = State::open(&p)?;
        let cfg = load_config(&root)?;
        std::fs::create_dir_all(root.join(META_DIR).join("tmp"))?;
        let net = Net::new(cfg.clone());
        Ok(Client { root, cfg, st, net, dirty: BTreeSet::new(), retry: BTreeSet::new(), stats: Stats::default(), pushed: None, inline: HashMap::new(), reread: false, _lock: lock })
    }

    /// Pełna synchronizacja w obie strony.
    pub fn sync(&mut self) -> Result<Stats> {
        self.cycle(true, Scope::Full)
    }

    /// Ścieżki, których nie udało się teraz zsynchronizować.
    pub fn pending(&self) -> Vec<&str> {
        let s: BTreeSet<&str> = self.retry.iter().chain(self.st.deferred.keys()).map(String::as_str).collect();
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
        for _ in 0..10 {
            if pull {
                self.pull()?;
            }
            scope.add(std::mem::take(&mut self.dirty));
            scope.add(std::mem::take(&mut self.retry));
            util::trace("start");
            let found = self.scan(&scope)?;
            util::trace("skanowanie folderu");
            if !self.push(found)? {
                self.reread = false;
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
