//! Fonts of the system for characters that our own font does not have, such as Chinese and Japanese.
//!
//! A file is opened only when such a character appears. It is mapped into memory instead of being read,
//! because these fonts take up to 20 MB, and a window needs a small part of that.

use crate::i18n::Lang;
use egui::epaint::text::{FallbackRequest, FontData, FontInsert, FontProvider};
use skrifa::MetadataProvider;
use std::sync::Arc;

pub struct System;

impl FontProvider for System {
    fn font_for(&self, request: &FallbackRequest<'_>) -> Option<FontInsert> {
        let c = request.cluster.chars().next()?;
        candidates(c).into_iter().find_map(|(path, index)| {
            let file = std::fs::File::open(&path).ok()?;
            // SAFETY: fonts of the system are replaced as whole files, not changed in place.
            let data = unsafe { memmap2::Mmap::map(&file) }.ok()?;
            skrifa::FontRef::from_index(&data, index).ok()?.charmap().map(c).filter(|g| g.to_u32() != 0)?;
            Some(FontInsert::new(&format!("{path}:{index}"), FontData::from_blob(Arc::new(data), index), Vec::new()))
        })
    }
}

/// Files that may have this character. The same Chinese character looks different in Japan, so the language decides which goes first.
#[cfg(any(windows, target_os = "macos"))]
fn candidates(_: char) -> Vec<(String, u32)> {
    #[cfg(windows)]
    let (folder, japanese, other) = (
        std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into()) + "\\Fonts\\",
        ["YuGothM.ttc", "msgothic.ttc"],
        ["msyh.ttc", "simsun.ttc", "malgun.ttf", "segoeui.ttf", "seguisym.ttf", "Nirmala.ttc", "LeelawUI.ttf"].as_slice(),
    );
    #[cfg(target_os = "macos")]
    let (folder, japanese, other) = (
        "/System/Library/Fonts/".to_string(),
        ["ヒラギノ角ゴシック W3.ttc", "Hiragino Sans GB.ttc"],
        ["Hiragino Sans GB.ttc", "STHeiti Light.ttc", "AppleSDGothicNeo.ttc", "Supplemental/Arial Unicode.ttf"].as_slice(),
    );
    let japanese = japanese.iter();
    let all: Vec<&&str> = if Lang::own().code() == "ja" { japanese.chain(other).collect() } else { other.iter().chain(japanese).collect() };
    all.into_iter().map(|f| (format!("{folder}{f}"), 0)).collect()
}

/// Every distribution keeps its fonts elsewhere, so fontconfig is asked, as other programs do.
#[cfg(not(any(windows, target_os = "macos")))]
fn candidates(c: char) -> Vec<(String, u32)> {
    let wanted = format!(":lang={}:charset={:x}", if Lang::own().code() == "ja" { "ja" } else { "zh-cn" }, c as u32);
    let all = [wanted, format!(":charset={:x}", c as u32)].into_iter().filter_map(|w| {
        let out = std::process::Command::new("fc-match").args(["-f", "%{file}\n%{index}", &w]).output().ok()?;
        let text = String::from_utf8(out.stdout).ok()?;
        let (file, index) = text.split_once('\n')?;
        Some((file.to_string(), index.trim().parse::<u32>().ok()? & 0xffff))
    });
    all.collect()
}
