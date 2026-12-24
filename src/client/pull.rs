use super::*;
use crate::chunk;
use crate::state::Update;
use rayon::prelude::*;
use std::collections::{HashMap, HashSet};
use std::fs::OpenOptions;
use std::sync::atomic::{AtomicUsize, Ordering::*};
use std::sync::Mutex;

const GROUP_BYTES: u64 = 512 << 20;

/// Plik składany w katalogu tymczasowym przed atomową podmianą.
struct Target {
    tmp: PathBuf,
    size: u64,
    mtime: i64,
    left: AtomicUsize,
    file: Mutex<Option<File>>,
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
        util::pwrite(g.as_ref().context("plik tymczasowy zamknięty")?, raw, off)?;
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
        if !self.st.deferred.is_empty() {
            let again: Vec<Change> = self.st.deferred.values().cloned().collect();
            self.apply(again, None)?;
        }
        let (mut all, mut since) = (Vec::new(), self.st.cursor);
        loop {
            let Resp::Changes { items, more } = self.net.call(&Req::Changes { since })? else {
                bail!("nieoczekiwana odpowiedź")
            };
            since = items.last().map_or(since, |c| c.rev);
            all.extend(items);
            if !more {
                break;
            }
        }
        // Przeniesienia („usuń + dodaj" tej samej treści) idą razem i na początku, inaczej
        // pliki zostałyby skasowane w jednej grupie i pobrane od nowa w następnej.
        // Kolejność jest bezpieczna: wpis z nowszą rewizją zostanie dalej pominięty.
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

    /// Nanosi grupę zmian: najpierw komplet danych do plików tymczasowych,
    /// potem usunięcia, na końcu podmiana plików.
    fn apply(&mut self, group: Vec<Change>, cursor: Option<u64>) -> Result<()> {
        let mut up = Update { cursor, undefer: group.iter().map(|c| c.path.clone()).collect(), ..Default::default() };
        let (mut dels, mut puts) = (Vec::new(), Vec::new());
        for c in group {
            if !valid_path(&c.path) || c.path.split('/').any(ignored) {
                continue;
            }
            if self.st.map.get(&c.path).is_some_and(|e| e.rev >= c.rev) {
                continue; // nasza własna zmiana
            }
            if c.content.is_some() { puts.push(c) } else { dels.push(c) }
        }
        dels.sort_by(|a, b| b.path.cmp(&a.path)); // dzieci przed rodzicami
        puts.sort_by(|a, b| a.path.cmp(&b.path)); // rodzice przed dziećmi
        self.drop_uncreatable(&dels, &mut puts, &mut up);

        // Co już mamy na dysku? Wtedy wystarczy odnotować wersję.
        let gone: HashSet<String> = dels.iter().map(|c| c.path.to_lowercase()).collect();
        let have: Vec<Option<Entry>> = puts.par_iter().map(|c| self.already_here(c, &gone)).collect();
        let mut todo = Vec::new();
        for (c, h) in puts.into_iter().zip(have) {
            match h {
                Some(e) => up.entries.push((c.path, Some(e))),
                None => todo.push(c),
            }
        }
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
        self.fetch(&todo, &moved)?;

        // Typowe przypadki (plik nietknięty lokalnie) idą równolegle, reszta po kolei.
        let easy: Vec<bool> = dels.par_iter().map(|c| self.delete_clean(&c.path)).collect();
        for (c, done) in dels.into_iter().zip(easy) {
            self.stats.deleted_local += done as usize;
            match if done { Ok(()) } else { self.delete_local(&c.path) } {
                Ok(()) => up.entries.push((c.path, None)),
                Err(_) => up.defer.push(c),
            }
        }
        let mut parents = HashSet::new();
        let ready: Vec<bool> = todo.iter().map(|c| self.make_parents(&c.path, &mut parents).is_ok()).collect();
        let easy: Vec<Option<Entry>> =
            todo.par_iter().zip(ready).map(|(c, ok)| if ok { self.place_clean(c) } else { None }).collect();
        for (c, done) in todo.into_iter().zip(easy) {
            self.stats.downloaded_files += done.is_some() as usize;
            match done.map_or_else(|| self.place(&c, &mut parents), Ok) {
                Ok(e) => up.entries.push((c.path, Some(e))),
                Err(_) => up.defer.push(c),
            }
        }
        self.st.apply(up)
    }

