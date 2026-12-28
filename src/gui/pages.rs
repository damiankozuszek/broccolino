//! Recent changes, shares and the trash of the account a folder is connected with.
use super::model::*;
use super::theme::{self, Field, Kind, Status};
use super::*;
use crate::client::api::Api;
use crate::client::open;
use crate::i18n::{fill, tr};
use crate::util::size;
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum What {
    Recent,
    Shares,
    Trash,
}

const TABS: [&str; 3] = ["With other people", "Public links", "Shared with me"];

pub struct Page {
    what: What,
    root: PathBuf,
    api: Option<Arc<Api>>,
    items: Vec<Entry>,
    /// How long the trash is kept, in seconds.
    keep: i64,
    tab: usize,
    find: String,
    /// Chosen rows by their text, so that they stay chosen after the list is read again.
    chosen: BTreeSet<String>,
    /// Where a selection with Shift begins.
    anchor: usize,
    /// A question to answer before doing something, the word on the button and what to do.
    ask: Option<(String, String, Act)>,
    status: Status,
    jobs: Jobs<Self>,
    started: bool,
}

/// Work on the server that changes the list, with the message about its success.
type Act = Box<dyn FnOnce(&Api) -> Result<String> + Send>;

/// The items of the page, and how long the trash is kept.
fn load(a: &Api, what: What) -> Result<(Vec<Entry>, i64)> {
    Ok(match what {
        What::Recent => (list_of(&a.get("recent")?).iter().map(recent_entry).collect(), 0),
        What::Trash => {
            let v = a.get("trash")?;
            let (keep, now) = (v["keep"].as_i64().unwrap_or(0), chrono::Utc::now().timestamp());
            (list_of(&v["items"]).iter().map(|x| trash_entry(x, keep, now)).collect(), keep)
        }
        What::Shares => (share_entries(&a.get("shares")?, &a.get("links")?), 0),
    })
}

impl Page {
    pub fn new(what: What, root: PathBuf) -> Self {
        Page { what, root, api: None, items: vec![], keep: 0, tab: 0, find: String::new(), chosen: BTreeSet::new(), anchor: 0, ask: None, status: Status::default(), jobs: Jobs::new(), started: false }
    }

    fn start(&mut self, ctx: &Context) {
        self.status.say(tr("Connecting to the server…"));
        let (what, root) = (self.what, self.root.clone());
        self.jobs.start(
            ctx,
            move || {
                let api = Api::open(&root)?;
                let v = load(&api, what)?;
                Ok((api, v))
            },
            |me, _, r| match r {
                Err(e) => me.status.error(&e),
                Ok((api, v)) => {
                    me.api = Some(Arc::new(api));
                    me.set(v);
                    me.status.say("");
                }
            },
        );
    }

    fn set(&mut self, (items, keep): (Vec<Entry>, i64)) {
        (self.items, self.keep) = (items, keep);
        self.chosen.retain(|t| self.items.iter().any(|e| e.text == *t));
    }

    /// Does something and reads the list again. Also after an error, because a part may have succeeded.
    fn act(&mut self, ctx: &Context, f: Act) {
        let Some(api) = self.api.clone() else { return };
        let what = self.what;
        self.status.say(tr("Just a moment…"));
        self.jobs.start(
            ctx,
            move || {
                let done = f(&api);
                Ok((done, load(&api, what)?))
            },
            |me, _, r| match r {
                Err(e) => me.status.error(&e),
                Ok((done, v)) => {
                    me.set(v);
                    match done {
                        Ok(t) => me.status.say(t),
                        Err(e) => me.status.error(&e),
                    }
                }
            },
        );
    }

    /// Numbers of the items that match the typed text.
    fn shown(&self) -> Vec<usize> {
        let q = self.find.trim().to_lowercase();
        (0..self.items.len()).filter(|i| self.items[*i].tab == self.tab && (q.is_empty() || self.items[*i].text.to_lowercase().contains(&q))).collect()
    }

    fn note(&self) -> String {
        let n = self.items.len();
        match self.what {
            _ if self.api.is_none() => " ".into(),
            What::Recent if n == 0 => tr("There have been no changes yet."),
            What::Recent => tr("Changes from all devices, the newest first."),
            What::Shares => tr("What you share and with whom, and what is shared with you."),
            What::Trash if n == 0 => tr("The trash is empty."),
            What::Trash => fill("{}, {}. Deleted files disappear {}.", &[&files(n as u64), &size(self.items.iter().map(|e| e.size).sum()), &crate::i18n::count("after {} day|after {} days", (self.keep / DAY) as u64)]),
        }
    }

