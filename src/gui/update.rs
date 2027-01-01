//! A new version: the program looks for it by itself, and installs it after one click, once the server has it.
use super::service::{note, updates};
use super::theme::{self, Kind, Status};
use super::*;
use crate::client::update::{check, notes, Host, News, Release, PAGE};
use crate::client::{open, settings};
use crate::i18n::{fill, tr};
use crate::util::size;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

const FIRST: Duration = Duration::from_secs(60);
const AGAIN: Duration = Duration::from_secs(3600);
/// When the server is waiting for an update, it is asked more often: after the update the reminder has to go away.
const SOON: Duration = Duration::from_secs(300);
const EVERY: Duration = Duration::from_secs(6 * 3600);

static FOUND: Mutex<Option<News>> = Mutex::new(None);

/// How a skipped version is remembered. The program must not skip a version only because the server did.
fn mark(n: &News) -> String {
    match n {
        News::Program(r) => r.version.clone(),
        News::Server(v) => format!("server {v}"),
    }
}

/// What to offer in the menu; not a version that the user does not want.
pub fn offered() -> Option<News> {
    let n = FOUND.lock().unwrap().clone()?;
    (settings::skipped() != mark(&n)).then_some(n)
}

/// A new version of the server matters only to those who can install it.
fn found(n: Option<News>, host: Option<&Host>) {
    *FOUND.lock().unwrap() = n.filter(|n| matches!(n, News::Program(_)) || host.is_some_and(|h| h.admin));
    updates();
}

fn host() -> Result<Option<Host>> {
    service::first().map(|f| Host::ask(&f)).transpose()
}

/// Looks for new versions as long as the program runs: every hour in its server, and in the list of versions less often
/// or when the server has changed. A lack of network is not worth a message.
pub fn look_out() {
    std::thread::spawn(|| {
        let (mut told, mut last) = (String::new(), None);
        std::thread::sleep(FIRST);
        loop {
            if let Ok(h) = host() {
                if h.as_ref().is_some_and(|h| !h.version.is_empty()) && look::ask_again() {
                    service::ask_account(true);
                }
                if last.as_ref().is_none_or(|(known, at): &(Option<Host>, Instant)| *known != h || at.elapsed() >= EVERY) {
                    if let Ok(n) = check(h.as_ref()) {
                        found(n, h.as_ref());
                        last = Some((h, Instant::now()));
                        if let Some(n) = offered().filter(|n| mark(n) != told) {
                            note(match &n {
                                News::Program(r) => fill("Version {} is available. To install it, click the icon of the program.", &[&r.version]),
                                News::Server(v) => fill("Version {} of the server is available. To read about it, click the icon of the program.", &[v]),
                            });
                            told = mark(&n);
                        }
                    }
                }
            }
            let waiting = matches!(*FOUND.lock().unwrap(), Some(News::Server(_)));
            std::thread::sleep(if waiting { SOON } else { AGAIN });
        }
    });
}

/// How the work goes, visible to the window and to the thread that does it.
#[derive(Default)]
struct Progress {
    bytes: AtomicU64,
    installing: AtomicBool,
    cancelled: AtomicBool,
}

pub struct Update {
    release: Option<Release>,
    /// A version the server does not have yet, and whether the user can do something about it.
    server: Option<(String, bool)>,
    /// Tests give their own server.
    pub(super) host: fn() -> Result<Option<Host>>,
    checked: bool,
    work: Option<Arc<Progress>>,
    status: Status,
    jobs: Jobs<Self>,
    installable: bool,
    /// Whether this copy of the program can be replaced; tests give their own answer.
    pub(super) able: fn(&Release) -> bool,
}

impl Update {
    pub fn new() -> Self {
        Update { release: None, server: None, host, checked: false, work: None, status: Status::default(), jobs: Jobs::new(), installable: false, able: Release::installable }
    }

    fn look(&mut self, ctx: &Context) {
        let (able, host) = (self.able, self.host);
        self.jobs.start(ctx, move || {
            let h = host()?;
            let n = check(h.as_ref())?;
            found(n.clone(), h.as_ref());
            Ok((matches!(&n, Some(News::Program(r)) if able(r)), n, h.is_some_and(|h| h.admin)))
        }, |me, _, r| {
            me.checked = true;
            match r {
                Ok((i, n, admin)) => {
                    me.installable = i;
                    match n {
                        Some(News::Program(r)) => me.release = Some(r),
                        Some(News::Server(v)) => me.server = Some((v, admin)),
                        None => {}
                    }
                }
                Err(e) => me.status.error(&e),
            }
        });
    }

