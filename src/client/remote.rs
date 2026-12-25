//! Wersje i kosz. Działa obok trwającego `watch`, bo nie dotyka stanu folderu.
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
    /// Miejsce połączonego folderu w całym drzewie; puste oznacza całe drzewo.
    path: String,
}

impl Window {
    /// Adres okna pokazującego `what`: `zmiany`, `udostepnione`, `kosz`, a dla plików `udostepnij` albo `wersje`.
    /// `own`: osobne okno programu; w zwykłej przeglądarce panel zachowa zalogowane tam konto.
    pub fn url(&self, what: &str, paths: &[String], own: bool) -> String {
        let enc = |s: &str| s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>();
        let mut u = format!("{}/#/okno/{}{}/{what}", self.web, if own { "" } else { "-" }, self.code);
        for p in paths {
            u += "/";
            u += &enc(&if self.path.is_empty() { p.clone() } else { format!("{}/{p}", self.path) });
        }
        u
    }
}

pub struct Remote {
    conn: Conn,
    server: String,
    /// Ścieżka względem połączonego folderu; pusta oznacza cały.
    pub path: String,
    pub root: PathBuf,
}

impl Remote {
    /// Połączony folder, w którym leży `p`, i ścieżka względem niego.
    pub fn place(p: &Path) -> Result<(PathBuf, String)> {
        let p = std::path::absolute(p)?;
        let root = p.ancestors().find(|a| state_path(a).exists());
        let root = root.with_context(|| format!("{} nie leży w folderze połączonym z serwerem", p.display()))?.to_path_buf();
        let parts: Option<Vec<&str>> = p.strip_prefix(&root)?.iter().map(|c| c.to_str()).collect();
        let path = parts.context("nazwa spoza Unicode")?.join("/");
        if !path.is_empty() && !valid_path(&path) {
            bail!("nieprawidłowa ścieżka");
        }
        Ok((root, path))
    }

    /// `p` to folder, plik lub ścieżka, której już nie ma na dysku.
    pub fn open(p: &Path) -> Result<Remote> {
        let (root, path) = Remote::place(p)?;
        let cfg = load_config(&root)?;
        let conn = transfer::connect(&cfg, None)?.0;
        Ok(Remote { conn, server: cfg.server, path, root })
    }

    /// Wersje pliku od najnowszej i czas ich przechowywania w sekundach.
    pub fn versions(&mut self) -> Result<(Vec<Version>, u64)> {
        let r = Req::Versions(self.path.clone());
        self.list(r)
    }

    /// Usunięte pliki leżące pod wybraną ścieżką.
    pub fn trash(&mut self) -> Result<(Vec<Version>, u64)> {
        let (mut v, keep) = self.list(Req::Trash)?;
        let inside = format!("{}/", self.path);
        v.retain(|x| self.path.is_empty() || x.path == self.path || x.path.starts_with(&inside));
        Ok((v, keep))
    }

    fn list(&mut self, r: Req) -> Result<(Vec<Version>, u64)> {
        match self.conn.call(&r)? {
            Resp::Versions { items, keep_secs } => Ok((items, keep_secs)),
            _ => bail!("nieoczekiwana odpowiedź"),
        }
    }

    /// Zwraca liczbę przywróconych plików. Na dysk trafią przy najbliższej synchronizacji.
    pub fn restore(&mut self, rev: Option<u64>) -> Result<u64> {
        if self.path.is_empty() {
            bail!("wskaż plik lub folder do przywrócenia");
        }
        self.count(Req::Restore { path: self.path.clone(), rev })
    }

    pub fn empty_trash(&mut self) -> Result<u64> {
        self.count(Req::EmptyTrash)
    }

    /// Czyje to konto: imię, e-mail, ziarno awatara, zajęte miejsce i limit.
    pub fn account(&mut self) -> Result<Account> {
        match self.extra(&Req::Me)? {
            Resp::Me { name, email, avatar, used, limit } => Ok(Account { name, email, avatar, used, limit }),
            _ => bail!("nieoczekiwana odpowiedź"),
        }
    }

    /// Adres panelu i jednorazowy kod, z którym okno programu wejdzie do niego bez hasła.
    pub fn window(&mut self) -> Result<Window> {
        let Resp::Window { code, path, port, address } = self.extra(&Req::Window)? else { bail!("nieoczekiwana odpowiedź") };
        let server = &self.server;
        let web = if server.contains("://") {
            server.trim_end_matches('/').to_string()
        } else {
            // Adres z ustawień poczty bywa publiczny, ale stąd nie musi być osiągalny.
            let known = address.map(|a| a.trim_end_matches('/').to_string()).filter(|a| (a.starts_with("https://") || a.starts_with("http://")) && !a.contains(char::is_whitespace));
            match known {
                Some(a) if crate::net::open(&a).is_ok() => a,
                _ if port == 0 => bail!("panel WWW na serwerze jest wyłączony"),
                _ => format!("http://{}:{port}", server.rsplit_once(':').map_or(server.as_str(), |x| x.0)),
            }
        };
        Ok(Window { web, code, path })
    }

    fn extra(&mut self, r: &Req) -> Result<Resp> {
        self.conn.call(r).map_err(|e| if e.to_string().starts_with("serwer: ") { e.context("ta funkcja wymaga serwera w wersji 0.4.3 lub nowszej") } else { e })
    }

    fn count(&mut self, r: Req) -> Result<u64> {
        match self.conn.call(&r)? {
            Resp::Count(n) => Ok(n),
            _ => bail!("nieoczekiwana odpowiedź"),
        }
    }
}
