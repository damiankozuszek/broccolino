//! Types shared by the client and the server, and the protocol messages.
use serde::{Deserialize, Serialize};

/// Increase it when a client cannot synchronize without the new messages. Those it can do without (`Me`, `Window`)
/// simply do not work with an older server. The server is updated first and still supports clients from `MIN_PROTO`
/// on, but programs on computers may update themselves earlier, so a client that must talk to an older server has to
/// lower the number it sends. Add new variants of `Req` and `Resp` only at the end and do not change the existing ones. A client must
/// not receive a variant it does not know. When compatibility cannot be kept, raise `MIN_PROTO` too.
/// A backup server learns from `Hello` and `Look` which version to take, so these two have to work for the oldest one in use.
pub const PROTO: u32 = 5;
pub const MIN_PROTO: u32 = 3;

/// Files up to this size travel with the list of changes or the commit, without a separate round trip.
pub const INLINE_FILE: u64 = 64 << 10;
pub const INLINE_TOTAL: u64 = 256 << 10;
pub type Hash = [u8; 32];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ChunkRef {
    pub hash: Hash,
    pub len: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    File,
    Dir,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Content {
    pub kind: Kind,
    pub size: u64,
    pub mtime: i64, // ns since the epoch
    pub chunks: Vec<ChunkRef>,
}

impl Content {
    /// The same content; the modification time does not matter.
    pub fn same(&self, kind: Kind, chunks: &[ChunkRef]) -> bool {
        self.kind == kind && self.chunks == chunks
    }
}

/// The current state of a path on the server. `content == None` means a deletion.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Change {
    pub path: String,
    pub rev: u64,
    pub content: Option<Content>,
}

/// A change submitted by a client. `base` is the revision the client worked on.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Op {
    pub path: String,
    pub base: u64,
    pub content: Option<Content>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum OpResult {
    Accepted(u64),
    Conflict,
    /// The account is out of space. Only devices connected by signing in get this.
    Full,
    /// The folder was shared as read-only.
    Denied,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Req {
    /// Travels in the first message of the key exchange. With `since` the server also sends the answer to `Changes`
    /// right away. `folder` is a place on the server: `/` or `/Home/Photos`; without the leading slash it is a
    /// library name from before version 0.3. Paths and revisions in later messages are relative to this folder.
    Hello { proto: u32, folder: String, device: String, since: Option<u64> },
    /// Which of these chunks does the server not have?
    Have(Vec<Hash>),
    /// Confirm that all chunks sent so far were processed.
    Barrier,
    Get(Vec<Hash>),
    Commit(Vec<Op>),
    Changes { since: u64 },
    Watch { since: u64 },
    /// The saved versions of a file, also from before a rename.
    Versions(String),
    Trash,
    /// Restores the given version or, without `rev`, everything from the trash under this path.
    Restore { path: String, rev: Option<u64> },
    EmptyTrash,
    /// How much space does this account use and how much is it allotted?
    Room,
    /// This device disconnects from the account for good.
    Forget,
    /// Whose account is this and how much does it use?
    Me,
    /// One-time access to the panel for a window opened by the program.
    Window,
    /// The server was restored from a backup: up to which revision is its history the same as the one this device knows
    /// under the given folder identifier? Only servers that can be restored get this question.
    Common([u8; 16]),
    /// Only for the backup server, with the key of the server: from now on send every change of the whole server. `at`:
    /// where the copy ended last time.
    Mirror { format: u32, id: [u8; 16], at: Option<(u64, u64)> },
    /// The answer is `Have` and after it the chunks that are there. `left`: how many bytes are still missing.
    Fetch { chunks: Vec<Hash>, left: u64 },
    /// Everything up to this number is safely in the copy.
    Copied(u64),
    /// The name, the colours and the icon of this installation, and the version of the server.
    Look,
    /// A picture named in `Look` or `Me`, as PNG.
    Picture(String),
    /// Only from the backup server: its version, and why it could not take that of the main one. Since 0.5.7.
    Program { version: String, trouble: String },
}

/// A value from a database.
#[derive(Clone, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Cell {
    Null,
    Int(i64),
    Text(String),
    Blob(Vec<u8>),
}

/// The present state of one row; without `row` it was deleted.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct RowChange {
    pub table: u8,
    pub key: Cell,
    pub row: Option<Vec<Cell>>,
}

#[derive(Debug, Serialize, Deserialize)]
pub enum MirrorPart {
    /// The next piece of a whole database, compressed.
    File { db: String, data: Vec<u8> },
    Rows { db: String, rows: Vec<RowChange> },
    /// The end of changes from one moment, and the list of accounts.
    End { boot: u64, seq: u64, spaces: Vec<String> },
}

