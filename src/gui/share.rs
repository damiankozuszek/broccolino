//! Sharing files and folders with other users and through public links.
use super::model::*;
use super::theme::{self, Field, Kind, Status};
use super::*;
use crate::accounts::may::{ALL, DOWNLOAD, SHARE, UPLOAD, VIEW};
use crate::client::api::{encode, Api};
use crate::client::remote::Remote;
use crate::i18n::{count, fill, tr};
use serde_json::{json, Value};
use std::path::PathBuf;

/// What of a link can be changed: rights, days, password, whether to remove the password.
type Fields = (i64, String, String, bool);

/// What to copy after saving a link.
#[derive(Clone, Copy, PartialEq)]
enum Copy_ {
    Nothing,
    Page,
    Image,
    Download,
}

pub struct Share {
    files: Vec<PathBuf>,
    /// The connected folder, when `paths` are already known and need not be found from `files`.
    root: Option<PathBuf>,
    /// The share to be opened for changing right away.
    edit: Option<Value>,
    /// Paths on the server.
    paths: Vec<String>,
    dirs: bool,
    /// What we ourselves are allowed.
    limit: i64,
    perms: i64,
    /// A public link instead of a person.
    link: bool,
    have: Vec<Value>,
    picked: Option<usize>,
    find: String,
    /// The text to search for, and since when it has not changed.
    typed: Option<(String, f64)>,
    asked: u32,
    found: Vec<Value>,
    person: Option<usize>,
    days: String,
    pass: String,
    no_pass: bool,
    /// The saved link we are changing, and the state of the fields when it was saved.
    saved: Option<Value>,
    last: Option<Fields>,
    api: Option<Arc<Api>>,
    status: Status,
    jobs: Jobs<Self>,
    started: bool,
}

impl Share {
    /// Shares files from a connected folder.
    pub fn new(files: Vec<PathBuf>) -> Self {
        let dirs = files.iter().any(|f| f.is_dir());
        Share {
            files, root: None, edit: None, paths: vec![], dirs, limit: ALL, perms: VIEW | DOWNLOAD, link: false, have: vec![], picked: None, find: String::new(), typed: None, asked: 0, found: vec![], person: None,
            days: "90".into(), pass: String::new(), no_pass: false, saved: None, last: None, api: None, status: Status::default(), jobs: Jobs::new(), started: false,
        }
    }

    /// Changes a share chosen from the list; `items` are paths on the server and whether they are folders.
    pub fn change(root: PathBuf, items: Vec<(String, bool)>, who: Value) -> Self {
        let dirs = items.iter().any(|i| i.1);
        let paths: Vec<String> = items.into_iter().map(|i| i.0).collect();
        Share { paths: paths.clone(), root: Some(root), edit: Some(who), dirs, ..Share::new(paths.iter().map(PathBuf::from).collect()) }
    }

    fn start(&mut self, ctx: &Context) {
        self.status.say(tr("Connecting to the server…"));
        let (files, given) = (self.files.clone(), self.root.clone().map(|r| (r, self.paths.clone())));
        self.jobs.start(
            ctx,
            move || {
                if let Some((root, paths)) = given {
                    let api = Api::open(&root)?;
                    let has = who_has(&api, &paths)?;
                    return Ok((api, paths, has));
                }
                let (root, _) = Remote::place(files.first().context("choose a file or a folder from inside a connected folder")?)?;
                let api = Api::open(&root)?;
                let mut paths = Vec::new();
                for f in &files {
                    let (r, p) = Remote::place(f)?;
                    if r == root && !p.is_empty() {
                        paths.push(api.path(&p));
                    }
                }
                anyhow::ensure!(!paths.is_empty(), "choose a file or a folder from inside a connected folder");
                let has = who_has(&api, &paths)?;
                Ok((api, paths, has))
            },
            |me, _, r| match r {
                Err(e) => me.status.error(&e),
                Ok((api, paths, (have, limit))) => {
                    (me.api, me.paths, me.limit) = (Some(Arc::new(api)), paths, limit);
                    me.perms &= limit;
                    me.status.say("");
                    let edit = me.edit.take().and_then(|e| have.iter().position(|h| h["id"] == e["id"] && h["token"] == e["token"]));
                    me.set_access(have);
                    if let Some(i) = edit {
                        me.picked = Some(i);
                        me.edit_access(i);
                    }
                }
            },
        );
    }

    fn set_access(&mut self, have: Vec<Value>) {
        let kept = self.picked.and_then(|i| self.have.get(i)).map(|h| (h["id"].clone(), h["token"].clone()));
        self.picked = kept.and_then(|k| have.iter().position(|h| (&h["id"], &h["token"]) == (&k.0, &k.1)));
        self.have = have;
    }

