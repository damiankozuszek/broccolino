//! Languages. The source texts are English; a file in `src/lang` maps them to another language. A text missing from it
//! stays English, so a translation may be incomplete and nothing breaks.
//!
//! Messages are written in the code in the ordinary way, e.g. `bail!("no connection with {server}")`, and are
//! translated only when shown. Then the finished text is matched with the pattern `no connection with {}`.
//!
//! A new language: a file next to `pl.json` and an entry in [`FILES`].
use serde::Deserialize;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::sync::LazyLock;

const FILES: &[(&str, &str)] = &[
    ("cs", include_str!("lang/cs.json")),
    ("de", include_str!("lang/de.json")),
    ("es", include_str!("lang/es.json")),
    ("fr", include_str!("lang/fr.json")),
    ("it", include_str!("lang/it.json")),
    ("nl", include_str!("lang/nl.json")),
    ("pl", include_str!("lang/pl.json")),
    ("pt", include_str!("lang/pt.json")),
    ("ro", include_str!("lang/ro.json")),
    ("sk", include_str!("lang/sk.json")),
    ("sv", include_str!("lang/sv.json")),
    ("tr", include_str!("lang/tr.json")),
    ("uk", include_str!("lang/uk.json")),
    ("ja", include_str!("lang/ja.json")),
    ("zh", include_str!("lang/zh.json")),
];

#[derive(Deserialize)]
struct Catalog {
    /// The name of the language in that language.
    name: String,
    /// Texts of the web panel, sent to the browser. The programs use them too where they say the same.
    panel: serde_json::Map<String, serde_json::Value>,
    /// Texts of the search bar and the commands in the text editor.
    editor: serde_json::Map<String, serde_json::Value>,
    /// Texts of the programs and errors of the server.
    app: HashMap<String, String>,
}

struct Table {
    code: &'static str,
    catalog: Catalog,
    /// Texts with gaps: the pieces between them and the translation, the longest first.
    patterns: Vec<(Vec<String>, String)>,
}

static TABLES: LazyLock<Vec<Table>> = LazyLock::new(|| {
    let table = |&(code, json): &(&'static str, &str)| {
        let catalog: Catalog = serde_json::from_str(json).expect("damaged translation file");
        let gaps = catalog.app.iter().filter(|(k, _)| k.contains("{}") && !k.contains('|'));
        let mut patterns: Vec<(Vec<String>, String)> = gaps.map(|(k, v)| (k.split("{}").map(str::to_string).collect(), v.clone())).collect();
        patterns.sort_by_key(|(p, _)| std::cmp::Reverse(p.iter().map(String::len).sum::<usize>()));
        Table { code, catalog, patterns }
    };
    FILES.iter().map(table).collect()
});

/// The language of this program, as opposed to the languages of the people a server answers.
static OWN: AtomicUsize = AtomicUsize::new(usize::MAX);

/// A language: 0 is English, then the entries of [`FILES`].
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Lang(usize);

impl Lang {
    pub const ENGLISH: Lang = Lang(0);

    pub fn all() -> impl Iterator<Item = Lang> {
        (0..=FILES.len()).map(Lang)
    }

