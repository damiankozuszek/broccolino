//! What the windows show, without the drawing.
use crate::accounts::may::{ALL, DOWNLOAD, EDIT, SHARE, UPLOAD, VIEW};
use crate::client::api::Api;
use crate::i18n::{count, fill, tr, Lang};
use crate::util::size;
use anyhow::{bail, Result};
use chrono::{Datelike, TimeZone, Timelike};
use serde_json::{json, Value};
use std::path::Path;

pub const DAY: i64 = 86400;
/// The permissions in the order in which they are offered.
pub const BITS: [(i64, &str); 5] = [(VIEW, "Can view"), (DOWNLOAD, "Can download"), (EDIT, "Can edit"), (UPLOAD, "Can upload"), (SHARE, "Can share")];

pub fn name(p: &Path) -> String {
    p.file_name().map_or(String::new(), |n| n.to_string_lossy().into())
}

pub fn text_of(v: &Value) -> String {
    v.as_str().unwrap_or("").into()
}

pub fn list_of(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

pub fn date(t: i64) -> String {
    let months = tr("Jan Feb Mar Apr May Jun Jul Aug Sep Oct Nov Dec");
    chrono::Local.timestamp_opt(t, 0).single().map_or(String::new(), |d| {
        let month = months.split(' ').nth(d.month0() as usize).unwrap_or("");
        fill("{} {}, {}, {}", &[month, &d.day().to_string(), &d.year().to_string(), &format!("{:02}:{:02}", d.hour(), d.minute())])
    })
}

pub fn files(n: u64) -> String {
    count("{} file|{} files", n)
}

pub fn counted(v: &Value) -> String {
    files(v["count"].as_u64().unwrap_or(0))
}

pub fn days(n: u64) -> String {
    count("{} day|{} days", n)
}

pub fn rights(p: i64) -> String {
    let v: Vec<String> = [(VIEW, "view"), (DOWNLOAD, "download"), (EDIT, "edit"), (SHARE, "share"), (UPLOAD, "upload")].iter().filter(|x| p & x.0 != 0).map(|x| tr(x.1)).collect();
    match &v[..] {
        [] => String::new(),
        [one] => fill("can {}", &[one]),
        [most @ .., last] => fill("can {}", &[&fill("{} and {}", &[&most.join(", "), last])]),
    }
}

/// Changes one right and those that make no sense without it. The panel works the same way.
pub fn toggle(perms: i64, bit: i64) -> i64 {
    let on = perms & bit == 0;
    let mut p = perms ^ bit;
    if on && bit & (DOWNLOAD | EDIT) != 0 {
        p |= VIEW;
    }
    if on && bit == EDIT {
        p |= UPLOAD;
    }
    if !on && bit == VIEW {
        p &= !(DOWNLOAD | EDIT);
    }
    if !on && bit == UPLOAD {
        p &= !EDIT;
    }
    p
}

/// The end of a link from the field with the number of days. An untouched field keeps the exact time it had.
pub fn deadline(days: &str, left: Option<&str>, old: Option<i64>, now: i64) -> Result<Option<i64>> {
    if days.is_empty() {
        return Ok(None);
    }
    if left == Some(days) {
        return Ok(old);
    }
    match days.parse::<i64>() {
        Ok(n @ 1..=99999) => Ok(Some(now + n * DAY)),
        _ => bail!("The number of days must be greater than zero. An empty field means no expiry."),
    }
}

pub fn days_left(l: &Value) -> String {
    l["until"].as_i64().map_or(String::new(), |t| ((t - chrono::Utc::now().timestamp()).max(0) as u64).div_ceil(DAY as u64).to_string())
}

pub fn is_public(h: &Value) -> bool {
    h["token"].is_string() && h["guest"].is_null()
}

/// One row of the list of people and links.
pub fn access(h: &Value) -> String {
    let link = is_public(h);
    let who = if link { tr("Public link") } else { text_of(if h["guest"].is_object() { &h["guest"]["name"] } else { &h["name"] }) };
    let mut more = vec![rights(h["perms"].as_i64().unwrap_or(0))];
    if link {
        more.push(match h["until"].as_i64() {
            Some(t) if h["dead"] == true => fill("expired {}", &[&date(t)]),
            Some(t) => fill("until {}", &[&date(t)]),
            None => tr("no expiry"),
        });
    }
    if h["password"] == true {
        more.push(tr("with a password"));
    }
    more.retain(|m| !m.is_empty());
    format!("{who}\n{}", more.join(" · "))
}

/// The people and links that cover exactly these items, and our own rights to them.
pub fn who_has(a: &Api, paths: &[String]) -> Result<(Vec<Value>, i64)> {
    let (shares, links) = (a.get("shares")?, a.get("links")?);
    let (mut have, mut limit) = (Vec::new(), ALL);
    for s in list_of(&shares) {
        let at = s["path"].as_str().unwrap_or("");
        if s["mine"] != true && paths.iter().any(|p| p == at || p.strip_prefix(at).is_some_and(|r| r.starts_with('/'))) {
            limit &= s["perms"].as_i64().unwrap_or(0);
        }
        if paths == [at] {
            have.extend(list_of(&s["guests"]).into_iter().map(|mut g| {
                g["share"] = s["id"].clone();
                g
            }));
        }
    }
    have.extend(list_of(&links).into_iter().filter(|l| {
        let items = list_of(&l["items"]);
        l["incoming"] != true && items.len() == paths.len() && paths.iter().all(|p| items.iter().any(|i| i["path"] == p.as_str()))
    }));
    Ok((have, limit))
}

/// A row of the recent changes, the shares or the trash.
#[derive(Clone, Default)]
pub struct Entry {
    pub text: String,
    /// The place on the server.
    pub path: String,
    pub tab: usize,
    pub token: Option<String>,
    pub size: u64,
    pub gone: bool,
    /// The command that takes the share back.
    pub undo: Option<(&'static str, Value)>,
    /// The items and the person or link to change in the window for sharing.
    pub edit: Option<(Vec<(String, bool)>, Value)>,
}

pub fn recent_entry(r: &Value) -> Entry {
    let (path, gone) = (text_of(&r["path"]), r["size"].is_null());
    let what = match (r["size"].as_u64(), r["from"].as_str()) {
        (None, _) => tr("deleted"),
        (_, Some(f)) => fill("moved from: {}", &[f]),
        (Some(n), _) => fill("saved, {}", &[&size(n)]),
    };
    Entry { text: format!("{path}\n{} · {what} · {}", date(r["time"].as_i64().unwrap_or(0)), Lang::own().device(&text_of(&r["device"]))), path, gone, ..Default::default() }
}

pub fn trash_entry(v: &Value, keep: i64, now: i64) -> Entry {
    let (path, bytes, at) = (text_of(&v["path"]), v["size"].as_u64().unwrap_or(0), v["until"].as_i64().unwrap_or(0));
    let left = ((at + keep - now).max(0) as u64).div_ceil(DAY as u64);
    Entry { text: format!("{path}\n{} · {}", fill("deleted {} · disappears in {}", &[&date(at), &days(left)]), size(bytes)), path, size: bytes, ..Default::default() }
}

pub fn share_entries(shares: &Value, links: &Value) -> Vec<Entry> {
    let may = |v: &Value| rights(v["perms"].as_i64().unwrap_or(0));
    let mut out = Vec::new();
    for s in list_of(shares) {
        let path = text_of(&s["path"]);
        for g in list_of(&s["guests"]) {
            out.push(Entry { text: format!("{path}\n{} · {}", text_of(&g["name"]), may(&g)), path: path.clone(), undo: Some(("unshare", json!({ "id": s["id"], "user": g["id"] }))), edit: Some((vec![(path.clone(), true)], g)), ..Default::default() });
        }
        if s["mine"] != true {
            out.push(Entry { text: format!("{path}\n{} · {}", text_of(&s["from"]["name"]), may(&s)), path, tab: 2, undo: Some(("unshare", json!({ "id": s["id"] }))), ..Default::default() });
        }
    }
    for l in list_of(links) {
        let items = list_of(&l["items"]);
        let of = |i: &Value| text_of(if i["path"].is_string() { &i["path"] } else { &i["name"] });
        let mut names = items.iter().take(3).map(|i| text_of(&i["name"])).collect::<Vec<_>>().join(", ");
        if items.len() > 3 {
            names += &fill(" and {} more", &[&(items.len() - 3).to_string()]);
        }
        if items.iter().all(|i| i["gone"] == true) {
            names += &tr(" (these files no longer exist)");
        }
        let (incoming, undo) = (l["incoming"] == true, Some(("unlink", json!({ "id": l["id"] }))));
        let path = items.first().map_or(String::new(), of);
        let token = l["token"].as_str().map(String::from);
        let text = if incoming {
            format!("{names}\n{} · {} · {}", text_of(&l["from"]["name"]), may(&l), tr("only in the panel"))
        } else {
            let a = access(&l);
            let (who, more) = a.split_once('\n').unwrap_or((&a, ""));
            if is_public(&l) { format!("{names}\n{more}") } else { format!("{names}\n{who} · {more}") }
        };
        let edit = (!incoming).then(|| (items.iter().map(|i| (of(i), i["dir"] == true)).collect(), l.clone()));
        out.push(Entry { text, path, tab: if incoming { 2 } else { is_public(&l) as usize }, token, undo, edit, ..Default::default() });
    }
    out
}

pub fn is_image(p: &Path) -> bool {
    p.extension().is_some_and(|e| ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "ico"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rights_follow_each_other() {
        assert_eq!(toggle(0, EDIT), EDIT | VIEW | UPLOAD);
        assert_eq!(toggle(VIEW | DOWNLOAD | EDIT | UPLOAD, VIEW), UPLOAD);
        assert_eq!(toggle(VIEW | EDIT | UPLOAD, UPLOAD), VIEW);
    }

    #[test]
    fn deadlines() {
        assert_eq!(deadline("", Some("3"), Some(9), 0).unwrap(), None);
        assert_eq!(deadline("3", Some("3"), Some(9), 0).unwrap(), Some(9));
        assert_eq!(deadline("3", Some("0"), Some(9), 5).unwrap(), Some(5 + 3 * DAY));
        assert!(deadline("0", None, None, 0).is_err());
    }

    #[test]
    fn page_rows() {
        let _turn = crate::gui::tests::LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
        let e = trash_entry(&json!({ "path": "a/b.txt", "size": 5, "until": 1000 }), 3 * DAY, 1000 + DAY);
        assert!(e.text.starts_with("a/b.txt\n") && e.text.contains('2'), "{}", e.text);
        assert!(recent_entry(&json!({ "path": "x", "size": null, "time": 1, "device": "d" })).gone);
        let ada = json!({ "id": 7, "name": "Ada", "perms": 3 });
        let shares = json!([{ "id": 1, "path": "Home", "mine": true, "guests": [ada] }, { "id": 2, "path": "Theirs", "mine": false, "perms": 1, "guests": [], "from": { "name": "Eve" } }]);
        let links = json!([{ "id": 3, "token": "t", "perms": 3, "guest": null, "until": null, "items": [{ "path": "a.txt", "name": "a.txt", "dir": false }] }, { "id": 4, "token": "u", "perms": 1, "guest": ada, "incoming": true, "from": { "name": "Eve" }, "items": [{ "name": "z.txt" }] }]);
        let v = share_entries(&shares, &links);
        let rows: Vec<(usize, String, bool)> = v.iter().map(|e| (e.tab, e.text.split(" · ").next().unwrap().to_string(), e.edit.is_some())).collect();
        let public = format!("a.txt\n{}", rights(3));
        assert_eq!(rows, [(0, "Home\nAda".into(), true), (2, "Theirs\nEve".into(), false), (1, public, true), (2, "z.txt\nEve".into(), false)]);
        assert_eq!(v[0].undo.as_ref().unwrap().1, json!({ "id": 1, "user": 7 }));
        assert_eq!(v[1].undo.as_ref().unwrap().1, json!({ "id": 2 }));
    }
}
