//! The menu of the icon in the notification area of Windows, drawn like the account menu in the panel.
use super::service::{used, Command, Mood, Row};
use super::{look, theme};
use crate::client::registry::wide;
use std::cell::RefCell;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const fn rgb(r: u8, g: u8, b: u8) -> u32 {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

const fn of(c: egui::Color32) -> u32 {
    rgb(c.r(), c.g(), c.b())
}

const RED: u32 = of(theme::RED);
const AMBER: u32 = of(theme::AMBER);
const WIDTH: i32 = 290;

struct View {
    rows: Vec<Row>,
    dpi: i32,
    font: HFONT,
    bold: HFONT,
    small: HFONT,
}

impl View {
    unsafe fn new(rows: Vec<Row>, dpi: i32) -> View {
        let font = |h: i32, weight: u32| CreateFontW(-h * dpi / 96, 0, 0, 0, weight as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide("Consolas").as_ptr());
        View { rows, dpi, font: font(15, FW_NORMAL), bold: font(15, FW_BOLD), small: font(13, FW_NORMAL) }
    }
}

thread_local!(static VIEW: RefCell<Option<View>> = const { RefCell::new(None) });

/// Draws a picture in a square with sides of `side`, on the background `under`.
unsafe fn picture(dc: HDC, p: &crate::broccoli::Picture, x: i32, y: i32, side: i32, under: egui::Color32) {
    let small = (p.side > 32).then(|| p.resized(side as usize)); // a photograph
    let p = small.as_ref().unwrap_or(p);
    let n = p.side as i32;
    let at = |i: i32| i * side / n;
    for (i, c) in p.cells.iter().enumerate() {
        if c[3] > 0 {
            let (cx, cy) = (i as i32 % n, i as i32 / n);
            let color = under.blend(egui::Color32::from_rgba_unmultiplied(c[0], c[1], c[2], c[3]));
            fill(dc, RECT { left: x + at(cx), top: y + at(cy), right: x + at(cx + 1), bottom: y + at(cy + 1) }, of(color));
        }
    }
}

/// Shows the menu at the cursor and gives the chosen command.
pub unsafe fn track(w: HWND, rows: Vec<Row>) -> Option<Command> {
    let mut at: POINT = zeroed();
    GetCursorPos(&mut at);
    // The window of the program lies on the main screen; the menu gets its scale.
    let dpi = GetDpiForWindow(w).max(96) as i32;
    let v = View::new(rows, dpi);
    let (fonts, back) = ([v.font, v.bold, v.small], CreateSolidBrush(of(theme::raised())));
    let m = CreatePopupMenu();
    for (i, r) in v.rows.iter().enumerate() {
        let (id, state, text) = match r {
            Row::Item(_, t) => (i + 1, MFS_ENABLED, t.clone()),
            Row::Account(a) => (0, MFS_DISABLED, format!("{}, {}", a.name, a.email)),
            Row::Status(_, t) => (0, MFS_DISABLED, t.clone()),
            Row::Line => (0, MFS_DISABLED, String::new()),
        };
        // The system does not draw the text, but a screen reader reads it.
        let mut text = wide(&text);
        let mut d: MENUITEMINFOW = zeroed();
        d.cbSize = size_of::<MENUITEMINFOW>() as u32;
        (d.fMask, d.fType, d.fState) = (MIIM_FTYPE | MIIM_ID | MIIM_STATE | MIIM_DATA | MIIM_STRING, MFT_OWNERDRAW, state);
        (d.wID, d.dwItemData, d.dwTypeData, d.cch) = (id as u32, i, text.as_mut_ptr(), text.len() as u32 - 1);
        if matches!(r, Row::Line) {
            d.fType |= MFT_SEPARATOR;
        }
        InsertMenuItemW(m, i as u32, 1, &d);
    }
    let mut info: MENUINFO = zeroed();
    (info.cbSize, info.fMask, info.dwStyle, info.hbrBack) = (size_of::<MENUINFO>() as u32, MIM_BACKGROUND | MIM_STYLE, MNS_NOCHECK, back);
    SetMenuInfo(m, &info);
    VIEW.with(|x| *x.borrow_mut() = Some(v));
    SetForegroundWindow(w); // otherwise the menu would not disappear after a click beside it
    let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, 0, w, null()) as usize;
    PostMessageW(w, WM_NULL, 0, 0);
    DestroyMenu(m);
    let chosen = VIEW.with(|x| x.borrow_mut().take()).and_then(|v| match v.rows.get(id.wrapping_sub(1)) {
        Some(Row::Item(c, _)) => Some(*c),
        _ => None,
    });
    for f in fonts {
        DeleteObject(f);
    }
    DeleteObject(back);
    chosen
}

