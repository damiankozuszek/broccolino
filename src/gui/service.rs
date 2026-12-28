//! What the program does in the background: it synchronizes the folders, knows their state and gives the rows of the
//! menu of its icon.
use super::setup::Linked;
use super::*;
use crate::client::autostart::{save, Order, VERBS};
use crate::client::remote::{Account, Remote};
use crate::client::update::News;
use crate::client::{connection, is_virtual, open, settings, Client};
use crate::i18n::{self, fill, tr, Lang};
use crate::proto::META_DIR;
use crate::util::size;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

const LOG_LIMIT: u64 = 1 << 20;
/// A file manager starts the program separately for every selected file; we wait this long for the rest.
const GATHER: Duration = Duration::from_millis(400);

#[derive(Clone, PartialEq)]
enum State {
    Starting,
    Fine(usize),
    /// An error in English, translated when shown.
    Trouble(String),
}

struct Folder {
    root: PathBuf,
    state: Mutex<State>,
    /// How many files are being downloaded to stay on the disk.
    filling: Mutex<Box<dyn Fn() -> usize + Send + Sync>>,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mood {
    Fine,
    Busy,
    Bad,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Command {
    Page(What),
    Panel,
    /// The number of a folder.
    Open(usize),
    Setup(usize),
    Update,
    Quit,
}

pub enum Row {
    Account(Account),
    /// The state of the synchronization; a long one takes several lines.
    Status(Mood, String),
    Item(Command, String),
    Line,
}

static FOLDERS: Mutex<Vec<&'static Folder>> = Mutex::new(Vec::new());
/// The account of the first folder and when it was asked for.
static ACCOUNT: Mutex<(Option<Account>, Option<Instant>)> = Mutex::new((None, None));
/// Files chosen in a file manager, waiting for the rest of the selection.
static ASKED: Mutex<Vec<(usize, PathBuf)>> = Mutex::new(Vec::new());
static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());

fn all() -> Vec<&'static Folder> {
    FOLDERS.lock().unwrap().clone()
}

/// Starts synchronizing the folder.
pub fn add_folder(root: PathBuf) {
    let f: &'static Folder = Box::leak(Box::new(Folder { root, state: Mutex::new(State::Starting), filling: Mutex::new(Box::new(|| 0)) }));
    let first = {
        let mut all = FOLDERS.lock().unwrap();
        all.push(f);
        all.len() == 1
    };
    if first {
        look::recall(&f.root);
    }
    std::thread::spawn(|| f.run());
}

/// Puts a newly connected folder on the list of those started with the system and starts synchronizing it.
pub(super) fn connected(folder: PathBuf) -> Result<()> {
    let saved = settings::folders().and_then(|mut list| {
        list.push(folder.clone());
        save(&list, &std::env::current_exe()?)
    });
    add_folder(folder);
    note(tr("Connected. The files from the server are appearing in the folder."));
    saved
}

pub(super) fn question_before_leaving(root: &Path) -> String {
    let rest = if is_virtual(root) {
        tr("Those downloaded to this computer will stay in the folder as ordinary files; the others will disappear from it until you connect again.")
    } else {
        tr("The files in the folder will stay too, but they will no longer synchronize.")
    };
    format!("{}\n\n{} {rest}", fill("Disconnect {}?", &[&root.display().to_string()]), tr("The files on the server will not change."))
}

/// Disconnects a folder. Another process has to do it, because this one still holds the folder.
pub(super) fn leave(root: &Path) -> Result<()> {
    std::process::Command::new(std::env::current_exe()?).arg("--leave").arg(root).spawn()?;
    send(Event::Quit);
    Ok(())
}

/// Removes the folder from the list and turns it into an ordinary one.
pub fn forget(root: &Path) -> Result<()> {
    crate::client::leave(root)?;
    let mut list = settings::folders()?;
    list.retain(|f| f != root);
    save(&list, &std::env::current_exe()?)
}

