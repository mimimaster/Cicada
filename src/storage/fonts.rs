use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use cpui::{FontSet, FontSpec};

use crate::contracts::{now_unix_secs, CustomFontEntry};
use crate::storage::settings::{ensure_private_dir, set_private_file};

const FONTS_DIR: &str = "fonts";
const MAX_CUSTOM_FONT_BYTES: u64 = 64 * 1024 * 1024;

const SYSTEM_UI_FALLBACK: &str = "/System/Library/Fonts/Hiragino Sans GB.ttc";

pub const SYSTEM_UI_FONTS: &[(&str, &str, &str)] = &[
    ("sys:sf", "SF Pro", "/System/Library/Fonts/SFNS.ttf"),
    (
        "sys:sf_rounded",
        "SF Rounded",
        "/System/Library/Fonts/SFNSRounded.ttf",
    ),
    (
        "sys:hiragino",
        "冬青黑体",
        "/System/Library/Fonts/Hiragino Sans GB.ttc",
    ),
    (
        "sys:stheiti",
        "华文黑体",
        "/System/Library/Fonts/STHeiti Medium.ttc",
    ),
];

pub const SYSTEM_MONO_FONTS: &[(&str, &str, &str)] = &[
    ("sys:sf_mono", "SF Mono", "/System/Library/Fonts/SFNSMono.ttf"),
    ("sys:menlo", "Menlo", "/System/Library/Fonts/Menlo.ttc"),
    ("sys:monaco", "Monaco", "/System/Library/Fonts/Monaco.ttf"),
];

pub fn fonts_dir(data_dir: &Path) -> PathBuf {
    data_dir.join(FONTS_DIR)
}

pub fn list_custom_fonts(data_dir: &Path) -> Vec<CustomFontEntry> {
    let dir = fonts_dir(data_dir);
    let Ok(entries) = fs::read_dir(&dir) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || !has_supported_font_ext(&path) {
            continue;
        }
        let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let display_name = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or(file_name)
            .to_string();
        out.push(CustomFontEntry {
            file_name: file_name.to_string(),
            display_name,
        });
    }
    out.sort_by(|a, b| {
        a.display_name
            .to_ascii_lowercase()
            .cmp(&b.display_name.to_ascii_lowercase())
    });
    out
}

pub fn import_custom_font(data_dir: &Path, source: &Path) -> Result<CustomFontEntry, String> {
    if !source.is_file() {
        return Err("字体文件不存在".to_string());
    }
    if !has_supported_font_ext(source) {
        return Err("仅支持 .ttf / .otf / .ttc 字体文件".to_string());
    }
    let meta = fs::metadata(source).map_err(|e| format!("读取字体文件失败：{e}"))?;
    if meta.len() < 12 {
        return Err("字体文件无效".to_string());
    }
    if meta.len() > MAX_CUSTOM_FONT_BYTES {
        return Err("字体文件超过 64 MB 上限".to_string());
    }
    let mut header = [0u8; 12];
    {
        let mut file = fs::File::open(source).map_err(|e| format!("打开字体文件失败：{e}"))?;
        file.read_exact(&mut header)
            .map_err(|e| format!("读取字体文件头失败：{e}"))?;
    }
    if !is_supported_font_header(&header, meta.len()) {
        return Err("不是有效的 TTF / OTF / TTC 字体文件".to_string());
    }
    let raw_name = source
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "字体文件名无效".to_string())?;
    let file_name = safe_font_filename(raw_name).ok_or_else(|| "字体文件名不合法".to_string())?;

    let dir = fonts_dir(data_dir);
    ensure_private_dir(&dir)?;
    let dest = dir.join(&file_name);
    let same_file = fs::canonicalize(&dest)
        .ok()
        .zip(fs::canonicalize(source).ok())
        .is_some_and(|(a, b)| a == b);
    if !same_file {
        let tmp_name = format!(
            ".{file_name}.{}.{}.tmp",
            std::process::id(),
            now_unix_secs().max(0)
        );
        let tmp_path = dir.join(tmp_name);
        if let Err(err) = fs::copy(source, &tmp_path) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("保存字体文件失败：{err}"));
        }
        set_private_file(&tmp_path);
        if let Err(err) = fs::rename(&tmp_path, &dest) {
            let _ = fs::remove_file(&tmp_path);
            return Err(format!("替换字体文件失败：{err}"));
        }
    }
    let display_name = dest
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(&file_name)
        .to_string();
    Ok(CustomFontEntry {
        file_name,
        display_name,
    })
}

pub fn delete_custom_font(data_dir: &Path, file_name: &str) -> Result<(), String> {
    let safe = safe_font_filename(file_name).ok_or_else(|| "字体文件名不合法".to_string())?;
    let path = fonts_dir(data_dir).join(safe);
    if path.is_file() {
        fs::remove_file(&path).map_err(|e| format!("删除字体失败：{e}"))?;
    }
    Ok(())
}

pub fn custom_font_path(data_dir: &Path, file_name: &str) -> Option<PathBuf> {
    let safe = safe_font_filename(file_name)?;
    let path = fonts_dir(data_dir).join(safe);
    path.is_file().then_some(path)
}

pub fn is_custom_font_id(id: &str) -> bool {
    !id.starts_with("sys:") && safe_font_filename(id).is_some()
}

