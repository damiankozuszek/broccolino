//! The chunk store: append-only `.pack` files instead of a separate file for every chunk.
//!
//! A record: hash[32] zstd[1] raw_len[4] stored_len[4] data. A full pack gets an `.idx` index; the last one is
//! scanned and verified at the start.
use crate::chunk;
use crate::proto::{Hash, Packed};
use crate::util::{pread, pwrite};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Instant;

const HEAD: usize = 41;
pub const PACK_SIZE: u64 = 1 << 30;

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Loc {
    pack: u32,
    off: u64, // start of the data
    len: u32,
    raw_len: u32,
    zstd: bool,
}

struct Active {
    id: u32,
    file: Arc<File>,
    end: u64,
    dirty: bool,
    entries: Vec<(Hash, Loc)>,
}

pub struct Store {
    dir: PathBuf,
    pack_size: u64,
    index: RwLock<HashMap<Hash, Loc>>,
    files: RwLock<HashMap<u32, Arc<File>>>,
    active: Mutex<Active>,
    sync: Mutex<()>,
    /// When somebody last sent the chunk, asked about it or confirmed it.
    pins: Mutex<HashMap<Hash, Instant>>,
}

fn pack_path(dir: &Path, id: u32) -> PathBuf {
    dir.join(format!("{id:08}.pack"))
}

fn open(p: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(true).create(true).truncate(false).open(p)
}

/// Reads the records. Also returns the end of the valid data.
fn scan(f: &File, id: u32, verify: bool) -> Result<(Vec<(Hash, Loc)>, u64)> {
    let size = f.metadata()?.len();
    let (mut out, mut pos) = (Vec::new(), 0u64);
    while pos + HEAD as u64 <= size {
        let mut h = [0; HEAD];
        pread(f, &mut h, pos)?;
        let hash: Hash = h[..32].try_into().unwrap();
        let raw_len = u32::from_le_bytes(h[33..37].try_into().unwrap());
        let len = u32::from_le_bytes(h[37..].try_into().unwrap());
        let off = pos + HEAD as u64;
        if hash == [0; 32] || h[32] > 1 || raw_len as usize > chunk::MAX || len > raw_len || off + len as u64 > size {
            break;
        }
        let loc = Loc { pack: id, off, len, raw_len, zstd: h[32] == 1 };
        let ok = !verify || {
            let mut data = vec![0; len as usize];
            pread(f, &mut data, off)?;
            chunk::unpack(Packed { hash, zstd: loc.zstd, raw_len, data }).is_ok()
        };
        if ok {
            out.push((hash, loc));
        }
        pos = off + len as u64;
    }
    Ok((out, pos))
}

fn write_idx(dir: &Path, id: u32, e: &[(Hash, Loc)]) -> Result<()> {
    let body = postcard::to_stdvec(e)?;
    let mut b = chunk::hash(&body).to_vec();
    b.extend(body);
    let tmp = dir.join(format!("{id:08}.idx.tmp"));
    std::fs::write(&tmp, b)?;
    OpenOptions::new().write(true).open(&tmp)?.sync_all()?;
    Ok(std::fs::rename(tmp, dir.join(format!("{id:08}.idx")))?)
}

fn read_idx(dir: &Path, id: u32) -> Option<Vec<(Hash, Loc)>> {
    let b = std::fs::read(dir.join(format!("{id:08}.idx"))).ok()?;
    let (h, body) = b.split_at_checked(32)?;
    if chunk::hash(body) != h {
        return None;
    }
    postcard::from_bytes(body).ok()
}