pub(super) fn set_language(l: Option<Lang>) -> Result<()> {
    settings::set_language(l)?;
    send(Event::Tray);
    // The menus of the file manager are in this language too.
    crate::client::explorer::register(&settings::folders()?, &std::env::current_exe()?)
}

/// A short message in the corner of the screen.
pub(super) fn note(text: String) {
    #[cfg(windows)]
    NOTES.lock().unwrap().push(text);
    #[cfg(not(windows))]
    open::notify(&text);
    send(Event::Tray);
}

/// The menu has to show a new version, or to stop showing it.
pub(super) fn updates() {
    send(Event::Tray);
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn next_note() -> Option<String> {
    NOTES.lock().unwrap().pop()
}

/// The folder whose server decides about the look and the version of the program.
pub(super) fn first() -> Option<PathBuf> {
    all().first().map(|f| f.root.clone())
}

/// Asks the server about the account, at most every half a minute. The menu shows what is already known.
pub(super) fn ask_account(now: bool) {
    let Some(f) = all().first().copied() else { return };
    {
        let mut a = ACCOUNT.lock().unwrap();
        if !now && a.1.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
            return;
        }
        a.1 = Some(Instant::now());
    }
    std::thread::spawn(|| {
        let Ok(mut r) = Remote::open(&f.root) else { return };
        if let Ok(a) = r.account() {
            let avatar = a.avatar.clone();
            ACCOUNT.lock().unwrap().0 = Some(a);
            send(Event::Tray);
            look::ask(&mut r, &avatar);
        }
    });
}

pub fn log_path(root: &Path) -> PathBuf {
    root.join(META_DIR).join("log.txt")
}

fn log(root: &Path, text: &str) {
    let p = log_path(root);
    if p.metadata().is_ok_and(|m| m.len() > LOG_LIMIT) {
        let _ = std::fs::rename(&p, p.with_file_name("log-previous.txt"));
    }
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{}  {}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"), tr(text));
    }
}

impl Folder {
    fn left(&self) -> usize {
        (self.filling.lock().unwrap())()
    }

    fn set(&self, s: State) {
        let mut old = self.state.lock().unwrap();
        if *old == s {
            return;
        }
        match &s {
            State::Trouble(e) => log(&self.root, e),
            State::Fine(_) if !matches!(*old, State::Fine(_)) => log(&self.root, "synchronization works"),
            _ => {}
        }
        let online = matches!(s, State::Fine(_)) && !matches!(*old, State::Fine(_));
        *old = s;
        drop(old);
        if online {
            ask_account(true);
        }
        send(Event::Tray);
    }

    fn run(&self) {
        loop {
            let mut before: Vec<String> = Vec::new();
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let mut c = Client::open(&self.root)?;
                *self.filling.lock().unwrap() = c.filling_counter();
                c.watch(|r, pending| {
                    match r {
                        Ok(s) => {
                            if let Some(t) = s.summary() {
                                log(&self.root, &t);
                            }
                            if s.conflicts > 0 {
                                note(fill("Conflict in {}: both versions of the file were kept.", &[&self.root.display().to_string()]));
                            }
                            if pending != before {
                                pending.iter().for_each(|p| log(&self.root, &fill("waiting: {}", &[p])));
                                before = pending.iter().map(|p| p.to_string()).collect();
                            }
                            self.set(match s.over_quota {
                                0 if s.read_only > 0 => State::Trouble(format!("the folder was shared as read-only; changes that stay on this computer: {}", s.read_only)),
                                0 => State::Fine(pending.len()),
                                n => State::Trouble(format!("the account is out of space; files not uploaded: {n}")),
                            });
                        }
                        Err(e) => self.set(State::Trouble(format!("{e:#}"))),
                    }
                    true
                })
            }));
            self.set(State::Trouble(match r {
                Ok(Ok(())) => "synchronization was interrupted".into(),
                Ok(Err(e)) => format!("{e:#}"),
                Err(_) => "internal error; synchronization will be resumed".into(),
            }));
            std::thread::sleep(Duration::from_secs(30));
        }
    }

    fn status(&self) -> (Mood, String) {
        let left = self.left();
        match &*self.state.lock().unwrap() {
            State::Starting => (Mood::Busy, tr("Checking for changes…")),
            State::Fine(_) if left > 0 => (Mood::Busy, fill("Files to download: {}", &[&left.to_string()])),
            State::Fine(0) => (Mood::Fine, tr("Everything is up to date")),
            State::Fine(n) => (Mood::Busy, fill("Files waiting: {}", &[&n.to_string()])),
            State::Trouble(e) => (Mood::Bad, theme::sentence(&tr(e)).chars().take(200).collect()),
        }
    }
}

