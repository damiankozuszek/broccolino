//! The name, the colours and the icon of the installation the first folder is connected with. They are kept in that folder
//! too, so that the program looks right from its start, also without a connection.
use super::*;
use crate::broccoli::{self, Picture};
use crate::client::remote::Remote;
use crate::look::is_picture;
use crate::palette::Rgb;
use crate::proto::META_DIR;
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::RwLock;

const FILE: &str = "look.bin";

#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
struct Saved {
    name: String,
    colors: Option<(Rgb, Rgb)>,
    /// The name of the picture and its content, as PNG.
    icon: Option<(String, Vec<u8>)>,
}

struct Look {
    saved: Saved,
    icon: Option<Arc<Picture>>,
    /// The picture of the user, by its name.
    avatar: Option<(String, Arc<Picture>)>,
}

static LOOK: RwLock<Look> = RwLock::new(Look { saved: Saved { name: String::new(), colors: None, icon: None }, icon: None, avatar: None });
/// The server is from before this feature; asking it again would only fill its log.
static OLD: AtomicBool = AtomicBool::new(false);

fn now() -> std::sync::RwLockReadGuard<'static, Look> {
    LOOK.read().unwrap_or_else(|e| e.into_inner())
}

pub fn name() -> String {
    let l = now();
    if l.saved.name.is_empty() { crate::look::NAME.into() } else { l.saved.name.clone() }
}

#[cfg(windows)]
pub fn has_icon() -> bool {
    now().icon.is_some()
}

/// The icon for a square of `size` pixels.
pub fn icon(size: usize) -> Arc<Picture> {
    now().icon.clone().unwrap_or_else(|| broccoli::icon(size).into())
}

pub fn avatar(id: &str) -> Arc<Picture> {
    let known = now().avatar.as_ref().filter(|a| a.0 == id).map(|a| a.1.clone());
    known.unwrap_or_else(|| broccoli::avatar(id).into())
}

fn put_on(s: Saved) {
    theme::Colors::new(s.colors).set();
    let mut l = LOOK.write().unwrap_or_else(|e| e.into_inner());
    l.icon = s.icon.as_ref().and_then(|i| Picture::from_png(&i.1).ok()).map(Arc::new);
    l.saved = s;
    drop(l);
    send(Event::Look);
}

#[cfg(test)]
pub fn wear(name: &str, colors: Option<(Rgb, Rgb)>, icon: Option<Vec<u8>>) {
    put_on(Saved { name: name.into(), colors, icon: icon.map(|i| ("img-test".into(), i)) });
}

/// Puts on the look saved in a connected folder.
pub fn recall(root: &Path) {
    if let Some(s) = std::fs::read(root.join(META_DIR).join(FILE)).ok().and_then(|b| postcard::from_bytes(&b).ok()) {
        put_on(s);
    }
}

/// The server may have been updated, so it is worth asking again.
pub fn ask_again() -> bool {
    OLD.swap(false, Relaxed)
}

/// Asks the server how it looks now, and for the picture of the user.
pub fn ask(r: &mut Remote, id: &str) {
    if is_picture(id) && now().avatar.as_ref().is_none_or(|a| a.0 != id) {
        let Some(p) = r.picture(id).ok().and_then(|b| Picture::from_png(&b).ok()) else { return };
        LOOK.write().unwrap_or_else(|e| e.into_inner()).avatar = Some((id.into(), p.into()));
        send(Event::Tray);
    }
    if OLD.load(Relaxed) {
        return;
    }
    let (name, colors, icon) = match r.look() {
        Ok(l) => l,
        Err(e) => return OLD.store(e.downcast_ref::<std::io::Error>().is_none(), Relaxed),
    };
    let had = now().saved.clone();
    let icon = match icon {
        Some(i) if had.icon.as_ref().is_some_and(|h| h.0 == i) => had.icon.clone(),
        Some(i) => match r.picture(&i) {
            Ok(b) => Some((i, b)),
            Err(_) => return, // the next time
        },
        None => None,
    };
    let s = Saved { name, colors, icon };
    if s != had {
        if let Ok(b) = postcard::to_stdvec(&s) {
            let _ = std::fs::write(r.root.join(META_DIR).join(FILE), b); // without it the program only starts in green
        }
        put_on(s);
    }
}
