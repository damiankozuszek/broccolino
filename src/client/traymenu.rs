//! Menu ikony przy zegarze, rysowane tak jak menu konta w panelu.
use super::autostart::wide;
use super::remote::Account;
use super::setup::{rgb, CARD, INK, LEAF, RED, STEM};
use crate::util::size;
use std::cell::RefCell;
use std::mem::{size_of, zeroed};
use std::ptr::{null, null_mut};
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::Graphics::Gdi::*;
use windows_sys::Win32::UI::Controls::*;
use windows_sys::Win32::UI::HiDpi::GetDpiForWindow;
use windows_sys::Win32::UI::WindowsAndMessaging::*;

const RAISED: u32 = rgb(22, 35, 26);
const HOVER: u32 = rgb(38, 56, 43);
const SOFT: u32 = rgb(143, 178, 150);
const LINE: u32 = rgb(38, 56, 43);
const AMBER: u32 = rgb(255, 179, 0);
const WIDTH: i32 = 290;

#[derive(Clone, Copy, PartialEq)]
pub enum Mood {
    Fine,
    Busy,
    Bad,
}

pub enum Row {
    Account(Account),
    /// Stan synchronizacji; długi zajmuje kilka wierszy.
    Status(Mood, String),
    Item(usize, String),
    Line,
}

struct View {
    rows: Vec<Row>,
    dpi: i32,
    font: HFONT,
    bold: HFONT,
    small: HFONT,
}

thread_local!(static VIEW: RefCell<Option<View>> = const { RefCell::new(None) });

/// Kolory pikseli awatara: ten sam rysunek co `avatar()` w panelu.
pub fn avatar(seed: &str) -> Vec<(i32, i32, u32)> {
    let mut b: Vec<u8> = (0..12).map(|i| seed.get(i * 2..i * 2 + 2).and_then(|s| u8::from_str_radix(s, 16).ok()).unwrap_or(0)).collect();
    b.resize(12, 0);
    let bit = |i: usize| (b[i >> 3] >> (i & 7) & 1) as usize;
    const LOOKS: [[u32; 3]; 6] = [
        [rgb(0x8b, 0xe2, 0x8f), rgb(0x3f, 0xae, 0x55), rgb(0x23, 0x7a, 0x3b)],
        [rgb(0xd3, 0xe8, 0x6b), rgb(0x9d, 0xbf, 0x2f), rgb(0x6a, 0x8a, 0x1c)],
        [rgb(0x7f, 0xe0, 0xcf), rgb(0x2f, 0xa7, 0x93), rgb(0x1b, 0x74, 0x66)],
        [rgb(0xc9, 0xa2, 0xf2), rgb(0x8f, 0x5f, 0xc9), rgb(0x64, 0x3a, 0x99)],
        [rgb(0xf6, 0xd8, 0x73), rgb(0xd9, 0xa9, 0x2c), rgb(0xa3, 0x79, 0x12)],
        [rgb(0xf7, 0xa5, 0x8c), rgb(0xdd, 0x6a, 0x4c), rgb(0xa9, 0x45, 0x2c)],
    ];
    let [a, m, c] = LOOKS[b[11] as usize % 6];
    let (stem, eye) = (rgb(0xc5, 0xdb, 0xa0), rgb(0x14, 0x25, 0x1a));
    let (mut out, mut n) = (Vec::new(), 0);
    for (y, from) in [3, 2, 1, 1, 1, 2].into_iter().enumerate() {
        for x in from..=4 {
            let shade = bit(n) + 2 * bit(n + 1);
            n += 2;
            if x == from && y != 5 && shade == 0 {
                continue;
            }
            let k = [m, a, m, c][shade];
            out.extend([(x, y as i32 + 1, k), (9 - x, y as i32 + 1, k)]);
        }
    }
    out.extend((7..=9).flat_map(|y| (2..=7).map(move |x| (x, y, stem))));
    out.extend([(3, 8, eye), (6, 8, eye)]);
    match b[10] % 3 {
        1 => out.extend([(3, 7, eye), (6, 7, eye)]),
        2 => out.extend([(4, 9, eye), (5, 9, eye)]),
        _ => {}
    }
    out
}

/// Pokazuje menu przy kursorze i zwraca wybraną pozycję albo 0.
pub unsafe fn track(w: HWND, rows: Vec<Row>) -> usize {
    let mut at: POINT = zeroed();
    GetCursorPos(&mut at);
    // Okno programu leży na głównym ekranie; menu dostaje jego skalę.
    let dpi = GetDpiForWindow(w).max(96) as i32;
    let font = |h: i32, weight: u32| CreateFontW(-h * dpi / 96, 0, 0, 0, weight as i32, 0, 0, 0, DEFAULT_CHARSET as u32, 0, 0, CLEARTYPE_QUALITY as u32, 0, wide("Consolas").as_ptr());
    let v = View { rows, dpi, font: font(15, FW_NORMAL), bold: font(15, FW_BOLD), small: font(13, FW_NORMAL) };
    let (fonts, back) = ([v.font, v.bold, v.small], CreateSolidBrush(RAISED));
    let m = CreatePopupMenu();
    for (i, r) in v.rows.iter().enumerate() {
        let (id, state, text) = match r {
            Row::Item(id, t) => (*id, MFS_ENABLED, t.clone()),
            Row::Account(a) => (0, MFS_DISABLED, format!("{}, {}", a.name, a.email)),
            Row::Status(_, t) => (0, MFS_DISABLED, t.clone()),
            Row::Line => (0, MFS_DISABLED, String::new()),
        };
        // Tekst nie jest rysowany przez system, ale czyta go czytnik ekranu.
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
    SetForegroundWindow(w); // inaczej menu nie zniknie po kliknięciu obok
    let id = TrackPopupMenu(m, TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON, at.x, at.y, 0, w, null()) as usize;
    PostMessageW(w, WM_NULL, 0, 0);
    DestroyMenu(m);
    VIEW.with(|x| *x.borrow_mut() = None);
    for f in fonts {
        DeleteObject(f);
    }
    DeleteObject(back);
    id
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

fn used(a: &Account) -> String {
    match a.limit {
        Some(l) => format!("Zajęte: {} z {}", size(a.used), size(l)),
        None => format!("Zajęte: {}", size(a.used)),
    }
}

/// Obsługa WM_MEASUREITEM.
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

/// Obsługa WM_DRAWITEM.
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
                let cell = ((tile.right - tile.left - px(6)) / 11).max(1);
                let (x0, y0) = ((tile.left + tile.right - cell * 10) / 2, (tile.top + tile.bottom - cell * 11) / 2);
                for (x, y, c) in avatar(&a.avatar) {
                    fill(dc, RECT { left: x0 + x * cell, top: y0 + y * cell, right: x0 + (x + 1) * cell, bottom: y0 + (y + 1) * cell }, c);
                }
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
        // System rysowałby jeszcze swoją kreskę oddzielającą.
        ExcludeClipRect(dc, r.left, r.top, r.right, r.bottom);
    });

}

#[cfg(test)]
mod tests {
    #[test]
    fn avatar_matches_the_panel() {
        let v = super::avatar("ffffffffffffffffffff0100");
        // Pełna korona (40 pikseli), łodyga (18), oczy zwykłe i uniesione.
        assert_eq!(v.len(), 40 + 18 + 4);
        assert!(v.iter().all(|(x, y, _)| (0..10).contains(x) && (0..11).contains(y)));
        assert!(!super::avatar("zły").is_empty());
    }
}