    fn forget_link(&mut self) {
        (self.saved, self.last, self.no_pass) = (None, None, false);
        self.days = "90".into();
        self.pass.clear();
    }

    /// Moves an existing share into the fields, so that it can be changed.
    fn edit_access(&mut self, i: usize) {
        let h = self.have[i].clone();
        self.perms = h["perms"].as_i64().unwrap_or(0);
        self.link = is_public(&h);
        self.forget_link();
        if self.link {
            self.show_link(h);
        } else {
            let p = if h["guest"].is_object() { h["guest"].clone() } else { h };
            (self.find, self.typed) = (text_of(&p["name"]), None);
            self.asked += 1;
            (self.found, self.person) = (vec![p], Some(0));
        }
        self.status.say("");
    }

    fn show_link(&mut self, l: Value) {
        (self.days, self.no_pass) = (days_left(&l), false);
        self.pass.clear();
        self.saved = Some(l);
        self.last = Some(self.fields());
    }

    fn fields(&self) -> Fields {
        (self.perms & !SHARE, self.days.trim().into(), self.pass.clone(), self.no_pass)
    }

    /// Creates the link or saves the changes; when nothing has changed, uses at once what is there.
    fn save_link(&mut self, ctx: &Context, then: Copy_) {
        let now = self.fields();
        if self.saved.is_some() && self.last.as_ref() == Some(&now) {
            return self.link_ready(ctx, then);
        }
        let Some(api) = self.api.clone() else { return };
        let (perms, days, pass, no_pass) = now;
        let old = self.saved.clone().unwrap_or_default();
        let until = match deadline(&days, self.last.as_ref().map(|l| l.1.as_str()), old["until"].as_i64(), chrono::Utc::now().timestamp()) {
            Ok(u) => u,
            Err(e) => return self.status.error(&e),
        };
        let mut body = json!({ "paths": self.paths, "perms": perms, "until": until });
        if self.saved.is_some() {
            body["id"] = old["id"].clone();
        }
        if !pass.is_empty() || no_pass {
            body["password"] = pass.into();
        }
        let paths = self.paths.clone();
        self.status.say(tr("Saving…"));
        self.jobs.start(
            ctx,
            move || Ok((api.post("link", &body)?, who_has(&api, &paths)?.0)),
            move |me, ctx, r| match r {
                Err(e) => me.status.error(&e),
                Ok((l, have)) => {
                    me.show_link(l);
                    me.set_access(have);
                    me.link_ready(ctx, then);
                }
            },
        );
    }

    fn link_ready(&mut self, ctx: &Context, how: Copy_) {
        let (Some(api), Some(l)) = (&self.api, &self.saved) else { return };
        let url = api.link(l["token"].as_str().unwrap_or(""));
        let (text, done) = match how {
            Copy_::Nothing => return self.status.say(tr("Link changes saved.")),
            Copy_::Page => (url, tr("Link copied.")),
            Copy_::Image => {
                let v: Vec<String> = self.files.iter().filter(|f| is_image(f)).map(|f| format!("{url}/open/{}", encode(&name(f)))).collect();
                (v.join("\n"), if v.len() > 1 { tr("Image addresses copied.") } else { tr("Image address copied.") })
            }
            Copy_::Download => {
                let n = match &self.files[..] {
                    [one] if self.dirs => name(one) + ".zip",
                    [one] => name(one),
                    _ => "Broccolino.zip".into(),
                };
                (format!("{url}/get/{}", encode(&n)), tr("Download link copied."))
            }
        };
        ctx.copy_text(text);
        self.status.say(done);
    }

    fn take_away(&mut self, ctx: &Context, h: Value) {
        let Some(api) = self.api.clone() else { return };
        let link = h["token"].is_string();
        let done = if is_public(&h) { tr("The link no longer works.") } else { fill("{} no longer has access.", &[access(&h).split('\n').next().unwrap_or("")]) };
        let (paths, gone) = (self.paths.clone(), h["id"].clone());
        self.jobs.start(
            ctx,
            move || {
                if link { api.post("unlink", &json!({ "id": h["id"] }))? } else { api.post("unshare", &json!({ "id": h["share"], "user": h["id"] }))? };
                who_has(&api, &paths)
            },
            move |me, _, r| match r {
                Err(e) => me.status.error(&e),
                Ok((have, _)) => {
                    if link && me.saved.as_ref().is_some_and(|l| l["id"] == gone) {
                        me.forget_link();
                    }
                    me.set_access(have);
                    me.status.say(done);
                }
            },
        );
    }

