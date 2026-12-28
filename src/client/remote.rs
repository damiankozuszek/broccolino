//! Versions and the trash. Works next to a running `watch`, because it does not touch the state of the folder.
use super::*;
use crate::net::Conn;

#[derive(Clone)]
pub struct Account {
    pub name: String,
    pub email: String,
    pub avatar: String,
    pub used: u64,
    pub limit: Option<u64>,
}

pub struct Window {
    pub web: String,
    pub code: String,
    /// The place of the connected folder in the whole tree; empty means the whole tree.
    path: String,
}

impl Window {
    /// The other way round: a path relative to the connected folder, if the thing lies in it.
    pub fn local<'a>(&self, full: &'a str) -> Option<&'a str> {
        if self.path.is_empty() { Some(full) } else { full.strip_prefix(&self.path)?.strip_prefix('/') }
    }

    /// The path in the whole tree for a path relative to the connected folder.
    pub fn full(&self, rel: &str) -> String {
        if self.path.is_empty() { rel.into() } else { format!("{}/{rel}", self.path) }
    }
}

pub struct Remote {
    conn: Conn,
    server: String,
    /// A path relative to the connected folder; empty means all of it.
    pub path: String,
    pub root: PathBuf,
}

impl Remote {
    /// The connected folder that contains `p`, and the path relative to it.
    pub fn place(p: &Path) -> Result<(PathBuf, String)> {
        let p = std::path::absolute(p)?;
        let root = p.ancestors().find(|a| state_path(a).exists());
        let root = root.with_context(|| format!("{} is not in a folder connected with a server", p.display()))?.to_path_buf();
        let parts: Option<Vec<&str>> = p.strip_prefix(&root)?.iter().map(|c| c.to_str()).collect();
        let path = parts.context("the name is not valid Unicode")?.join("/");
        if !path.is_empty() && !valid_path(&path) {
            bail!("invalid path");
        }
        Ok((root, path))
    }

    /// `p` is a folder, a file or a path that is no longer on the disk.
    pub fn open(p: &Path) -> Result<Remote> {
        let (root, path) = Remote::place(p)?;
        let cfg = load_config(&root)?;
        let conn = transfer::connect(&cfg, None)?.0;
        Ok(Remote { conn, server: cfg.server, path, root })
    }

    /// Versions of a file, newest first, and how long they are kept, in seconds.
    pub fn versions(&mut self) -> Result<(Vec<Version>, u64)> {
        let r = Req::Versions(self.path.clone());
        self.list(r)
    }

    /// Deleted files under the chosen path.
    pub fn trash(&mut self) -> Result<(Vec<Version>, u64)> {
        let (mut v, keep) = self.list(Req::Trash)?;
        let inside = format!("{}/", self.path);
        v.retain(|x| self.path.is_empty() || x.path == self.path || x.path.starts_with(&inside));
        Ok((v, keep))
    }

    fn list(&mut self, r: Req) -> Result<(Vec<Version>, u64)> {
        match self.conn.call(&r)? {
            Resp::Versions { items, keep_secs } => Ok((items, keep_secs)),
            _ => bail!("unexpected answer"),
        }
    }

    /// Returns the number of restored files. They reach the disk with the next synchronization.
    pub fn restore(&mut self, rev: Option<u64>) -> Result<u64> {
        if self.path.is_empty() {
            bail!("choose a file or folder to restore");
        }
        self.count(Req::Restore { path: self.path.clone(), rev })
    }

    pub fn empty_trash(&mut self) -> Result<u64> {
        self.count(Req::EmptyTrash)
    }

    /// Whose account this is: name, e-mail, avatar seed, space used and the limit.
    pub fn account(&mut self) -> Result<Account> {
        match self.extra(&Req::Me)? {
            Resp::Me { name, email, avatar, used, limit } => Ok(Account { name, email, avatar, used, limit }),
            _ => bail!("unexpected answer"),
        }
    }

    /// The name, colours and the name of the icon of the installation. Older servers do not know the question.
    pub fn look(&mut self) -> Result<(String, Option<([u8; 3], [u8; 3])>, Option<String>)> {
        match self.extra(&Req::Look)? {
            Resp::Look { name, colors, icon, .. } => Ok((name, colors, icon)),
            _ => bail!("unexpected answer"),
        }
    }

    /// The version of the server and whether the user is an administrator there.
    pub fn version(&mut self) -> Result<(String, bool)> {
        match self.extra(&Req::Look)? {
            Resp::Look { version, admin, .. } => Ok((version, admin)),
            _ => bail!("unexpected answer"),
        }
    }

    /// The content of a PNG file.
    pub fn picture(&mut self, name: &str) -> Result<Vec<u8>> {
        match self.extra(&Req::Picture(name.into()))? {
            Resp::Picture(b) => Ok(b),
            _ => bail!("unexpected answer"),
        }
    }

    /// The panel address and a one-time code with which a program window enters it without a password.
    pub fn window(&mut self) -> Result<Window> {
        let Resp::Window { code, path, port, address } = self.extra(&Req::Window)? else { bail!("unexpected answer") };
        let server = &self.server;
        let web = if server.contains("://") {
            server.trim_end_matches('/').to_string()
        } else {
            // The address from the mail settings may be public, but it does not have to be reachable from here.
            let known = address.map(|a| a.trim_end_matches('/').to_string()).filter(|a| (a.starts_with("https://") || a.starts_with("http://")) && !a.contains(char::is_whitespace));
            match known {
                Some(a) if crate::net::open(&a).is_ok() => a,
                _ if port == 0 => bail!("the web panel is turned off on the server"),
                _ => format!("http://{}:{port}", server.rsplit_once(':').map_or(server.as_str(), |x| x.0)),
            }
        };
        Ok(Window { web, code, path })
    }

    fn extra(&mut self, r: &Req) -> Result<Resp> {
        // An older server cannot read the request, and says so in the words of the library.
        let unknown = postcard::from_bytes::<Req>(&[0xff, 0x7f]).err().map_or(String::new(), |e| e.to_string());
        self.conn.call(r).map_err(|e| if e.to_string().ends_with(&unknown) { e.context("this feature needs a server in version 0.4.3 or newer") } else { e })
    }

    fn count(&mut self, r: Req) -> Result<u64> {
        match self.conn.call(&r)? {
            Resp::Count(n) => Ok(n),
            _ => bail!("unexpected answer"),
        }
    }
}
