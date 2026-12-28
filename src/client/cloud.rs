//! A virtual drive on the Cloud Files mechanism built into Windows (the same one OneDrive uses). Every file from
//! the server is on the disk right away: the name, size and date are real, and the system fetches the content
//! through us when the file is opened. The user decides what stays on this computer in the Explorer menu ("Always
//! keep on this device", "Free up space").
use super::transfer::Net;
use super::*;
use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::{offset_of, size_of, zeroed};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering::*};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Condvar, Mutex};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Storage::CloudFilters::*;
use windows_sys::Win32::Storage::FileSystem::*;
use windows_sys::Win32::System::Registry::{RegDeleteTreeW, HKEY_CURRENT_USER};

const PAGE: u64 = 4096;
/// This much content is fetched at once; the next batch flies while the previous one goes to the disk.
const WINDOW: u64 = 16 << 20;
/// Files downloaded at the same time because of "always keep on this device".
const FILLERS: usize = 4;
const MAX_IDENTITY: usize = CF_PLACEHOLDER_MAX_FILE_IDENTITY_LENGTH as usize;
const PROVIDER: &str = "Broccolino";

fn wide(p: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    p.as_os_str().encode_wide().chain([0]).collect()
}

fn ok(hr: i32) -> std::io::Result<()> {
    if hr >= 0 {
        return Ok(());
    }
    // Ordinary Windows errors are wrapped in an HRESULT; unwrapped they have a readable description.
    let code = if (hr as u32) >> 16 == 0x8007 { hr & 0xffff } else { hr };
    Err(std::io::Error::from_raw_os_error(code))
}

/// The content is not (entirely) on this disk.
pub fn is_online_only(m: &Metadata) -> bool {
    m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS != 0
}

/// The user's wish: `Some(true)` always on this computer, `Some(false)` free up space.
fn pin(m: &Metadata) -> Option<bool> {
    match m.file_attributes() {
        a if a & FILE_ATTRIBUTE_PINNED != 0 => Some(true),
        a if a & FILE_ATTRIBUTE_UNPINNED != 0 => Some(false),
        _ => None,
    }
}

/// Does the content of the file have to be fetched (`true`) or released (`false`)? `keep`: we keep everything by
/// default.
pub fn wish(m: &Metadata, keep: bool) -> Option<bool> {
    pin(m).or(keep.then_some(true)).filter(|&want| m.len() > 0 && want == is_online_only(m))
}

/// A description of the content stored in the file itself. The chunk list of a large file does not fit there, so
/// its hash takes its place and the list goes to the database.
fn identity(chunks: &[ChunkRef]) -> (Vec<u8>, bool) {
    let mut v = vec![1];
    v.extend(postcard::to_stdvec(chunks).unwrap());
    if v.len() <= MAX_IDENTITY {
        return (v, false);
    }
    let mut h = blake3::Hasher::new();
    chunks.iter().for_each(|c| {
        h.update(&c.hash);
    });
    (std::iter::once(2).chain(*h.finalize().as_bytes()).collect(), true)
}

fn open(p: &Path, access: u32) -> std::io::Result<File> {
    let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
    File::options().access_mode(access).share_mode(share).custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT).open(p)
}

struct Info {
    identity: Vec<u8>,
    modified: i64,
    in_sync: bool,
}

/// `None` when it is an ordinary file Windows knows nothing more about.
fn info(f: &File) -> Option<Info> {
    let mut b = vec![0u64; (size_of::<CF_PLACEHOLDER_STANDARD_INFO>() + MAX_IDENTITY) / 8 + 1];
    let mut n = 0;
    unsafe {
        ok(CfGetPlaceholderInfo(f.as_raw_handle(), CF_PLACEHOLDER_INFO_STANDARD, b.as_mut_ptr().cast(), b.len() as u32 * 8, &mut n)).ok()?;
        let i = &*b.as_ptr().cast::<CF_PLACEHOLDER_STANDARD_INFO>();
        let at = b.as_ptr().cast::<u8>().add(offset_of!(CF_PLACEHOLDER_STANDARD_INFO, FileIdentity));
        Some(Info { identity: std::slice::from_raw_parts(at, i.FileIdentityLength as usize).to_vec(), modified: i.ModifiedDataSize, in_sync: i.InSyncState == CF_IN_SYNC_STATE_IN_SYNC })
    }
}

