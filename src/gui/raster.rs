//! Draws the triangles egui makes into memory. The windows are simple and seldom change, so the processor is enough:
//! no graphics driver has to work, which matters in virtual machines and on remote desktops.
use egui::epaint::{ClippedPrimitive, ImageData, Primitive, Vertex};
use egui::{Color32, Rect, TextureId, TexturesDelta};
use std::collections::HashMap;

/// Images uploaded by egui, mainly the letters.
#[derive(Default)]
pub struct Textures(HashMap<TextureId, Texture>);

struct Texture {
    size: [usize; 2],
    px: Vec<Color32>,
}

impl Textures {
    /// Takes new images over. To be called before drawing.
    pub fn load(&mut self, d: &mut TexturesDelta) {
        for (id, parts) in d.set.drain() {
            for part in &parts {
                let ImageData::Color(image) = &part.image;
                match part.pos {
                    None => drop(self.0.insert(id, Texture { size: image.resolution(), px: image.pixels().to_vec() })),
                    Some([x, y]) => {
                        let Some(t) = self.0.get_mut(&id) else { continue };
                        let w = image.width();
                        for (i, row) in image.pixels().chunks(w).enumerate() {
                            let at = (y + i) * t.size[0] + x;
                            t.px[at..at + w].copy_from_slice(row);
                        }
                    }
                }
            }
        }
    }

    /// To be called after drawing.
    pub fn free(&mut self, d: &mut TexturesDelta) {
        d.free.drain().for_each(|id| drop(self.0.remove(&id)));
    }
}

/// Fills `out`, an image of `w` × `h` pixels 0x00RRGGBB, with `back` and the drawing.
pub fn draw(out: &mut [u32], w: usize, h: usize, scale: f32, back: Color32, all: &[ClippedPrimitive], textures: &Textures) {
    out.fill(pack(back.r(), back.g(), back.b()));
    let mut canvas = Canvas { out, w, h, scale };
    for p in all {
        let Primitive::Mesh(m) = &p.primitive else { continue };
        let Some(t) = textures.0.get(&m.texture_id) else { continue };
        let clip = canvas.pixels(p.clip_rect);
        for i in m.indices.chunks_exact(3) {
            canvas.triangle([&m.vertices[i[0] as usize], &m.vertices[i[1] as usize], &m.vertices[i[2] as usize]], clip, t);
        }
    }
}

fn pack(r: u8, g: u8, b: u8) -> u32 {
    (r as u32) << 16 | (g as u32) << 8 | b as u32
}

struct Canvas<'a> {
    out: &'a mut [u32],
    w: usize,
    h: usize,
    scale: f32,
}

/// Parts of a pixel in which corners are measured. Whole numbers make neighbouring triangles meet exactly.
const SUB: i64 = 256;

