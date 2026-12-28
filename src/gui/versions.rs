//! Previous versions of a file.
use super::model::*;
use super::theme::{self, Kind, Status};
use super::*;
use crate::client::api::{encode, Api};
use crate::client::remote::Remote;
use crate::i18n::{fill, tr, Lang};
use crate::util::size;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub struct Versions {
    file: PathBuf,
    api: Option<Arc<Api>>,
    items: Vec<Value>,
    note: String,
    picked: Option<usize>,
    status: Status,
    jobs: Jobs<Self>,
    started: bool,
}

impl Versions {
    pub fn new(file: PathBuf) -> Self {
        Versions { file, api: None, items: vec![], note: String::new(), picked: None, status: Status::default(), jobs: Jobs::new(), started: false }
    }

    fn start(&mut self, ctx: &Context) {
        self.status.say(tr("Connecting to the server…"));
        let file = self.file.clone();
        self.jobs.start(
            ctx,
            move || {
                let (root, p) = Remote::place(&file)?;
                anyhow::ensure!(!file.is_dir(), "files have versions, folders do not");
                let api = Api::open(&root)?;
                let v = api.get(&format!("versions?path={}", encode(&api.path(&p))))?;
                Ok((api, v))
            },
            |me, _, r| match r {
                Err(e) => me.status.error(&e),
                Ok((api, v)) => {
                    me.api = Some(Arc::new(api));
                    me.fill(v, None);
                }
            },
        );
    }

    fn fill(&mut self, v: Value, done: Option<String>) {
        self.items = list_of(&v["items"]);
        self.note = fill("Previous versions are kept for {}.", &[&days(v["keep"].as_u64().unwrap_or(0) / DAY as u64)]);
        let old = self.items.iter().position(|x| !x["until"].is_null());
        self.picked = if done.is_some() { Some(0) } else { old.or(Some(0)) }.filter(|i| *i < self.items.len());
        self.status.say(done.unwrap_or_else(|| if old.is_none() { tr("This file has no previous versions yet.") } else { String::new() }));
    }

    fn row(x: &Value) -> String {
        let now = if x["until"].is_null() { tr(" – current") } else { String::new() };
        format!("{}{now}\n{} · {}", date(x["time"].as_i64().unwrap_or(0)), size(x["size"].as_u64().unwrap_or(0)), Lang::own().device(&text_of(&x["device"])))
    }

    /// Asks where to put the version; the suggested name has the date, so as not to replace the current file.
    fn save_as(&mut self, ctx: &Context, x: &Value) {
        let Some(api) = self.api.clone() else { return };
        let time = date(x["time"].as_i64().unwrap_or(0));
        let part = |p: Option<&std::ffi::OsStr>| p.map_or(String::new(), |s| s.to_string_lossy().into_owned());
        let ext = part(self.file.extension());
        let given = format!("{} ({}){}{ext}", part(self.file.file_stem()), time.replace(':', ".").replace(',', ""), if ext.is_empty() { "" } else { "." });
        let ask = rfd::AsyncFileDialog::new().set_file_name(given).set_directory(self.file.parent().unwrap_or(Path::new("."))).save_file();
        let (file, rev, current) = (self.file.clone(), x["rev"].as_u64(), x["until"].is_null());
        self.jobs.start(
            ctx,
            move || {
                let Some(to) = pollster::block_on(ask) else { return Ok(None) };
                api.save(&api.path(&Remote::place(&file)?.1), rev.filter(|_| !current), to.path())?;
                Ok(Some(to.path().display().to_string()))
            },
            |me, _, r| match r {
                Ok(Some(to)) => me.status.say(fill("Saved as {}.", &[&to])),
                Ok(None) => {}
                Err(e) => me.status.error(&e),
            },
        );
    }

    fn restore(&mut self, ctx: &Context, x: &Value) {
        let Some(api) = self.api.clone() else { return };
        self.status.say(tr("Restoring…"));
        let (file, rev, time) = (self.file.clone(), x["rev"].clone(), date(x["time"].as_i64().unwrap_or(0)));
        self.jobs.start(
            ctx,
            move || {
                let p = api.path(&Remote::place(&file)?.1);
                api.post("restore", &json!({ "path": p, "rev": rev }))?;
                api.get(&format!("versions?path={}", encode(&p)))
            },
            move |me, _, r| match r {
                Ok(v) => me.fill(v, Some(fill("The version from {} was restored. It will reach all devices.", &[&time]))),
                Err(e) => me.status.error(&e),
            },
        );
    }
}

impl View for Versions {
    fn title(&self) -> String {
        fill("Versions: {}", &[&name(&self.file)])
    }

    fn size(&self) -> Size {
        Size { width: 540.0, height: None }
    }

    fn name(&self) -> String {
        format!("versions {}", self.file.display())
    }

    fn ui(&mut self, ui: &mut Ui) {
        if !std::mem::replace(&mut self.started, true) {
            self.start(ui.ctx());
        }
        while let Some(j) = self.jobs.next() {
            j(self);
        }
        theme::title(ui, &self.title());
        theme::small(ui, if self.note.is_empty() { " " } else { &self.note });
        let items = &self.items;
        if let Some(p) = theme::list(ui, "versions", 7.0 * theme::ROW + 2.0, items.len(), &|i| self.picked == Some(i), &|i| Self::row(&items[i])) {
            self.picked = Some(p.row);
        }
        self.status.show(ui);
        let (x, free) = (self.picked.and_then(|i| self.items.get(i).cloned()), self.jobs.waiting == 0);
        ui.horizontal(|ui| {
            if theme::button(ui, &tr("Close"), Kind::Plain, true) {
                close(ui);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
                if theme::button(ui, &tr("Restore"), Kind::Main, free && x.as_ref().is_some_and(|x| !x["until"].is_null())) {
                    self.restore(ui.ctx(), x.as_ref().unwrap_or(&Value::Null));
                }
                if theme::button(ui, &tr("Save as…"), Kind::Plain, free && x.is_some()) {
                    self.save_as(ui.ctx(), x.as_ref().unwrap_or(&Value::Null));
                }
            });
        });
        close_on_esc(ui);
    }
}