struct Inner {
    /// Keep on the disk everything the user has not explicitly released.
    keep: AtomicBool,
    cfg: Config,
    db: Mutex<rusqlite::Connection>,
    nets: Mutex<Vec<Net>>,
    fill: Mutex<Fill>,
    changed: Condvar,
}

#[derive(Default)]
struct Fill {
    queue: BTreeSet<PathBuf>,
    active: HashSet<PathBuf>,
    failed: Vec<PathBuf>,
    closed: bool,
}

pub struct Cloud {
    root: PathBuf,
    key: CF_CONNECTION_KEY,
    inner: Arc<Inner>,
}

/// One request from the system for the content of a file.
struct Transfer {
    key: CF_CONNECTION_KEY,
    transfer: i64,
    request: i64,
    done: AtomicI64,
}

impl Transfer {
    fn send(&self, status: NTSTATUS, b: *const u8, offset: u64, length: u64) -> std::io::Result<()> {
        unsafe {
            let mut i: CF_OPERATION_INFO = zeroed();
            i.StructSize = size_of::<CF_OPERATION_INFO>() as u32;
            i.Type = CF_OPERATION_TYPE_TRANSFER_DATA;
            (i.ConnectionKey, i.TransferKey, i.RequestKey) = (self.key, self.transfer, self.request);
            let mut p: CF_OPERATION_PARAMETERS = zeroed();
            p.ParamSize = (offset_of!(CF_OPERATION_PARAMETERS, Anonymous) + size_of::<CF_OPERATION_PARAMETERS_0_0>()) as u32;
            p.Anonymous.TransferData = CF_OPERATION_PARAMETERS_0_0 {
                Flags: CF_OPERATION_TRANSFER_DATA_FLAG_NONE,
                CompletionStatus: status,
                Buffer: b.cast(),
                Offset: offset as i64,
                Length: length as i64,
            };
            ok(CfExecute(&i, &mut p))
        }
    }
}

impl Inner {
    /// The chunks of a file from the description we stored in it.
    fn chunks(&self, identity: &[u8]) -> Result<Vec<ChunkRef>> {
        match identity.split_first() {
            Some((1, b)) => Ok(postcard::from_bytes(b)?),
            Some((2, id)) => {
                let db = self.db.lock().unwrap();
                let b: Vec<u8> = db.query_row("SELECT chunks FROM contents WHERE id=?", [id], |r| r.get(0)).context("unknown file content")?;
                Ok(postcard::from_bytes(&b)?)
            }
            _ => bail!("unknown file description"),
        }
    }

    fn identity(&self, chunks: &[ChunkRef]) -> Result<Vec<u8>> {
        let (id, long) = identity(chunks);
        if long {
            let row = rusqlite::params![&id[1..], postcard::to_stdvec(chunks)?];
            self.db.lock().unwrap().execute("INSERT OR IGNORE INTO contents(id, chunks) VALUES(?,?)", row)?;
        }
        Ok(id)
    }