impl Store {
    pub fn open_sized(dir: &Path, pack_size: u64) -> Result<Store> {
        std::fs::create_dir_all(dir)?;
        let mut ids = Vec::new();
        for e in std::fs::read_dir(dir)? {
            let name = e?.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".pack") {
                ids.push(id.parse::<u32>().with_context(|| format!("foreign file in the store: {name}"))?);
            }
        }
        ids.sort();
        let (mut index, mut files, mut active) = (HashMap::new(), HashMap::new(), None);
        for (i, &id) in ids.iter().enumerate() {
            let f = Arc::new(open(&pack_path(dir, id))?);
            files.insert(id, f.clone());
            if let Some(e) = read_idx(dir, id) {
                index.extend(e);
                continue;
            }
            let (e, end) = scan(&f, id, true)?;
            index.extend(e.iter().copied());
            if i + 1 == ids.len() && end == f.metadata()?.len() && end < pack_size {
                active = Some(Active { id, file: f, end, dirty: true, entries: e });
            } else {
                // A torn tail after a crash: we cut nothing off and go on writing to a new pack.
                f.sync_all()?;
                write_idx(dir, id, &e)?;
            }
        }
        let active = match active {
            Some(a) => a,
            None => {
                let id = ids.last().map_or(1, |i| i + 1);
                let f = Arc::new(open(&pack_path(dir, id))?);
                files.insert(id, f.clone());
                Active { id, file: f, end: 0, dirty: true, entries: vec![] }
            }
        };
        Ok(Store {
            dir: dir.into(),
            pack_size,
            index: RwLock::new(index),
            files: RwLock::new(files),
            active: Mutex::new(active),
            sync: Mutex::new(()),
            pins: Mutex::default(),
        })
    }

    pub fn has(&self, h: &Hash) -> bool {
        self.index.read().unwrap().contains_key(h)
    }

    pub fn raw_len(&self, h: &Hash) -> Option<u32> {
        self.index.read().unwrap().get(h).map(|l| l.raw_len)
    }

    /// Records the use of chunks: the cleanup will leave them alone for some time even if nothing points to them
    /// yet. Call it before checking `has`.
    pub fn touch<'a>(&self, hashes: impl IntoIterator<Item = &'a Hash>) {
        let now = Instant::now();
        self.pins.lock().unwrap().extend(hashes.into_iter().map(|h| (*h, now)));
    }

    /// Saves a verified chunk. Only `sync` makes it durable.
    pub fn put(&self, p: &Packed) -> Result<()> {
        self.touch([&p.hash]);
        if self.has(&p.hash) {
            return Ok(());
        }
        let mut a = self.active.lock().unwrap();
        if self.has(&p.hash) {
            return Ok(());
        }
        self.append(&mut a, p)
    }

    fn append(&self, a: &mut Active, p: &Packed) -> Result<()> {
        let mut rec = Vec::with_capacity(HEAD + p.data.len());
        rec.extend(p.hash);
        rec.push(p.zstd as u8);
        rec.extend(p.raw_len.to_le_bytes());
        rec.extend((p.data.len() as u32).to_le_bytes());
        rec.extend(&p.data);
        if a.end > 0 && a.end + rec.len() as u64 > self.pack_size {
            self.rotate(a)?;
        }
        pwrite(&a.file, &rec, a.end)?;
        let loc = Loc { pack: a.id, off: a.end + HEAD as u64, len: p.data.len() as u32, raw_len: p.raw_len, zstd: p.zstd };
        a.end += rec.len() as u64;
        a.dirty = true;
        a.entries.push((p.hash, loc));
        self.index.write().unwrap().insert(p.hash, loc);
        Ok(())
    }

    /// Closes the current pack and starts the next one.
    fn rotate(&self, a: &mut Active) -> Result<()> {
        a.file.sync_all()?;
        write_idx(&self.dir, a.id, &a.entries)?;
        let id = a.id + 1;
        let f = Arc::new(open(&pack_path(&self.dir, id))?);
        self.files.write().unwrap().insert(id, f.clone());
        *a = Active { id, file: f, end: 0, dirty: true, entries: vec![] };
        Ok(())
    }

    pub fn get(&self, h: &Hash) -> Result<Packed> {
        loop {
            let l = *self.index.read().unwrap().get(h).context("the chunk is missing on the server")?;
            // The pack may have just been replaced; the index already points to the new place.
            let Some(f) = self.files.read().unwrap().get(&l.pack).cloned() else { continue };
            let mut data = vec![0; l.len as usize];
            pread(&f, &mut data, l.off)?;
            return Ok(Packed { hash: *h, zstd: l.zstd, raw_len: l.raw_len, data });
        }
    }

    /// Frees the space of chunks outside `live` that nobody has used since `cutoff`. Returns the number of bytes
    /// reclaimed.
    ///
    /// A pack in which garbage takes at least 1/4 is rewritten: live chunks go to the current pack, and the old
    /// file disappears only after they are durably saved.
    pub fn sweep(&self, live: &HashSet<Hash>, cutoff: Instant) -> Result<u64> {
        self.pins.lock().unwrap().retain(|_, t| *t >= cutoff);
        let pins: HashSet<Hash> = self.pins.lock().unwrap().keys().copied().collect();
        let keep = |h: &Hash| live.contains(h) || pins.contains(h);
        let wasteful = |used: u64, size: u64| size > 0 && (size - used.min(size)) * 4 >= size;
        let room = |l: &Loc| HEAD as u64 + l.len as u64;

        // The current pack is still growing, so it has to be closed before we list its contents. A chunk added
        // after the listing would be lost with it.
        let sealed = {
            let mut a = self.active.lock().unwrap();
            let used = a.entries.iter().filter(|(h, _)| keep(h)).map(|(_, l)| room(l)).sum();
            if wasteful(used, a.end) {
                self.rotate(&mut a)?;
            }
            a.id
        };
        let mut packs: BTreeMap<u32, (Vec<Hash>, Vec<Hash>, u64)> = BTreeMap::new();
        packs.extend(self.files.read().unwrap().keys().filter(|id| **id < sealed).map(|id| (*id, Default::default())));
        for (h, l) in self.index.read().unwrap().iter() {
            let Some(p) = packs.get_mut(&l.pack) else { continue };
            if keep(h) {
                p.0.push(*h);
                p.2 += room(l);
            } else {
                p.1.push(*h);
            }
        }
        let mut freed = 0;
        for (id, (keep, dead, used)) in packs {
            let size = std::fs::metadata(pack_path(&self.dir, id))?.len();
            if size > 0 && !wasteful(used, size) {
                continue;
            }
            let mut intact = true;
            for h in &keep {
                let p = self.get(h)?;
                if let Err(e) = chunk::verify(&p) {
                    // We do not delete a damaged pack: something might still be recovered from it.
                    eprintln!("UWAGA: {}: {e}", pack_path(&self.dir, id).display());
                    intact = false;
                    break;
                }
                self.append(&mut self.active.lock().unwrap(), &p)?;
            }
            self.sync()?;
            if !intact {
                continue;
            }
            {
                // `touch` waits for this lock, so nobody will see a chunk that is about to disappear.
                let pins = self.pins.lock().unwrap();
                if dead.iter().any(|h| pins.contains_key(h)) {
                    continue; // somebody has just needed this data again; next time
                }
                let mut index = self.index.write().unwrap();
                for h in &dead {
                    if index.get(h).is_some_and(|l| l.pack == id) {
                        index.remove(h);
                    }
                }
                // The last safeguard: do not delete a file anything points to.
                if index.values().any(|l| l.pack == id) {
                    eprintln!("WARNING: pack {id} is still in use, skipping");
                    continue;
                }
            }
            self.files.write().unwrap().remove(&id);
            let _ = std::fs::remove_file(self.dir.join(format!("{id:08}.idx")));
            std::fs::remove_file(pack_path(&self.dir, id))?;
            freed += size - used.min(size);
        }
        Ok(freed)
    }

    /// The space the data takes on the disk.
    pub fn disk_bytes(&self) -> u64 {
        self.files.read().unwrap().values().filter_map(|f| f.metadata().ok()).map(|m| m.len()).sum()
    }

    /// When it returns, all earlier `put`s are durably on the disk.
    pub fn sync(&self) -> Result<()> {
        // A separate lock: another thread must wait for the fsync in progress, not pass it by.
        let _g = self.sync.lock().unwrap();
        let f = {
            let mut a = self.active.lock().unwrap();
            if !a.dirty {
                return Ok(());
            }
            a.dirty = false;
            a.file.clone()
        };
        f.sync_data().inspect_err(|_| self.active.lock().unwrap().dirty = true)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocks(n: u8) -> Vec<Vec<u8>> {
        (0..n).map(|i| (0..5000u32).flat_map(|j| chunk::hash(&[i, j as u8, (j >> 8) as u8])[..2].to_vec()).collect()).collect()
    }

    fn check(s: &Store, b: &[Vec<u8>]) {
        for r in b {
            assert_eq!(&chunk::unpack(s.get(&chunk::hash(r)).unwrap()).unwrap(), r);
        }
    }

    #[test]
    fn rotation_restart_and_torn_tail() {
        let d = tempfile::tempdir().unwrap();
        let b = blocks(20);
        let s = Store::open_sized(d.path(), 45_000).unwrap();
        for r in &b[..19] {
            s.put(&chunk::pack(chunk::hash(r), r)).unwrap();
        }
        s.sync().unwrap();
        check(&s, &b[..19]);
        let id = s.active.lock().unwrap().id;
        assert!(id > 1);
        drop(s);

        // a lost index and a torn write at the end of the last pack
        std::fs::remove_file(d.path().join("00000001.idx")).unwrap();
        let last = pack_path(d.path(), id);
        let mut raw = std::fs::read(&last).unwrap();
        let good = raw.len();
        raw.extend([9; 300]);
        std::fs::write(&last, &raw).unwrap();
        let s = Store::open_sized(d.path(), 45_000).unwrap();
        check(&s, &b[..19]);
        s.put(&chunk::pack(chunk::hash(&b[19]), &b[19])).unwrap();
        check(&s, &b);
        drop(s);
        check(&Store::open_sized(d.path(), 45_000).unwrap(), &b);
        assert!(std::fs::metadata(&last).unwrap().len() as usize > good);
    }

    #[test]
    fn sweep_frees_only_garbage() {
        let d = tempfile::tempdir().unwrap();
        let b = blocks(20);
        let s = Store::open_sized(d.path(), 45_000).unwrap();
        for r in &b {
            s.put(&chunk::pack(chunk::hash(r), r)).unwrap();
        }
        let full = s.disk_bytes();
        let live: HashSet<Hash> = b.iter().step_by(4).map(|r| chunk::hash(r)).collect();
        // Recently used chunks are protected even if nothing points to them.
        let past = Instant::now() - std::time::Duration::from_secs(5);
        assert_eq!(s.sweep(&live, past).unwrap(), 0);
        check(&s, &b);

        let freed = s.sweep(&live, Instant::now()).unwrap();
        assert!(freed > full / 2, "{freed} z {full}");
        let kept: Vec<_> = b.iter().step_by(4).cloned().collect();
        check(&s, &kept);
        assert!(!s.has(&chunk::hash(&b[1])));
        let after = s.disk_bytes();
        drop(s);
        let s = Store::open_sized(d.path(), 45_000).unwrap();
        check(&s, &kept);
        assert_eq!(s.disk_bytes(), after);
        // A deleted chunk can be sent again.
        s.put(&chunk::pack(chunk::hash(&b[1]), &b[1])).unwrap();
        check(&s, &b[1..2]);
    }

    /// Writing, reading and cleanup at once: chunks in use must not disappear.
    #[test]
    fn sweep_races_with_writers() {
        let d = tempfile::tempdir().unwrap();
        let s = Store::open_sized(d.path(), 60_000).unwrap();
        let done = std::sync::atomic::AtomicBool::new(false);
        // Fresh chunks are protected for 50 ms, so writing goes on until the cleanup has deleted something. On a busy
        // computer that can take a while.
        let (start, freed) = (Instant::now(), std::sync::atomic::AtomicU64::new(0));
        let enough = || start.elapsed().as_millis() > 300 && freed.load(std::sync::atomic::Ordering::Relaxed) > 0 || start.elapsed().as_secs() > 30;
        std::thread::scope(|t| {
            let w: Vec<_> = (0..3u8)
                .map(|w| {
                    let (s, enough) = (&s, &enough);
                    t.spawn(move || {
                        for i in (0..u32::MAX).take_while(|i| *i < 400 || !enough()) {
                            let r: Vec<u8> = chunk::hash(&[&[w][..], &i.to_le_bytes()].concat()).repeat(60);
                            s.put(&chunk::pack(chunk::hash(&r), &r)).unwrap();
                            check(s, &[r]);
                        }
                    })
                })
                .collect();
            let sweeper = t.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let cutoff = Instant::now() - std::time::Duration::from_millis(50);
                    freed.fetch_add(s.sweep(&HashSet::new(), cutoff).unwrap(), std::sync::atomic::Ordering::Relaxed);
                }
            });
            w.into_iter().for_each(|h| h.join().unwrap());
            done.store(true, std::sync::atomic::Ordering::Relaxed);
            sweeper.join().unwrap();
            assert!(freed.load(std::sync::atomic::Ordering::Relaxed) > 0);
        });
        let left: Vec<Hash> = s.index.read().unwrap().keys().copied().collect();
        for h in left {
            chunk::unpack(s.get(&h).unwrap()).unwrap();
        }
    }
}
