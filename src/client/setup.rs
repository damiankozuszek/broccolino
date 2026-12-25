//! Okno, w którym łączy się komputer z serwerem. Zwykłe kontrolki Windows w barwach panelu.
use super::autostart::wide;
use super::*;
use std::mem::zeroed;
use std::ptr::{null, null_mut};
use std::sync::Mutex;
use windows_sys::Win32::Foundation::*;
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
const BG: u32 = rgb(11, 18, 13);
const CARD: u32 = rgb(18, 28, 21);
const INK: u32 = rgb(126, 224, 138);
const LEAF: u32 = rgb(95, 203, 112);
const STEM: u32 = rgb(197, 232, 165);
const RED: u32 = rgb(255, 123, 107);
const SERVER: i32 = 10;
const EMAIL: i32 = 11;
const DEVICE: i32 = 12;
const FOLDER: i32 = 13;
const PASSWORD: i32 = 14;
const KEEP: i32 = 15;
const BROWSE: i32 = 20;
const CONNECT: i32 = IDOK;
const STATUS: i32 = 21;
const CROWN: i32 = 22;
const FACE: i32 = 23;

const fn rgb(r: u32, g: u32, b: u32) -> u32 {
    r | g << 8 | b << 16
}

struct Look {
    font: HFONT,
    bg: HBRUSH,
    card: HBRUSH,
    failed: bool,
}

static ON_DONE: Mutex<Option<Box<dyn Fn(PathBuf) + Send>>> = Mutex::new(None);

/// Nazwa urządzenia bez znaków, których nie wolno użyć w nazwach plików konfliktów.
pub fn device_name(s: &str) -> String {
    s.trim().chars().map(|c| if c.is_alphanumeric() || c == '-' { c } else { '_' }).take(40).collect()
}

