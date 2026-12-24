//! Metadane serwera: aktualny stan bibliotek, historia wersji i licznik rewizji.
use crate::proto::*;
use anyhow::{bail, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::HashSet;
use std::path::Path;
use std::sync::Mutex;

pub struct Meta(Mutex<Connection>);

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
        Ok(Meta(Mutex::new(c)))
    }

    /// Otwiera bibliotekę, tworząc ją przy pierwszym użyciu.
    pub fn library(&self, name: &str) -> Result<(i64, [u8; 16], u64)> {
        let c = self.0.lock().unwrap();
        c.execute(
            "INSERT OR IGNORE INTO libraries(name, uid, rev) VALUES(?, ?, 0)",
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
        let before: u64 = tx.query_row("SELECT rev FROM libraries WHERE id=?", [lib], |r| r.get(0))?;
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
                "INSERT INTO history(lib, rev, path, content, device, time) VALUES(?,?,?,?,?,?)",
            )?;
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
                log.execute(params![lib, rev, op.path, blob, device, now])?;
                results.push(OpResult::Accepted(rev));
            }
            tx.execute("UPDATE libraries SET rev=? WHERE id=?", params![rev, lib])?;
        }
        tx.commit()?;
        Ok(Committed { before, after: rev, results })
    }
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
        for bad in ["../x", "a\\b", "/x", "", "a//b", ".homecloud/x", ".HomeCloud"] {
            assert!(m.commit(lib, "t", &[Op { path: bad.into(), base: 0, content: dir() }]).is_err(), "{bad}");
        }
    }
}