    /// Delivers a part of a file to the system. Chunks arrive in any order while the system takes them aligned to 4
    /// KB, so we assemble them in batches and hand them over in sequence.
    fn deliver(&self, t: &Transfer, identity: &[u8], from: u64, to: u64, size: u64) -> Result<()> {
        let chunks = self.chunks(identity)?;
        if chunks.iter().map(|c| c.len as u64).sum::<u64>() != size {
            bail!("the file description does not match its size");
        }
        let (from, to) = (from / PAGE * PAGE, to.div_ceil(PAGE).saturating_mul(PAGE).min(size));
        let mut net = self.nets.lock().unwrap().pop().unwrap_or_else(|| Net::new(self.cfg.clone()));
        net.hello(None)?;
        std::thread::scope(|s| {
            let (tx, rx) = sync_channel::<(u64, Vec<u8>)>(1);
            let writer = s.spawn(move || -> Result<()> {
                for (at, b) in rx {
                    t.send(STATUS_SUCCESS, b.as_ptr(), at, b.len() as u64)?;
                    // The progress bar in Explorer; it does not matter if this fails.
                    unsafe { CfReportProviderProgress(t.key, t.transfer, size as i64, (at + b.len() as u64) as i64) };
                    t.done.store((at + b.len() as u64) as i64, Relaxed);
                }
                Ok(())
            });
            let (mut spans, mut off) = (Vec::new(), 0);
            for c in &chunks {
                let end = off + c.len as u64;
                if end > from && off < to {
                    spans.push((*c, off));
                }
                off = end;
            }
            let (mut rest, mut at) = (Vec::new(), from);
            let mut spans = &spans[..];
            while !spans.is_empty() {
                let base = spans[0].1;
                let n = spans.iter().take_while(|s| s.1 - base < WINDOW).count();
                let (now, later) = spans.split_at(n);
                spans = later;
                let len = now.last().map_or(0, |s| s.1 + s.0.len as u64 - base);
                let mut places: HashMap<Hash, Vec<usize>> = HashMap::new();
                let mut want = Vec::new();
                for (c, o) in now {
                    let p = places.entry(c.hash).or_default();
                    if p.is_empty() {
                        want.push((c.hash, c.len));
                    }
                    p.push((o - base) as usize);
                }
                let buf = Mutex::new(vec![0u8; len as usize]);
                net.download(&want, |h, raw| {
                    let mut b = buf.lock().unwrap();
                    for &p in &places[&h] {
                        b.get_mut(p..p + raw.len()).context("a chunk of a different length")?.copy_from_slice(raw);
                    }
                    Ok(())
                })?;
                let new = buf.into_inner().unwrap();
                rest.extend_from_slice(&new[at.saturating_sub(base).min(len) as usize..]);
                let end = at + rest.len() as u64;
                let ready = if end >= to { to - at } else { rest.len() as u64 / PAGE * PAGE };
                let tail = rest.split_off(ready as usize);
                if ready > 0 && tx.send((at, std::mem::replace(&mut rest, tail))).is_err() {
                    break; // the writing thread will report the write error
                }
                at += ready;
            }
            drop(tx);
            writer.join().unwrap()
        })?;
        self.nets.lock().unwrap().push(net);
        Ok(())
    }

    fn fill_loop(&self) {
        loop {
            let p = {
                let mut g = self.changed.wait_while(self.fill.lock().unwrap(), |f| f.queue.is_empty() && !f.closed).unwrap();
                if g.closed {
                    return;
                }
                let p = g.queue.pop_first().unwrap();
                g.active.insert(p.clone());
                p
            };
            let r = hydrate(&p);
            let mut g = self.fill.lock().unwrap();
            g.active.remove(&p);
            // The file may have disappeared or lost its pin in the meantime; then there is nothing to retry.
            if r.is_err() && std::fs::symlink_metadata(&p).is_ok_and(|m| wish(&m, self.keep.load(Relaxed)) == Some(true)) {
                g.failed.push(p);
            }
            self.changed.notify_all();
        }
    }
}

fn hydrate(p: &Path) -> std::io::Result<()> {
    let f = open(p, FILE_READ_DATA | FILE_READ_ATTRIBUTES)?;
    unsafe { ok(CfHydratePlaceholder(f.as_raw_handle(), 0, -1, CF_HYDRATE_FLAG_NONE, null_mut())) }
}

unsafe extern "system" fn on_fetch(info: *const CF_CALLBACK_INFO, params: *const CF_CALLBACK_PARAMETERS) {
    let (i, f) = (&*info, (*params).Anonymous.FetchData);
    let ctx: *const Inner = i.CallbackContext.cast();
    Arc::increment_strong_count(ctx);
    let inner = Arc::from_raw(ctx);
    let id = std::slice::from_raw_parts(i.FileIdentity.cast::<u8>(), i.FileIdentityLength as usize).to_vec();
    let (size, from) = (i.FileSize as u64, f.RequiredFileOffset as u64);
    let to = (from + f.RequiredLength as u64).max((f.OptionalFileOffset + f.OptionalLength) as u64);
    let t = Transfer { key: i.ConnectionKey, transfer: i.TransferKey, request: i.RequestKey, done: AtomicI64::new(from as i64) };
    std::thread::spawn(move || {
        let Err(e) = inner.deliver(&t, &id, from, to, size) else { return };
        // Nobody is waiting any more: the file was closed or is entirely on the disk. Reporting a failure could
        // then hit somebody who has just opened it again.
        let over = [ERROR_CLOUD_FILE_REQUEST_CANCELED, ERROR_NOT_A_CLOUD_FILE].map(|x| Some(x as i32));
        if !e.downcast_ref::<std::io::Error>().is_some_and(|e| over.contains(&e.raw_os_error())) {
            // A program waiting for a file should get an error right away, not after a minute of silence.
            let at = t.done.load(Relaxed) as u64 / PAGE * PAGE;
            let _ = t.send(STATUS_CLOUD_FILE_NETWORK_UNAVAILABLE, null(), at, to.min(size).saturating_sub(at).max(1));
        }
    });
}

