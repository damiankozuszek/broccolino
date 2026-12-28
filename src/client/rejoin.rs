//! Joining this folder with a server restored from a backup. The server went back in time and this device did not, so
//! what appeared here after the backup is sent to the server again instead of being taken for deleted.
use super::*;
use crate::state::Update;

impl Client {
    /// Rewrites the state so that an ordinary synchronization finishes the work. Interrupted, it starts from the
    /// beginning, because the new identifier is saved last.
    pub(super) fn rejoin(&mut self, old: [u8; 16], new: [u8; 16]) -> Result<bool> {
        self.net.reset();
        self.net.hello(None)?;
        let Resp::Rev(common) = self.net.call(&[], &Req::Common(old))? else { bail!("unexpected answer") };
        let mut server: HashMap<String, Change> = HashMap::new();
        let mut since = 0;
        loop {
            let page = self.net.changes(since)?;
            since = page.items.last().map_or(since, |c| c.rev);
            server.extend(page.items.into_iter().map(|c| (c.path.clone(), c)));
            if !page.more {
                break;
            }
        }
        let mut up = Update { cursor: Some(0), undefer: self.st.deferred.keys().cloned().collect(), ..Default::default() };
        let mut lost = Vec::new();
        for (path, e) in &self.st.map {
            let there = server.get(path);
            if e.rev <= common && there.is_some() {
                continue; // both sides remember it the same way
            }
            let at = self.abs(path);
            // Only a placeholder is here, and the server no longer has this content.
            let hollow = || lstat(&at).ok().flatten().is_some_and(|m| e.kind == Kind::File && cloud::is_online_only(&m) && is_clean(Some(e), &m, || util::path_id(&at, &m)));
            let entry = match there.and_then(|c| Some((c.rev, c.content.as_ref()?))) {
                Some((rev, c)) if c.same(e.kind, &e.chunks) => Some(Entry { rev, ..e.clone() }),
                Some(_) if hollow() => Some(Entry { rev: 0, ..e.clone() }), // the version from the server will replace it
                // The version from here is newer than the backup: the state pretends it is a fresh change.
                Some((rev, c)) if rev <= common && c.kind == Kind::File && e.kind == Kind::File => {
                    Some(Entry { rev, size: c.size, chunks: c.chunks.clone(), mtime: i64::MIN, ..e.clone() })
                }
                // Somebody has already changed it on the restored server: both versions stay, as with any conflict.
                Some(_) => None,
                None => {
                    if hollow() {
                        lost.push(at);
                    }
                    None
                }
            };
            up.entries.push((path.clone(), entry));
        }
        for p in lost {
            std::fs::remove_file(p)?;
        }
        self.st.apply(up)?;
        self.st.set("library_id", &new)?;
        self.pushed = None;
        self.net.reset();
        self.net.hello(Some(0))?;
        Ok(true)
    }
}
