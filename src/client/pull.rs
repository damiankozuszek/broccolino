use super::*;
use crate::chunk;
use crate::state::Update;
use rayon::prelude::*;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::OpenOptions;
use std::sync::atomic::{AtomicUsize, Ordering::*};
use std::sync::Mutex;

const GROUP_BYTES: u64 = 512 << 20;

/// A file assembled in the temporary directory before the atomic swap.
struct Target {
    tmp: PathBuf,
    size: u64,
    mtime: i64,
    left: AtomicUsize,
    file: Mutex<Option<File>>,
    fid: i64,
}

impl Target {
    fn done(&self, n: usize) -> Result<()> {
        if self.left.fetch_sub(n, AcqRel) == n {
            if let Some(f) = self.file.lock().unwrap().take() {
                let _ = f.set_modified(util::from_ns(self.mtime));
                util::write_out(&f)?;
            }
        }
        Ok(())
    }
}

type Needs = HashMap<Hash, Vec<(usize, u64)>>;

fn deliver(targets: &[Target], needs: &Needs, h: &Hash, raw: &[u8]) -> Result<()> {
    for &(t, off) in &needs[h] {
        let g = targets[t].file.lock().unwrap();
        util::pwrite(g.as_ref().context("temporary file closed")?, raw, off)?;
        drop(g);
        targets[t].done(1)?;
    }
    Ok(())
}

fn tmp_name(c: &Change) -> String {
    let mut h = blake3::Hasher::new();
    h.update(c.path.as_bytes());
    for x in &c.content.as_ref().unwrap().chunks {
        h.update(&x.hash);
    }
    util::to_hex(&h.finalize().as_bytes()[..16])
}

impl Client {
    pub(super) fn pull(&mut self) -> Result<()> {
        let cursor = self.st.cursor;
        let end = |p: &Page| p.items.last().map_or(0, |c| c.rev);
        let pushed = self.pushed.take().filter(|(since, p)| *since <= cursor && end(p) > cursor);
        let mut page = match pushed {
            Some((_, p)) => p,
            None => self.net.changes(cursor)?,
        };
        let mut all = Vec::new();
        loop {
            let since = page.items.last().map_or(cursor, |c| c.rev);
            all.extend(page.items.into_iter().filter(|c| c.rev > cursor));
            self.inline.extend(page.inline);
            if !page.more {
                break;
            }
            page = self.net.changes(since)?;
        }
        // A path changed between pages appears twice; the newer version counts.
        let mut seen = HashSet::new();
        all.reverse();
        all.retain(|c| seen.insert(c.path.clone()));
        all.reverse();
        let r = self.apply_all(all);
        self.inline.clear();
        r
    }

    fn apply_all(&mut self, all: Vec<Change>) -> Result<()> {
        if !self.st.deferred.is_empty() {
            let again: Vec<Change> = self.st.deferred.values().cloned().collect();
            self.apply(again, None)?;
        }
        // Moves ("delete + add" of the same content) go together and first, otherwise the files would be deleted in
        // one group and downloaded again in the next. The order is safe: an entry with a newer revision will be
        // skipped later on.
        let dels: HashSet<&[ChunkRef]> = all
            .iter()
            .filter(|c| c.content.is_none())
            .filter_map(|c| self.st.map.get(&c.path))
            .filter(|e| e.size > 0)
            .map(|e| &e.chunks[..])
            .collect();
        if !dels.is_empty() {
            let first = |c: &&Change| c.content.as_ref().is_none_or(|x| dels.contains(&x.chunks[..]));
            let moves: Vec<Change> = all.iter().filter(first).cloned().collect();
            self.apply(moves, None)?;
        }
        let (mut group, mut bytes) = (Vec::new(), 0);
        let mut it = all.into_iter().peekable();
        while let Some(c) = it.next() {
            bytes += c.content.as_ref().map_or(0, |c| c.size);
            let rev = c.rev;
            group.push(c);
            if bytes >= GROUP_BYTES || it.peek().is_none() {
                self.apply(std::mem::take(&mut group), Some(rev))?;
                bytes = 0;
            }
        }
        Ok(())
    }

