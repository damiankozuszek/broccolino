//! Konfiguracja: łączenie komputera z serwerem, ustawienia i odłączanie. Zwykłe kontrolki Windows w barwach panelu.
use super::autostart::wide;
use super::*;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::System::Com::CoTaskMemFree;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, SetFocus};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const CLASS: &str = "BroccolinoSetup";
const DONE: u32 = WM_APP + 10;
pub(super) const BG: u32 = rgb(11, 18, 13);
pub(super) const CARD: u32 = rgb(18, 28, 21);
pub(super) const INK: u32 = rgb(126, 224, 138);
pub(super) const LEAF: u32 = rgb(95, 203, 112);
pub(super) const STEM: u32 = rgb(197, 232, 165);
pub(super) const RED: u32 = rgb(255, 123, 107);
const SERVER: i32 = 10;
const EMAIL: i32 = 11;
const DEVICE: i32 = 12;
const FOLDER: i32 = 13;
const PASSWORD: i32 = 14;
const KEEP: i32 = 15;
const BROWSE: i32 = 20;
const CONNECT: i32 = IDOK;
const STATUS: i32 = 21;
/// Rysowany samodzielnie: SS_OWNERDRAW.
const FACE: i32 = 23;
const INTRO: i32 = 24;
const OPEN: i32 = 25;
const LOG: i32 = 26;
/// Nie 1, bo to numer przycisku „Połącz” (IDOK).
const LABEL: i32 = 27;

pub(super) const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | g << 8 | b << 16
}

/// Ciemny pasek tytułu, żeby okno było w jednym kolorze.
pub(super) unsafe fn dark(w: HWND) {
    let on = 1i32;
    DwmSetWindowAttribute(w, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, (&on as *const i32).cast(), 4);
}

struct Look {
    font: HFONT,
    bg: HBRUSH,
    card: HBRUSH,
    failed: bool,
    hooks: Hooks,
    /// Połączony folder, którego dotyczy okno.
    root: Option<PathBuf>,
}

/// Połączenie, które pokazuje okno.
pub struct Linked {
    pub root: PathBuf,
    pub server: String,
    pub email: String,
    pub device: String,
}

/// Co ma zrobić program w tle.
#[derive(Clone, Copy)]
pub struct Hooks {
    pub connected: fn(PathBuf),
    pub leave: fn(&Path),
    pub open: fn(&Path),
    pub log: fn(&Path),
}

/// Nazwa urządzenia bez znaków, których nie wolno użyć w nazwach plików konfliktów.
pub fn device_name(s: &str) -> String {
    s.trim().chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).take(40).collect()
}

/// Najczęstszy błąd prościej; reszta bez zmian.
fn explain(e: &str) -> String {
    if e.contains("brak połączenia") {
        "Nie można połączyć się z serwerem. Sprawdź adres i czy serwer działa.".into()
    } else {
        e.into()
    }
}

unsafe fn raw_text(w: HWND, id: i32) -> String {
    let mut b = [0u16; 2048];
    let n = GetDlgItemTextW(w, id, b.as_mut_ptr(), b.len() as i32);
    String::from_utf16_lossy(&b[..n as usize])
}

unsafe fn text(w: HWND, id: i32) -> String {
    raw_text(w, id).trim().to_string()
}

unsafe fn status(w: HWND, s: &str, failed: bool) {
    let l = GetWindowLongPtrW(w, GWLP_USERDATA) as *mut Look;
    if !l.is_null() {
        (*l).failed = failed;
    }
    SetDlgItemTextW(w, STATUS, wide(s).as_ptr());
    InvalidateRect(GetDlgItem(w, STATUS), null(), 1);
}

