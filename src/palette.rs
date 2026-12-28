//! Colours of the panel and the windows made from the ones an administrator chose. The original green ones keep their
//! lightness and get another hue, so every text stays as readable as it was. The calculations use the OKLCH colour
//! space, in which equal lightness looks equal for every hue.

pub type Rgb = [u8; 3];

/// What a colour is made from.
#[derive(Clone, Copy, PartialEq)]
enum Origin {
    /// The main colour: buttons, links, folders.
    Main,
    /// The second one: the background and lines.
    Tint,
    /// Text on the background, made from the second one too.
    Text,
}
use Origin::*;

/// The names of the CSS variables with their values in the dark and the light theme, as in `app.css`.
const COLORS: &[(&str, Origin, Rgb, Rgb)] = &[
    ("bg", Tint, [0x0b, 0x12, 0x0d], [0xf3, 0xf7, 0xf0]),
    ("card", Tint, [0x12, 0x1c, 0x15], [0xff, 0xff, 0xff]),
    ("raised", Tint, [0x16, 0x23, 0x1a], [0xff, 0xff, 0xff]),
    ("hover", Tint, [0x18, 0x26, 0x1c], [0xe6, 0xef, 0xe3]),
    ("chosen", Tint, [0x1e, 0x32, 0x25], [0xd8, 0xe6, 0xd4]),
    ("line", Tint, [0x26, 0x38, 0x2b], [0xd3, 0xdf, 0xd1]),
    ("ink", Text, [0x7e, 0xe0, 0x8a], [0x1f, 0x5c, 0x30]),
    ("stem", Text, [0xc5, 0xe8, 0xa5], [0x12, 0x3d, 0x1d]),
    ("soft", Text, [0x8f, 0xb2, 0x96], [0x52, 0x69, 0x5a]),
    ("green", Main, [0x7e, 0xe0, 0x8a], [0x1c, 0x74, 0x34]),
    ("leaf", Main, [0x5f, 0xcb, 0x70], [0x2c, 0x91, 0x45]),
    ("mid", Main, [0x3f, 0xae, 0x55], [0x4c, 0x9a, 0x5f]),
    ("shade", Main, [0x23, 0x7a, 0x3b], [0x14, 0x59, 0x2a]),
];
/// How vivid the original green is; a paler colour makes everything paler.
const VIVID: f64 = 0.16;

fn linear(c: u8) -> f64 {
    let c = c as f64 / 255.0;
    if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) }
}

/// Lightness, chroma and hue.
fn to_lch(c: Rgb) -> [f64; 3] {
    let [r, g, b] = c.map(linear);
    let l = (0.4122214708 * r + 0.5363325363 * g + 0.0514459929 * b).cbrt();
    let m = (0.2119034982 * r + 0.6806995451 * g + 0.1073969566 * b).cbrt();
    let s = (0.0883024619 * r + 0.2817188376 * g + 0.6299787005 * b).cbrt();
    let light = 0.2104542553 * l + 0.7936177850 * m - 0.0040720468 * s;
    let a = 1.9779984951 * l - 2.4285922050 * m + 0.4505937099 * s;
    let b = 0.0259040371 * l + 0.7827717662 * m - 0.8086757660 * s;
    [light, a.hypot(b), b.atan2(a)]
}

/// The nearest colour a screen can show, by taking away vividness only.
fn from_lch([light, chroma, hue]: [f64; 3]) -> Rgb {
    let mut c = chroma;
    loop {
        let (a, b) = (c * hue.cos(), c * hue.sin());
        let l = (light + 0.3963377774 * a + 0.2158037573 * b).powi(3);
        let m = (light - 0.1055613458 * a - 0.0638541728 * b).powi(3);
        let s = (light - 0.0894841775 * a - 1.2914855480 * b).powi(3);
        let rgb = [4.0767416621 * l - 3.3077115913 * m + 0.2309699292 * s, -1.2684380046 * l + 2.6097574011 * m - 0.3413193965 * s, -0.0041960863 * l - 0.7034186147 * m + 1.7076147010 * s];
        if c <= 0.001 || rgb.iter().all(|v| (-0.0005..=1.0005).contains(v)) {
            return rgb.map(|v| {
                let v = v.clamp(0.0, 1.0);
                (if v <= 0.0031308 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 } * 255.0).round() as u8
            });
        }
        c -= 0.002;
    }
}

/// The contrast of two colours as in WCAG, from 1 to 21.
pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let y = |c: Rgb| {
        let [r, g, b] = c.map(linear);
        0.2126 * r + 0.7152 * g + 0.0722 * b + 0.05
    };
    let (a, b) = (y(a), y(b));
    a.max(b) / a.min(b)
}

