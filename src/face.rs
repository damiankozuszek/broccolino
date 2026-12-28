//! A broccoli made of characters and colours in the terminal. Outside a terminal (a file, a script) plain text
//! remains.
use std::io::IsTerminal;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mood {
    Happy,
    Asleep,
    Conflict,
    Trouble,
}

const LEAF: &str = "\x1b[38;2;95;203;112m";
const STEM: &str = "\x1b[38;2;197;232;165m";
const TEXT: &str = "\x1b[38;2;126;224;138m";
const RED: &str = "\x1b[38;2;255;123;107m";
const END: &str = "\x1b[0m";

/// The crown scaled down from the big broccoli of the sign-in page. The colour depends on the character: the
/// denser, the darker.
const CROWN: [&str; 6] = [
    "       ocOoc8       ",
    "    coO°oO0cO008c   ",
    "  coO°oO08co°O0O8%8 ",
    " cO°oO08%cO°oO08%@8%",
    " 8OO088%8O0O08%@8@%8",
    "   8%@8%%888%%@8%%  ",
];

fn stem(mood: Mood) -> [String; 4] {
    let (eye, mouth, l, r) = match mood {
        Mood::Happy => ('^', "\\/", " \\__", "__/ "),
        Mood::Asleep => ('-', "__", "  __", "__  "),
        Mood::Conflict => ('O', "~~", "  __", "__  "),
        Mood::Trouble => ('x', "/\\", "  __", "__  "),
    };
    [
        format!("     | {eye}    {eye} |     "),
        format!(" {l}|   {mouth}   |{r} "),
        "     '--.  .--'     ".into(),
        "      (_|  |_)      ".into(),
    ]
}

/// One line of the crown in shades of green.
fn shaded(row: &str) -> String {
    let (mut out, mut last) = (String::new(), "");
    for c in row.chars() {
        let color = match c {
            '@' | '%' => "\x1b[38;2;35;122;59m",
            '8' | 'c' => "\x1b[38;2;63;174;85m",
            '°' | 'o' => "\x1b[38;2;169;240;164m",
            _ => LEAF,
        };
        if c != ' ' && color != last {
            out += color;
            last = color;
        }
        out.push(c);
    }
    out
}

/// A broccoli with text next to it. Long lines go below it, because wrapped ones would break the drawing.
fn picture(mood: Mood, text: &str) -> String {
    let (low, ink) = if mood == Mood::Trouble { (RED, RED) } else { (STEM, TEXT) };
    let lines: Vec<&str> = text.lines().collect();
    let beside = lines.len() <= 4 && lines.iter().all(|l| l.chars().count() <= 60);
    let mut out = String::from("\n");
    let crown = CROWN.iter().map(|r| shaded(r));
    for (i, row) in crown.chain(stem(mood).map(|r| format!("{low}{r}"))).enumerate() {
        let side = i.checked_sub(5).and_then(|i| lines.get(i)).filter(|_| beside);
        out += &format!(" {row}{END}{}\n", side.map_or(String::new(), |t| format!("  {ink}{t}{END}")));
    }
    out.push('\n');
    if !beside {
        lines.iter().for_each(|l| out += &format!("{ink}{l}{END}\n"));
    }
    out
}

/// A message with a broccoli.
pub fn say(mood: Mood, text: &str) {
    if std::io::stdout().is_terminal() {
        anstream::print!("{}", picture(mood, text));
    } else {
        println!("{text}");
    }
}

/// An ordinary line in the text colour.
pub fn line(text: &str) {
    anstream::println!("{TEXT}{text}{END}");
}

/// An error that ends the command.
pub fn fail(text: &str) {
    if std::io::stderr().is_terminal() {
        anstream::eprint!("{}", picture(Mood::Trouble, text));
    } else {
        eprintln!("Error: {text}");
    }
}

/// An error after which the program keeps running.
pub fn warn(text: &str) {
    anstream::eprintln!("{RED}{text}{END}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_keeps_its_shape() {
        for m in [Mood::Happy, Mood::Asleep, Mood::Conflict, Mood::Trouble] {
            assert!(stem(m).iter().all(|r| r.chars().count() == 20), "{m:?}");
        }
        let plain = |t: &str| anstream::adapter::strip_str(&picture(Mood::Happy, t)).to_string();
        assert!(CROWN.iter().all(|r| r.chars().count() == 20));
        assert!(plain("a\nb").contains("   8%@8%%888%%@8%%    a\n      | ^    ^ |       b\n"));
        assert!(plain(&"x".repeat(70)).ends_with(&format!("(_|  |_)      \n\n{}\n", "x".repeat(70))));
    }
}