/// Whether a file whose content is not entirely on the disk was changed here.
pub fn changed(p: &Path) -> bool {
    open(p, FILE_READ_ATTRIBUTES).is_ok_and(|f| info(&f).is_some_and(|i| i.modified > 0))
}

/// The name under which Explorer knows this folder: the program, the Windows user and the place.
fn explorer_id(root: &Path) -> Result<windows::core::HSTRING> {
    use windows_sys::Win32::Security::{Authorization::ConvertSidToStringSidW, *};
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
    let sid = unsafe {
        let (mut t, mut n, mut b, mut s) = (null_mut(), 0, [0u64; 32], null_mut());
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut t) == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let good = GetTokenInformation(t, TokenUser, b.as_mut_ptr().cast(), 256, &mut n) != 0;
        CloseHandle(t);
        if !good || ConvertSidToStringSidW((*b.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut s) == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let len = (0..).take_while(|i| *s.add(*i) != 0).count();
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(s, len));
        LocalFree(s.cast());
        text
    };
    let place = chunk_id(root.as_os_str().to_string_lossy().to_lowercase().as_bytes());
    Ok(format!("{PROVIDER}!{sid}!{place}").into())
}

fn chunk_id(b: &[u8]) -> String {
    util::to_hex(&crate::chunk::hash(b)[..8])
}

/// The entry on the left side of Explorer, the status column and the commands in the file menu.
fn register_in_explorer(root: &Path) -> Result<()> {
    use windows::core::HSTRING;
    use windows::Security::Cryptography::CryptographicBuffer;
    use windows::Storage::{Provider::*, StorageFolder};
    let id = explorer_id(root)?;
    let i = StorageProviderSyncRootInfo::new()?;
    i.SetId(&id)?;
    i.SetPath(&StorageFolder::GetFolderFromPathAsync(&HSTRING::from(root.as_os_str()))?.join()?)?;
    let name = root.file_name().map_or(PROVIDER.into(), |n| n.to_string_lossy().into_owned());
    i.SetDisplayNameResource(&name.into())?;
    let exe = std::env::current_exe()?.with_file_name("broc-tray.exe");
    i.SetIconResource(&format!("{},0", exe.display()).into())?;
    i.SetVersion(&crate::VERSION.into())?;
    i.SetHydrationPolicy(StorageProviderHydrationPolicy::Progressive)?;
    i.SetPopulationPolicy(StorageProviderPopulationPolicy::AlwaysFull)?;
    i.SetInSyncPolicy(StorageProviderInSyncPolicy::Default)?;
    i.SetHardlinkPolicy(StorageProviderHardlinkPolicy::None)?;
    i.SetAllowPinning(true)?;
    i.SetShowSiblingsAsGroup(false)?;
    i.SetContext(&CryptographicBuffer::CreateFromByteArray(id.to_string().as_bytes())?)?;
    Ok(StorageProviderSyncRootManager::Register(&i)?)
}