    fn skip_button(&mut self, ui: &mut Ui, n: &News) {
        if theme::button(ui, &tr("Skip this version"), Kind::Plain, true) {
            match settings::skip(&mark(n)) {
                Ok(()) => {
                    updates();
                    close(ui);
                }
                Err(e) => self.status.error(&e),
            }
        }
    }

    fn start(&mut self, ctx: &Context, r: Release) {
        let p = Arc::new(Progress::default());
        self.work = Some(p.clone());
        self.status.say("");
        let c = ctx.clone();
        self.jobs.start(
            ctx,
            move || {
                let dir = r.download(|n| {
                    p.bytes.store(n, Relaxed);
                    c.request_repaint();
                    !p.cancelled.load(Relaxed)
                })?;
                p.installing.store(true, Relaxed);
                c.request_repaint();
                r.install(&dir)
            },
            |me, _, r| {
                // After a success the new version stops this program in a moment.
                if let Err(e) = r {
                    me.work = None;
                    me.status.error(&e);
                }
            },
        );
    }
}

impl Drop for Update {
    /// Closing the window cancels the download. What is already being installed goes on.
    fn drop(&mut self) {
        if let Some(w) = &self.work {
            w.cancelled.store(true, Relaxed);
        }
    }
}

impl View for Update {
    fn title(&self) -> String {
        tr("Broccolino – update")
    }

    fn size(&self) -> Size {
        Size { width: 460.0, height: None }
    }

    fn name(&self) -> String {
        "update".into()
    }

    fn stays(&self) -> bool {
        self.work.is_some()
    }

    fn ui(&mut self, ui: &mut Ui) {
        while let Some(j) = self.jobs.next() {
            j(self);
        }
        if !self.checked && self.jobs.waiting == 0 {
            self.look(ui.ctx());
        }
        let text = match &self.release {
            Some(r) => fill("Version {} is available; this one is {}.", &[&r.version, crate::VERSION]),
            None if self.server.as_ref().is_some_and(|s| s.1) => fill("Version {} of the server is available.", &[&self.server.as_ref().unwrap().0]),
            None if self.server.is_some() => fill("This is version {}. A newer one will be offered when the server has it.", &[crate::VERSION]),
            None if !self.checked => tr("Checking for a new version…"),
            None if self.status.text.is_empty() => fill("This is the newest version, {}.", &[crate::VERSION]),
            None => fill("This is version {}.", &[crate::VERSION]),
        };
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(64.0), egui::Sense::hover());
            theme::picture(ui, &look::icon(64), r);
            ui.add_space(8.0);
            ui.vertical(|ui| {
                theme::title(ui, "Broccolino");
                ui.label(text);
            });
        });
        if let (Some(w), Some(r)) = (&self.work, &self.release) {
            let (n, all) = (w.bytes.load(Relaxed), r.size().max(1));
            let installing = w.installing.load(Relaxed);
            let (bar, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 6.0), egui::Sense::hover());
            ui.painter().rect_filled(bar, 3.0, theme::line());
            ui.painter().rect_filled(bar.with_max_x(bar.min.x + bar.width() * (n as f32 / all as f32).min(1.0)), 3.0, theme::leaf());
            theme::small(ui, &if installing { tr("Installing… The program will start again by itself.") } else { fill("Downloading: {} of {}", &[&size(n), &size(all)]) });
            if !installing {
                close_on_esc(ui);
            }
            return;
        }
        self.status.show(ui);
        if let Some((v, _)) = self.server.clone().filter(|s| s.1) {
            theme::small(ui, &tr("It has to be installed on the server. Afterwards this program will offer its own update."));
            ui.horizontal(|ui| {
                self.skip_button(ui, &News::Server(v.clone()));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if theme::button(ui, &tr("What is new"), Kind::Main, true) {
                        match open::page(&notes(&v)) {
                            Ok(()) => close(ui),
                            Err(e) => self.status.error(&e),
                        }
                    }
                });
            });
            return close_on_esc(ui);
        }
        let Some(r) = self.release.clone() else {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                if theme::button(ui, &tr("Close"), Kind::Main, true) {
                    close(ui);
                }
            });
            return close_on_esc(ui);
        };
        ui.horizontal(|ui| {
            self.skip_button(ui, &News::Program(r.clone()));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                // A copy unpacked by hand has to be replaced by hand; the page is also the way out after a failure.
                if self.installable && theme::button(ui, &tr("Update"), Kind::Main, true) {
                    self.start(ui.ctx(), r);
                }
                if (!self.installable || !self.status.text.is_empty()) && theme::button(ui, &tr("Download page"), if self.installable { Kind::Plain } else { Kind::Main }, true) {
                    if let Err(e) = open::page(PAGE) {
                        self.status.error(&e);
                    }
                }
            });
        });
        close_on_esc(ui);
    }
}
