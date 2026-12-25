//! Podział plików na bloki zależny od treści (FastCDC), hashowanie i kompresja.
use crate::proto::{ChunkRef, Hash, Packed};
use anyhow::{bail, Result};
use rayon::prelude::*;
use std::cell::RefCell;
use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;

// Zmiana tych wartości psuje deduplikację względem już zapisanych danych.
pub const MIN: usize = 256 << 10;
pub const AVG: usize = 1 << 20;
pub const MAX: usize = 4 << 20;
const BUF: usize = 8 << 20; // co najmniej 2 * MAX

pub fn hash(b: &[u8]) -> Hash {
    *blake3::hash(b).as_bytes()
}

pub struct Chunked {
    pub chunks: Vec<ChunkRef>,
    pub size: u64,
    pub fid: i64,
}

/// Kawałek wczytanego bufora. Bufor jest współdzielony, więc nic nie jest kopiowane.
pub struct Piece {
    pub id: ChunkRef,
    buf: Arc<Vec<u8>>,
    off: usize,
}

impl Piece {
    pub fn bytes(&self) -> &[u8] {
        &self.buf[self.off..self.off + self.id.len as usize]
    }
}

fn fill(f: &mut File, b: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < b.len() {
        match f.read(&mut b[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

pub fn chunk_file(path: &Path) -> Result<Chunked> {
    chunk_stream(path, |_| Ok(()))
}

/// Dzieli plik, czytając go raz: `sink` dostaje bloki od razu po policzeniu hashy,
/// a w czasie ich liczenia czytany jest już następny fragment.
pub fn chunk_stream(path: &Path, mut sink: impl FnMut(Vec<Piece>) -> Result<()>) -> Result<Chunked> {
    let mut f = File::open(path)?;
    let hint = f.metadata()?.len();
    let mut out = Chunked { chunks: Vec::new(), size: 0, fid: crate::util::file_id(&f) };
    let mut cur = Arc::new(vec![0u8; (hint + 1).min(BUF as u64) as usize]);
    let mut have = fill(&mut f, Arc::get_mut(&mut cur).unwrap())?;
    if have == cur.len() && have < BUF {
        // plik urósł w trakcie czytania
        let b = Arc::get_mut(&mut cur).unwrap();
        b.resize(BUF, 0);
        have += fill(&mut f, &mut b[have..])?;
    }
    let mut used: Vec<Arc<Vec<u8>>> = Vec::new(); // bufory, które może jeszcze trzymać kolejka wysyłania
    let (mut cuts, mut pos) = cut(&cur, have);
    loop {
        let hashes = || -> Vec<ChunkRef> {
            let one = |&(o, l): &(usize, usize)| ChunkRef { hash: hash(&cur[o..o + l]), len: l as u32 };
            if cuts.len() < 2 { cuts.iter().map(one).collect() } else { cuts.par_iter().map(one).collect() }
        };
        let (ids, next) = if have < cur.len() {
            (hashes(), None) // koniec pliku
        } else {
            let free = used.iter().position(|b| Arc::strong_count(b) == 1);
            let mut next = free.map_or_else(|| Arc::new(vec![0; BUF]), |i| used.swap_remove(i));
            let b = Arc::get_mut(&mut next).unwrap();
            let (ids, r) = rayon::join(hashes, || -> std::io::Result<_> {
                let tail = have - pos;
                b[..tail].copy_from_slice(&cur[pos..have]);
                let n = tail + fill(&mut f, &mut b[tail..])?;
                Ok((n, cut(b, n)))
            });
            let (n, c) = r?;
            (ids, Some((next, n, c)))
        };
        out.size += pos as u64;
        out.chunks.extend(&ids);
        sink(ids.into_iter().zip(&cuts).map(|(id, c)| Piece { id, buf: cur.clone(), off: c.0 }).collect())?;
        let Some((next, n, c)) = next else { return Ok(out) };
        used.push(std::mem::replace(&mut cur, next));
        have = n;
        (cuts, pos) = c;
    }
}

/// Dzieli dane dopływające kawałkami dowolnej wielkości. Bloki wychodzą takie same jak w `chunk_stream`.
#[derive(Default)]
pub struct Feed {
    buf: Vec<u8>,
    pub chunks: Vec<ChunkRef>,
    pub size: u64,
}

type Sink<'a> = &'a [(Hash, &'a [u8])];

impl Feed {
    pub fn push(&mut self, b: &[u8], sink: impl Fn(Sink) -> Result<()>) -> Result<()> {
        self.buf.extend_from_slice(b);
        if self.buf.len() < BUF { Ok(()) } else { self.pass(self.buf.len(), sink) }
    }

    /// Koniec danych. Ponowione po błędzie niczego nie powtórzy.
    pub fn end(&mut self, sink: impl Fn(Sink) -> Result<()>) -> Result<()> {
        let have = self.buf.len();
        self.buf.push(0); // bufor niepełny, więc `cut` weźmie wszystko
        let r = self.pass(have, sink);
        self.buf.pop();
        r
    }

    fn pass(&mut self, have: usize, sink: impl Fn(Sink) -> Result<()>) -> Result<()> {
        let (cuts, pos) = cut(&self.buf, have);
        let ids: Vec<(Hash, &[u8])> = cuts.par_iter().map(|&(o, l)| (hash(&self.buf[o..o + l]), &self.buf[o..o + l])).collect();
        sink(&ids)?;
        self.chunks.extend(ids.iter().map(|(h, b)| ChunkRef { hash: *h, len: b.len() as u32 }));
        self.size += pos as u64;
        self.buf.drain(..pos);
        Ok(())
    }
}

/// Wyznacza bloki w buforze; niepełny bufor oznacza koniec pliku.
/// Zwraca też miejsce, od którego dane przechodzą do następnego bufora.
fn cut(buf: &[u8], have: usize) -> (Vec<(usize, usize)>, usize) {
    let (mut cuts, mut pos) = (Vec::new(), 0);
    for c in fastcdc::v2020::FastCDC::new(&buf[..have], MIN as u32, AVG as u32, MAX as u32) {
        // Granica musi zależeć tylko od treści, nigdy od końca bufora.
        if have == buf.len() && have - c.offset < MAX {
            break;
        }
        cuts.push((c.offset, c.length));
        pos = c.offset + c.length;
    }
    (cuts, pos)
}

thread_local! {
    static ZC: RefCell<zstd::bulk::Compressor<'static>> = RefCell::new(zstd::bulk::Compressor::new(1).unwrap());
    static ZD: RefCell<zstd::bulk::Decompressor<'static>> = RefCell::new(zstd::bulk::Decompressor::new().unwrap());
}

/// Kompresuje blok, o ile to się opłaca (zdjęcia, wideo i archiwa idą bez zmian).
pub fn pack(hash: Hash, raw: &[u8]) -> Packed {
    let raw_len = raw.len() as u32;
    let gain = |b: &[u8]| {
        ZC.with(|z| z.borrow_mut().compress(b)).ok().filter(|c| c.len() < b.len() / 20 * 19)
    };
    let worth = match raw.len() {
        0..=127 => false,
        n if n > 64 << 10 => gain(&raw[n / 2..n / 2 + (16 << 10)]).is_some(),
        _ => true,
    };
    match if worth { gain(raw) } else { None } {
        Some(data) => Packed { hash, zstd: true, raw_len, data },
        None => Packed { hash, zstd: false, raw_len, data: raw.to_vec() },
    }
}

fn inflate(p: &Packed) -> Result<Vec<u8>> {
    if p.raw_len as usize > MAX {
        bail!("blok większy niż dozwolony");
    }
    Ok(ZD.with(|z| z.borrow_mut().decompress(&p.data, p.raw_len as usize))?)
}

fn check(raw: &[u8], p: (Hash, u32)) -> Result<()> {
    if raw.len() != p.1 as usize || hash(raw) != p.0 {
        bail!("uszkodzony blok (niezgodny hash)");
    }
    Ok(())
}

/// Sprawdza blok bez kopiowania danych nieskompresowanych.
pub fn verify(p: &Packed) -> Result<()> {
    if p.zstd { check(&inflate(p)?, (p.hash, p.raw_len)) } else { check(&p.data, (p.hash, p.raw_len)) }
}

/// Rozpakowuje blok i sprawdza jego hash.
pub fn unpack(p: Packed) -> Result<Vec<u8>> {
    let id = (p.hash, p.raw_len);
    let raw = if p.zstd { inflate(&p)? } else { p.data };
    check(&raw, id)?;
    Ok(raw)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn noise(n: usize) -> Vec<u8> {
        let mut v = vec![0; n];
        blake3::Hasher::new().finalize_xof().fill(&mut v);
        v
    }

    #[test]
    fn streaming_cuts_match_whole_buffer_cuts() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        for n in [0, 1, MIN, MIN + 1, MAX, BUF - 1, BUF, BUF + 1, 45 << 20] {
            let data = noise(n);
            std::fs::write(&p, &data).unwrap();
            let mut sent: Vec<u8> = Vec::new();
            let got = chunk_stream(&p, |v| {
                v.iter().for_each(|x| sent.extend(x.bytes()));
                Ok(())
            })
            .unwrap();
            assert!(sent == data, "treść, rozmiar {n}");
            let (mut fed, kept) = (Feed::default(), std::sync::Mutex::new(Vec::new()));
            let keep = |v: Sink| {
                v.iter().for_each(|x| kept.lock().unwrap().extend_from_slice(x.1));
                Ok(())
            };
            data.chunks((4 << 20) - 7).for_each(|b| fed.push(b, keep).unwrap());
            fed.end(keep).unwrap();
            fed.end(keep).unwrap();
            assert!(kept.into_inner().unwrap() == data && fed.size == n as u64 && fed.chunks == got.chunks, "części, rozmiar {n}");
            let want: Vec<_> = fastcdc::v2020::FastCDC::new(&data, MIN as u32, AVG as u32, MAX as u32)
                .map(|c| ChunkRef { hash: hash(&data[c.offset..c.offset + c.length]), len: c.length as u32 })
                .collect();
            assert_eq!(got.size, n as u64);
            assert!(got.chunks == want, "rozmiar {n}");
        }
    }

    #[test]
    fn insertion_changes_few_chunks() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("f");
        let mut data = noise(40 << 20);
        std::fs::write(&p, &data).unwrap();
        let a = chunk_file(&p).unwrap().chunks;
        data.splice(20 << 20..20 << 20, *b"wstawka");
        std::fs::write(&p, &data).unwrap();
        let b = chunk_file(&p).unwrap().chunks;
        let new = b.iter().filter(|c| !a.contains(c)).count();
        assert!(new <= 3, "zmieniło się {new} bloków");
    }

    #[test]
    fn pack_roundtrip_and_corruption() {
        for raw in [vec![], vec![7; 300_000], noise(300_000), b"abc".repeat(50)] {
            assert_eq!(unpack(pack(hash(&raw), &raw)).unwrap(), raw);
        }
        let mut p = pack(hash(b"abc"), b"abc");
        p.data[0] ^= 1;
        assert!(unpack(p).is_err());
    }
}
