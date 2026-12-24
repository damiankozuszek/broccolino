//! Metadane serwera: aktualny stan bibliotek, historia wersji i licznik rewizji.
use crate::proto::*;
use anyhow::{bail, Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

pub struct Meta(Mutex<Connection>, PathBuf);

// Dlaczego wersja przestała być aktualna (kolumna `how`).
const REPLACED: i64 = 1;
const DELETED: i64 = 2;
const MOVED: i64 = 3;

/// Układ bazy, zapisany w `user_version`. Zwiększaj przy każdej zmianie tabel.
const SCHEMA: i64 = 1;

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

pub struct Committed {
    pub before: u64,
    pub after: u64,
    pub results: Vec<OpResult>,
}

const PAGE_ITEMS: usize = 5000;
const PAGE_BYTES: usize = 32 << 20;

impl Meta {
    pub fn open(p: &Path) -> Result<Meta> {
        let c = Connection::open(p)?;
        let version: i64 = c.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > SCHEMA {
            bail!("dane pochodzą z nowszej wersji serwera (układ {version}, ten program zna {SCHEMA})");
        }
        if version < SCHEMA && c.prepare("SELECT 1 FROM sqlite_master")?.exists([])? {
            backup(&c, p, version)?;
        }
        c.pragma_update(None, "journal_mode", "WAL")?;
        c.pragma_update(None, "synchronous", "FULL")?;
        c.set_prepared_statement_cache_capacity(32);
        c.execute_batch(
            "CREATE TABLE IF NOT EXISTS libraries(
                id INTEGER PRIMARY KEY, name TEXT UNIQUE NOT NULL, uid BLOB NOT NULL, rev INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS entries(
                lib INTEGER NOT NULL, path TEXT NOT NULL, rev INTEGER NOT NULL, content BLOB, fold TEXT NOT NULL,
                PRIMARY KEY(lib, path)) WITHOUT ROWID;
             CREATE UNIQUE INDEX IF NOT EXISTS entries_rev ON entries(lib, rev);
             CREATE INDEX IF NOT EXISTS entries_fold ON entries(lib, fold) WHERE content IS NOT NULL;
             CREATE TABLE IF NOT EXISTS history(
                lib INTEGER NOT NULL, rev INTEGER NOT NULL, path TEXT NOT NULL, content BLOB,
                device TEXT NOT NULL, time INTEGER NOT NULL, PRIMARY KEY(lib, rev)) WITHOUT ROWID;
             CREATE INDEX IF NOT EXISTS history_path ON history(lib, path);",
        )?;
        if version < 1 {
            // until: kiedy wersja przestała być aktualna, how: dlaczego, src: rewizja sprzed zmiany nazwy
            c.execute_batch(
                "BEGIN;
                 ALTER TABLE history ADD COLUMN until INTEGER;
                 ALTER TABLE history ADD COLUMN how INTEGER NOT NULL DEFAULT 0;
                 ALTER TABLE history ADD COLUMN src INTEGER NOT NULL DEFAULT 0;
                 UPDATE history AS h SET (until, how) = (
                    SELECT n.time, CASE WHEN n.content IS NULL THEN 2 ELSE 1 END FROM history n
                    WHERE n.lib=h.lib AND n.path=h.path AND n.rev>h.rev ORDER BY n.rev LIMIT 1)
                 WHERE content IS NOT NULL AND EXISTS(
                    SELECT 1 FROM history n WHERE n.lib=h.lib AND n.path=h.path AND n.rev>h.rev);
                 CREATE INDEX history_trash ON history(lib, path) WHERE how=2;
                 CREATE TABLE kv(k TEXT PRIMARY KEY, v INTEGER NOT NULL) WITHOUT ROWID;
                 PRAGMA user_version=1;
                 COMMIT;",
            )?;
        }
        Ok(Meta(Mutex::new(c), p.into()))
    }

    /// Otwiera bibliotekę, tworząc ją przy pierwszym użyciu.
    pub fn library(&self, name: &str) -> Result<(i64, [u8; 16], u64)> {
        let c = self.0.lock().unwrap();
        // Numer usuniętej biblioteki nie może wrócić: otwarte połączenie trafiłoby do cudzych plików.
        c.execute(
            "INSERT OR IGNORE INTO libraries(id, name, uid, rev) VALUES(
                MAX((SELECT COALESCE(MAX(id), 0) FROM libraries), (SELECT COALESCE(MAX(v), 0) FROM kv WHERE k='last_lib')) + 1, ?, ?, 0)",
            params![name, crate::util::random::<16>()],
        )?;
        Ok(c.query_row("SELECT id, uid, rev FROM libraries WHERE name=?", [name], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?))
        })?)
    }

    pub fn changes(&self, lib: i64, since: u64) -> Result<(Vec<Change>, bool)> {
        let c = self.0.lock().unwrap();
        let mut q = c.prepare_cached("SELECT path, rev, content FROM entries WHERE lib=? AND rev>? ORDER BY rev")?;
        let mut rows = q.query(params![lib, since])?;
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

    /// Czy po rewizji `since` cokolwiek zmieniło inne urządzenie?
    pub fn foreign(&self, lib: i64, since: u64, device: &str) -> Result<bool> {
        let c = self.0.lock().unwrap();
        let mut q = c.prepare_cached("SELECT 1 FROM history WHERE lib=? AND rev>? AND device<>? LIMIT 1")?;
        Ok(q.exists(params![lib, since, device])?)
    }

    /// Stosuje zmiany w jednej transakcji. Każda jest przyjmowana tylko wtedy,
    /// gdy klient znał aktualną wersję ścieżki; inaczej wraca `Conflict`.
    ///
    /// Niezmienniki drzewa: każdy wpis leży w istniejącym katalogu, a dwie
    /// ścieżki nigdy nie różnią się samą wielkością liter (Windows, macOS).
    pub fn commit(&self, lib: i64, device: &str, ops: &[Op]) -> Result<Committed> {
        for op in ops {
            if !valid_path(&op.path) {
                bail!("niedozwolona ścieżka: {:?}", op.path);
            }
        }
        let mut c = self.0.lock().unwrap();
        let tx = c.transaction()?;
        let before: Option<u64> = tx.query_row("SELECT rev FROM libraries WHERE id=?", [lib], |r| r.get(0)).optional()?;
        let before = before.context("ta biblioteka została usunięta z serwera")?;
        let now = chrono::Utc::now().timestamp();
        let mut rev = before;
        let mut results = Vec::with_capacity(ops.len());
        {
            let mut get = tx.prepare_cached("SELECT rev, content FROM entries WHERE lib=? AND path=?")?;
            let mut kids = tx.prepare_cached(
                "SELECT 1 FROM entries WHERE lib=? AND path>? AND path<? AND content IS NOT NULL LIMIT 1",
            )?;
            let mut twin = tx.prepare_cached(
                // bez INDEXED BY planista przegląda całą bibliotekę
                "SELECT 1 FROM entries INDEXED BY entries_fold WHERE lib=? AND fold=? AND path<>? AND content IS NOT NULL LIMIT 1",
            )?;
            let mut put = tx.prepare_cached("INSERT OR REPLACE INTO entries(lib, path, rev, content, fold) VALUES(?,?,?,?,?)")?;
            let mut log = tx.prepare_cached(
                "INSERT INTO history(lib, rev, path, content, device, time, src) VALUES(?,?,?,?,?,?,?)",
            )?;
            let mut retire = tx.prepare_cached("UPDATE history SET until=?, how=? WHERE lib=? AND rev=?")?;
            // Usunięte w tym commicie: ta sama treść dodana gdzie indziej to zmiana nazwy.
            let mut removed: HashMap<Vec<ChunkRef>, Vec<u64>> = HashMap::new();
            let mut current = |path: &str| -> Result<Option<(u64, Option<Content>)>> {
                let row: Option<(u64, Option<Vec<u8>>)> =
                    get.query_row(params![lib, path], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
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
                let mut ok = cur.is_none() || cur_rev == op.base;
                let is_dir = matches!(&op.content, Some(c) if c.kind == Kind::Dir);
                if ok && !is_dir {
                    // plik (lub usunięcie) nie może zastąpić niepustego katalogu
                    ok = !kids.exists(params![lib, format!("{}/", op.path), format!("{}0", op.path)])?;
                }
                if ok && op.content.is_some() {
                    ok = !twin.exists(params![lib, op.path.to_lowercase(), op.path])?;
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
                if !is_dir {
                    dirs.remove(op.path.as_str());
                }
                rev += 1;
                let blob = op.content.as_ref().map(postcard::to_stdvec).transpose()?;
                put.execute(params![lib, op.path, rev, blob, op.path.to_lowercase()])?;
                let mut src = 0;
                if let Some(old) = cur {
                    // Plik, w którego miejscu powstał folder, jest usunięty, a nie zmieniony.
                    let gone = op.content.is_none() || (is_dir && old.kind == Kind::File);
                    let how = if gone { DELETED } else { REPLACED };
                    retire.execute(params![now, how, lib, cur_rev])?;
                    if how == DELETED && old.kind == Kind::File {
                        removed.entry(old.chunks).or_default().push(cur_rev);
                    }
                } else if let Some(from) = op.content.as_ref().filter(|c| c.kind == Kind::File).and_then(|c| removed.get_mut(&c.chunks)?.pop()) {
                    src = from;
                    retire.execute(params![now, MOVED, lib, from])?;
                }
                log.execute(params![lib, rev, op.path, blob, device, now, src])?;
                results.push(OpResult::Accepted(rev));
            }
            tx.execute("UPDATE libraries SET rev=? WHERE id=?", params![rev, lib])?;
        }
        tx.commit()?;
        Ok(Committed { before, after: rev, results })
    }

    /// Wersje pliku od najnowszej, wraz z tymi sprzed zmian nazwy.
    pub fn versions(&self, lib: i64, path: &str) -> Result<Vec<Version>> {
        let c = self.0.lock().unwrap();
        // bez INDEXED BY planista przegląda całą historię biblioteki
        let mut q = c.prepare_cached(&format!("{VERSION} INDEXED BY history_path WHERE lib=? AND path=? AND rev<=? AND {IS_FILE}"))?;
        let mut origin = c.prepare_cached("SELECT path FROM history WHERE lib=? AND rev=?")?;
        let (mut out, mut seen) = (Vec::new(), HashSet::new());
        let mut todo = vec![(path.to_string(), i64::MAX as u64)];
        while let Some((p, max)) = todo.pop() {
            let rows: Vec<(Version, u64)> = collect(q.query(params![lib, p, max])?)?;
            for (v, src) in rows {
                if seen.insert(v.rev) {
                    if src > 0 {
                        let from: Option<String> = origin.query_row(params![lib, src], |r| r.get(0)).optional()?;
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
    /// miejscu jest teraz folder, też jest w koszu.
    pub fn trash(&self, lib: i64) -> Result<Vec<Version>> {
        let c = self.0.lock().unwrap();
        let mut q = c.prepare_cached(&format!(
            "{VERSION} h INDEXED BY history_trash WHERE lib=?1 AND how=2 AND {IS_FILE} AND NOT EXISTS(
                SELECT 1 FROM entries WHERE lib=?1 AND path=h.path AND {IS_FILE})
             AND rev=(SELECT MAX(rev) FROM history INDEXED BY history_trash WHERE lib=?1 AND path=h.path AND how=2 AND {IS_FILE})
             ORDER BY path"
        ))?;
        let rows: Vec<(Version, u64)> = collect(q.query([lib])?)?;
        Ok(rows.into_iter().map(|r| r.0).collect())
    }

    /// Układa zmiany przywracające wersję `rev` albo zawartość kosza pod `path`.
    /// Brakujące katalogi nadrzędne są odtwarzane.
    pub fn restore_ops(&self, lib: i64, path: &str, rev: Option<u64>) -> Result<Vec<Op>> {
        let from: Vec<(String, u64)> = match rev {
            // Numer musi należeć do historii tego pliku, inaczej pomyłka wstawiłaby tu obcą treść.
            Some(rev) => {
                if !self.versions(lib, path)?.iter().any(|v| v.rev == rev) {
                    bail!("ten plik nie ma wersji {rev}");
                }
                vec![(path.to_string(), rev)]
            }
            None => {
                let inside = format!("{path}/");
                let hit = |v: &Version| v.path == path || v.path.starts_with(&inside);
                self.trash(lib)?.into_iter().filter(hit).map(|v| (v.path, v.rev)).collect()
            }
        };
        let c = self.0.lock().unwrap();
        let mut content = c.prepare_cached("SELECT content FROM history WHERE lib=? AND rev=? AND content IS NOT NULL")?;
        let mut entry = c.prepare_cached("SELECT rev, content FROM entries WHERE lib=? AND path=?")?;
        let mut ops: Vec<Op> = Vec::new();
        let mut dirs = BTreeSet::new();
        for (p, rev) in from {
            let blob: Option<Vec<u8>> = content.query_row(params![lib, rev], |r| r.get(0)).optional()?;
            let ct: Content = postcard::from_bytes(&blob.with_context(|| format!("nie ma już wersji {rev}"))?)?;
            dirs.extend(p.match_indices('/').map(|(i, _)| p[..i].to_string()));
            ops.push(Op { path: p, base: 0, content: Some(ct) });
        }
        // Jeśli w koszu jest i dawny plik, i nowszy folder o tej nazwie, wraca folder.
        ops.retain(|o| !dirs.contains(&o.path));
        ops.extend(dirs.into_iter().map(|path| Op { path, base: 0, content: Some(Content { kind: Kind::Dir, size: 0, mtime: 0, chunks: vec![] }) }));
        let mut out = Vec::new();
        for mut op in ops {
            let cur: Option<(u64, Option<Vec<u8>>)> =
                entry.query_row(params![lib, op.path], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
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
    pub fn resolve(&self, lib: i64, path: &str) -> Result<String> {
        let c = self.0.lock().unwrap();
        if c.prepare_cached("SELECT 1 FROM entries WHERE lib=? AND path=?")?.exists(params![lib, path])? {
            return Ok(path.into());
        }
        let found = c
            .query_row("SELECT path FROM entries WHERE lib=? AND fold=? ORDER BY rev DESC LIMIT 1", params![lib, path.to_lowercase()], |r| r.get(0))
            .optional()?;
        Ok(found.unwrap_or_else(|| path.into()))
    }

    /// Trwale zapomina całą historię plików, które są w koszu, także sprzed zmian nazwy.
    pub fn empty_trash(&self, lib: i64) -> Result<u64> {
        let paths: Vec<String> = self.trash(lib)?.into_iter().map(|v| v.path).collect();
        let mut c = self.0.lock().unwrap();
        let tx = c.transaction()?;
        {
            // bez INDEXED BY każdy plik to przegląd całej historii: przy 10 000 plików serwer stał ponad minutę
            let del = format!("DELETE FROM history INDEXED BY history_path WHERE lib=?1 AND path=?2 AND {IS_FILE}");
            let mut here = tx.prepare_cached(&format!(
                // Warunek powtórzony: ktoś mógł właśnie coś przywrócić.
                "{del} AND NOT EXISTS(SELECT 1 FROM entries WHERE lib=?1 AND path=?2 AND {IS_FILE}) RETURNING src"
            ))?;
            // Pod dawną nazwą może już być inny plik; jego wersje są nowsze niż `src`.
            let mut earlier = tx.prepare_cached(&format!("{del} AND rev<=?3 AND until IS NOT NULL RETURNING src"))?;
            let mut origin = tx.prepare_cached("SELECT path FROM history WHERE lib=? AND rev=?")?;
            for p in &paths {
                let mut srcs: Vec<u64> = here.query_map(params![lib, p], |r| r.get(0))?.collect::<Result<_, _>>()?;
                while let Some(src) = srcs.pop() {
                    if src == 0 {
                        continue;
                    }
                    let from: Option<String> = origin.query_row(params![lib, src], |r| r.get(0)).optional()?;
                    if let Some(from) = from {
                        for x in earlier.query_map(params![lib, from, src], |r| r.get(0))? {
                            srcs.push(x?);
                        }
                    }
                }
            }
        }
        tx.commit()?;
        Ok(paths.len() as u64)
    }

    /// Numer, nazwa i rewizja każdej biblioteki.
    pub fn libraries(&self) -> Result<Vec<(i64, String, u64)>> {
        let c = self.0.lock().unwrap();
        let mut q = c.prepare_cached("SELECT id, name, rev FROM libraries ORDER BY name")?;
        let rows = q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Usuwa bibliotekę razem z historią. Nazwa musi się zgadzać, żeby pomyłka w numerze nic nie skasowała.
    pub fn delete_library(&self, lib: i64, name: &str) -> Result<()> {
        let mut c = self.0.lock().unwrap();
        let tx = c.transaction()?;
        if tx.execute("DELETE FROM libraries WHERE id=? AND name=?", params![lib, name])? == 0 {
            bail!("nazwa biblioteki się nie zgadza");
        }
        tx.execute("DELETE FROM entries WHERE lib=?", [lib])?;
        tx.execute("DELETE FROM history WHERE lib=?", [lib])?;
        tx.execute("INSERT INTO kv VALUES('last_lib', ?1) ON CONFLICT(k) DO UPDATE SET v=MAX(v, ?1)", [lib])?;
        Ok(tx.commit()?)
    }

    /// Liczba i rozmiar bieżących plików. Czyta osobnym połączeniem, bo przegląda całą bibliotekę.
    pub fn totals(&self, lib: i64) -> Result<(u64, u64)> {
        let c = Connection::open(&self.1)?;
        let mut q = c.prepare(&format!("SELECT content FROM entries WHERE lib=? AND {IS_FILE}"))?;
        let mut rows = q.query([lib])?;
        let (mut files, mut bytes) = (0, 0);
        while let Some(r) = rows.next()? {
            files += 1;
            bytes += postcard::from_bytes::<Content>(r.get_ref(0)?.as_blob()?)?.size;
        }
        Ok((files, bytes))
    }

    /// Bezpośrednia zawartość folderu (pusta ścieżka to cała biblioteka), bez przeglądania
    /// podfolderów. `None`: nie ma takiego folderu.
    pub fn list(&self, lib: i64, dir: &str) -> Result<Option<Vec<(String, Content)>>> {
        if !dir.is_empty() && !self.content(lib, dir, None)?.is_some_and(|c| c.kind == Kind::Dir) {
            return Ok(None);
        }
        let c = self.0.lock().unwrap();
        let mut q = c.prepare_cached("SELECT path, content FROM entries WHERE lib=? AND path>=? AND content IS NOT NULL ORDER BY path LIMIT 1")?;
        let inside = if dir.is_empty() { String::new() } else { format!("{dir}/") };
        let (mut out, mut from) = (Vec::new(), inside.clone());
        loop {
            let row: Option<(String, Vec<u8>)> = q.query_row(params![lib, from], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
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

    /// Bieżąca treść ścieżki albo jej wersja z historii.
    pub fn content(&self, lib: i64, path: &str, rev: Option<u64>) -> Result<Option<Content>> {
        if let Some(rev) = rev {
            if !self.versions(lib, path)?.iter().any(|v| v.rev == rev) {
                return Ok(None);
            }
        }
        let c = self.0.lock().unwrap();
        let blob: Option<Option<Vec<u8>>> = match rev {
            None => c.prepare_cached("SELECT content FROM entries WHERE lib=? AND path=?")?.query_row(params![lib, path], |r| r.get(0)).optional()?,
            Some(rev) => c.prepare_cached("SELECT content FROM history WHERE lib=? AND rev=?")?.query_row(params![lib, rev], |r| r.get(0)).optional()?,
        };
        Ok(blob.flatten().map(|b| postcard::from_bytes(&b)).transpose()?)
    }

    /// Ostatnie zmiany plików od najnowszej.
    pub fn recent(&self, lib: i64, n: usize) -> Result<Vec<Recent>> {
        let c = self.0.lock().unwrap();
        let mut q = c.prepare_cached(&format!(
            "SELECT h.path, h.time, h.device, h.content, (SELECT path FROM history WHERE lib=h.lib AND rev=h.src)
             FROM history h WHERE lib=?1 AND (content IS NULL OR {IS_FILE}) ORDER BY rev DESC LIMIT ?2"
        ))?;
        // Usunięcie, które jest połową zmiany nazwy, tylko by myliło.
        let mut moved = c.prepare_cached("SELECT 1 FROM history INDEXED BY history_path WHERE lib=? AND path=? AND how=3 AND until=?")?;
        let mut rows = q.query(params![lib, n as i64 * 2])?;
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
            if x.size.is_none() && moved.exists(params![lib, x.path, x.time])? {
                continue;
            }
            out.push(x);
            if out.len() == n {
                break;
            }
        }
        Ok(out)
    }

    /// Zapomina wersje, których czas przechowywania minął. Zwraca ich liczbę.
    pub fn prune(&self, now: i64, keep_deleted: u64, keep_versions: u64) -> Result<usize> {
        let (d, v) = (now - keep_deleted as i64, now - keep_versions as i64);
        let c = self.0.lock().unwrap();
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
        let c = Connection::open(&self.1)?;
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
        let c = self.0.lock().unwrap();
        let last: Option<i64> = c.query_row("SELECT v FROM kv WHERE k='clean'", [], |r| r.get(0)).optional()?;
        c.execute("INSERT OR REPLACE INTO kv VALUES('clean', ?)", [now])?;
        Ok(last.is_none_or(|l| (0..=7 * 86400).contains(&(now - l))))
    }
}

/// Zapisany wpis jest plikiem: `Content` zaczyna się od `kind`. NULL (usunięcie) też nie spełnia warunku.
const IS_FILE: &str = "substr(content, 1, 1)=x'00'";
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
        let (lib, ..) = m.library("x").unwrap();
        let c = |p: &str, base, content| m.commit(lib, "t", &[Op { path: p.into(), base, content }]).unwrap().results[0];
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
        let (items, more) = m.changes(lib, 4).unwrap();
        assert_eq!((items.len(), more), (2, false));
        for bad in ["../x", "a\\b", "/x", "", "a//b", ".broccolino/x", ".Broccolino"] {
            assert!(m.commit(lib, "t", &[Op { path: bad.into(), base: 0, content: dir() }]).is_err(), "{bad}");
        }
    }

    #[test]
    fn file_replaced_by_folder_is_in_trash() {
        let d = tempfile::tempdir().unwrap();
        let m = Meta::open(&d.path().join("m.db")).unwrap();
        let (lib, ..) = m.library("x").unwrap();
        let c = |p: &str, base, content| m.commit(lib, "t", &[Op { path: p.into(), base, content }]).unwrap().results[0];
        let trash = || m.trash(lib).unwrap().into_iter().map(|v| (v.path, v.rev)).collect::<Vec<_>>();
        let ops = |p: &str| m.restore_ops(lib, p, None).unwrap().into_iter().map(|o| (o.path, o.content.unwrap().kind)).collect::<Vec<_>>();
        c("a", 0, file(1));
        c("a", 1, dir());
        c("a/w", 0, file(2));
        assert_eq!(trash(), [("a".into(), 1)], "folder istnieje");
        assert_eq!(m.versions(lib, "a").unwrap().len(), 1, "folder nie jest wersją pliku");
        assert!(m.restore_ops(lib, "a", Some(2)).is_err());
        c("a/w", 3, None);
        c("a", 2, None);
        assert_eq!(trash(), [("a".into(), 1), ("a/w".into(), 3)], "folder usunięty");
        assert_eq!(ops("a"), [("a".into(), Kind::Dir), ("a/w".into(), Kind::File)], "najpierw wraca folder");
        // Opróżnienie przy istniejącym folderze: znika dawny plik, folder zostaje.
        c("a", 0, dir());
        assert_eq!(m.empty_trash(lib).unwrap(), 2);
        assert!(trash().is_empty() && m.versions(lib, "a").unwrap().is_empty());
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
        let (lib, ..) = m.library("x").unwrap();
        let op = |p: &str, base, content| Op { path: p.into(), base, content };
        let c = |ops: &[Op]| assert!(m.commit(lib, "t", ops).unwrap().results.iter().all(|r| *r != Conflict));
        c(&[op("a", 0, file(1))]); // 1
        c(&[op("a", 1, file(2))]); // 2
        c(&[op("a", 2, None), op("b", 0, file(2))]); // 3, 4
        c(&[op("b", 4, None), op("c", 0, file(2))]); // 5, 6
        c(&[op("a", 0, file(9))]); // 7: inny plik pod dawną nazwą
        c(&[op("a", 7, file(8))]); // 8
        c(&[op("z", 0, file(5))]); // 9
        c(&[op("z", 9, None), op("y", 0, file(5))]); // 10, 11: przeniesiony, ale wciąż istnieje
        assert_eq!(m.versions(lib, "c").unwrap().iter().map(|v| v.rev).collect::<Vec<_>>(), [6, 4, 2, 1]);
        let r = m.recent(lib, 2).unwrap();
        assert_eq!((r[0].path.as_str(), r[0].from.as_deref(), r[1].path.as_str()), ("y", Some("z"), "z"));
        c(&[op("c", 6, None)]); // 12
        assert_eq!(m.empty_trash(lib).unwrap(), 1);
        assert_eq!(m.live_blocks().unwrap(), HashSet::from([[9; 32], [8; 32], [5; 32]]));
        assert_eq!(m.versions(lib, "a").unwrap().iter().map(|v| v.rev).collect::<Vec<_>>(), [8, 7]);
        assert_eq!(m.versions(lib, "y").unwrap().len(), 2);
    }

    #[test]
    fn listing_and_deleting_libraries() {
        let d = tempfile::tempdir().unwrap();
        let m = Meta::open(&d.path().join("m.db")).unwrap();
        let (one, ..) = m.library("jeden").unwrap();
        let (two, uid, _) = m.library("dwa").unwrap();
        let c = |lib, p: &str, base, content| m.commit(lib, "t", &[Op { path: p.into(), base, content }]);
        // Nazwy sortujące się między "d" a "d/x" nie mogą ukryć ani powtórzyć folderu.
        for (p, x) in [("d", dir()), ("d-1", file(1)), ("d.txt", file(1)), ("d0", file(1)), ("ż", dir())] {
            c(two, p, 0, x).unwrap();
        }
        for i in 0..50 {
            c(two, &format!("d/{i:02}"), 0, file(2)).unwrap();
        }
        c(two, "d/sub", 0, dir()).unwrap();
        c(two, "d/sub/x", 0, file(3)).unwrap();
        c(one, "a", 0, file(4)).unwrap();
        let names = |p: &str| m.list(two, p).unwrap().map(|v| v.into_iter().map(|x| x.0).collect::<Vec<_>>());
        assert_eq!(names("").unwrap(), ["d", "d-1", "d.txt", "d0", "ż"]);
        assert_eq!(names("d").unwrap().len(), 51);
        assert_eq!(names("d/sub").unwrap(), ["x"]);
        assert_eq!(names("ż").unwrap().len(), 0);
        assert!(names("d.txt").is_none() && names("brak").is_none());
        assert_eq!(m.totals(two).unwrap(), (54, 54));

        assert!(m.delete_library(two, "jeden").is_err());
        m.delete_library(two, "dwa").unwrap();
        assert_eq!(m.live_blocks().unwrap(), HashSet::from([[4; 32]]));
        assert!(c(two, "n", 0, file(1)).is_err(), "otwarte połączenie nie wskrzesza biblioteki");
        let (again, new_uid, rev) = m.library("dwa").unwrap();
        assert!(again > two && new_uid != uid && rev == 0);
        assert_eq!(m.libraries().unwrap().len(), 2);
    }

    #[test]
    fn big_trash_is_emptied_quickly() {
        let d = tempfile::tempdir().unwrap();
        let m = Meta::open(&d.path().join("m.db")).unwrap();
        let (lib, ..) = m.library("x").unwrap();
        let n = 20_000;
        let ops = |del: bool| -> Vec<Op> {
            (0..n).map(|i| Op { path: format!("{i}"), base: if del { i + 1 } else { 0 }, content: if del { None } else { file(i as u8) } }).collect()
        };
        m.commit(lib, "t", &ops(false)).unwrap();
        m.commit(lib, "t", &ops(true)).unwrap();
        let t = std::time::Instant::now();
        assert_eq!(m.empty_trash(lib).unwrap(), n);
        assert!(t.elapsed().as_secs() < 10, "{:?}", t.elapsed());
        assert!(m.trash(lib).unwrap().is_empty());
    }

    #[test]
    fn migrates_old_history() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("m.db");
        let m = Meta::open(&p).unwrap();
        let (lib, ..) = m.library("x").unwrap();
        let c = |p: &str, base, content| m.commit(lib, "t", &[Op { path: p.into(), base, content }]).unwrap();
        c("a", 0, file(1));
        c("a", 1, file(2));
        c("a", 2, None);
        c("b", 0, file(3));
        // Cofnij bazę do układu sprzed kosza.
        m.0.lock().unwrap().execute_batch(
            "DROP INDEX history_trash; DROP TABLE kv; ALTER TABLE history DROP COLUMN until;
             ALTER TABLE history DROP COLUMN how; ALTER TABLE history DROP COLUMN src; PRAGMA user_version=0;",
        ).unwrap();
        let m = Meta::open(&p).unwrap();
        let t = m.trash(lib).unwrap();
        assert_eq!((t.len(), t[0].rev), (1, 2));
        let until: Vec<bool> = m.versions(lib, "a").unwrap().iter().map(|v| v.until.is_some()).collect();
        assert_eq!(until, [true, true]);
        assert!(m.versions(lib, "b").unwrap()[0].until.is_none());
        drop(m);
        // Kopia sprzed zmiany jest kompletna i sama daje się otworzyć.
        let copy = d.path().join("m.db.uklad0");
        assert_eq!(Meta::open(&copy).unwrap().trash(lib).unwrap().len(), 1);
        // Starszy program nie rusza nowszych danych.
        Connection::open(&p).unwrap().pragma_update(None, "user_version", SCHEMA + 1).unwrap();
        assert!(Meta::open(&p).is_err());
    }

    #[test]
    fn prune_keeps_what_it_should() {
        let d = tempfile::tempdir().unwrap();
        let m = Meta::open(&d.path().join("m.db")).unwrap();
        let (lib, ..) = m.library("x").unwrap();
        let c = |p: &str, base, content| m.commit(lib, "t", &[Op { path: p.into(), base, content }]).unwrap();
        c("a", 0, file(1));
        c("a", 1, file(2));
        c("b", 0, file(3));
        c("b", 3, None);
        let now = chrono::Utc::now().timestamp();
        assert_eq!(m.live_blocks().unwrap().len(), 3);
        assert_eq!(m.prune(now + 50, 100, 100).unwrap(), 0);
        assert_eq!(m.prune(now + 50, 100, 10).unwrap(), 1, "tylko stara wersja a");
        assert_eq!(m.trash(lib).unwrap().len(), 1);
        assert_eq!(m.prune(now + 500, 100, 10).unwrap(), 1, "kosz po terminie");
        assert_eq!(m.live_blocks().unwrap(), HashSet::from([[2; 32]]), "bieżący plik zostaje zawsze");
        assert!(m.clock_is_sane(now).unwrap() && !m.clock_is_sane(now + 90 * 86400).unwrap());
    }
}
