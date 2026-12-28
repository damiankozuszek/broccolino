//! Configuration: connecting this computer with a server, the settings and disconnecting.
use super::theme::{self, Field, Kind, Status};
use super::*;
use crate::client::{find_server, forget, init, init_virtual, is_virtual, keeps_all, login, open, set_keep_all, settings, Config};
use crate::i18n::{fill, tr, Lang};
use anyhow::bail;
use std::path::PathBuf;

/// The connection the window shows.
#[derive(Clone)]
pub struct Linked {
    pub root: PathBuf,
    pub server: String,
    pub email: String,
    pub device: String,
}

pub struct Setup {
    linked: Option<Linked>,
    server: String,
    email: String,
    password: String,
    device: String,
    folder: String,
    keep: bool,
    /// The folder is not empty: is connecting it what the user wants?
    ask: Option<String>,
    /// Is disconnecting what the user wants?
    leaving: bool,
    status: Status,
    jobs: Jobs<Self>,
    started: bool,
}

/// The name of a device without characters that must not be in the names of conflict files.
pub fn device_name(s: &str) -> String {
    s.trim().chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).take(40).collect()
}

fn home() -> PathBuf {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default()
}

/// The most common error in simpler words, the others unchanged.
fn explain(e: &anyhow::Error) -> String {
    if e.chain().any(|c| c.to_string().starts_with("no connection")) {
        tr("There is no connection with the server. Check the address and whether the server is running.")
    } else {
        theme::sentence(&crate::i18n::error(e))
    }
}

impl Setup {
    /// Without `linked` a new connection can be made.
    pub fn new(linked: Option<Linked>) -> Self {
        let (server, email) = settings::last_login();
        let (server, email, device, folder) = match &linked {
            Some(l) => (l.server.clone(), l.email.clone(), l.device.clone(), l.root.clone()),
            None => (server, email, device_name(&crate::util::computer_name()), home().join("Broccolino")),
        };
        // The program no longer knows the password: it has a key of its own. The dots only show that one was given.
        let password = if linked.is_some() { "**********".into() } else { String::new() };
        let keep = linked.as_ref().is_some_and(|l| keeps_all(&l.root));
        Setup { linked, server, email, password, device, folder: folder.display().to_string(), keep, ask: None, leaving: false, status: Status::default(), jobs: Jobs::new(), started: false }
    }

    fn intro(&self) -> String {
        if self.linked.is_some() {
            tr("This computer is connected with the server. Changes synchronize by themselves, also after a restart.")
        } else if cfg!(windows) {
            tr("All the files from the server will appear in Explorer. Only those you open, or choose to have always at hand, take up space on the disk.")
        } else {
            tr("All the files from the server will appear in a folder on this computer, and changes will synchronize both ways.")
        }
    }

    fn connect(&mut self, ctx: &Context, sure: bool) {
        let (server, email, device) = (self.server.trim().to_string(), self.email.trim().to_string(), device_name(&self.device));
        let (password, folder, keep) = (self.password.clone(), PathBuf::from(self.folder.trim()), self.keep);
        if [&server, &email, &password, &device].iter().any(|t| t.is_empty()) || !folder.is_absolute() {
            return self.status.fail(tr("Fill in all the fields; the folder needs its full path."));
        }
        if !sure && std::fs::read_dir(&folder).is_ok_and(|mut d| d.next().is_some()) {
            self.ask = Some(tr("This folder is not empty. Connect it anyway?\n\nEverything in it will be sent to the server and merged with the files there."));
            return;
        }
        self.status.say(tr("Connecting to the server…"));
        self.jobs.start(
            ctx,
            move || {
                std::fs::create_dir_all(&folder)?;
                if crate::client::is_connected(&folder) {
                    bail!("this folder is already connected with a server");
                }
                let server = find_server(&server)?;
                let key = login(&server, &email, &password, &device)?;
                let cfg = Config { server, remote: "/".into(), device, key };
                let made = if cfg!(windows) { init_virtual(&folder, &cfg, true).and_then(|_| set_keep_all(&folder, keep)) } else { init(&folder, &cfg) };
                if let Err(e) = made {
                    forget(&cfg); // an unused device should not stay on the list in the panel
                    return Err(e);
                }
                let _ = settings::remember(Some((&cfg.server, &email)));
                Ok(Linked { root: folder, server: cfg.server, email, device: cfg.device })
            },
            |me, _, r| match r {
                Err(e) => me.status.fail(explain(&e)),
                Ok(l) => {
                    let root = l.root.clone();
                    *me = Setup { status: std::mem::take(&mut me.status), started: true, ..Setup::new(Some(l)) };
                    me.status.say(tr("Connected. The files from the server are appearing in the folder."));
                    if let Err(e) = service::connected(root) {
                        me.status.fail(fill("The folder works, but it will not start together with the system: {}", &[&crate::i18n::error(&e)]));
                    }
                }
            },
        );
    }

    fn browse(&mut self, ctx: &Context) {
        let ask = rfd::AsyncFileDialog::new().set_title(tr("Choose a place; a Broccolino folder will be created in it")).set_directory(home()).pick_folder();
        self.jobs.start(ctx, move || Ok(pollster::block_on(ask)), |me, _, r| {
            if let Ok(Some(f)) = r {
                me.folder = f.path().join("Broccolino").display().to_string();
            }
        });
    }

