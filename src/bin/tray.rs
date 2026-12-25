//! Program działający w tle z ikoną przy zegarze (Windows). Bez połączonego folderu pokazuje
//! okno połączenia; foldery można też ustawiać poleceniem `broc autostart`.
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(not(windows))]
fn main() {
    eprintln!("broc-tray działa tylko w Windows; na Linuksie użyj usługi systemd z README");
    std::process::exit(1);
}

#[cfg(windows)]
fn main() {
    tray::main();
}

#[cfg(windows)]
mod tray {
    use broccolino::client::autostart::{folders, last_login, remember, save, stop, wide, window, WINDOW};
    use broccolino::client::{browser, connection, explorer, is_virtual, leave_virtual, setup, Client};
    use broccolino::client::remote::{Account, Remote};
    use broccolino::client::traymenu::{self, Mood, Row};
    use broccolino::proto::META_DIR;
    use std::io::Write;
    use std::mem::{size_of, zeroed};
    use std::path::{Path, PathBuf};
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering::Relaxed};
    use std::sync::Mutex;
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::*;
    use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT};
    use windows_sys::Win32::UI::Shell::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    const ON_ICON: u32 = WM_APP + 1;
    const REFRESH: u32 = WM_APP + 2;
    /// Ktoś uruchomił program drugi raz, np. z menu Start.
    const OPEN: u32 = WM_APP + 3;
    const ADDED: u32 = WM_APP + 4;
    /// Eksplorator uruchamia program osobno dla każdego zaznaczonego pliku; tyle ms czekamy na resztę.
    const GATHER: u32 = 400;
    const GATHER_TIMER: usize = 2;
    const LOG_LIMIT: u64 = 1 << 20;
    const QUIT: usize = 1;
    const BROWSER: usize = 2;
    const PAGES: usize = 10;
    const FOLDER: usize = 1_000;
    const CONFIG: usize = 2_000;
    /// Okna z panelu: nazwa w menu, nazwa w adresie.
    const WINDOWS: [(&str, &str); 3] = [("Ostatnie zmiany", "zmiany"), ("Udostępnienia", "udostepnione"), ("Kosz", "kosz")];
    /// Polecenia z menu Eksploratora.
    const VERBS: [&str; 2] = ["udostepnij", "wersje"];

    #[derive(Clone, PartialEq)]
    enum State {
        Starting,
        Fine(usize),
        Trouble(String),
    }

    struct Folder {
        root: PathBuf,
        state: Mutex<State>,
        /// Ile plików pobiera się w tle, żeby zostać na dysku.
        filling: Mutex<Box<dyn Fn() -> usize + Send + Sync>>,
    }

    impl Folder {
        fn left(&self) -> usize {
            (self.filling.lock().unwrap())()
        }
    }

    static FOLDERS: Mutex<Vec<&'static Folder>> = Mutex::new(Vec::new());
    /// Konto z pierwszego folderu i kiedy o nie zapytano.
    static ACCOUNT: Mutex<(Option<Account>, Option<Instant>)> = Mutex::new((None, None));
    /// Pliki wskazane w Eksploratorze, czekające na resztę zaznaczenia.
    static ASKED: Mutex<Vec<(usize, PathBuf)>> = Mutex::new(Vec::new());
    static NOTES: Mutex<Vec<String>> = Mutex::new(Vec::new());
    static HWND_: AtomicIsize = AtomicIsize::new(0);
    static TASKBAR: AtomicU32 = AtomicU32::new(0);

    fn all() -> Vec<&'static Folder> {
        FOLDERS.lock().unwrap().clone()
    }

    fn add_folder(root: PathBuf) {
        let f: &'static Folder = Box::leak(Box::new(Folder { root, state: Mutex::new(State::Starting), filling: Mutex::new(Box::new(|| 0)) }));
        FOLDERS.lock().unwrap().push(f);
        std::thread::spawn(|| f.run());
    }

    fn message(text: &str, style: u32) -> i32 {
        unsafe { MessageBoxW(null_mut(), wide(text).as_ptr(), wide("Broccolino").as_ptr(), style | MB_SETFOREGROUND) }
    }

    fn config_window(root: Option<&Path>) {
        let linked = root.map(|r| {
            let (server, device) = connection(r).unwrap_or_default();
            let email = ACCOUNT.lock().unwrap().0.as_ref().map(|a| a.email.clone());
            setup::Linked { root: r.into(), server, device, email: email.unwrap_or_else(|| last_login().1) }
        });
        setup::show(linked, setup::Hooks { connected, leave, open, log: |r| open(&log_path(r)) });
    }

    /// Zapisuje nowy folder na liście uruchamianych z Windows i zaczyna go synchronizować.
    fn connected(folder: PathBuf) {
        let r = (|| {
            let mut list = folders()?;
            list.push(folder.clone());
            save(&list, &std::env::current_exe()?)
        })();
        if let Err(e) = r {
            message(&format!("Folder działa, ale nie uruchomi się razem z Windows: {e:#}"), MB_ICONWARNING);
        }
        add_folder(folder);
        unsafe { PostMessageW(HWND_.load(Relaxed) as HWND, ADDED, 0, 0) };
    }

    /// Pyta serwer o konto, najwyżej raz na pół minuty. Menu pokazuje to, co już wiadomo.
    fn ask_account(now: bool) {
        let Some(f) = all().first().copied() else { return };
        {
            let mut a = ACCOUNT.lock().unwrap();
            if !now && a.1.is_some_and(|t| t.elapsed() < Duration::from_secs(30)) {
                return;
            }
            a.1 = Some(Instant::now());
        }
        std::thread::spawn(|| {
            if let Ok(a) = Remote::open(&f.root).and_then(|mut r| r.account()) {
                ACCOUNT.lock().unwrap().0 = Some(a);
            }
        });
    }

    /// Otwiera okno panelu: stronę albo rzecz dotyczącą plików.
    fn panel(what: &str, files: &[PathBuf]) -> anyhow::Result<()> {
        let first = files.first().cloned().or_else(|| all().first().map(|f| f.root.clone()));
        let first = first.ok_or_else(|| anyhow::anyhow!("ten komputer nie jest połączony z serwerem"))?;
        let mut r = Remote::open(&first)?;
        let mut paths = Vec::new();
        for f in files {
            let (root, path) = Remote::place(f)?;
            if root == r.root && !path.is_empty() {
                paths.push(path);
            }
        }
        anyhow::ensure!(files.is_empty() || !paths.is_empty(), "wybierz plik albo folder ze środka połączonego folderu");
        let w = r.window()?;
        let size = if files.is_empty() { "940,760" } else { "600,760" };
        browser::app_window(&w.url(what, &paths, true), size).unwrap_or_else(|| browser::open(&w.url(what, &paths, false)))
    }

    /// Łączenie się z serwerem może potrwać, więc menu i okna na nie nie czekają.
    fn in_background(f: impl FnOnce() -> anyhow::Result<()> + Send + 'static) {
        std::thread::spawn(|| {
            if let Err(e) = f() {
                message(&format!("Nie udało się tego otworzyć: {e:#}"), MB_ICONWARNING);
            }
        });
    }

    /// Przekazuje działającemu programowi polecenie z menu Eksploratora.
    fn pass_on(to: HWND, verb: usize, file: &Path) {
        let text = wide(&file.to_string_lossy());
        let d = COPYDATASTRUCT { dwData: verb, cbData: text.len() as u32 * 2, lpData: text.as_ptr() as *mut _ };
        unsafe {
            AllowSetForegroundWindow(ASFW_ANY); // okno otworzy kto inny, a ma być na wierzchu
            SendMessageW(to, WM_COPYDATA, 0, &d as *const _ as LPARAM);
        }
    }

    /// Osobny proces, bo ShellExecute potrafi czekać na odpowiedź dysku, który sami obsługujemy.
    fn open(p: &Path) {
        let _ = std::process::Command::new("explorer.exe").arg(p).spawn();
    }

    /// Odłącza dysk. Musi to zrobić osobne uruchomienie, bo to jeszcze trzyma folder.
    fn leave(root: &Path) {
        let rest = if is_virtual(root) {
            "Te, które są pobrane na ten komputer, zostaną w folderze jako zwykłe pliki, a pozostałe znikną z niego do ponownego połączenia."
        } else {
            "Pliki w folderze też zostaną, ale przestaną się synchronizować."
        };
        let q = format!("Odłączyć {}?\n\nPliki na serwerze zostaną bez zmian. {rest}", root.display());
        if message(&q, MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) != IDYES {
            return;
        }
        let r = std::env::current_exe().and_then(|e| std::process::Command::new(e).arg("--leave").arg(root).spawn());
        match r {
            Ok(_) => unsafe {
                PostMessageW(HWND_.load(Relaxed) as HWND, WM_CLOSE, 0, 0);
            },
            Err(e) => drop(message(&format!("Nie udało się odłączyć folderu: {e}"), MB_ICONERROR)),
        }
    }

    /// Usuwa folder z listy, a dysk wirtualny zamienia w zwykły folder.
    fn forget(root: &Path) -> anyhow::Result<()> {
        if is_virtual(root) {
            leave_virtual(root)?;
        }
        let mut list = folders()?;
        list.retain(|f| f != root);
        save(&list, &std::env::current_exe()?)
    }

    fn log_path(root: &Path) -> PathBuf {
        root.join(META_DIR).join("dziennik.txt")
    }

    fn log(root: &Path, text: &str) {
        let p = log_path(root);
        if p.metadata().is_ok_and(|m| m.len() > LOG_LIMIT) {
            let _ = std::fs::rename(&p, p.with_file_name("dziennik-poprzedni.txt"));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(p) {
            let _ = writeln!(f, "{}  {text}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
        }
    }

    impl Folder {
        fn set(&self, s: State) {
            let mut old = self.state.lock().unwrap();
            if *old == s {
                return;
            }
            match &s {
                State::Trouble(e) => log(&self.root, e),
                State::Fine(_) if !matches!(*old, State::Fine(_)) => log(&self.root, "synchronizacja działa"),
                _ => {}
            }
            let online = matches!(s, State::Fine(_)) && !matches!(*old, State::Fine(_));
            *old = s;
            drop(old);
            if online {
                ask_account(true);
            }
            refresh();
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
                                    NOTES.lock().unwrap().push(format!("Konflikt w {}: obie wersje pliku zostały zachowane.", self.root.display()));
                                    refresh();
                                }
                                if pending != before {
                                    pending.iter().for_each(|p| log(&self.root, &format!("oczekuje: {p}")));
                                    before = pending.iter().map(|p| p.to_string()).collect();
                                }
                                self.set(match s.over_quota {
                                    0 if s.read_only > 0 => State::Trouble(format!("folder udostępniony tylko do odczytu; zmiany zostają na tym komputerze: {}", s.read_only)),
                                    0 => State::Fine(pending.len()),
                                    n => State::Trouble(format!("na koncie brakuje miejsca; niewysłanych plików: {n}")),
                                });
                            }
                            Err(e) => self.set(State::Trouble(format!("{e:#}"))),
                        }
                        true
                    })
                }));
                self.set(State::Trouble(match r {
                    Ok(Ok(())) => "synchronizacja została przerwana".into(),
                    Ok(Err(e)) => format!("{e:#}"),
                    Err(_) => "błąd wewnętrzny; synchronizacja zostanie wznowiona".into(),
                }));
                std::thread::sleep(Duration::from_secs(30));
            }
        }

        fn status(&self) -> (Mood, String) {
            match &*self.state.lock().unwrap() {
                State::Starting => (Mood::Busy, "Sprawdzanie zmian…".into()),
                State::Fine(_) if self.left() > 0 => (Mood::Busy, format!("Do pobrania plików: {}", self.left())),
                State::Fine(0) => (Mood::Fine, "Wszystko aktualne".into()),
                State::Fine(n) => (Mood::Busy, format!("Oczekujących plików: {n}")),
                State::Trouble(e) => {
                    let mut c = e.chars();
                    (Mood::Bad, c.next().into_iter().flat_map(char::to_uppercase).chain(c).take(200).collect())
                }
            }
        }
    }

    fn refresh() {
        let w = HWND_.load(Relaxed);
        if w != 0 {
            unsafe { PostMessageW(w as HWND, REFRESH, 0, 0) };
        }
    }

    /// Ten sam brokuł ze znaków co w karcie przeglądarki (panel/icon.svg): „oOo”, a pod nim „^ ^” i „u”.
    /// Kropka w rogu oznacza kłopot albo trwające sprawdzanie.
    pub fn picture(size: usize, dot: Option<[u8; 3]>) -> Vec<u8> {
        const SUB: usize = 4;
        const TILE: [u8; 3] = [11, 18, 13];
        let shape = |x: f32, y: f32| -> Option<[u8; 3]> {
            let far = |cx: f32, cy: f32| (x - cx).hypot(y - cy);
            // Kreska z zaokrąglonymi końcami od punktu a do b.
            let line = |a: (f32, f32), b: (f32, f32), w: f32| {
                let (dx, dy) = (b.0 - a.0, b.1 - a.1);
                let t = (((x - a.0) * dx + (y - a.1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
                far(a.0 + t * dx, a.1 + t * dy) <= w / 2.0
            };
            let o = |cx: f32, cy: f32, rx: f32, ry: f32| {
                let inside = |d: f32| ((x - cx) / (rx + d)).hypot((y - cy) / (ry + d)) <= 1.0;
                inside(1.3) && !inside(-1.3)
            };
            let eye = |l: f32| line((l, 22.0), (l + 3.0, 17.4), 2.6) || line((l + 3.0, 17.4), (l + 6.0, 22.0), 2.6);
            // Kafelek z zaokrąglonymi rogami.
            if far(x.clamp(7.0, 25.0), y.clamp(7.0, 25.0)) > 7.0 {
                return None;
            }
            if let Some(c) = dot {
                let d = far(24.5, 24.5);
                if d <= 8.5 {
                    return Some(if d <= 6.5 { c } else { TILE });
                }
            }
            if o(6.6, 9.6, 3.0, 3.5) || o(16.0, 8.2, 3.6, 5.0) || o(25.4, 9.6, 3.0, 3.5) {
                return Some([95, 203, 112]);
            }
            let mouth = y >= 25.5 && (far(16.0, 25.5) - 2.8).abs() <= 1.2;
            let ends = line((13.2, 24.3), (13.2, 25.5), 2.4) || line((18.8, 24.3), (18.8, 25.5), 2.4);
            Some(if eye(6.0) || eye(20.0) || mouth || ends { [197, 232, 165] } else { TILE })
        };
        let mut out = Vec::with_capacity(size * size * 4);
        for y in 0..size {
            for x in 0..size {
                let (mut sum, mut n) = ([0u32; 3], 0u32);
                for i in 0..SUB * SUB {
                    let at = |p: usize, s: usize| (p as f32 + (s as f32 + 0.5) / SUB as f32) * 32.0 / size as f32;
                    if let Some(c) = shape(at(x, i % SUB), at(y, i / SUB)) {
                        n += 1;
                        (0..3).for_each(|k| sum[k] += c[k] as u32);
                    }
                }
                let c = |k: usize| sum[k].checked_div(n).unwrap_or(0) as u8;
                out.extend([c(2), c(1), c(0), (n * 255 / (SUB * SUB) as u32) as u8]);
            }
        }
        out
    }

    /// Ikona w postaci zasobu Windows: nagłówek BMP, wiersze od dołu i pusta maska.
    unsafe fn icon(dot: Option<[u8; 3]>) -> HICON {
        let size = GetSystemMetrics(SM_CXSMICON).clamp(16, 64) as usize;
        let px = picture(size, dot);
        let mut b = Vec::new();
        for v in [40u32, size as u32, size as u32 * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0] {
            b.extend(v.to_le_bytes());
        }
        px.chunks(size * 4).rev().for_each(|r| b.extend(r));
        b.resize(b.len() + size.div_ceil(32) * 4 * size, 0);
        CreateIconFromResourceEx(b.as_ptr(), b.len() as u32, 1, 0x30000, size as i32, size as i32, 0)
    }

    fn copy(to: &mut [u16], s: &str) {
        let v: Vec<u16> = s.encode_utf16().take(to.len() - 1).collect();
        to[..v.len()].copy_from_slice(&v);
    }

    unsafe fn update(w: HWND, action: NOTIFY_ICON_MESSAGE) {
        let states: Vec<State> = all().iter().map(|f| f.state.lock().unwrap().clone()).collect();
        let bad = states.iter().filter(|s| matches!(s, State::Trouble(_))).count();
        let (dot, tip) = if bad > 0 {
            (Some([255, 123, 107]), "Broccolino: problem z synchronizacją, kliknij".to_string())
        } else if states.is_empty() {
            (Some([255, 179, 0]), "Broccolino: brak połączenia, kliknij".into())
        } else if states.contains(&State::Starting) {
            (Some([255, 179, 0]), "Broccolino: sprawdzanie zmian…".into())
        } else {
            let n: usize = states.iter().map(|s| if let State::Fine(n) = s { *n } else { 0 }).sum();
            let left: usize = all().iter().map(|f| f.left()).sum();
            (None, if left > 0 { format!("Broccolino: do pobrania plików: {left}") } else if n > 0 { format!("Broccolino: oczekujących plików: {n}") } else { "Broccolino: wszystko aktualne".into() })
        };
        let mut d: NOTIFYICONDATAW = zeroed();
        d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
        (d.hWnd, d.uID, d.uFlags, d.uCallbackMessage) = (w, 1, NIF_MESSAGE | NIF_ICON | NIF_TIP, ON_ICON);
        d.hIcon = icon(dot);
        copy(&mut d.szTip, &tip);
        if let Some(n) = NOTES.lock().unwrap().pop() {
            d.uFlags |= NIF_INFO;
            d.dwInfoFlags = NIIF_WARNING;
            copy(&mut d.szInfoTitle, "Broccolino");
            copy(&mut d.szInfo, &n);
        }
        if Shell_NotifyIconW(action, &d) == 0 && action == NIM_MODIFY {
            // np. pasek zadań nie był jeszcze gotowy przy starcie systemu
            Shell_NotifyIconW(NIM_ADD, &d);
        }
        DestroyIcon(d.hIcon);
    }

    unsafe fn menu(w: HWND) {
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
        let each = |rows: &mut Vec<Row>, id: usize, label: &str| {
            for (i, f) in list.iter().enumerate() {
                rows.push(Row::Item(id + i, if many { format!("{label}: {}", f.root.display()) } else { label.into() }));
            }
        };
        if list.is_empty() {
            rows.push(Row::Status(Mood::Busy, "Ten komputer nie jest połączony z serwerem".into()));
            rows.push(Row::Line);
            rows.push(Row::Item(CONFIG, "Konfiguracja".into()));
        } else {
            rows.push(Row::Line);
            rows.extend(WINDOWS.iter().enumerate().map(|(i, x)| Row::Item(PAGES + i, x.0.into())));
            rows.push(Row::Line);
            rows.push(Row::Item(BROWSER, "Otwórz w przeglądarce".into()));
            each(&mut rows, FOLDER, "Otwórz folder lokalny");
            each(&mut rows, CONFIG, "Konfiguracja");
        }
        rows.push(Row::Line);
        rows.push(Row::Item(QUIT, "Zakończ".into()));
        ask_account(false);
        match traymenu::track(w, rows) {
            0 => {}
            QUIT => drop(DestroyWindow(w)),
            BROWSER => in_background(move || browser::open(&Remote::open(&list[0].root)?.window()?.web)),
            id @ CONFIG.. => config_window(list.get(id - CONFIG).map(|f| f.root.as_path())),
            id @ FOLDER.. => {
                if let Some(f) = list.get(id - FOLDER) {
                    open(&f.root);
                }
            }
            id => {
                if let Some(x) = WINDOWS.get(id - PAGES) {
                    in_background(|| panel(x.1, &[]));
                }
            }
        }
    }

    unsafe extern "system" fn on_message(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
        match msg {
            WM_MEASUREITEM => traymenu::measure(&mut *(lp as *mut MEASUREITEMSTRUCT)),
            WM_DRAWITEM => traymenu::draw(&*(lp as *const DRAWITEMSTRUCT)),
            WM_COPYDATA => {
                let d = &*(lp as *const COPYDATASTRUCT);
                if d.dwData < VERBS.len() && d.cbData < 1 << 17 && !d.lpData.is_null() {
                    let t = std::slice::from_raw_parts(d.lpData as *const u16, d.cbData as usize / 2);
                    let t = String::from_utf16_lossy(t.strip_suffix(&[0]).unwrap_or(t));
                    ASKED.lock().unwrap().push((d.dwData, t.into()));
                    SetTimer(w, GATHER_TIMER, GATHER, None);
                }
                return 1;
            }
            WM_TIMER if wp == GATHER_TIMER => {
                KillTimer(w, GATHER_TIMER);
                let all = std::mem::take(&mut *ASKED.lock().unwrap());
                for (i, verb) in VERBS.into_iter().enumerate() {
                    let files: Vec<PathBuf> = all.iter().filter(|a| a.0 == i).map(|a| a.1.clone()).collect();
                    // Wersje dotyczą jednego pliku, więc każdy dostaje swoje okno.
                    let each = if verb == "wersje" { 1 } else { files.len().max(1) };
                    for part in files.chunks(each).take(5) {
                        let part = part.to_vec();
                        in_background(move || panel(verb, &part));
                    }
                }
            }
            ON_ICON if [WM_LBUTTONUP, WM_RBUTTONUP].contains(&(lp as u32)) => menu(w),
            REFRESH => update(w, NIM_MODIFY),
            WM_TIMER => {
                static SHOWN: AtomicU32 = AtomicU32::new(0);
                let left = all().iter().map(|f| f.left()).sum::<usize>() as u32;
                if SHOWN.swap(left, Relaxed) != left {
                    update(w, NIM_MODIFY);
                }
            }
            ADDED => {
                NOTES.lock().unwrap().push("Połączono. Pliki z serwera pojawiają się w Eksploratorze.".into());
                update(w, NIM_MODIFY)
            }
            OPEN => match all().first() {
                Some(f) => open(&f.root),
                None => config_window(None),
            },
            WM_DESTROY => {
                let mut d: NOTIFYICONDATAW = zeroed();
                (d.cbSize, d.hWnd, d.uID) = (size_of::<NOTIFYICONDATAW>() as u32, w, 1);
                Shell_NotifyIconW(NIM_DELETE, &d);
                PostQuitMessage(0);
            }
            m if m == TASKBAR.load(Relaxed) && m != 0 => update(w, NIM_ADD), // Eksplorator uruchomił się ponownie
            _ => return DefWindowProcW(w, msg, wp, lp),
        }
        0
    }

    pub fn main() {
        let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
        match args.first().and_then(|a| a.to_str()) {
            // Dla instalatora: zwolnij pliki programu przed ich podmianą.
            Some("--stop") => std::process::exit(stop().is_err() as i32),
            Some("--uninstall") => {
                let r = stop().and_then(|_| folders()).and_then(|v| v.iter().try_for_each(|f| forget(f)));
                if let Err(e) = r {
                    message(&format!("Nie udało się odłączyć folderu: {e:#}"), MB_ICONWARNING);
                } else {
                    let _ = remember(None);
                }
                return;
            }
            Some("--leave") if args.len() == 2 => {
                if let Err(e) = stop().and_then(|_| forget(Path::new(&args[1]))) {
                    message(&format!("Nie udało się odłączyć folderu: {e:#}"), MB_ICONERROR);
                }
            }
            Some("--window") if args.len() == 3 => {
                let Some(verb) = VERBS.iter().position(|v| args[1] == *v) else { return };
                let (to, file) = (window(), PathBuf::from(&args[2]));
                if !to.is_null() {
                    pass_on(to, verb, &file);
                } else if let Err(e) = panel(VERBS[verb], &[file]) {
                    message(&format!("Nie udało się tego otworzyć: {e:#}"), MB_ICONWARNING);
                }
                return;
            }
            _ => {}
        }
        let running = window();
        if !running.is_null() {
            unsafe { PostMessageW(running, OPEN, 0, 0) };
            return;
        }
        let list = folders().unwrap_or_default();
        unsafe {
            let class = wide(WINDOW);
            let mut c: WNDCLASSW = zeroed();
            c.lpfnWndProc = Some(on_message);
            c.hInstance = GetModuleHandleW(null());
            c.lpszClassName = class.as_ptr();
            RegisterClassW(&c);
            TASKBAR.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Relaxed);
            let w = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, null_mut(), null_mut(), c.hInstance, null());
            if w.is_null() {
                return;
            }
            HWND_.store(w as isize, Relaxed);
            let first = list.is_empty();
            // Po aktualizacji programu albo zmianie nazwy konta Windows menu mogłoby wskazywać stare miejsce.
            let menu_for = list.clone();
            std::thread::spawn(move || std::env::current_exe().map(|e| explorer::register(&menu_for, &e)));
            list.into_iter().for_each(add_folder);
            update(w, NIM_ADD);
            SetTimer(w, 1, 2000, None);
            if first {
                config_window(None);
            }
            let mut m: MSG = zeroed();
            while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
                if setup::dialog_message(&m) {
                    continue;
                }
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
        // Przerwanie w dowolnej chwili jest bezpieczne: następny start dokończy pracę.
        std::process::exit(0);
    }

    #[cfg(test)]
    mod tests {
        /// Po zmianie rysunku: cargo test --bin broc-tray write_icon -- --ignored
        #[test]
        #[ignore = "zapisuje installer/broccolino.ico"]
        fn write_icon() {
            let sizes = [16usize, 20, 24, 32, 40, 48, 64, 128, 256];
            let (mut head, mut body) = (vec![0u8, 0, 1, 0, sizes.len() as u8, 0], Vec::new());
            for s in sizes {
                let mut b = Vec::new();
                [40u32, s as u32, s as u32 * 2, 1 | 32 << 16, 0, 0, 0, 0, 0, 0].iter().for_each(|v| b.extend(v.to_le_bytes()));
                super::picture(s, None).chunks(s * 4).rev().for_each(|r| b.extend(r));
                b.resize(b.len() + s.div_ceil(32) * 4 * s, 0);
                head.extend([s as u8, s as u8, 0, 0, 1, 0, 32, 0]);
                head.extend((b.len() as u32).to_le_bytes());
                head.extend(((6 + 16 * sizes.len() + body.len()) as u32).to_le_bytes());
                body.extend(b);
            }
            std::fs::write("installer/broccolino.ico", [head, body].concat()).unwrap();
        }

        #[test]
        fn picture_has_shape_and_dot() {
            let at = |p: &[u8], x: usize, y: usize| <[u8; 4]>::try_from(&p[(y * 32 + x) * 4..][..4]).unwrap();
            let p = super::picture(32, None);
            // Przezroczysty róg, brzeg środkowego „O”, jego środek i lewe oko.
            assert_eq!((p.len(), at(&p, 0, 0)[3], at(&p, 16, 3)), (4096, 0, [112, 203, 95, 255]));
            assert_eq!((at(&p, 16, 8), at(&p, 8, 18)), ([13, 18, 11, 255], [165, 232, 197, 255]));
            assert_eq!(at(&super::picture(32, Some([1, 2, 3])), 24, 24), [3, 2, 1, 255]);
        }
    }
}
