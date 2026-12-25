//! Okna otwierane z menu Eksploratora: udostępnianie i poprzednie wersje. Każde działa we własnym
//! wątku, a z serwerem rozmawia w tle, więc nic się nie zacina.
use super::api::{encode, Api};
use super::autostart::wide;
use super::remote::Remote;
use super::setup::{dark, rgb, BG, CARD, INK, LEAF, RED, STEM};
use super::*;
use crate::accounts::may::{ALL, DOWNLOAD, EDIT, SHARE, UPLOAD, VIEW};
use chrono::{Datelike, TimeZone, Timelike};
use serde_json::{json, Value};
use std::cell::{Cell, RefCell};
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::Arc;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::DataExchange::*;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Memory::*;
use windows_sys::Win32::UI::Controls::Dialogs::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, IsWindowEnabled, SetFocus};
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "BroccolinoDialog";
const JOB: u32 = WM_APP + 20;
const SOFT: u32 = rgb(138, 160, 143);
const CHOSEN: u32 = rgb(30, 50, 37);

const MAIN: i32 = IDOK;
const CLOSE: i32 = IDCANCEL;
const TITLE: i32 = 30;
const NOTE: i32 = 31;
const STATUS: i32 = 32;
const LIST: i32 = 33;
// Udostępnianie.
const HAVE: i32 = 40;
const COPY_ONE: i32 = 41;
const CHANGE: i32 = 42;
const REVOKE: i32 = 43;
const WHO: i32 = 44;
const PERSON: i32 = 45;
const LINK: i32 = 46;
const FIND: i32 = 47;
const FOUND: i32 = 48;
const RIGHTS: i32 = 49;
const DAYS_TEXT: i32 = 50;
const DAYS: i32 = 51;
const PASS_TEXT: i32 = 52;
const PASS: i32 = 53;
const NO_PASS: i32 = 54;
const ADDRESS: i32 = 55;
const SAVE: i32 = 56;
const MORE: i32 = 57;
/// Pola uprawnień: numer to `RIGHT` plus miejsce na liście.
const RIGHT: i32 = 60;
const BITS: [(i64, &str); 5] = [(VIEW, "Może wyświetlać"), (DOWNLOAD, "Może pobierać"), (EDIT, "Może edytować"), (UPLOAD, "Może wysyłać"), (SHARE, "Może udostępniać")];
// Wersje.
const SAVE_AS: i32 = 70;

const WIDTH: i32 = 500;
const DAY: i64 = 86400;

struct Win {
    w: HWND,
    font: HFONT,
    bold: HFONT,
    small: HFONT,
    bg: HBRUSH,
    card: HBRUSH,
    failed: Cell<bool>,
    api: RefCell<Option<Arc<Api>>>,
    kind: Kind_,
}

enum Kind_ {
    Share(Share),
    Versions(Versions),
}

#[derive(Default)]
struct Share {
    files: Vec<PathBuf>,
    /// Ścieżki na serwerze.
    paths: RefCell<Vec<String>>,
    dirs: bool,
    /// Na co sami mamy zgodę.
    limit: Cell<i64>,
    perms: Cell<i64>,
    /// Link publiczny zamiast osoby.
    link: Cell<bool>,
    have: RefCell<Vec<Value>>,
    found: RefCell<Vec<Value>>,
    /// Zapisany link, który teraz zmieniamy, i stan pól w chwili zapisu.
    saved: RefCell<Option<Value>>,
    last: RefCell<Option<(i64, String, String, bool)>>,
    no_pass: Cell<bool>,
    asked: Cell<u32>,
    quiet: Cell<bool>,
}

#[derive(Default)]
struct Versions {
    file: PathBuf,
    items: RefCell<Vec<Value>>,
}

type Job = Box<dyn FnOnce(&Win) + Send>;

fn name(p: &Path) -> String {
    p.file_name().map_or(String::new(), |n| n.to_string_lossy().into())
}

fn plural(n: u64, one: &str, few: &str, many: &str) -> String {
    let word = if n == 1 { one } else if (2..5).contains(&(n % 10)) && !(12..15).contains(&(n % 100)) { few } else { many };
    format!("{n} {word}")
}

fn date(t: i64) -> String {
    const M: [&str; 12] = ["sty", "lut", "mar", "kwi", "maj", "cze", "lip", "sie", "wrz", "paź", "lis", "gru"];
    chrono::Local.timestamp_opt(t, 0).single().map_or(String::new(), |d| format!("{} {} {}, {:02}:{:02}", d.day(), M[d.month0() as usize], d.year(), d.hour(), d.minute()))
}

fn rights(p: i64) -> String {
    let v: Vec<&str> = [(VIEW, "wyświetlać"), (DOWNLOAD, "pobierać"), (EDIT, "edytować"), (SHARE, "udostępniać"), (UPLOAD, "wysyłać")].iter().filter(|x| p & x.0 != 0).map(|x| x.1).collect();
    match &v[..] {
        [] => String::new(),
        [one] => format!("może {one}"),
        [most @ .., last] => format!("może {} i {last}", most.join(", ")),
    }
}

/// Zmienia jedno prawo i te, które bez niego nie mają sensu. Tak samo działa panel.
fn toggle(perms: i64, bit: i64) -> i64 {
    let on = perms & bit == 0;
    let mut p = perms ^ bit;
    if on && bit & (DOWNLOAD | EDIT) != 0 {
        p |= VIEW;
    }
    if on && bit == EDIT {
        p |= UPLOAD;
    }
    if !on && bit == VIEW {
        p &= !(DOWNLOAD | EDIT);
    }
    if !on && bit == UPLOAD {
        p &= !EDIT;
    }
    p
}

/// Termin linku z pola z liczbą dni. Nietknięte pole zachowuje dokładny dotychczasowy termin.
fn deadline(days: &str, left: Option<&str>, old: Option<i64>, now: i64) -> Result<Option<i64>> {
    if days.is_empty() {
        return Ok(None);
    }
    if left == Some(days) {
        return Ok(old);
    }
    match days.parse::<i64>() {
        Ok(n @ 1..=99999) => Ok(Some(now + n * DAY)),
        _ => bail!("Liczba dni musi być większa od zera. Puste pole oznacza brak terminu."),
    }
}