    fn search(&mut self, ctx: &Context, q: String) {
        self.asked += 1;
        let mine = self.asked;
        if q.chars().count() < 2 {
            (self.found, self.person) = (vec![], None);
            return;
        }
        let Some(api) = self.api.clone() else { return };
        self.jobs.start(
            ctx,
            move || api.get(&format!("people?q={}", encode(&q))),
            move |me, _, r| {
                if me.asked != mine {
                    return; // something else has been typed in the meantime
                }
                match r {
                    Err(e) => me.status.error(&e),
                    Ok(v) => {
                        me.found = list_of(&v);
                        me.person = (me.found.len() == 1).then_some(0);
                        me.status.say(if me.found.is_empty() { tr("Nobody matches.") } else { String::new() });
                    }
                }
            },
        );
    }

    fn give(&mut self, ctx: &Context) {
        let Some(who) = self.person.and_then(|i| self.found.get(i)).cloned() else {
            return self.status.fail(if self.found.is_empty() { tr("Type at least two letters of the name and choose the person.") } else { tr("Choose a person from the list.") });
        };
        let Some(api) = self.api.clone() else { return };
        let (paths, perms) = (self.paths.clone(), if self.dirs { self.perms } else { self.perms & !UPLOAD });
        self.status.say(tr("Sharing…"));
        self.jobs.start(
            ctx,
            move || {
                api.post("share", &json!({ "paths": paths, "user": who["id"], "perms": perms }))?;
                Ok((who_has(&api, &paths)?.0, who))
            },
            |me, _, r| match r {
                Err(e) => me.status.error(&e),
                Ok((have, who)) => {
                    me.find.clear();
                    (me.found, me.person) = (vec![], None);
                    me.set_access(have);
                    me.status.say(fill("Shared with: {}.", &[&text_of(&who["name"])]));
                }
            },
        );
    }

    fn note(&self) -> String {
        let p = self.perms;
        if p & VIEW == 0 && p & UPLOAD != 0 {
            tr("Upload only: this person will add files to the folder but will not see what is in it.")
        } else if p & (VIEW | DOWNLOAD) == VIEW {
            tr("Without downloading, the files are visible only in the browser. Still, whatever is on the screen can always be copied, even with a photo of it.")
        } else if self.link {
            tr("Anyone you give the address to will see the files.")
        } else if self.dirs {
            tr("The folder will appear next to this person's own ones, on their computer too. It takes up only your space.")
        } else {
            tr("This person will find it in their panel, below the list of files.")
        }
    }

    fn existing(&mut self, ui: &mut Ui, ready: bool) {
        let have = &self.have;
        if let Some(p) = theme::list(ui, "have", have.len().min(3) as f32 * theme::ROW + 2.0, have.len(), &|i| self.picked == Some(i), &|i| access(&have[i])) {
            self.picked = Some(p.row);
            if p.double {
                self.edit_access(p.row);
            }
        }
        let Some((i, h)) = self.picked.and_then(|i| Some((i, self.have.get(i)?.clone()))) else { return };
        ui.horizontal(|ui| {
            let public = is_public(&h);
            if public && theme::button(ui, &tr("Copy link"), Kind::Plain, ready) {
                if let Some(a) = &self.api {
                    ui.ctx().copy_text(a.link(h["token"].as_str().unwrap_or("")));
                    self.status.say(tr("Link copied."));
                }
            }
            if theme::button(ui, &tr("Change"), Kind::Plain, ready) {
                self.edit_access(i);
            }
            if theme::button(ui, &if public { tr("Delete link") } else { tr("Take access away") }, Kind::Red, ready) {
                self.take_away(ui.ctx(), h);
            }
        });
        ui.add_space(4.0);
    }

    fn person_ui(&mut self, ui: &mut Ui, ready: bool, first: bool) {
        let r = Field { hint: tr("Name or the full e-mail of the person"), ..Default::default() }.show(ui, &mut self.find);
        if first {
            r.request_focus();
        }
        let now = ui.input(|i| i.time);
        if r.changed() {
            self.typed = Some((self.find.trim().to_string(), now));
            ui.ctx().request_repaint_after(Duration::from_millis(260));
        }
        if ready && self.typed.as_ref().is_some_and(|t| now - t.1 >= 0.25) {
            let q = self.typed.take().map_or(String::new(), |t| t.0);
            self.search(ui.ctx(), q);
        }
        if !self.found.is_empty() {
            let found = &self.found;
            if let Some(p) = theme::list(ui, "found", found.len().min(3) as f32 * theme::ROW + 2.0, found.len(), &|i| self.person == Some(i), &|i| format!("{}\n{}", text_of(&found[i]["name"]), text_of(&found[i]["email"]))) {
                self.person = Some(p.row);
            }
        }
    }

