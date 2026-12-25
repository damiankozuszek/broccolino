use super::scan::{Found, Scan};
use super::*;
use crate::chunk;
use crate::meta::within;
use crate::state::Update;
use rayon::prelude::*;
use std::collections::HashMap;
use super::transfer::{Close, Queue};

const BATCH_BYTES: u64 = 256 << 20;
const BATCH_FILES: usize = 5000;
const COMMIT_OPS: usize = 200_000;
/// Przed wysłaniem tylu danych pytamy, czy się zmieszczą. O mniejszych rozstrzyga sam commit.
const ASK_ROOM: u64 = 8 << 20;

struct Local {
    f: Found,
    fid: i64,
    chunks: Vec<ChunkRef>,
}

/// (rozmiar, czas modyfikacji) -> pliki, które zniknęły ze swoich ścieżek.
type Gone = HashMap<(u64, i64), Vec<(i64, Vec<ChunkRef>)>>;

/// Zmiany gotowe do commitu: ich bloki są już na serwerze.
#[derive(Default)]
struct Ready {
    ops: Vec<Op>,
    locals: HashMap<String, Local>,
    up: Update,
    uploaded: u64,
    /// Bloki małych plików; pojadą razem z commitem.
    inline: Vec<Packed>,
    inline_bytes: u64,
}

impl Client {
    /// Wysyła zmiany partiami i commituje co ok. 256 MB nowych danych, więc przerwana
    /// synchronizacja wznawia się od miejsca przerwania. Przeniesienia nie wysyłają
    /// danych, dlatego nawet ogromny folder trafia do jednego commitu.
    /// Zwraca true przy konflikcie.
    pub(super) fn push(&mut self, scan: Scan) -> Result<bool> {
        let mut r = Ready::default();
        let mut gone = Gone::new();
        for p in scan.deleted.into_iter().rev() {
            let e = &self.st.map[&p];
            if e.kind == Kind::File && e.fid != 0 && !self.reread {
                gone.entry((e.size, e.mtime)).or_default().push((e.fid, e.chunks.clone()));
            }
            let base = e.rev;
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
            self.prepare(batch, &gone, &mut r)?;
            if r.uploaded >= BATCH_BYTES || r.ops.len() >= COMMIT_OPS {
                conflict |= self.commit(std::mem::take(&mut r))?;
            }
        }
        conflict |= self.commit(r)?;
        Ok(conflict)
    }