fn days_left(l: &Value) -> String {
    l["until"].as_i64().map_or(String::new(), |t| ((t - chrono::Utc::now().timestamp()).max(0) as u64).div_ceil(DAY as u64).to_string())
}

/// Jeden wiersz listy osób i linków.
fn access(h: &Value) -> String {
    let link = h["token"].is_string() && h["guest"].is_null();
    let who = if link { "Link publiczny" } else { h["guest"]["name"].as_str().or(h["name"].as_str()).unwrap_or("") };
    let mut more = vec![rights(h["perms"].as_i64().unwrap_or(0))];
    if link {
        more.push(match h["until"].as_i64() {
            Some(t) if h["dead"] == true => format!("wygasł {}", date(t)),
            Some(t) => format!("do {}", date(t)),
            None => "bez terminu".into(),
        });
    }
    if h["password"] == true {
        more.push("z hasłem".into());
    }
    more.retain(|m| !m.is_empty());
    format!("{who}\n{}", more.join(" · "))
}

/// Udostępnia pliki z połączonego folderu. Wraca po zamknięciu okna.
pub fn share(files: Vec<PathBuf>) {
    let title = match &files[..] {
        [one] => format!("Udostępnij: {}", name(one)),
        _ => format!("Udostępnij: {}", plural(files.len() as u64, "pozycja", "pozycje", "pozycji")),
    };
    let dirs = files.iter().any(|f| f.is_dir());
    run(&title, Kind_::Share(Share { files, dirs, limit: Cell::new(ALL), perms: Cell::new(VIEW | DOWNLOAD), ..Default::default() }));
}

/// Poprzednie wersje pliku. Wraca po zamknięciu okna.
pub fn versions(file: PathBuf) {
    run(&format!("Wersje: {}", name(&file)), Kind_::Versions(Versions { file, ..Default::default() }));
}

fn run(title: &str, kind: Kind_) {
    unsafe {
        let class = wide(CLASS);
        let mut c: WNDCLASSW = zeroed();
        c.lpfnWndProc = Some(on_message);
        c.hInstance = GetModuleHandleW(null());
        c.lpszClassName = class.as_ptr();
        c.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        c.hIcon = LoadIconW(c.hInstance, 1 as _);
        RegisterClassW(&c);
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX | WS_CLIPCHILDREN;
        let w = CreateWindowExW(WS_EX_CONTROLPARENT, class.as_ptr(), wide(title).as_ptr(), style, CW_USEDEFAULT, CW_USEDEFAULT, 10, 10, null_mut(), null_mut(), c.hInstance, null());
        if w.is_null() {
            return;
        }
        dark(w);
        let px = |v: i32| v * GetDpiForWindow(w).max(96) as i32 / 96;
        let font = |h: i32, weight: u32| CreateFontW(-px(h), 0, 0, 0, weight as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide("Consolas").as_ptr());
        let win = Box::new(Win { w, font: font(15, FW_NORMAL), bold: font(17, FW_BOLD), small: font(13, FW_NORMAL), bg: CreateSolidBrush(BG), card: CreateSolidBrush(CARD), failed: Cell::new(false), api: RefCell::default(), kind });
        let win = &*Box::into_raw(win);
        SetWindowLongPtrW(w, GWLP_USERDATA, win as *const Win as isize);
        win.build(title);
        win.layout();
        win.center();
        ShowWindow(w, SW_SHOW);
        SetForegroundWindow(w);
        win.start();
        let mut m: MSG = zeroed();
        while IsWindow(w) != 0 && GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
            if IsDialogMessageW(w, &m) == 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        }
    }
}

impl Win {
    // ---- kontrolki ----

    fn px(&self, v: i32) -> i32 {
        v * unsafe { GetDpiForWindow(self.w) }.max(96) as i32 / 96
    }

    fn item(&self, id: i32) -> HWND {
        unsafe { GetDlgItem(self.w, id) }
    }

    fn add(&self, class: &str, text: &str, style: u32, id: i32) {
        unsafe {
            let h = CreateWindowExW(0, wide(class).as_ptr(), wide(text).as_ptr(), WS_CHILD | style, 0, 0, 0, 0, self.w, id as usize as HMENU, null_mut(), null());
            let font = match id {
                TITLE => self.bold,
                NOTE | STATUS | DAYS_TEXT | PASS_TEXT => self.small,
                _ => self.font,
            };
            SendMessageW(h, WM_SETFONT, font as usize, 0);
            if class == "LISTBOX" {
                SendMessageW(h, LB_SETITEMHEIGHT, 0, self.px(ROW) as isize);
                SetWindowTheme(h, wide("DarkMode_Explorer").as_ptr(), null());
            }
        }
    }

    fn label(&self, id: i32, text: &str) {
        self.add("STATIC", text, SS_NOPREFIX, id);
    }

    fn button(&self, id: i32, text: &str) {
        self.add("BUTTON", text, WS_TABSTOP | BS_OWNERDRAW as u32, id);
    }

    fn edit(&self, id: i32, cue: &str, style: i32) {
        self.add("EDIT", "", WS_TABSTOP | WS_BORDER | (ES_AUTOHSCROLL | style) as u32, id);
        unsafe {
            SendMessageW(self.item(id), EM_SETLIMITTEXT, 200, 0);
            SendMessageW(self.item(id), EM_SETCUEBANNER, 1, wide(cue).as_ptr() as isize);
        }
    }

    fn list(&self, id: i32) {
        self.add("LISTBOX", "", WS_TABSTOP | WS_VSCROLL | (LBS_NOTIFY | LBS_OWNERDRAWFIXED | LBS_HASSTRINGS | LBS_NOINTEGRALHEIGHT) as u32, id);
    }

    fn text(&self, id: i32) -> String {
        let mut b = [0u16; 1024];
        let n = unsafe { GetDlgItemTextW(self.w, id, b.as_mut_ptr(), b.len() as i32) };
        String::from_utf16_lossy(&b[..n as usize])
    }

    fn put(&self, id: i32, text: &str) {
        if self.text(id) == text {
            return; // bez zbędnego odrysowania
        }
        unsafe {
            SetDlgItemTextW(self.w, id, wide(text).as_ptr());
            InvalidateRect(self.item(id), null(), 1);
        }
    }

    fn enable(&self, id: i32, on: bool) {
        unsafe {
            EnableWindow(self.item(id), on as i32);
            InvalidateRect(self.item(id), null(), 1);
        }
    }