    fn pick(&mut self, p: &theme::Picked, shown: &[usize]) {
        let text = |i: usize| self.items[shown[i]].text.clone();
        let many = self.what == What::Trash;
        if many && p.range {
            let anchor = self.anchor.min(shown.len() - 1);
            self.chosen = (anchor.min(p.row)..=anchor.max(p.row)).map(text).collect();
            return;
        }
        self.anchor = p.row;
        if many && p.add {
            let t = text(p.row);
            if !self.chosen.remove(&t) {
                self.chosen.insert(t);
            }
        } else {
            self.chosen = [text(p.row)].into();
        }
    }

    fn reveal(&mut self, e: &Entry) {
        let at = self.api.as_ref().and_then(|a| a.local(&e.path)).map(|r| self.root.join(r)).filter(|f| f.exists());
        match at {
            None => self.status.fail(tr("This file is not on this computer.")),
            Some(f) => {
                if let Err(e) = open::reveal(&f) {
                    self.status.error(&e);
                }
            }
        }
    }

    fn versions(&mut self, e: &Entry) {
        match self.api.as_ref().and_then(|a| a.local(&e.path)) {
            None => self.status.fail(tr("This file is outside the folder connected with this computer.")),
            Some(r) => {
                let f = self.root.join(r);
                show(|| Versions::new(f));
            }
        }
    }

    fn change(&mut self, e: Entry) {
        if let Some((items, who)) = e.edit {
            let root = self.root.clone();
            show(|| Share::change(root, items, who));
        } else if let (Some(t), Some(a)) = (&e.token, &self.api) {
            if let Err(e) = open::page(&a.given(t)) {
                self.status.error(&e);
            }
        }
    }

    fn take_back(&mut self, ctx: &Context, e: Entry) {
        let Some((what, body)) = e.undo else { return };
        let done = [tr("This person no longer has access."), tr("The link no longer works."), tr("This share will disappear from your devices.")][e.tab].clone();
        let act: Act = Box::new(move |a| a.post(what, &body).map(|_| done));
        if e.tab == 2 {
            let q = fill("Leave “{}”?\n\nIt will disappear from your files and devices, and only the person who shared it can give the access back.", &[&e.path]);
            self.ask = Some((q, tr("Leave"), act));
        } else {
            self.act(ctx, act);
        }
    }

    fn restore(&mut self, ctx: &Context, v: Vec<Entry>) {
        self.act(ctx, Box::new(move |a| {
            let mut n = 0;
            for e in &v {
                n += a.post("restore", &json!({ "path": e.path }))?["count"].as_u64().unwrap_or(0);
            }
            Ok(fill("Restored: {}. They will reach all devices.", &[&counted(&json!({ "count": n }))]))
        }));
    }

    fn restore_folder(&mut self, ctx: &Context, e: &Entry) {
        let dir = e.path.rsplit_once('/').map_or("", |x| x.0).to_string();
        self.act(ctx, Box::new(move |a| {
            let v: Value = a.post("restore", &json!({ "path": dir }))?;
            Ok(fill("The folder “{}” was restored: {}.", &[&dir, &counted(&v)]))
        }));
    }

    fn ask_to_empty(&mut self) {
        let (n, bytes) = (self.items.len() as u64, self.items.iter().map(|e| e.size).sum());
        let q = format!("{}\n\n{}", tr("Empty the whole trash?"), fill("This will disappear from the server for good: {} ({}). It cannot be undone.", &[&files(n), &size(bytes)]));
        self.ask = Some((q, tr("Empty trash"), Box::new(|a| Ok(fill("Deleted from the trash: {}.", &[&counted(&a.post("empty_trash", &json!({ "path": "" }))?)])))));
    }

