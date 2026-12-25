//! Metadane serwera: jedno drzewo plików, historia wersji i licznik rewizji.
use crate::proto::*;
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct Meta {
    db: Mutex<Inner>,
    file: PathBuf,
}

struct Inner {
    c: Connection,
    /// Ostatnia rewizja wewnątrz folderów, z którymi łączyły się urządzenia. Zmienia się razem
    /// z bazą, pod tą samą blokadą, więc klient nigdy nie przeoczy cudzej zmiany.
    last: HashMap<String, u64>,
    /// Rozmiar bieżących plików i rozmiar kosza, jeśli są już policzone.
    live: Option<u64>,
    trash: Option<u64>,
    /// Foldery udostępnione przez innych; zajmują miejsce u właściciela, nie tutaj.
    guest: Vec<String>,
}

/// Folder na serwerze, z którym łączy się urządzenie; pusta ścieżka to całe drzewo.
#[derive(Clone, Debug, Default)]
pub struct Mount {
    pub path: String,
    pub id: [u8; 16],
    /// Dawne biblioteki miały własne liczniki rewizji. Ich klienci nadal widzą tamte numery.
    pub offset: u64,
    /// Rewizja, w której folder powstał: usunięty i założony od nowa to już inny folder.
    born: u64,
}

impl Mount {
    pub fn full(&self, p: &str) -> String {
        if self.path.is_empty() { p.into() } else { format!("{}/{p}", self.path) }
    }

    /// Ścieżka widziana z tego folderu; spoza niego zaczyna się od `/`.
    pub fn relative(&self, p: &str) -> String {
        let inner = if self.path.is_empty() { Some(p) } else { p.strip_prefix(&self.path).and_then(|x| x.strip_prefix('/')) };
        inner.map_or_else(|| format!("/{p}"), Into::into)
    }
}

/// Granice ścieżek leżących wewnątrz folderu; '0' następuje zaraz po '/'.
fn inside(dir: &str) -> (String, String) {
    if dir.is_empty() { (String::new(), "\u{10FFFF}".repeat(4)) } else { (format!("{dir}/"), format!("{dir}0")) }
}

/// Czy ścieżka leży w tym folderze albo nim jest?
pub fn within(p: &str, dir: &str) -> bool {
    dir.is_empty() || p.strip_prefix(dir).is_some_and(|r| r.is_empty() || r.starts_with('/'))
}

/// Cudzy, udostępniony folder: inne prawa i cudzy limit miejsca.
pub struct Zone {
    /// Obecne miejsce i ewentualnie to, dokąd folder właśnie się przenosi.
    pub paths: Vec<String>,
    /// Zmieniać i usuwać to, co jest.
    pub edit: bool,
    /// Dodawać nowe pliki i foldery.
    pub add: bool,
    pub room: Option<u64>,
}

#[derive(Default)]
pub struct Rules {
    /// Ile jeszcze wolno zająć; `None`: bez limitu.
    pub room: Option<u64>,
    pub zones: Vec<Zone>,
    /// Zmiana już uzgodniona gdzie indziej: nie sprawdzaj, na jakiej wersji powstała.
    pub force: bool,
}

// Dlaczego wersja przestała być aktualna (kolumna `how`).
const REPLACED: i64 = 1;
const DELETED: i64 = 2;
const MOVED: i64 = 3;

/// Układ bazy, zapisany w `user_version`. Zwiększaj przy każdej zmianie tabel.
const SCHEMA: i64 = 2;

/// Kopia bazy sprzed zmiany układu: `meta.db.uklad0` i tak dalej. Samej zmiany nie da się cofnąć.
fn backup(c: &Connection, p: &Path, version: i64) -> Result<()> {
    let to = p.with_extension(format!("db.uklad{version}"));
    let tmp = p.with_extension("db.kopia");
    let _ = std::fs::remove_file(&tmp);
    c.execute("VACUUM INTO ?", [tmp.to_str().context("ścieżka spoza Unicode")?])?;
    std::fs::File::options().write(true).open(&tmp)?.sync_all()?;
    std::fs::rename(&tmp, &to)?;
    println!("zmiana układu bazy; kopia poprzedniej: {}", to.display());
    Ok(())
}

/// Zmiana pliku pokazywana w panelu.
pub struct Recent {
    pub path: String,
    pub time: i64,
    pub device: String,
    /// `None` oznacza usunięcie.
    pub size: Option<u64>,
    /// Poprzednia nazwa, jeśli plik został przeniesiony.
    pub from: Option<String>,
}

/// Podsumowanie folderu w panelu, razem z podfolderami.
#[derive(Clone, Copy, Default)]
pub struct Total {
    pub files: u64,
    pub bytes: u64,
    /// Data modyfikacji najnowszego pliku, a dla pustego folderu data jego powstania (sekundy).
    pub time: i64,
}

pub struct Committed {
    pub before: u64,
    pub after: u64,
    pub results: Vec<OpResult>,
}

const PAGE_ITEMS: usize = 5000;
const PAGE_BYTES: usize = 32 << 20;