/// How many files are still being downloaded to stay.
#[cfg_attr(not(windows), allow(dead_code))]
pub(super) fn left() -> usize {
    all().iter().map(|f| f.left()).sum()
}

/// The dot on the icon and its description.
pub(super) fn summary() -> (Option<[u8; 3]>, String) {
    let list: Vec<(Mood, String)> = all().iter().map(|f| f.status()).collect();
    let worst = list.iter().max_by_key(|s| s.0 as u8);
    let starting = all().iter().any(|f| *f.state.lock().unwrap() == State::Starting);
    let (dot, text) = match worst {
        None => (Some([255, 179, 0]), tr("not connected, click here")),
        Some((Mood::Bad, _)) => (Some([255, 123, 107]), tr("a problem with synchronization, click here")),
        Some((_, t)) => (starting.then_some([255, 179, 0]), t.clone()),
    };
    (dot, format!("{}: {text}", look::name()))
}

pub(super) fn used(a: &Account) -> String {
    match a.limit {
        Some(l) => fill("Used: {} of {}", &[&size(a.used), &size(l)]),
        None => fill("Used: {}", &[&size(a.used)]),
    }
}

/// The menu, the same in every system.
pub(super) fn rows() -> Vec<Row> {
    let list = all();
    let mut rows = Vec::new();
    if let Some(a) = ACCOUNT.lock().unwrap().0.clone().filter(|_| !list.is_empty()) {
        rows.push(Row::Account(a));
    }
    let many = list.len() > 1;
    for f in &list {
        let (mood, t) = f.status();
        rows.push(Row::Status(mood, if many { format!("{}: {t}", f.root.display()) } else { t }));
    }
    if list.is_empty() {
        rows.push(Row::Status(Mood::Busy, tr("This computer is not connected with a server")));
        rows.push(Row::Line);
        rows.push(Row::Item(Command::Setup(0), tr("Configuration")));
    } else {
        rows.push(Row::Line);
        for (w, label) in [(What::Recent, "Recent changes"), (What::Shares, "Shares"), (What::Trash, "Trash")] {
            rows.push(Row::Item(Command::Page(w), tr(label)));
        }
        rows.push(Row::Line);
        rows.push(Row::Item(Command::Panel, tr("Open in the browser")));
        for (make, label) in [(Command::Open as fn(usize) -> Command, tr("Open the local folder")), (Command::Setup, tr("Configuration"))] {
            for (i, f) in list.iter().enumerate() {
                rows.push(Row::Item(make(i), if many { format!("{label}: {}", f.root.display()) } else { label.clone() }));
            }
        }
    }
    rows.push(Row::Line);
    if let Some(n) = update::offered() {
        rows.push(Row::Item(Command::Update, match n {
            News::Program(r) => fill("Update to version {}", &[&r.version]),
            News::Server(v) => fill("New version of the server: {}", &[&v]),
        }));
    }
    rows.push(Row::Item(Command::Quit, tr("Quit")));
    ask_account(false);
    rows
}

