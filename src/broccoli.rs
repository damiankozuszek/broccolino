//! The small pixel broccoli, the same as in the panel: the drawing and the faces are in `server/panel/broccoli.js`.

const SOURCE: &str = include_str!("server/panel/broccoli.js");
/// Colours from the shadow to the light of the crown, then the stalk, the eyes and the inside.
pub type Look = [[u8; 3]; 4];
pub const GREEN: Look = [[0x23, 0x7a, 0x3b], [0x3f, 0xae, 0x55], [0x5f, 0xcb, 0x70], [0xa9, 0xf0, 0xa4]];
const STEM: [u8; 3] = [0xc5, 0xe8, 0xa5];
const EYES: [u8; 3] = [0xd9, 0xff, 0xd0];
const DARK: [u8; 3] = [0x0b, 0x12, 0x0d];

/// Avatar colours; the same as the classes `.p0`–`.p7` in the panel.
const LOOKS: [Look; 8] = [
    GREEN,
    [[0x5f, 0x7d, 0x18], [0x93, 0xb5, 0x2b], [0xbd, 0xd6, 0x4c], [0xe6, 0xf5, 0x9a]],
    [[0x17, 0x6b, 0x5e], [0x2a, 0x9d, 0x8a], [0x55, 0xc9, 0xb5], [0xa3, 0xf0, 0xe2]],
    [[0x5d, 0x37, 0x96], [0x8a, 0x5c, 0xc6], [0xb0, 0x86, 0xe4], [0xdc, 0xc2, 0xfa]],
    [[0x94, 0x6c, 0x10], [0xc9, 0x9b, 0x27], [0xe8, 0xc0, 0x4d], [0xfb, 0xe6, 0x9e]],
    [[0x9c, 0x3f, 0x28], [0xd2, 0x62, 0x45], [0xee, 0x8a, 0x6d], [0xfd, 0xc3, 0xae]],
    [[0x24, 0x56, 0x9a], [0x3f, 0x83, 0xcf], [0x6b, 0xab, 0xec], [0xb5, 0xd8, 0xfd]],
    [[0x96, 0x33, 0x69], [0xc9, 0x57, 0x93], [0xe5, 0x82, 0xb4], [0xfb, 0xc0, 0xdd]],
];
const AVATAR_FACES: [&str; 6] = ["ok", "happy", "wink", "laugh", "wow", "smirk"];

/// The drawing as pixels; `None` is transparent.
pub struct Picture {
    pub side: usize,
    pub cells: Vec<Option<[u8; 3]>>,
}

fn grid(name: &str) -> Vec<Vec<u8>> {
    let from = SOURCE.split(&format!("// ==== {name}\n")).nth(1).unwrap_or("");
    from.split('`').nth(1).unwrap_or("").lines().map(|l| l.bytes().collect()).collect()
}

fn paint(rows: &[Vec<u8>], side: usize, look: &Look) -> Picture {
    let cells = (0..side * side).map(|i| {
        Some(match rows.get(i / side)?.get(i % side)? {
            c @ b'1'..=b'4' => look[(c - b'1') as usize],
            b'5' => STEM,
            b'7' => EYES,
            b'0' => DARK,
            _ => return None,
        })
    });
    Picture { side, cells: cells.collect() }
}

/// The drawing that fits an image with sides of `size` pixels best.
pub fn icon(size: usize) -> Picture {
    let side = match size {
        0..=23 => 16,
        24 | 48 => 24,
        _ => 32,
    };
    paint(&grid(&side.to_string()), side, &GREEN)
}

/// The avatar determined by the account's seed; the panel computes it the same way.
pub fn avatar(seed: &str) -> Picture {
    let b = |i: usize| seed.get(i * 2..i * 2 + 2).and_then(|s| u8::from_str_radix(s, 16).ok()).unwrap_or(0) as usize;
    let mut rows = grid("32");
    for (y, r) in grid(AVATAR_FACES[b(10) % 6]).into_iter().enumerate() {
        rows[21 + y][10..22].copy_from_slice(&r);
    }
    if b(9) % 2 == 1 {
        for r in &mut rows[..20] {
            r.resize(32, b'.');
            r.reverse();
        }
    }
    paint(&rows, 32, &LOOKS[b(11) % 8])
}

/// An icon as a Windows resource, from RGBA pixels: a BMP header, rows from the bottom and an empty mask.
pub fn icon_resource(size: usize, rgba: &[u8]) -> Vec<u8> {
    let mut b = Vec::new();
    for v in [40u32, size as u32, size as u32 * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
        b.extend(v.to_le_bytes());
    }
    for row in rgba.chunks(size * 4).rev() {
        row.chunks(4).for_each(|p| b.extend([p[2], p[1], p[0], p[3]]));
    }
    b.resize(b.len() + size.div_ceil(32) * 4 * size, 0);
    b
}

impl Picture {
    /// An image with sides of `size`: rows from the top, BGRA pixels.
    pub fn bgra(&self, size: usize) -> Vec<u8> {
        const SUB: usize = 8;
        let at = |p: usize, s: usize| ((p * SUB + s) * 2 + 1) * self.side / (size * SUB * 2);
        let mut out = Vec::with_capacity(size * size * 4);
        for i in 0..size * size {
            let (mut sum, mut n) = ([0usize; 3], 0);
            for s in 0..SUB * SUB {
                if let Some(c) = self.cells[at(i / size, s / SUB) * self.side + at(i % size, s % SUB)] {
                    n += 1;
                    (0..3).for_each(|k| sum[k] += c[k] as usize);
                }
            }
            let c = |k: usize| sum[k].checked_div(n).unwrap_or(0) as u8;
            out.extend([c(2), c(1), c(0), (n * 255 / (SUB * SUB)) as u8]);
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drawings_are_complete() {
        for (n, w, h) in [("32", 32, 32), ("24", 24, 24), ("16", 16, 16)] {
            let g = grid(n);
            assert!(g.len() == h && g.iter().all(|r| r.len() <= w) && g.iter().any(|r| r.len() == w), "{n}");
        }
        for f in AVATAR_FACES.iter().chain(&["sleep", "bad"]) {
            let g = grid(f);
            assert!(g.len() == 6 && g.iter().all(|r| r.len() == 12), "{f}");
        }
        assert!(icon(16).bgra(16).chunks(4).any(|p| p == [0xd0, 0xff, 0xd9, 255]), "the eyes are visible in the smallest one too");
        assert_eq!((icon(32).bgra(32)[3], icon(32).bgra(256).len()), (0, 256 * 256 * 4));
    }

    #[test]
    fn avatars_differ() {
        let a = |s: &str| avatar(s).cells;
        assert_eq!(a("bad"), a("000000000000000000000000"));
        assert!(a("000000000000000000000001") != a("000000000000000000000000") && a("000000000000000000010000") != a("000000000000000000000000"));
        // Only the cells of the crown are mirrored; the face stays in place.
        assert_eq!(a("000000000000000000010000")[32 * 22..], a("000000000000000000000000")[32 * 22..]);
    }
}