    fn prepare(&mut self, batch: Vec<Found>, gone: &Gone, out: &mut Ready) -> Result<()> {
        // Katalogi i pliki przeniesione nie wymagają czytania treści.
        batch.iter().for_each(|f| {
            self.over.remove(&f.path);
            self.denied.remove(&f.path);
        });
        let (root, cloud) = (&self.root, self.cloud.as_ref());
        let quick: Vec<Result<Local, Found>> = batch.into_par_iter().map(|f| without_reading(root, gone, cloud, f)).collect();
        let (mut read, mut slow) = (Vec::new(), Vec::new());
        for q in quick {
            match q {
                Ok(l) => read.push(Ok(l)),
                Err(f) => slow.push(f),
            }
        }
        util::trace("wysyłanie: rozpoznanie przenosin");
        if slow.iter().map(|f| f.size).sum::<u64>() > ASK_ROOM {
            if let Resp::Room { room, mut shared } = self.net.call(&[], &Req::Room)? {
                let mut room = room.map(|r| r.saturating_sub(out.uploaded));
                slow.retain(|f| {
                    let zone = shared.iter_mut().find(|z| within(&f.path, &z.0));
                    if zone.as_ref().is_some_and(|z| !z.1) {
                        self.denied.insert(f.path.clone());
                        return false;
                    }
                    let Some(room) = zone.map_or(&mut room, |z| &mut z.2) else { return true };
                    let more = f.size.saturating_sub(self.st.map.get(&f.path).map_or(0, |e| e.size));
                    let fits = more <= *room;
                    if fits {
                        *room -= more;
                    } else {
                        self.over.insert(f.path.clone());
                    }
                    fits
                });
            }
        }
        if !slow.is_empty() {
            let bytes: u64 = slow.iter().map(|f| f.size).sum();
            self.stats.bytes_read += bytes;
            let read_all = |q: &Queue| slow.into_par_iter().map(|f| read_local(root, f, q)).collect::<Vec<Result<Local, String>>>();
            let (locals, sent) = if out.inline_bytes + bytes <= INLINE_TOTAL {
                // Pytanie, czy serwer już to ma, kosztowałoby więcej niż samo wysłanie.
                let q = Queue::default();
                let locals = read_all(&q);
                drop(Close(&q));
                let mut sent = 0;
                while let Some(job) = q.take() {
                    for p in job {
                        sent += p.id.len as u64;
                        out.inline.push(chunk::pack(p.id.hash, p.bytes()));
                    }
                }
                out.inline_bytes += sent;
                (locals, sent)
            } else {
                self.net.upload(bytes, read_all)?
            };
            read.extend(locals);
            self.stats.bytes_up += sent;
            out.uploaded += sent;
        }
        util::trace("wysyłanie: czytanie, hashe i transfer");
        let mut puts: Vec<Local> = Vec::new();
        for r in read {
            match r {
                Err(p) => {
                    self.retry.insert(p);
                }
                Ok(l) => match self.st.map.get(&l.f.path) {
                    // Zmienił się tylko czas modyfikacji.
                    Some(e) if e.kind == l.f.kind && e.chunks == l.chunks => {
                        out.up.entries.push((l.f.path.clone(), Some(Entry { mtime: l.f.mtime, size: l.f.size, fid: l.fid, ..e.clone() })));
                    }
                    _ => puts.push(l),
                },
            }
        }
        puts.sort_by(|a, b| a.f.path.cmp(&b.f.path)); // rodzice przed dziećmi
        for l in puts {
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
        let Ready { ops, mut locals, mut up, inline, .. } = r;
        let mut conflict = false;
        let mut refused = Vec::new();
        if !ops.is_empty() {
            let paths: Vec<(String, bool)> = ops.iter().map(|o| (o.path.clone(), o.content.is_none())).collect();
            let (before, after, results) = match self.net.call(&inline, &Req::Commit(ops))? {
                Resp::Committed { before, after, results } => (before, after, results),
                Resp::Missing => {
                    // np. plik przeniesiony tu, a dawno usunięty gdzie indziej
                    self.reread = true;
                    self.dirty.extend(paths.into_iter().map(|p| p.0));
                    return Ok(true);
                }
                _ => bail!("nieoczekiwana odpowiedź"),
            };
            util::trace("wysyłanie: commit na serwerze");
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
                        up.entries.push((path, Some(Entry { kind: l.f.kind, size: l.f.size, mtime: l.f.mtime, rev, fid: l.fid, chunks: l.chunks })));
                    }
                    OpResult::Full => {
                        self.over.insert(path);
                    }
                    // Usunięty wróci z serwera, a zmieniony zostaje tutaj i czeka.
                    OpResult::Denied if deleted => {
                        conflict = true;
                        if let Some(e) = self.st.map.get(&path) {
                            let content = Content { kind: e.kind, size: e.size, mtime: e.mtime, chunks: e.chunks.clone() };
                            up.defer.push(Change { path: path.clone(), rev: e.rev, content: Some(content) });
                            up.entries.push((path, None));
                        }
                    }
                    OpResult::Denied => {
                        self.denied.insert(path);
                    }
                    // Czekamy na odblokowanie pliku; ponawianie od razu nic nie da.
                    OpResult::Conflict if self.st.deferred.contains_key(&path) => {
                        self.retry.insert(path);
                    }
                    OpResult::Conflict => {
                        conflict = true;
                        if !deleted {
                            refused.push(path.clone());
                        }
                        self.dirty.insert(path);
                    }
                }
            }
            if before == self.st.cursor {
                up.cursor = Some(after); // same nasze zmiany, nie trzeba ich pobierać
            }
        }
        self.mark(&up.entries);
        self.st.apply(up)?;
        util::trace("wysyłanie: zapis stanu");
        if !CASE_INSENSITIVE && !refused.is_empty() {
            self.separate_twins(refused)?;
        }
        Ok(conflict)
    }

    /// Linux pozwala mieć obok siebie `Plik` i `plik`, serwer nie, bo Windows by ich nie
    /// przechował. Pierwszy zostaje, a drugi dostaje nazwę jak przy konflikcie.
    fn separate_twins(&mut self, refused: Vec<String>) -> Result<()> {
        let live: HashMap<String, &String> = self.st.map.keys().map(|p| (p.to_lowercase(), p)).collect();
        let dir = |p: &str| p.rfind('/').unwrap_or(0);
        let twins: Vec<String> = refused
            .into_iter()
            .filter(|p| live.get(&p.to_lowercase()).is_some_and(|t| *t != p && t[..dir(t)] == p[..dir(p)]))
            .collect();
        for p in twins {
            if lstat(&self.abs(&p))?.is_some() {
                self.move_aside(&p)?;
            }
        }
        Ok(())
    }
}

/// Rozpoznaje przeniesiony plik po identyfikatorze, rozmiarze i czasie modyfikacji,
/// czyli z tą samą pewnością, z jaką uznajemy plik za niezmieniony.
fn without_reading(root: &Path, gone: &Gone, cloud: Option<&Cloud>, f: Found) -> Result<Local, Found> {
    if f.kind == Kind::Dir {
        return Ok(Local { f, fid: 0, chunks: vec![] });
    }
    if let Some(c) = cloud {
        // Treści nie ma na dysku, ale plik pamięta, z czego się składa.
        let p = join(root, &f.path);
        if let Some(m) = lstat(&p).ok().flatten().filter(cloud::is_online_only) {
            return match c.known_chunks(&p, f.size) {
                Some(chunks) => Ok(Local { fid: util::path_id(&p, &m), f, chunks }),
                None => {
                    c.fill(p); // zmieniony w trakcie pobierania: najpierw brakująca reszta
                    Err(f)
                }
            };
        }
    }
    let Some(old) = gone.get(&(f.size, f.mtime)) else { return Err(f) };
    let Ok(h) = util::open_meta(&join(root, &f.path)) else { return Err(f) };
    let fid = util::file_id(&h);
    let same = h.metadata().is_ok_and(|m| m.len() == f.size && util::mtime_ns(&m) == f.mtime);
    match old.iter().find(|o| same && o.0 == fid) {
        Some(o) => Ok(Local { f, fid, chunks: o.1.clone() }),
        None => Err(f),
    }
}

/// Czyta plik raz, przekazując bloki do wysłania w miarę liczenia hashy.
fn read_local(root: &Path, f: Found, q: &Queue) -> Result<Local, String> {
    let p = join(root, &f.path);
    util::settle(f.mtime);
    let r = chunk::chunk_stream(&p, |v| q.put(v));
    // Plik zmieniony w trakcie czytania dałby treść, która nigdy nie istniała.
    match (r, std::fs::symlink_metadata(&p)) {
        (Ok(c), Ok(m)) if m.len() == f.size && c.size == f.size && util::mtime_ns(&m) == f.mtime => {
            Ok(Local { f, fid: c.fid, chunks: c.chunks })
        }
        _ => Err(f.path),
    }
}