    pub fn code(self) -> &'static str {
        self.table().map_or("en", |t| t.code)
    }

    /// The name of the language in that language.
    pub fn name(self) -> &'static str {
        self.table().map_or("English", |t| &t.catalog.name)
    }

    fn table(self) -> Option<&'static Table> {
        self.0.checked_sub(1).map(|i| &TABLES[i])
    }

    /// `pl`, `pl-PL`, `pl_PL.UTF-8`.
    pub fn from_code(code: &str) -> Option<Lang> {
        let main = code.trim().split(['-', '_', '.', '@']).next()?;
        Lang::all().find(|l| l.code().eq_ignore_ascii_case(main))
    }

    /// The best language for an `Accept-Language` header.
    pub fn from_header(accept: &str) -> Lang {
        let mut wanted: Vec<(f32, Lang)> = accept.split(',').filter_map(|part| {
            let (code, q) = part.split_once(';').unwrap_or((part, ""));
            let q = q.trim().strip_prefix("q=").and_then(|q| q.parse().ok()).unwrap_or(1.0);
            Some((q, Lang::from_code(code)?)).filter(|x| x.0 > 0.0)
        }).collect();
        wanted.sort_by(|a, b| b.0.total_cmp(&a.0));
        wanted.first().map_or(Lang::ENGLISH, |x| x.1)
    }

    /// The language of the system the program runs on.
    pub fn from_system() -> Lang {
        sys_locale::get_locales().find_map(|l| Lang::from_code(&l)).unwrap_or_default()
    }

    /// The language of this program: the chosen one, or that of the system.
    pub fn own() -> Lang {
        match OWN.load(Relaxed) {
            usize::MAX => {
                let l = Lang::from_system();
                l.make_own();
                l
            }
            n => Lang(n),
        }
    }

    pub fn make_own(self) {
        OWN.store(self.0, Relaxed);
    }

    /// Translates a finished text, also one with values already inside.
    pub fn tr(self, text: &str) -> String {
        self.table().and_then(|t| t.find(text)).unwrap_or_else(|| text.to_string())
    }

    /// Translates a text with gaps and puts the values into them.
    pub fn fill(self, text: &str, values: &[&str]) -> String {
        put(&self.tr(text), &values.iter().map(|v| v.to_string()).collect::<Vec<_>>())
    }

    /// Translates an error together with its causes.
    pub fn error(self, e: &anyhow::Error) -> String {
        e.chain().map(|e| self.tr(&e.to_string())).collect::<Vec<_>>().join(": ")
    }

    /// The sign before the fraction of a number.
    pub fn comma(self) -> &'static str {
        if matches!(self.code(), "en" | "zh" | "ja") { "." } else { "," }
    }

    /// The form for a number: `"{} file|{} files"`. Languages with three forms have them in the order of `Intl.PluralRules`
    /// in the browser: one, few, the rest.
    pub fn count(self, text: &str, n: u64) -> String {
        let own = self.table().and_then(|t| t.exact(text)).unwrap_or(text);
        let forms: Vec<&str> = own.split('|').collect();
        let (ten, hundred) = (n % 10, n % 100);
        let few = (2..=4).contains(&ten) && !(12..=14).contains(&hundred);
        let i = match self.code() {
            "fr" | "pt" if n == 0 => 0,
            "uk" if ten == 1 && hundred != 11 => 0,
            "pl" if n != 1 && few => 1,
            "uk" if few => 1,
            "cs" | "sk" if (2..=4).contains(&n) => 1,
            "ro" if n == 0 || (n != 1 && (1..20).contains(&hundred)) => 1,
            _ if n == 1 => 0,
            _ => usize::MAX,
        };
        forms[i.min(forms.len() - 1)].replacen("{}", &n.to_string(), 1)
    }

    /// The name under which a change was saved. Versions before 0.6 stored some of them in Polish.
    pub fn device(self, name: &str) -> String {
        let (first, rest) = name.split_once(" · ").map_or((name, None), |(a, b)| (a, Some(b)));
        let first = match first {
            "Web panel" | "Panel WWW" => self.tr("Web panel"),
            "Public link" | "Link publiczny" => self.tr("Public link"),
            "sharing" | "udostępnianie" => self.tr("sharing"),
            "server" | "serwer" => self.tr("server"),
            _ => return name.to_string(),
        };
        rest.map_or(first.clone(), |r| format!("{first} · {r}"))
    }

    /// The beginning of the script with the texts of the panel.
    pub fn script(self) -> String {
        let names: serde_json::Map<_, _> = Lang::all().map(|l| (l.code().to_string(), l.name().into())).collect();
        let none = serde_json::Map::new();
        let (texts, editor) = self.table().map_or((&none, &none), |t| (&t.catalog.panel, &t.catalog.editor));
        let json = |v| serde_json::to_string(v).expect("texts are valid JSON");
        format!("\"use strict\";\nconst LANG = \"{}\", LANGS = {}, TEXTS = {}, EDITOR = {};\n", self.code(), json(&names), json(texts), json(editor))
    }
}

/// These four are for texts of this program, in its own language.
pub fn tr(text: &str) -> String {
    Lang::own().tr(text)
}

pub fn fill(text: &str, values: &[&str]) -> String {
    Lang::own().fill(text, values)
}

