//! The small pixel broccoli, the same as in the panel: the drawing is in `server/panel/broccoli.js`. Also the drawn people
//! and other square pictures.

const SOURCE: &str = include_str!("server/panel/broccoli.js");
/// Colours from the shadow to the light of the crown, then the stalk, the eyes and the inside.
pub type Look = [[u8; 3]; 4];
pub const GREEN: Look = [[0x23, 0x7a, 0x3b], [0x3f, 0xae, 0x55], [0x5f, 0xcb, 0x70], [0xa9, 0xf0, 0xa4]];
const STEM: [u8; 3] = [0xc5, 0xe8, 0xa5];
const EYES: [u8; 3] = [0xd9, 0xff, 0xd0];
const DARK: [u8; 3] = [0x0b, 0x12, 0x0d];

/// Colours of the hair of drawn people, from light to dark; the same as the classes `.p0`–`.p5` in the panel.
const HAIR: [[[u8; 3]; 3]; 6] = [
    [[0x8b, 0xe2, 0x8f], [0x3f, 0xae, 0x55], [0x23, 0x7a, 0x3b]],
    [[0xd3, 0xe8, 0x6b], [0x9d, 0xbf, 0x2f], [0x6a, 0x8a, 0x1c]],
    [[0x7f, 0xe0, 0xcf], [0x2f, 0xa7, 0x93], [0x1b, 0x74, 0x66]],
    [[0xc9, 0xa2, 0xf2], [0x8f, 0x5f, 0xc9], [0x64, 0x3a, 0x99]],
    [[0xf6, 0xd8, 0x73], [0xd9, 0xa9, 0x2c], [0xa3, 0x79, 0x12]],
    [[0xf7, 0xa5, 0x8c], [0xdd, 0x6a, 0x4c], [0xa9, 0x45, 0x2c]],
];
const SKIN: [u8; 3] = [0xc5, 0xdb, 0xa0];
const EYE: [u8; 3] = [0x14, 0x25, 0x1a];

/// A square picture as RGBA pixels.
#[derive(Clone, PartialEq, Debug)]
pub struct Picture {
    pub side: usize,
    pub cells: Vec<[u8; 4]>,
}

fn solid([r, g, b]: [u8; 3]) -> [u8; 4] {
    [r, g, b, 255]
}

fn grid(name: &str) -> Vec<Vec<u8>> {
    let from = SOURCE.split(&format!("// ==== {name}\n")).nth(1).unwrap_or("");
    from.split('`').nth(1).unwrap_or("").lines().map(|l| l.bytes().collect()).collect()
}

