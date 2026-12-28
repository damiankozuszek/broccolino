//! The client's local database: what was synchronized already, and in which version.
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
    /// The modification time read from the local disk.
    pub mtime: i64,
    pub rev: u64,
    /// The identifier of the file on the local disk (0 = unknown); it lets us recognize moves.
    pub fid: i64,
    pub chunks: Vec<ChunkRef>,
}

pub struct State {
    db: Mutex<Connection>, // a mutex only so that the state can be read from many threads
    pub map: BTreeMap<String, Entry>,
    pub cursor: u64,
    /// Changes from the server that could not be applied yet (e.g. a locked file).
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
        if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? < 1 {
            db.execute_batch("BEGIN; ALTER TABLE entries ADD COLUMN fid INTEGER NOT NULL DEFAULT 0; PRAGMA user_version=1; COMMIT;")?;
        }
        let mut map = BTreeMap::new();
        let mut deferred = BTreeMap::new();
        {
            let mut q = db.prepare("SELECT path, dir, size, mtime, rev, chunks, fid FROM entries")?;
            let mut rows = q.query([])?;
            while let Some(r) = rows.next()? {
                let e = Entry {
                    kind: if r.get(1)? { Kind::Dir } else { Kind::File },
                    size: r.get(2)?,
                    mtime: r.get(3)?,
                    rev: r.get(4)?,
                    chunks: postcard::from_bytes(r.get_ref(5)?.as_blob()?)?,
                    fid: r.get(6)?,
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
            s.cursor = u64::from_le_bytes(b.try_into().ok().context("damaged client state")?);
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

    /// Saves the progress atomically: the entries together with the position in the server's journal.
    pub fn apply(&mut self, u: Update) -> Result<()> {
        let tx = self.db.get_mut().unwrap().transaction()?;
        {
            let mut put = tx.prepare_cached("INSERT OR REPLACE INTO entries(path, dir, size, mtime, rev, chunks, fid) VALUES(?,?,?,?,?,?,?)")?;
            let mut del = tx.prepare_cached("DELETE FROM entries WHERE path=?")?;
            for (p, e) in &u.entries {
                match e {
                    Some(e) => put.execute(params![
                        p, e.kind == Kind::Dir, e.size, e.mtime, e.rev, postcard::to_stdvec(&e.chunks)?, e.fid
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