pub fn count(text: &str, n: u64) -> String {
    Lang::own().count(text, n)
}

pub fn error(e: &anyhow::Error) -> String {
    Lang::own().error(e)
}

impl Table {
    fn exact(&self, text: &str) -> Option<&str> {
        self.catalog.app.get(text).map(String::as_str).or_else(|| self.catalog.panel.get(text)?.as_str())
    }

    fn find(&self, text: &str) -> Option<String> {
        if let Some(t) = self.exact(text) {
            return Some(t.to_string());
        }
        // Causes joined into one text.
        let joined = text.match_indices(": ").find_map(|(i, _)| {
            let (head, tail) = (&text[..i], &text[i + 2..]);
            let own = self.find(head)?;
            Some(format!("{own}: {}", self.find(tail).unwrap_or_else(|| tail.to_string())))
        });
        if joined.is_some() {
            return joined;
        }
        for (pieces, own) in &self.patterns {
            if let Some(values) = fit(pieces, text) {
                // A value after a colon is a message too, e.g. in "server: {e}". Others are names and numbers.
                let values: Vec<String> = values.iter().zip(pieces).map(|(v, before)| {
                    if before.ends_with(": ") { self.find(v) } else { None }.unwrap_or_else(|| v.to_string())
                }).collect();
                return Some(put(own, &values));
            }
        }
        None
    }
}

/// The values in the gaps between `pieces`, if the text fits them.
fn fit<'a>(pieces: &[String], text: &'a str) -> Option<Vec<&'a str>> {
    let (first, rest) = pieces.split_first()?;
    let (last, middle) = rest.split_last()?;
    let mut left = text.strip_prefix(first.as_str())?;
    let mut out = Vec::new();
    for m in middle {
        let i = left.find(m.as_str())?;
        out.push(&left[..i]);
        left = &left[i + m.len()..];
    }
    out.push(left.strip_suffix(last.as_str())?);
    Some(out)
}