    /// Applies a group of changes: first all the data into temporary files, then deletions, and the file swaps
    /// last.
    fn apply(&mut self, group: Vec<Change>, cursor: Option<u64>) -> Result<()> {
        let mut up = Update { cursor, undefer: group.iter().map(|c| c.path.clone()).collect(), ..Default::default() };
        let (mut dels, mut puts) = (Vec::new(), Vec::new());
        for c in group {
            if !valid_path(&c.path) || c.path.split('/').any(ignored) {
                continue;
            }
            if self.st.map.get(&c.path).is_some_and(|e| e.rev >= c.rev) {
                continue; // our own change
            }
            if c.content.is_some() {
                puts.push(c)
            } else if self.st.map.contains_key(&c.path) {
                dels.push(c) // we may not delete an unknown file anyway
            }
        }
        dels.sort_by(|a, b| b.path.cmp(&a.path)); // children before parents
        puts.sort_by(|a, b| a.path.cmp(&b.path)); // parents before children
        self.drop_uncreatable(&dels, &mut puts, &mut up);

        // What do we already have on the disk? Then it is enough to note the version.
        let gone: HashSet<String> = dels.iter().map(|c| c.path.to_lowercase()).collect();
        let have: Vec<Option<Entry>> = puts.par_iter().map(|c| self.already_here(c, &gone)).collect();
        let mut todo = Vec::new();
        for (c, h) in puts.into_iter().zip(have) {
            match h {
                Some(e) => up.entries.push((c.path, Some(e))),
                None => todo.push(c),
            }
        }
        util::trace("download: comparing with the disk");
        let mut moved = HashSet::new();
        let mut placed = HashSet::new();
        for (path, entry) in self.reuse_moved(&dels, &todo, &gone) {
            if let Some(e) = entry {
                placed.insert(path.clone());
                up.entries.push((path, Some(e)));
            } else {
                moved.insert(path);
            }
        }
        self.stats.downloaded_files += placed.len();
        todo.retain(|c| !placed.contains(&c.path));
        util::trace("download: moving local files");
        let staged = self.new_dirs(&todo, &moved, &gone);
        let fids = self.fetch(&todo, &moved, &staged)?;
        util::trace("download: durable write (barrier)");

        // The typical cases (a file not touched here) go in parallel, the rest one by one.
        let easy: Vec<bool> = util::par_by_dir(&dels, |c| &c.path, |c| self.delete_clean(&c.path));
        for (c, done) in dels.into_iter().zip(easy) {
            self.stats.deleted_local += done as usize;
            match if done { Ok(()) } else { self.delete_local(&c.path) } {
                Ok(()) => up.entries.push((c.path, None)),
                Err(_) => up.defer.push(c),
            }
        }
        util::trace("download: deletions");
        let mut parents = HashSet::new();
        let todo = self.place_dirs(&staged, todo, &fids, &mut parents, &mut up);
        let todo: Vec<(Change, bool)> = todo
            .into_iter()
            .map(|c| {
                let ok = self.make_parents(&c.path, &mut parents).is_ok();
                (c, ok)
            })
            .collect();
        let easy = util::par_by_dir(&todo, |x| &x.0.path, |(c, ok)| if *ok { self.place_clean(c) } else { None });
        for ((c, _), done) in todo.into_iter().zip(easy) {
            self.stats.downloaded_files += done.is_some() as usize;
            match done.map_or_else(|| self.place(&c, &mut parents), Ok) {
                Ok(mut e) => {
                    e.fid = fids.get(&c.path).copied().unwrap_or(0);
                    up.entries.push((c.path, Some(e)));
                }
                Err(_) => up.defer.push(c),
            }
        }
        util::trace("download: swapping files");
        self.mark(&up.entries); // only now, because moving into place takes the mark off
        self.st.apply(up)?;
        util::trace("download: saving the state");
        Ok(())
    }