/// All the colours of a theme, by the names of the CSS variables. `fill` and `fill-on` are the main button and its text.
pub fn theme(dark: bool, main: Rgb, tint: Rgb) -> Vec<(&'static str, Rgb)> {
    let mut out: Vec<(&str, Rgb)> = Vec::new();
    for &(name, from, in_dark, in_light) in COLORS {
        let own = to_lch(if from == Main { main } else { tint });
        let [mut light, chroma, _] = to_lch(if dark { in_dark } else { in_light });
        let make = |light| from_lch([light, chroma * (own[1] / VIVID).min(1.25), own[2]]);
        let mut c = make(light);
        // Hues still differ a little in brightness.
        while (from == Text || name == "green") && contrast(c, out[0].1) < 4.6 && (0.0..=1.0).contains(&light) {
            light += if dark { 0.01 } else { -0.01 };
            c = make(light);
        }
        out.push((name, c));
    }
    let (bg, green) = (out[0].1, out.iter().find(|c| c.0 == "green").unwrap().1);
    // The chosen colour itself, unless the button would melt into the background.
    let fill = if contrast(main, bg) >= 3.0 { main } else { green };
    let on = [[255; 3], [0; 3]].into_iter().max_by(|a, b| contrast(*a, fill).total_cmp(&contrast(*b, fill))).unwrap();
    out.extend([("on", if dark { bg } else { [255; 3] }), ("fill", fill), ("fill-on", on)]);
    out
}

pub fn hex(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c[0], c[1], c[2])
}

pub fn parse(s: &str) -> Option<Rgb> {
    let s = s.strip_prefix('#').unwrap_or(s);
    if s.len() != 6 || !s.bytes().all(|b| b.is_ascii_hexdigit()) {
        return None;
    }
    let n = u32::from_str_radix(s, 16).ok()?;
    Some([(n >> 16) as u8, (n >> 8) as u8, n as u8])
}

/// Both themes as a style sheet, to be loaded after `app.css`.
pub fn css(main: Rgb, tint: Rgb) -> String {
    let part = |dark: bool, name: &str| {
        let vars: String = theme(dark, main, tint).iter().map(|(n, c)| format!("--{n}:{};", hex(*c))).collect();
        format!(":root[data-theme={name}]{{{vars}}}\n")
    };
    part(true, "dark") + &part(false, "light")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_survive_the_way_there_and_back() {
        for c in [[0, 0, 0], [255, 255, 255], [18, 52, 86], [95, 203, 112], [255, 0, 0], [0, 0, 255], [255, 255, 0]] {
            let back = from_lch(to_lch(c));
            assert!((0..3).all(|i| c[i].abs_diff(back[i]) <= 1), "{c:?} {back:?}");
        }
        assert_eq!((parse("#0a141E"), parse("0a141e"), parse("#0a1"), parse("+a141e")), (Some([10, 20, 30]), Some([10, 20, 30]), None, None));
        assert!((contrast([0; 3], [255; 3]) - 21.0).abs() < 0.01);
    }

    #[test]
    fn everything_stays_readable() {
        let steps = [0u8, 51, 102, 153, 204, 255];
        let all: Vec<Rgb> = (0..216).map(|i| [steps[i / 36], steps[i / 6 % 6], steps[i % 6]]).collect();
        for (i, main) in all.iter().enumerate() {
            for tint in [*main, [128; 3], all[(i * 7 + 3) % all.len()]] {
                for dark in [true, false] {
                    let t = theme(dark, *main, tint);
                    let of = |n: &str| t.iter().find(|x| x.0 == n).unwrap().1;
                    for (a, b, least) in [("ink", "bg", 4.5), ("stem", "bg", 4.5), ("soft", "bg", 4.5), ("green", "bg", 4.5), ("ink", "card", 4.4), ("on", "green", 4.5), ("fill-on", "fill", 4.5), ("fill", "bg", 3.0)] {
                        let c = contrast(of(a), of(b));
                        assert!(c >= least, "{main:?} {tint:?} dark {dark}: {a} on {b} has {c:.2}");
                    }
                }
            }
        }
    }

    #[test]
    fn style_sheet_has_the_names_of_the_panel() {
        let own = include_str!("server/panel/app.css");
        // Only the windows of the program have this one.
        for (name, _, dark, light) in COLORS.iter().filter(|c| c.0 != "chosen") {
            let short = |c: Rgb| if c == [255; 3] { "#fff".into() } else { hex(c) };
            assert!(own.contains(&format!("--{name}: {};", short(*dark))) && own.contains(&format!("--{name}: {};", short(*light))), "{name}");
        }
        assert!(css([0, 90, 200], [128; 3]).contains(":root[data-theme=light]{--bg:#"));
    }
}
