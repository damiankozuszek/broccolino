use super::*;
use rayon::prelude::*;
use std::collections::HashMap;
use std::ops::Bound::*;

pub enum Scope {
    Full,
    Paths(BTreeSet<String>),
}

impl Scope {
    pub fn add(&mut self, p: BTreeSet<String>) {
        if let Scope::Paths(s) = self {
            s.extend(p);
        }
    }
    fn covers(&self, p: &str) -> bool {
        match self {
            Scope::Full => true,
            Scope::Paths(s) => s.contains(p),
        }
    }
    fn reaches_into(&self, p: &str) -> bool {
        match self {
            Scope::Full => true,
            Scope::Paths(s) => s.range(format!("{p}/")..format!("{p}0")).next().is_some(),
        }
    }
}

pub struct Found {
    pub path: String,
    pub kind: Kind,
    pub size: u64,
    pub mtime: i64,
}

#[derive(Default)]
pub struct Scan {
    pub changed: Vec<Found>,
    pub deleted: Vec<String>,
    /// Files whose content the user wants to have on the disk (`true`) or remove from it.
    pub wishes: Vec<(String, bool)>,
    dirs: Vec<(String, bool)>,
    unreadable: Vec<String>,
}

impl Client {
    /// Compares the disk with the state. It descends from the root, so names always have their real letter case;
    /// with `Paths` it visits only the necessary directories.
    pub(super) fn scan(&mut self, scope: &Scope) -> Result<Scan> {
        let mut out = Scan::default();
        if matches!(scope, Scope::Paths(s) if s.is_empty()) {
            return Ok(out);
        }
        if !state_path(&self.root).exists() {
            bail!("the folder {} is not available", self.root.display());
        }
        let mut frontier = vec![(String::new(), matches!(scope, Scope::Full))];
        while !frontier.is_empty() {
            let this = (&self.st, &self.root, self.cloud.is_some() && keeps_all(&self.root));
            let parts: Vec<Scan> = frontier.par_iter().map(|(d, all)| list(this, d, *all, scope)).collect();
            frontier.clear();
            for p in parts {
                out.changed.extend(p.changed);
                out.deleted.extend(p.deleted);
                out.wishes.extend(p.wishes);
                frontier.extend(p.dirs);
                self.retry.extend(p.unreadable);
            }
        }
        out.changed.sort_by(|a, b| a.path.cmp(&b.path));
        out.deleted.sort();
        Ok(out)
    }
}

fn list((st, root, keep): (&State, &PathBuf, bool), dir: &str, all: bool, scope: &Scope) -> Scan {
    let mut out = Scan::default();
    let mut abs = root.clone();
    if !dir.is_empty() {
        abs.extend(dir.split('/'));
    }
    let join = |n: &str| if dir.is_empty() { n.to_string() } else { format!("{dir}/{n}") };
    // Name -> whether it is a file. Needed to detect what has disappeared.
    let mut seen: HashMap<String, bool> = HashMap::new();
    let listing = std::fs::read_dir(&abs).and_then(|d| d.collect::<Result<Vec<_>, _>>());
    let Ok(listing) = listing else {
        // An unreadable directory does not mean its contents were deleted.
        out.unreadable.push(dir.to_string());
        return out;
    };
    #[cfg(windows)]
    let known_ids = std::cell::LazyCell::new(|| util::dir_ids(&abs));
    #[cfg(windows)]
    let ids = |e: &std::fs::DirEntry, _: &Metadata| known_ids.get(&e.file_name()).copied().unwrap_or(0);
    #[cfg(not(windows))]
    let ids = |e: &std::fs::DirEntry, m: &Metadata| util::path_id(&e.path(), m);
    for e in listing {
        let Ok(name) = e.file_name().into_string() else {
            eprintln!("skipping a name that is not valid Unicode: {}", e.path().display());
            continue;
        };
        let path = join(&name);
        if ignored(&name) || !valid_path(&path) {
            continue;
        }
        let Ok(m) = e.metadata() else {
            seen.insert(name, false);
            out.unreadable.push(path);
            continue;
        };
        let known = st.map.get(&path);
        if m.is_dir() {
            let is_known = known.is_some_and(|k| k.kind == Kind::Dir);
            let all = all || !is_known || scope.covers(&path);
            if all || scope.reaches_into(&path) {
                out.dirs.push((path.clone(), all));
            }
            if !is_known {
                out.changed.push(Found { path, kind: Kind::Dir, size: 0, mtime: 0 });
            }
        } else if m.is_file() && is_clean(known, &m, || ids(&e, &m)) {
            out.wishes.extend(cloud::wish(&m, keep).map(|w| (path, w)));
        } else if m.is_file() {
            out.changed.push(Found { path, kind: Kind::File, size: m.len(), mtime: util::mtime_ns(&m) });
        }
        // Links are not synchronized, but they do not mean "deleted" either.
        seen.insert(name, m.is_file());
    }
    let prefix = if dir.is_empty() { String::new() } else { format!("{dir}/") };
    let mut from = Excluded(prefix.clone());
    while let Some((p, _)) = st.map.range((from, Unbounded)).next() {
        let Some(rest) = p.strip_prefix(&prefix) else { break };
        let (name, nested) = match rest.split_once('/') {
            Some((n, _)) => (n, true),
            None => (rest, false),
        };
        if !nested {
            if !seen.contains_key(name) {
                out.deleted.push(p.clone());
            }
            from = Excluded(p.clone());
            continue;
        }
        let end = format!("{prefix}{name}0");
        if seen.get(name).copied().unwrap_or(true) {
            out.deleted.extend(st.map.range(format!("{prefix}{name}/")..end.clone()).map(|(p, _)| p.clone()));
        }
        from = Included(end);
    }
    out
}
