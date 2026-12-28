//! A ZIP archive assembled while it is being sent, without compression and without a temporary file.
use super::*;
use std::collections::VecDeque;

enum Part {
    Bytes(Vec<u8>),
    /// The content of the file with this number.
    Body(usize),
    /// The checksum, known only after the content was sent.
    Sum(usize),
    /// The table of contents at the end.
    Index,
}

struct Item {
    name: String,
    content: Content,
    at: u64,
    crc: u32,
}

pub struct Zip {
    items: Vec<Item>,
    parts: VecDeque<Part>,
    cur: std::io::Cursor<Vec<u8>>,
    body: Option<(usize, web::Blocks, Crc)>,
    sh: Arc<Shared>,
    pub size: u64,
    index_at: u64,
}

const BIG: u64 = 0xffff_ffff;

/// The CRC-32 used by ZIP, eight bytes at a time.
struct Crc(u32);

fn tables() -> &'static [[u32; 256]; 8] {
    static T: std::sync::OnceLock<[[u32; 256]; 8]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = [[0; 256]; 8];
        for i in 0..256 {
            t[0][i] = (0..8).fold(i as u32, |c, _| if c & 1 == 1 { c >> 1 ^ 0xedb8_8320 } else { c >> 1 });
        }
        for k in 1..8 {
            for i in 0..256 {
                t[k][i] = t[k - 1][i] >> 8 ^ t[0][t[k - 1][i] as usize & 255];
            }
        }
        t
    })
}

impl Crc {
    fn add(&mut self, b: &[u8]) {
        let (t, mut c) = (tables(), self.0);
        let mut eights = b.chunks_exact(8);
        for x in &mut eights {
            let v = u64::from_le_bytes(x.try_into().unwrap()) ^ c as u64;
            c = (0..8).fold(0, |a, i| a ^ t[7 - i][(v >> (8 * i)) as usize & 255]);
        }
        self.0 = eights.remainder().iter().fold(c, |c, x| c >> 8 ^ t[0][(c as u8 ^ x) as usize]);
    }
}

fn dos_time(ns: i64) -> u32 {
    use chrono::{Datelike, TimeZone, Timelike};
    let Some(t) = chrono::Local.timestamp_opt(ns.div_euclid(1_000_000_000), 0).single().filter(|t| (1980..2108).contains(&t.year())) else { return 0x21 << 16 };
    ((t.year() as u32 - 1980) << 9 | t.month() << 5 | t.day()) << 16 | t.hour() << 11 | t.minute() << 5 | (t.second() / 2)
}

fn put(b: &mut Vec<u8>, fields: &[(u64, usize)]) {
    for (v, n) in fields {
        b.extend(&v.to_le_bytes()[..*n]);
    }
}

impl Zip {
    /// Folder names end with a slash.
    pub fn new(sh: Arc<Shared>, files: Vec<(String, Content)>) -> Zip {
        let items = files.into_iter().map(|(name, content)| Item { name, content, at: 0, crc: 0 }).collect();
        let mut z = Zip { items, parts: VecDeque::new(), cur: Default::default(), body: None, sh, size: 0, index_at: 0 };
        for i in 0..z.items.len() {
            z.items[i].at = z.size;
            let x = &z.items[i];
            let (size, file) = (x.content.size, x.content.kind == Kind::File);
            let mut b = Vec::new();
            // Bit 3: the checksum and the size follow the content; bit 11: the name is in UTF-8.
            put(&mut b, &[(0x0403_4b50, 4), (if size >= BIG { 45 } else { 20 }, 2), (if file { 0x808 } else { 0x800 }, 2), (0, 2), (dos_time(x.content.mtime) as u64, 4), (0, 4)]);
            let shown = if size >= BIG { BIG } else { 0 };
            put(&mut b, &[(shown, 4), (shown, 4), (x.name.len() as u64, 2), (if size >= BIG { 20 } else { 0 }, 2)]);
            b.extend(x.name.as_bytes());
            if size >= BIG {
                put(&mut b, &[(1, 2), (16, 2), (0, 8), (0, 8)]);
            }
            z.size += b.len() as u64 + size + if !file { 0 } else if size >= BIG { 24 } else { 16 };
            z.parts.push_back(Part::Bytes(b));
            if file {
                z.parts.extend([Part::Body(i), Part::Sum(i)]);
            }
        }
        z.index_at = z.size;
        z.size += z.index().len() as u64;
        z.parts.push_back(Part::Index);
        z
    }

