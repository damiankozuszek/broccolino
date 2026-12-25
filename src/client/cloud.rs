//! Dysk wirtualny na mechanizmie Cloud Files wbudowanym w Windows (tym samym, co w OneDrive).
//! Każdy plik z serwera jest na dysku od razu: nazwa, rozmiar i data są prawdziwe, a treść
//! system pobiera przez nas przy otwarciu. O tym, co ma zostać lokalnie, decyduje użytkownik
//! w menu Eksploratora („Zawsze zachowuj na tym urządzeniu”, „Zwolnij miejsce”).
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

const PAGE: u64 = 4096;
/// Tyle treści pobieramy naraz; kolejna porcja leci, gdy poprzednia trafia na dysk.
const WINDOW: u64 = 16 << 20;
/// Pliki pobierane jednocześnie na życzenie „zawsze na tym urządzeniu”.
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
    // Zwykłe błędy Windows są opakowane w HRESULT; odpakowane mają czytelny opis.
    let code = if (hr as u32) >> 16 == 0x8007 { hr & 0xffff } else { hr };
    Err(std::io::Error::from_raw_os_error(code))
}

/// Treść nie leży (w całości) na tym dysku.
pub fn is_online_only(m: &Metadata) -> bool {
    m.is_file() && m.file_attributes() & FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS != 0
}

/// Życzenie użytkownika: `Some(true)` zawsze lokalnie, `Some(false)` zwolnij miejsce.
fn pin(m: &Metadata) -> Option<bool> {
    match m.file_attributes() {
        a if a & FILE_ATTRIBUTE_PINNED != 0 => Some(true),
        a if a & FILE_ATTRIBUTE_UNPINNED != 0 => Some(false),
        _ => None,
    }
}

/// Czy trzeba pobrać (`true`) albo zwolnić (`false`) treść pliku? `keep`: domyślnie trzymamy wszystko.
pub fn wish(m: &Metadata, keep: bool) -> Option<bool> {
    pin(m).or(keep.then_some(true)).filter(|&want| m.len() > 0 && want == is_online_only(m))
}

/// Opis treści zapisany w samym pliku. Lista bloków dużego pliku się tam nie mieści, więc
/// zastępuje ją skrót, a lista trafia do bazy.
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

/// `None`, gdy to zwykły plik, o którym Windows nie wie nic więcej.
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
    /// Trzymaj na dysku wszystko, czego użytkownik wyraźnie nie zwolnił.
    keep: AtomicBool,
    cfg: Config,
    db: Mutex<rusqlite::Connection>,
    nets: Mutex<Vec<Net>>,
    cancelled: Mutex<HashSet<i64>>,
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