    fn buttons(&mut self, ui: &mut Ui, v: Vec<Entry>) {
        let ready = self.api.is_some() && self.jobs.waiting == 0;
        let first = v.first().cloned();
        let ctx = ui.ctx().clone();
        match self.what {
            What::Recent => {
                let on = first.as_ref().is_some_and(|e| !e.gone);
                let e = first.unwrap_or_default();
                if theme::button(ui, &tr("Show in folder"), Kind::Main, on) {
                    self.reveal(&e);
                }
                if theme::button(ui, &tr("Previous versions"), Kind::Plain, on) {
                    self.versions(&e);
                }
            }
            What::Shares => {
                let Some(e) = first else { return };
                if (e.edit.is_some() || e.token.is_some()) && theme::button(ui, &if e.tab == 2 { tr("Open in the panel") } else { tr("Change") }, Kind::Main, ready) {
                    self.change(e.clone());
                }
                if e.tab == 1 && theme::button(ui, &tr("Copy link"), Kind::Plain, ready) {
                    if let (Some(a), Some(t)) = (&self.api, &e.token) {
                        ctx.copy_text(a.link(t));
                        self.status.say(tr("Link copied."));
                    }
                }
                if theme::button(ui, &[tr("Take access away"), tr("Delete link"), tr("Leave")][e.tab], Kind::Red, ready) {
                    self.take_back(&ctx, e.clone());
                }
                if (e.tab < 2 || e.token.is_none()) && theme::button(ui, &tr("Show in folder"), Kind::Plain, true) {
                    self.reveal(&e);
                }
            }
            What::Trash => {
                let inside = first.as_ref().is_some_and(|e| e.path.contains('/'));
                if theme::button(ui, &tr("Restore"), Kind::Main, ready && !v.is_empty()) {
                    self.restore(&ctx, v);
                }
                if theme::button(ui, &tr("Restore folder"), Kind::Plain, ready && inside) {
                    self.restore_folder(&ctx, &first.unwrap_or_default());
                }
                if theme::button(ui, &tr("Empty trash"), Kind::Red, ready && !self.items.is_empty()) {
                    self.ask_to_empty();
                }
            }
        }
    }
}

impl View for Page {
    fn title(&self) -> String {
        match self.what {
            What::Recent => tr("Recent changes"),
            What::Shares => tr("Shares"),
            What::Trash => tr("Trash"),
        }
    }

    fn size(&self) -> Size {
        Size { width: 760.0, height: Some(620.0) }
    }

    fn name(&self) -> String {
        format!("{:?} {}", self.what, self.root.display())
    }

    /// After coming back from another window the list may be out of date.
    fn front(&mut self, ctx: &Context) {
        let (Some(api), 0) = (self.api.clone(), self.jobs.waiting) else { return };
        let what = self.what;
        self.jobs.start(ctx, move || load(&api, what), |me, _, r| {
            if let Ok(v) = r {
                me.set(v);
            }
        });
    }

    fn ui(&mut self, ui: &mut Ui) {
        if !std::mem::replace(&mut self.started, true) {
            self.start(ui.ctx());
        }
        while let Some(j) = self.jobs.next() {
            j(self);
        }
        theme::title(ui, &self.title());
        theme::small(ui, &self.note());
        Field { hint: tr("Search this list"), ..Default::default() }.show(ui, &mut self.find);
        if self.what == What::Shares {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 20.0;
                for (i, t) in TABS.iter().enumerate() {
                    let n = self.items.iter().filter(|e| e.tab == i).count();
                    if theme::mark(ui, &format!("{} ({n})", tr(t)), self.tab == i, true, true) {
                        self.tab = i;
                        self.chosen.clear();
                        self.status.say("");
                    }
                }
            });
        }
        let shown = self.shown();
        let height = (ui.available_height() - theme::CONTROL - 42.0).max(80.0);
        let picked = theme::list(ui, "items", height, shown.len(), &|i| self.chosen.contains(&self.items[shown[i]].text), &|i| self.items[shown[i]].text.clone());
        if let Some(p) = &picked {
            self.pick(p, &shown);
        }
        let v: Vec<Entry> = shown.iter().map(|i| &self.items[*i]).filter(|e| self.chosen.contains(&e.text)).cloned().collect();
        // A double click does what the main button does, and shows the folder for folders of other people.
        if let (true, Some(e)) = (picked.is_some_and(|p| p.double), v.first().cloned()) {
            match self.what {
                What::Trash => {}
                What::Shares if e.edit.is_some() || e.token.is_some() => self.change(e),
                _ if e.gone => {}
                _ => self.reveal(&e),
            }
        }
        self.status.show(ui);
        ui.horizontal(|ui| {
            if theme::button(ui, &tr("Close"), Kind::Plain, true) {
                close(ui);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| self.buttons(ui, v));
        });
        if let Some((q, yes, _)) = &self.ask {
            if let Some(answer) = theme::confirm(ui, q, yes, Kind::Red) {
                let ask = self.ask.take();
                if let (true, Some((_, _, act))) = (answer, ask) {
                    self.act(&ui.ctx().clone(), act);
                }
            }
        } else {
            close_on_esc(ui);
        }
    }
}