unsafe fn put(dc: HDC, font: HFONT, color: u32, text: &str, r: &mut RECT, how: u32) {
    SelectObject(dc, font);
    SetTextColor(dc, color);
    DrawTextW(dc, wide(text).as_ptr(), -1, r, how | DT_NOPREFIX);
}

unsafe fn fill(dc: HDC, r: RECT, color: u32) {
    let b = CreateSolidBrush(color);
    FillRect(dc, &r, b);
    DeleteObject(b);
}

/// Handles WM_MEASUREITEM.
pub unsafe fn measure(d: &mut MEASUREITEMSTRUCT) {
    VIEW.with(|v| {
        let v = v.borrow();
        let Some(v) = v.as_ref() else { return };
        let px = |n: i32| n * v.dpi / 96;
        let h = match v.rows.get(d.itemData) {
            Some(Row::Account(a)) => px(if a.limit.is_some() { 100 } else { 88 }),
            Some(Row::Status(_, t)) => {
                let dc = GetDC(null_mut());
                let mut r = RECT { left: 0, top: 0, right: px(WIDTH - 44), bottom: 0 };
                let old = SelectObject(dc, v.small);
                put(dc, v.small, 0, t, &mut r, DT_CALCRECT | DT_WORDBREAK);
                SelectObject(dc, old);
                ReleaseDC(null_mut(), dc);
                r.bottom.min(px(90)) + px(12)
            }
            Some(Row::Item(..)) => px(32),
            _ => px(9),
        };
        (d.itemWidth, d.itemHeight) = (px(WIDTH) as u32, h as u32);
    })
}

