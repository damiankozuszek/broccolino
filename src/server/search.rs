//! Searching in names and in the content of text files. Without an index: it reads the files on every question, in
//! parallel and for at most `TIME`, so the result is always up to date.
use super::files::Scope;
use super::web::{refuse, Blocks, Panel, Reply};
use super::*;
use crate::util::fold;
use rayon::prelude::*;
use serde_json::{json, Value};
use std::sync::atomic::AtomicBool;

const MAX_NAMES: usize = 300;
const MAX_TEXTS: usize = 200;
/// Longer files are not searched; it is the same limit as in the editor.
const MAX_FILE: u64 = 8 << 20;
const TIME: Duration = Duration::from_secs(10);
const TEXT: &str = " md markdown mdown mkd txt log csv tsv json yaml yml toml ini conf cfg env xml html htm svg css js jsx ts tsx mjs py rs sh ps1 bat cmd sql c h cpp hpp cs java kt go php rb lua lsp tex srt vtt ics vcf eml ";

fn base(p: &str) -> &str {
    p.rsplit('/').next().unwrap()
}

/// Files the server can read. `README` or `Makefile` have no extension.
fn readable(path: &str) -> bool {
    match base(path).rsplit_once('.') {
        Some((_, x)) => TEXT.contains(&format!(" {} ", x.to_ascii_lowercase())),
        None => true,
    }
}

fn text(b: Vec<u8>) -> Option<String> {
    if let [0xff, 0xfe, rest @ ..] = &b[..] {
        let v: Vec<u16> = rest.chunks_exact(2).map(|x| u16::from_le_bytes([x[0], x[1]])).collect();
        return Some(String::from_utf16_lossy(&v));
    }
    if b[..b.len().min(8000)].contains(&0) {
        return None;
    }
    Some(String::from_utf8(b).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()))
}

/// The first line with the text searched for: the number and a fragment split into what comes before the hit, the
/// hit and the rest.
fn hit(text: &str, want: &str) -> Option<(usize, [String; 3])> {
    for (i, line) in text.lines().enumerate() {
        let low = fold(line);
        let Some(at) = low.find(want) else { continue };
        // `fold` replaces a character with a character, so a place counted in characters is the same.
        let (from, len) = (low[..at].chars().count(), want.chars().count());
        let start = from.saturating_sub(50);
        let mut c = line.chars().skip(start);
        let mut a: String = c.by_ref().take(from - start).collect();
        let b = c.by_ref().take(len).collect();
        let mut z: String = c.by_ref().take(110).collect();
        if start > 0 {
            a.insert(0, '…');
        }
        if c.next().is_some() {
            z.push('…');
        }
        return Some((i + 1, [a.trim_start().into(), b, z]));
    }
    None
}

impl Panel {
    pub(super) fn search(&self, s: &Scope, q: &str, inside: bool) -> Reply {
        let q = fold(q.trim());
        if q.chars().count() < 2 || q.len() > 400 {
            return refuse(400, "enter at least 2 characters");
        }
        if inside { self.search_text(s, &q) } else { self.search_names(s, &q) }
    }

    fn search_names(&self, s: &Scope, q: &str) -> Reply {
        let words: Vec<&str> = q.split_whitespace().collect();
        let mut v = s.space.meta.select(|p| {
            let n = fold(base(p));
            words.iter().all(|w| n.contains(w))
        })?;
        // First the names that start with the text, then shorter paths.
        v.sort_by_cached_key(|(p, _)| (!fold(base(p)).starts_with(q), p.matches('/').count(), p.to_lowercase()));
        let more = v.len() > MAX_NAMES;
        v.truncate(MAX_NAMES);
        let totals = if v.iter().any(|x| x.1.kind == Kind::Dir) { s.space.totals()? } else { Default::default() };
        let items: Vec<Value> = v.iter().map(|(p, c)| {
            if c.kind == Kind::Dir {
                let t = totals.get(p).copied().unwrap_or_default();
                json!({ "path": p, "dir": true, "size": t.bytes, "files": t.files, "time": t.time })
            } else {
                json!({ "path": p, "dir": false, "size": c.size, "time": c.mtime.div_euclid(1_000_000_000) })
            }
        }).collect();
        Ok(json!({ "items": items, "more": more }))
    }

    fn search_text(&self, s: &Scope, q: &str) -> Reply {
        // One at a time: several such searches at once would only slow the synchronization down.
        let _one = self.searching.lock().unwrap_or_else(|e| e.into_inner());
        let start = Instant::now();
        let mut v = s.space.meta.select(readable)?;
        v.retain(|x| x.1.kind == Kind::File && x.1.size > 0 && x.1.size <= MAX_FILE);
        v.sort_by_key(|x| std::cmp::Reverse(x.1.mtime)); // when time runs out, the newest ones have been checked already
        self.sh.store.touch(v.iter().flat_map(|x| &x.1.chunks).map(|c| &c.hash));
        let (cut, found) = (AtomicBool::new(false), AtomicUsize::new(0));
        let mut out: Vec<(usize, Value)> = v.par_iter().enumerate().filter_map(|(i, (p, c))| {
            if start.elapsed() > TIME || found.load(Relaxed) >= MAX_TEXTS {
                cut.store(true, Relaxed);
                return None;
            }
            let mut b = Vec::with_capacity(c.size as usize);
            Blocks::new(self.sh.clone(), c.chunks.clone()).read_to_end(&mut b).ok()?;
            let (line, part) = hit(&text(b)?, q)?;
            found.fetch_add(1, Relaxed);
            Some((i, json!({ "path": p, "dir": false, "size": c.size, "time": c.mtime.div_euclid(1_000_000_000), "line": line, "hit": part })))
        }).collect();
        out.sort_by_key(|x| x.0);
        let items: Vec<Value> = out.into_iter().map(|x| x.1).collect();
        Ok(json!({ "items": items, "more": cut.into_inner() }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_lines() {
        let (n, [a, b, c]) = hit("first\nZażółć GĘŚLĄ jaźń", &fold("gęślą J")).unwrap();
        assert_eq!((n, a.as_str(), b.as_str(), c.as_str()), (2, "Zażółć ", "GĘŚLĄ j", "aźń"));
        assert!(hit("ala", "ola").is_none());
        let (_, [a, _, c]) = hit(&format!("{}X{}", "ą".repeat(80), "b".repeat(200)), "x").unwrap();
        assert_eq!((a.chars().count(), c.chars().count()), (51, 111));
        assert!(readable("a/README") && readable("x.MD") && !readable("x.png") && !readable("a.b/x.docx"));
        assert_eq!(text(vec![0xff, 0xfe, b'a', 0]).unwrap(), "a");
        assert!(text(vec![1, 0, 2]).is_none());
    }
}
