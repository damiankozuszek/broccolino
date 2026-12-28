//! A new version: the program looks for it by itself, and installs it after one click.
use super::service::{note, updates};
use super::theme::{self, Kind, Status};
use super::*;
use crate::client::update::{check, Release, PAGE};
use crate::client::{open, settings};
use crate::i18n::{fill, tr};
use crate::util::size;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::Mutex;

const FIRST: Duration = Duration::from_secs(60);
const EVERY: Duration = Duration::from_secs(6 * 3600);

static FOUND: Mutex<Option<Release>> = Mutex::new(None);

/// The version to offer in the menu; not one that the user does not want.
pub fn offered() -> Option<String> {
    let v = FOUND.lock().unwrap().as_ref()?.version.clone();
    (settings::skipped() != v).then_some(v)
}

fn found(r: Option<Release>) {
    *FOUND.lock().unwrap() = r;
    updates();
}

/// Looks for new versions as long as the program runs. A lack of network is not worth a message.
pub fn look_out() {
    std::thread::spawn(|| {
        let mut told = String::new();
        std::thread::sleep(FIRST);
        loop {
            if let Ok(r) = check() {
                found(r);
                if let Some(v) = offered().filter(|v| *v != told) {
                    note(fill("Version {} is available. To install it, click the icon of the program.", &[&v]));
                    told = v;
                }
            }
            std::thread::sleep(EVERY);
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
        Update { release: None, checked: false, work: None, status: Status::default(), jobs: Jobs::new(), installable: false, able: Release::installable }
    }

    fn look(&mut self, ctx: &Context) {
        let able = self.able;
        self.jobs.start(ctx, move || check().map(|r| (r.as_ref().is_some_and(able), r)), |me, _, r| {
            me.checked = true;
            match r {
                Ok((i, r)) => {
                    found(r.clone());
                    (me.installable, me.release) = (i, r);
                }
                Err(e) => me.status.error(&e),
            }
        });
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
            None if !self.checked => tr("Checking for a new version…"),
            None if self.status.text.is_empty() => fill("This is the newest version, {}.", &[crate::VERSION]),
            None => fill("This is version {}.", &[crate::VERSION]),
        };
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(64.0), egui::Sense::hover());
            theme::picture(ui, &crate::broccoli::icon(64), r);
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
            ui.painter().rect_filled(bar, 3.0, theme::LINE);
            ui.painter().rect_filled(bar.with_max_x(bar.min.x + bar.width() * (n as f32 / all as f32).min(1.0)), 3.0, theme::LEAF);
            theme::small(ui, &if installing { tr("Installing… The program will start again by itself.") } else { fill("Downloading: {} of {}", &[&size(n), &size(all)]) });
            if !installing {
                close_on_esc(ui);
            }
            return;
        }
        self.status.show(ui);
        let Some(r) = self.release.clone() else {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                if theme::button(ui, &tr("Close"), Kind::Main, true) {
                    close(ui);
                }
            });
            return close_on_esc(ui);
        };
        ui.horizontal(|ui| {
            if theme::button(ui, &tr("Skip this version"), Kind::Plain, true) {
                match settings::skip(&r.version) {
                    Ok(()) => {
                        updates();
                        close(ui);
                    }
                    Err(e) => self.status.error(&e),
                }
            }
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
