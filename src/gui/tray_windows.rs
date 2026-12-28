//! The icon in the notification area of Windows. It has a hidden window in a thread of its own: an open menu stops
//! that thread, and the other windows have to go on working.
use super::service::{command, left, next_note, obey, picture, rows, summary};
use super::{send, traymenu, Event};
use crate::client::autostart::{Order, OPEN, VERBS, WINDOW};
use crate::client::registry::wide;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicU32, AtomicUsize, Ordering::Relaxed};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{DRAWITEMSTRUCT, MEASUREITEMSTRUCT};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const ON_ICON: u32 = WM_APP + 1;
const REFRESH: u32 = WM_APP + 2;
const BYE: u32 = WM_APP + 4;

static TASKBAR: AtomicU32 = AtomicU32::new(0);

pub struct Tray {
    window: isize,
}

impl Tray {
    pub fn new() -> Tray {
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || unsafe {
            let class = wide(WINDOW);
            let mut c: WNDCLASSW = zeroed();
            c.lpfnWndProc = Some(on_message);
            c.hInstance = GetModuleHandleW(null());
            c.lpszClassName = class.as_ptr();
            RegisterClassW(&c);
            TASKBAR.store(RegisterWindowMessageW(wide("TaskbarCreated").as_ptr()), Relaxed);
            let w = CreateWindowExW(0, class.as_ptr(), class.as_ptr(), 0, 0, 0, 0, 0, null_mut(), null_mut(), c.hInstance, null());
            let _ = tx.send(w as isize);
            if w.is_null() {
                return;
            }
            update(w, NIM_ADD);
            SetTimer(w, 1, 2000, None);
            let mut m: MSG = zeroed();
            while GetMessageW(&mut m, null_mut(), 0, 0) > 0 {
                TranslateMessage(&m);
                DispatchMessageW(&m);
            }
        });
        Tray { window: rx.recv().unwrap_or(0) }
    }

    pub fn refresh(&mut self) {
        unsafe { PostMessageW(self.window as HWND, REFRESH, 0, 0) };
    }
}

impl Drop for Tray {
    /// Without this the icon would stay until the mouse goes over it.
    fn drop(&mut self) {
        unsafe { SendMessageW(self.window as HWND, BYE, 0, 0) };
    }
}

unsafe fn icon(dot: Option<[u8; 3]>) -> HICON {
    let size = GetSystemMetrics(SM_CXSMICON).clamp(16, 64) as usize;
    let b = crate::broccoli::icon_resource(size, &picture(size, dot));
    CreateIconFromResourceEx(b.as_ptr(), b.len() as u32, 1, 0x30000, size as i32, size as i32, 0)
}

fn copy(to: &mut [u16], s: &str) {
    let v: Vec<u16> = s.encode_utf16().take(to.len() - 1).collect();
    to[..v.len()].copy_from_slice(&v);
}

unsafe fn update(w: HWND, action: NOTIFY_ICON_MESSAGE) {
    let (dot, tip) = summary();
    let mut d: NOTIFYICONDATAW = zeroed();
    d.cbSize = size_of::<NOTIFYICONDATAW>() as u32;
    (d.hWnd, d.uID, d.uFlags, d.uCallbackMessage) = (w, 1, NIF_MESSAGE | NIF_ICON | NIF_TIP, ON_ICON);
    d.hIcon = icon(dot);
    copy(&mut d.szTip, &tip);
    if let Some(n) = next_note() {
        d.uFlags |= NIF_INFO;
        d.dwInfoFlags = NIIF_USER;
        copy(&mut d.szInfoTitle, &super::look::name());
        copy(&mut d.szInfo, &n);
    }
    if Shell_NotifyIconW(action, &d) == 0 && action == NIM_MODIFY {
        // e.g. the taskbar was not ready yet when the system was starting
        Shell_NotifyIconW(NIM_ADD, &d);
    }
    DestroyIcon(d.hIcon);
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
                obey(Order::Window(d.dwData, t.into()));
            }
            return 1;
        }
        ON_ICON if [WM_LBUTTONUP, WM_RBUTTONUP].contains(&(lp as u32)) => {
            if let Some(c) = traymenu::track(w, rows()) {
                command(c);
            }
        }
        REFRESH => update(w, NIM_MODIFY),
        WM_TIMER => {
            static SHOWN: AtomicUsize = AtomicUsize::new(0);
            let left = left();
            if SHOWN.swap(left, Relaxed) != left {
                update(w, NIM_MODIFY);
            }
        }
        OPEN => obey(Order::Open),
        WM_CLOSE => send(Event::Quit),
        BYE => {
            let mut d: NOTIFYICONDATAW = zeroed();
            (d.cbSize, d.hWnd, d.uID) = (size_of::<NOTIFYICONDATAW>() as u32, w, 1);
            Shell_NotifyIconW(NIM_DELETE, &d);
        }
        m if m == TASKBAR.load(Relaxed) && m != 0 => update(w, NIM_ADD), // Explorer has started again
        _ => return DefWindowProcW(w, msg, wp, lp),
    }
    0
}