    fn fill(&self, id: i32, rows: impl Iterator<Item = String>) {
        unsafe {
            let h = self.item(id);
            SendMessageW(h, LB_RESETCONTENT, 0, 0);
            for r in rows {
                SendMessageW(h, LB_ADDSTRING, 0, wide(&r).as_ptr() as isize);
            }
        }
    }

    fn chosen(&self, id: i32) -> Option<usize> {
        usize::try_from(unsafe { SendMessageW(self.item(id), LB_GETCURSEL, 0, 0) }).ok()
    }

    fn choose(&self, id: i32, n: usize) {
        unsafe { SendMessageW(self.item(id), LB_SETCURSEL, n, 0) };
    }

    fn status(&self, text: &str, failed: bool) {
        self.failed.set(failed);
        self.put(STATUS, text);
        unsafe { InvalidateRect(self.item(STATUS), null(), 1) };
    }

    fn fail(&self, e: &anyhow::Error) {
        let e = format!("{e:#}");
        let mut c = e.chars();
        self.status(&c.next().map_or(String::new(), |f| f.to_uppercase().chain(c).collect()), true);
    }

    // ---- praca w tle ----

    fn background<T: Send + 'static>(&self, f: impl FnOnce() -> Result<T> + Send + 'static, then: impl FnOnce(&Win, Result<T>) + Send + 'static) {
        let w = self.w as isize;
        std::thread::spawn(move || {
            let r = f();
            let job: Job = Box::new(move |win| then(win, r));
            let p = Box::into_raw(Box::new(job));
            unsafe {
                if PostMessageW(w as HWND, JOB, 0, p as isize) == 0 {
                    drop(Box::from_raw(p)); // okno już zamknięto
                }
            }
        });
    }

    fn call<T: Send + 'static>(&self, f: impl FnOnce(&Api) -> Result<T> + Send + 'static, then: impl FnOnce(&Win, T) + Send + 'static) {
        let Some(api) = self.api.borrow().clone() else { return };
        self.enable(MAIN, false);
        self.background(move || f(&api), |win, r| {
            win.enable(MAIN, true);
            match r {
                Ok(v) => then(win, v),
                Err(e) => win.fail(&e),
            }
        });
    }

    fn start(&self) {
        self.status("Łączę z serwerem…", false);
        self.enable(MAIN, false);
        match &self.kind {
            Kind_::Share(s) => {
                let files = s.files.clone();
                self.background(
                    move || {
                        let (root, _) = Remote::place(&files[0])?;
                        let api = Api::open(&root)?;
                        let mut paths = Vec::new();
                        for f in &files {
                            let (r, p) = Remote::place(f)?;
                            if r == root && !p.is_empty() {
                                paths.push(api.path(&p));
                            }
                        }
                        anyhow::ensure!(!paths.is_empty(), "wybierz plik albo folder ze środka połączonego folderu");
                        let (have, limit) = who_has(&api, &paths)?;
                        Ok((api, paths, have, limit))
                    },
                    |win, r| match r {
                        Err(e) => win.fail(&e),
                        Ok((api, paths, have, limit)) => {
                            let Kind_::Share(s) = &win.kind else { return };
                            *win.api.borrow_mut() = Some(Arc::new(api));
                            *s.paths.borrow_mut() = paths;
                            s.limit.set(limit);
                            s.perms.set(s.perms.get() & limit);
                            win.status("", false);
                            win.enable(MAIN, true);
                            win.show_access(have);
                            unsafe { SetFocus(win.item(FIND)) };
                        }
                    },
                );
            }
            Kind_::Versions(v) => {
                let file = v.file.clone();
                self.background(
                    move || {
                        let (root, p) = Remote::place(&file)?;
                        anyhow::ensure!(!file.is_dir(), "wersje mają pliki, a nie foldery");
                        let api = Api::open(&root)?;
                        let v = api.get(&format!("versions?path={}", encode(&api.path(&p))))?;
                        Ok((api, v))
                    },
                    |win, r| match r {
                        Err(e) => win.fail(&e),
                        Ok((api, v)) => {
                            *win.api.borrow_mut() = Some(Arc::new(api));
                            win.show_versions(v, "");
                            unsafe { SetFocus(win.item(LIST)) };
                        }
                    },
                );
            }
        }
    }

    // ---- wygląd ----

    fn build(&self, title: &str) {
        self.add("STATIC", title, SS_NOPREFIX | SS_ENDELLIPSIS, TITLE);
        match &self.kind {
            Kind_::Share(_) => {
                self.list(HAVE);
                self.button(COPY_ONE, "Kopiuj link");
                self.button(CHANGE, "Zmień");
                self.button(REVOKE, "Odbierz dostęp");
                self.label(WHO, "Komu?");
                self.button(PERSON, "Inny użytkownik");
                self.button(LINK, "Link publiczny");
                self.edit(FIND, "Imię albo cały e-mail osoby", 0);
                self.list(FOUND);
                self.label(RIGHTS, "Uprawnienia");
                for (i, b) in BITS.iter().enumerate() {
                    self.button(RIGHT + i as i32, b.1);
                }
                self.label(NOTE, "");
                self.label(DAYS_TEXT, "");
                self.edit(DAYS, "bez terminu", ES_NUMBER);
                self.label(PASS_TEXT, "Hasło do linku");
                self.edit(PASS, "nieobowiązkowe", 0);
                self.button(NO_PASS, "Usuń dotychczasowe hasło");
                self.edit(ADDRESS, "", ES_READONLY);
                self.put(DAYS, "90");
            }
            Kind_::Versions(_) => {
                self.label(NOTE, "");
                self.list(LIST);
            }
        }
        self.label(STATUS, "");
        self.button(CLOSE, "Zamknij");
        match &self.kind {
            Kind_::Share(_) => {
                self.button(SAVE, "Zapisz");
                self.button(MAIN, "Udostępnij");
                self.button(MORE, "▾");
            }
            Kind_::Versions(_) => {
                self.button(SAVE_AS, "Zapisz jako…");
                self.button(MAIN, "Przywróć");
                self.enable(SAVE_AS, false);
            }
        }
    }

    /// Rozkłada kontrolki od góry; tych, które nie są teraz potrzebne, nie widać i nie zajmują miejsca.
    fn layout(&self) {
        let y = Cell::new(16);
        let put = |id: i32, on: bool, x: i32, at: i32, cx: i32, cy: i32| unsafe {
            let h = self.item(id);
            if on {
                SetWindowPos(h, null_mut(), self.px(x), self.px(at), self.px(cx), self.px(cy), SWP_NOZORDER | SWP_NOACTIVATE);
            }
            ShowWindow(h, if on { SW_SHOWNA } else { SW_HIDE });
        };
        let row = |id: i32, on: bool, cy: i32, gap: i32| {
            put(id, on, 24, y.get(), WIDTH - 48, cy);
            if on {
                y.set(y.get() + cy + gap);
            }
        };
        row(TITLE, true, 24, 8);
        match &self.kind {
            Kind_::Share(s) => {
                let (link, have, saved) = (s.link.get(), s.have.borrow(), s.saved.borrow());
                row(HAVE, !have.is_empty(), have.len().min(3) as i32 * ROW, 8);
                let picked = self.chosen(HAVE).and_then(|i| have.get(i));
                let public = picked.is_some_and(|h| h["token"].is_string() && h["guest"].is_null());
                put(COPY_ONE, public, 24, y.get(), 120, 28);
                put(CHANGE, picked.is_some(), if public { 152 } else { 24 }, y.get(), 80, 28);
                put(REVOKE, picked.is_some(), if public { 240 } else { 112 }, y.get(), 150, 28);
                if picked.is_some() {
                    self.put(REVOKE, if public { "Usuń link" } else { "Odbierz dostęp" });
                    y.set(y.get() + 40);
                }
                row(WHO, true, 20, 4);
                put(PERSON, true, 24, y.get(), 220, 26);
                put(LINK, true, 250, y.get(), 220, 26);
                y.set(y.get() + 34);
                row(FIND, !link, 26, 4);
                let found = s.found.borrow().len();
                row(FOUND, !link && found > 0, found.min(3) as i32 * ROW, 4);
                y.set(y.get() + 6);
                row(RIGHTS, true, 20, 4);
                let mut n = 0;
                for (i, b) in BITS.iter().enumerate() {
                    let on = !(b.0 == SHARE && link || b.0 == UPLOAD && !s.dirs);
                    put(RIGHT + i as i32, on, 24 + n % 2 * 226, y.get() + n / 2 * 28, 220, 26);
                    n += on as i32;
                }
                y.set(y.get() + (n + 1) / 2 * 28 + 4);
                let note = note(s);
                self.put(NOTE, note);
                row(NOTE, !note.is_empty(), note.chars().count().div_ceil(58) as i32 * 17, 10);
                put(DAYS_TEXT, link, 24, y.get(), 220, 18);
                put(PASS_TEXT, link, 250, y.get(), 226, 18);
                put(DAYS, link, 24, y.get() + 20, 214, 26);
                put(PASS, link, 250, y.get() + 20, 226, 26);
                self.put(DAYS_TEXT, if saved.is_some() { "Pozostało dni" } else { "Ile dni działa" });
                if link {
                    y.set(y.get() + 54);
                }
                row(NO_PASS, link && saved.as_ref().is_some_and(|l| l["password"] == true), 26, 6);
                row(ADDRESS, link && saved.is_some(), 26, 6);
                self.put(MAIN, if link { "Kopiuj link" } else { "Udostępnij" });
            }
            Kind_::Versions(_) => {
                row(NOTE, true, 18, 8);
                row(LIST, true, 7 * ROW, 8);
            }
        }
        row(STATUS, true, 36, 6);
        let at = y.get();
        put(CLOSE, true, 24, at, 100, 32);
        match &self.kind {
            Kind_::Share(s) => {
                let link = s.link.get();
                put(SAVE, link && s.saved.borrow().is_some(), 200, at, 92, 32);
                put(MAIN, true, if link { 300 } else { 336 }, at, 140, 32);
                put(MORE, link, 441, at, 35, 32);
            }
            Kind_::Versions(_) => {
                put(SAVE_AS, true, 206, at, 140, 32);
                put(MAIN, true, 356, at, 120, 32);
            }
        }
        unsafe {
            let mut r = RECT { left: 0, top: 0, right: self.px(WIDTH), bottom: self.px(at + 48) };
            AdjustWindowRect(&mut r, WS_CAPTION | WS_SYSMENU, 0);
            SetWindowPos(self.w, null_mut(), 0, 0, r.right - r.left, r.bottom - r.top, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE);
            InvalidateRect(self.w, null(), 1);
        }
    }

    /// Na środku ekranu, na którym jest kursor, z miejscem na to, że okno urośnie.
    fn center(&self) {
        unsafe {
            let (mut p, mut m, mut r): (POINT, MONITORINFO, RECT) = (zeroed(), zeroed(), zeroed());
            m.cbSize = size_of::<MONITORINFO>() as u32;
            GetCursorPos(&mut p);
            GetMonitorInfoW(MonitorFromPoint(p, MONITOR_DEFAULTTONEAREST), &mut m);
            GetWindowRect(self.w, &mut r);
            let a = m.rcWork;
            let (x, y) = ((a.left + a.right - r.right + r.left) / 2, a.top + (a.bottom - a.top - r.bottom + r.top) / 3);
            SetWindowPos(self.w, null_mut(), x, y.max(a.top), 0, 0, SWP_NOSIZE | SWP_NOZORDER);
        }
    }

    fn checked(&self, id: i32) -> Option<bool> {
        let Kind_::Share(s) = &self.kind else { return None };
        match id {
            PERSON => Some(!s.link.get()),
            LINK => Some(s.link.get()),
            NO_PASS => Some(s.no_pass.get()),
            _ => usize::try_from(id - RIGHT).ok().and_then(|i| BITS.get(i)).map(|b| s.perms.get() & b.0 != 0),
        }
    }

    unsafe fn draw(&self, d: &DRAWITEMSTRUCT) {
        let (dc, id) = (d.hDC, d.CtlID as i32);
        let mut r = d.rcItem;
        SetBkMode(dc, TRANSPARENT as i32);
        let fill = |r: &RECT, color: u32| {
            let b = CreateSolidBrush(color);
            FillRect(dc, r, b);
            DeleteObject(b);
        };
        let frame = |r: &RECT, color: u32| {
            let b = CreateSolidBrush(color);
            FrameRect(dc, r, b);
            DeleteObject(b);
        };
        let write = |t: &str, r: &mut RECT, font: HFONT, color: u32, how: u32| {
            SelectObject(dc, font);
            SetTextColor(dc, color);
            let t: Vec<u16> = t.encode_utf16().collect();
            DrawTextW(dc, t.as_ptr(), t.len() as i32, r, how | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
        };
        if d.CtlType == ODT_LISTBOX {
            if d.itemID == u32::MAX {
                return;
            }
            let on = d.itemState & ODS_SELECTED != 0;
            fill(&r, if on { CHOSEN } else { CARD });
            let n = SendMessageW(d.hwndItem, LB_GETTEXTLEN, d.itemID as usize, 0).max(0) as usize;
            let mut b = vec![0u16; n + 1];
            SendMessageW(d.hwndItem, LB_GETTEXT, d.itemID as usize, b.as_mut_ptr() as isize);
            let t = String::from_utf16_lossy(&b[..n]);
            let (a, b) = t.split_once('\n').unwrap_or((&t, ""));
            r.left += self.px(10);
            r.right -= self.px(8);
            r.top += self.px(5);
            write(a, &mut r, self.font, if on { STEM } else { INK }, 0);
            r.top += self.px(19);
            write(b, &mut r, self.small, SOFT, 0);
            return;
        }
        let off = d.itemState & ODS_DISABLED != 0;
        let mut t = [0u16; 64];
        let n = GetWindowTextW(d.hwndItem, t.as_mut_ptr(), t.len() as i32);
        let t = String::from_utf16_lossy(&t[..n as usize]);
        if let Some(on) = self.checked(id) {
            fill(&r, BG);
            let (side, mid) = (self.px(16), (r.top + r.bottom) / 2);
            let mut b = RECT { left: r.left + 1, top: mid - side / 2, right: r.left + 1 + side, bottom: mid - side / 2 + side };
            let ink = if off { SOFT } else { LEAF };
            if id == PERSON || id == LINK {
                let (pen, brush) = (CreatePen(PS_SOLID, 1, ink), CreateSolidBrush(if on { ink } else { BG }));
                let old = (SelectObject(dc, pen), SelectObject(dc, GetStockObject(NULL_BRUSH)));
                Ellipse(dc, b.left, b.top, b.right, b.bottom);
                SelectObject(dc, brush);
                if on {
                    InflateRect(&mut b, -self.px(4), -self.px(4));
                    Ellipse(dc, b.left, b.top, b.right, b.bottom);
                }
                (SelectObject(dc, old.0), SelectObject(dc, old.1));
                (DeleteObject(pen), DeleteObject(brush));
            } else {
                frame(&b, ink);
                if on {
                    InflateRect(&mut b, -self.px(4), -self.px(4));
                    fill(&b, ink);
                }
            }
            r.left += side + self.px(10);
            write(&t, &mut r, self.font, if off { SOFT } else { INK }, DT_VCENTER);
            if d.itemState & ODS_FOCUS != 0 {
                r.left -= self.px(4);
                DrawFocusRect(dc, &r);
            }
            return;
        }
        let main = id == MAIN || id == MORE;
        let red = id == REVOKE;
        fill(&r, if main && !off { LEAF } else { CARD });
        frame(&r, if off { CARD } else if red { RED } else { LEAF });
        write(&t, &mut r, self.font, if off { SOFT } else if main { BG } else if red { RED } else { INK }, DT_CENTER | DT_VCENTER);
        if d.itemState & ODS_FOCUS != 0 {
            InflateRect(&mut r, -3, -3);
            DrawFocusRect(dc, &r);
        }
    }

    // ---- polecenia ----

    fn command(&self, id: i32, code: u32) {
        if id == CLOSE {
            unsafe { DestroyWindow(self.w) };
            return;
        }
        match &self.kind {
            Kind_::Share(s) => self.share_command(s, id, code),
            Kind_::Versions(v) => self.versions_command(v, id, code),
        }
    }

    fn share_command(&self, s: &Share, id: i32, code: u32) {
        let picked = || self.chosen(HAVE).and_then(|i| s.have.borrow().get(i).cloned());
        match (id, code) {
            (FIND, EN_CHANGE) => {
                if !s.quiet.get() {
                    s.asked.set(s.asked.get() + 1);
                    unsafe { SetTimer(self.w, 1, 250, None) };
                }
            }
            (HAVE, LBN_SELCHANGE) => self.layout(),
            (_, c) if ![BN_CLICKED, BN_DBLCLK].contains(&c) => {}
            _ if self.api.borrow().is_none() => {}
            (PERSON | LINK, _) => {
                s.link.set(id == LINK);
                self.status("", false);
                self.layout();
            }
            (NO_PASS, _) => {
                s.no_pass.set(!s.no_pass.get());
                self.enable(NO_PASS, true);
            }
            (COPY_ONE, _) => {
                if let (Some(h), Some(api)) = (picked(), self.api.borrow().as_ref()) {
                    self.copy(&api.link(h["token"].as_str().unwrap_or("")), "Skopiowano link.");
                }
            }
            (CHANGE, _) => {
                if let Some(h) = picked() {
                    self.edit_access(s, h);
                }
            }
            (REVOKE, _) => {
                let Some(h) = picked() else { return };
                let link = h["token"].is_string();
                let done = if link && h["guest"].is_null() { "Link już nie działa." } else { "Ta osoba nie ma już dostępu." };
                let (paths, gone) = (s.paths.borrow().clone(), h["id"].clone());
                self.call(
                    move |a| {
                        if link { a.post("unlink", &json!({ "id": h["id"] }))? } else { a.post("unshare", &json!({ "id": h["share"], "user": h["id"] }))? };
                        who_has(a, &paths)
                    },
                    move |win, (have, _)| {
                        let Kind_::Share(s) = &win.kind else { return };
                        if link && s.saved.borrow().as_ref().is_some_and(|l| l["id"] == gone) {
                            win.forget_link(s);
                        }
                        win.show_access(have);
                        win.status(done, false);
                    },
                );
            }
            (MAIN, _) if s.link.get() => self.save_link(s, |win, l| win.copy_link(l, 1)),
            (SAVE, _) => self.save_link(s, |win, _| win.status("Zapisano zmiany linku.", false)),
            (MORE, _) => self.more(s),
            (MAIN, _) => self.send(s),
            _ => {
                if let Some(b) = usize::try_from(id - RIGHT).ok().and_then(|i| BITS.get(i)) {
                    s.perms.set(toggle(s.perms.get(), b.0) & s.limit.get());
                    self.layout();
                }
            }
        }
    }

    fn show_access(&self, have: Vec<Value>) {
        let Kind_::Share(s) = &self.kind else { return };
        self.fill(HAVE, have.iter().map(access));
        *s.have.borrow_mut() = have;
        for (i, b) in BITS.iter().enumerate() {
            self.enable(RIGHT + i as i32, s.limit.get() & b.0 != 0);
        }
        self.layout();
    }

    fn forget_link(&self, s: &Share) {
        *s.saved.borrow_mut() = None;
        *s.last.borrow_mut() = None;
        s.no_pass.set(false);
        self.put(DAYS, "90");
        self.put(PASS, "");
    }

    /// Przenosi istniejące udostępnienie do pól, żeby dało się je zmienić.
    fn edit_access(&self, s: &Share, h: Value) {
        let public = h["token"].is_string() && h["guest"].is_null();
        s.perms.set(h["perms"].as_i64().unwrap_or(0));
        s.link.set(public);
        self.forget_link(s);
        if public {
            self.show_link(s, h);
        } else {
            let p = if h["guest"].is_object() { h["guest"].clone() } else { h };
            s.quiet.set(true);
            self.put(FIND, p["name"].as_str().unwrap_or(""));
            s.quiet.set(false);
            self.show_found(s, vec![p]);
        }
        self.status("", false);
        self.layout();
    }

    fn show_link(&self, s: &Share, l: Value) {
        if let Some(api) = self.api.borrow().as_ref() {
            self.put(ADDRESS, &api.link(l["token"].as_str().unwrap_or("")));
        }
        self.put(DAYS, &days_left(&l));
        self.put(PASS, "");
        s.no_pass.set(false);
        *s.saved.borrow_mut() = Some(l);
        *s.last.borrow_mut() = Some(self.fields(s));
    }

    fn fields(&self, s: &Share) -> (i64, String, String, bool) {
        (s.perms.get() & !SHARE, self.text(DAYS).trim().into(), self.text(PASS), s.no_pass.get())
    }

    /// Tworzy link albo zapisuje zmiany, a gdy nic się nie zmieniło, od razu używa tego, co jest.
    fn save_link(&self, s: &Share, then: impl FnOnce(&Win, &Value) + Send + 'static) {
        let now = self.fields(s);
        if let (Some(l), Some(last)) = (s.saved.borrow().as_ref(), s.last.borrow().as_ref()) {
            if *last == now {
                return then(self, l);
            }
        }
        let (perms, days, pass, no_pass) = now;
        let old = s.saved.borrow().clone();
        let left = s.last.borrow().as_ref().map(|l| l.1.clone());
        let until = match deadline(&days, left.as_deref(), old.as_ref().and_then(|l| l["until"].as_i64()), chrono::Utc::now().timestamp()) {
            Ok(u) => u,
            Err(e) => return self.fail(&e),
        };
        let mut body = json!({ "paths": *s.paths.borrow(), "perms": perms, "until": until });
        if let Some(l) = &old {
            body["id"] = l["id"].clone();
        }
        if !pass.is_empty() || no_pass {
            body["password"] = pass.into();
        }
        let paths = s.paths.borrow().clone();
        self.status("Zapisuję…", false);
        self.call(
            move |a| Ok((a.post("link", &body)?, who_has(a, &paths)?.0)),
            |win, (l, have)| {
                let Kind_::Share(s) = &win.kind else { return };
                win.show_link(s, l.clone());
                win.show_access(have);
                win.status("", false);
                then(win, &l);
            },
        );
    }

    /// Kopiuje adres linku: 1 strona z plikami, 2 sam obraz, 3 od razu pobieranie.
    fn copy_link(&self, l: &Value, how: usize) {
        let (Kind_::Share(s), Some(api)) = (&self.kind, self.api.borrow().clone()) else { return };
        let url = api.link(l["token"].as_str().unwrap_or(""));
        match how {
            2 => {
                let v: Vec<String> = s.files.iter().filter(|f| is_image(f)).map(|f| format!("{url}/open/{}", encode(&name(f)))).collect();
                self.copy(&v.join("\r\n"), if v.len() > 1 { "Skopiowano adresy obrazów." } else { "Skopiowano adres obrazu." });
            }
            3 => {
                let n = match &s.files[..] {
                    [one] if one.is_dir() => name(one) + ".zip",
                    [one] => name(one),
                    _ => "Broccolino.zip".into(),
                };
                self.copy(&format!("{url}/get/{}", encode(&n)), "Skopiowano link do pobrania.");
            }
            _ => self.copy(&url, "Skopiowano link."),
        }
    }

    fn more(&self, s: &Share) {
        let p = s.perms.get();
        let n = unsafe {
            let m = CreatePopupMenu();
            let add = |on: bool, id: usize, t: &str| {
                if on {
                    AppendMenuW(m, MF_STRING, id, wide(t).as_ptr());
                }
            };
            add(p & VIEW != 0, 1, "Kopiuj link do podglądu");
            add(p & VIEW != 0 && s.files.iter().any(|f| is_image(f)), 2, "Kopiuj link do otwarcia w przeglądarce");
            add(p & DOWNLOAD != 0, 3, "Kopiuj link do pobrania");
            add(p & VIEW == 0, 1, "Kopiuj link do wysyłania plików");
            let mut r = zeroed();
            GetWindowRect(self.item(MORE), &mut r);
            let n = TrackPopupMenu(m, TPM_RETURNCMD | TPM_RIGHTALIGN, r.right, r.bottom, 0, self.w, null());
            DestroyMenu(m);
            n as usize
        };
        if n > 0 {
            self.save_link(s, move |win, l| win.copy_link(l, n));
        }
    }

    fn copy(&self, text: &str, done: &str) {
        let t = wide(text);
        let ok = unsafe {
            if OpenClipboard(self.w) == 0 {
                false
            } else {
                EmptyClipboard();
                let h = GlobalAlloc(GMEM_MOVEABLE, t.len() * 2);
                let p = if h.is_null() { null_mut() } else { GlobalLock(h) };
                let ok = !p.is_null() && {
                    std::ptr::copy_nonoverlapping(t.as_ptr(), p.cast(), t.len());
                    GlobalUnlock(h);
                    !SetClipboardData(13, h).is_null() // CF_UNICODETEXT
                };
                CloseClipboard();
                ok
            }
        };
        self.status(if ok { done } else { "Inny program blokuje schowek. Spróbuj jeszcze raz." }, !ok);
    }

    fn search(&self) {
        let Kind_::Share(s) = &self.kind else { return };
        let (q, mine) = (self.text(FIND).trim().to_string(), s.asked.get());
        if q.chars().count() < 2 {
            return self.show_found(s, vec![]);
        }
        let Some(api) = self.api.borrow().clone() else { return };
        self.background(
            move || api.get(&format!("people?q={}", encode(&q))),
            move |win, r| {
                let Kind_::Share(s) = &win.kind else { return };
                if s.asked.get() != mine {
                    return; // w tym czasie wpisano coś innego
                }
                match r {
                    Err(e) => win.fail(&e),
                    Ok(v) => {
                        let v = v.as_array().cloned().unwrap_or_default();
                        win.status(if v.is_empty() { "Nikt nie pasuje." } else { "" }, false);
                        win.show_found(s, v);
                    }
                }
            },
        );
    }

    fn show_found(&self, s: &Share, v: Vec<Value>) {
        self.fill(FOUND, v.iter().map(|p| format!("{}\n{}", p["name"].as_str().unwrap_or(""), p["email"].as_str().unwrap_or(""))));
        if v.len() == 1 {
            self.choose(FOUND, 0);
        }
        *s.found.borrow_mut() = v;
        self.layout();
    }

    fn send(&self, s: &Share) {
        let Some(who) = self.chosen(FOUND).and_then(|i| s.found.borrow().get(i).cloned()) else {
            return self.status(if s.found.borrow().is_empty() { "Wpisz co najmniej dwie litery imienia i wybierz osobę." } else { "Wybierz osobę z listy." }, true);
        };
        let paths = s.paths.borrow().clone();
        let perms = if s.dirs { s.perms.get() } else { s.perms.get() & !UPLOAD };
        self.status("Udostępniam…", false);
        self.call(
            move |a| {
                a.post("share", &json!({ "paths": paths, "user": who["id"], "perms": perms }))?;
                Ok((who_has(a, &paths)?.0, who))
            },
            |win, (have, who)| {
                let Kind_::Share(s) = &win.kind else { return };
                win.put(FIND, "");
                win.show_found(s, vec![]);
                win.show_access(have);
                win.status(&format!("Udostępniono: {}.", who["name"].as_str().unwrap_or("")), false);
            },
        );
    }

    fn show_versions(&self, v: Value, done: &str) {
        let Kind_::Versions(s) = &self.kind else { return };
        let items = v["items"].as_array().cloned().unwrap_or_default();
        self.put(NOTE, &format!("Poprzednie wersje są przechowywane {}.", plural(v["keep"].as_u64().unwrap_or(0) / DAY as u64, "dzień", "dni", "dni")));
        self.fill(LIST, items.iter().map(|x| {
            let now = if x["until"].is_null() { " – obecna" } else { "" };
            format!("{}{now}\n{} · {}", date(x["time"].as_i64().unwrap_or(0)), util::size(x["size"].as_u64().unwrap_or(0)), x["device"].as_str().unwrap_or(""))
        }));
        let old = items.iter().position(|x| !x["until"].is_null());
        self.status(if done.is_empty() && old.is_none() { "Ten plik nie ma jeszcze poprzednich wersji." } else { done }, false);
        self.choose(LIST, if done.is_empty() { old.unwrap_or(0) } else { 0 });
        *s.items.borrow_mut() = items;
        self.picked_version(s);
    }

    fn picked_version(&self, s: &Versions) {
        let x = self.chosen(LIST).and_then(|i| s.items.borrow().get(i).cloned());
        self.enable(SAVE_AS, x.is_some());
        self.enable(MAIN, x.is_some_and(|x| !x["until"].is_null()));
    }

    fn versions_command(&self, s: &Versions, id: i32, code: u32) {
        if (id, code) == (LIST, LBN_SELCHANGE) {
            return self.picked_version(s);
        }
        if ![BN_CLICKED, BN_DBLCLK].contains(&code) || ![MAIN, SAVE_AS].contains(&id) {
            return;
        }
        let Some(x) = self.chosen(LIST).and_then(|i| s.items.borrow().get(i).cloned()) else { return };
        let (rev, time) = (x["rev"].as_u64(), date(x["time"].as_i64().unwrap_or(0)));
        let file = s.file.clone();
        if id == SAVE_AS {
            let Some(to) = self.ask_place(&file, &time) else { return };
            let current = x["until"].is_null();
            self.status("Pobieram…", false);
            self.call(
                move |a| {
                    a.save(&a.path(&Remote::place(&file)?.1), rev.filter(|_| !current), &to)?;
                    Ok(to)
                },
                |win, to| {
                    win.status(&format!("Zapisano: {}", to.display()), false);
                    let Kind_::Versions(s) = &win.kind else { return };
                    win.picked_version(s);
                },
            );
        } else if !x["until"].is_null() {
            self.status("Przywracam…", false);
            self.call(
                move |a| {
                    let p = a.path(&Remote::place(&file)?.1);
                    a.post("restore", &json!({ "path": p, "rev": rev }))?;
                    a.get(&format!("versions?path={}", encode(&p)))
                },
                move |win, v| win.show_versions(v, &format!("Przywrócono wersję z {time}. Trafi na wszystkie urządzenia.")),
            );
        }
    }

    /// Pyta, gdzie zapisać wersję; podpowiada nazwę z datą, żeby nie zastąpić obecnego pliku.
    fn ask_place(&self, file: &Path, time: &str) -> Option<PathBuf> {
        let stem = file.file_stem()?.to_string_lossy().into_owned();
        let ext = file.extension().map_or(String::new(), |e| format!(".{}", e.to_string_lossy()));
        let mut b = [0u16; 1024];
        let given = wide(&format!("{stem} ({}){ext}", time.replace(':', ".").replace(',', "")));
        if given.len() <= b.len() {
            b[..given.len()].copy_from_slice(&given);
        }
        let dir = wide(&file.parent()?.to_string_lossy());
        unsafe {
            let mut o: OPENFILENAMEW = zeroed();
            o.lStructSize = size_of::<OPENFILENAMEW>() as u32;
            (o.hwndOwner, o.lpstrFile, o.nMaxFile, o.lpstrInitialDir) = (self.w, b.as_mut_ptr(), b.len() as u32, dir.as_ptr());
            o.Flags = OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST | OFN_EXPLORER;
            (GetSaveFileNameW(&mut o) != 0).then(|| PathBuf::from(String::from_utf16_lossy(&b[..b.iter().position(|c| *c == 0).unwrap_or(0)])))
        }
    }
}

