//! Wersje i kosz. Działa obok trwającego `watch`, bo nie dotyka stanu folderu.
use super::*;
use crate::net::Conn;

pub struct Remote {
    conn: Conn,
    /// Ścieżka względem połączonego folderu; pusta oznacza cały.
    pub path: String,
    pub root: PathBuf,
}

impl Remote {
    /// `p` to folder, plik lub ścieżka, której już nie ma na dysku.
    pub fn open(p: &Path) -> Result<Remote> {
        let p = std::path::absolute(p)?;
        let root = p.ancestors().find(|a| state_path(a).exists());
        let root = root.with_context(|| format!("{} nie leży w folderze połączonym z serwerem", p.display()))?.to_path_buf();
        let parts: Option<Vec<&str>> = p.strip_prefix(&root)?.iter().map(|c| c.to_str()).collect();
        let path = parts.context("nazwa spoza Unicode")?.join("/");
        if !path.is_empty() && !valid_path(&path) {
            bail!("nieprawidłowa ścieżka");
        }
        let conn = transfer::connect(&load_config(&root)?, None)?.0;
        Ok(Remote { conn, path, root })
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

    fn count(&mut self, r: Req) -> Result<u64> {
        match self.conn.call(&r)? {
            Resp::Count(n) => Ok(n),
            _ => bail!("nieoczekiwana odpowiedź"),
        }
    }
}
