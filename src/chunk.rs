//! Podział plików na bloki zależny od treści (FastCDC), hashowanie i kompresja.
use crate::proto::{ChunkRef, Hash, Packed};
use anyhow::{bail, Result};
use rayon::prelude::*;
use std::cell::RefCell;
use std::fs::File;
use std::io::Read;
use std::path::Path;

// Zmiana tych wartości psuje deduplikację względem już zapisanych danych.
pub const MIN: usize = 256 << 10;
pub const AVG: usize = 1 << 20;
pub const MAX: usize = 4 << 20;
const BUF: usize = 16 << 20;

pub fn hash(b: &[u8]) -> Hash {
    *blake3::hash(b).as_bytes()
}

pub struct Chunked {
    pub chunks: Vec<ChunkRef>,
    pub size: u64,
    /// Treść małego pliku, żeby nie otwierać go drugi raz przy wysyłaniu.
    pub data: Option<Vec<u8>>,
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
    let mut f = File::open(path)?;
    let hint = f.metadata()?.len();
    let cap = if hint <= MIN as u64 { MIN + 1 } else { (hint + 1).min(BUF as u64) as usize };
    let mut buf = vec![0u8; cap.max(MIN + 1)];
    let mut have = fill(&mut f, &mut buf)?;
    if have <= MIN {
        buf.truncate(have);
        let chunks = if have == 0 { vec![] } else { vec![ChunkRef { hash: hash(&buf), len: have as u32 }] };
        return Ok(Chunked { chunks, size: have as u64, data: Some(buf) });
    }
    let (mut chunks, mut size) = (Vec::new(), 0u64);
    if buf.len() < BUF && have == buf.len() {
        buf.resize(BUF, 0); // plik urósł w trakcie czytania
        have += fill(&mut f, &mut buf[have..])?;
    }
    loop {
        let eof = have < buf.len();
        let mut cuts = Vec::new();
        let mut pos = 0;
        for c in fastcdc::v2020::FastCDC::new(&buf[..have], MIN as u32, AVG as u32, MAX as u32) {
            // Granica musi zależeć tylko od treści, nigdy od końca bufora.
            if !eof && have - c.offset < MAX {
                break;
            }
            cuts.push((c.offset, c.length));
            pos = c.offset + c.length;
        }
        let b = &buf;
        chunks.par_extend(
            cuts.into_par_iter().map(|(o, l)| ChunkRef { hash: hash(&b[o..o + l]), len: l as u32 }),
        );
        size += pos as u64;
        buf.copy_within(pos..have, 0);
        have -= pos;
        if eof {
            return Ok(Chunked { chunks, size, data: None });
        }
        have += fill(&mut f, &mut buf[have..])?;
    }
}

thread_local! {
    static ZC: RefCell<zstd::bulk::Compressor<'static>> = RefCell::new(zstd::bulk::Compressor::new(1).unwrap());
    static ZD: RefCell<zstd::bulk::Decompressor<'static>> = RefCell::new(zstd::bulk::Decompressor::new().unwrap());
}

/// Kompresuje blok, o ile to się opłaca (zdjęcia, wideo i archiwa idą bez zmian).
pub fn pack(hash: Hash, raw: Vec<u8>) -> Packed {
    let raw_len = raw.len() as u32;
    let gain = |b: &[u8]| {
        ZC.with(|z| z.borrow_mut().compress(b)).ok().filter(|c| c.len() < b.len() / 20 * 19)
    };
    let worth = match raw.len() {
        0..=127 => false,
        n if n > 64 << 10 => gain(&raw[n / 2..n / 2 + (16 << 10)]).is_some(),
        _ => true,
    };
    match if worth { gain(&raw) } else { None } {
        Some(data) => Packed { hash, zstd: true, raw_len, data },
        None => Packed { hash, zstd: false, raw_len, data: raw },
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
            let got = chunk_file(&p).unwrap();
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
            assert_eq!(unpack(pack(hash(&raw), raw.clone())).unwrap(), raw);
        }
        let mut p = pack(hash(b"abc"), b"abc".to_vec());
        p.data[0] ^= 1;
        assert!(unpack(p).is_err());
    }
}