    /// Odkłada pliki, których ten system nie potrafi przechować: niedozwolone
    /// nazwy oraz pary różniące się tylko wielkością liter.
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
        let entry = |m: &Metadata| Entry {
            kind: ct.kind,
            size: ct.size,
            mtime: if ct.kind == Kind::Dir { 0 } else { util::mtime_ns(m) },
            rev: c.rev,
            chunks: ct.chunks.clone(),
        };
        if CASE_INSENSITIVE && gone.contains(&c.path.to_lowercase()) {
            return None; // zmiana wielkości liter: na dysku leży jeszcze stara nazwa
        }
        if ct.kind == Kind::Dir {
            return m.is_dir().then(|| entry(&m));
        }
        if !m.is_file() || m.len() != ct.size {
            return None;
        }
        if is_clean(st, &m) {
            return (st.unwrap().chunks == ct.chunks).then(|| entry(&m));
        }
        let local = chunk::chunk_file(&p).ok()?;
        let after = lstat(&p).ok()??;
        (local.chunks == ct.chunks && util::mtime_ns(&after) == util::mtime_ns(&m)).then(|| entry(&m))
    }

    /// Zmiana nazwy na innym urządzeniu to para „usuń + dodaj" z tą samą treścią.
    /// Nietknięty plik lokalny przenosimy bez kopiowania: od razu na miejsce
    /// (wynik z `Entry`), a jeśli jest zajęte, to do `tmp` (wynik z `None`).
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
                if let Some(p) = from.get_mut(&c.content.as_ref().unwrap().chunks[..]).and_then(Vec::pop) {
                    pairs.push((p, c));
                }
            }
        }
        let mut parents = HashSet::new();
        let jobs: Vec<(&str, &Change, bool)> = pairs
            .into_iter()
            .map(|(old, c)| {
                // Katalog docelowy, który sam jest usuwany lub zmienia wielkość liter, obsłuży `tmp`.
                let busy = c.path.match_indices('/').any(|(i, _)| gone.contains(&c.path[..i].to_lowercase()));
                (old, c, !busy && self.make_parents(&c.path, &mut parents).is_ok())
            })
            .collect();
        let this = &*self;
        jobs.into_par_iter()
            .filter_map(|(old, c, direct)| {
                let ct = c.content.as_ref().unwrap();
                let (src, dst) = (this.abs(old), this.abs(&c.path));
                let m = lstat(&src).ok()??;
                if !is_clean(this.st.map.get(old), &m) {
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
                    Entry { kind: ct.kind, size: ct.size, mtime, rev: c.rev, chunks: ct.chunks.clone() }
                });
                Some((c.path.clone(), entry))
            })
            .collect()
    }

    /// Składa pliki w `tmp`: z bloków obecnych lokalnie (przeniesienia, drobne
    /// edycje, przerwane pobieranie), a resztę pobiera.
    fn fetch(&mut self, todo: &[Change], moved: &HashSet<String>) -> Result<()> {
        let files: Vec<&Change> = todo.iter().filter(|c| c.content.as_ref().unwrap().kind == Kind::File && !moved.contains(&c.path)).collect();
        if files.is_empty() {
            return Ok(());
        }
        let dir = self.tmp_dir();
        let prepared: Vec<Result<(Target, Vec<bool>)>> = files
            .par_iter()
            .map(|c| {
                let ct = c.content.as_ref().unwrap();
                let tmp = dir.join(tmp_name(c));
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
                Ok((Target { tmp, size: ct.size, mtime: ct.mtime, left, file: Mutex::new(Some(f)) }, ok))
            })
            .collect();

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
        // `par_bridge` rozdaje bloki po kolei. Zwykły `par_iter` zaczynałby od środka
        // pliku, a NTFS musi wtedy najpierw wyzerować wszystko przed tym miejscem.
        let copied: HashSet<Hash> = want
            .iter()
            .par_bridge()
            .map(|(h, len)| {
                let Some((p, off)) = local.get(h) else { return Ok(None) };
                let mut b = vec![0; *len as usize];
                let ok = File::open(this.abs(p)).and_then(|f| util::pread(&f, &mut b, *off)).is_ok();
                if !ok || chunk::hash(&b) != *h {
                    return Ok(None); // lokalny plik zmienił się od ostatniej synchronizacji
                }
                deliver(&targets, &needs, h, &b)?;
                Ok(Some(*h))
            })
            .filter_map(Result::transpose)
            .collect::<Result<_>>()?;
        want.retain(|w| !copied.contains(&w.0));

        if !want.is_empty() {
            self.net.download(&want, |h, raw| deliver(&targets, &needs, &h, raw))?;
            self.stats.bytes_down += want.iter().map(|w| w.1 as u64).sum::<u64>();
        }
        for t in &targets {
            if t.left.load(Acquire) != 0 || std::fs::metadata(&t.tmp)?.len() != t.size {
                bail!("niekompletny plik po pobraniu");
            }
        }
        Ok(util::barrier(&dir)?)
    }

    fn delete_clean(&self, path: &str) -> bool {
        let p = self.abs(path);
        matches!(lstat(&p), Ok(Some(m)) if is_clean(self.st.map.get(path), &m)) && std::fs::remove_file(&p).is_ok()
    }

    /// Podmienia plik, jeśli w miejscu docelowym nie ma nic, co trzeba zachować.
    fn place_clean(&self, c: &Change) -> Option<Entry> {
        let ct = c.content.as_ref()?;
        let p = self.abs(&c.path);
        let free = lstat(&p).ok()?.is_none_or(|m| is_clean(self.st.map.get(&c.path), &m));
        if ct.kind == Kind::Dir || !free {
            return None;
        }
        std::fs::rename(self.tmp_dir().join(tmp_name(c)), &p).ok()?;
        // Gdyby ktoś zdążył już zmienić plik, inny czas i rozmiar ujawni to przy skanowaniu.
        let mtime = lstat(&p).ok().flatten().filter(|m| m.len() == ct.size).map_or(0, |m| util::mtime_ns(&m));
        Some(Entry { kind: ct.kind, size: ct.size, mtime, rev: c.rev, chunks: ct.chunks.clone() })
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
                // Są w nim lokalne pliki, o których serwer nie wie: zostaje i wróci na serwer.
                self.dirty.insert(path.into());
            }
        } else if is_clean(st, &m) {
            std::fs::remove_file(&p)?;
            self.stats.deleted_local += 1;
        } else {
            self.dirty.insert(path.into()); // lokalna edycja wygrywa z usunięciem
        }
        Ok(())
    }

    fn place(&mut self, c: &Change, parents: &mut HashSet<String>) -> Result<Entry> {
        let ct = c.content.as_ref().unwrap();
        self.make_parents(&c.path, parents)?;
        let p = self.abs(&c.path);
        let mut entry = Entry { kind: ct.kind, size: ct.size, mtime: 0, rev: c.rev, chunks: ct.chunks.clone() };
        if ct.kind == Kind::Dir {
            self.make_dir(&c.path)?;
            return Ok(entry);
        }
        if let Some(m) = lstat(&p)? {
            let replaceable = if m.is_dir() { remove_empty_dir(&p) } else { is_clean(self.st.map.get(&c.path), &m) };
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

    /// Tworzy katalog. Dowiązanie w tym miejscu też jest odsuwane: zapis przez
    /// nie mógłby wyjść poza synchronizowany folder.
    fn make_dir(&mut self, path: &str) -> Result<()> {
        let p = self.abs(path);
        if let Some(m) = lstat(&p)? {
            if m.is_dir() {
                return Ok(());
            }
            if is_clean(self.st.map.get(path), &m) {
                std::fs::remove_file(&p)?;
            } else {
                self.move_aside(path)?;
            }
        }
        Ok(std::fs::create_dir(&p)?)
    }

    /// Zachowuje lokalną wersję pod nową nazwą, żeby zrobić miejsce wersji z serwera.
    fn move_aside(&mut self, path: &str) -> Result<()> {
        let (dir, name) = path.rsplit_once('/').map_or(("", path), |(d, n)| (d, n));
        let (stem, ext) = match name.rsplit_once('.') {
            Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
            _ => (name, String::new()),
        };
        let time = chrono::Local::now().format("%Y-%m-%d %H-%M-%S");
        for n in 1.. {
            let no = if n == 1 { String::new() } else { format!(" {n}") };
            let new = format!("{stem} (konflikt {} {time}{no}){ext}", self.cfg.device);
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

/// Usuwa katalog, jeśli poza śmieciami systemu (Thumbs.db itp.) nic w nim nie ma.
fn remove_empty_dir(p: &Path) -> bool {
    let Ok(d) = std::fs::read_dir(p) else { return false };
    let Ok(items) = d.collect::<Result<Vec<_>, _>>() else { return false };
    if !items.iter().all(|e| is_junk(&e.file_name().to_string_lossy()) && e.file_type().is_ok_and(|t| t.is_file())) {
        return false;
    }
    items.iter().all(|e| std::fs::remove_file(e.path()).is_ok()) && std::fs::remove_dir(p).is_ok()
}