    /// Puts aside files this system cannot store: forbidden names and pairs that differ only in letter case.
    fn drop_uncreatable(&self, dels: &[Change], puts: &mut Vec<Change>, up: &mut Update) {
        let mut twins: HashMap<String, String> = HashMap::new();
        if CASE_INSENSITIVE && puts.iter().any(|c| !self.st.map.contains_key(&c.path)) {
            let gone: HashSet<&str> = dels.iter().map(|c| c.path.as_str()).collect();
            let live = self.st.map.keys().filter(|p| !gone.contains(p.as_str()));
            twins = live.map(|p| (p.to_lowercase(), p.clone())).collect();
        }
        puts.retain(|c| {
            let mut ok = creatable(&c.path);
            if CASE_INSENSITIVE && ok {
                let ends = c.path.match_indices('/').map(|x| x.0).chain([c.path.len()]);
                ok = ends.map(|i| &c.path[..i]).all(|p| twins.get(&p.to_lowercase()).is_none_or(|t| t == p));
                if ok {
                    twins.insert(c.path.to_lowercase(), c.path.clone());
                }
            }
            if !ok {
                up.defer.push(c.clone());
            }
            ok
        });
    }

    fn already_here(&self, c: &Change, gone: &HashSet<String>) -> Option<Entry> {
        let ct = c.content.as_ref().unwrap();
        let p = self.abs(&c.path);
        let m = lstat(&p).ok()??;
        let st = self.st.map.get(&c.path);
        let entry = |m: &Metadata, fid: i64| Entry {
            fid,
            kind: ct.kind,
            size: ct.size,
            mtime: if ct.kind == Kind::Dir { 0 } else { util::mtime_ns(m) },
            rev: c.rev,
            chunks: ct.chunks.clone(),
        };
        if CASE_INSENSITIVE && gone.contains(&c.path.to_lowercase()) {
            return None; // a change of letter case: the old name is still on the disk
        }
        if ct.kind == Kind::Dir {
            return m.is_dir().then(|| entry(&m, 0));
        }
        if !m.is_file() || m.len() != ct.size {
            return None;
        }
        if is_clean(st, &m, || util::path_id(&p, &m)) {
            return st.filter(|e| e.chunks == ct.chunks).map(|e| entry(&m, e.fid));
        }
        if cloud::is_online_only(&m) {
            let known = self.cloud.as_ref()?.known_chunks(&p, ct.size)?;
            return (known == ct.chunks).then(|| entry(&m, util::path_id(&p, &m)));
        }
        util::settle(util::mtime_ns(&m));
        let local = chunk::chunk_file(&p).ok()?;
        let after = lstat(&p).ok()??;
        (local.chunks == ct.chunks && util::mtime_ns(&after) == util::mtime_ns(&m)).then(|| entry(&m, local.fid))
    }

    /// A rename on another device is a "delete + add" pair with the same content. An untouched local file is moved
    /// without copying: straight into place (a result with an `Entry`) or, if that is taken, to `tmp` (a result
    /// with `None`).
    fn reuse_moved(&mut self, dels: &[Change], todo: &[Change], gone: &HashSet<String>) -> Vec<(String, Option<Entry>)> {
        let mut pairs: Vec<(&str, &Change)> = Vec::new();
        {
            let mut from: HashMap<&[ChunkRef], Vec<&str>> = HashMap::new();
            for d in dels {
                if let Some(e) = self.st.map.get(&d.path).filter(|e| e.kind == Kind::File && e.size > 0) {
                    from.entry(&e.chunks).or_default().push(&d.path);
                }
            }
            for c in todo {
                let Some(v) = from.get_mut(&c.content.as_ref().unwrap().chunks[..]).filter(|v| !v.is_empty()) else { continue };
                // Among identical files pick the one with the same name.
                let name = |p: &str| p.rsplit('/').next().unwrap().to_owned();
                let i = if v.len() == 1 { 0 } else { v.iter().position(|p| name(p) == name(&c.path)).unwrap_or(0) };
                pairs.push((v.swap_remove(i), c));
            }
        }
        let mut parents = HashSet::new();
        let mut out = Vec::new();
        let mut by_dir: BTreeMap<&str, Vec<(&str, &Change)>> = BTreeMap::new();
        for (old, c) in pairs {
            by_dir.entry(c.path.rsplit_once('/').map_or("", |x| x.0)).or_default().push((old, c));
        }
        let mut pairs = Vec::new();
        for (dir, v) in by_dir {
            let whole = if dir.is_empty() || leads_through(dir, gone) { None } else { self.move_dir(dir, &v, &mut parents).ok() };
            match whole {
                Some(done) => out.extend(done),
                None => pairs.extend(v),
            }
        }
        let jobs: Vec<(&str, &Change, bool)> = pairs
            .into_iter()
            .map(|(old, c)| {
                // A target directory that is itself being deleted or changing letter case is handled through `tmp`.
                let busy = c.path.rsplit_once('/').is_some_and(|(d, _)| leads_through(d, gone));
                (old, c, !busy && self.make_parents(&c.path, &mut parents).is_ok())
            })
            .collect();
        let this = &*self;
        let done = util::par_by_dir(&jobs, |x| &x.1.path, |&(old, c, direct)| {
                let ct = c.content.as_ref().unwrap();
                let (src, dst) = (this.abs(old), this.abs(&c.path));
                let m = lstat(&src).ok()??;
                if !is_clean(this.st.map.get(old), &m, || util::path_id(&src, &m)) {
                    return None;
                }
                let direct = direct && matches!(lstat(&dst), Ok(None));
                let to = if direct { dst } else { this.tmp_dir().join(tmp_name(c)) };
                std::fs::rename(&src, &to).ok()?;
                if util::mtime_ns(&m) != ct.mtime {
                    let _ = OpenOptions::new().write(true).open(&to).and_then(|f| f.set_modified(util::from_ns(ct.mtime)));
                }
                let entry = direct.then(|| {
                    let mtime = lstat(&to).ok().flatten().filter(|m| m.len() == ct.size).map_or(0, |m| util::mtime_ns(&m));
                    let fid = this.st.map.get(old).map_or(0, |e| e.fid);
                    Entry { kind: ct.kind, size: ct.size, mtime, rev: c.rev, fid, chunks: ct.chunks.clone() }
                });
                Some((c.path.clone(), entry))
        });
        out.extend(done.into_iter().flatten());
        out
    }