/// Wysokość wiersza listy.
const ROW: i32 = 46;
const SS_NOPREFIX: u32 = 0x80;
const SS_ENDELLIPSIS: u32 = 0x4000;

fn is_image(p: &Path) -> bool {
    p.extension().is_some_and(|e| ["png", "jpg", "jpeg", "gif", "webp", "avif", "bmp", "ico"].iter().any(|x| e.eq_ignore_ascii_case(x)))
}

fn note(s: &Share) -> &'static str {
    let (p, link) = (s.perms.get(), s.link.get());
    if p & VIEW == 0 && p & UPLOAD != 0 {
        "Ta osoba doda pliki do folderu, ale nie zobaczy, co w nim jest."
    } else if p & (VIEW | DOWNLOAD) == VIEW {
        "Bez pobierania pliki widać tylko w przeglądarce. To, co widać na ekranie, da się jednak zawsze skopiować."
    } else if link {
        "Pliki zobaczy każdy, komu przekażesz adres."
    } else if s.dirs {
        "Folder pojawi się u tej osoby obok jej własnych, także na komputerze. Miejsce zajmuje tylko u Ciebie."
    } else {
        "Ta osoba znajdzie to w swoim panelu, pod listą plików."
    }
}

/// Osoby i linki, które obejmują dokładnie te pozycje, oraz nasze prawa do nich.
fn who_has(a: &Api, paths: &[String]) -> Result<(Vec<Value>, i64)> {
    let (shares, links) = (a.get("shares")?, a.get("links")?);
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let (mut have, mut limit) = (Vec::new(), ALL);
    for s in list(&shares) {
        let at = s["path"].as_str().unwrap_or("");
        if s["mine"] != true && paths.iter().any(|p| p == at || p.strip_prefix(at).is_some_and(|r| r.starts_with('/'))) {
            limit &= s["perms"].as_i64().unwrap_or(0);
        }
        if paths == [at] {
            have.extend(list(&s["guests"]).into_iter().map(|mut g| {
                g["share"] = s["id"].clone();
                g
            }));
        }
    }
    have.extend(list(&links).into_iter().filter(|l| {
        let items = list(&l["items"]);
        l["incoming"] != true && items.len() == paths.len() && paths.iter().all(|p| items.iter().any(|i| i["path"] == p.as_str()))
    }));
    Ok((have, limit))
}

