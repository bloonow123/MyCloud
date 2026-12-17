use std::{collections::BTreeMap, ptr};
use windows_sys::Win32::Graphics::Gdi::{
    DEFAULT_CHARSET, EnumFontFamiliesExW, GetDC, LOGFONTW, ReleaseDC, TEXTMETRICW,
};

// GDI can report the same family for multiple scripts, as well as separate
// vertical-writing aliases prefixed with '@'. Keep the original display name.
type Families = BTreeMap<String, String>;

fn add_family(names: &mut Families, face: &[u16]) {
    let end = face.iter().position(|&c| c == 0).unwrap_or(face.len());
    let Ok(name) = String::from_utf16(&face[..end]) else {
        return;
    };
    let name = name.trim();
    if !name.is_empty() && !name.starts_with('@') && !name.chars().any(char::is_control) {
        names
            .entry(name.to_lowercase())
            .or_insert_with(|| name.to_owned());
    }
}

unsafe extern "system" fn collect(
    font: *const LOGFONTW,
    _: *const TEXTMETRICW,
    _: u32,
    context: isize,
) -> i32 {
    // SAFETY: GDI provides a LOGFONTW for the callback's duration. Enumeration
    // is synchronous and only this callback accesses the caller's map.
    unsafe { add_family(&mut *(context as *mut Families), &(*font).lfFaceName) };
    1
}

pub fn families() -> Result<Vec<String>, String> {
    let query = LOGFONTW {
        lfCharSet: DEFAULT_CHARSET,
        ..Default::default()
    };
    let mut names = Families::new();
    // SAFETY: A null window selects the screen. The query and map outlive the
    // call, and the acquired DC is released on the same thread on either result.
    let result = unsafe {
        let dc = GetDC(ptr::null_mut());
        if dc.is_null() {
            return Err("无法读取本机字体".into());
        }
        let result = EnumFontFamiliesExW(
            dc,
            &query,
            Some(collect),
            ptr::from_mut(&mut names) as isize,
            0,
        );
        ReleaseDC(ptr::null_mut(), dc);
        result
    };
    if result == 0 || names.is_empty() {
        return Err("未读取到可用字体".into());
    }
    Ok(names.into_values().collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_keep_localized_spelling_and_skip_duplicates_and_vertical_aliases() {
        let mut names = Families::new();
        for name in [
            "微软雅黑\0尾部",
            "@微软雅黑",
            "Consolas",
            "CONSOLAS",
            "  ",
            "A\nB",
        ] {
            add_family(&mut names, &name.encode_utf16().collect::<Vec<_>>());
        }
        add_family(&mut names, &[0xd800]);
        assert_eq!(
            names.into_values().collect::<Vec<_>>(),
            ["Consolas", "微软雅黑"]
        );
    }

    #[test]
    fn screen_font_list_is_sorted_and_unique() {
        let names = families().unwrap();
        assert!(!names.is_empty());
        assert!(
            names
                .iter()
                .all(|name| !name.is_empty() && !name.starts_with('@'))
        );
        assert!(
            names
                .windows(2)
                .all(|w| w[0].to_lowercase() < w[1].to_lowercase())
        );
    }
}