/// Pokazuje okno albo przywołuje już otwarte. Bez `linked` można się w nim połączyć.
pub fn show(linked: Option<Linked>, hooks: Hooks) {
    unsafe {
        let class = wide(CLASS);
        let old = FindWindowW(class.as_ptr(), null());
        if !old.is_null() {
            let l = GetWindowLongPtrW(old, GWLP_USERDATA) as *const Look;
            if l.is_null() || linked.is_none() || (*l).root.as_ref() == linked.as_ref().map(|x| &x.root) {
                ShowWindow(old, SW_RESTORE);
                SetForegroundWindow(old);
                return;
            }
            DestroyWindow(old);
        }
        let mut c: WNDCLASSW = zeroed();
        c.lpfnWndProc = Some(on_message);
        c.hInstance = GetModuleHandleW(null());
        c.lpszClassName = class.as_ptr();
        c.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        c.hIcon = LoadIconW(c.hInstance, 1 as _);
        RegisterClassW(&c);
        let title = wide("Broccolino – konfiguracja");
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let w = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), style, CW_USEDEFAULT, CW_USEDEFAULT, 10, 10, null_mut(), null_mut(), c.hInstance, null());
        if w.is_null() {
            return;
        }
        dark(w);
        build(w, hooks);
        if let Some(l) = &linked {
            show_linked(w, l);
        }
        ShowWindow(w, SW_SHOW);
        SetForegroundWindow(w);
        let empty = [SERVER, EMAIL, PASSWORD].into_iter().find(|id| raw_text(w, *id).is_empty());
        SetFocus(GetDlgItem(w, if linked.is_some() { OPEN } else { empty.unwrap_or(SERVER) }));
    }
}

/// Obsługa klawiszy Tab, Enter i Esc; wołane z pętli komunikatów programu.
pub fn dialog_message(m: &MSG) -> bool {
    unsafe {
        let w = FindWindowW(wide(CLASS).as_ptr(), null());
        !w.is_null() && IsDialogMessageW(w, m) != 0
    }
}

/// Połączone: pola tylko do odczytu, a zamiast „Połącz” jest „Odłącz”.
unsafe fn show_linked(w: HWND, l: &Linked) {
    let look = GetWindowLongPtrW(w, GWLP_USERDATA) as *mut Look;
    (*look).root = Some(l.root.clone());
    // Program nie zna już hasła: ma własny klucz. Kropki tylko pokazują, że było podane.
    for (id, t) in [(SERVER, l.server.as_str()), (EMAIL, &l.email), (PASSWORD, "**********"), (DEVICE, &l.device), (FOLDER, &l.root.display().to_string())] {
        SetDlgItemTextW(w, id, wide(t).as_ptr());
        SendDlgItemMessageW(w, id, EM_SETREADONLY, 1, 0);
        InvalidateRect(GetDlgItem(w, id), null(), 1);
    }
    SetDlgItemTextW(w, INTRO, wide("Ten komputer jest połączony z serwerem. Zmiany synchronizują się same, także po ponownym uruchomieniu komputera.").as_ptr());
    let virt = is_virtual(&l.root);
    CheckDlgButton(w, KEEP, if keeps_all(&l.root) { BST_CHECKED } else { BST_UNCHECKED });
    for (id, on) in [(BROWSE, false), (KEEP, virt), (OPEN, true), (LOG, true)] {
        ShowWindow(GetDlgItem(w, id), if on { SW_SHOW } else { SW_HIDE });
    }
    // Bez „Wybierz…” ścieżka folderu ma dla siebie cały wiersz.
    let px = |v: i32| v * GetDpiForWindow(w).max(96) as i32 / 96;
    SetWindowPos(GetDlgItem(w, FOLDER), null_mut(), 0, 0, px(452), px(26), SWP_NOMOVE | SWP_NOZORDER);
    SetDlgItemTextW(w, CONNECT, wide("Odłącz").as_ptr());
    EnableWindow(GetDlgItem(w, CONNECT), 1);
    InvalidateRect(GetDlgItem(w, CONNECT), null(), 1);
}