unsafe extern "system" fn on_message(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let p = GetWindowLongPtrW(w, GWLP_USERDATA) as *const Win;
    if p.is_null() {
        return DefWindowProcW(w, msg, wp, lp);
    }
    let win = &*p;
    match msg {
        WM_ERASEBKGND => {
            let mut r = zeroed();
            GetClientRect(w, &mut r);
            FillRect(wp as HDC, &r, win.bg);
            1
        }
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT | WM_CTLCOLORLISTBOX => {
            let id = GetDlgCtrlID(lp as HWND);
            let field = msg != WM_CTLCOLORSTATIC || id == ADDRESS;
            SetTextColor(wp as HDC, match id {
                TITLE | WHO | RIGHTS => STEM,
                NOTE | DAYS_TEXT | PASS_TEXT => SOFT,
                STATUS if win.failed.get() => RED,
                _ if msg == WM_CTLCOLOREDIT => STEM,
                _ => INK,
            });
            SetBkColor(wp as HDC, if field { CARD } else { BG });
            (if field { win.card } else { win.bg }) as LRESULT
        }
        WM_DRAWITEM => {
            win.draw(&*(lp as *const DRAWITEMSTRUCT));
            1
        }
        WM_TIMER => {
            KillTimer(w, 1);
            win.search();
            0
        }
        WM_COMMAND => {
            let (mut id, code) = ((wp & 0xffff) as i32, (wp >> 16) as u32);
            // Enter na przycisku ma nacisnąć ten przycisk, a nie główny.
            if id == MAIN && lp == 0 {
                let f = GetDlgCtrlID(GetFocus());
                if win.checked(f).is_some() || [CLOSE, COPY_ONE, CHANGE, REVOKE, SAVE, MORE, SAVE_AS].contains(&f) {
                    id = f;
                }
                if IsWindowEnabled(win.item(id)) == 0 {
                    return 0;
                }
            }
            win.command(id, code);
            0
        }
        JOB => {
            let job = Box::from_raw(lp as *mut Job);
            job(win);
            0
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(w, GWLP_USERDATA, 0);
            let win = Box::from_raw(p as *mut Win);
            for h in [win.font, win.bold, win.small, win.bg, win.card] {
                DeleteObject(h);
            }
            DefWindowProcW(w, msg, wp, lp)
        }
        _ => DefWindowProcW(w, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rights_follow_each_other() {
        assert_eq!(toggle(0, EDIT), EDIT | VIEW | UPLOAD);
        assert_eq!(toggle(VIEW | DOWNLOAD | EDIT | UPLOAD, VIEW), UPLOAD);
        assert_eq!(toggle(VIEW | EDIT | UPLOAD, UPLOAD), VIEW);
        assert_eq!(rights(VIEW | DOWNLOAD | SHARE), "może wyświetlać, pobierać i udostępniać");
    }

    #[test]
    fn deadlines() {
        assert_eq!(deadline("", Some("3"), Some(9), 0).unwrap(), None);
        assert_eq!(deadline("3", Some("3"), Some(9), 0).unwrap(), Some(9));
        assert_eq!(deadline("3", Some("0"), Some(9), 5).unwrap(), Some(5 + 3 * DAY));
        assert!(deadline("0", None, None, 0).is_err());
        assert_eq!((plural(1, "dzień", "dni", "dni"), plural(22, "a", "b", "c"), plural(12, "a", "b", "c")), ("1 dzień".into(), "22 b".into(), "12 c".into()));
    }
}
