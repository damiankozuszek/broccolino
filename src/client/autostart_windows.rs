use super::super::registry::{self, wide, REG_SZ};
use super::*;
use std::ptr::null;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Console::*;
use windows_sys::Win32::System::DataExchange::COPYDATASTRUCT;
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

/// The class of the hidden window by which the program recognizes itself.
pub const WINDOW: &str = "BroccolinoTray";
pub const OPEN: u32 = WM_APP + 3;
const RUN: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";

pub(super) fn start_with_system(tray: Option<&Path>) -> Result<()> {
    let run: Vec<String> = tray.map(|t| format!("\"{}\"", t.display())).into_iter().collect();
    registry::write(RUN, "Broccolino", REG_SZ, &run)
}

pub(super) fn check_desktop() -> Result<()> {
    Ok(())
}

fn window() -> HWND {
    unsafe { FindWindowW(wide(WINDOW).as_ptr(), null()) }
}

pub fn running() -> bool {
    !window().is_null()
}

/// Passes an order to the running program; `false` when there is none.
pub fn ask(order: &Order) -> Result<bool> {
    let w = window();
    if w.is_null() {
        return Ok(false);
    }
    match order {
        Order::Open => drop(unsafe { PostMessageW(w, OPEN, 0, 0) }),
        Order::Stop => stop()?,
        Order::Window(verb, file) => {
            let text = wide(&file.to_string_lossy());
            let d = COPYDATASTRUCT { dwData: *verb, cbData: text.len() as u32 * 2, lpData: text.as_ptr() as *mut _ };
            unsafe {
                AllowSetForegroundWindow(ASFW_ANY); // another program opens the window, but it has to be on top
                SendMessageW(w, WM_COPYDATA, 0, &d as *const _ as LPARAM);
            }
        }
    }
    Ok(true)
}

/// Closes the running program and waits until it lets go of the folders.
pub fn stop() -> Result<()> {
    let w = window();
    if w.is_null() {
        return Ok(());
    }
    unsafe {
        let mut pid = 0;
        GetWindowThreadProcessId(w, &mut pid);
        let p = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        PostMessageW(w, WM_CLOSE, 0, 0);
        if !p.is_null() {
            let r = WaitForSingleObject(p, 10_000);
            CloseHandle(p);
            if r != WAIT_OBJECT_0 {
                bail!("Broccolino running in the background does not want to close; quit it from its icon");
            }
        }
    }
    Ok(())
}

pub(super) fn detach(c: &mut std::process::Command) {
    use std::os::windows::process::CommandExt;
    // The background program must not inherit our output: whoever waits for its end would wait forever.
    for h in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        unsafe { SetHandleInformation(GetStdHandle(h), HANDLE_FLAG_INHERIT, 0) };
    }
    c.creation_flags(CREATE_NEW_PROCESS_GROUP);
}