unsafe fn build(w: HWND, hooks: Hooks) {
    let dpi = GetDpiForWindow(w).max(96) as i32;
    let px = |v: i32| v * dpi / 96;
    let mut r = RECT { left: 0, top: 0, right: px(500), bottom: px(568) };
    AdjustWindowRect(&mut r, WS_CAPTION | WS_SYSMENU, 0);
    let (width, height) = (r.right - r.left, r.bottom - r.top);
    let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - width) / 2, (GetSystemMetrics(SM_CYSCREEN) - height) / 2);
    SetWindowPos(w, null_mut(), x, y.max(0), width, height, SWP_NOZORDER);
    let face = wide("Consolas");
    let font = CreateFontW(-px(15), 0, 0, 0, FW_NORMAL as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr());
    let look = Box::new(Look { font, bg: CreateSolidBrush(BG), card: CreateSolidBrush(CARD), failed: false, hooks, root: None });
    SetWindowLongPtrW(w, GWLP_USERDATA, Box::into_raw(look) as isize);
    let add = |class: &str, t: &str, style: u32, id: i32, x: i32, y: i32, cx: i32, cy: i32| {
        let h = CreateWindowExW(0, wide(class).as_ptr(), wide(t).as_ptr(), WS_CHILD | WS_VISIBLE | style, px(x), px(y), px(cx), px(cy), w, id as usize as HMENU, null_mut(), null());
        SendMessageW(h, WM_SETFONT, font as usize, 0);
        h
    };
    add("STATIC", "", 13, FACE, 32, 20, 112, 112);
    add("STATIC", "Wszystkie pliki z serwera pojawią się w Eksploratorze. Na dysk trafią dopiero te, które otworzysz albo wybierzesz jako dostępne zawsze.", 0, INTRO, 170, 34, 306, 100);
    let device = device_name(&std::env::var("COMPUTERNAME").unwrap_or_default());
    let home = std::env::var("USERPROFILE").map(PathBuf::from).unwrap_or_default().join("Broccolino");
    let (server, email) = super::autostart::last_login();
    let mut y = 152;
    for (id, label, value, extra) in [
        (SERVER, "Adres serwera, np. 192.168.1.10 albo pliki.example.com", server, 0),
        (EMAIL, "E-mail", email, 0),
        (PASSWORD, "Hasło", String::new(), ES_PASSWORD as u32),
        (DEVICE, "Nazwa tego komputera", device, 0),
        (FOLDER, "Folder na tym komputerze", home.display().to_string(), 0),
    ] {
        add("STATIC", label, 0, LABEL, 24, y, 452, 20);
        let cx = if id == FOLDER { 340 } else { 452 };
        let h = add("EDIT", &value, WS_TABSTOP | WS_BORDER | ES_AUTOHSCROLL as u32 | extra, id, 24, y + 20, cx, 26);
        SendMessageW(h, EM_SETLIMITTEXT, 1000, 0);
        y += 56;
    }
    let button = WS_TABSTOP | BS_OWNERDRAW as u32;
    add("BUTTON", "Wybierz…", button, BROWSE, 372, 396, 104, 26);
    let keep = add("BUTTON", " Trzymaj wszystko na tym komputerze", WS_TABSTOP | BS_AUTOCHECKBOX as u32, KEEP, 24, 438, 452, 24);
    SetWindowTheme(keep, wide("").as_ptr(), wide("").as_ptr()); // z motywem systemu napis byłby czarny
    add("STATIC", "", 0, STATUS, 24, 470, 452, 44);
    for (id, t, x, cx) in [(OPEN, "Otwórz folder", 24, 140), (LOG, "Dziennik", 174, 100)] {
        ShowWindow(add("BUTTON", t, button, id, x, 520, cx, 32), SW_HIDE);
    }
    add("BUTTON", "Połącz", button, CONNECT, 356, 520, 120, 32);
}

