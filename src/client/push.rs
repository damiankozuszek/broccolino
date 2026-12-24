use super::scan::{Found, Scan};
use super::*;
use crate::chunk;
use crate::state::Update;
use rayon::prelude::*;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::Mutex;

const BATCH_BYTES: u64 = 256 << 20;
const BATCH_FILES: usize = 5000;
const COMMIT_OPS: usize = 200_000;

struct Local {
    f: Found,
    chunks: Vec<ChunkRef>,
    data: Option<Vec<u8>>,
}

/// Zmiany gotowe do commitu: ich bloki są już na serwerze.
#[derive(Default)]
struct Ready {
    ops: Vec<Op>,
    locals: HashMap<String, Local>,
    up: Update,
    uploaded: u64,
}

impl Client {
    /// Wysyła zmiany partiami i commituje co ok. 256 MB nowych danych, więc przerwana
    /// synchronizacja wznawia się od miejsca przerwania. Przeniesienia nie wysyłają
    /// danych, dlatego nawet ogromny folder trafia do jednego commitu.
    /// Zwraca true przy konflikcie.
    pub(super) fn push(&mut self, scan: Scan) -> Result<bool> {
        let mut r = Ready::default();
        for p in scan.deleted.into_iter().rev() {
            let base = self.st.map[&p].rev;
            r.ops.push(Op { path: p, base, content: None });
        }
        let mut conflict = false;
        let mut files = scan.changed.into_iter().peekable();
        while files.peek().is_some() {
            let (mut batch, mut bytes) = (Vec::new(), 0);
            while let Some(f) = files.next_if(|f| batch.is_empty() || (bytes + f.size <= BATCH_BYTES && batch.len() < BATCH_FILES)) {
                bytes += f.size;
                batch.push(f);
            }
            self.prepare(batch, &mut r)?;
            if r.uploaded >= BATCH_BYTES || r.ops.len() >= COMMIT_OPS {
                conflict |= self.commit(std::mem::take(&mut r))?;
            }
        }
        conflict |= self.commit(r)?;
        Ok(conflict)
    }

    fn prepare(&mut self, batch: Vec<Found>, out: &mut Ready) -> Result<()> {
        let read: Vec<Result<Local, String>> = batch.into_par_iter().map(|f| self.read_local(f)).collect();
        let mut locals: HashMap<String, Local> = HashMap::new();
        for r in read {
            match r {
                Err(p) => {
                    self.retry.insert(p);
                }
                Ok(l) => match self.st.map.get(&l.f.path) {
                    // Zmienił się tylko czas modyfikacji.
                    Some(e) if e.kind == l.f.kind && e.chunks == l.chunks => {
                        out.up.entries.push((l.f.path.clone(), Some(Entry { mtime: l.f.mtime, size: l.f.size, ..e.clone() })));
                    }
                    _ => {
                        locals.insert(l.f.path.clone(), l);
                    }
                },
            }
        }
        let sent = self.stats.bytes_up;
        let failed = self.upload(&locals)?;
        out.uploaded += self.stats.bytes_up - sent;
        let mut puts: Vec<Local> = locals.into_values().collect();
        puts.sort_by(|a, b| a.f.path.cmp(&b.f.path)); // rodzice przed dziećmi
        for mut l in puts {
            if l.chunks.iter().any(|c| failed.contains(&c.hash)) {
                self.retry.insert(l.f.path);
                continue;
            }
            l.data = None;
            out.ops.push(Op {
                path: l.f.path.clone(),
                base: self.st.map.get(&l.f.path).map_or(0, |e| e.rev),
                content: Some(Content { kind: l.f.kind, size: l.f.size, mtime: l.f.mtime, chunks: l.chunks.clone() }),
            });
            out.locals.insert(l.f.path.clone(), l);
        }
        Ok(())
    }