    /// Assembles files in `tmp`: from chunks present here (moves, small edits, an interrupted download), and
    /// downloads the rest.
    fn fetch(&mut self, todo: &[Change], moved: &HashSet<String>, staged: &HashSet<String>) -> Result<HashMap<String, i64>> {
        let files: Vec<&Change> = todo.iter().filter(|c| c.content.as_ref().unwrap().kind == Kind::File && !moved.contains(&c.path)).collect();
        if files.is_empty() {
            return Ok(HashMap::new());
        }
        let dir = self.tmp_dir();
        for d in staged {
            std::fs::create_dir_all(self.stage(d))?;
        }
        let (files, mut light, pins) = self.without_content(files, staged)?;
        if files.is_empty() {
            return Ok(light);
        }
        let this = &*self;
        let prepared: Vec<Result<(Target, Vec<bool>)>> = files
            .par_iter()
            .map(|c| {
                let ct = c.content.as_ref().unwrap();
                let tmp = match c.path.rsplit_once('/') {
                    Some((d, name)) if staged.contains(d) => this.stage(d).join(name),
                    _ => dir.join(tmp_name(c)),
                };
                let f = OpenOptions::new().read(true).write(true).create(true).truncate(false).open(&tmp)?;
                let resumable = ct.size > 0 && f.metadata()?.len() == ct.size;
                f.set_len(ct.size)?;
                let mut off = 0;
                let spans: Vec<_> = ct.chunks.iter().map(|c| { let o = off; off += c.len as u64; (*c, o) }).collect();
                let ok = spans
                    .into_par_iter()
                    .map(|(c, o)| {
                        let mut b = vec![0; if resumable { c.len as usize } else { 0 }];
                        resumable && util::pread(&f, &mut b, o).is_ok() && chunk::hash(&b) == c.hash
                    })
                    .collect();
                let left = AtomicUsize::new(ct.chunks.len() + 1);
                let fid = util::file_id(&f);
                Ok((Target { tmp, size: ct.size, mtime: ct.mtime, left, file: Mutex::new(Some(f)), fid }, ok))
            })
            .collect();

        util::trace("download: temporary files");
        let (mut targets, mut needs, mut want) = (Vec::new(), Needs::new(), Vec::new());
        for (i, (p, c)) in prepared.into_iter().zip(&files).enumerate() {
            let (t, ok) = p?;
            let (mut off, mut skip) = (0, 1);
            for (ch, ok) in c.content.as_ref().unwrap().chunks.iter().zip(ok) {
                if ok {
                    skip += 1;
                } else {
                    let n = needs.entry(ch.hash).or_default();
                    if n.is_empty() {
                        want.push((ch.hash, ch.len));
                    }
                    n.push((i, off));
                }
                off += ch.len as u64;
            }
            t.done(skip)?;
            targets.push(t);
        }

        let mut local: HashMap<Hash, (&str, u64)> = HashMap::new();
        for (p, e) in &self.st.map {
            let mut off = 0;
            for c in &e.chunks {
                if needs.contains_key(&c.hash) {
                    local.entry(c.hash).or_insert((p, off));
                }
                off += c.len as u64;
            }
        }
        let this = &*self;
        // `par_bridge` hands the chunks out in order. A plain `par_iter` would start in the middle of the file, and
        // NTFS would then have to zero everything before that point first.
        let copied: HashSet<Hash> = want
            .iter()
            .par_bridge()
            .map(|(h, len)| {
                let Some((p, off)) = local.get(h) else { return Ok(None) };
                let mut b = vec![0; *len as usize];
                let ok = File::open(this.abs(p)).and_then(|f| util::pread(&f, &mut b, *off)).is_ok();
                if !ok || chunk::hash(&b) != *h {
                    return Ok(None); // the local file has changed since the last synchronization
                }
                deliver(&targets, &needs, h, &b)?;
                Ok(Some(*h))
            })
            .filter_map(Result::transpose)
            .collect::<Result<_>>()?;
        want.retain(|w| !copied.contains(&w.0));

        for (h, len) in &want {
            if let Some(raw) = self.inline.get(h) {
                deliver(&targets, &needs, h, raw)?;
                self.stats.bytes_down += *len as u64;
            }
        }
        want.retain(|w| !self.inline.contains_key(&w.0));
        util::trace("download: chunks from local files");
        if !want.is_empty() {
            self.net.download(&want, |h, raw| deliver(&targets, &needs, &h, raw))?;
            self.stats.bytes_down += want.iter().map(|w| w.1 as u64).sum::<u64>();
        }
        util::trace("download: transfer and writing");
        for t in &targets {
            if t.left.load(Acquire) != 0 || std::fs::metadata(&t.tmp)?.len() != t.size {
                bail!("the file is incomplete after the download");
            }
        }
        util::barrier(&dir)?;
        if let Some(cl) = &self.cloud {
            files.par_iter().zip(&targets).try_for_each(|(c, t)| {
                let ct = c.content.as_ref().unwrap();
                cl.mark(&t.tmp, &ct.chunks, ct.size, None)?;
                pins.get(&c.path).map_or(Ok(()), |p| cl.set_pin(&t.tmp, Some(*p)))
            })?;
        }
        light.extend(files.iter().zip(&targets).map(|(c, t)| (c.path.clone(), t.fid)));
        Ok(light)
    }

