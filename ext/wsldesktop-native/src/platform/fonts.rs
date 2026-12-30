//! Enumerates installed Windows font families for UI font selection.

/// Deduplicates and sorts raw registry font value names into family names.
pub fn normalize_font_family_names(raw_names: &[String]) -> Vec<String> {
    let mut families: Vec<String> = Vec::new();
    for raw in raw_names {
        let Some(family) = parse_font_value_name(raw) else {
            continue;
        };
        if !families.iter().any(|f| f.eq_ignore_ascii_case(&family)) {
            families.push(family);
        }
    }
    families.sort_by_key(|a| a.to_ascii_lowercase());
    families
}

/// Strips type suffixes (`(TrueType)`) and style words (`Bold`, `Italic`, ...) from a registry font value name.
pub fn parse_font_value_name(raw: &str) -> Option<String> {
    let mut name = raw.trim();
    if name.is_empty() {
        return None;
    }
    // Strip a trailing parenthesized type marker such as "(TrueType)" or "(OpenType)".
    if let Some(idx) = name.rfind('(')
        && name.ends_with(')')
    {
        name = name[..idx].trim();
    }
    // "Cambria & Cambria Math": keep both family names as separate candidates is unnecessary;
    // the first name before " & " is the installed family used by WPF/DirectWrite.
    if let Some((first, _)) = name.split_once(" & ") {
        name = first.trim();
    }
    const STYLE_WORDS: &[&str] = &[
        "bold italic",
        "bold oblique",
        "semi bold italic",
        "semibold italic",
        "semi bold",
        "semibold",
        "extra bold",
        "extrabold",
        "ultra bold",
        "ultrabold",
        "extra light",
        "extralight",
        "ultra light",
        "ultralight",
        "light italic",
        "light oblique",
        "bold",
        "italic",
        "oblique",
        "light",
        "medium",
        "regular",
    ];
    loop {
        let trimmed = name.trim_end();
        let lower = trimmed.to_ascii_lowercase();
        let mut stripped = false;
        for word in STYLE_WORDS {
            if lower.ends_with(word) && trimmed.len() > word.len() {
                let cut = trimmed.len() - word.len();
                if trimmed.as_bytes()[cut - 1].is_ascii_whitespace() {
                    name = trimmed[..cut].trim_end();
                    stripped = true;
                    break;
                }
            }
        }
        if !stripped {
            name = trimmed;
            break;
        }
    }
    if name.is_empty() {
        None
    } else {
        Some(name.to_owned())
    }
}

/// Lists installed font families. Windows enumerates GDI font families; other platforms return empty.
#[cfg(windows)]
pub fn list_system_fonts() -> Vec<String> {
    use std::cell::RefCell;
    use windows::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DEFAULT_CHARSET, DeleteDC, EnumFontFamiliesExW, FONTENUMPROCW, HDC,
        LOGFONTW, TEXTMETRICW,
    };

    thread_local! {
        static COLLECTED: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
    }

    unsafe extern "system" fn callback(
        logfont: *const LOGFONTW,
        _metric: *const TEXTMETRICW,
        _font_type: u32,
        _lparam: windows::Win32::Foundation::LPARAM,
    ) -> i32 {
        if logfont.is_null() {
            return 1;
        }
        let font = unsafe { &*logfont };
        let face = utf16_until_nul(&font.lfFaceName);
        if !face.is_empty() && !face.starts_with('@') {
            COLLECTED.with(|cell| {
                if let Ok(mut list) = cell.try_borrow_mut() {
                    list.push(face);
                }
            });
        }
        1
    }

    COLLECTED.with(|cell| {
        if let Ok(mut list) = cell.try_borrow_mut() {
            list.clear();
        }
    });
    let hdc: HDC = unsafe { CreateCompatibleDC(None) };
    if hdc.0.is_null() {
        return Vec::new();
    }
    let logfont = LOGFONTW {
        lfCharSet: DEFAULT_CHARSET,
        ..Default::default()
    };
    let callback: FONTENUMPROCW = Some(callback);
    unsafe {
        EnumFontFamiliesExW(
            hdc,
            &logfont,
            callback,
            windows::Win32::Foundation::LPARAM(0),
            0,
        );
        let _ = DeleteDC(hdc);
    }
    let raw = COLLECTED.with(|cell| {
        cell.try_borrow()
            .map(|list| list.clone())
            .unwrap_or_default()
    });
    normalize_font_family_names(&raw)
}

fn utf16_until_nul(buf: &[u16]) -> String {
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..len]).trim().to_owned()
}

/// Non-Windows fallback: no system font enumeration.
#[cfg(not(windows))]
pub fn list_system_fonts() -> Vec<String> {
    Vec::new()
}