/// Registers the folder with the system as a virtual drive.
pub fn register(root: &Path, explorer: bool) -> Result<()> {
    if explorer {
        return register_in_explorer(root).context("Windows did not accept the folder as a virtual drive");
    }
    let (path, name, version) = (wide(root), wide(Path::new(PROVIDER)), wide(Path::new(crate::VERSION)));
    let id = blake3::hash(root.as_os_str().as_encoded_bytes());
    unsafe {
        let mut r: CF_SYNC_REGISTRATION = zeroed();
        r.StructSize = size_of::<CF_SYNC_REGISTRATION>() as u32;
        (r.ProviderName, r.ProviderVersion) = (name.as_ptr(), version.as_ptr());
        (r.SyncRootIdentity, r.SyncRootIdentityLength) = (id.as_bytes().as_ptr().cast(), 32);
        let p = CF_SYNC_POLICIES {
            StructSize: size_of::<CF_SYNC_POLICIES>() as u32,
            Hydration: CF_HYDRATION_POLICY { Primary: CF_HYDRATION_POLICY_PROGRESSIVE, Modifier: CF_HYDRATION_POLICY_MODIFIER_NONE },
            Population: CF_POPULATION_POLICY { Primary: CF_POPULATION_POLICY_ALWAYS_FULL, Modifier: 0 },
            InSync: CF_INSYNC_POLICY_NONE,
            HardLink: CF_HARDLINK_POLICY_NONE,
            PlaceholderManagement: CF_PLACEHOLDER_MANAGEMENT_POLICY_DEFAULT,
        };
        let flags = CF_REGISTER_FLAG_UPDATE | CF_REGISTER_FLAG_DISABLE_ON_DEMAND_POPULATION_ON_ROOT | CF_REGISTER_FLAG_MARK_IN_SYNC_ON_ROOT;
        let first = CfRegisterSyncRoot(path.as_ptr(), &r, &p, flags & !CF_REGISTER_FLAG_UPDATE);
        ok(first).or_else(|_| ok(CfRegisterSyncRoot(path.as_ptr(), &r, &p, flags))).context("Windows did not accept the folder as a virtual drive")
    }
}

pub fn unregister(root: &Path) -> Result<()> {
    use windows::Storage::Provider::StorageProviderSyncRootManager as Explorer;
    let id = explorer_id(root)?;
    // Asking whether the entry exists is unreliable, so we just try to remove it.
    let entry = Explorer::Unregister(&id);
    let folder = ok(unsafe { CfUnregisterSyncRoot(wide(root).as_ptr()) });
    if entry.is_err() {
        folder?;
    }
    // Windows forgets about its copy of the entry for 32-bit programs, where a dead folder would stay.
    const COPIES: &str = "Software\\Classes\\WOW6432Node\\CLSID";
    let own = |n: &String| registry::text(HKEY_CURRENT_USER, &format!("{COPIES}\\{n}\\Instance\\InitPropertyBag"), "TargetFolderPath").is_some_and(|p| Path::new(&p) == root);
    for n in registry::names(HKEY_CURRENT_USER, COPIES).iter().filter(|n| own(n)) {
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, registry::wide(&format!("{COPIES}\\{n}")).as_ptr()) };
    }
    Ok(())
}