/// Jedno żądanie systemu o treść pliku.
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
    /// Bloki pliku na podstawie opisu, który w nim zapisaliśmy.
    fn chunks(&self, identity: &[u8]) -> Result<Vec<ChunkRef>> {
        match identity.split_first() {
            Some((1, b)) => Ok(postcard::from_bytes(b)?),
            Some((2, id)) => {
                let db = self.db.lock().unwrap();
                let b: Vec<u8> = db.query_row("SELECT chunks FROM contents WHERE id=?", [id], |r| r.get(0)).context("nieznana treść pliku")?;
                Ok(postcard::from_bytes(&b)?)
            }
            _ => bail!("nieznany opis pliku"),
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

    /// Dostarcza systemowi fragment pliku. Bloki przychodzą w dowolnej kolejności, a system
    /// przyjmuje je wyrównane do 4 KB, więc składamy je w porcjach i oddajemy po kolei.
    fn deliver(&self, t: &Transfer, identity: &[u8], from: u64, to: u64, size: u64) -> Result<()> {
        let chunks = self.chunks(identity)?;
        if chunks.iter().map(|c| c.len as u64).sum::<u64>() != size {
            bail!("opis pliku nie pasuje do jego rozmiaru");
        }
        let (from, to) = (from / PAGE * PAGE, to.div_ceil(PAGE).saturating_mul(PAGE).min(size));
        let mut net = self.nets.lock().unwrap().pop().unwrap_or_else(|| Net::new(self.cfg.clone()));
        net.hello(None)?;
        std::thread::scope(|s| {
            let (tx, rx) = sync_channel::<(u64, Vec<u8>)>(1);
            let writer = s.spawn(move || -> Result<()> {
                for (at, b) in rx {
                    t.send(STATUS_SUCCESS, b.as_ptr(), at, b.len() as u64)?;
                    // Pasek postępu w Eksploratorze; bez znaczenia, jeśli się nie uda.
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
                if self.cancelled.lock().unwrap().contains(&t.transfer) {
                    bail!("pobieranie anulowane");
                }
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
                        b.get_mut(p..p + raw.len()).context("blok innej długości")?.copy_from_slice(raw);
                    }
                    Ok(())
                })?;
                let new = buf.into_inner().unwrap();
                rest.extend_from_slice(&new[at.saturating_sub(base).min(len) as usize..]);
                let end = at + rest.len() as u64;
                let ready = if end >= to { to - at } else { rest.len() as u64 / PAGE * PAGE };
                let tail = rest.split_off(ready as usize);
                if ready > 0 && tx.send((at, std::mem::replace(&mut rest, tail))).is_err() {
                    break; // błąd zapisu zwróci wątek piszący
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
            // Plik mógł w międzyczasie zniknąć albo stracić przypięcie; wtedy nie ma czego powtarzać.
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
        inner.cancelled.lock().unwrap().remove(&t.transfer);
        if inner.deliver(&t, &id, from, to, size).is_err() {
            // Program, który czeka na plik, ma dostać błąd od razu, a nie po minucie ciszy.
            let at = t.done.load(Relaxed) as u64 / PAGE * PAGE;
            let _ = t.send(STATUS_CLOUD_FILE_NETWORK_UNAVAILABLE, null(), at, to.min(size).saturating_sub(at).max(1));
        }
    });
}

unsafe extern "system" fn on_cancel(info: *const CF_CALLBACK_INFO, _: *const CF_CALLBACK_PARAMETERS) {
    let inner = &*(*info).CallbackContext.cast::<Inner>();
    inner.cancelled.lock().unwrap().insert((*info).TransferKey);
}

/// Czy plik, którego treści nie ma w całości na dysku, został tu zmieniony.
pub fn changed(p: &Path) -> bool {
    open(p, FILE_READ_ATTRIBUTES).is_ok_and(|f| info(&f).is_some_and(|i| i.modified > 0))
}

/// Nazwa, pod którą Eksplorator zna ten folder: program, użytkownik Windows i miejsce.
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

/// Pozycja po lewej stronie Eksploratora, kolumna stanu i polecenia w menu plików.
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

/// Zgłasza folder systemowi jako dysk wirtualny.
pub fn register(root: &Path, explorer: bool) -> Result<()> {
    if explorer {
        return register_in_explorer(root).context("Windows nie przyjął folderu jako dysku wirtualnego");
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
        ok(first).or_else(|_| ok(CfRegisterSyncRoot(path.as_ptr(), &r, &p, flags))).context("Windows nie przyjął folderu jako dysku wirtualnego")
    }
}

pub fn unregister(root: &Path) -> Result<()> {
    use windows::Storage::Provider::StorageProviderSyncRootManager as Explorer;
    let id = explorer_id(root)?;
    // Pytanie, czy wpis istnieje, bywa zawodne, więc od razu próbujemy go usunąć.
    let entry = Explorer::Unregister(&id);
    let folder = ok(unsafe { CfUnregisterSyncRoot(wide(root).as_ptr()) });
    if entry.is_err() {
        folder?;
    }
    Ok(())
}

impl Cloud {
    pub fn connect(root: &Path, cfg: Config) -> Result<Cloud> {
        #[link(name = "ntdll")]
        extern "system" {
            fn RtlSetProcessPlaceholderCompatibilityMode(mode: i8) -> i8;
        }
        // Bez tego Windows ukrywa przed nami, które pliki są tylko na serwerze.
        unsafe { RtlSetProcessPlaceholderCompatibilityMode(2) };
        let db = rusqlite::Connection::open(state_path(root))?;
        db.execute_batch("CREATE TABLE IF NOT EXISTS contents(id BLOB PRIMARY KEY, chunks BLOB NOT NULL) WITHOUT ROWID;")?;
        let inner = Arc::new(Inner {
            cfg,
            db: Mutex::new(db),
            nets: Mutex::default(),
            cancelled: Mutex::default(),
            fill: Mutex::default(),
            keep: AtomicBool::new(false),
            changed: Condvar::new(),
        });
        let table = [
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_FETCH_DATA, Callback: Some(on_fetch) },
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_CANCEL_FETCH_DATA, Callback: Some(on_cancel) },
            CF_CALLBACK_REGISTRATION { Type: CF_CALLBACK_TYPE_NONE, Callback: None },
        ];
        let mut key = 0;
        // Nasze własne czytanie pliku, którego tu nie ma, ma się nie udać, zamiast po cichu go pobrać.
        let flags = CF_CONNECT_FLAG_BLOCK_SELF_IMPLICIT_HYDRATION;
        let r = unsafe { CfConnectSyncRoot(wide(root).as_ptr(), table.as_ptr(), Arc::as_ptr(&inner).cast::<c_void>(), flags, &mut key) };
        ok(r).context("nie można uruchomić dysku wirtualnego")?;
        for _ in 0..FILLERS {
            let i = inner.clone();
            std::thread::spawn(move || i.fill_loop());
        }
        Ok(Cloud { root: root.into(), key, inner })
    }

    /// Bloki pliku, którego treści nie ma na dysku. `None`: ktoś zmienił go, zanim się pobrał.
    pub fn known_chunks(&self, p: &Path, size: u64) -> Option<Vec<ChunkRef>> {
        let i = info(&open(p, FILE_READ_ATTRIBUTES).ok()?)?;
        let c = self.inner.chunks(&i.identity).ok()?;
        (i.modified == 0 && c.iter().map(|c| c.len as u64).sum::<u64>() == size).then_some(c)
    }

    /// Czy nowa wersja tego pliku ma od razu trafić na dysk z treścią? Tak, gdy poprzednia tu
    /// jest albo użytkownik chce mieć ten plik lub jego folder zawsze pod ręką.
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
            // Bez tego oznaczenia skanowanie uznałoby, że plik trzeba pobrać jak całą resztę.
            Some(false) if keep => (false, Some(false)),
            None if keep => (true, None),
            _ => (old.is_some_and(|m| m.len() > 0 && !is_online_only(&m)), None),
        }
    }

    /// Tworzy w folderze pliki bez treści.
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
        // Gdy w jednym wywołaniu po dłuższym opisie następuje krótszy, Windows uszkadza ten drugi
        // plik (błąd 363), więc w każdym wywołaniu wszystkie opisy mają równą długość.
        v.sort_by_key(|p| p.FileIdentityLength);
        for part in v.chunk_by_mut(|a, b| a.FileIdentityLength == b.FileIdentityLength).flat_map(|g| g.chunks_mut(1000)) {
            let mut done = 0;
            let r = unsafe { CfCreatePlaceholders(wide(dir).as_ptr(), part.as_mut_ptr(), part.len() as u32, CF_CREATE_FLAG_NONE, &mut done) };
            ok(r).and_then(|_| part.iter().try_for_each(|p| ok(p.Result))).context("nie można utworzyć pliku na dysku wirtualnym")?;
        }
        Ok(())
    }

    /// Zapamiętuje w pliku, jaka treść z serwera mu odpowiada, i oznacza go jako zsynchronizowany.
    /// Tylko taki plik wolno później opróżnić, więc zmiana w trakcie musi to unieważnić.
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
                bail!("plik zmienił się w trakcie");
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

    /// Usuwa treść z dysku. System odmówi, jeśli plik ma niewysłane zmiany albo jest używany.
    pub fn free(&self, p: &Path) -> Result<()> {
        unsafe {
            let mut h = null_mut();
            ok(CfOpenFileWithOplock(wide(p).as_ptr(), CF_OPEN_FILE_FLAG_EXCLUSIVE | CF_OPEN_FILE_FLAG_WRITE_ACCESS, &mut h))?;
            let f = CfGetWin32HandleFromProtectedHandle(h);
            let mut r = ok(CfDehydratePlaceholder(f, 0, -1, CF_DEHYDRATE_FLAG_NONE, null_mut()));
            // Życzenie spełnione, więc zdejmujemy je, póki nikt inny nie ma dostępu do pliku. Inaczej
            // otwarty później znikałby z dysku zaraz po pobraniu. Gdy trzymamy wszystko, zostaje jako wyjątek.
            if r.is_ok() && !self.inner.keep.load(Relaxed) {
                r = ok(CfSetPinState(f, CF_PIN_STATE_UNSPECIFIED, CF_SET_PIN_FLAG_NONE, null_mut()));
            }
            CfCloseHandle(h);
            Ok(r?)
        }
    }

    /// Pobiera treść w tle.
    pub fn fill(&self, p: PathBuf) {
        let mut f = self.inner.fill.lock().unwrap();
        if !f.active.contains(&p) && f.queue.insert(p) {
            self.inner.changed.notify_all();
        }
    }

    /// Pliki, których nie udało się pobrać; oddaje je i zapomina.
    pub fn take_failed(&self) -> Vec<PathBuf> {
        std::mem::take(&mut self.inner.fill.lock().unwrap().failed)
    }

    /// Czy domyślnie trzymać na dysku wszystko?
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

    /// Ile plików czeka na pobranie albo właśnie się pobiera.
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