fn paint(rows: &[Vec<u8>], side: usize, look: &Look) -> Picture {
    let cells = (0..side * side).map(|i| match rows.get(i / side).and_then(|r| r.get(i % side)) {
        Some(c @ b'1'..=b'4') => solid(look[(c - b'1') as usize]),
        Some(b'5') => solid(STEM),
        Some(b'7') => solid(EYES),
        Some(b'0') => solid(DARK),
        _ => [0; 4],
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

/// The little person determined by the account's seed; `avatar` in the panel computes it the same way.
pub fn avatar(seed: &str) -> Picture {
    const SIDE: usize = 22;
    let byte = |i: usize| seed.get(i * 2..i * 2 + 2).and_then(|s| u8::from_str_radix(s, 16).ok()).unwrap_or(0);
    let bit = |i: usize| (byte(i >> 3) >> (i & 7) & 1) as usize;
    let mut p = Picture { side: SIDE, cells: vec![[0; 4]; SIDE * SIDE] };
    // The drawing is 10 × 11, so each of its squares takes 2 × 2 and the edges on the sides one.
    let mut put = |x: usize, y: usize, c: [u8; 3]| {
        for i in 0..4 {
            p.cells[(y * 2 + i / 2) * SIDE + x * 2 + 1 + i % 2] = solid(c);
        }
    };
    let hair = HAIR[byte(11) as usize % 6];
    let mut n = 0;
    for (y, (from, to)) in [(3, 4), (2, 4), (1, 4), (1, 4), (1, 4), (2, 4)].into_iter().enumerate() {
        for x in from..=to {
            let shade = bit(n) + 2 * bit(n + 1);
            n += 2;
            if x != from || y == 5 || shade > 0 {
                let c = hair[[1, 0, 1, 2][shade]];
                put(x, y + 1, c);
                put(9 - x, y + 1, c);
            }
        }
    }
    (7..=9).for_each(|y| (2..=7).for_each(|x| put(x, y, SKIN)));
    let eyes: &[(usize, usize)] = match byte(10) % 3 {
        0 => &[(3, 8), (6, 8)],
        1 => &[(3, 8), (6, 8), (3, 7), (6, 7)],
        _ => &[(3, 8), (6, 8), (4, 9), (5, 9)],
    };
    eyes.iter().for_each(|&(x, y)| put(x, y, EYE));
    p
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
    /// The same picture with another number of pixels.
    pub fn resized(&self, side: usize) -> Picture {
        Picture { side, cells: self.bgra(side).chunks(4).map(|p| [p[2], p[1], p[0], p[3]]).collect() }
    }

    /// Decodes a PNG file; one that is not a square gets transparent edges.
    #[cfg(feature = "desktop")]
    pub fn from_png(data: &[u8]) -> anyhow::Result<Picture> {
        let mut d = png::Decoder::new(std::io::Cursor::new(data));
        d.set_transformations(png::Transformations::normalize_to_color8() | png::Transformations::ALPHA);
        let mut r = d.read_info()?;
        let (w, h) = (r.info().width as usize, r.info().height as usize);
        anyhow::ensure!((1..=1024).contains(&w) && (1..=1024).contains(&h), "the picture is too large");
        let mut b = vec![0; r.output_buffer_size().unwrap_or(0)];
        let f = r.next_frame(&mut b)?;
        let step = f.color_type.samples();
        let side = w.max(h);
        let mut p = Picture { side, cells: vec![[0; 4]; side * side] };
        let (left, top) = ((side - w) / 2, (side - h) / 2);
        for (y, row) in b[..f.buffer_size()].chunks(f.line_size).enumerate() {
            for (x, c) in row.chunks_exact(step).take(w).enumerate() {
                p.cells[(top + y) * side + left + x] = match *c {
                    [r, g, b, a] => [r, g, b, a],
                    [v, a] => [v, v, v, a],
                    _ => anyhow::bail!("the picture is damaged"),
                };
            }
        }
        Ok(p)
    }

    /// An image with sides of `size`: rows from the top, BGRA pixels.
    pub fn bgra(&self, size: usize) -> Vec<u8> {
        const SUB: usize = 8;
        let at = |p: usize, s: usize| ((p * SUB + s) * 2 + 1) * self.side / (size * SUB * 2);
        let mut out = Vec::with_capacity(size * size * 4);
        for i in 0..size * size {
            let (mut sum, mut n) = ([0usize; 3], 0);
            for s in 0..SUB * SUB {
                let c = self.cells[at(i / size, s / SUB) * self.side + at(i % size, s % SUB)];
                n += c[3] as usize;
                (0..3).for_each(|k| sum[k] += c[k] as usize * c[3] as usize);
            }
            let c = |k: usize| sum[k].checked_div(n).unwrap_or(0) as u8;
            out.extend([c(2), c(1), c(0), (n / (SUB * SUB)) as u8]);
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
        for f in ["ok", "bad"] {
            let g = grid(f);
            assert!(g.len() == 6 && g.iter().all(|r| r.len() == 12), "{f}");
        }
        assert!(icon(16).bgra(16).chunks(4).any(|p| p == [0xd0, 0xff, 0xd9, 255]), "the eyes are visible in the smallest one too");
        assert_eq!((icon(32).bgra(32)[3], icon(32).bgra(256).len()), (0, 256 * 256 * 4));
    }

    #[test]
    fn avatars_differ() {
        let a = |s: &str| avatar(s).cells;
        assert!(a("zz") == a("000000000000000000000000"));
        assert!(a("000000000000000000000001") != a("000000000000000000000000") && a("ff0000000000000000000000") != a("000000000000000000000000"));
        // The hair is symmetric.
        for row in a("5ac31f00aa5b77e19c420102").chunks(22) {
            assert!(row.iter().eq(row.iter().rev()));
        }
    }

    #[cfg(feature = "desktop")]
    #[test]
    fn png_files_are_read() {
        let file = |w: u32, h: u32, color, data: &[u8]| {
            let mut b = Vec::new();
            let mut e = png::Encoder::new(&mut b, w, h);
            e.set_color(color);
            e.write_header().unwrap().write_image_data(data).unwrap();
            b
        };
        let p = Picture::from_png(&file(2, 1, png::ColorType::Rgba, &[1, 2, 3, 4, 5, 6, 7, 255])).unwrap();
        assert_eq!((p.side, p.cells), (2, vec![[1, 2, 3, 4], [5, 6, 7, 255], [0; 4], [0; 4]]));
        assert_eq!(Picture::from_png(&file(1, 1, png::ColorType::Rgb, &[9, 8, 7])).unwrap().cells, [[9, 8, 7, 255]]);
        assert_eq!(Picture::from_png(&file(1, 1, png::ColorType::Grayscale, &[9])).unwrap().cells, [[9, 9, 9, 255]]);
        assert!(Picture::from_png(b"\x89PNG").is_err());
        let half = Picture { side: 2, cells: vec![[200, 0, 0, 255], [0; 4], [0; 4], [200, 0, 0, 255]] };
        assert_eq!(half.resized(1).cells, [[200, 0, 0, 127]]);
    }
}