impl Canvas<'_> {
    /// Left, top, right, bottom.
    fn pixels(&self, r: Rect) -> [i64; 4] {
        let at = |v: f32, max: usize| ((v * self.scale).round() as i64).clamp(0, max as i64);
        [at(r.min.x, self.w), at(r.min.y, self.h), at(r.max.x, self.w), at(r.max.y, self.h)]
    }

    fn triangle(&mut self, mut v: [&Vertex; 3], clip: [i64; 4], t: &Texture) {
        let place = |v: &Vertex| [(v.pos.x * self.scale * SUB as f32).round() as i64, (v.pos.y * self.scale * SUB as f32).round() as i64];
        let mut p = v.map(place);
        let cross = |a: [i64; 2], b: [i64; 2], c: [i64; 2]| (b[0] - a[0]) * (c[1] - a[1]) - (b[1] - a[1]) * (c[0] - a[0]);
        let mut area = cross(p[0], p[1], p[2]);
        if area == 0 {
            return;
        }
        if area < 0 {
            v.swap(1, 2);
            p.swap(1, 2);
            area = -area;
        }
        let edge = |i: usize, far: fn(i64, i64) -> i64| p.iter().map(|q| q[i]).reduce(far).unwrap_or(0);
        let (x0, x1) = ((edge(0, i64::min) / SUB).max(clip[0]), (edge(0, i64::max) / SUB + 1).min(clip[2]));
        let (y0, y1) = ((edge(1, i64::min) / SUB).max(clip[1]), (edge(1, i64::max) / SUB + 1).min(clip[3]));
        if x0 >= x1 || y0 >= y1 {
            return;
        }
        // For every corner: the value of the opposite edge at a point, and how it changes one pixel further. A pixel
        // exactly on an edge belongs to the triangle on its right or below it, never to both.
        let sides: [(i64, i64, i64); 3] = std::array::from_fn(|i| {
            let (a, b) = (p[(i + 1) % 3], p[(i + 2) % 3]);
            let own = b[1] < a[1] || b[1] == a[1] && b[0] > a[0];
            let start = cross(a, b, [x0 * SUB + SUB / 2, y0 * SUB + SUB / 2]) - !own as i64;
            (start, -(b[1] - a[1]) * SUB, (b[0] - a[0]) * SUB)
        });
        let colors = v.map(|v| v.color.to_array().map(f32::from));
        let same_color = v[0].color == v[1].color && v[1].color == v[2].color;
        let same_place = v[0].uv == v[1].uv && v[1].uv == v[2].uv;
        let look = |u: f32, w: f32| {
            let at = |x: f32, n: usize| ((x * n as f32) as usize).min(n - 1);
            t.px[at(w, t.size[1]) * t.size[0] + at(u, t.size[0])]
        };
        let flat = (same_color && same_place).then(|| mix(colors[0], look(v[0].uv.x, v[0].uv.y)));
        let unit = 1.0 / area as f32;
        for y in y0..y1 {
            let mut e = sides.map(|s| s.0 + s.2 * (y - y0));
            let row = &mut self.out[y as usize * self.w + x0 as usize..][..(x1 - x0) as usize];
            let mut inside = false;
            for out in row {
                if e[0] | e[1] | e[2] >= 0 {
                    inside = true;
                    let color = flat.unwrap_or_else(|| {
                        let k = e.map(|e| e as f32 * unit);
                        let sum = |f: &dyn Fn(usize) -> f32| f(0) * k[0] + f(1) * k[1] + f(2) * k[2];
                        let c = if same_color { colors[0] } else { std::array::from_fn(|i| sum(&|n| colors[n][i])) };
                        mix(c, if same_place { look(v[0].uv.x, v[0].uv.y) } else { look(sum(&|n| v[n].uv.x), sum(&|n| v[n].uv.y)) })
                    });
                    *out = over(color, *out);
                } else if inside {
                    break; // a triangle has no holes
                }
                (0..3).for_each(|i| e[i] += sides[i].1);
            }
        }
    }
}

/// The colour of a corner times the colour of the image, both already multiplied by their opacity.
fn mix(a: [f32; 4], b: Color32) -> [u32; 4] {
    let b = b.to_array();
    std::array::from_fn(|i| (a[i] * b[i] as f32 / 255.0 + 0.5) as u32)
}

fn over([r, g, b, a]: [u32; 4], under: u32) -> u32 {
    if a >= 255 {
        return r.min(255) << 16 | g.min(255) << 8 | b.min(255);
    }
    let part = |c: u32, shift: u32| (c + ((under >> shift & 255) * (255 - a) + 127) / 255).min(255) << shift;
    part(r, 16) | part(g, 8) | part(b, 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{pos2, Mesh};

    /// Two halves of a half-transparent square: the pixels on the diagonal must not be painted twice or missed.
    #[test]
    fn halves_meet_exactly() {
        let mut m = Mesh::default();
        m.add_colored_rect(Rect::from_min_max(pos2(1.0, 1.0), pos2(9.0, 6.0)), Color32::from_rgba_premultiplied(100, 0, 0, 128));
        let mut t = Textures::default();
        t.0.insert(TextureId::default(), Texture { size: [1, 1], px: vec![Color32::WHITE] });
        let mut out = vec![0; 100];
        draw(&mut out, 10, 10, 1.0, Color32::from_rgb(0, 200, 0), &[ClippedPrimitive { clip_rect: Rect::from_min_max(pos2(0.0, 0.0), pos2(8.0, 10.0)), primitive: Primitive::Mesh(m) }], &t);
        for (i, p) in out.iter().enumerate() {
            let inside = (1..8).contains(&(i % 10)) && (1..6).contains(&(i / 10));
            assert_eq!(*p, if inside { 100 << 16 | 100 << 8 } else { 200 << 8 }, "{i}");
        }
    }
}