const TABLES: &str = "
    CREATE TABLE entries(path TEXT PRIMARY KEY, rev INTEGER NOT NULL, content BLOB, fold TEXT NOT NULL) WITHOUT ROWID;
    CREATE TABLE history(
        rev INTEGER PRIMARY KEY, path TEXT NOT NULL, content BLOB, device TEXT NOT NULL, time INTEGER NOT NULL,
        until INTEGER, how INTEGER NOT NULL DEFAULT 0, src INTEGER NOT NULL DEFAULT 0) WITHOUT ROWID;
    CREATE TABLE mounts(
        name TEXT PRIMARY KEY, path TEXT NOT NULL, uid BLOB NOT NULL, offset INTEGER NOT NULL, born INTEGER NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS kv(k TEXT PRIMARY KEY, v INTEGER NOT NULL) WITHOUT ROWID;";
// history: until - kiedy wersja przestała być aktualna, how - dlaczego, src - rewizja sprzed zmiany nazwy.
// mounts: całe drzewo (pusta nazwa) i foldery znane klientom sprzed 0.3 pod nazwą biblioteki.
const INDEXES: &str = "
    CREATE UNIQUE INDEX entries_rev ON entries(rev);
    CREATE INDEX entries_fold ON entries(fold) WHERE content IS NOT NULL;
    CREATE INDEX history_path ON history(path);
    CREATE INDEX history_trash ON history(path) WHERE how=2;
    PRAGMA user_version=2;";

/// Układ 0 -> 1: historia zapamiętuje, kiedy i dlaczego wersja przestała być aktualna.
const ADD_TRASH: &str = "BEGIN;
     ALTER TABLE history ADD COLUMN until INTEGER;
     ALTER TABLE history ADD COLUMN how INTEGER NOT NULL DEFAULT 0;
     ALTER TABLE history ADD COLUMN src INTEGER NOT NULL DEFAULT 0;
     UPDATE history AS h SET (until, how) = (
        SELECT n.time, CASE WHEN n.content IS NULL THEN 2 ELSE 1 END FROM history n
        WHERE n.lib=h.lib AND n.path=h.path AND n.rev>h.rev ORDER BY n.rev LIMIT 1)
     WHERE content IS NOT NULL AND EXISTS(
        SELECT 1 FROM history n WHERE n.lib=h.lib AND n.path=h.path AND n.rev>h.rev);
     CREATE TABLE kv(k TEXT PRIMARY KEY, v INTEGER NOT NULL) WITHOUT ROWID;
     PRAGMA user_version=1;
     COMMIT;";

/// Układ 1 -> 2: biblioteki stają się zwykłymi folderami jednego drzewa. Rewizje każdej
/// przesuwają się o stałą, dlatego dotychczasowi klienci pracują dalej bez ponownego łączenia.
fn merge_libraries(c: &mut Connection) -> Result<()> {
    let tx = c.transaction()?;
    tx.execute_batch(
        "DROP INDEX IF EXISTS entries_rev; DROP INDEX IF EXISTS entries_fold;
         DROP INDEX IF EXISTS history_path; DROP INDEX IF EXISTS history_trash;
         ALTER TABLE entries RENAME TO old_entries; ALTER TABLE history RENAME TO old_history;",
    )?;
    tx.execute_batch(TABLES)?;
    let libs: Vec<(i64, String, Vec<u8>, u64)> = tx
        .prepare("SELECT id, name, uid, rev FROM libraries ORDER BY id")?
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
        .collect::<Result<_, _>>()?;
    let (mut top, mut used, now) = (0, HashSet::new(), chrono::Utc::now().timestamp());
    let dir = postcard::to_stdvec(&DIR)?;
    for (lib, name, uid, rev) in libs {
        let clean = folder_name(&name);
        let path = (1..).map(|i| if i == 1 { clean.clone() } else { format!("{clean} ({i})") }).find(|p| used.insert(p.to_lowercase())).unwrap();
        let shift = top + 1;
        tx.execute("INSERT INTO entries VALUES(?, ?, ?, ?)", params![path, shift, dir, path.to_lowercase()])?;
        tx.execute("INSERT INTO history(rev, path, content, device, time) VALUES(?, ?, ?, 'serwer', ?)", params![shift, path, dir, now])?;
        tx.execute(
            "INSERT INTO entries SELECT ?2 || '/' || path, rev + ?3, content, ?4 || '/' || fold FROM old_entries WHERE lib=?1 ORDER BY path",
            params![lib, path, shift, path.to_lowercase()],
        )?;
        tx.execute(
            "INSERT INTO history SELECT rev + ?3, ?2 || '/' || path, content, device, time, until, how,
                CASE WHEN src > 0 THEN src + ?3 ELSE 0 END FROM old_history WHERE lib=?1 ORDER BY rev",
            params![lib, path, shift],
        )?;
        tx.execute("INSERT INTO mounts VALUES(?, ?, ?, ?, ?)", params![name, path, uid, shift, shift])?;
        top = shift + rev;
    }
    tx.execute_batch("DROP TABLE old_entries; DROP TABLE old_history; DROP TABLE libraries; DELETE FROM kv WHERE k='last_lib';")?;
    finish_layout(&tx, top)?;
    Ok(tx.commit()?)
}

fn finish_layout(tx: &Connection, rev: u64) -> Result<()> {
    tx.execute("INSERT INTO mounts VALUES('', '', ?, 0, 0)", [crate::util::random::<16>()])?;
    tx.execute("INSERT INTO kv VALUES('rev', ?)", [rev])?;
    Ok(tx.execute_batch(INDEXES)?)
}

/// Dawna nazwa biblioteki mogła być dowolna; folder musi dać się utworzyć na każdym systemie.
pub fn folder_name(name: &str) -> String {
    let s: String = name.chars().map(|c| if c.is_control() || "<>:\"/\\|?*".contains(c) { '_' } else { c }).collect();
    let s = s.trim_end_matches(['.', ' ']);
    if valid_path(s) && crate::util::windows_name(s) && !crate::client::ignored(s) { s.into() } else { format!("_{s}") }
}

const DIR: Content = Content { kind: Kind::Dir, size: 0, mtime: 0, chunks: vec![] };

impl Inner {
    /// Ostatnia rewizja wewnątrz folderu założonego w rewizji `born`, razem z usunięciami.
    fn last(&mut self, dir: &str, born: u64) -> Result<u64> {
        if let Some(r) = self.last.get(dir) {
            return Ok(*r);
        }
        let (a, b) = inside(dir);
        let mut q = self.c.prepare_cached("SELECT rev FROM entries INDEXED BY entries_rev WHERE rev>? AND path>=? AND path<? ORDER BY rev DESC LIMIT 1")?;
        let r = q.query_row(params![born, a, b], |r| r.get(0)).optional()?.unwrap_or(0);
        self.last.insert(dir.into(), r);
        Ok(r)
    }

    /// Zajęte miejsce: bieżące pliki i kosz, bez poprzednich wersji.
    fn used(&mut self) -> Result<u64> {
        fn sum(c: &Connection, q: &str, guest: &[String]) -> Result<u64> {
            let (mut q, mut n) = (c.prepare_cached(q)?, 0);
            let mut rows = q.query([])?;
            while let Some(r) = rows.next()? {
                let path = r.get_ref(1)?.as_str()?;
                if !guest.iter().any(|g| within(path, g)) {
                    n += postcard::from_bytes::<Content>(r.get_ref(0)?.as_blob()?)?.size;
                }
            }
            Ok(n)
        }
        if self.live.is_none() {
            self.live = Some(sum(&self.c, "SELECT content, path FROM entries WHERE content IS NOT NULL", &self.guest)?);
        }
        if self.trash.is_none() {
            self.trash = Some(sum(&self.c, &format!("SELECT content, path FROM history h INDEXED BY history_trash WHERE {IN_TRASH}"), &self.guest)?);
        }
        Ok(self.live.unwrap() + self.trash.unwrap())
    }
}

/// Usunięcie folderu, z którym łączy się urządzenie, nie może skasować na nim plików.
fn check_mount(c: &Connection, m: &Mount) -> Result<()> {
    if m.path.is_empty() || living_dir(c, &m.path)? == Some(m.born) {
        return Ok(());
    }
    Err(gone(&m.path))
}

fn gone(path: &str) -> anyhow::Error {
    anyhow::anyhow!("na serwerze nie ma już folderu „{path}” (usunięty, przeniesiony albo założony od nowa); pliki na tym urządzeniu zostają. Aby połączyć je ponownie, usuń z ich folderu katalog {META_DIR} i użyj broc init")
}

/// Rewizja istniejącego katalogu.
fn living_dir(c: &Connection, path: &str) -> Result<Option<u64>> {
    let q = format!("SELECT rev FROM entries WHERE path=? AND content IS NOT NULL AND NOT {IS_FILE}");
    Ok(c.prepare_cached(&q)?.query_row([path], |r| r.get(0)).optional()?)
}

impl Meta {
    pub fn open(p: &Path) -> Result<Meta> {
        let mut c = Connection::open(p)?;
        let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > SCHEMA {
            bail!("dane pochodzą z nowszej wersji serwera (układ {version}, ten program zna {SCHEMA})");
        }
        let fresh = !c.prepare("SELECT 1 FROM sqlite_master")?.exists([])?;
        if version < SCHEMA && !fresh {
            backup(&c, p, version)?;
        }
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.pragma_update(None, "synchronous", "FULL")?;
        c.set_prepared_statement_cache_capacity(32);
        if fresh {
            let tx = c.transaction()?;
            tx.execute_batch(TABLES)?;
            finish_layout(&tx, 0)?;
            tx.commit()?;
        } else {
            if version < 1 {
                c.execute_batch(ADD_TRASH)?;
            }
            if version < 2 {
                merge_libraries(&mut c)?;
                // Od razu, żeby kosztu przepisania całej bazy nie poniosła pierwsza zmiana pliku.
                c.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
            }
        }
        Ok(Meta { db: Mutex::new(Inner { c, last: HashMap::new(), live: None, trash: None, guest: Vec::new() }), file: p.into() })
    }

    /// Folder, z którym chce się połączyć urządzenie, i jego ostatnia rewizja. `/` to całe
    /// drzewo, `/a/b` to istniejący folder, a inna nazwa to dawna biblioteka.
    pub fn mount(&self, name: &str) -> Result<(Mount, u64)> {
        let mut g = self.db.lock().unwrap();
        let old = name != "/" && g.c.prepare_cached("SELECT 1 FROM mounts WHERE name=?")?.exists([name])?;
        let m = match name.strip_prefix('/').filter(|_| !old) {
            Some(path) => {
                let id: [u8; 16] = g.c.query_row("SELECT uid FROM mounts WHERE name=''", [], |r| r.get(0))?;
                if path.is_empty() {
                    Mount { id, ..Default::default() }
                } else {
                    let born = living_dir(&g.c, path)?.ok_or_else(|| gone(path))?;
                    let id = blake3::keyed_hash(&[id, id].concat().try_into().unwrap(), &born.to_le_bytes()).as_bytes()[..16].try_into()?;
                    Mount { path: path.into(), id, offset: 0, born }
                }
            }
            None => {
                let m = old_library(&mut g, name)?;
                check_mount(&g.c, &m)?;
                m
            }
        };
        let rev = g.last(&m.path, m.born)?;
        Ok((m, rev))
    }

    /// Ostatnia rewizja wewnątrz folderu.
    pub fn last(&self, dir: &str) -> Result<u64> {
        self.db.lock().unwrap().last(dir, 0)
    }

    pub fn changes(&self, m: &Mount, since: u64) -> Result<(Vec<Change>, bool)> {
        let g = self.db.lock().unwrap();
        check_mount(&g.c, m)?;
        // Indeks rewizji zawiera też ścieżkę, więc obce foldery odpadają bez sięgania do tabeli.
        let mut q = g.c.prepare_cached("SELECT path, rev, content FROM entries INDEXED BY entries_rev WHERE rev>? AND path>=? AND path<? ORDER BY rev")?;
        let (a, b) = inside(&m.path);
        // Zawartość jest zawsze nowsza niż sam folder, więc nowe urządzenie nie przegląda całej historii.
        let mut rows = q.query(params![since.max(m.born), a, b])?;
        let (mut out, mut bytes) = (Vec::new(), 0);
        while let Some(r) = rows.next()? {
            if out.len() >= PAGE_ITEMS || bytes >= PAGE_BYTES {
                return Ok((out, true));
            }
            let blob: Option<Vec<u8>> = r.get(2)?;
            bytes += blob.as_ref().map_or(0, Vec::len);
            let content = blob.map(|b| postcard::from_bytes(&b)).transpose()?;
            out.push(Change { path: r.get(0)?, rev: r.get(1)?, content });
        }
        Ok((out, false))
    }

    /// Czy po rewizji `since` inne urządzenie zmieniło coś w tym folderze?
    pub fn foreign(&self, dir: &str, since: u64, device: &str) -> Result<bool> {
        let g = self.db.lock().unwrap();
        // „+”: szukaj po rewizji, nie po ścieżce
        let mut q = g.c.prepare_cached("SELECT 1 FROM history WHERE rev>? AND device<>? AND +path>=? AND +path<? LIMIT 1")?;
        let (a, b) = inside(dir);
        Ok(q.exists(params![since, device, a, b])?)
    }

    /// Stosuje zmiany w jednej transakcji. Każda jest przyjmowana tylko wtedy,
    /// gdy klient znał aktualną wersję ścieżki; inaczej wraca `Conflict`.
    ///
    /// Niezmienniki drzewa: każdy wpis leży w istniejącym katalogu, a dwie
    /// ścieżki nigdy nie różnią się samą wielkością liter (Windows, macOS).
    ///
    /// Ścieżki są pełne, a `before` i `after` to ostatnie rewizje wewnątrz `m`.
    pub fn commit(&self, m: &Mount, device: &str, ops: &[Op]) -> Result<Committed> {
        self.commit_within(m, device, ops, Rules::default())
    }

    /// Jak `commit`, ale plik, na który zabrakłoby miejsca, dostaje `Full`, a zmiana w folderze
    /// tylko do odczytu `Denied`.
    pub fn commit_within(&self, m: &Mount, device: &str, ops: &[Op], rules: Rules) -> Result<Committed> {
        let Rules { mut room, mut zones, force } = rules;
        for op in ops {
            if !valid_path(&op.path) {
                bail!("niedozwolona ścieżka: {:?}", op.path);
            }
        }
        let mut g = self.db.lock().unwrap();
        let before = g.last(&m.path, m.born)?;
        let Inner { c, last, live, trash, guest } = &mut *g;
        let (mut added, mut taken, mut trash_changed) = (0, 0, false);
        let tx = c.transaction()?;
        check_mount(&tx, m)?;
        let now = chrono::Utc::now().timestamp();
        let mut rev: u64 = tx.query_row("SELECT v FROM kv WHERE k='rev'", [], |r| r.get(0))?;
        let mut results = Vec::with_capacity(ops.len());
        {
            let mut get = tx.prepare_cached("SELECT rev, content FROM entries WHERE path=?")?;
            let mut kids = tx.prepare_cached(
                "SELECT 1 FROM entries WHERE path>? AND path<? AND content IS NOT NULL LIMIT 1",
            )?;
            let mut twin = tx.prepare_cached(
                // bez INDEXED BY planista przegląda całe drzewo
                "SELECT 1 FROM entries INDEXED BY entries_fold WHERE fold=? AND path<>? AND content IS NOT NULL LIMIT 1",
            )?;
            let mut put = tx.prepare_cached("INSERT OR REPLACE INTO entries(path, rev, content, fold) VALUES(?,?,?,?)")?;
            let mut log = tx.prepare_cached(
                "INSERT INTO history(rev, path, content, device, time, src) VALUES(?,?,?,?,?,?)",
            )?;
            let mut retire = tx.prepare_cached("UPDATE history SET until=?, how=? WHERE rev=?")?;
            // Usunięte w tym commicie: ta sama treść dodana gdzie indziej to zmiana nazwy.
            // Między swoim a cudzym folderem to jednak usunięcie i nowy plik.
            let mut removed: HashMap<(Option<usize>, Vec<ChunkRef>), Vec<u64>> = HashMap::new();
            let mut current = |path: &str| -> Result<Option<(u64, Option<Content>)>> {
                let row: Option<(u64, Option<Vec<u8>>)> =
                    get.query_row([path], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
                row.map(|(r, b)| Ok((r, b.map(|b| postcard::from_bytes(&b)).transpose()?))).transpose()
            };
            let mut dirs: HashSet<&str> = HashSet::new(); // potwierdzone istniejące katalogi

            for op in ops {
                let (cur_rev, cur) = current(&op.path)?.unwrap_or((0, None));
                let already = match (&cur, &op.content) {
                    (None, None) => true,
                    (Some(a), Some(b)) => a.same(b.kind, &b.chunks),
                    _ => false,
                };
                if already {
                    // np. ponowienie commitu, którego odpowiedź zginęła
                    results.push(OpResult::Accepted(cur_rev));
                    continue;
                }
                let zone = zones.iter().position(|z| z.paths.iter().any(|p| within(&op.path, p)));
                if zone.is_some_and(|z| !zones[z].edit && !(zones[z].add && cur.is_none())) {
                    results.push(OpResult::Denied);
                    continue;
                }
                let mut ok = force || cur.is_none() || cur_rev == op.base;
                let is_dir = matches!(&op.content, Some(c) if c.kind == Kind::Dir);
                if ok && !is_dir {
                    // plik (lub usunięcie) nie może zastąpić niepustego katalogu
                    ok = !kids.exists(params![format!("{}/", op.path), format!("{}0", op.path)])?;
                }
                if ok && op.content.is_some() {
                    ok = !twin.exists(params![op.path.to_lowercase(), op.path])?;
                    if let Some((parent, _)) = op.path.rsplit_once('/').filter(|x| !dirs.contains(x.0)) {
                        let live = matches!(current(parent)?, Some((_, Some(c))) if c.kind == Kind::Dir);
                        if live {
                            dirs.insert(parent);
                        }
                        ok &= live;
                    }
                }
                if !ok {
                    results.push(OpResult::Conflict);
                    continue;
                }
                let new = op.content.as_ref().map_or(0, |c| c.size);
                let old = cur.as_ref().map_or(0, |c| c.size);
                // Przeniesienie nie zajmuje miejsca, a usunięty plik nadal je zajmuje w koszu.
                let moving = cur.is_none() && op.content.as_ref().is_some_and(|c| removed.get(&(zone, c.chunks.clone())).is_some_and(|v| !v.is_empty()));
                let room = zone.map_or(&mut room, |z| &mut zones[z].room);
                if let Some(room) = room.as_mut().filter(|_| op.content.is_some() && !is_dir && !moving) {
                    if new > *room + old {
                        results.push(OpResult::Full);
                        continue;
                    }
                    *room = *room + old - new;
                }
                if !guest.iter().any(|g| within(&op.path, g)) {
                    added += new;
                    taken += old;
                }
                trash_changed |= cur_rev > 0 && (cur.is_none() || op.content.is_none() || is_dir);
                if !is_dir {
                    dirs.remove(op.path.as_str());
                }
                rev += 1;
                let blob = op.content.as_ref().map(postcard::to_stdvec).transpose()?;
                put.execute(params![op.path, rev, blob, op.path.to_lowercase()])?;
                let mut src = 0;
                if let Some(old) = cur {
                    // Plik, w którego miejscu powstał folder, jest usunięty, a nie zmieniony.
                    let gone = op.content.is_none() || (is_dir && old.kind == Kind::File);
                    let how = if gone { DELETED } else { REPLACED };
                    retire.execute(params![now, how, cur_rev])?;
                    if how == DELETED && old.kind == Kind::File {
                        removed.entry((zone, old.chunks)).or_default().push(cur_rev);
                    }
                } else if let Some(from) = op.content.as_ref().filter(|c| c.kind == Kind::File).and_then(|c| removed.get_mut(&(zone, c.chunks.clone()))?.pop()) {
                    src = from;
                    retire.execute(params![now, MOVED, from])?;
                }
                log.execute(params![rev, op.path, blob, device, now, src])?;
                results.push(OpResult::Accepted(rev));
            }
            tx.execute("UPDATE kv SET v=? WHERE k='rev'", [rev])?;
        }
        tx.commit()?;
        *live = live.map(|n| n + added - taken);
        if trash_changed {
            *trash = None;
        }
        for (dir, r) in last.iter_mut() {
            let (a, b) = inside(dir);
            let hit = |(o, x): (&Op, &OpResult)| match x {
                OpResult::Accepted(n) if o.path >= a && o.path < b => Some(*n),
                _ => None,
            };
            *r = ops.iter().zip(&results).filter_map(hit).max().unwrap_or(0).max(*r);
        }
        Ok(Committed { before, after: last[&m.path], results })
    }

    /// Wersje pliku od najnowszej, wraz z tymi sprzed zmian nazwy.
    pub fn versions(&self, path: &str) -> Result<Vec<Version>> {
        let c = &self.db.lock().unwrap().c;
        // bez INDEXED BY planista przegląda całą historię
        let mut q = c.prepare_cached(&format!("{VERSION} INDEXED BY history_path WHERE path=? AND rev<=? AND {IS_FILE}"))?;
        let mut origin = c.prepare_cached("SELECT path FROM history WHERE rev=?")?;
        let (mut out, mut seen) = (Vec::new(), HashSet::new());
        let mut todo = vec![(path.to_string(), i64::MAX as u64)];
        while let Some((p, max)) = todo.pop() {
            let rows: Vec<(Version, u64)> = collect(q.query(params![p, max])?)?;
            for (v, src) in rows {
                if seen.insert(v.rev) {
                    if src > 0 {
                        let from: Option<String> = origin.query_row([src], |r| r.get(0)).optional()?;
                        todo.extend(from.map(|f| (f, src)));
                    }
                    out.push(v);
                }
            }
        }
        out.sort_by_key(|v| std::cmp::Reverse(v.rev));
        Ok(out)
    }

    /// Ostatnie wersje usuniętych plików, których nikt nie utworzył od nowa. Katalogów nie
    /// wymienia: wynikają ze ścieżek, a po zmianie nazwy zostawałyby tu puste. Plik, w którego
    /// miejscu jest teraz folder, też jest w koszu. `dir` to folder, do którego się ograniczamy.
    pub fn trash(&self, dir: &str) -> Result<Vec<Version>> {
        let c = &self.db.lock().unwrap().c;
        let mut q = c.prepare_cached(&format!(
            "{VERSION} h INDEXED BY history_trash WHERE {IN_TRASH} AND path>=?1 AND path<?2 ORDER BY path"
        ))?;
        let rows: Vec<(Version, u64)> = collect(q.query(<[String; 2]>::from(inside(dir)))?)?;
        Ok(rows.into_iter().map(|r| r.0).collect())
    }

    /// Układa zmiany przywracające wersję `rev` albo zawartość kosza pod `path`.
    /// Brakujące katalogi nadrzędne są odtwarzane.
    pub fn restore_ops(&self, path: &str, rev: Option<u64>) -> Result<Vec<Op>> {
        let from: Vec<(String, u64)> = match rev {
            // Numer musi należeć do historii tego pliku, inaczej pomyłka wstawiłaby tu obcą treść.
            Some(rev) => {
                if !self.versions(path)?.iter().any(|v| v.rev == rev) {
                    bail!("ten plik nie ma wersji {rev}");
                }
                vec![(path.to_string(), rev)]
            }
            None => {
                let inside = format!("{path}/");
                let hit = |v: &Version| v.path == path || v.path.starts_with(&inside);
                self.trash("")?.into_iter().filter(hit).map(|v| (v.path, v.rev)).collect()
            }
        };
        let c = &self.db.lock().unwrap().c;
        let mut content = c.prepare_cached("SELECT content FROM history WHERE rev=? AND content IS NOT NULL")?;
        let mut entry = c.prepare_cached("SELECT rev, content FROM entries WHERE path=?")?;
        let mut ops: Vec<Op> = Vec::new();
        let mut dirs = BTreeSet::new();
        for (p, rev) in from {
            let blob: Option<Vec<u8>> = content.query_row([rev], |r| r.get(0)).optional()?;
            let ct: Content = postcard::from_bytes(&blob.with_context(|| format!("nie ma już wersji {rev}"))?)?;
            dirs.extend(p.match_indices('/').map(|(i, _)| p[..i].to_string()));
            ops.push(Op { path: p, base: 0, content: Some(ct) });
        }
        // Jeśli w koszu jest i dawny plik, i nowszy folder o tej nazwie, wraca folder.
        ops.retain(|o| !dirs.contains(&o.path));
        ops.extend(dirs.into_iter().map(|path| Op { path, base: 0, content: Some(DIR) }));
        let mut out = Vec::new();
        for mut op in ops {
            let cur: Option<(u64, Option<Vec<u8>>)> =
                entry.query_row([&op.path], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let (rev, cur) = cur.unwrap_or((0, None));
            let cur: Option<Content> = cur.map(|b| postcard::from_bytes(&b)).transpose()?;
            let ct = op.content.as_ref().unwrap();
            if cur.is_some_and(|x| x.same(ct.kind, &ct.chunks)) {
                continue; // już tak jest
            }
            op.base = rev;
            out.push(op);
        }
        out.sort_by(|a, b| a.path.cmp(&b.path)); // rodzice przed dziećmi
        Ok(out)
    }

    /// Znajduje ścieżkę zapisaną z inną wielkością liter.
    pub fn resolve(&self, path: &str) -> Result<String> {
        let c = &self.db.lock().unwrap().c;
        if c.prepare_cached("SELECT 1 FROM entries WHERE path=?")?.exists([path])? {
            return Ok(path.into());
        }
        let found = c
            .query_row("SELECT path FROM entries WHERE fold=? ORDER BY rev DESC LIMIT 1", [path.to_lowercase()], |r| r.get(0))
            .optional()?;
        Ok(found.unwrap_or_else(|| path.into()))
    }

    /// Trwale zapomina całą historię plików z tego folderu, które są w koszu, także sprzed zmian nazwy.
    pub fn empty_trash(&self, dir: &str) -> Result<u64> {
        let paths: Vec<String> = self.trash(dir)?.into_iter().map(|v| v.path).collect();
        let mut g = self.db.lock().unwrap();
        let tx = g.c.transaction()?;
        {
            // bez INDEXED BY każdy plik to przegląd całej historii: przy 10 000 plików serwer stał ponad minutę
            let del = format!("DELETE FROM history INDEXED BY history_path WHERE path=?1 AND {IS_FILE}");
            let mut here = tx.prepare_cached(&format!(
                // Warunek powtórzony: ktoś mógł właśnie coś przywrócić.
                "{del} AND NOT EXISTS(SELECT 1 FROM entries WHERE path=?1 AND {IS_FILE}) RETURNING src"
            ))?;
            // Pod dawną nazwą może już być inny plik; jego wersje są nowsze niż `src`.
            let mut earlier = tx.prepare_cached(&format!("{del} AND rev<=?2 AND until IS NOT NULL RETURNING src"))?;
            let mut origin = tx.prepare_cached("SELECT path FROM history WHERE rev=?")?;
            for p in &paths {
                let mut srcs: Vec<u64> = here.query_map([p], |r| r.get(0))?.collect::<Result<_, _>>()?;
                while let Some(src) = srcs.pop() {
                    if src == 0 {
                        continue;
                    }
                    let from: Option<String> = origin.query_row([src], |r| r.get(0)).optional()?;
                    if let Some(from) = from {
                        for x in earlier.query_map(params![from, src], |r| r.get(0))? {
                            srcs.push(x?);
                        }
                    }
                }
            }
        }
        tx.commit()?;
        g.trash = None;
        Ok(paths.len() as u64)
    }

    /// Zwalnia pliki bazy przed ich usunięciem, nawet jeśli ktoś trzyma jeszcze ten obiekt.
    pub fn close(&self) -> Result<()> {
        self.db.lock().unwrap().c = Connection::open_in_memory()?;
        Ok(())
    }

    pub fn is_dir(&self, path: &str) -> Result<bool> {
        Ok(living_dir(&self.db.lock().unwrap().c, path)?.is_some())
    }

    pub fn set_guest(&self, dirs: Vec<String>) {
        let mut g = self.db.lock().unwrap();
        if g.guest != dirs {
            (g.guest, g.live, g.trash) = (dirs, None, None);
        }
    }

    pub fn make_dir(&self, path: &str, device: &str) -> Result<()> {
        if self.is_dir(path)? {
            return Ok(());
        }
        let r = self.commit_within(&Mount::default(), device, &[Op { path: path.into(), base: 0, content: Some(DIR) }], Rules { force: true, ..Default::default() })?;
        if !matches!(r.results[0], OpResult::Accepted(_)) {
            bail!("nie udało się utworzyć folderu „{path}”");
        }
        Ok(())
    }

    /// Wszystko, co zmieniło się w folderze po rewizji `since`, w kolejności zmian.
    pub fn changed(&self, dir: &str, since: u64) -> Result<Vec<(String, Option<Content>)>> {
        let g = self.db.lock().unwrap();
        let mut q = g.c.prepare_cached("SELECT path, content FROM entries INDEXED BY entries_rev WHERE rev>? AND path>=? AND path<? ORDER BY rev")?;
        let (a, b) = inside(dir);
        let mut rows = q.query(params![since, a, b])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let content = r.get_ref(1)?.as_blob_or_null()?.map(postcard::from_bytes).transpose()?;
            out.push((r.get_ref(0)?.as_str()?[a.len()..].to_string(), content));
        }
        Ok(out)
    }

    /// Cała bieżąca zawartość folderu, ze ścieżkami względem niego.
    pub fn tree(&self, dir: &str) -> Result<BTreeMap<String, Content>> {
        let g = self.db.lock().unwrap();
        let mut q = g.c.prepare_cached("SELECT path, content FROM entries WHERE path>=? AND path<? AND content IS NOT NULL")?;
        let (a, b) = inside(dir);
        let mut rows = q.query([&a, &b])?;
        let mut out = BTreeMap::new();
        while let Some(r) = rows.next()? {
            out.insert(r.get_ref(0)?.as_str()?[a.len()..].to_string(), postcard::from_bytes(r.get_ref(1)?.as_blob()?)?);
        }
        Ok(out)
    }

    /// Wymazuje kosz tego folderu, a z `all` całą historię nieistniejących już plików.
    pub fn forget(&self, dir: &str, all: bool) -> Result<()> {
        let mut g = self.db.lock().unwrap();
        let (a, b) = inside(dir);
        g.c.execute(
            "DELETE FROM history WHERE path>=?1 AND path<?2 AND content IS NOT NULL AND (?3 OR how=2)
             AND NOT EXISTS(SELECT 1 FROM entries e WHERE e.path=history.path AND e.content IS NOT NULL)",
            params![a, b, all],
        )?;
        g.trash = None;
        Ok(())
    }

    /// Układa zmiany usuwające plik albo folder z całą zawartością. Wszystko trafia do kosza.
    pub fn delete_ops(&self, path: &str) -> Result<Vec<Op>> {
        let c = &self.db.lock().unwrap().c;
        let mut q = c.prepare_cached("SELECT path, rev FROM entries WHERE (path=?1 OR (path>=?2 AND path<?3)) AND content IS NOT NULL ORDER BY path DESC")?;
        let (a, b) = inside(path);
        let rows = q.query_map([path, &a, &b], |r| Ok(Op { path: r.get(0)?, base: r.get(1)?, content: None }))?;
        Ok(rows.collect::<Result<_, _>>()?) // dzieci przed rodzicami
    }

    /// Podsumowanie każdego folderu. Czyta osobnym połączeniem, bo przegląda całe drzewo.
    pub fn totals(&self) -> Result<HashMap<String, Total>> {
        let c = Connection::open(&self.file)?;
        let mut q = c.prepare("SELECT path, rev, content FROM entries WHERE content IS NOT NULL")?;
        let mut born = c.prepare("SELECT time FROM history WHERE rev=?")?;
        let mut rows = q.query([])?;
        let (mut out, mut dirs): (HashMap<String, Total>, Vec<(String, u64)>) = Default::default();
        while let Some(r) = rows.next()? {
            let path = r.get_ref(0)?.as_str()?;
            let ct: Content = postcard::from_bytes(r.get_ref(2)?.as_blob()?)?;
            if ct.kind == Kind::Dir {
                dirs.push((path.into(), r.get(1)?));
                continue;
            }
            for (i, _) in path.match_indices('/') {
                if !out.contains_key(&path[..i]) {
                    out.insert(path[..i].into(), Total { time: i64::MIN, ..Default::default() });
                }
                let t = out.get_mut(&path[..i]).unwrap();
                t.files += 1;
                t.bytes += ct.size;
                t.time = t.time.max(ct.mtime.div_euclid(1_000_000_000));
            }
        }
        for (d, rev) in dirs {
            if let std::collections::hash_map::Entry::Vacant(e) = out.entry(d) {
                e.insert(Total { time: born.query_row([rev], |r| r.get(0)).optional()?.unwrap_or(0), ..Default::default() });
            }
        }
        Ok(out)
    }

    /// Bezpośrednia zawartość folderu (pusta ścieżka to całe drzewo), bez przeglądania
    /// podfolderów. `None`: nie ma takiego folderu.
    pub fn list(&self, dir: &str) -> Result<Option<Vec<(String, Content)>>> {
        if !dir.is_empty() && !self.content(dir, None)?.is_some_and(|c| c.kind == Kind::Dir) {
            return Ok(None);
        }
        let c = &self.db.lock().unwrap().c;
        let mut q = c.prepare_cached("SELECT path, content FROM entries WHERE path>=? AND content IS NOT NULL ORDER BY path LIMIT 1")?;
        let inside = if dir.is_empty() { String::new() } else { format!("{dir}/") };
        let (mut out, mut from) = (Vec::new(), inside.clone());
        loop {
            let row: Option<(String, Vec<u8>)> = q.query_row([&from], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
            let Some((path, blob)) = row else { break };
            let Some(name) = path.strip_prefix(&inside) else { break };
            from = match name.split_once('/') {
                // Wnętrze podfolderu pomijamy jednym skokiem; '0' następuje zaraz po '/'.
                Some((sub, _)) => format!("{inside}{sub}0"),
                None => {
                    out.push((name.to_string(), postcard::from_bytes(&blob)?));
                    format!("{path}\0")
                }
            };
        }
        Ok(Some(out))
    }

    /// Rewizja i treść istniejącej ścieżki.
    pub fn entry(&self, path: &str) -> Result<Option<(u64, Content)>> {
        let c = &self.db.lock().unwrap().c;
        let row: Option<(u64, Vec<u8>)> =
            c.prepare_cached("SELECT rev, content FROM entries WHERE path=? AND content IS NOT NULL")?.query_row([path], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        row.map(|(rev, b)| Ok((rev, postcard::from_bytes(&b)?))).transpose()
    }

    /// Istniejąca ścieżka bez względu na wielkość liter, w zapisie z serwera.
    pub fn find(&self, path: &str) -> Result<Option<(String, u64, Content)>> {
        let c = &self.db.lock().unwrap().c;
        let row: Option<(String, u64, Vec<u8>)> = c
            .prepare_cached("SELECT path, rev, content FROM entries INDEXED BY entries_fold WHERE fold=? AND content IS NOT NULL LIMIT 1")?
            .query_row([path.to_lowercase()], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?;
        row.map(|(p, rev, b)| Ok((p, rev, postcard::from_bytes(&b)?))).transpose()
    }

    /// Pliki i foldery, których ścieżka spełnia warunek. Czyta osobnym połączeniem, bo przegląda całe drzewo.
    pub fn select(&self, want: impl Fn(&str) -> bool) -> Result<Vec<(String, Content)>> {
        let c = Connection::open(&self.file)?;
        let mut q = c.prepare("SELECT path, content FROM entries WHERE content IS NOT NULL")?;
        let (mut rows, mut out) = (q.query([])?, Vec::new());
        while let Some(r) = rows.next()? {
            let path = r.get_ref(0)?.as_str()?;
            if want(path) {
                out.push((path.to_string(), postcard::from_bytes(r.get_ref(1)?.as_blob()?)?));
            }
        }
        Ok(out)
    }

    /// Bieżąca treść ścieżki albo jej wersja z historii.
    pub fn content(&self, path: &str, rev: Option<u64>) -> Result<Option<Content>> {
        if let Some(rev) = rev {
            if !self.versions(path)?.iter().any(|v| v.rev == rev) {
                return Ok(None);
            }
        }
        let c = &self.db.lock().unwrap().c;
        let blob: Option<Option<Vec<u8>>> = match rev {
            None => c.prepare_cached("SELECT content FROM entries WHERE path=?")?.query_row([path], |r| r.get(0)).optional()?,
            Some(rev) => c.prepare_cached("SELECT content FROM history WHERE rev=?")?.query_row([rev], |r| r.get(0)).optional()?,
        };
        Ok(blob.flatten().map(|b| postcard::from_bytes(&b)).transpose()?)
    }

    /// Ostatnie zmiany plików w folderze od najnowszej. Czyta osobnym połączeniem: w dawno
    /// nieruszanym folderze trzeba przejrzeć całą historię.
    pub fn recent(&self, dir: &str, n: usize) -> Result<Vec<Recent>> {
        let c = Connection::open(&self.file)?;
        let mut q = c.prepare(&format!(
            "SELECT h.path, h.time, h.device, h.content, (SELECT path FROM history WHERE rev=h.src)
             FROM history h WHERE +path>=?1 AND +path<?2 AND (content IS NULL OR {IS_FILE}) ORDER BY rev DESC LIMIT ?3"
        ))?;
        let (a, b) = inside(dir);
        // Usunięcie, które jest połową zmiany nazwy, tylko by myliło.
        let mut moved = c.prepare("SELECT 1 FROM history INDEXED BY history_path WHERE path=? AND how=3 AND until=?")?;
        let mut rows = q.query(params![a, b, n as i64 * 2])?;
        let mut out = Vec::new();
        while let Some(r) = rows.next()? {
            let blob: Option<Vec<u8>> = r.get(3)?;
            let x = Recent {
                path: r.get(0)?,
                time: r.get(1)?,
                device: r.get(2)?,
                size: blob.map(|b| postcard::from_bytes::<Content>(&b)).transpose()?.map(|c| c.size),
                from: r.get(4)?,
            };
            if x.size.is_none() && moved.exists(params![x.path, x.time])? {
                continue;
            }
            out.push(x);
            if out.len() == n {
                break;
            }
        }
        Ok(out)
    }

    /// Zajęte miejsce: bieżące pliki i kosz, bez poprzednich wersji.
    pub fn used(&self) -> Result<u64> {
        self.db.lock().unwrap().used()
    }

    /// Zapomina wersje, których czas przechowywania minął. Zwraca ich liczbę.
    pub fn prune(&self, now: i64, keep_deleted: u64, keep_versions: u64) -> Result<usize> {
        let (d, v) = (now - keep_deleted as i64, now - keep_versions as i64);
        let mut g = self.db.lock().unwrap();
        g.trash = None;
        let c = &g.c;
        let n = c.execute(
            "DELETE FROM history WHERE (how=2 AND until<=?1) OR (how IN (1,3) AND until<=?2)",
            params![d, v],
        )?;
        c.execute("DELETE FROM history WHERE content IS NULL AND time<=?", [d.min(v)])?;
        Ok(n)
    }

    /// Bloki potrzebne aktualnym plikom i zachowanym wersjom. Czyta osobnym
    /// połączeniem, więc nie wstrzymuje synchronizacji.
    pub fn live_blocks(&self) -> Result<HashSet<Hash>> {
        let c = Connection::open(&self.file)?;
        let mut out = HashSet::new();
        // Jedno zapytanie to jeden spójny obraz bazy.
        let mut q = c.prepare(
            "SELECT content FROM entries WHERE content IS NOT NULL UNION ALL SELECT content FROM history WHERE content IS NOT NULL",
        )?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let ct: Content = postcard::from_bytes(r.get_ref(0)?.as_blob()?)?;
            out.extend(ct.chunks.iter().map(|c| c.hash));
        }
        Ok(out)
    }

    /// Chroni przed przestawionym zegarem: po skoku o ponad tydzień (także po długim
    /// postoju serwera) jedno czyszczenie historii jest pomijane.
    pub fn clock_is_sane(&self, now: i64) -> Result<bool> {
        let c = &self.db.lock().unwrap().c;
        let last: Option<i64> = c.query_row("SELECT v FROM kv WHERE k='clean'", [], |r| r.get(0)).optional()?;
        c.execute("INSERT OR REPLACE INTO kv VALUES('clean', ?)", [now])?;
        Ok(last.is_none_or(|l| (0..=7 * 86400).contains(&(now - l))))
    }
}

/// Folder pod nazwą dawnej biblioteki. Nieznana nazwa to klient sprzed 0.3, który łączy się
/// pierwszy raz: dostaje folder główny o tej nazwie.
fn old_library(g: &mut Inner, name: &str) -> Result<Mount> {
    let known = g.c.query_row("SELECT path, uid, offset, born FROM mounts WHERE name=?", [name], |r| {
        Ok(Mount { path: r.get(0)?, id: r.get(1)?, offset: r.get(2)?, born: r.get(3)? })
    });
    if let Some(m) = known.optional()? {
        return Ok(m);
    }
    let wanted = folder_name(name);
    let there: Option<(String, u64, bool)> = g
        .c
        .query_row(
            &format!("SELECT path, rev, {IS_FILE} FROM entries WHERE fold=? AND content IS NOT NULL"),
            [wanted.to_lowercase()],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    let tx = g.c.transaction()?;
    let (path, born) = match there {
        Some((p, _, true)) => bail!("na serwerze jest już plik o nazwie „{p}”"),
        Some((p, rev, false)) => (p, rev),
        None => {
            let rev: u64 = tx.query_row("UPDATE kv SET v=v+1 WHERE k='rev' RETURNING v", [], |r| r.get(0))?;
            let dir = postcard::to_stdvec(&DIR)?;
            tx.execute("INSERT OR REPLACE INTO entries VALUES(?, ?, ?, ?)", params![wanted, rev, dir, wanted.to_lowercase()])?;
            let now = chrono::Utc::now().timestamp();
            tx.execute("INSERT INTO history(rev, path, content, device, time) VALUES(?, ?, ?, 'serwer', ?)", params![rev, wanted, dir, now])?;
            (wanted, rev)
        }
    };
    let m = Mount { path, id: crate::util::random(), offset: 0, born };
    tx.execute("INSERT INTO mounts VALUES(?, ?, ?, 0, ?)", params![name, m.path, m.id, born])?;
    tx.commit()?;
    g.last.remove(""); // jedyny folder, w którym właśnie coś przybyło
    Ok(m)
}

/// Zapisany wpis jest plikiem: `Content` zaczyna się od `kind`. NULL (usunięcie) też nie spełnia warunku.
const IS_FILE: &str = "substr(content, 1, 1)=x'00'";
/// Ostatnia wersja usuniętego pliku (`h` to wiersz historii), którego nikt nie utworzył od nowa.
const IN_TRASH: &str = "how=2 AND substr(content, 1, 1)=x'00' AND NOT EXISTS(
        SELECT 1 FROM entries WHERE path=h.path AND substr(content, 1, 1)=x'00')
    AND rev=(SELECT MAX(rev) FROM history INDEXED BY history_trash WHERE path=h.path AND how=2 AND substr(content, 1, 1)=x'00')";
const VERSION: &str = "SELECT path, rev, content, time, device, until, src FROM history";

fn collect(mut rows: rusqlite::Rows) -> Result<Vec<(Version, u64)>> {
    let mut out = Vec::new();
    while let Some(r) = rows.next()? {
        let ct: Content = postcard::from_bytes(r.get_ref(2)?.as_blob()?)?;
        let v = Version {
            path: r.get(0)?,
            rev: r.get(1)?,
            kind: ct.kind,
            size: ct.size,
            time: r.get(3)?,
            device: r.get(4)?,
            until: r.get(5)?,
        };
        out.push((v, r.get(6)?));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use OpResult::*;

    fn file(n: u8) -> Option<Content> {
        Some(Content { kind: Kind::File, size: 1, mtime: 0, chunks: vec![ChunkRef { hash: [n; 32], len: 1 }] })
    }
    fn dir() -> Option<Content> {
        Some(Content { kind: Kind::Dir, size: 0, mtime: 0, chunks: vec![] })
    }

    #[test]
    fn commit_rules() {
        let d = tempfile::tempdir().unwrap();
        let m = Meta::open(&d.path().join("m.db")).unwrap();
        let all = Mount::default();
        let c = |p: &str, base, content| m.commit(&all, "t", &[Op { path: p.into(), base, content }]).unwrap().results[0];
        assert_eq!(c("a", 0, file(1)), Accepted(1));
        assert_eq!(c("a", 0, file(1)), Accepted(1), "ponowienie jest bezpieczne");
        assert_eq!(c("a", 0, file(2)), Conflict);
        assert_eq!(c("a", 1, file(2)), Accepted(2));
        assert_eq!(c("a", 1, None), Conflict, "usunięcie nie wygrywa z nowszą edycją");
        assert_eq!(c("a/b", 0, file(1)), Conflict, "rodzic jest plikiem");
        assert_eq!(c("a", 2, None), Accepted(3));
        assert_eq!(c("a", 2, file(5)), Accepted(4), "edycja wygrywa z usunięciem");
        assert_eq!(c("d", 0, dir()), Accepted(5));
        assert_eq!(c("d/x", 0, file(1)), Accepted(6));
        assert_eq!(c("d", 5, None), Conflict, "katalog nie jest pusty");
        assert_eq!(c("d", 5, file(1)), Conflict);
        assert_eq!(c("brak/x", 0, file(1)), Conflict, "rodzic nie istnieje");
        assert_eq!(c("D", 0, dir()), Conflict, "istnieje już d");
        let (items, more) = m.changes(&all, 4).unwrap();
        assert_eq!((items.len(), more), (2, false));
        for bad in ["../x", "a\\b", "/x", "", "a//b", ".broccolino/x", ".Broccolino"] {
            assert!(m.commit(&all, "t", &[Op { path: bad.into(), base: 0, content: dir() }]).is_err(), "{bad}");
        }
    }

    #[test]
    fn quota_counts_files_and_trash() {
        let d = tempfile::tempdir().unwrap();
        let m = Meta::open(&d.path().join("m.db")).unwrap();
        let all = Mount::default();
        let big = |n: u8, size| Some(Content { kind: Kind::File, size, mtime: 0, chunks: vec![ChunkRef { hash: [n; 32], len: size as u32 }] });
        let c = |ops: &[(&str, u64, Option<Content>)]| {
            let ops: Vec<Op> = ops.iter().map(|o| Op { path: o.0.into(), base: o.1, content: o.2.clone() }).collect();
            m.commit_within(&all, "t", &ops, Rules { room: Some(100u64.saturating_sub(m.used().unwrap())), ..Default::default() }).unwrap().results
        };
        assert_eq!(c(&[("a", 0, big(1, 60)), ("b", 0, big(2, 50)), ("c", 0, big(3, 40))]), [Accepted(1), Full, Accepted(2)]);
        assert_eq!((m.used().unwrap(), c(&[("d", 0, big(4, 1))])[0], c(&[("d", 0, big(4, 0))])[0]), (100, Full, Accepted(3)));
        assert_eq!(c(&[("a", 1, None), ("x", 0, big(1, 60))]), [Accepted(4), Accepted(5)], "przeniesienie mieści się zawsze");
        assert_eq!(m.used().unwrap(), 100);
        assert_eq!(c(&[("x", 5, big(5, 61))])[0], Full);
        assert_eq!(c(&[("x", 5, big(5, 20))])[0], Accepted(6), "mniejsza wersja");
        assert_eq!(c(&[("c", 2, None)])[0], Accepted(7));
        assert_eq!((m.used().unwrap(), c(&[("e", 0, big(6, 41))])[0]), (60, Full), "kosz też zajmuje miejsce");
        m.empty_trash("").unwrap();
        assert_eq!((c(&[("e", 0, big(6, 80))])[0], m.used().unwrap()), (Accepted(8), 100));
        // Licznik prowadzony na bieżąco zgadza się z policzonym od nowa.
        drop(m);
        assert_eq!(Meta::open(&d.path().join("m.db")).unwrap().used().unwrap(), 100);
    }

    #[test]
    fn file_replaced_by_folder_is_in_trash() {
        let d = tempfile::tempdir().unwrap();
        let m = Meta::open(&d.path().join("m.db")).unwrap();
        let all = Mount::default();
        let c = |p: &str, base, content| m.commit(&all, "t", &[Op { path: p.into(), base, content }]).unwrap().results[0];
        let trash = || m.trash("").unwrap().into_iter().map(|v| (v.path, v.rev)).collect::<Vec<_>>();
        let ops = |p: &str| m.restore_ops(p, None).unwrap().into_iter().map(|o| (o.path, o.content.unwrap().kind)).collect::<Vec<_>>();
        c("a", 0, file(1));
        c("a", 1, dir());
        c("a/w", 0, file(2));
        assert_eq!(trash(), [("a".into(), 1)], "folder istnieje");
        assert_eq!(m.versions("a").unwrap().len(), 1, "folder nie jest wersją pliku");
        assert!(m.restore_ops("a", Some(2)).is_err());
        c("a/w", 3, None);
        c("a", 2, None);
        assert_eq!(trash(), [("a".into(), 1), ("a/w".into(), 3)], "folder usunięty");
        assert_eq!(ops("a"), [("a".into(), Kind::Dir), ("a/w".into(), Kind::File)], "najpierw wraca folder");
        // Opróżnienie przy istniejącym folderze: znika dawny plik, folder zostaje.
        c("a", 0, dir());
        assert_eq!(m.empty_trash("").unwrap(), 2);
        assert!(trash().is_empty() && m.versions("a").unwrap().is_empty());
        assert_eq!(c("a/n", 0, file(3)), Accepted(7));
        // Bez folderu wraca sam plik.
        c("b", 0, file(4));
        c("b", 8, dir());
        c("b", 9, None);
        assert_eq!(ops("b"), [("b".into(), Kind::File)]);
    }

    #[test]
    fn emptied_trash_forgets_earlier_names() {
        let d = tempfile::tempdir().unwrap();
        let m = Meta::open(&d.path().join("m.db")).unwrap();
        let all = Mount::default();
        let op = |p: &str, base, content| Op { path: p.into(), base, content };
        let c = |ops: &[Op]| assert!(m.commit(&all, "t", ops).unwrap().results.iter().all(|r| *r != Conflict));
        c(&[op("a", 0, file(1))]); // 1
        c(&[op("a", 1, file(2))]); // 2
        c(&[op("a", 2, None), op("b", 0, file(2))]); // 3, 4
        c(&[op("b", 4, None), op("c", 0, file(2))]); // 5, 6
        c(&[op("a", 0, file(9))]); // 7: inny plik pod dawną nazwą
        c(&[op("a", 7, file(8))]); // 8
        c(&[op("z", 0, file(5))]); // 9
        c(&[op("z", 9, None), op("y", 0, file(5))]); // 10, 11: przeniesiony, ale wciąż istnieje
        assert_eq!(m.versions("c").unwrap().iter().map(|v| v.rev).collect::<Vec<_>>(), [6, 4, 2, 1]);
        let r = m.recent("", 2).unwrap();
        assert_eq!((r[0].path.as_str(), r[0].from.as_deref(), r[1].path.as_str()), ("y", Some("z"), "z"));
        c(&[op("c", 6, None)]); // 12
        assert_eq!(m.empty_trash("").unwrap(), 1);
        assert_eq!(m.live_blocks().unwrap(), HashSet::from([[9; 32], [8; 32], [5; 32]]));
        assert_eq!(m.versions("a").unwrap().iter().map(|v| v.rev).collect::<Vec<_>>(), [8, 7]);
        assert_eq!(m.versions("y").unwrap().len(), 2);
    }

    #[test]
    fn listing_and_deleting_folders() {
        let d = tempfile::tempdir().unwrap();
        let m = Meta::open(&d.path().join("m.db")).unwrap();
        let all = Mount::default();
        let c = |p: &str, base, content| m.commit(&all, "t", &[Op { path: p.into(), base, content }]).unwrap().results[0];
        c("dwa", 0, dir());
        // Nazwy sortujące się między "d" a "d/x" nie mogą ukryć ani powtórzyć folderu.
        for (p, x) in [("d", dir()), ("d-1", file(1)), ("d.txt", file(1)), ("d0", file(1)), ("ż", dir())] {
            c(&format!("dwa/{p}"), 0, x);
        }
        for i in 0..50 {
            c(&format!("dwa/d/{i:02}"), 0, file(2));
        }
        c("dwa/d/sub", 0, dir());
        c("dwa/d/sub/x", 0, file(3));
        c("a", 0, file(4));
        c("dwa-obok", 0, dir());
        c("dwa-obok/x", 0, file(5));
        let names = |p: &str| m.list(p).unwrap().map(|v| v.into_iter().map(|x| x.0).collect::<Vec<_>>());
        assert_eq!(names("").unwrap(), ["a", "dwa", "dwa-obok"]);
        assert_eq!(names("dwa").unwrap(), ["d", "d-1", "d.txt", "d0", "ż"]);
        assert_eq!(names("dwa/d").unwrap().len(), 51);
        assert_eq!(names("dwa/d/sub").unwrap(), ["x"]);
        assert_eq!(names("dwa/ż").unwrap().len(), 0);
        assert!(names("dwa/d.txt").is_none() && names("brak").is_none());
        let t = m.totals().unwrap();
        assert_eq!((t["dwa"].files, t["dwa/d"].files, t["dwa/d/sub"].files, t["dwa-obok"].files), (54, 51, 1, 1));
        assert!(t["dwa/ż"].files == 0 && t["dwa/ż"].time > 0 && !t.contains_key("a"));
        assert_eq!(m.recent("dwa/d/sub", 9).unwrap().len(), 1);

        // Usunięcie folderu to zwykła zmiana: zawartość jest w koszu, sąsiad o podobnej nazwie zostaje.
        let r = m.commit(&all, "t", &m.delete_ops("dwa").unwrap()).unwrap();
        assert!(!r.results.contains(&Conflict));
        assert_eq!(names("").unwrap(), ["a", "dwa-obok"]);
        assert_eq!((m.trash("").unwrap().len(), m.trash("dwa/d").unwrap().len(), m.trash("dwa-obok").unwrap().len()), (54, 51, 0));
        assert_eq!(m.empty_trash("dwa/d").unwrap(), 51);
        assert_eq!(m.trash("").unwrap().len(), 3);
        assert_eq!(m.totals().unwrap().len(), 1);
    }

    #[test]
    fn mounts_see_only_their_folder() {
        let d = tempfile::tempdir().unwrap();
        let m = Meta::open(&d.path().join("m.db")).unwrap();
        let all = Mount::default();
        let c = |at: &Mount, p: &str, base, content| m.commit(at, "t", &[Op { path: p.into(), base, content }]);
        assert!(m.mount("/A").is_err(), "sama synchronizacja nie zakłada folderu");
        for p in ["A", "A/B", "AB"] {
            c(&all, p, 0, dir()).unwrap();
        }
        let ((a, ra), (b, rb)) = (m.mount("/A").unwrap(), m.mount("/A/B").unwrap());
        assert_eq!((ra, rb), (2, 0));
        assert!(a.id != b.id && a.id == m.mount("/A").unwrap().0.id && m.mount("/").unwrap().0.id != a.id);
        c(&all, "AB/x", 0, file(1)).unwrap(); // 4
        assert_eq!((m.last("A").unwrap(), m.last("AB").unwrap(), m.last("").unwrap()), (2, 4, 4));
        // `before` pomija cudze foldery, ale nigdy zmian we własnym: inaczej klient by je przeoczył.
        c(&all, "A/B/obcy", 0, file(2)).unwrap(); // 5
        let r = c(&b, "A/B/mój", 0, file(3)).unwrap();
        assert_eq!((r.before, r.after), (5, 6));
        assert_eq!(c(&a, "A/y", 0, file(3)).unwrap().before, 6);
        assert_eq!(m.changes(&b, 0).unwrap().0.iter().map(|c| c.path.as_str()).collect::<Vec<_>>(), ["A/B/obcy", "A/B/mój"]);
        assert!(m.foreign("A", 0, "inny").unwrap() && !m.foreign("A", 0, "t").unwrap() && !m.foreign("AB", 4, "inny").unwrap());
        assert_eq!((b.relative("A/B/mój"), b.relative("A/y"), b.full("z"), all.full("z")), ("mój".into(), "/A/y".into(), "A/B/z".into(), "z".into()));

        // Folder usunięty i założony od nowa to inny folder: stare połączenie nic już nie robi.
        m.commit(&all, "t", &m.delete_ops("A/B").unwrap()).unwrap();
        assert!(m.changes(&b, 0).is_err() && c(&b, "A/B/n", 0, file(4)).is_err() && m.changes(&a, 0).is_ok());
        c(&all, "A/B", 0, dir()).unwrap();
        assert!(m.changes(&b, 0).is_err() && m.mount("/A/B").unwrap().0.id != b.id);
    }

    #[test]
    fn big_trash_is_emptied_quickly() {
        let d = tempfile::tempdir().unwrap();
        let m = Meta::open(&d.path().join("m.db")).unwrap();
        let all = Mount::default();
        let n = 20_000;
        let ops = |del: bool| -> Vec<Op> {
            (0..n).map(|i| Op { path: format!("{i}"), base: if del { i + 1 } else { 0 }, content: if del { None } else { file(i as u8) } }).collect()
        };
        m.commit(&all, "t", &ops(false)).unwrap();
        m.commit(&all, "t", &ops(true)).unwrap();
        let t = std::time::Instant::now();
        assert_eq!(m.empty_trash("").unwrap(), n);
        assert!(t.elapsed().as_secs() < 10, "{:?}", t.elapsed());
        assert!(m.trash("").unwrap().is_empty());
    }

    /// Baza serwera 0.1/0.2 z trzema bibliotekami; `layout` 0 nie ma jeszcze kolumn kosza.
    fn old_server(p: &Path, layout: i64) {
        let c = Connection::open(p).unwrap();
        c.execute_batch(
            "CREATE TABLE libraries(id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL, uid BLOB NOT NULL, rev INTEGER NOT NULL);
             CREATE TABLE entries(lib INTEGER NOT NULL, path TEXT NOT NULL, rev INTEGER NOT NULL, content BLOB, fold TEXT NOT NULL,
                PRIMARY KEY(lib, path)) WITHOUT ROWID;
             CREATE UNIQUE INDEX entries_rev ON entries(lib, rev);
             CREATE INDEX entries_fold ON entries(lib, fold) WHERE content IS NOT NULL;
             CREATE TABLE history(lib INTEGER NOT NULL, rev INTEGER NOT NULL, path TEXT NOT NULL, content BLOB,
                device TEXT NOT NULL, time INTEGER NOT NULL, PRIMARY KEY(lib, rev)) WITHOUT ROWID;
             CREATE INDEX history_path ON history(lib, path);",
        ).unwrap();
        for (id, name, rev) in [(1, "Dom", 4), (2, "dom", 1), (5, "a/b:", 0)] {
            c.execute("INSERT INTO libraries VALUES(?, ?, ?, ?)", params![id, name, [id as u8; 16], rev]).unwrap();
        }
        let blob = |x: Option<Content>| x.map(|c| postcard::to_stdvec(&c).unwrap());
        for (lib, rev, path, x) in [(1, 1, "a", file(1)), (1, 2, "a", file(2)), (1, 3, "a", None), (1, 4, "Żuk", file(3)), (2, 1, "b", file(4))] {
            c.execute("INSERT INTO history VALUES(?, ?, ?, ?, 't', 100)", params![lib, rev, path, blob(x.clone())]).unwrap();
            c.execute("INSERT OR REPLACE INTO entries VALUES(?, ?, ?, ?, ?)", params![lib, path, rev, blob(x), path.to_lowercase()]).unwrap();
        }
        if layout > 0 {
            c.execute_batch(ADD_TRASH).unwrap();
            c.execute_batch("CREATE INDEX history_trash ON history(lib, path) WHERE how=2; INSERT INTO kv VALUES('last_lib', 4);").unwrap();
        }
    }

    #[test]
    fn libraries_become_folders() {
        for layout in [0, 1] {
            let d = tempfile::tempdir().unwrap();
            let p = d.path().join("m.db");
            old_server(&p, layout);
            let m = Meta::open(&p).unwrap();
            let names = |p: &str| m.list(p).unwrap().unwrap().into_iter().map(|x| x.0).collect::<Vec<_>>();
            assert_eq!(names(""), ["Dom", "a_b_", "dom (2)"]);
            assert_eq!((names("Dom"), names("dom (2)")), (vec!["Żuk".to_string()], vec!["b".to_string()]));
            assert_eq!(m.trash("").unwrap().iter().map(|v| v.path.as_str()).collect::<Vec<_>>(), ["Dom/a"]);
            assert_eq!(m.versions("Dom/a").unwrap().iter().filter(|v| v.until.is_some()).count(), 2);
            assert_eq!(m.live_blocks().unwrap().len(), 4);

            // Dotychczasowy klient widzi ten sam identyfikator i te same rewizje.
            let (dom, last) = m.mount("Dom").unwrap();
            assert_eq!((dom.path.as_str(), dom.id, last - dom.offset), ("Dom", [1; 16], 4));
            assert_eq!(m.changes(&dom, dom.offset + 3).unwrap().0.iter().map(|c| c.rev - dom.offset).collect::<Vec<_>>(), [4]);
            let (two, last) = m.mount("dom").unwrap();
            assert_eq!((two.path.as_str(), two.id, last - two.offset), ("dom (2)", [2; 16], 1));
            let (empty, last) = m.mount("a/b:").unwrap();
            assert_eq!((empty.path.as_str(), last), ("a_b_", 0));
            // Zmiana w jednym folderze nie rusza rewizji drugiego, a nowe numery są większe od starych.
            let r = m.commit(&two, "t", &[Op { path: "dom (2)/n".into(), base: 0, content: file(5) }]).unwrap();
            assert!(r.before - two.offset == 1 && r.after > last && m.last("Dom").unwrap() - dom.offset == 4);

            // Klient sprzed 0.3 z nową nazwą dostaje folder główny, a znaną nazwę folderu rozpoznaje.
            let (new, rev) = m.mount("nowa").unwrap();
            assert_eq!((new.path.as_str(), rev, new.id), ("nowa", 0, m.mount("nowa").unwrap().0.id));
            assert_eq!(m.mount("/nowa").unwrap().0.path, "nowa");
            assert_eq!(m.last("").unwrap(), r.after + 1);
            m.commit(&Mount::default(), "t", &m.delete_ops("nowa").unwrap()).unwrap();
            assert!(m.mount("nowa").is_err(), "usunięty folder nie wraca sam");
            drop(m);

            // Kopia sprzed zmiany jest kompletna i sama daje się otworzyć.
            assert_eq!(Meta::open(&d.path().join(format!("m.db.uklad{layout}"))).unwrap().trash("").unwrap().len(), 1);
            // Starszy program nie rusza nowszych danych.
            Connection::open(&p).unwrap().pragma_update(None, "user_version", SCHEMA + 1).unwrap();
            assert!(Meta::open(&p).is_err());
        }
    }

    #[test]
    fn prune_keeps_what_it_should() {
        let d = tempfile::tempdir().unwrap();
        let m = Meta::open(&d.path().join("m.db")).unwrap();
        let all = Mount::default();
        let c = |p: &str, base, content| m.commit(&all, "t", &[Op { path: p.into(), base, content }]).unwrap();
        c("a", 0, file(1));
        c("a", 1, file(2));
        c("b", 0, file(3));
        c("b", 3, None);
        let now = chrono::Utc::now().timestamp();
        assert_eq!(m.live_blocks().unwrap().len(), 3);
        assert_eq!(m.prune(now + 50, 100, 100).unwrap(), 0);
        assert_eq!(m.prune(now + 50, 100, 10).unwrap(), 1, "tylko stara wersja a");
        assert_eq!(m.trash("").unwrap().len(), 1);
        assert_eq!(m.prune(now + 500, 100, 10).unwrap(), 1, "kosz po terminie");
        assert_eq!(m.live_blocks().unwrap(), HashSet::from([[2; 32]]), "bieżący plik zostaje zawsze");
        assert!(m.clock_is_sane(now).unwrap() && !m.clock_is_sane(now + 90 * 86400).unwrap());
    }
}