    fn index(&self) -> Vec<u8> {
        let mut b = Vec::new();
        for x in &self.items {
            let (size, file) = (x.content.size, x.content.kind == Kind::File);
            let mut extra = Vec::new();
            if size >= BIG {
                put(&mut extra, &[(size, 8), (size, 8)]);
            }
            if x.at >= BIG {
                put(&mut extra, &[(x.at, 8)]);
            }
            let more = if extra.is_empty() { 0 } else { extra.len() + 4 };
            put(&mut b, &[(0x0201_4b50, 4), (45, 2), (if more > 0 { 45 } else { 20 }, 2), (if file { 0x808 } else { 0x800 }, 2), (0, 2), (dos_time(x.content.mtime) as u64, 4), (x.crc as u64, 4)]);
            put(&mut b, &[(size.min(BIG), 4), (size.min(BIG), 4), (x.name.len() as u64, 2), (more as u64, 2), (0, 2), (0, 2), (0, 2), (if file { 0 } else { 16 }, 4), (x.at.min(BIG), 4)]);
            b.extend(x.name.as_bytes());
            if more > 0 {
                put(&mut b, &[(1, 2), (extra.len() as u64, 2)]);
                b.extend(extra);
            }
        }
        let (n, len, at) = (self.items.len() as u64, b.len() as u64, self.index_at);
        if n >= 0xffff || at + len >= BIG {
            put(&mut b, &[(0x0606_4b50, 4), (44, 8), (45, 2), (45, 2), (0, 4), (0, 4), (n, 8), (n, 8), (len, 8), (at, 8)]);
            put(&mut b, &[(0x0706_4b50, 4), (0, 4), (at + len, 8), (1, 4)]);
        }
        put(&mut b, &[(0x0605_4b50, 4), (0, 4), (n.min(0xffff), 2), (n.min(0xffff), 2), (len.min(BIG), 4), (at.min(BIG), 4), (0, 2)]);
        b
    }
}

impl Read for Zip {
    fn read(&mut self, b: &mut [u8]) -> std::io::Result<usize> {
        if b.is_empty() {
            return Ok(0);
        }
        loop {
            if let Some((i, body, crc)) = &mut self.body {
                let n = body.read(b)?;
                if n > 0 {
                    crc.add(&b[..n]);
                    return Ok(n);
                }
                self.items[*i].crc = !crc.0;
                self.body = None;
            }
            let n = self.cur.read(b)?;
            if n > 0 {
                return Ok(n);
            }
            let next = match self.parts.pop_front() {
                None => return Ok(0),
                Some(Part::Bytes(v)) => v,
                Some(Part::Index) => self.index(),
                Some(Part::Body(i)) => {
                    let chunks = self.items[i].content.chunks.clone();
                    self.body = Some((i, web::Blocks::new(self.sh.clone(), chunks), Crc(!0)));
                    continue;
                }
                Some(Part::Sum(i)) => {
                    let (x, mut v) = (&self.items[i], Vec::new());
                    let n = if x.content.size >= BIG { 8 } else { 4 };
                    put(&mut v, &[(0x0807_4b50, 4), (x.crc as u64, 4), (x.content.size, n), (x.content.size, n)]);
                    v
                }
            };
            self.cur = std::io::Cursor::new(next);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn crc() {
        let mut c = super::Crc(!0);
        c.add(b"123");
        c.add(b"456789");
        assert_eq!(!c.0, 0xcbf4_3926);
    }
}
