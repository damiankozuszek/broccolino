//! Magazyn bloków: dopisywane pliki `.pack` zamiast osobnego pliku na każdy blok.
//!
//! Rekord: hash[32] zstd[1] raw_len[4] stored_len[4] dane. Pełna paczka dostaje
//! indeks `.idx`; ostatnia jest przy starcie skanowana i weryfikowana.
use crate::chunk;
use crate::proto::{Hash, Packed};
use crate::util::{pread, pwrite};
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};

const HEAD: usize = 41;
const PACK_SIZE: u64 = 1 << 30;

#[derive(Clone, Copy, Serialize, Deserialize)]
struct Loc {
    pack: u32,
    off: u64, // początek danych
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
}

fn pack_path(dir: &Path, id: u32) -> PathBuf {
    dir.join(format!("{id:08}.pack"))
}

fn open(p: &Path) -> std::io::Result<File> {
    OpenOptions::new().read(true).write(true).create(true).truncate(false).open(p)
}

/// Odczytuje rekordy. Zwraca też koniec poprawnych danych.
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
    pub fn open(dir: &Path) -> Result<Store> {
        Self::open_sized(dir, PACK_SIZE)
    }

    pub fn open_sized(dir: &Path, pack_size: u64) -> Result<Store> {
        std::fs::create_dir_all(dir)?;
        let mut ids = Vec::new();
        for e in std::fs::read_dir(dir)? {
            let name = e?.file_name().to_string_lossy().into_owned();
            if let Some(id) = name.strip_suffix(".pack") {
                ids.push(id.parse::<u32>().with_context(|| format!("obcy plik w magazynie: {name}"))?);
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
                // Urwany ogon po awarii: niczego nie obcinamy, dalej piszemy do nowej paczki.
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
        })
    }

    pub fn has(&self, h: &Hash) -> bool {
        self.index.read().unwrap().contains_key(h)
    }

    pub fn raw_len(&self, h: &Hash) -> Option<u32> {
        self.index.read().unwrap().get(h).map(|l| l.raw_len)
    }

    /// Zapisuje zweryfikowany blok. Trwałość zapewnia dopiero `sync`.
    pub fn put(&self, p: &Packed) -> Result<()> {
        if self.has(&p.hash) {
            return Ok(());
        }
        let mut rec = Vec::with_capacity(HEAD + p.data.len());
        rec.extend(p.hash);
        rec.push(p.zstd as u8);
        rec.extend(p.raw_len.to_le_bytes());
        rec.extend((p.data.len() as u32).to_le_bytes());
        rec.extend(&p.data);

        let mut a = self.active.lock().unwrap();
        if self.has(&p.hash) {
            return Ok(());
        }
        if a.end > 0 && a.end + rec.len() as u64 > self.pack_size {
            a.file.sync_all()?;
            write_idx(&self.dir, a.id, &a.entries)?;
            let id = a.id + 1;
            let f = Arc::new(open(&pack_path(&self.dir, id))?);
            self.files.write().unwrap().insert(id, f.clone());
            *a = Active { id, file: f, end: 0, dirty: true, entries: vec![] };
        }
        pwrite(&a.file, &rec, a.end)?;
        let loc = Loc { pack: a.id, off: a.end + HEAD as u64, len: p.data.len() as u32, raw_len: p.raw_len, zstd: p.zstd };
        a.end += rec.len() as u64;
        a.dirty = true;
        a.entries.push((p.hash, loc));
        self.index.write().unwrap().insert(p.hash, loc);
        Ok(())
    }

    pub fn get(&self, h: &Hash) -> Result<Packed> {
        let l = *self.index.read().unwrap().get(h).context("brak bloku na serwerze")?;
        let f = self.files.read().unwrap()[&l.pack].clone();
        let mut data = vec![0; l.len as usize];
        pread(&f, &mut data, l.off)?;
        Ok(Packed { hash: *h, zstd: l.zstd, raw_len: l.raw_len, data })
    }

    /// Po powrocie wszystkie wcześniejsze `put` są trwale na dysku.
    pub fn sync(&self) -> Result<()> {
        // Osobna blokada: drugi wątek musi poczekać na trwający fsync, nie minąć go.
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
            s.put(&chunk::pack(chunk::hash(r), r.clone())).unwrap();
        }
        s.sync().unwrap();
        check(&s, &b[..19]);
        let id = s.active.lock().unwrap().id;
        assert!(id > 1);
        drop(s);

        // utrata indeksu i urwany zapis na końcu ostatniej paczki
        std::fs::remove_file(d.path().join("00000001.idx")).unwrap();
        let last = pack_path(d.path(), id);
        let mut raw = std::fs::read(&last).unwrap();
        let good = raw.len();
        raw.extend([9; 300]);
        std::fs::write(&last, &raw).unwrap();
        let s = Store::open_sized(d.path(), 45_000).unwrap();
        check(&s, &b[..19]);
        s.put(&chunk::pack(chunk::hash(&b[19]), b[19].clone())).unwrap();
        check(&s, &b);
        drop(s);
        check(&Store::open_sized(d.path(), 45_000).unwrap(), &b);
        assert!(std::fs::metadata(&last).unwrap().len() as usize > good);
    }
}