pub fn resolve_font_path(data_dir: &Path, id: Option<&str>, mono: bool) -> Option<PathBuf> {
    let id = id?;
    if let Some((_, _, p)) = if mono {
        SYSTEM_MONO_FONTS
    } else {
        SYSTEM_UI_FONTS
    }
    .iter()
    .find(|(k, _, _)| *k == id)
    {
        let pb = PathBuf::from(p);
        return pb.is_file().then_some(pb);
    }
    custom_font_path(data_dir, id)
}

pub fn build_font_set(
    data_dir: &Path,
    ui_font: Option<&str>,
    mono_font: Option<&str>,
) -> FontSet {
    let mut set = FontSet::default();
    let fallback_cjk = PathBuf::from(SYSTEM_UI_FALLBACK);

    // UI stack: selected font (or Apple SF Pro default) + Hiragino Sans GB CJK fallback.
    let mut ui_stack: Vec<FontSpec> = Vec::new();
    if let Some(path) = resolve_font_path(data_dir, ui_font, false) {
        ui_stack.push(FontSpec::Path(path));
    } else {
        let sf = PathBuf::from("/System/Library/Fonts/SFNS.ttf");
        if sf.is_file() {
            ui_stack.push(FontSpec::Path(sf));
        }
    }
    if fallback_cjk.is_file() {
        let dup = ui_stack
            .iter()
            .any(|s| matches!(s, FontSpec::Path(p) if p == &fallback_cjk));
        if !dup {
            ui_stack.push(FontSpec::Path(fallback_cjk.clone()));
        }
    }
    if !ui_stack.is_empty() {
        set.ui = ui_stack;
    }

    // Mono stack: selected font (or Apple SF Mono default) + Hiragino CJK fallback.
    let mut mono_stack: Vec<FontSpec> = Vec::new();
    if let Some(path) = resolve_font_path(data_dir, mono_font, true) {
        mono_stack.push(FontSpec::Path(path));
    } else {
        let sf_mono = PathBuf::from("/System/Library/Fonts/SFNSMono.ttf");
        if sf_mono.is_file() {
            mono_stack.push(FontSpec::Path(sf_mono));
        }
    }
    if fallback_cjk.is_file() {
        let dup = mono_stack
            .iter()
            .any(|s| matches!(s, FontSpec::Path(p) if p == &fallback_cjk));
        if !dup {
            mono_stack.push(FontSpec::Path(fallback_cjk));
        }
    }
    if !mono_stack.is_empty() {
        set.mono = mono_stack;
    }

    set.cjk_language = Some("zh-CN".to_string());
    set
}

fn safe_font_filename(name: &str) -> Option<String> {
    let trimmed = name.trim();
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn has_supported_font_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc"))
}

fn is_supported_font_header(header: &[u8; 12], file_len: u64) -> bool {
    let magic = &header[0..4];
    match magic {
        [0x00, 0x01, 0x00, 0x00] | b"true" | b"OTTO" => {
            let num_tables = u16::from_be_bytes([header[4], header[5]]) as u64;
            num_tables > 0 && file_len >= 12u64.saturating_add(num_tables.saturating_mul(16))
        }
        b"ttcf" => {
            let num_fonts =
                u32::from_be_bytes([header[8], header[9], header[10], header[11]]) as u64;
            num_fonts > 0 && file_len >= 12u64.saturating_add(num_fonts.saturating_mul(4))
        }
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_font_filenames_and_magic_headers() {
        assert_eq!(
            safe_font_filename("MyFont.ttf"),
            Some("MyFont.ttf".to_string())
        );
        assert_eq!(safe_font_filename("../evil.ttf"), None);
        assert_eq!(safe_font_filename("dir/font.otf"), None);
        assert_eq!(safe_font_filename(".."), None);

        let mut otf = [0u8; 12];
        otf[0..4].copy_from_slice(b"OTTO");
        otf[4..6].copy_from_slice(&1u16.to_be_bytes());
        assert!(is_supported_font_header(&otf, 64));
        assert!(!is_supported_font_header(&otf, 16));

        let bad = *b"NOTAFONT1234";
        assert!(!is_supported_font_header(&bad, 256));
    }

    #[test]
    fn imports_lists_and_deletes_custom_font_and_builds_fallback_stack() {
        let dir = std::env::temp_dir().join(format!(
            "cicada-fonts-test-{}-{}",
            std::process::id(),
            now_unix_secs()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("mkdir");

        let src = dir.join("TestFont.ttf");
        let mut bytes = vec![0u8; 64];
        bytes[0..4].copy_from_slice(&[0x00, 0x01, 0x00, 0x00]);
        bytes[4..6].copy_from_slice(&1u16.to_be_bytes());
        fs::write(&src, &bytes).expect("write src");

        let entry = import_custom_font(&dir, &src).expect("import");
        assert_eq!(entry.file_name, "TestFont.ttf");
        assert_eq!(list_custom_fonts(&dir).len(), 1);

        let font_set = build_font_set(&dir, Some("TestFont.ttf"), None);
        assert!(!font_set.ui.is_empty());

        delete_custom_font(&dir, "TestFont.ttf").expect("delete");
        assert!(list_custom_fonts(&dir).is_empty());

        let _ = fs::remove_dir_all(&dir);
    }
}
