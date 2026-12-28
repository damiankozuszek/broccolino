//! The virtual drive exists only in Windows; here it is a type that cannot be created.
use super::*;

pub enum Cloud {}

pub fn is_online_only(_: &Metadata) -> bool {
    false
}

pub fn wish(_: &Metadata, _: bool) -> Option<bool> {
    None
}

pub fn changed(_: &Path) -> bool {
    false
}

pub fn register(_: &Path, _: bool) -> Result<()> {
    bail!("the virtual drive works only in Windows")
}

pub fn unregister(root: &Path) -> Result<()> {
    register(root, false)
}

impl Cloud {
    pub fn connect(root: &Path, _: Config) -> Result<Cloud> {
        register(root, false)?;
        unreachable!()
    }
    pub fn known_chunks(&self, _: &Path, _: u64) -> Option<Vec<ChunkRef>> {
        match *self {}
    }
    pub fn wants_content(&self, _: &str) -> (bool, Option<bool>) {
        match *self {}
    }
    pub fn create(&self, _: &Path, _: &[(String, &Content)]) -> Result<()> {
        match *self {}
    }
    pub fn mark(&self, _: &Path, _: &[ChunkRef], _: u64, _: Option<i64>) -> Result<()> {
        match *self {}
    }
    pub fn mark_dir(&self, _: &Path) -> Result<()> {
        match *self {}
    }
    pub fn set_pin(&self, _: &Path, _: Option<bool>) -> Result<()> {
        match *self {}
    }
    pub fn free(&self, _: &Path) -> Result<()> {
        match *self {}
    }
    pub fn fill(&self, _: PathBuf) {
        match *self {}
    }
    pub fn take_failed(&self) -> Vec<PathBuf> {
        match *self {}
    }
    pub fn filling(&self) -> usize {
        match *self {}
    }
    pub fn counter(&self) -> Box<dyn Fn() -> usize + Send + Sync> {
        match *self {}
    }
    pub fn keep_all(&self, _: bool) {
        match *self {}
    }
}