    fn commit(&mut self, r: Ready) -> Result<bool> {
        let Ready { ops, mut locals, mut up, .. } = r;
        let mut conflict = false;
        if !ops.is_empty() {
            let paths: Vec<(String, bool)> = ops.iter().map(|o| (o.path.clone(), o.content.is_none())).collect();
            let Resp::Committed { before, after, results } = self.net.call(&Req::Commit(ops))? else {
                bail!("nieoczekiwana odpowiedź")
            };
            if results.len() != paths.len() {
                bail!("niepełna odpowiedź serwera");
            }
            for ((path, deleted), r) in paths.into_iter().zip(results) {
                match r {
                    OpResult::Accepted(_) if deleted => {
                        self.stats.deleted_remote += 1;
                        up.entries.push((path, None));
                    }
                    OpResult::Accepted(rev) => {
                        let l = locals.remove(&path).unwrap();
                        self.stats.uploaded_files += (l.f.kind == Kind::File) as usize;
                        up.entries.push((path, Some(Entry { kind: l.f.kind, size: l.f.size, mtime: l.f.mtime, rev, chunks: l.chunks })));
                    }
                    // Czekamy na odblokowanie pliku; ponawianie od razu nic nie da.
                    OpResult::Conflict if self.st.deferred.contains_key(&path) => {
                        self.retry.insert(path);
                    }
                    OpResult::Conflict => {
                        conflict = true;
                        self.dirty.insert(path);
                    }
                }
            }
            if before == self.st.cursor {
                up.cursor = Some(after); // same nasze zmiany, nie trzeba ich pobierać
            }
        }
        self.st.apply(up)?;
        Ok(conflict)
    }

    fn read_local(&self, f: Found) -> Result<Local, String> {
        if f.kind == Kind::Dir {
            return Ok(Local { f, chunks: vec![], data: None });
        }
        let p = self.abs(&f.path);
        let r = chunk::chunk_file(&p);
        // Plik zmieniony w trakcie czytania dałby treść, która nigdy nie istniała.
        match (r, std::fs::symlink_metadata(&p)) {
            (Ok(c), Ok(m)) if m.len() == f.size && c.size == f.size && util::mtime_ns(&m) == f.mtime => {
                Ok(Local { f, chunks: c.chunks, data: c.data })
            }
            _ => Err(f.path),
        }
    }

    /// Wysyła brakujące bloki; zwraca te, których treść zdążyła się zmienić.
    fn upload(&mut self, locals: &HashMap<String, Local>) -> Result<HashSet<Hash>> {
        let mut seen = HashSet::new();
        let mut all: Vec<(Hash, u32, &Local, u64)> = Vec::new();
        for l in locals.values() {
            let mut off = 0;
            for c in &l.chunks {
                if seen.insert(c.hash) {
                    all.push((c.hash, c.len, l, off));
                }
                off += c.len as u64;
            }
        }
        if all.is_empty() {
            return Ok(HashSet::new());
        }
        let Resp::Have(have) = self.net.call(&Req::Have(all.iter().map(|x| x.0).collect()))? else {
            bail!("nieoczekiwana odpowiedź")
        };
        let mut it = have.into_iter();
        all.retain(|_| !it.next().unwrap_or(false));
        if all.is_empty() {
            return Ok(HashSet::new());
        }
        let list: Vec<(Hash, u32)> = all.iter().map(|x| (x.0, x.1)).collect();
        let failed = Mutex::new(HashSet::new());
        let root = &self.root;
        self.net.upload(&list, |i| {
            thread_local!(static LAST: RefCell<Option<(PathBuf, File)>> = const { RefCell::new(None) });
            let (h, len, l, off) = all[i];
            if let Some(d) = &l.data {
                return Some(d.clone());
            }
            let mut p = root.clone();
            p.extend(l.f.path.split('/'));
            let raw = LAST.with(|last| {
                let mut last = last.borrow_mut();
                if last.as_ref().is_none_or(|x| x.0 != p) {
                    *last = Some((p.clone(), File::open(&p).ok()?));
                }
                let mut b = vec![0; len as usize];
                util::pread(&last.as_ref()?.1, &mut b, off).ok()?;
                (chunk::hash(&b) == h).then_some(b)
            });
            if raw.is_none() {
                failed.lock().unwrap().insert(h);
            }
            raw
        })?;
        let failed = failed.into_inner().unwrap();
        self.stats.bytes_up += list.iter().filter(|x| !failed.contains(&x.0)).map(|x| x.1 as u64).sum::<u64>();
        Ok(failed)
    }
}