    fn link_ui(&mut self, ui: &mut Ui) {
        let half = (ui.available_width() - 12.0) / 2.0;
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            let label = if self.saved.is_some() { tr("Days left") } else { tr("Days it works") };
            let r = Field { label: &label, hint: tr("no expiry"), width: half, ..Default::default() }.show(ui, &mut self.days).changed();
            if r {
                self.days.retain(|c| c.is_ascii_digit());
                self.days.truncate(5);
            }
            Field { label: &tr("Link password"), hint: tr("optional"), width: half, ..Default::default() }.show(ui, &mut self.pass);
        });
        let Some(l) = &self.saved else { return };
        if l["password"] == true && theme::mark(ui, &tr("Remove the current password"), self.no_pass, false, true) {
            self.no_pass = !self.no_pass;
        }
        if let (Some(a), Some(l)) = (&self.api, &self.saved) {
            let mut url = a.link(l["token"].as_str().unwrap_or(""));
            Field { label: &tr("Link address"), read_only: true, ..Default::default() }.show(ui, &mut url);
        }
    }

    fn kinds_of_link(&self) -> Vec<(Copy_, String)> {
        let p = self.perms;
        [
            (p & VIEW != 0, Copy_::Page, "Copy link to view"),
            (p & VIEW != 0 && self.files.iter().any(|f| is_image(f)), Copy_::Image, "Copy link that opens in the browser"),
            (p & DOWNLOAD != 0, Copy_::Download, "Copy link to download"),
            (p & VIEW == 0, Copy_::Page, "Copy link for uploading files"),
        ]
        .into_iter()
        .filter(|x| x.0)
        .map(|x| (x.1, tr(x.2)))
        .collect()
    }

    fn bottom(&mut self, ui: &mut Ui, ready: bool) {
        ui.horizontal(|ui| {
            if theme::button(ui, &tr("Close"), Kind::Plain, true) {
                close(ui);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                if !self.link {
                    if theme::button(ui, &tr("Share"), Kind::Main, ready) {
                        self.give(ui.ctx());
                    }
                    return;
                }
                ui.spacing_mut().item_spacing.x = 2.0;
                let more = theme::button_sized(ui, "▾", Kind::Main, ready, egui::vec2(30.0, theme::CONTROL)).on_hover_text(tr("Other kinds of link"));
                let mut how = None;
                egui::Popup::menu(&more).show(|ui| {
                    for (c, label) in self.kinds_of_link() {
                        if ui.add(egui::Button::new(label).wrap_mode(egui::TextWrapMode::Extend)).clicked() {
                            how = Some(c);
                        }
                    }
                });
                if theme::button(ui, &tr("Copy link"), Kind::Main, ready) {
                    how = Some(Copy_::Page);
                }
                ui.add_space(8.0);
                if self.saved.is_some() && theme::button(ui, &tr("Save"), Kind::Plain, ready) {
                    how = Some(Copy_::Nothing);
                }
                if let Some(c) = how {
                    self.save_link(ui.ctx(), c);
                }
            });
        });
    }
}

impl View for Share {
    fn title(&self) -> String {
        match &self.files[..] {
            [one] => fill("Share: {}", &[&name(one)]),
            _ => fill("Share: {}", &[&count("{} item|{} items", self.files.len() as u64)]),
        }
    }

    fn size(&self) -> Size {
        Size { width: 540.0, height: None }
    }

    fn ui(&mut self, ui: &mut Ui) {
        let first = !std::mem::replace(&mut self.started, true);
        if first {
            self.start(ui.ctx());
        }
        while let Some(j) = self.jobs.next() {
            j(self);
        }
        let ready = self.api.is_some() && self.jobs.waiting == 0;
        theme::title(ui, &self.title());
        if !self.have.is_empty() {
            self.existing(ui, ready);
        }
        theme::head(ui, &tr("With whom?"));
        ui.columns(2, |c| {
            if theme::mark(&mut c[0], &tr("Another user"), !self.link, true, true) {
                self.link = false;
                self.status.say("");
            }
            if theme::mark(&mut c[1], &tr("Public link"), self.link, true, true) {
                self.link = true;
                self.status.say("");
            }
        });
        if !self.link {
            self.person_ui(ui, self.api.is_some(), first);
        }
        ui.add_space(4.0);
        theme::head(ui, &tr("Permissions"));
        let offered = BITS.iter().filter(|b| !(b.0 == SHARE && self.link || b.0 == UPLOAD && !self.dirs));
        ui.columns(2, |c| {
            for (i, (bit, label)) in offered.enumerate() {
                if theme::mark(&mut c[i % 2], &tr(label), self.perms & bit != 0, false, self.limit & bit != 0) {
                    self.perms = toggle(self.perms, *bit) & self.limit;
                }
            }
        });
        theme::small(ui, &self.note());
        if self.link {
            self.link_ui(ui);
        }
        self.status.show(ui);
        self.bottom(ui, ready);
        close_on_esc(ui);
    }
}
