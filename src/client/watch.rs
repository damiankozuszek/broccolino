use super::*;
use notify::event::ModifyKind;
use notify::{EventKind, RecursiveMode, Watcher};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

enum Event {
    Local(String),
    Remote(u64),
    /// Kompletne zmiany następujące po podanej rewizji.
    Pushed(u64, transfer::Page),
    Rescan,
}

/// Cisza po ostatnim zdarzeniu, po której ruszamy, oraz maksymalne oczekiwanie.
const QUIET: Duration = Duration::from_millis(100);
const MAX_WAIT: Duration = Duration::from_secs(1);
/// Zdarzenia systemu plików bywają gubione, więc co jakiś czas sprawdzamy wszystko.
const FULL_SCAN: Duration = Duration::from_secs(600);
/// Co ile sprawdzamy, czy na koncie zwolniło się miejsce.
const OVER_QUOTA: Duration = Duration::from_secs(30);

/// Osobne połączenie, którym serwer natychmiast zgłasza nowe rewizje.
fn listen(cfg: Config, tx: Sender<Event>) {
    loop {
        let r = (|| -> Result<()> {
            let (mut c, _, _) = transfer::connect(&cfg, None)?;
            c.msg(&Req::Watch { since: 0 })?;
            c.flush()?;
            let mut known = 0;
            loop {
                match c.resp()? {
                    Resp::Rev(r) => {
                        known = r;
                        tx.send(Event::Remote(r))?;
                    }
                    r => {
                        let p = transfer::read_page(&mut c, r)?;
                        let since = known;
                        known = p.items.last().map_or(known, |c| c.rev);
                        tx.send(Event::Pushed(since, p))?;
                    }
                }
            }
        })();
        let Err(e) = r else { continue };
        // Serwer odmówił, np. bo ktoś usunął ten folder: niech zgłosi to główna pętla.
        let refused = !e.chain().any(|c| c.is::<std::io::Error>());
        if e.is::<std::sync::mpsc::SendError<Event>>() || (refused && tx.send(Event::Remote(u64::MAX)).is_err()) {
            return;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

impl Client {
    /// Synchronizuje na bieżąco. `report` dostaje wynik każdego cyklu; false kończy pracę.
    pub fn watch(&mut self, mut report: impl FnMut(Result<Stats>, &[&str]) -> bool) -> Result<()> {
        let (tx, rx) = channel();
        let (root, ltx) = (self.root.clone(), tx.clone());
        let mut w = notify::recommended_watcher(move |e: notify::Result<notify::Event>| {
            let Ok(e) = e else {
                let _ = ltx.send(Event::Rescan);
                return;
            };
            if e.need_rescan() {
                let _ = ltx.send(Event::Rescan);
            }
            if matches!(e.kind, EventKind::Access(_)) {
                return;
            }
            let content = matches!(e.kind, EventKind::Modify(k) if !matches!(k, ModifyKind::Name(_)));
            for p in e.paths {
                let Ok(rel) = p.strip_prefix(&root) else { continue };
                let parts: Option<Vec<&str>> = rel.iter().map(|c| c.to_str()).collect();
                // Ktoś zmienił ustawienie w menu przy zegarze.
                if parts.as_deref().is_some_and(|v| v == [META_DIR, KEEP_ALL]) {
                    let _ = ltx.send(Event::Rescan);
                }
                let Some(parts) = parts.filter(|v| !v.is_empty() && !v[0].eq_ignore_ascii_case(META_DIR)) else { continue };
                // Zmiana wewnątrz katalogu zgłasza też sam katalog; to nic nie wnosi.
                if content && p.is_dir() {
                    continue;
                }
                let _ = ltx.send(Event::Local(parts.join("/")));
            }
        })?;
        w.watch(&self.root, RecursiveMode::Recursive)?;
        let cfg = self.cfg.clone();
        std::thread::spawn(move || listen(cfg, tx));

        let (mut full, mut pull, mut paths) = (true, true, BTreeSet::new());
        let (mut last_full, mut last_over, mut backoff) = (Instant::now(), Instant::now(), Duration::from_secs(1));
        loop {
            // Przed odbiorem, nie po ciszy: sygnały podtrzymania z serwera przychodzą częściej.
            if !self.over.is_empty() && last_over.elapsed() >= OVER_QUOTA {
                paths.append(&mut self.over);
                last_over = Instant::now();
            }
            if full || pull || !paths.is_empty() {
                let scope = if full { Scope::Full } else { Scope::Paths(paths.clone()) };
                let r = self.cycle(pull, scope);
                let failed = r.is_err();
                if !report(r, &self.pending()) {
                    return Ok(());
                }
                if failed {
                    std::thread::sleep(backoff);
                    backoff = (backoff * 2).min(Duration::from_secs(30));
                    (full, pull) = (true, true);
                    continue;
                }
                backoff = Duration::from_secs(1);
                if full {
                    last_full = Instant::now();
                }
                (full, pull) = (false, false);
                paths.clear();
            }

            let wait = match (self.retry.is_empty(), self.st.deferred.is_empty()) {
                (false, _) => Duration::from_secs(2),
                (_, false) => Duration::from_secs(10),
                _ => FULL_SCAN.saturating_sub(last_full.elapsed()).min(Duration::from_secs(35)),
            };
            let wait = if self.over.is_empty() { wait } else { wait.min(OVER_QUOTA.saturating_sub(last_over.elapsed())) };
            let mut first = match rx.recv_timeout(wait) {
                Ok(e) => Some(e),
                Err(RecvTimeoutError::Timeout) => {
                    self.net.keep_alive();
                    pull = !self.st.deferred.is_empty();
                    paths = self.retry.clone();
                    full = last_full.elapsed() >= FULL_SCAN;
                    continue;
                }
                Err(e) => return Err(e.into()),
            };
            let start = Instant::now();
            while let Some(e) = first {
                let mut now = false;
                match e {
                    Event::Local(p) => {
                        paths.insert(p);
                    }
                    Event::Remote(r) if r > self.st.cursor => (pull, now) = (true, true),
                    Event::Remote(_) => now = paths.is_empty(),
                    Event::Pushed(since, p) => {
                        self.pushed = Some((since, p));
                        (pull, now) = (true, true);
                    }
                    Event::Rescan => full = true,
                }
                // Na zmianę z serwera nie czekamy: jest już kompletna.
                if (now && paths.is_empty()) || start.elapsed() > MAX_WAIT {
                    break;
                }
                first = rx.recv_timeout(QUIET).ok();
            }
        }
    }
}