/// Connecting to the server may take a while, so the menu does not wait for it.
fn in_background(f: impl FnOnce() -> Result<()> + Send + 'static) {
    std::thread::spawn(|| {
        if let Err(e) = f() {
            let t = fill("This could not be opened: {}", &[&i18n::error(&e)]);
            show(|| Notice(t));
        }
    });
}

pub(super) fn command(c: Command) {
    let folder = |i: usize| all().get(i).map(|f| f.root.clone());
    match c {
        Command::Page(w) => {
            if let Some(r) = folder(0) {
                show(move || Page::new(w, r));
            }
        }
        Command::Panel => {
            if let Some(r) = folder(0) {
                in_background(move || open::page(&Remote::open(&r)?.window()?.web));
            }
        }
        Command::Open(i) => {
            if let Some(r) = folder(i) {
                in_background(move || open::path(&r));
            }
        }
        Command::Setup(i) => setup(folder(i)),
        Command::Update => show(Update::new),
        Command::Quit => send(Event::Quit),
    }
}

/// The configuration window of a connected folder, or for making a connection.
pub fn setup(root: Option<PathBuf>) {
    show(move || {
        Setup::new(root.map(|r| {
            let (server, device) = connection(&r).unwrap_or_default();
            let email = ACCOUNT.lock().unwrap().0.as_ref().map(|a| a.email.clone());
            Linked { root: r, server, device, email: email.unwrap_or_else(|| settings::last_login().1) }
        }))
    });
}

/// The windows for a command from a file manager.
pub fn window_for(verb: usize, files: Vec<PathBuf>) {
    match VERBS[verb] {
        "share" => show(|| Share::new(files)),
        verb => files.into_iter().for_each(|f| match verb {
            "versions" => show(|| Versions::new(f)),
            "changes" => show(|| Page::new(What::Recent, f)),
            "shares" => show(|| Page::new(What::Shares, f)),
            _ => show(|| Page::new(What::Trash, f)),
        }),
    }
}

/// Passes an order from another process to the windows. Without windows only stopping makes sense.
pub fn pass_on(o: Order) {
    if LOOP.get().is_some() {
        send(Event::Order(o));
    } else if o == Order::Stop {
        std::process::exit(0);
    }
}

/// Carries out an order from another process.
pub(super) fn obey(o: Order) {
    match o {
        Order::Stop => send(Event::Quit),
        Order::Open => match all().first() {
            #[cfg(windows)]
            Some(f) => {
                let r = f.root.clone();
                in_background(move || open::path(&r));
            }
            // The icon may be hidden, or the desktop may have no place for it at all.
            #[cfg(not(windows))]
            Some(_) => show(super::tray::Panel::default),
            None => setup(None),
        },
        Order::Window(verb, file) => {
            let mut a = ASKED.lock().unwrap();
            a.push((verb, file));
            if a.len() == 1 {
                std::thread::spawn(|| {
                    // Every next file postpones the opening a little.
                    let mut n = 0;
                    while ASKED.lock().unwrap().len() > n {
                        n = ASKED.lock().unwrap().len();
                        std::thread::sleep(GATHER);
                    }
                    let asked = std::mem::take(&mut *ASKED.lock().unwrap());
                    for (i, verb) in VERBS.iter().enumerate() {
                        let files: Vec<PathBuf> = asked.iter().filter(|a| a.0 == i).map(|a| a.1.clone()).collect();
                        // Versions are of one file, so each gets a window of its own.
                        let each = if *verb == "share" { files.len().max(1) } else { 1 };
                        files.chunks(each).take(5).for_each(|part| window_for(i, part.to_vec()));
                    }
                });
            }
        }
    }
}

/// Says how the update went.
pub fn updated(version: &str, done: bool) {
    if done {
        note(fill("Broccolino has been updated to version {}.", &[version]));
    } else {
        let t = fill("Version {} could not be installed, so the previous one goes on working. Try again, or download the installer from the page {}", &[version, crate::client::update::PAGE]);
        show(|| Notice(t));
    }
}