    fn languages(&mut self, ui: &mut Ui) {
        let (now, auto) = (settings::language(), fill("Like the system ({})", &[Lang::from_system().name()]));
        let mut chosen = None;
        ui.name_inputs(tr("Language"), |ui| {
            egui::ComboBox::from_id_salt("language").width(190.0).selected_text(now.map_or(auto.clone(), |l| l.name().into())).show_ui(ui, |ui| {
            for l in std::iter::once(None).chain(Lang::all().map(Some)) {
                if ui.selectable_label(l == now, l.map_or(auto.clone(), |l| l.name().into())).clicked() {
                    chosen = Some(l);
                }
            }
        })
        });
        if let Some(l) = chosen {
            match service::set_language(l) {
                Ok(()) => self.status.say(""),
                Err(e) => self.status.error(&e),
            }
        }
    }
}

impl View for Setup {
    fn title(&self) -> String {
        tr("Broccolino – configuration")
    }

    fn size(&self) -> Size {
        Size { width: 540.0, height: None }
    }

    fn name(&self) -> String {
        "setup".into()
    }

    fn ui(&mut self, ui: &mut Ui) {
        while let Some(j) = self.jobs.next() {
            j(self);
        }
        let first = !std::mem::replace(&mut self.started, true);
        ui.horizontal_top(|ui| {
            let (r, _) = ui.allocate_exact_size(egui::Vec2::splat(96.0), egui::Sense::hover());
            theme::picture(ui, &crate::broccoli::icon(96), r);
            ui.add_space(8.0);
            ui.vertical(|ui| {
                theme::title(ui, "Broccolino");
                ui.label(self.intro());
            });
        });
        let fixed = self.linked.is_some();
        let free = self.jobs.waiting == 0;
        let mut enter = false;
        for (label, hint, value, password) in [
            ("Server address", tr("e.g. 192.168.1.10 or files.example.com"), &mut self.server, false),
            ("E-mail", String::new(), &mut self.email, false),
            ("Password", String::new(), &mut self.password, true),
            ("Name of this computer", String::new(), &mut self.device, false),
        ] {
            let empty = value.is_empty();
            let r = Field { label: &tr(label), hint, password, read_only: fixed, ..Default::default() }.show(ui, value);
            if first && !fixed && empty && ui.memory(|m| m.focused().is_none()) {
                r.request_focus();
            }
            enter |= r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        }
        ui.horizontal(|ui| {
            let text = tr("Choose…");
            let side = if fixed { 0.0 } else { theme::button_width(ui, &text) + 8.0 };
            let width = ui.available_width() - side;
            Field { label: &tr("Folder on this computer"), read_only: fixed, width, ..Default::default() }.show(ui, &mut self.folder);
            if !fixed {
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Max), |ui| {
                    if theme::button(ui, &text, Kind::Plain, free) {
                        self.browse(ui.ctx());
                    }
                });
            }
        });
        let root = self.linked.as_ref().map(|l| l.root.clone());
        if cfg!(windows) && root.as_ref().is_none_or(|r| is_virtual(r)) && theme::mark(ui, &tr("Keep everything on this computer"), self.keep, false, free) {
            self.keep = !self.keep;
            if let Some(r) = &root {
                match set_keep_all(r, self.keep) {
                    Ok(()) if self.keep => self.status.say(tr("All the files will be downloaded to this computer.")),
                    Ok(()) => self.status.say(tr("Downloaded files stay on the disk; new ones will be downloaded when opened.")),
                    Err(e) => {
                        self.keep = !self.keep;
                        self.status.error(&e.context("the setting could not be changed"));
                    }
                }
            }
        }
        ui.horizontal(|ui| {
            let label = theme::small(ui, &tr("Language"));
            ui.scope(|ui| self.languages(ui)).response.labelled_by(label.id);
        });
        ui.horizontal(|ui| {
            theme::small(ui, &fill("This is version {}.", &[crate::VERSION]));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if theme::button(ui, &tr("Check for updates"), Kind::Plain, true) {
                    show(Update::new);
                }
            });
        });
        self.status.show(ui);
        ui.horizontal(|ui| match root {
            Some(r) => {
                for (text, path) in [("Open folder", r.clone()), ("Log", service::log_path(&r))] {
                    if theme::button(ui, &tr(text), Kind::Plain, true) {
                        if let Err(e) = open::path(&path) {
                            self.status.error(&e);
                        }
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                    if theme::button(ui, &tr("Disconnect"), Kind::Red, free) {
                        self.leaving = true;
                    }
                });
            }
            None => drop(ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                if theme::button(ui, &tr("Connect"), Kind::Main, free) || enter && free {
                    self.connect(ui.ctx(), false);
                }
            })),
        });
        if let Some(q) = &self.ask {
            if let Some(yes) = theme::confirm(ui, q, &tr("Connect"), Kind::Main) {
                self.ask = None;
                if yes {
                    self.connect(&ui.ctx().clone(), true);
                }
            }
        } else if let (true, Some(l)) = (self.leaving, &self.linked) {
            if let Some(yes) = theme::confirm(ui, &service::question_before_leaving(&l.root), &tr("Disconnect"), Kind::Red) {
                self.leaving = false;
                if yes {
                    if let Err(e) = service::leave(&l.root) {
                        self.status.error(&e.context("the folder could not be disconnected"));
                    }
                }
            }
        } else {
            close_on_esc(ui);
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn typed_values_are_tidied() {
        assert_eq!(super::device_name("My computer/ż"), "My_computer_ż");
    }
}
