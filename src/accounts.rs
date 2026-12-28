//! User accounts, their devices and the mail settings. A separate database: every account's files live in its own
//! one, so a mistake in a query cannot show them to anyone else.
use crate::util;
use anyhow::{bail, Context, Result};
use ring::pbkdf2;
use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use std::num::NonZeroU32;
use std::path::Path;
use std::sync::Mutex;

/// Hashing is slow on purpose: guessing passwords must not pay off.
pub const ITERATIONS: u32 = if cfg!(debug_assertions) { 1000 } else { 600_000 };
pub const MIN_PASSWORD: usize = 10;

const TABLES: &str = "
    CREATE TABLE IF NOT EXISTS users(
        id INTEGER PRIMARY KEY AUTOINCREMENT, email TEXT UNIQUE NOT NULL, name TEXT NOT NULL, admin INTEGER NOT NULL,
        quota INTEGER, blocked INTEGER NOT NULL DEFAULT 0, space TEXT UNIQUE NOT NULL, created INTEGER NOT NULL,
        salt BLOB, iterations INTEGER, hash BLOB);
    CREATE TABLE IF NOT EXISTS devices(
        id BLOB PRIMARY KEY, user INTEGER NOT NULL, name TEXT NOT NULL, key BLOB NOT NULL,
        created INTEGER NOT NULL, seen INTEGER NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS codes(hash BLOB PRIMARY KEY, user INTEGER NOT NULL, until INTEGER NOT NULL) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS members(
        share INTEGER NOT NULL, user INTEGER NOT NULL, path TEXT NOT NULL, owner INTEGER NOT NULL,
        write INTEGER NOT NULL, seen INTEGER NOT NULL, PRIMARY KEY(share, user)) WITHOUT ROWID;
    CREATE TABLE IF NOT EXISTS links(
        id INTEGER PRIMARY KEY AUTOINCREMENT, token TEXT UNIQUE NOT NULL, owner INTEGER NOT NULL, maker INTEGER NOT NULL,
        parent INTEGER, guest INTEGER, paths TEXT NOT NULL, perms INTEGER NOT NULL, salt BLOB, hash BLOB, until INTEGER,
        created INTEGER NOT NULL);
    CREATE TABLE IF NOT EXISTS dav(
        id INTEGER PRIMARY KEY AUTOINCREMENT, user INTEGER NOT NULL, name TEXT NOT NULL, hash BLOB UNIQUE NOT NULL,
        read_only INTEGER NOT NULL, created INTEGER NOT NULL, seen INTEGER);
    CREATE TABLE IF NOT EXISTS settings(k TEXT PRIMARY KEY, v BLOB NOT NULL) WITHOUT ROWID;
";
// users.space: the directory with the account's data; empty means the server owner and the data from before
// accounts existed. codes: one-time links for setting a password; only their hash is stored.

/// Permissions for shared files, combined from bits.
pub mod may {
    pub const VIEW: i64 = 1;
    pub const DOWNLOAD: i64 = 2;
    /// Change and delete what is there. For a folder it includes `UPLOAD`: a rename is a deletion plus a new file,
    /// so half of these rights alone would lose files.
    pub const EDIT: i64 = 4;
    pub const SHARE: i64 = 8;
    /// Add new files to the folder.
    pub const UPLOAD: i64 = 16;
    pub const ALL: i64 = 31;

    /// Adds the rights without which the chosen ones would make no sense.
    pub fn tidy(p: i64) -> i64 {
        let p = p & ALL;
        p | if p & (DOWNLOAD | EDIT) != 0 { VIEW } else { 0 } | if p & EDIT != 0 { UPLOAD } else { 0 }
    }
}

/// Access to selected files without copying them into anyone's tree: a public link or, with `guest`, a share for
/// one person that is visible only in the web panel.
#[derive(Clone, Debug)]
pub struct Link {
    pub id: i64,
    pub token: String,
    /// Whose tree the files are in.
    pub owner: i64,
    /// Who shared it: the owner, or a person the owner allowed to share further.
    pub maker: i64,
    pub parent: Option<i64>,
    pub guest: Option<i64>,
    pub paths: Vec<String>,
    pub perms: i64,
    pub password: Option<([u8; 16], [u8; 32])>,
    pub until: Option<i64>,
    pub created: i64,
}

/// Membership in a shared folder: whose it is, where it sits in this account's tree and what is allowed.
#[derive(Clone, Debug)]
pub struct Member {
    pub share: i64,
    pub user: i64,
    pub space: String,
    pub path: String,
    pub owner: bool,
    pub perms: i64,
    /// Who added this person; zero in shares made before version 0.4.1.
    pub maker: i64,
    /// The revision in this account's tree up to which changes have already reached the others.
    pub seen: u64,
}

#[derive(Clone, Debug)]
pub struct User {
    pub id: i64,
    pub email: String,
    pub name: String,
    pub admin: bool,
    /// Allotted space in bytes; `None` means no limit.
    pub quota: Option<u64>,
    pub blocked: bool,
    pub space: String,
    pub created: i64,
    pub has_password: bool,
}

impl User {
    /// The first administrator. Nobody else can delete this account or take its rights away.
    pub fn owner(&self) -> bool {
        self.space.is_empty()
    }

    /// The limit applies to regular users.
    pub fn limit(&self) -> Option<u64> {
        self.quota.filter(|_| !self.admin)
    }
}

/// A separate password for the network drive (WebDAV).
pub struct Dav {
    pub id: i64,
    pub name: String,
    pub read_only: bool,
    pub created: i64,
    pub seen: Option<i64>,
}

pub struct Device {
    pub id: [u8; 16],
    pub name: String,
    pub created: i64,
    pub seen: i64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
pub struct Mail {
    pub host: String,
    pub port: u16,
    /// `tls`, `starttls` or `none`
    pub security: String,
    pub user: String,
    pub password: String,
    pub from: String,
    /// The panel address written into links. Never taken from a request header: a forged one would lead to somebody
    /// else's site.
    pub address: String,
}

pub struct Accounts {
    db: Mutex<Connection>,
}

const USER: &str = "SELECT id, email, name, admin, quota, blocked, space, created, hash IS NOT NULL FROM users";

fn user(r: &Row) -> rusqlite::Result<User> {
    Ok(User {
        id: r.get(0)?,
        email: r.get(1)?,
        name: r.get(2)?,
        admin: r.get(3)?,
        quota: r.get(4)?,
        blocked: r.get(5)?,
        space: r.get(6)?,
        created: r.get(7)?,
        has_password: r.get(8)?,
    })
}

pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// The e-mail address in one canonical form; letter case does not matter.
pub fn email(s: &str) -> Result<String> {
    let s = s.trim().to_lowercase();
    match s.parse::<lettre::Address>() {
        Ok(_) if s.len() <= 200 => Ok(s),
        _ => bail!("that does not look like an e-mail address"),
    }
}

pub fn password_rules(p: &str) -> Result<()> {
    match p.chars().count() {
        0..MIN_PASSWORD => bail!("the password must have at least {MIN_PASSWORD} characters"),
        201.. => bail!("the password can have at most 200 characters"),
        _ => Ok(()),
    }
}

pub fn stretch(password: &str, salt: &[u8], iterations: u32) -> [u8; 32] {
    let mut h = [0; 32];
    pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, NonZeroU32::new(iterations.max(1)).unwrap(), salt, password.as_bytes(), &mut h);
    h
}

/// Proof of knowing the password, valid only on this one connection (`channel` is its fingerprint). A man in the
/// middle who captures it cannot use it against the real server.
pub fn proof(hash: &[u8; 32], who: &str, channel: &[u8]) -> [u8; 32] {
    *blake3::keyed_hash(hash, &[who.as_bytes(), &[0], channel].concat()).as_bytes()
}

impl Accounts {
    pub fn open(p: &Path) -> Result<Accounts> {
        if !p.exists() {
            util::write_private(p, b"")?;
        }
        let db = Connection::open(p)?;
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version > 2 {
            bail!("the accounts come from a newer version of the server");
        }
        let old = version == 1;
        if old {
            let to = p.with_extension("db.layout1");
            let _ = std::fs::remove_file(&to);
            db.execute("VACUUM INTO ?", [to.to_str().context("the path is not valid Unicode")?])?;
        }
        db.pragma_update(None, "journal_mode", "WAL")?;
        db.pragma_update(None, "synchronous", "FULL")?;
        let tx = db.unchecked_transaction()?;
        tx.execute_batch(TABLES)?;
        if version < 2 {
            tx.execute_batch("ALTER TABLE members ADD COLUMN perms INTEGER NOT NULL DEFAULT 0;
                ALTER TABLE members ADD COLUMN maker INTEGER NOT NULL DEFAULT 0;
                UPDATE members SET perms=CASE WHEN owner THEN 31 WHEN write THEN 23 ELSE 3 END;
                PRAGMA user_version=2;")?;
        }
        tx.commit()?;
        db.execute("INSERT OR IGNORE INTO settings VALUES('secret', ?)", [util::random::<32>()])?;
        Ok(Accounts { db: Mutex::new(db) })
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

    fn one(&self, filter: &str, p: impl rusqlite::Params) -> Result<Option<User>> {
        let c = self.db.lock().unwrap();
        let r = c.prepare_cached(&format!("{USER} WHERE {filter}"))?.query_row(p, user).optional()?;
        Ok(r)
    }

    pub fn get(&self, id: i64) -> Result<Option<User>> {
        self.one("id=?", [id])
    }

    pub fn by_email(&self, email: &str) -> Result<Option<User>> {
        self.one("email=?", [email.trim().to_lowercase()])
    }

    /// Accounts whose first or last name matches the typed characters, with those that start with them first. An
    /// address has to be given in full.
    pub fn find(&self, text: &str, me: i64) -> Result<Vec<User>> {
        let q = plain(text);
        if q.contains('@') {
            return Ok(self.by_email(text)?.filter(|u| u.id != me && !u.blocked).into_iter().collect());
        }
        if q.chars().count() < 2 {
            return Ok(vec![]);
        }
        let mut v: Vec<(bool, User)> = Vec::new();
        for u in self.list()?.into_iter().filter(|u| u.id != me && !u.blocked) {
            let name = plain(&u.name);
            if name.contains(&q) {
                v.push((!format!(" {name}").contains(&format!(" {q}")), u));
            }
        }
        v.sort_by_key(|x| x.0); // stable, so otherwise alphabetical
        Ok(v.into_iter().take(8).map(|x| x.1).collect())
    }

    pub fn owner(&self) -> Result<Option<User>> {
        self.one("space=''", [])
    }

    pub fn list(&self) -> Result<Vec<User>> {
        let c = self.db.lock().unwrap();
        let v = c.prepare(&format!("{USER} ORDER BY name, email"))?.query_map([], user)?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    /// Creates an account without a password; the owner of the address sets it through a one-time link.
    pub fn create(&self, mail: &str, name: &str, admin: bool, quota: Option<u64>, owner: bool) -> Result<User> {
        let mail = email(mail)?;
        if self.by_email(&mail)?.is_some() {
            bail!("an account with this address already exists");
        }
        let space = if owner { String::new() } else { util::to_hex(&util::random::<16>()) };
        let id = {
            let c = self.db.lock().unwrap();
            c.execute(
                "INSERT INTO users(email, name, admin, quota, space, created) VALUES(?, ?, ?, ?, ?, ?)",
                params![mail, tidy_name(name, &mail), admin, quota, space, now()],
            )?;
            c.last_insert_rowid()
        };
        self.get(id)?.context("the account was not created")
    }

    pub fn update(&self, u: &User) -> Result<()> {
        let mail = email(&u.email)?;
        if self.by_email(&mail)?.is_some_and(|x| x.id != u.id) {
            bail!("an account with this address already exists");
        }
        let c = self.db.lock().unwrap();
        c.execute(
            "UPDATE users SET email=?, name=?, admin=?, quota=?, blocked=? WHERE id=?",
            params![mail, tidy_name(&u.name, &mail), u.admin, u.quota, u.blocked, u.id],
        )?;
        Ok(())
    }

    pub fn delete(&self, id: i64) -> Result<()> {
        let mut c = self.db.lock().unwrap();
        let tx = c.transaction()?;
        for t in ["DELETE FROM links WHERE ?1 IN (owner, maker, guest)", "DELETE FROM members WHERE user=?", "DELETE FROM codes WHERE user=?", "DELETE FROM devices WHERE user=?", "DELETE FROM dav WHERE user=?", "DELETE FROM users WHERE id=?"] {
            tx.execute(t, [id])?;
        }
        Ok(tx.commit()?)
    }

    pub fn set_password(&self, id: i64, password: &str) -> Result<()> {
        password_rules(password)?;
        let salt = util::random::<16>();
        let hash = stretch(password, &salt, ITERATIONS);
        let mut c = self.db.lock().unwrap();
        let tx = c.transaction()?;
        tx.execute("UPDATE users SET salt=?, iterations=?, hash=? WHERE id=?", params![salt, ITERATIONS, hash, id])?;
        tx.execute("DELETE FROM codes WHERE user=?", [id])?;
        Ok(tx.commit()?)
    }

    /// Salt, iteration count and password hash. Made up for an unknown address, but always the same, so the answer
    /// does not reveal whether the account exists.
    pub fn secrets(&self, email: &str) -> Result<([u8; 16], u32, [u8; 32], Option<User>)> {
        let u = self.by_email(email)?.filter(|u| u.has_password && !u.blocked);
        let c = self.db.lock().unwrap();
        if let Some(u) = u {
            let (s, n, h) = c.query_row("SELECT salt, iterations, hash FROM users WHERE id=?", [u.id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
            return Ok((s, n, h, Some(u)));
        }
        let secret: [u8; 32] = c.query_row("SELECT v FROM settings WHERE k='secret'", [], |r| r.get(0))?;
        let salt = blake3::keyed_hash(&secret, email.trim().to_lowercase().as_bytes()).as_bytes()[..16].try_into()?;
        Ok((salt, ITERATIONS, util::random(), None))
    }

    pub fn check_password(&self, email: &str, password: &str) -> Result<Option<User>> {
        let (salt, n, hash, u) = self.secrets(email)?;
        // We compute it for an unknown address too, so the answer takes equally long.
        let good = blake3::Hash::from(stretch(password, &salt, n)) == blake3::Hash::from(hash);
        Ok(u.filter(|_| good))
    }

    /// A one-time code for setting a password.
    pub fn new_code(&self, id: i64, secs: i64) -> Result<String> {
        let code = util::to_hex(&util::random::<24>());
        let c = self.db.lock().unwrap();
        c.execute("DELETE FROM codes WHERE until<?", [now()])?;
        c.execute("INSERT INTO codes VALUES(?, ?, ?)", params![blake3::hash(code.as_bytes()).as_bytes(), id, now() + secs])?;
        Ok(code)
    }

    /// Whose code is this? Only setting the password uses it up.
    pub fn code_user(&self, code: &str) -> Result<Option<User>> {
        self.one("blocked=0 AND id=(SELECT user FROM codes WHERE hash=? AND until>=?)", params![blake3::hash(code.as_bytes()).as_bytes(), now()])
    }

    pub fn add_device(&self, user: i64, name: &str) -> Result<([u8; 16], [u8; 32])> {
        let (id, key) = (util::random(), util::random());
        let name: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
        self.db.lock().unwrap().execute("INSERT INTO devices VALUES(?, ?, ?, ?, ?, ?)", params![id, user, name, key, now(), now()])?;
        Ok((id, key))
    }

    /// The device key and its account; `None` when the device was disconnected or the account blocked.
    pub fn device(&self, id: &[u8; 16]) -> Result<Option<([u8; 32], User)>> {
        let Some(u) = self.one("blocked=0 AND id=(SELECT user FROM devices WHERE id=?)", [id])? else { return Ok(None) };
        let c = self.db.lock().unwrap();
        let key = c.prepare_cached("SELECT key FROM devices WHERE id=?")?.query_row([id], |r| r.get(0)).optional()?;
        Ok(key.map(|k| (k, u)))
    }

    /// Records a connection, at most once a minute.
    pub fn seen(&self, id: &[u8; 16]) -> Result<()> {
        self.db.lock().unwrap().prepare_cached("UPDATE devices SET seen=?1 WHERE id=?2 AND seen<?1-60")?.execute(params![now(), id])?;
        Ok(())
    }

    pub fn devices(&self, user: i64) -> Result<Vec<Device>> {
        let c = self.db.lock().unwrap();
        let get = |r: &Row| Ok(Device { id: r.get(0)?, name: r.get(1)?, created: r.get(2)?, seen: r.get(3)? });
        let v = c.prepare("SELECT id, name, created, seen FROM devices WHERE user=? ORDER BY seen DESC")?.query_map([user], get)?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    pub fn remove_device(&self, user: i64, id: &[u8; 16]) -> Result<bool> {
        Ok(self.db.lock().unwrap().execute("DELETE FROM devices WHERE id=? AND user=?", params![id, user])? > 0)
    }

    /// Creates a network drive password: 100 random bits in groups that are easy to copy by hand.
    pub fn add_dav(&self, user: i64, name: &str, read_only: bool) -> Result<String> {
        let code: String = util::random::<20>().iter().map(|b| b"abcdefghijkmnpqrstuvwxyz23456789"[*b as usize % 32] as char).collect();
        let name: String = name.trim().chars().filter(|c| !c.is_control()).take(60).collect();
        let name = if name.is_empty() { "network drive".into() } else { name };
        self.db.lock().unwrap().execute("INSERT INTO dav(user, name, hash, read_only, created) VALUES(?, ?, ?, ?, ?)", params![user, name, blake3::hash(code.as_bytes()).as_bytes(), read_only, now()])?;
        Ok(code.as_bytes().chunks(5).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join("-"))
    }

    fn dav_where(&self, filter: &str, p: impl rusqlite::Params) -> Result<Vec<Dav>> {
        let c = self.db.lock().unwrap();
        let get = |r: &Row| Ok(Dav { id: r.get(0)?, name: r.get(1)?, read_only: r.get(2)?, created: r.get(3)?, seen: r.get(4)? });
        let v = c.prepare_cached(&format!("SELECT id, name, read_only, created, seen FROM dav WHERE {filter} ORDER BY id DESC"))?.query_map(p, get)?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    pub fn dav_list(&self, user: i64) -> Result<Vec<Dav>> {
        self.dav_where("user=?", [user])
    }

    /// The account and the kind of access for an e-mail and a drive password. A fast hash is enough, because the
    /// password is entirely random.
    pub fn dav_user(&self, email: &str, password: &str) -> Result<Option<(User, Dav)>> {
        let Some(u) = self.by_email(email)?.filter(|u| !u.blocked) else { return Ok(None) };
        let code: String = password.chars().filter(|c| c.is_ascii_alphanumeric()).collect::<String>().to_lowercase();
        let hash = blake3::hash(code.as_bytes());
        let Some(d) = self.dav_where("user=? AND hash=?", params![u.id, hash.as_bytes()])?.pop() else { return Ok(None) };
        self.db.lock().unwrap().prepare_cached("UPDATE dav SET seen=?1 WHERE id=?2 AND ifnull(seen, 0)<?1-60")?.execute(params![now(), d.id])?;
        Ok(Some((u, d)))
    }

    pub fn remove_dav(&self, user: i64, id: i64) -> Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM dav WHERE id=? AND user=?", [id, user])?;
        Ok(())
    }

    pub fn members(&self) -> Result<Vec<Member>> {
        let c = self.db.lock().unwrap();
        let get = |r: &Row| Ok(Member { share: r.get(0)?, user: r.get(1)?, space: r.get(2)?, path: r.get(3)?, owner: r.get(4)?, perms: r.get(5)?, seen: r.get(6)?, maker: r.get(7)? });
        let v = c.prepare("SELECT share, user, space, path, owner, perms, seen, maker FROM members JOIN users ON id=user ORDER BY share, owner DESC")?.query_map([], get)?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    pub fn save_member(&self, m: &Member) -> Result<()> {
        let c = self.db.lock().unwrap();
        c.prepare_cached("INSERT OR REPLACE INTO members(share, user, path, owner, write, seen, perms, maker) VALUES(?, ?, ?, ?, ?, ?, ?, ?)")?.execute(params![m.share, m.user, m.path, m.owner, m.perms & may::EDIT != 0, m.seen, m.perms, m.maker])?;
        Ok(())
    }

    pub fn remove_member(&self, share: i64, user: i64) -> Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM members WHERE share=? AND user=?", [share, user])?;
        Ok(())
    }

    pub fn remove_share(&self, share: i64) -> Result<()> {
        self.db.lock().unwrap().execute("DELETE FROM members WHERE share=?", [share])?;
        Ok(())
    }

    /// Links and panel-only shares that match a condition.
    fn links_where(&self, filter: &str, p: impl rusqlite::Params) -> Result<Vec<Link>> {
        let c = self.db.lock().unwrap();
        let get = |r: &Row| {
            let (salt, hash): (Option<[u8; 16]>, Option<[u8; 32]>) = (r.get(8)?, r.get(9)?);
            let paths: String = r.get(6)?;
            Ok(Link {
                id: r.get(0)?, token: r.get(1)?, owner: r.get(2)?, maker: r.get(3)?, parent: r.get(4)?, guest: r.get(5)?,
                paths: serde_json::from_str(&paths).unwrap_or_default(), perms: r.get(7)?, password: salt.zip(hash), until: r.get(10)?, created: r.get(11)?,
            })
        };
        let q = format!("SELECT id, token, owner, maker, parent, guest, paths, perms, salt, hash, until, created FROM links WHERE {filter} ORDER BY id DESC");
        let v = c.prepare_cached(&q)?.query_map(p, get)?.collect::<Result<_, _>>()?;
        Ok(v)
    }

    /// Everything this person shared or was given.
    pub fn links_of(&self, user: i64) -> Result<Vec<Link>> {
        self.links_where("?1 IN (owner, maker, guest)", [user])
    }

    pub fn link(&self, id: i64) -> Result<Option<Link>> {
        Ok(self.links_where("id=?", [id])?.pop())
    }

    pub fn link_by_token(&self, token: &str) -> Result<Option<Link>> {
        Ok(self.links_where("token=?", [token])?.pop())
    }

    /// Saves a link; with a zero `id` it creates a new one and gives it an address.
    pub fn save_link(&self, l: &Link) -> Result<Link> {
        let paths = serde_json::to_string(&l.paths)?;
        let (salt, hash) = l.password.unzip();
        let mut l = l.clone();
        let c = self.db.lock().unwrap();
        if l.id > 0 {
            c.execute("UPDATE links SET perms=?, salt=?, hash=?, until=? WHERE id=?", params![l.perms, salt, hash, l.until, l.id])?;
            return Ok(l);
        }
        l.token = util::to_hex(&util::random::<12>());
        l.created = now();
        c.execute(
            "INSERT INTO links(token, owner, maker, parent, guest, paths, perms, salt, hash, until, created) VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            params![l.token, l.owner, l.maker, l.parent, l.guest, paths, l.perms, salt, hash, l.until, l.created],
        )?;
        l.id = c.last_insert_rowid();
        Ok(l)
    }

    pub fn links_in(&self, space: &str) -> Result<Vec<Link>> {
        self.links_where("owner=(SELECT id FROM users WHERE space=?)", [space])
    }

    pub fn move_link(&self, id: i64, paths: &[String]) -> Result<()> {
        self.db.lock().unwrap().execute("UPDATE links SET paths=? WHERE id=?", params![serde_json::to_string(paths)?, id])?;
        Ok(())
    }

    /// Deletes a link together with those made on its basis.
    pub fn remove_link(&self, id: i64) -> Result<()> {
        self.db.lock().unwrap().execute(
            "WITH RECURSIVE x(id) AS (VALUES(?) UNION SELECT l.id FROM links l JOIN x ON l.parent=x.id) DELETE FROM links WHERE id IN (SELECT id FROM x)",
            [id],
        )?;
        Ok(())
    }

    pub fn mail(&self) -> Result<Option<Mail>> {
        let c = self.db.lock().unwrap();
        let v: Option<Vec<u8>> = c.query_row("SELECT v FROM settings WHERE k='mail'", [], |r| r.get(0)).optional()?;
        Ok(v.map(|v| serde_json::from_slice(&v)).transpose()?)
    }

    pub fn set_mail(&self, m: Option<&Mail>) -> Result<()> {
        let c = self.db.lock().unwrap();
        match m {
            Some(m) => c.execute("INSERT OR REPLACE INTO settings VALUES('mail', ?)", [serde_json::to_vec(m)?])?,
            None => c.execute("DELETE FROM settings WHERE k='mail'", [])?,
        };
        Ok(())
    }
}

/// Lowercase without accents and extra spaces: "Łukasz" is found by "luk" too.
fn plain(s: &str) -> String {
    util::fold(s).split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The seed from which the panel draws the avatar: constant for the account and telling nothing about it.
pub fn avatar(u: &User) -> String {
    crate::util::to_hex(&blake3::hash(format!("awatar {} {}", u.id, u.created).as_bytes()).as_bytes()[..12])
}

/// An address that lets you tell apart two people with the same name without revealing it.
pub fn masked(mail: &str) -> String {
    let (name, host) = mail.split_once('@').unwrap_or((mail, ""));
    format!("{}…@{host}", name.chars().next().unwrap_or(' '))
}

fn tidy_name(name: &str, mail: &str) -> String {
    let s: String = name.trim().chars().filter(|c| !c.is_control()).take(80).collect();
    if s.is_empty() { mail.split('@').next().unwrap().into() } else { s }
}

impl Mail {
    pub fn check(&self) -> Result<()> {
        if self.host.is_empty() || self.port == 0 || !["tls", "starttls", "none"].contains(&self.security.as_str()) {
            bail!("enter the mail server, the port and the kind of encryption");
        }
        self.from.parse::<lettre::message::Mailbox>().ok().context("the sender address is not valid")?;
        if !(self.address.starts_with("http://") || self.address.starts_with("https://")) || self.address.contains(char::is_whitespace) {
            bail!("the panel address must start with http:// or https://");
        }
        Ok(())
    }

    pub fn send(&self, to: &str, subject: &str, text: String) -> Result<()> {
        use lettre::transport::smtp::{authentication::Credentials, client::{Tls, TlsParameters}};
        use lettre::{message::header::ContentType, Message, SmtpTransport, Transport};
        let m = Message::builder()
            .from(self.from.parse()?)
            .to(to.parse()?)
            .subject(subject)
            .header(ContentType::TEXT_PLAIN)
            .body(text)?;
        let tls = || TlsParameters::new(self.host.clone());
        let mut b = SmtpTransport::builder_dangerous(&self.host)
            .port(self.port)
            .timeout(Some(std::time::Duration::from_secs(15)))
            .tls(match self.security.as_str() {
                "tls" => Tls::Wrapper(tls()?),
                "starttls" => Tls::Required(tls()?),
                _ => Tls::None,
            });
        if !self.user.is_empty() {
            b = b.credentials(Credentials::new(self.user.clone(), self.password.clone()));
        }
        b.build().send(&m).context("the mail server refused")?;
        Ok(())
    }

    /// The link that opens the page for setting a password in the panel.
    pub fn link(&self, code: &str) -> String {
        format!("{}/#/password/{code}", self.address.trim_end_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_codes_and_devices() {
        let d = tempfile::tempdir().unwrap();
        let a = Accounts::open(&d.path().join("a.db")).unwrap();
        let o = a.create("Ala@Example.com", "", true, None, true).unwrap();
        assert!(o.owner() && o.email == "ala@example.com" && o.name == "ala");
        assert!(a.create("ala@example.com", "x", false, None, false).is_err());
        assert!(a.create("bad address", "x", false, None, false).is_err());
        let u = a.create("bob@example.com", "Bob", false, Some(5), false).unwrap();
        assert!(a.check_password("bob@example.com", "").unwrap().is_none(), "account without a password");

        let code = a.new_code(u.id, 60).unwrap();
        assert_eq!(a.code_user(&code).unwrap().unwrap().id, u.id);
        assert!(a.set_password(u.id, "short").is_err());
        a.set_password(u.id, "long password").unwrap();
        assert!(a.code_user(&code).unwrap().is_none(), "the code works once");
        assert!(a.code_user(&a.new_code(u.id, -5).unwrap()).unwrap().is_none(), "expired");
        assert_eq!(a.check_password(" BOB@example.com", "long password").unwrap().unwrap().id, u.id);
        assert!(a.check_password("bob@example.com", "long password!").unwrap().is_none());
        // An unknown address looks like a known one: the same salt every time you ask.
        assert_eq!(a.secrets("nobody@example.com").unwrap().0, a.secrets("nobody@example.com").unwrap().0);

        a.create("l@example.com", "Łucja Żak", false, None, false).unwrap();
        a.create("z@example.com", "Jan Lucjan", false, None, false).unwrap();
        let find = |q: &str| a.find(q, o.id).unwrap().into_iter().map(|u| u.name).collect::<Vec<_>>();
        assert_eq!(find(" luc"), ["Jan Lucjan", "Łucja Żak"]);
        assert_eq!(find("ucja"), ["Jan Lucjan", "Łucja Żak"]);
        assert_eq!((find("ŻA"), find("łucja  ż")), (vec!["Łucja Żak".into()], vec!["Łucja Żak".into()]));
        assert_eq!((find("a").len(), find("ala").len(), find("bob@example").len(), find("BOB@example.com")), (0, 0, 0, vec!["Bob".into()]));
        assert_eq!(masked("bob@example.com"), "b…@example.com");

        let (id, key) = a.add_device(u.id, "laptop").unwrap();
        assert_eq!(a.device(&id).unwrap().unwrap().0, key);
        a.update(&User { blocked: true, ..u.clone() }).unwrap();
        assert!(a.device(&id).unwrap().is_none() && a.check_password("bob@example.com", "long password").unwrap().is_none());
        a.update(&u).unwrap();
        assert!(!a.remove_device(o.id, &id).unwrap(), "somebody else's device");
        assert!(a.remove_device(u.id, &id).unwrap() && a.device(&id).unwrap().is_none());
        a.delete(u.id).unwrap();
        assert!(a.create("bob@example.com", "", false, None, false).unwrap().id > u.id);
    }
}