#[derive(Debug, Serialize, Deserialize)]
pub enum Resp {
    Hello { folder_id: [u8; 16], rev: u64 },
    Have(Vec<bool>),
    Done,
    Committed { before: u64, after: u64, results: Vec<OpResult> },
    /// This message is followed by `inline` frames with the content of small files.
    Changes { items: Vec<Change>, more: bool, inline: u32 },
    Rev(u64),
    /// The commit points to chunks the server no longer has; the client must send them.
    Missing,
    Versions { items: Vec<Version>, keep_secs: u64 },
    Count(u64),
    Err(String),
    /// `room`: how much more fits. `shared`: folders of others, whether they are writable and the owner's free
    /// space.
    Room { room: Option<u64>, shared: Vec<(String, bool, Option<u64>)> },
    Me { name: String, email: String, avatar: String, used: u64, limit: Option<u64> },
    /// `path`: where in the whole tree the client's folder is. `port`: of the panel on the server, `address`: from
    /// the mail settings.
    Window { code: String, path: String, port: u16, address: Option<String> },
    Mirror(MirrorPart),
    /// `colors`: the main one and that of the background. `icon`: the name of a picture. Empty ones mean the ordinary look.
    /// `admin`: whether the user of this device is an administrator.
    Look { name: String, colors: Option<([u8; 3], [u8; 3])>, icon: Option<String>, version: String, admin: bool },
    Picture(Vec<u8>),
}

/// Signing a new device in with a password. The password itself never leaves the device: both sides only prove they
/// know its hash, and the proof is valid on this one connection.
#[derive(Debug, Serialize, Deserialize)]
pub enum Login {
    Start { proto: u32, email: String, device: String },
    Proof([u8; 32]),
}

#[derive(Debug, Serialize, Deserialize)]
pub enum LoginReply {
    Salt { salt: [u8; 16], iterations: u32 },
    /// The device key. `proof` confirms that this is the real server and not somebody on the way.
    Welcome { id: [u8; 16], key: [u8; 32], proof: [u8; 32] },
    Refused(String),
}

/// A saved version of a file.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Version {
    pub path: String,
    pub rev: u64,
    pub kind: Kind,
    pub size: u64,
    /// When and from which device it was saved (seconds since the epoch).
    pub time: i64,
    pub device: String,
    /// When it stopped being current; `None` means the current one.
    pub until: Option<i64>,
}

/// A chunk in the form in which it lies on the server's disk and travels over the network.
#[derive(Clone, Debug)]
pub struct Packed {
    pub hash: Hash,
    pub zstd: bool,
    pub raw_len: u32,
    pub data: Vec<u8>,
}

/// The client's working directory in the synchronized folder.
pub const META_DIR: &str = ".broccolino";

/// Paths come from the network, so both sides check them before use.
pub fn valid_path(p: &str) -> bool {
    !p.is_empty()
        && p.len() <= 4096
        && !p.contains(['\\', '\0'])
        && p.split('/').all(|c| !c.is_empty() && c != "." && c != ".." && !c.eq_ignore_ascii_case(META_DIR))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Installed clients know exactly this byte layout.
    #[test]
    fn wire_format_is_stable() {
        let req = |r: Req| postcard::to_stdvec(&r).unwrap();
        let hello = Req::Hello { proto: 3, folder: "ab".into(), device: "c".into(), since: Some(300) };
        assert_eq!(req(hello), [0, 3, 2, b'a', b'b', 1, b'c', 1, 0xac, 2]);
        let content = Content { kind: Kind::Dir, size: 1, mtime: -1, chunks: vec![] };
        assert_eq!(req(Req::Commit(vec![Op { path: "p".into(), base: 5, content: Some(content) }])), [4, 1, 1, b'p', 5, 1, 1, 1, 1, 0]);
        assert_eq!((req(Req::EmptyTrash), req(Req::Me), req(Req::Window)), (vec![10], vec![13], vec![14]));
        assert_eq!(req(Req::Common([7; 16]))[..2], [15, 7]);
        assert_eq!(req(Req::Look), [19]);
        let resp = |r: Resp| postcard::to_stdvec(&r).unwrap()[0];
        assert_eq!([resp(Resp::Rev(1)), resp(Resp::Missing), resp(Resp::Count(1)), resp(Resp::Err("".into()))], RESP);
    }
    const RESP: [u8; 4] = [5, 6, 8, 9];
}
