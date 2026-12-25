//! Brokuł ze znaków i kolory w terminalu. Poza terminalem (plik, skrypt) zostaje zwykły tekst.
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

fn rows(mood: Mood) -> [String; 7] {
    let (eyes, mouth, l, r) = match mood {
        Mood::Happy => ("^ ^", "u", '\\', '/'),
        Mood::Asleep => ("- -", "_", '|', '|'),
        Mood::Conflict => ("O O", "~", '/', '\\'),
        Mood::Trouble => ("x x", "^", '/', '\\'),
    };
    [
        "   .oOOOo.   ".into(),
        " .oO0OOO0Oo. ".into(),
        "(O0OOO0OOO0O)".into(),
        " `~|     |~` ".into(),
        format!("  {l}| {eyes} |{r}  "),
        format!("   |  {mouth}  |   "),
        "   '-----'   ".into(),
    ]
}

/// Brokuł z tekstem obok. Długie wiersze trafiają pod niego, bo zawinięte rozbiłyby rysunek.
fn picture(mood: Mood, text: &str) -> String {
    let (low, ink) = if mood == Mood::Trouble { (RED, RED) } else { (STEM, TEXT) };
    let lines: Vec<&str> = text.lines().collect();
    let beside = lines.len() <= 4 && lines.iter().all(|l| l.chars().count() <= 60);
    let mut out = String::from("\n");
    for (i, row) in rows(mood).iter().enumerate() {
        let color = if i < 3 { LEAF } else { low };
        let side = i.checked_sub(2).and_then(|i| lines.get(i)).filter(|_| beside);
        out += &format!(" {color}{row}{END}{}\n", side.map_or(String::new(), |t| format!("   {ink}{t}{END}")));
    }
    out.push('\n');
    if !beside {
        lines.iter().for_each(|l| out += &format!("{ink}{l}{END}\n"));
    }
    out
}

/// Komunikat z brokułem.
pub fn say(mood: Mood, text: &str) {
    if std::io::stdout().is_terminal() {
        anstream::print!("{}", picture(mood, text));
    } else {
        println!("{text}");
    }
}

/// Zwykły wiersz w kolorze pisma.
pub fn line(text: &str) {
    anstream::println!("{TEXT}{text}{END}");
}

/// Błąd kończący polecenie.
pub fn fail(text: &str) {
    if std::io::stderr().is_terminal() {
        anstream::eprint!("{}", picture(Mood::Trouble, text));
    } else {
        eprintln!("Error: {text}");
    }
}

/// Błąd, po którym program działa dalej.
pub fn warn(text: &str) {
    anstream::eprintln!("{RED}{text}{END}");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_keeps_its_shape() {
        for m in [Mood::Happy, Mood::Asleep, Mood::Conflict, Mood::Trouble] {
            assert!(rows(m).iter().all(|r| r.len() == 13), "{m:?}");
        }
        let plain = |t: &str| anstream::adapter::strip_str(&picture(Mood::Happy, t)).to_string();
        assert!(plain("a\nb").contains("(O0OOO0OOO0O)   a\n  `~|     |~`    b\n"));
        assert!(plain(&"x".repeat(70)).ends_with(&format!("'-----'   \n\n{}\n", "x".repeat(70))));
    }
}
