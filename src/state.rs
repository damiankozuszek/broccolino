//! Lokalna baza klienta: co i w jakiej wersji zostało już zsynchronizowane.
use crate::proto::*;
use anyhow::{Context, Result};
use rusqlite::{params, Connection, OptionalExtension};
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;

#[derive(Clone, Debug)]
pub struct Entry {
    pub kind: Kind,
    pub size: u64,
    /// Czas modyfikacji odczytany z lokalnego dysku.
    pub mtime: i64,
    pub rev: u64,
    pub chunks: Vec<ChunkRef>,
}

pub struct State {
    db: Mutex<Connection>, // mutex tylko po to, by stan dało się czytać z wielu wątków
    pub map: BTreeMap<String, Entry>,
    pub cursor: u64,
    /// Zmiany z serwera, których nie dało się jeszcze zastosować (np. plik zablokowany).
    pub deferred: BTreeMap<String, Change>,
}

#[derive(Default)]
pub struct Update {
    pub entries: Vec<(String, Option<Entry>)>,
    pub defer: Vec<Change>,
    pub undefer: Vec<String>,
    pub cursor: Option<u64>,
}

impl State {
    pub fn open(p: &Path) -> Result<State> {
        let db = Connection::open(p)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "NORMAL")?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS kv(k TEXT PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS entries(path TEXT PRIMARY KEY, dir INTEGER NOT NULL, size INTEGER NOT NULL,
                mtime INTEGER NOT NULL, rev INTEGER NOT NULL, chunks BLOB NOT NULL) WITHOUT ROWID;
             CREATE TABLE IF NOT EXISTS deferred(path TEXT PRIMARY KEY, change BLOB NOT NULL) WITHOUT ROWID;",
        )?;
        let mut map = BTreeMap::new();
        let mut deferred = BTreeMap::new();
        {
            let mut q = db.prepare("SELECT path, dir, size, mtime, rev, chunks FROM entries")?;
            let mut rows = q.query([])?;
            while let Some(r) = rows.next()? {
                let e = Entry {
                    kind: if r.get(1)? { Kind::Dir } else { Kind::File },
                    size: r.get(2)?,
                    mtime: r.get(3)?,
                    rev: r.get(4)?,
                    chunks: postcard::from_bytes(r.get_ref(5)?.as_blob()?)?,
                };
                map.insert(r.get(0)?, e);
            }
            let mut q = db.prepare("SELECT path, change FROM deferred")?;
            let mut rows = q.query([])?;
            while let Some(r) = rows.next()? {
                deferred.insert(r.get(0)?, postcard::from_bytes(r.get_ref(1)?.as_blob()?)?);
            }
        }
        let mut s = State { db: Mutex::new(db), map, cursor: 0, deferred };
        if let Some(b) = s.get("cursor")? {
            s.cursor = u64::from_le_bytes(b.try_into().ok().context("uszkodzony stan klienta")?);
        }
        Ok(s)
    }

    pub fn get(&self, k: &str) -> Result<Option<Vec<u8>>> {
        Ok(self.db.lock().unwrap().query_row("SELECT v FROM kv WHERE k=?", [k], |r| r.get(0)).optional()?)
    }

    pub fn set(&self, k: &str, v: &[u8]) -> Result<()> {
        self.db.lock().unwrap().execute("INSERT OR REPLACE INTO kv(k, v) VALUES(?, ?)", params![k, v])?;
        Ok(())
    }

    /// Zapisuje postęp atomowo: wpisy razem z pozycją w dzienniku serwera.
    pub fn apply(&mut self, u: Update) -> Result<()> {
        let tx = self.db.get_mut().unwrap().transaction()?;
        {
            let mut put = tx.prepare_cached("INSERT OR REPLACE INTO entries VALUES(?,?,?,?,?,?)")?;
            let mut del = tx.prepare_cached("DELETE FROM entries WHERE path=?")?;
            for (p, e) in &u.entries {
                match e {
                    Some(e) => put.execute(params![
                        p, e.kind == Kind::Dir, e.size, e.mtime, e.rev, postcard::to_stdvec(&e.chunks)?
                    ])?,
                    None => del.execute([p])?,
                };
            }
            let mut un = tx.prepare_cached("DELETE FROM deferred WHERE path=?")?;
            for p in &u.undefer {
                un.execute([p])?;
            }
            let mut d = tx.prepare_cached("INSERT OR REPLACE INTO deferred VALUES(?,?)")?;
            for c in &u.defer {
                d.execute(params![c.path, postcard::to_stdvec(c)?])?;
            }
            if let Some(c) = u.cursor {
                tx.execute("INSERT OR REPLACE INTO kv(k, v) VALUES('cursor', ?)", [&c.to_le_bytes()[..]])?;
            }
        }
        tx.commit()?;
        for (p, e) in u.entries {
            match e {
                Some(e) => self.map.insert(p, e),
                None => self.map.remove(&p),
            };
        }
        for p in &u.undefer {
            self.deferred.remove(p);
        }
        for c in u.defer {
            self.deferred.insert(c.path.clone(), c);
        }
        if let Some(c) = u.cursor {
            self.cursor = c;
        }
        Ok(())
    }
}