unsafe fn browse(w: HWND) {
    let title = wide("Wybierz miejsce; powstanie w nim folder Broccolino");
    let mut b: BROWSEINFOW = zeroed();
    (b.hwndOwner, b.lpszTitle, b.ulFlags) = (w, title.as_ptr(), BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE);
    let id = SHBrowseForFolderW(&b);
    if id.is_null() {
        return;
    }
    let mut p = [0u16; 260];
    if SHGetPathFromIDListW(id, p.as_mut_ptr()) != 0 {
        let n = p.iter().position(|c| *c == 0).unwrap_or(0);
        let p = PathBuf::from(String::from_utf16_lossy(&p[..n])).join("Broccolino");
        SetDlgItemTextW(w, FOLDER, wide(&p.display().to_string()).as_ptr());
    }
    CoTaskMemFree(id.cast());
}

unsafe fn connect(w: HWND) {
    let (server, email, password, device) = (text(w, SERVER), text(w, EMAIL), raw_text(w, PASSWORD), device_name(&text(w, DEVICE)));
    let (folder, keep) = (PathBuf::from(text(w, FOLDER)), IsDlgButtonChecked(w, KEEP) != 0);
    if [&server, &email, &password, &device].iter().any(|t| t.is_empty()) || !folder.is_absolute() {
        return status(w, "Uzupełnij wszystkie pola; folder musi mieć pełną ścieżkę.", true);
    }
    if std::fs::read_dir(&folder).is_ok_and(|mut d| d.next().is_some()) {
        let q = wide("Ten folder nie jest pusty. Wszystko, co w nim jest, zostanie wysłane na serwer i połączone z tamtejszymi plikami.\n\nPołączyć mimo to?");
        if MessageBoxW(w, q.as_ptr(), wide("Broccolino").as_ptr(), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) != IDYES {
            return;
        }
    }
    EnableWindow(GetDlgItem(w, CONNECT), 0);
    status(w, "Łączę z serwerem…", false);
    let to = w as isize;
    std::thread::spawn(move || {
        let r = (|| {
            std::fs::create_dir_all(&folder)?;
            if state_path(&folder).exists() && !half_left(&folder) {
                bail!("ten folder jest już połączony z serwerem");
            }
            let server = find_server(&server)?;
            let key = login(&server, &email, &password, &device)?;
            let cfg = Config { server, remote: "/".into(), device, key };
            if let Err(e) = init_virtual(&folder, &cfg, true).and_then(|_| set_keep_all(&folder, keep)) {
                forget(&cfg); // nieużywane urządzenie nie ma zostać na liście w panelu
                return Err(e);
            }
            let _ = super::autostart::remember(Some((&cfg.server, &email)));
            anyhow::Ok(Linked { root: folder, server: cfg.server, email, device: cfg.device })
        })();
        let r = Box::new(r.map_err(|e| explain(&format!("{e:#}"))));
        PostMessageW(to as HWND, DONE, 0, Box::into_raw(r) as isize);
    });
}