/// Puts the values into `{}` in order, or into `{0}`, `{1}` where the language needs another one.
pub(crate) fn put(text: &str, values: &[String]) -> String {
    let (mut out, mut left, mut next) = (String::new(), text, 0);
    while let Some((before, rest)) = left.split_once('{') {
        out.push_str(before);
        let Some((n, after)) = rest.split_once('}') else { break };
        let i = n.parse().unwrap_or(next);
        next = i + 1;
        out.push_str(values.get(i).map_or("", String::as_str));
        left = after;
    }
    out + left
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pl() -> Lang {
        Lang::from_code("pl_PL.UTF-8").unwrap()
    }

    #[test]
    fn finds_the_language() {
        assert_eq!(Lang::from_header("eo-XX,eo;q=0.9,pl;q=0.8,en;q=0.7"), pl());
        assert_eq!(Lang::from_header("en-US,en;q=0.9,pl;q=0.8"), Lang::ENGLISH);
        assert_eq!(Lang::from_header("pl;q=0, xx"), Lang::ENGLISH);
        assert_eq!(Lang::from_header(""), Lang::ENGLISH);
    }

    #[test]
    fn translates_finished_texts() {
        assert_eq!(pl().tr("this file has no version 7"), "ten plik nie ma wersji 7");
        assert_eq!(pl().tr("server: this file has no version 7"), "serwer: ten plik nie ma wersji 7");
        assert_eq!(pl().tr("the folder \"sign in\" is no longer there"), "nie ma już folderu „sign in”");
        assert_eq!(pl().tr("something unknown {}"), "something unknown {}");
        assert_eq!(Lang::ENGLISH.tr("sign in"), "sign in");
        let e = anyhow::anyhow!("wrong key").context("no connection with example.com");
        assert_eq!(pl().error(&e), "brak połączenia z example.com: zły klucz");
        assert_eq!(pl().tr(&format!("{e:#}")), "brak połączenia z example.com: zły klucz");
        assert_eq!(pl().device("Panel WWW · Ada"), "Panel WWW · Ada");
        assert_eq!(Lang::ENGLISH.device("Panel WWW · Ada"), "Web panel · Ada");
    }

    #[test]
    fn counts() {
        let n = |n| pl().count("{} file|{} files", n);
        assert_eq!([n(1), n(3), n(12), n(22), n(25)], ["1 plik", "3 pliki", "12 plików", "22 pliki", "25 plików"]);
        assert_eq!(Lang::ENGLISH.count("{} file|{} files", 2), "2 files");
        let all = |code: &str| [0, 1, 2, 21, 25, 101].map(|n| Lang::from_code(code).unwrap().count("{} day|{} days", n)).join(", ");
        assert_eq!(all("fr"), "0 jour, 1 jour, 2 jours, 21 jours, 25 jours, 101 jours");
        assert_eq!(all("cs"), "0 dní, 1 den, 2 dny, 21 dní, 25 dní, 101 dní");
        assert_eq!(all("uk"), "0 днів, 1 день, 2 дні, 21 день, 25 днів, 101 день");
        assert_eq!(all("ro"), "0 zile, 1 zi, 2 zile, 21 de zile, 25 de zile, 101 zile");
        assert_eq!(all("ja"), "0 日, 1 日, 2 日, 21 日, 25 日, 101 日");
    }

    /// Literals right after one of `calls`, with `{name}` replaced by `{}`.
    fn texts(source: &str, calls: &[&str]) -> Vec<String> {
        let mut out = Vec::new();
        for call in calls {
            for (i, _) in source.match_indices(call) {
                // `push_str(` is not `tr(`.
                if call.starts_with(char::is_alphabetic) && source[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let Some(start) = source[i + call.len()..].trim_start().strip_prefix('"') else { continue };
                let (mut text, mut chars) = (String::new(), start.chars());
                while let Some(c) = chars.next() {
                    match c {
                        '"' => break,
                        '\\' => match chars.next() {
                            Some('n') => text.push('\n'),
                            Some(c) => text.push(c),
                            None => break,
                        },
                        '{' => text.push_str(if chars.by_ref().take_while(|c| *c != '}').count() < 99 { "{}" } else { "" }),
                        c => text.push(c),
                    }
                }
                out.push(text);
            }
        }
        out
    }

    fn sources(dir: &str, end: &str, out: &mut Vec<String>) {
        for e in std::fs::read_dir(dir).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                sources(p.to_str().unwrap(), end, out);
            } else if p.to_str().unwrap().ends_with(end) {
                let s = std::fs::read_to_string(&p).unwrap();
                out.push(s.split("#[cfg(test)]").next().unwrap().to_string());
            }
        }
    }

    /// Every text has a translation, and every translation has the same number of gaps.
    #[test]
    fn translations_are_complete() {
        let root = concat!(env!("CARGO_MANIFEST_DIR"), "/src");
        let (mut js, mut rs) = (Vec::new(), Vec::new());
        sources(&format!("{root}/server/panel"), ".js", &mut js);
        sources(root, ".rs", &mut rs);
        for t in TABLES.iter() {
            let mut missing = Vec::new();
            for text in js.iter().flat_map(|s| texts(s, &["T(", "Tn("])) {
                if !t.catalog.panel.contains_key(&text) {
                    missing.push(text);
                }
            }
            let calls = ["bail!(", "anyhow!(", ".context(", "refuse(400, ", "refuse(401, ", "refuse(403, ", "refuse(404, ", "refuse(409, ", "refuse(410, ", "refuse(413, ", "refuse(422, ", "refuse(429, ", "refuse(500, ", "refuse(503, ", "refuse(507, ", "tr(", "fill(", "count("];
            for text in rs.iter().flat_map(|s| texts(s, &calls)) {
                if text.chars().any(char::is_alphabetic) && t.exact(&text).is_none() {
                    missing.push(text);
                }
            }
            missing.sort();
            missing.dedup();
            assert!(missing.is_empty(), "{}: no translation of {missing:#?}", t.code);
            let panel = t.catalog.panel.iter().map(|(k, v)| (k.as_str(), v.as_str().unwrap()));
            for (k, v) in panel.chain(t.catalog.app.iter().map(|(k, v)| (k.as_str(), v.as_str()))) {
                let gaps = k.split('|').next().unwrap().matches('{').count();
                assert!(v.split('|').all(|f| f.matches('{').count() == gaps), "{}: gaps differ in {k:?}", t.code);
            }
        }
    }
}
