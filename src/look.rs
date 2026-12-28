//! How this installation looks: its name, logo and colours, and the pictures of its users. A database of its own,
//! because the list of accounts is sent to the backup server whole and has to stay small.
use crate::accounts::{self, User};
use crate::{palette, util};
use anyhow::{bail, Context, Result};
use base64::Engine;
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::Mutex;

pub const NAME: &str = "Broccolino";
/// The largest side of a picture. The panel makes them smaller itself.
const SIDE: u32 = 1024;
const BYTES: usize = 1 << 20;

/// What an administrator has set.
#[derive(Clone, Default, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Brand {
    /// Empty: Broccolino.
    pub name: String,
    /// Colours as `#rrggbb`, both or neither; empty means the green ones.
    pub main: String,
    pub tint: String,
    /// The theme for people who have not chosen one: `dark`, `light` or `system`.
    pub theme: String,
}

impl Brand {
    pub fn title(&self) -> &str {
        if self.name.is_empty() { NAME } else { &self.name }
    }

    pub fn colors(&self) -> Option<(palette::Rgb, palette::Rgb)> {
        palette::parse(&self.main).zip(palette::parse(&self.tint))
    }

    /// Puts the values in order and refuses wrong ones.
    fn tidy(mut self) -> Result<Brand> {
        // Braces have a meaning in the texts the name goes into.
        self.name = self.name.trim().chars().filter(|c| !c.is_control() && !"{}".contains(*c)).take(40).collect();
        if self.name == NAME {
            self.name.clear();
        }
        if !(self.main.is_empty() && self.tint.is_empty()) && self.colors().is_none() {
            bail!("a colour has to look like #1a2b3c");
        }
        if !["", "dark", "light", "system"].contains(&self.theme.as_str()) {
            bail!("unknown theme");
        }
        Ok(self)
    }
}

/// Places for the pictures of the installation: the logo, the one for the dark theme, and a square icon.
pub const PLACES: [&str; 3] = ["logo", "logo_dark", "icon"];

pub struct Look {
    db: Mutex<Connection>,
}

/// Checks a picture sent by the panel as base64. The panel turns every kind into PNG, so no other is accepted.
pub fn picture(text: &str) -> Result<Vec<u8>> {
    let b = base64::engine::general_purpose::STANDARD.decode(text).ok().context("the picture is damaged")?;
    let number = |at: usize| b.get(at..at + 4).map_or(0, |n| u32::from_be_bytes(n.try_into().unwrap()));
    if !b.starts_with(b"\x89PNG\r\n\x1a\n") || b.get(12..16) != Some(b"IHDR") {
        bail!("the picture has to be a PNG file");
    }
    if b.len() > BYTES || !(1..=SIDE).contains(&number(16)) || !(1..=SIDE).contains(&number(20)) {
        bail!("the picture is too large");
    }
    Ok(b)
}

/// The start of the name of a picture; the rest comes from its content, so a browser may keep it for ever.
const PICTURE: &str = "img-";

impl Look {
    pub fn open(p: &Path) -> Result<Look> {
        if !p.exists() {
            util::write_private(p, b"")?;
        }
        let db = Connection::open(p)?;
        db.pragma_update(None, "journal_mode", "WAL")?;
        // pictures.k: a place, or `user N`. `name` without `data` is the seed of a drawn avatar the user chose.
        db.execute_batch("
            CREATE TABLE IF NOT EXISTS pictures(k TEXT PRIMARY KEY, name TEXT NOT NULL, data BLOB) WITHOUT ROWID;
            CREATE INDEX IF NOT EXISTS by_name ON pictures(name);
            CREATE TABLE IF NOT EXISTS settings(k TEXT PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID;")?;
        Ok(Look { db: Mutex::new(db) })
    }

    /// Grows with every change.
    pub fn changes(&self) -> u64 {
        self.db.lock().unwrap().total_changes()
    }

    /// The number above, and the database as of the same moment.
    pub fn pin(&self) -> Result<(u64, Connection)> {
        let c = self.db.lock().unwrap();
        Ok((c.total_changes(), util::pin_db(Path::new(c.path().context("no folder")?))?))
    }

    pub fn brand(&self) -> Result<Brand> {
        let c = self.db.lock().unwrap();
        let v: Option<Vec<u8>> = c.prepare_cached("SELECT v FROM settings WHERE k='brand'")?.query_row([], |r| r.get(0)).optional()?;
        Ok(v.map(|v| serde_json::from_slice(&v)).transpose()?.unwrap_or_default())
    }

    /// Saves everything or nothing. `pictures`: a place, and its new picture or `None` to remove it.
    pub fn set_brand(&self, b: Brand, pictures: &[(&str, Option<Vec<u8>>)]) -> Result<()> {
        let b = b.tidy()?;
        let mut c = self.db.lock().unwrap();
        let tx = c.transaction()?;
        tx.execute("INSERT OR REPLACE INTO settings VALUES('brand', ?)", [serde_json::to_vec(&b)?])?;
        for (place, data) in pictures {
            put(&tx, place, data.as_deref())?;
        }
        Ok(tx.commit()?)
    }

    /// The names of the pictures in [`PLACES`].
    pub fn pictures(&self) -> Result<[Option<String>; 3]> {
        let mut out = [None, None, None];
        for (place, o) in PLACES.iter().zip(&mut out) {
            *o = self.name(place)?;
        }
        Ok(out)
    }

    fn name(&self, k: &str) -> Result<Option<String>> {
        Ok(self.db.lock().unwrap().prepare_cached("SELECT name FROM pictures WHERE k=?")?.query_row([k], |r| r.get(0)).optional()?)
    }

    /// The content of a picture, and whether anybody may see it; those of users are only for signed-in people.
    pub fn find(&self, name: &str) -> Result<Option<(Vec<u8>, bool)>> {
        let c = self.db.lock().unwrap();
        let r = c.prepare_cached("SELECT data, k NOT LIKE 'user %' FROM pictures WHERE name=? AND data IS NOT NULL ORDER BY 2 DESC")?.query_row([name], |r| Ok((r.get(0)?, r.get(1)?))).optional()?;
        Ok(r)
    }

    /// The name of the picture of a person, or the seed from which the panel draws one.
    pub fn avatar(&self, u: &User) -> String {
        self.name(&format!("user {}", u.id)).ok().flatten().unwrap_or_else(|| accounts::avatar(u))
    }

    pub fn set_avatar(&self, user: i64, data: Option<&[u8]>) -> Result<()> {
        put(&self.db.lock().unwrap(), &format!("user {user}"), data)
    }

    /// A drawn avatar chosen by its seed.
    pub fn set_seed(&self, user: i64, seed: &str) -> Result<()> {
        if seed.len() != 24 || !seed.bytes().all(|b| b.is_ascii_hexdigit()) {
            bail!("the picture is damaged");
        }
        self.db.lock().unwrap().execute("INSERT OR REPLACE INTO pictures VALUES(?, ?, NULL)", params![format!("user {user}"), seed.to_lowercase()])?;
        Ok(())
    }
}

fn put(c: &Connection, k: &str, data: Option<&[u8]>) -> Result<()> {
    match data {
        Some(d) => c.execute("INSERT OR REPLACE INTO pictures VALUES(?, ?, ?)", params![k, format!("{PICTURE}{}", &util::to_hex(blake3::hash(d).as_bytes())[..24]), d])?,
        None => c.execute("DELETE FROM pictures WHERE k=?", [k])?,
    };
    Ok(())
}

/// Whether an avatar is a picture and not a seed.
pub fn is_picture(avatar: &str) -> bool {
    avatar.starts_with(PICTURE)
}