unsafe fn draw_button(l: &Look, d: &DRAWITEMSTRUCT) {
    let main = d.CtlID == CONNECT as u32 && l.root.is_none();
    let off = d.itemState & ODS_DISABLED != 0;
    let edge = CreateSolidBrush(if off { CARD } else { LEAF });
    let mut r = d.rcItem;
    FillRect(d.hDC, &r, if main && !off { edge } else { l.card });
    FrameRect(d.hDC, &r, edge);
    DeleteObject(edge);
    SelectObject(d.hDC, l.font);
    SetBkMode(d.hDC, TRANSPARENT as i32);
    SetTextColor(d.hDC, if main && !off { BG } else { INK });
    let mut t = [0u16; 32];
    let n = GetWindowTextW(d.hwndItem, t.as_mut_ptr(), 32);
    DrawTextW(d.hDC, t.as_ptr(), n, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
    if d.itemState & ODS_FOCUS != 0 {
        InflateRect(&mut r, -3, -3);
        DrawFocusRect(d.hDC, &r);
    }
}

unsafe extern "system" fn on_message(w: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let look = GetWindowLongPtrW(w, GWLP_USERDATA) as *mut Look;
    if look.is_null() {
        return DefWindowProcW(w, msg, wp, lp);
    }
    let l = &*look;
    match msg {
        WM_ERASEBKGND => {
            let mut r = zeroed();
            GetClientRect(w, &mut r);
            FillRect(wp as HDC, &r, l.bg);
            1
        }
        // Pola tylko do odczytu też przychodzą tutaj.
        WM_CTLCOLORSTATIC if (SERVER..=PASSWORD).contains(&GetDlgCtrlID(lp as HWND)) => {
            SetTextColor(wp as HDC, INK);
            SetBkColor(wp as HDC, CARD);
            l.card as LRESULT
        }
        WM_CTLCOLORSTATIC => {
            let ink = match GetDlgCtrlID(lp as HWND) {
                STATUS if l.failed => RED,
                _ => INK,
            };
            SetTextColor(wp as HDC, ink);
            SetBkColor(wp as HDC, BG);
            l.bg as LRESULT
        }
        WM_CTLCOLOREDIT => {
            SetTextColor(wp as HDC, STEM);
            SetBkColor(wp as HDC, CARD);
            l.card as LRESULT
        }
        WM_DRAWITEM => {
            let d = &*(lp as *const DRAWITEMSTRUCT);
            if d.CtlID as i32 == FACE {
                FillRect(d.hDC, &d.rcItem, l.bg);
                super::traymenu::picture(d.hDC, &crate::broccoli::icon(96), d.rcItem.left, d.rcItem.top, d.rcItem.right - d.rcItem.left);
            } else {
                draw_button(l, d);
            }
            1
        }
        WM_COMMAND => {
            // Kopia, bo wywołane tu funkcje obsługują kolejne komunikaty okna.
            let (hooks, root) = (l.hooks, l.root.clone());
            match ((wp & 0xffff) as i32, root) {
                (CONNECT, Some(r)) => (hooks.leave)(&r),
                (OPEN, Some(r)) => (hooks.open)(&r),
                (LOG, Some(r)) => (hooks.log)(&r),
                (KEEP, Some(r)) => {
                    let on = IsDlgButtonChecked(w, KEEP) != 0;
                    match set_keep_all(&r, on) {
                        Ok(()) if on => status(w, "Wszystkie pliki pobiorą się na ten komputer.", false),
                        Ok(()) => status(w, "Pobrane pliki zostają na dysku; nowe pobiorą się przy otwarciu.", false),
                        Err(e) => {
                            CheckDlgButton(w, KEEP, if on { BST_UNCHECKED } else { BST_CHECKED });
                            status(w, &format!("Nie udało się zmienić ustawienia: {e:#}"), true)
                        }
                    }
                }
                (CONNECT, None) => connect(w),
                (BROWSE, None) => browse(w),
                (IDCANCEL, _) => drop(DestroyWindow(w)),
                _ => {}
            }
            0
        }
        DONE => {
            match *Box::from_raw(lp as *mut Result<Linked, String>) {
                Err(e) => {
                    EnableWindow(GetDlgItem(w, CONNECT), 1);
                    status(w, &e, true);
                }
                Ok(linked) => {
                    let done = l.hooks.connected;
                    show_linked(w, &linked);
                    status(w, "Połączono. Pliki z serwera pojawiają się w folderze.", false);
                    done(linked.root);
                }
            }
            0
        }
        WM_CLOSE => {
            DestroyWindow(w);
            0
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(w, GWLP_USERDATA, 0);
            let l = Box::from_raw(look);
            DeleteObject(l.font);
            DeleteObject(l.bg);
            DeleteObject(l.card);
            DefWindowProcW(w, msg, wp, lp)
        }
        _ => DefWindowProcW(w, msg, wp, lp),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn typed_values_are_tidied() {
        assert_eq!(super::device_name("Mój komputer/1"), "Mój_komputer_1");
    }
}