/// Writes the menus of the file manager anew: after an update of the program they could point to the old place.
pub fn refresh_menus(folders: Vec<PathBuf>) {
    std::thread::spawn(move || crate::client::explorer::register(&folders, &std::env::current_exe()?));
}

/// The icon as RGBA; a dot in the corner means trouble or a check in progress.
pub fn picture(size: usize, dot: Option<[u8; 3]>) -> Vec<u8> {
    const SUB: usize = 4;
    let mut out = look::icon(size).bgra(size);
    out.chunks_mut(4).for_each(|p| p.swap(0, 2));
    let Some(dot) = dot else { return out };
    for (i, p) in out.chunks_mut(4).enumerate() {
        let (mut inner, mut outer) = (0, 0);
        for s in 0..SUB * SUB {
            let at = |p: usize, s: usize| (p as f32 + (s as f32 + 0.5) / SUB as f32) * 32.0 / size as f32;
            let d = (at(i % size, s % SUB) - 24.5).hypot(at(i / size, s / SUB) - 24.5);
            inner += (d <= 7.0) as usize;
            outer += (d <= 9.0) as usize;
        }
        // Under the dot and right next to it the drawing gives way, so that they do not blend.
        let (a, n) = (p[3] as usize * (SUB * SUB - outer) / (SUB * SUB), SUB * SUB);
        let alpha = a + 255 * inner / n;
        for k in 0..3 {
            let c = p[k] as usize * a + dot[k] as usize * (255 * inner / n);
            p[k] = c.checked_div(alpha).unwrap_or(0) as u8;
        }
        p[3] = alpha.min(255) as u8;
    }
    out
}

#[cfg(test)]
mod tests {
    /// After changing the drawing: cargo test --lib write_icons -- --ignored
    #[test]
    #[ignore = "writes the icons in installer"]
    fn write_icons() {
        let sizes = [16usize, 20, 24, 32, 40, 48, 64, 128, 256];
        let (mut head, mut body) = (vec![0u8, 0, 1, 0, sizes.len() as u8, 0], Vec::new());
        for s in sizes {
            let b = crate::broccoli::icon_resource(s, &super::picture(s, None));
            head.extend([s as u8, s as u8, 0, 0, 1, 0, 32, 0]);
            head.extend((b.len() as u32).to_le_bytes());
            head.extend(((6 + 16 * sizes.len() + body.len()) as u32).to_le_bytes());
            body.extend(b);
        }
        std::fs::write("installer/broccolino.ico", [head, body].concat()).unwrap();
        for s in [16u32, 32, 48, 64, 128, 256, 512, 1024] {
            let mut e = png::Encoder::new(std::fs::File::create(format!("installer/icons/{s}.png")).unwrap(), s, s);
            e.set_color(png::ColorType::Rgba);
            e.set_compression(png::Compression::High);
            e.write_header().unwrap().write_image_data(&super::picture(s as usize, None)).unwrap();
        }
    }

    #[test]
    fn picture_has_shape_and_dot() {
        let _look = crate::gui::tests::LANGUAGE.lock().unwrap_or_else(|e| e.into_inner());
        let at = |p: &[u8], x: usize, y: usize| <[u8; 4]>::try_from(&p[(y * 32 + x) * 4..][..4]).unwrap();
        let p = super::picture(32, None);
        // A transparent corner, the shadow of the crown and the light part at the top.
        assert_eq!((p.len(), at(&p, 0, 0)[3], at(&p, 25, 18), at(&p, 15, 1)), (4096, 0, [35, 122, 59, 255], [169, 240, 164, 255]));
        let p = super::picture(32, Some([1, 2, 3]));
        assert_eq!((at(&p, 24, 24), at(&p, 15, 1)), ([1, 2, 3, 255], [169, 240, 164, 255]));
    }
}
