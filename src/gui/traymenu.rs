//! The menu of the icon in the notification area of Windows, drawn like the account menu in the panel.
use super::service::{used, Command, Mood, Row};
use super::theme;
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

const CARD: u32 = of(theme::CARD);
const RAISED: u32 = of(theme::RAISED);
const HOVER: u32 = of(theme::LINE);
const LINE: u32 = of(theme::LINE);
const INK: u32 = of(theme::INK);
const LEAF: u32 = of(theme::LEAF);
const STEM: u32 = of(theme::STEM);
const SOFT: u32 = of(theme::SOFT);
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

thread_local!(static VIEW: RefCell<Option<View>> = const { RefCell::new(None) });

/// Draws a broccoli in a square with sides of `side`.
unsafe fn picture(dc: HDC, p: &crate::broccoli::Picture, x: i32, y: i32, side: i32) {
    let n = p.side as i32;
    let at = |i: i32| i * side / n;
    for (i, c) in p.cells.iter().enumerate() {
        if let Some([r, g, b]) = *c {
            let (cx, cy) = (i as i32 % n, i as i32 / n);
            fill(dc, RECT { left: x + at(cx), top: y + at(cy), right: x + at(cx + 1), bottom: y + at(cy + 1) }, rgb(r, g, b));
        }
    }
}

/// Shows the menu at the cursor and gives the chosen command.
pub unsafe fn track(w: HWND, rows: Vec<Row>) -> Option<Command> {
    let mut at: POINT = zeroed();
    GetCursorPos(&mut at);
    // The window of the program lies on the main screen; the menu gets its scale.
    let dpi = GetDpiForWindow(w).max(96) as i32;
    let font = |h: i32, weight: u32| CreateFontW(-h * dpi / 96, 0, 0, 0, weight as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide("Consolas").as_ptr());
    let v = View { rows, dpi, font: font(15, FW_NORMAL), bold: font(15, FW_BOLD), small: font(13, FW_NORMAL) };
    let (fonts, back) = ([v.font, v.bold, v.small], CreateSolidBrush(RAISED));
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
        fill(dc, r, RAISED);
        SetBkMode(dc, TRANSPARENT as i32);
        let one = DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS;
        let bar = |top: i32, h: i32| RECT { left: r.left + px(68), top: r.top + px(top), right: r.right - px(12), bottom: r.top + px(top + h) };
        match v.rows.get(d.itemData) {
            Some(Row::Account(a)) => {
                let tile = RECT { left: r.left + px(12), top: r.top + px(12), right: r.left + px(56), bottom: r.top + px(56) };
                fill(dc, tile, CARD);
                picture(dc, &crate::broccoli::avatar(&a.avatar), tile.left + px(6), tile.top + px(6), px(32));
                put(dc, v.bold, STEM, &a.name, &mut bar(12, 22), one);
                put(dc, v.small, SOFT, &a.email, &mut bar(34, 20), one);
                put(dc, v.small, INK, &used(a), &mut bar(58, 20), one);
                if let Some(l) = a.limit {
                    let mut b = bar(82, 6);
                    fill(dc, b, LINE);
                    let part = if l == 0 { 1.0 } else { (a.used as f64 / l as f64).min(1.0) };
                    b.right = b.left + ((b.right - b.left) as f64 * part) as i32;
                    fill(dc, b, if part >= 0.95 { RED } else { LEAF });
                }
            }
            Some(Row::Status(mood, t)) => {
                let color = [LEAF, AMBER, RED][*mood as usize];
                let (x, y, s) = (r.left + px(14), r.top + px(11), px(8));
                let b = CreateSolidBrush(color);
                SelectObject(dc, b);
                SelectObject(dc, GetStockObject(NULL_PEN));
                Ellipse(dc, x, y, x + s + 1, y + s + 1);
                SelectObject(dc, GetStockObject(NULL_BRUSH));
                DeleteObject(b);
                let mut t_at = RECT { left: r.left + px(32), top: r.top + px(6), right: r.right - px(12), bottom: r.bottom - px(6) };
                put(dc, v.small, if *mood == Mood::Bad { RED } else { SOFT }, t, &mut t_at, DT_WORDBREAK | DT_END_ELLIPSIS);
            }
            Some(Row::Item(_, t)) => {
                let on = d.itemState & ODS_SELECTED != 0;
                if on {
                    fill(dc, RECT { left: r.left + px(4), right: r.right - px(4), ..r }, HOVER);
                }
                let mut at = RECT { left: r.left + px(14), right: r.right - px(12), ..r };
                put(dc, v.font, if on { STEM } else { INK }, t, &mut at, one);
            }
            _ => fill(dc, RECT { left: r.left + px(8), top: r.top + px(4), right: r.right - px(8), bottom: r.top + px(4) + 1 }, LINE),
        }
        RestoreDC(dc, saved);
        // Otherwise the system would draw a separating line of its own.
        ExcludeClipRect(dc, r.left, r.top, r.right, r.bottom);
    });
}
