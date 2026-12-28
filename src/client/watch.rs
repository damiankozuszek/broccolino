use super::*;
use notify::event::ModifyKind;
use notify::{EventKind, RecursiveMode, Watcher};
use std::sync::mpsc::{channel, RecvTimeoutError, Sender};
use std::time::{Duration, Instant};

enum Event {
    Local(String),
    Remote(u64),
    /// Complete changes that follow the given revision.
    Pushed(u64, transfer::Page),
    Rescan,
}

/// The silence after the last event after which we start, and the longest wait.
const QUIET: Duration = Duration::from_millis(100);
const MAX_WAIT: Duration = Duration::from_secs(1);
/// File system events sometimes get lost, so we check everything once in a while.
const FULL_SCAN: Duration = Duration::from_secs(600);
/// How often we check whether space was freed on the account.
const OVER_QUOTA: Duration = Duration::from_secs(30);

/// A separate connection on which the server announces new revisions immediately.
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
        // The server refused, e.g. because somebody deleted this folder: let the main loop report it.
        let refused = !e.chain().any(|c| c.is::<std::io::Error>());
        if e.is::<std::sync::mpsc::SendError<Event>>() || (refused && tx.send(Event::Remote(u64::MAX)).is_err()) {
            return;
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

impl Client {
    /// Keeps synchronizing. `report` gets the result of every cycle; false ends the work.
    pub fn watch(&mut self, mut report: impl FnMut(Result<Stats>, &[&str]) -> bool) -> Result<()> {
        let (tx, rx) = channel();
        // macOS reports real paths, e.g. in /private/var for a folder opened as /var, so we watch the real one.
        let real = if cfg!(windows) { self.root.clone() } else { std::fs::canonicalize(&self.root)? };
        let (root, ltx) = (real.clone(), tx.clone());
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
                // Somebody changed the setting in the tray menu.
                if parts.as_deref().is_some_and(|v| v == [META_DIR, KEEP_ALL]) {
                    let _ = ltx.send(Event::Rescan);
                }
                let Some(parts) = parts.filter(|v| !v.is_empty() && !v[0].eq_ignore_ascii_case(META_DIR)) else { continue };
                // A change inside a directory also reports the directory itself; that adds nothing.
                if content && p.is_dir() {
                    continue;
                }
                let _ = ltx.send(Event::Local(parts.join("/")));
            }
        })?;
        w.watch(&real, RecursiveMode::Recursive)?;
        let cfg = self.cfg.clone();
        std::thread::spawn(move || listen(cfg, tx));

        let (mut full, mut pull, mut paths) = (true, true, BTreeSet::new());
        let (mut last_full, mut last_over, mut backoff) = (Instant::now(), Instant::now(), Duration::from_secs(1));
        loop {
            // Before receiving, not after a silence: keep-alive signals from the server come more often.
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
                // We do not wait for a change from the server: it is already complete.
                if (now && paths.is_empty()) || start.elapsed() > MAX_WAIT {
                    break;
                }
                first = rx.recv_timeout(QUIET).ok();
            }
        }
    }
}