    /// On a virtual drive most files are created without content. Returns those that must be downloaded, the
    /// identifiers of the finished ones and the user's choice to carry over to the new version.
    #[allow(clippy::type_complexity)]
    #[cfg_attr(not(windows), allow(unused_mut))]
    fn without_content<'a>(&self, files: Vec<&'a Change>, staged: &HashSet<String>) -> Result<(Vec<&'a Change>, HashMap<String, i64>, HashMap<String, bool>)> {
        let (mut fids, mut pins) = (HashMap::new(), HashMap::new());
        let Some(cl) = &self.cloud else { return Ok((files, fids, pins)) };
        let wants: Vec<(bool, Option<bool>)> = files.par_iter().map(|c| cl.wants_content(&c.path)).collect();
        let (mut full, mut dirs) = (Vec::new(), BTreeMap::<PathBuf, Vec<(String, &Change)>>::new());
        for (c, (content, pin)) in files.into_iter().zip(wants) {
            pins.extend(pin.map(|p| (c.path.clone(), p)));
            if content || c.content.as_ref().unwrap().size == 0 {
                full.push(c);
                continue;
            }
            let (d, name) = match c.path.rsplit_once('/') {
                Some((d, name)) if staged.contains(d) => (self.stage(d), name.to_string()),
                _ => (self.tmp_dir(), tmp_name(c)),
            };
            dirs.entry(d).or_default().push((name, c));
        }
        for (d, v) in dirs {
            for e in std::fs::read_dir(&d)?.flatten() {
                if v.iter().any(|x| e.file_name() == x.0.as_str()) {
                    std::fs::remove_file(e.path())?; // a leftover from an interrupted attempt
                }
            }
            let items: Vec<(String, &Content)> = v.iter().map(|(n, c)| (n.clone(), c.content.as_ref().unwrap())).collect();
            cl.create(&d, &items)?;
            for (n, _) in v.iter().filter(|x| pins.get(&x.1.path) == Some(&false)) {
                cl.set_pin(&d.join(n), Some(false))?;
            }
            #[cfg(windows)]
            {
                let ids = util::dir_ids(&d);
                fids.extend(v.into_iter().map(|(n, c)| (c.path.clone(), ids.get(std::ffi::OsStr::new(&n)).copied().unwrap_or(0))));
            }
        }
        Ok((full, fids, pins))
    }

    /// Folders that are not on the disk yet. We assemble them whole on the side and move them with one operation
    /// instead of one per file.
    fn new_dirs(&self, todo: &[Change], moved: &HashSet<String>, gone: &HashSet<String>) -> HashSet<String> {
        let files = todo.iter().filter(|c| c.content.as_ref().unwrap().kind == Kind::File && !moved.contains(&c.path));
        let dirs: HashSet<&str> = files.filter_map(|c| c.path.rsplit_once('/')).map(|x| x.0).collect();
        let free = |d: &&str| !leads_through(d, gone) && matches!(lstat(&self.abs(d)), Ok(None));
        dirs.into_iter().filter(free).map(String::from).collect()
    }

    fn stage(&self, dir: &str) -> PathBuf {
        self.tmp_dir().join(format!("d{}", &util::to_hex(&chunk::hash(dir.as_bytes()))[..32]))
    }

    /// Puts the assembled folders in place. Returns the changes that must be applied one by one.
    fn place_dirs(
        &mut self, staged: &HashSet<String>, todo: Vec<Change>, fids: &HashMap<String, i64>, parents: &mut HashSet<String>, up: &mut Update,
    ) -> Vec<Change> {
        let mut files: BTreeMap<&str, HashSet<&str>> = BTreeMap::new();
        for c in &todo {
            if let Some((d, n)) = c.path.rsplit_once('/').filter(|x| fids.contains_key(&c.path) && staged.contains(x.0)) {
                files.entry(d).or_default().insert(n);
            }
        }
        let mut placed: HashMap<String, (u64, i64)> = HashMap::new();
        for (d, names) in files {
            match self.place_dir(d, &names, parents) {
                Ok(v) => placed.extend(v),
                // e.g. somebody has just created this folder: the files go the usual way
                Err(_) => {
                    for n in names {
                        let c = todo.iter().find(|c| c.path.strip_prefix(d).and_then(|r| r.strip_prefix('/')) == Some(n)).unwrap();
                        let _ = std::fs::rename(self.stage(d).join(n), self.tmp_dir().join(tmp_name(c)));
                    }
                }
            }
        }
        self.stats.downloaded_files += placed.len();
        todo.into_iter()
            .filter_map(|c| {
                let Some(&(len, mtime)) = placed.get(&c.path) else { return Some(c) };
                let ct = c.content.unwrap();
                let mtime = if len == ct.size { mtime } else { 0 };
                let e = Entry { kind: ct.kind, size: ct.size, mtime, rev: c.rev, fid: fids[&c.path], chunks: ct.chunks };
                up.entries.push((c.path, Some(e)));
                None
            })
            .collect()
    }

    fn place_dir(&mut self, dir: &str, names: &HashSet<&str>, parents: &mut HashSet<String>) -> Result<Vec<(String, (u64, i64))>> {
        self.make_parents(dir, parents)?;
        let (from, to) = (self.stage(dir), self.abs(dir));
        if lstat(&to)?.is_some() {
            bail!("the folder already exists");
        }
        let mut out = Vec::new();
        for e in std::fs::read_dir(&from)? {
            let e = e?;
            match e.file_name().to_str().filter(|n| names.contains(n)) {
                Some(n) => {
                    let m = e.metadata()?;
                    out.push((format!("{dir}/{n}"), (m.len(), util::mtime_ns(&m))));
                }
                None => std::fs::remove_file(e.path())?, // a leftover from an interrupted download
            }
        }
        if out.len() != names.len() {
            bail!("incomplete folder");
        }
        std::fs::rename(from, &to)?;
        self.cloud.as_ref().map(|c| c.mark_dir(&to));
        parents.insert(dir.into());
        Ok(out)
    }

    /// If a whole folder changed place and nothing in it was touched, moves it as a whole.
    fn move_dir(&mut self, dir: &str, pairs: &[(&str, &Change)], parents: &mut HashSet<String>) -> Result<Vec<(String, Option<Entry>)>> {
        let old_dir = pairs[0].0.rsplit_once('/').context("file in the root directory")?.0;
        let names: HashMap<&str, &Change> = pairs.iter().filter_map(|(_, c)| Some((c.path.rsplit_once('/')?.1, *c))).collect();
        let same = |(old, c): &(&str, &Change)| old.rsplit_once('/').is_some_and(|(d, n)| d == old_dir && c.path.ends_with(&format!("/{n}")));
        let to = self.abs(dir);
        if !pairs.iter().all(same) || lstat(&to)?.is_some() {
            bail!("the folder did not move as a whole");
        }
        let mut out = Vec::new();
        #[cfg(windows)]
        let known = util::dir_ids(&self.abs(old_dir));
        #[cfg(windows)]
        let ids = |e: &std::fs::DirEntry, _: &Metadata| known.get(&e.file_name()).copied().unwrap_or(0);
        #[cfg(not(windows))]
        let ids = |e: &std::fs::DirEntry, m: &Metadata| util::path_id(&e.path(), m);
        for e in std::fs::read_dir(self.abs(old_dir))? {
            let e = e?;
            let name = e.file_name();
            let name = name.to_str().context("the name is not valid Unicode")?;
            let c = names.get(name).context("there is something else in the folder")?;
            let (m, ct) = (e.metadata()?, c.content.as_ref().unwrap());
            let old = self.st.map.get(&format!("{old_dir}/{name}"));
            if !is_clean(old, &m, || ids(&e, &m)) || util::mtime_ns(&m) != ct.mtime {
                bail!("a file in the folder has changed");
            }
            let fid = old.map_or(0, |e| e.fid);
            let entry = Entry { kind: ct.kind, size: ct.size, mtime: ct.mtime, rev: c.rev, fid, chunks: ct.chunks.clone() };
            out.push((c.path.clone(), Some(entry)));
        }
        if out.len() != pairs.len() {
            bail!("the folder is incomplete");
        }
        self.make_parents(dir, parents)?;
        std::fs::rename(self.abs(old_dir), to)?;
        parents.insert(dir.into());
        Ok(out)
    }

    fn delete_clean(&self, path: &str) -> bool {
        let p = self.abs(path);
        matches!(lstat(&p), Ok(Some(m)) if is_clean(self.st.map.get(path), &m, || util::path_id(&p, &m))) && std::fs::remove_file(&p).is_ok()
    }

    /// Swaps a file in if there is nothing in the target place that has to be kept.
    fn place_clean(&self, c: &Change) -> Option<Entry> {
        let ct = c.content.as_ref()?;
        let p = self.abs(&c.path);
        let free = lstat(&p).ok()?.is_none_or(|m| is_clean(self.st.map.get(&c.path), &m, || util::path_id(&p, &m)));
        if ct.kind == Kind::Dir || !free {
            return None;
        }
        std::fs::rename(self.tmp_dir().join(tmp_name(c)), &p).ok()?;
        // If somebody managed to change the file already, a different time and size will reveal it during the scan.
        let mtime = lstat(&p).ok().flatten().filter(|m| m.len() == ct.size).map_or(0, |m| util::mtime_ns(&m));
        Some(Entry { kind: ct.kind, size: ct.size, mtime, rev: c.rev, fid: 0, chunks: ct.chunks.clone() })
    }

    fn make_parents(&mut self, path: &str, known: &mut HashSet<String>) -> Result<()> {
        for (i, _) in path.match_indices('/') {
            if !known.contains(&path[..i]) {
                self.make_dir(&path[..i])?;
                known.insert(path[..i].into());
            }
        }
        Ok(())
    }

    fn delete_local(&mut self, path: &str) -> Result<()> {
        let p = self.abs(path);
        let Some(m) = lstat(&p)? else { return Ok(()) };
        let st = self.st.map.get(path);
        if m.is_dir() {
            if st.is_some() && !remove_empty_dir(&p) {
                // There are local files in it the server does not know about: it stays and goes back to the server.
                self.dirty.insert(path.into());
            }
        } else if is_clean(st, &m, || util::path_id(&p, &m)) {
            std::fs::remove_file(&p)?;
            self.stats.deleted_local += 1;
        } else {
            self.dirty.insert(path.into()); // a local edit wins over a deletion
        }
        Ok(())
    }

    fn place(&mut self, c: &Change, parents: &mut HashSet<String>) -> Result<Entry> {
        let ct = c.content.as_ref().unwrap();
        self.make_parents(&c.path, parents)?;
        let p = self.abs(&c.path);
        let mut entry = Entry { kind: ct.kind, size: ct.size, mtime: 0, rev: c.rev, fid: 0, chunks: ct.chunks.clone() };
        if ct.kind == Kind::Dir {
            self.make_dir(&c.path)?;
            return Ok(entry);
        }
        if let Some(m) = lstat(&p)? {
            let replaceable = if m.is_dir() { remove_empty_dir(&p) } else { is_clean(self.st.map.get(&c.path), &m, || util::path_id(&p, &m)) };
            if !replaceable {
                self.move_aside(&c.path)?;
            }
        }
        std::fs::rename(self.tmp_dir().join(tmp_name(c)), &p)?;
        let m = std::fs::symlink_metadata(&p)?;
        entry.mtime = util::mtime_ns(&m);
        if m.len() != ct.size {
            self.dirty.insert(c.path.clone());
        }
        self.stats.downloaded_files += 1;
        Ok(entry)
    }

    /// Creates a directory. A link in this place is moved aside too: writing through it could leave the
    /// synchronized folder.
    fn make_dir(&mut self, path: &str) -> Result<()> {
        let p = self.abs(path);
        if let Some(m) = lstat(&p)? {
            if m.is_dir() {
                return Ok(());
            }
            if is_clean(self.st.map.get(path), &m, || util::path_id(&p, &m)) {
                std::fs::remove_file(&p)?;
            } else {
                self.move_aside(path)?;
            }
        }
        std::fs::create_dir(&p)?;
        self.cloud.as_ref().map(|c| c.mark_dir(&p));
        Ok(())
    }

    /// Keeps the local version under a new name to make room for the server's version.
    pub(super) fn move_aside(&mut self, path: &str) -> Result<()> {
        let (dir, name) = path.rsplit_once('/').map_or(("", path), |(d, n)| (d, n));
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
            _ => (name, String::new()),
        };
        let time = chrono::Local::now().format("%Y-%m-%d %H-%M-%S");
        for n in 1.. {
            let no = if n == 1 { String::new() } else { format!(" {n}") };
            let new = format!("{stem} (conflict {} {time}{no}){ext}", self.cfg.device);
            let new = if dir.is_empty() { new } else { format!("{dir}/{new}") };
            let to = self.abs(&new);
            if lstat(&to)?.is_some() {
                continue;
            }
            std::fs::rename(self.abs(path), to)?;
            self.stats.conflicts += 1;
            self.dirty.extend([new, path.to_string()]);
            break;
        }
        Ok(())
    }
}

/// Is this directory or one above it being deleted (also under different letter case)?
fn leads_through(dir: &str, gone: &HashSet<String>) -> bool {
    !gone.is_empty() && dir.match_indices('/').map(|x| x.0).chain([dir.len()]).any(|i| gone.contains(&dir[..i].to_lowercase()))
}

/// Removes a directory if there is nothing in it apart from system litter (Thumbs.db etc.).
fn remove_empty_dir(p: &Path) -> bool {
    let Ok(d) = std::fs::read_dir(p) else { return false };
    let Ok(items) = d.collect::<Result<Vec<_>, _>>() else { return false };
    if !items.iter().all(|e| is_junk(&e.file_name().to_string_lossy()) && e.file_type().is_ok_and(|t| t.is_file())) {
        return false;
    }
    items.iter().all(|e| std::fs::remove_file(e.path()).is_ok()) && std::fs::remove_dir(p).is_ok()
}