/// Handles WM_DRAWITEM.
pub unsafe fn draw(d: &DRAWITEMSTRUCT) {
    VIEW.with(|v| {
        let v = v.borrow();
        let Some(v) = v.as_ref() else { return };
        let (dc, r, px) = (d.hDC, d.rcItem, |n: i32| n * v.dpi / 96);
        let saved = SaveDC(dc);
        fill(dc, r, of(theme::raised()));
        SetBkMode(dc, TRANSPARENT as i32);
        let one = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
        let bar = |top: i32, h: i32| RECT { left: r.left + px(68), top: r.top + px(top), right: r.right - px(12), bottom: r.top + px(top + h) };
        match v.rows.get(d.itemData) {
            Some(Row::Account(a)) => {
                let tile = RECT { left: r.left + px(12), top: r.top + px(12), right: r.left + px(56), bottom: r.top + px(56) };
                fill(dc, tile, of(theme::card()));
                picture(dc, &look::avatar(&a.avatar), tile.left + px(6), tile.top + px(6), px(32), theme::card());
                put(dc, v.bold, of(theme::stem()), &a.name, &mut bar(12, 22), one);
                put(dc, v.small, of(theme::soft()), &a.email, &mut bar(34, 20), one);
                put(dc, v.small, of(theme::ink()), &used(a), &mut bar(58, 20), one);
                if let Some(l) = a.limit {
                    let mut b = bar(82, 6);
                    fill(dc, b, of(theme::line()));
                    let part = if l == 0 { 1.0 } else { (a.used as f64 / l as f64).min(1.0) };
                    b.right = b.left + ((b.right - b.left) as f64 * part) as i32;
                    fill(dc, b, if part >= 0.95 { RED } else { of(theme::leaf()) });
                }
            }
            Some(Row::Status(mood, t)) => {
                let color = [of(theme::leaf()), AMBER, RED][*mood as usize];
                let (x, y, s) = (r.left + px(14), r.top + px(11), px(8));
                let b = CreateSolidBrush(color);
                SelectObject(dc, b);
                SelectObject(dc, GetStockObject(NULL_PEN));
                Ellipse(dc, x, y, x + s + 1, y + s + 1);
                SelectObject(dc, GetStockObject(NULL_BRUSH));
                DeleteObject(b);
                let mut t_at = RECT { left: r.left + px(32), top: r.top + px(6), right: r.right - px(12), bottom: r.bottom - px(6) };
                put(dc, v.small, if *mood == Mood::Bad { RED } else { of(theme::soft()) }, t, &mut t_at, DT_WORDBREAK | DT_END_ELLIPSIS);
            }
            Some(Row::Item(_, t)) => {
                let on = d.itemState & ODS_SELECTED != 0;
                if on {
                    fill(dc, RECT { left: r.left + px(4), right: r.right - px(4), ..r }, of(theme::line()));
                }
                let mut at = RECT { left: r.left + px(14), right: r.right - px(12), ..r };
                put(dc, v.font, if on { of(theme::stem()) } else { of(theme::ink()) }, t, &mut at, one);
            }
            _ => fill(dc, RECT { left: r.left + px(8), top: r.top + px(4), right: r.right - px(8), bottom: r.top + px(4) + 1 }, of(theme::line())),
        }
        RestoreDC(dc, saved);
        // Otherwise the system would draw a separating line of its own.
        ExcludeClipRect(dc, r.left, r.top, r.right, r.bottom);
    });
}

/// Draws the whole menu, with the item `on` under the mouse: the width and the pixels as 0x00RRGGBB.
#[cfg(test)]
pub fn sketch(rows: Vec<Row>, on: usize) -> (usize, Vec<u32>) {
    unsafe {
        let n = rows.len();
        VIEW.with(|x| *x.borrow_mut() = Some(View::new(rows, 144)));
        let sizes: Vec<(i32, i32)> = (0..n).map(|i| {
            let mut d: MEASUREITEMSTRUCT = zeroed();
            d.itemData = i;
            measure(&mut d);
            (d.itemWidth as i32, d.itemHeight as i32)
        }).collect();
        let (w, h) = (sizes[0].0, sizes.iter().map(|s| s.1).sum::<i32>());
        let mut info: BITMAPINFO = zeroed();
        info.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: w, biHeight: -h, biPlanes: 1, biBitCount: 32, ..zeroed() };
        let (dc, mut bits) = (CreateCompatibleDC(null_mut()), null_mut());
        let b = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
        assert!(!b.is_null());
        let old = SelectObject(dc, b);
        let mut top = 0;
        for (i, s) in sizes.iter().enumerate() {
            let mut d: DRAWITEMSTRUCT = zeroed();
            (d.hDC, d.itemData, d.rcItem) = (dc, i, RECT { left: 0, top, right: w, bottom: top + s.1 });
            d.itemState = if i == on { ODS_SELECTED } else { 0 };
            draw(&d);
            top += s.1;
        }
        GdiFlush();
        let px = std::slice::from_raw_parts(bits as *const u32, (w * h) as usize).iter().map(|p| p & 0xffffff).collect();
        SelectObject(dc, old);
        DeleteObject(b);
        DeleteDC(dc);
        let v = VIEW.with(|x| x.borrow_mut().take()).unwrap();
        for f in [v.font, v.bold, v.small] {
            DeleteObject(f);
        }
        (w as usize, px)
    }
}