impl Cloud {
    pub fn connect(root: &Path, cfg: Config) -> Result<Cloud> {
        #[link(name = "ntdll")]
        extern "system" {
            fn RtlSetProcessPlaceholderCompatibilityMode(mode: i8) -> i8;
        }
        // Without this Windows hides from us which files are only on the server.
        unsafe { RtlSetProcessPlaceholderCompatibilityMode(2) };
        let db = rusqlite::Connection::open(state_path(root))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS contents(id BLOB PRIMARY KEY, chunks BLOB NOT NULL) WITHOUT ROWID;")?;
        let inner = Arc::new(Inner {
            cfg,
            db: Mutex::new(db),
            nets: Mutex::default(),
            fill: Mutex::default(),
            keep: AtomicBool::new(false),
            changed: Condvar::new(),
        });
        let table = [
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_FETCH_DATA, Callback: Some(on_fetch) },
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_NONE, Callback: None },
        ];
        let mut key = 0;
        // Our own reading of a file that is not here must fail instead of silently downloading it.
        let flags = CF_CONNECT_FLAG_BLOCK_SELF_IMPLICIT_HYDRATION;
        let r = unsafe { CfConnectSyncRoot(wide(root).as_ptr(), table.as_ptr(), Arc::as_ptr(&inner).cast::<c_void>(), flags, &mut key) };
        ok(r).context("the virtual drive could not be started")?;
        for _ in 0..FILLERS {
            let i = inner.clone();
            std::thread::spawn(move || i.fill_loop());
        }
        Ok(Cloud { root: root.into(), key, inner })
    }

    /// The chunks of a file whose content is not on the disk. `None`: somebody changed it before it was downloaded.
    pub fn known_chunks(&self, p: &Path, size: u64) -> Option<Vec<ChunkRef>> {
        let i = info(&open(p, FILE_READ_ATTRIBUTES).ok()?)?;
        let c = self.inner.chunks(&i.identity).ok()?;
        (i.modified == 0 && c.iter().map(|c| c.len as u64).sum::<u64>() == size).then_some(c)
    }

    /// Should a new version of this file go to the disk with its content right away? Yes, when the previous one is
    /// here or the user wants to always have this file or its folder at hand.
    pub fn wants_content(&self, path: &str) -> (bool, Option<bool>) {
        let at = |p: &str| lstat(&join(&self.root, p)).ok().flatten();
        let old = at(path).filter(|m| m.is_file());
        if let Some(p) = old.as_ref().and_then(pin) {
            return (p, Some(p));
        }
        let folder = path.rmatch_indices('/').find_map(|(i, _)| at(&path[..i]).as_ref().and_then(pin));
        let above = folder.or_else(|| lstat(&self.root).ok().flatten().as_ref().and_then(pin));
        let keep = self.inner.keep.load(Relaxed);
        match above {
            Some(true) => (true, Some(true)),
            // Without this mark the scan would decide that the file has to be downloaded like all the rest.
            Some(false) if keep => (false, Some(false)),
            None if keep => (true, None),
            _ => (old.is_some_and(|m| m.len() > 0 && !is_online_only(&m)), None),
        }
    }

    /// Creates files without content in a folder.
    pub fn create(&self, dir: &Path, items: &[(String, &Content)]) -> Result<()> {
        let names: Vec<Vec<u16>> = items.iter().map(|i| wide(Path::new(&i.0))).collect();
        let ids: Vec<Vec<u8>> = items.iter().map(|i| self.inner.identity(&i.1.chunks)).collect::<Result<_>>()?;
        let mut v: Vec<CF_PLACEHOLDER_CREATE_INFO> = items
            .iter()
            .enumerate()
            .map(|(n, (_, c))| {
                let mut p: CF_PLACEHOLDER_CREATE_INFO = unsafe { zeroed() };
                p.RelativeFileName = names[n].as_ptr();
                let time = c.mtime / 100 + 116_444_736_000_000_000;
                let b = &mut p.FsMetadata.BasicInfo;
                (b.CreationTime, b.LastAccessTime, b.LastWriteTime, b.ChangeTime) = (time, time, time, time);
                b.FileAttributes = FILE_ATTRIBUTE_NORMAL;
                p.FsMetadata.FileSize = c.size as i64;
                (p.FileIdentity, p.FileIdentityLength) = (ids[n].as_ptr().cast(), ids[n].len() as u32);
                p.Flags = CF_PLACEHOLDER_CREATE_FLAG_MARK_IN_SYNC;
                p
            })
            .collect();
        // When a shorter description follows a longer one in a single call, Windows damages the second file (error
        // 363), so all descriptions within one call have the same length.
        v.sort_by_key(|p| p.FileIdentityLength);
        for part in v.chunk_by_mut(|a, b| a.FileIdentityLength == b.FileIdentityLength).flat_map(|g| g.chunks_mut(1000)) {
            let mut done = 0;
            let r = unsafe { CfCreatePlaceholders(wide(dir).as_ptr(), part.as_mut_ptr(), part.len() as u32, CF_CREATE_FLAG_NONE, &mut done) };
            ok(r).and_then(|_| part.iter().try_for_each(|p| ok(p.Result))).context("the file could not be created on the virtual drive")?;
        }
        Ok(())
    }

    /// Records in the file which content from the server it corresponds to and marks it as synchronized. Only such
    /// a file may be emptied later, so a change in the meantime has to invalidate it.
    pub fn mark(&self, p: &Path, chunks: &[ChunkRef], size: u64, mtime: Option<i64>) -> Result<()> {
        let f = open(p, WRITE_DAC | FILE_READ_ATTRIBUTES)?;
        let id = self.inner.identity(chunks)?;
        let old = info(&f);
        if old.as_ref().is_some_and(|i| i.in_sync && i.identity == id) {
            return Ok(());
        }
        let (h, mut usn) = (f.as_raw_handle(), 0i64);
        let (idp, idn) = (id.as_ptr().cast(), id.len() as u32);
        unsafe {
            ok(match old {
                Some(_) => CfUpdatePlaceholder(h, null(), idp, idn, null(), 0, CF_UPDATE_FLAG_NONE, &mut usn, null_mut()),
                None => CfConvertToPlaceholder(h, idp, idn, CF_CONVERT_FLAG_NONE, &mut usn, null_mut()),
            })?;
            let m = f.metadata()?;
            if m.len() != size || mtime.is_some_and(|t| t != util::mtime_ns(&m)) {
                bail!("the file changed in the meantime");
            }
            Ok(ok(CfSetInSyncState(h, CF_IN_SYNC_STATE_IN_SYNC, CF_SET_IN_SYNC_FLAG_NONE, &mut usn))?)
        }
    }

    pub fn mark_dir(&self, p: &Path) -> Result<()> {
        let f = open(p, WRITE_DAC | FILE_READ_ATTRIBUTES)?;
        if info(&f).is_none() {
            ok(unsafe { CfConvertToPlaceholder(f.as_raw_handle(), [0u8].as_ptr().cast(), 1, CF_CONVERT_FLAG_MARK_IN_SYNC, null_mut(), null_mut()) })?;
        }
        Ok(())
    }

    pub fn set_pin(&self, p: &Path, want: Option<bool>) -> Result<()> {
        let f = open(p, WRITE_DAC | FILE_READ_ATTRIBUTES)?;
        let state = match want {
            Some(true) => CF_PIN_STATE_PINNED,
            Some(false) => CF_PIN_STATE_UNPINNED,
            None => CF_PIN_STATE_UNSPECIFIED,
        };
        Ok(ok(unsafe { CfSetPinState(f.as_raw_handle(), state, CF_SET_PIN_FLAG_NONE, null_mut()) })?)
    }

    /// Removes the content from the disk. The system refuses if the file has changes that were not uploaded or is
    /// in use.
    pub fn free(&self, p: &Path) -> Result<()> {
        unsafe {
            let mut h = null_mut();
            ok(CfOpenFileWithOplock(wide(p).as_ptr(), CF_OPEN_FILE_FLAG_EXCLUSIVE | CF_OPEN_FILE_FLAG_WRITE_ACCESS, &mut h))?;
            let f = CfGetWin32HandleFromProtectedHandle(h);
            let mut r = ok(CfDehydratePlaceholder(f, 0, -1, CF_DEHYDRATE_FLAG_NONE, null_mut()));
            // The wish is fulfilled, so we take it off while nobody else has access to the file. Otherwise a file
            // opened later would vanish from the disk right after being downloaded. When we keep everything, it
            // stays as an exception.
            if r.is_ok() && !self.inner.keep.load(Relaxed) {
                r = ok(CfSetPinState(f, CF_PIN_STATE_UNSPECIFIED, CF_SET_PIN_FLAG_NONE, null_mut()));
            }
            CfCloseHandle(h);
            Ok(r?)
        }
    }

    /// Downloads content in the background.
    pub fn fill(&self, p: PathBuf) {
        let mut f = self.inner.fill.lock().unwrap();
        if !f.active.contains(&p) && f.queue.insert(p) {
            self.inner.changed.notify_all();
        }
    }

    /// Files that could not be downloaded; returns them and forgets them.
    pub fn take_failed(&self) -> Vec<PathBuf> {
        std::mem::take(&mut self.inner.fill.lock().unwrap().failed)
    }

    /// Whether to keep everything on the disk by default.
    pub fn keep_all(&self, on: bool) {
        self.inner.keep.store(on, Relaxed);
    }

    pub fn counter(&self) -> Box<dyn Fn() -> usize + Send + Sync> {
        let i = Arc::downgrade(&self.inner);
        Box::new(move || i.upgrade().map_or(0, |i| {
            let f = i.fill.lock().unwrap();
            f.queue.len() + f.active.len()
        }))
    }

    /// How many files are waiting to be downloaded or being downloaded now.
    pub fn filling(&self) -> usize {
        let f = self.inner.fill.lock().unwrap();
        f.queue.len() + f.active.len()
    }
}

impl Drop for Cloud {
    fn drop(&mut self) {
        let mut f = self.inner.fill.lock().unwrap();
        f.closed = true;
        self.inner.changed.notify_all();
        drop(f);
        unsafe { CfDisconnectSyncRoot(self.key) };
    }
}