/// Sama nazwa albo adres IP oznacza zwykły port serwera.
fn server_address(s: &str) -> String {
    let s = s.trim().trim_start_matches("http://").trim_end_matches('/');
    if s.contains(':') { s.into() } else { format!("{s}:7420") }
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

/// Pokazuje okno albo przywołuje już otwarte. `done` dostaje połączony folder.
pub fn show(done: impl Fn(PathBuf) + Send + 'static) {
    unsafe {
        let class = wide(CLASS);
        let old = FindWindowW(class.as_ptr(), null());
        if !old.is_null() {
            SetForegroundWindow(old);
            return;
        }
        *ON_DONE.lock().unwrap() = Some(Box::new(done));
        let mut c: WNDCLASSW = zeroed();
        c.lpfnWndProc = Some(on_message);
        c.hInstance = GetModuleHandleW(null());
        c.lpszClassName = class.as_ptr();
        c.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
        c.hIcon = LoadIconW(c.hInstance, 1 as _);
        RegisterClassW(&c);
        let title = wide("Broccolino – połączenie z serwerem");
        let style = WS_CAPTION | WS_SYSMENU | WS_MINIMIZEBOX;
        let w = CreateWindowExW(0, class.as_ptr(), title.as_ptr(), style, CW_USEDEFAULT, CW_USEDEFAULT, 10, 10, null_mut(), null_mut(), c.hInstance, null());
        if w.is_null() {
            return;
        }
        build(w);
        ShowWindow(w, SW_SHOW);
        SetForegroundWindow(w);
        SetFocus(GetDlgItem(w, SERVER));
    }
}

/// Obsługa klawiszy Tab, Enter i Esc; wołane z pętli komunikatów programu.
pub fn dialog_message(m: &MSG) -> bool {
    unsafe {
        let w = FindWindowW(wide(CLASS).as_ptr(), null());
        !w.is_null() && IsDialogMessageW(w, m) != 0
    }
}

unsafe fn build(w: HWND) {
    let dpi = GetDpiForWindow(w).max(96) as i32;
    let px = |v: i32| v * dpi / 96;
    let mut r = RECT { left: 0, top: 0, right: px(500), bottom: px(568) };
    AdjustWindowRect(&mut r, WS_CAPTION | WS_SYSMENU, 0);
    let (width, height) = (r.right - r.left, r.bottom - r.top);
    let (x, y) = ((GetSystemMetrics(SM_CXSCREEN) - width) / 2, (GetSystemMetrics(SM_CYSCREEN) - height) / 2);
    SetWindowPos(w, null_mut(), x, y.max(0), width, height, SWP_NOZORDER);
    let face = wide("Consolas");
    let font = CreateFontW(-px(15), 0, 0, 0, FW_NORMAL as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, face.as_ptr());
    let look = Box::new(Look { font, bg: CreateSolidBrush(BG), card: CreateSolidBrush(CARD), failed: false });
    SetWindowLongPtrW(w, GWLP_USERDATA, Box::into_raw(look) as isize);
    let add = |class: &str, t: &str, style: u32, id: i32, x: i32, y: i32, cx: i32, cy: i32| {
        let h = CreateWindowExW(0, wide(class).as_ptr(), wide(t).as_ptr(), WS_CHILD | WS_VISIBLE | style, px(x), px(y), px(cx), px(cy), w, id as usize as HMENU, null_mut(), null());
        SendMessageW(h, WM_SETFONT, font as usize, 0);
        h
    };
    add("STATIC", "   .oOOOo.\n .oO0OOO0Oo.\n(O0OOO0OOO0O)", 0, CROWN, 24, 16, 120, 54);
    add("STATIC", " `~|     |~`\n  \\| ^ ^ |/\n   |  u  |\n   '-----'", 0, FACE, 24, 70, 120, 72);
    add("STATIC", "Wszystkie pliki z serwera pojawią się w Eksploratorze. Na dysk trafią dopiero te, które otworzysz albo wybierzesz jako dostępne zawsze.", 0, 1, 170, 34, 306, 100);
    let device = device_name(&std::env::var("COMPUTERNAME").unwrap_or_default());
    let home = std::env::var("USERPROFILE").map(PathBuf::from).unwrap_or_default().join("Broccolino");
    let mut y = 152;
    for (id, label, value, extra) in [
        (SERVER, "Adres serwera, np. 192.168.0.100", String::new(), 0),
        (EMAIL, "E-mail", String::new(), 0),
        (PASSWORD, "Hasło", String::new(), ES_PASSWORD as u32),
        (DEVICE, "Nazwa tego komputera", device, 0),
        (FOLDER, "Folder na tym komputerze", home.display().to_string(), 0),
    ] {
        add("STATIC", label, 0, 1, 24, y, 452, 20);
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
            let server = server_address(&server);
            let key = login(&server, &email, &password, &device)?;
            let cfg = Config { server, remote: "/".into(), device, key };
            if let Err(e) = init_virtual(&folder, &cfg, true).and_then(|_| set_keep_all(&folder, keep)) {
                forget(&cfg); // nieużywane urządzenie nie ma zostać na liście w panelu
                return Err(e);
            }
            anyhow::Ok(())
        })();
        let r = Box::new(r.map(|_| folder).map_err(|e| explain(&format!("{e:#}"))));
        PostMessageW(to as HWND, DONE, 0, Box::into_raw(r) as isize);
    });
}

unsafe fn draw_button(l: &Look, d: &DRAWITEMSTRUCT) {
    let main = d.CtlID == CONNECT as u32;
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
        WM_CTLCOLORSTATIC => {
            let ink = match GetDlgCtrlID(lp as HWND) {
                CROWN => LEAF,
                FACE => STEM,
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
            draw_button(l, &*(lp as *const DRAWITEMSTRUCT));
            1
        }
        WM_COMMAND => {
            match (wp & 0xffff) as i32 {
                CONNECT => connect(w),
                BROWSE => browse(w),
                IDCANCEL => drop(DestroyWindow(w)),
                _ => {}
            }
            0
        }
        DONE => {
            match *Box::from_raw(lp as *mut Result<PathBuf, String>) {
                Err(e) => {
                    EnableWindow(GetDlgItem(w, CONNECT), 1);
                    status(w, &e, true);
                }
                Ok(folder) => {
                    let done = ON_DONE.lock().unwrap().take();
                    DestroyWindow(w);
                    if let Some(f) = done {
                        f(folder);
                    }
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
        assert_eq!(super::server_address(" 192.168.0.100 "), "192.168.0.100:7420");
        assert_eq!(super::server_address("http://dom:9000/"), "dom:9000");
        assert_eq!(super::device_name("Mój komputer/1"), "Mój_komputer_1");
    }
}
