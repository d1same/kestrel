use arboard::{Clipboard, ImageData};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use image::{
    codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder},
    imageops::FilterType,
    ColorType, ImageEncoder, RgbaImage,
};
use kestrel_proto::ClipboardFileEntry;
use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const MAX_CLIPBOARD_TEXT_BYTES: usize = 512 * 1024;
pub const MAX_CLIPBOARD_PNG_BYTES: usize = 5_500_000;
pub const MAX_CLIPBOARD_PNG_B64_CHARS: usize = 8_000_000;
pub const MAX_CLIPBOARD_IMAGE_DIM: u32 = 8192;
pub const MAX_CLIPBOARD_FILES_COUNT: usize = 20;
pub const MAX_CLIPBOARD_FILES_TOTAL_BYTES: u64 = 100 * 1024 * 1024;

#[derive(Default)]
pub struct ClipboardTracker {
    pub last_text_hash: Option<[u8; 32]>,
    pub last_image_hash: Option<[u8; 32]>,
    pub last_files_hash: Option<[u8; 32]>,
}

pub enum ClipboardChange {
    Text(String),
    Image {
        png_b64: String,
        width: u32,
        height: u32,
    },
    Files {
        batch_id: String,
        files: Vec<ClipboardFileEntry>,
    },
}

pub fn hash_text(text: &str) -> [u8; 32] {
    *blake3::hash(text.as_bytes()).as_bytes()
}

pub fn hash_rgba(width: u32, height: u32, rgba: &[u8]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(&width.to_le_bytes());
    h.update(&height.to_le_bytes());
    h.update(rgba);
    *h.finalize().as_bytes()
}

pub fn hash_file_paths(paths: &[PathBuf]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    for p in paths {
        let name = p
            .file_name()
            .map(|n| n.to_string_lossy())
            .unwrap_or_default();
        h.update(name.as_bytes());
        h.update(&[0u8]);
        if let Ok(meta) = std::fs::metadata(p) {
            h.update(&meta.len().to_le_bytes());
            let mtime = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            h.update(&mtime.to_le_bytes());
        }
    }
    *h.finalize().as_bytes()
}

pub fn is_safe_batch_id(batch_id: &str) -> bool {
    !batch_id.is_empty()
        && batch_id.len() <= 64
        && batch_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub fn sanitize_clip_filename(raw: &str) -> Option<String> {
    let base = Path::new(raw).file_name()?.to_string_lossy().trim().to_string();
    if base.is_empty()
        || base == "."
        || base == ".."
        || base.len() > 180
        || base.bytes().any(|b| b < 0x20 || matches!(b, b'/' | b'\\' | b'\0'))
    {
        return None;
    }
    Some(base)
}

pub fn clipboard_staging_root() -> PathBuf {
    #[cfg(windows)]
    {
        if std::env::var("KESTREL_SERVICE_CHILD").ok().as_deref() == Some("1") {
            return crate::win_service::service_data_dir().join("clipboard-staging");
        }
        if let Some(proj) = directories::ProjectDirs::from("io", "kestrel", "kestrel-agent") {
            return proj.cache_dir().join("clipboard-staging");
        }
    }
    #[cfg(unix)]
    {
        let euid = unsafe { libc::geteuid() };
        if euid == 0 {
            #[cfg(target_os = "macos")]
            {
                return PathBuf::from("/Library/Application Support/Kestrel/clipboard-staging");
            }
            #[cfg(not(target_os = "macos"))]
            {
                return PathBuf::from("/run/kestrel/clipboard-staging");
            }
        }
        if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
            if !xdg.trim().is_empty() {
                return PathBuf::from(xdg).join("kestrel-clipboard");
            }
        }
        if let Some(proj) = directories::ProjectDirs::from("io", "kestrel", "kestrel-agent") {
            return proj.cache_dir().join("clipboard-staging");
        }
    }
    std::env::temp_dir().join(format!("kestrel-clipboard-{}", std::process::id()))
}

fn is_safe_owned_dir(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    if meta.file_type().is_symlink() || !meta.is_dir() {
        return false;
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
            return false;
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if meta.uid() != unsafe { libc::geteuid() } {
            return false;
        }
    }
    true
}

pub fn clipboard_staging_dir(batch_id: &str) -> Option<PathBuf> {
    if !is_safe_batch_id(batch_id) {
        return None;
    }
    let root = clipboard_staging_root();
    if let Ok(sm) = std::fs::symlink_metadata(&root) {
        if sm.file_type().is_symlink() || !is_safe_owned_dir(&root) {
            return None;
        }
    } else {
        std::fs::create_dir_all(&root).ok()?;
    }
    #[cfg(windows)]
    {
        let _ = crate::harden_windows_clipboard_staging_acl(&root);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700));
    }
    if !is_safe_owned_dir(&root) {
        return None;
    }
    prune_old_staging_dirs(&root);
    let dir = root.join(batch_id);
    if let Ok(sm) = std::fs::symlink_metadata(&dir) {
        if !is_safe_owned_dir(&dir) || sm.file_type().is_symlink() {
            return None;
        }
    } else {
        std::fs::create_dir_all(&dir).ok()?;
    }
    Some(dir)
}

fn prune_old_staging_dirs(root: &Path) {
    if !is_safe_owned_dir(root) {
        return;
    }
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<(SystemTime, PathBuf)> = rd
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            if is_safe_owned_dir(&p) {
                let m = std::fs::symlink_metadata(&p)
                    .ok()?
                    .modified()
                    .unwrap_or(UNIX_EPOCH);
                Some((m, p))
            } else {
                None
            }
        })
        .collect();
    dirs.sort_by_key(|(m, _)| std::cmp::Reverse(*m));
    let cutoff = SystemTime::now()
        .checked_sub(Duration::from_secs(3600))
        .unwrap_or(UNIX_EPOCH);
    for (idx, (mtime, p)) in dirs.into_iter().enumerate() {
        if idx >= 4 || mtime < cutoff {
            let _ = std::fs::remove_dir_all(p);
        }
    }
}

fn encode_rgba_png_bytes(width: u32, height: u32, rgba: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity((width as usize * height as usize).min(256 * 1024));
    let enc = PngEncoder::new_with_quality(&mut out, CompressionType::Fast, PngFilter::Adaptive);
    enc.write_image(rgba, width, height, ColorType::Rgba8.into())
        .ok()?;
    Some(out)
}

/// Encodes raw RGBA8 clipboard pixels to Base64 PNG. If the encoded PNG exceeds `MAX_CLIPBOARD_PNG_BYTES`,
/// downscales gently so even 4K/5K Retina screenshots fit smoothly inside the E2EE WebSocket frame cap.
pub fn encode_rgba_to_png_b64(width: u32, height: u32, rgba: &[u8]) -> Option<(String, u32, u32)> {
    if width == 0
        || height == 0
        || width > MAX_CLIPBOARD_IMAGE_DIM
        || height > MAX_CLIPBOARD_IMAGE_DIM
    {
        return None;
    }
    let expected = (width as usize).checked_mul(height as usize)?.checked_mul(4)?;
    if rgba.len() != expected {
        return None;
    }

    let mut cur_w = width;
    let mut cur_h = height;
    let mut png = encode_rgba_png_bytes(cur_w, cur_h, rgba)?;

    if png.len() > MAX_CLIPBOARD_PNG_BYTES {
        let img = RgbaImage::from_raw(width, height, rgba.to_vec())?;
        for max_edge in [2560u32, 1920, 1280] {
            if cur_w <= max_edge && cur_h <= max_edge && png.len() <= MAX_CLIPBOARD_PNG_BYTES {
                break;
            }
            let scale = (max_edge as f32 / width.max(height) as f32).min(1.0);
            let nw = ((width as f32 * scale).round() as u32).max(1);
            let nh = ((height as f32 * scale).round() as u32).max(1);
            let resized = image::imageops::resize(&img, nw, nh, FilterType::Triangle);
            if let Some(smaller) = encode_rgba_png_bytes(nw, nh, resized.as_raw()) {
                cur_w = nw;
                cur_h = nh;
                png = smaller;
                if png.len() <= MAX_CLIPBOARD_PNG_BYTES {
                    break;
                }
            }
        }
    }

    if png.len() > MAX_CLIPBOARD_PNG_BYTES {
        return None;
    }
    Some((B64.encode(&png), cur_w, cur_h))
}

pub fn decode_png_b64_to_rgba(png_b64: &str) -> Option<(u32, u32, Vec<u8>)> {
    if png_b64.is_empty() || png_b64.len() > MAX_CLIPBOARD_PNG_B64_CHARS {
        return None;
    }
    let bytes = B64.decode(png_b64.as_bytes()).ok()?;
    // Validate image header dimensions AND cap decoder allocation BEFORE decompressing pixels
    // so a small compressed high-dimension PNG bomb cannot amplify into multi-GiB RGBA buffers.
    let mut reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_CLIPBOARD_IMAGE_DIM);
    limits.max_image_height = Some(MAX_CLIPBOARD_IMAGE_DIM);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    let (hdr_w, hdr_h) = reader.into_dimensions().ok()?;
    if hdr_w == 0
        || hdr_h == 0
        || hdr_w > MAX_CLIPBOARD_IMAGE_DIM
        || hdr_h > MAX_CLIPBOARD_IMAGE_DIM
        || (hdr_w as u64).saturating_mul(hdr_h as u64).saturating_mul(4) > 256 * 1024 * 1024
    {
        return None;
    }
    let mut dec_reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let mut dec_limits = image::Limits::default();
    dec_limits.max_image_width = Some(MAX_CLIPBOARD_IMAGE_DIM);
    dec_limits.max_image_height = Some(MAX_CLIPBOARD_IMAGE_DIM);
    dec_limits.max_alloc = Some(64 * 1024 * 1024);
    dec_reader.limits(dec_limits);
    let dyn_img = dec_reader.decode().ok()?;
    let rgba = dyn_img.to_rgba8();
    let (w, h) = rgba.dimensions();
    if w == 0 || h == 0 || w > MAX_CLIPBOARD_IMAGE_DIM || h > MAX_CLIPBOARD_IMAGE_DIM {
        return None;
    }
    Some((w, h, rgba.into_raw()))
}

// ---------------------------------------------------------------------------
// Native OS File Clipboard (Windows CF_HDROP, macOS NSPasteboard, Linux text/uri-list)
// ---------------------------------------------------------------------------

pub fn parse_file_uri_list(raw: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t == "copy" || t == "cut" {
            continue;
        }
        if let Some(rest) = t.strip_prefix("file://") {
            let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
            let decoded = percent_decode(path_part);
            if !decoded.is_empty() {
                out.push(PathBuf::from(decoded));
            }
        }
    }
    out
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

#[cfg(target_os = "linux")]
fn percent_encode_file_uri(path: &Path) -> String {
    let mut out = String::from("file://");
    for &b in path.to_string_lossy().as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'/' | b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

#[cfg(target_os = "windows")]
pub fn read_os_clipboard_files() -> Vec<PathBuf> {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable, OpenClipboard,
    };
    use windows_sys::Win32::UI::Shell::DragQueryFileW;

    const CF_HDROP: u32 = 15;
    unsafe {
        if IsClipboardFormatAvailable(CF_HDROP) == 0 {
            return Vec::new();
        }
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return Vec::new();
        }
        let mut paths = Vec::new();
        let hdrop = GetClipboardData(CF_HDROP);
        if !hdrop.is_null() {
            let count = DragQueryFileW(hdrop as _, 0xFFFF_FFFF, std::ptr::null_mut(), 0);
            for i in 0..count.min(MAX_CLIPBOARD_FILES_COUNT as u32) {
                let len = DragQueryFileW(hdrop as _, i, std::ptr::null_mut(), 0);
                if len == 0 || len > 32767 {
                    continue;
                }
                let mut buf = vec![0u16; (len + 1) as usize];
                let copied = DragQueryFileW(hdrop as _, i, buf.as_mut_ptr(), buf.len() as u32);
                if copied > 0 {
                    buf.truncate(copied as usize);
                    paths.push(PathBuf::from(String::from_utf16_lossy(&buf)));
                }
            }
        }
        CloseClipboard();
        paths
    }
}

#[cfg(target_os = "windows")]
pub fn write_os_clipboard_files(paths: &[PathBuf]) -> bool {
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
    };
    use windows_sys::Win32::UI::Shell::DROPFILES;

    const CF_HDROP: u32 = 15;
    if paths.is_empty() {
        return false;
    }

    let mut wide_chars: Vec<u16> = Vec::new();
    for p in paths {
        let s = p.to_string_lossy();
        wide_chars.extend(s.encode_utf16());
        wide_chars.push(0);
    }
    wide_chars.push(0); // double-NUL terminator

    let header_size = std::mem::size_of::<DROPFILES>();
    let total_bytes = header_size + wide_chars.len() * 2;

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, total_bytes);
        if hmem.is_null() {
            return false;
        }
        let ptr = GlobalLock(hmem) as *mut u8;
        if ptr.is_null() {
            GlobalFree(hmem);
            return false;
        }
        let df = DROPFILES {
            pFiles: header_size as u32,
            pt: windows_sys::Win32::Foundation::POINT { x: 0, y: 0 },
            fNC: 0,
            fWide: 1,
        };
        std::ptr::write(ptr as *mut DROPFILES, df);
        std::ptr::copy_nonoverlapping(
            wide_chars.as_ptr() as *const u8,
            ptr.add(header_size),
            wide_chars.len() * 2,
        );
        GlobalUnlock(hmem);

        if OpenClipboard(std::ptr::null_mut()) == 0 {
            GlobalFree(hmem);
            return false;
        }
        EmptyClipboard();
        let ok = !SetClipboardData(CF_HDROP, hmem).is_null();
        CloseClipboard();
        if !ok {
            GlobalFree(hmem);
        }
        ok
    }
}

#[cfg(target_os = "macos")]
pub fn read_os_clipboard_files() -> Vec<PathBuf> {
    let script = r#"use framework "AppKit"
set pb to current application's NSPasteboard's generalPasteboard()
set classes to {current application's NSURL}
set opts to current application's NSDictionary's dictionaryWithObject:true forKey:(current application's NSPasteboardURLReadingFileURLsOnlyKey)
set urls to pb's readObjectsForClasses:classes options:opts
if urls is missing value then return ""
set outLines to {}
repeat with u in urls
  set end of outLines to (u's |path|() as text)
end repeat
set AppleScript's text item delimiters to linefeed
return outLines as text"#;
    let Ok(out) = std::process::Command::new("osascript")
        .args(["-e", script])
        .output()
    else {
        return Vec::new();
    };
    if !out.status.success() {
        return Vec::new();
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .take(MAX_CLIPBOARD_FILES_COUNT)
        .map(PathBuf::from)
        .collect()
}

#[cfg(target_os = "macos")]
pub fn write_os_clipboard_files(paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    let script = r#"on run argv
use framework "AppKit"
set pb to current application's NSPasteboard's generalPasteboard()
pb's clearContents()
set arr to current application's NSMutableArray's array()
repeat with p in argv
  set u to current application's NSURL's fileURLWithPath:(p as text)
  arr's addObject:u
end repeat
pb's writeObjects:arr
end run"#;
    let mut cmd = std::process::Command::new("osascript");
    cmd.args(["-e", script, "--"]);
    for p in paths {
        cmd.arg(p.as_os_str());
    }
    cmd.status().map(|s| s.success()).unwrap_or(false)
}

#[cfg(target_os = "linux")]
pub fn read_os_clipboard_files() -> Vec<PathBuf> {
    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let out = if is_wayland {
        std::process::Command::new("wl-paste")
            .args(["--no-newline", "--type", "text/uri-list"])
            .output()
            .ok()
    } else {
        std::process::Command::new("xclip")
            .args(["-selection", "clipboard", "-o", "-t", "text/uri-list"])
            .output()
            .ok()
    };
    let Some(o) = out.filter(|o| o.status.success()) else {
        return Vec::new();
    };
    parse_file_uri_list(&String::from_utf8_lossy(&o.stdout))
        .into_iter()
        .take(MAX_CLIPBOARD_FILES_COUNT)
        .collect()
}

#[cfg(target_os = "linux")]
pub fn write_os_clipboard_files(paths: &[PathBuf]) -> bool {
    use std::io::Write;
    use std::process::{Command, Stdio};

    if paths.is_empty() {
        return false;
    }
    let uris: Vec<String> = paths.iter().map(|p| percent_encode_file_uri(p)).collect();
    let payload = format!("copy\n{}", uris.join("\n"));
    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let mut cmd = if is_wayland {
        let mut c = Command::new("wl-copy");
        c.args(["--type", "x-special/gnome-copied-files"]);
        c
    } else {
        let mut c = Command::new("xclip");
        c.args([
            "-selection",
            "clipboard",
            "-i",
            "-t",
            "x-special/gnome-copied-files",
        ]);
        c
    };
    if let Ok(mut child) = cmd.stdin(Stdio::piped()).stdout(Stdio::null()).stderr(Stdio::null()).spawn() {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(payload.as_bytes());
        }
        return child.wait().map(|s| s.success()).unwrap_or(false);
    }
    false
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub fn read_os_clipboard_files() -> Vec<PathBuf> {
    Vec::new()
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
pub fn write_os_clipboard_files(_paths: &[PathBuf]) -> bool {
    false
}

fn collect_valid_clipboard_files(paths: &[PathBuf]) -> Vec<(PathBuf, ClipboardFileEntry)> {
    let mut total: u64 = 0;
    let mut out = Vec::new();
    for p in paths.iter().take(MAX_CLIPBOARD_FILES_COUNT) {
        let Ok(meta) = std::fs::metadata(p) else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        let size = meta.len();
        if total.saturating_add(size) > MAX_CLIPBOARD_FILES_TOTAL_BYTES {
            continue;
        }
        let Some(name) = p.file_name().map(|n| n.to_string_lossy().to_string()) else {
            continue;
        };
        if sanitize_clip_filename(&name).is_none() {
            continue;
        }
        total += size;
        out.push((
            p.clone(),
            ClipboardFileEntry {
                name,
                path: p.to_string_lossy().to_string(),
                size,
            },
        ));
    }
    out
}

pub fn seed_tracker(cb: &mut Clipboard, tracker: &Mutex<ClipboardTracker>) {
    let mut guard = tracker.lock().unwrap();
    let files = read_os_clipboard_files();
    if !files.is_empty() {
        guard.last_files_hash = Some(hash_file_paths(&files));
    }
    if let Ok(text) = cb.get_text() {
        if !text.is_empty() && text.len() <= MAX_CLIPBOARD_TEXT_BYTES {
            guard.last_text_hash = Some(hash_text(&text));
        }
    }
    if let Ok(img) = cb.get_image() {
        if img.width > 0 && img.height > 0 {
            guard.last_image_hash = Some(hash_rgba(img.width as u32, img.height as u32, &img.bytes));
        }
    }
}

/// Checks OS clipboard for newly copied files, text, or bitmap images.
/// Checks files first (since copying files in Finder/Explorer can also populate text filename strings).
pub fn poll_clipboard_change(
    cb: &mut Clipboard,
    tracker: &Mutex<ClipboardTracker>,
    allow_files: bool,
) -> Option<ClipboardChange> {
    if allow_files {
        let raw_files = read_os_clipboard_files();
        if !raw_files.is_empty() {
            let valid = collect_valid_clipboard_files(&raw_files);
            if !valid.is_empty() {
                let valid_paths: Vec<PathBuf> = valid.iter().map(|(p, _)| p.clone()).collect();
                let h = hash_file_paths(&valid_paths);
                let changed = {
                    let mut guard = tracker.lock().unwrap();
                    if guard.last_files_hash != Some(h) {
                        guard.last_files_hash = Some(h);
                        guard.last_text_hash = None;
                        guard.last_image_hash = None;
                        true
                    } else {
                        false
                    }
                };
                if changed {
                    let batch_id = format!(
                        "rf_{}_{}",
                        SystemTime::now()
                            .duration_since(UNIX_EPOCH)
                            .map(|d| d.as_millis())
                            .unwrap_or(0),
                        std::process::id()
                    );
                    return Some(ClipboardChange::Files {
                        batch_id,
                        files: valid.into_iter().map(|(_, e)| e).collect(),
                    });
                }
            }
            // Clipboard currently holds files (already synced) — don't also emit filename text
            return None;
        }
    }

    if let Ok(text) = cb.get_text() {
        if !text.is_empty() && text.len() <= MAX_CLIPBOARD_TEXT_BYTES {
            let h = hash_text(&text);
            let mut guard = tracker.lock().unwrap();
            if guard.last_text_hash != Some(h) {
                guard.last_text_hash = Some(h);
                guard.last_image_hash = None;
                guard.last_files_hash = None;
                return Some(ClipboardChange::Text(text));
            }
        }
    }

    if let Ok(img) = cb.get_image() {
        if img.width > 0 && img.height > 0 {
            let w = img.width as u32;
            let h = img.height as u32;
            let digest = hash_rgba(w, h, &img.bytes);
            let changed = {
                let mut guard = tracker.lock().unwrap();
                if guard.last_image_hash != Some(digest) {
                    guard.last_image_hash = Some(digest);
                    guard.last_text_hash = None;
                    guard.last_files_hash = None;
                    true
                } else {
                    false
                }
            };
            if changed {
                if let Some((png_b64, enc_w, enc_h)) = encode_rgba_to_png_b64(w, h, &img.bytes) {
                    return Some(ClipboardChange::Image {
                        png_b64,
                        width: enc_w,
                        height: enc_h,
                    });
                }
            }
        }
    }

    None
}

pub fn write_host_text(text: String, tracker: &Mutex<ClipboardTracker>) -> bool {
    if text.len() > MAX_CLIPBOARD_TEXT_BYTES {
        return false;
    }
    {
        let mut guard = tracker.lock().unwrap();
        guard.last_text_hash = Some(hash_text(&text));
        guard.last_image_hash = None;
        guard.last_files_hash = None;
    }
    if let Ok(mut cb) = Clipboard::new() {
        return cb.set_text(text).is_ok();
    }
    false
}

pub fn write_host_image_png_b64(png_b64: &str, tracker: &Mutex<ClipboardTracker>) -> bool {
    let Some((w, h, rgba)) = decode_png_b64_to_rgba(png_b64) else {
        return false;
    };
    let digest = hash_rgba(w, h, &rgba);
    {
        let mut guard = tracker.lock().unwrap();
        guard.last_image_hash = Some(digest);
        guard.last_text_hash = None;
        guard.last_files_hash = None;
    }
    if let Ok(mut cb) = Clipboard::new() {
        let img = ImageData {
            width: w as usize,
            height: h as usize,
            bytes: Cow::Owned(rgba),
        };
        if cb.set_image(img).is_ok() {
            if let Ok(actual) = cb.get_image() {
                if actual.width > 0 && actual.height > 0 {
                    let actual_hash = hash_rgba(
                        actual.width as u32,
                        actual.height as u32,
                        &actual.bytes,
                    );
                    tracker.lock().unwrap().last_image_hash = Some(actual_hash);
                }
            }
            return true;
        }
    }
    false
}

/// Loads staged files from `<temp_dir>/kestrel-clipboard/<batch_id>/` onto the remote host's native OS
/// file clipboard (`CF_HDROP` / macOS Finder / Linux file manager) so `Ctrl+V` pastes the actual files!
pub fn stage_host_files_to_clipboard(
    batch_id: &str,
    filenames: &[String],
    tracker: &Mutex<ClipboardTracker>,
) -> usize {
    if !is_safe_batch_id(batch_id) || filenames.is_empty() {
        return 0;
    }
    let dir = clipboard_staging_root().join(batch_id);
    if !dir.is_dir() {
        return 0;
    }
    let mut paths = Vec::new();
    for raw in filenames.iter().take(MAX_CLIPBOARD_FILES_COUNT) {
        if let Some(safe) = sanitize_clip_filename(raw) {
            let candidate = dir.join(&safe);
            if candidate.is_file() {
                paths.push(candidate);
            }
        }
    }
    if paths.is_empty() {
        return 0;
    }
    let h = hash_file_paths(&paths);
    {
        let mut guard = tracker.lock().unwrap();
        guard.last_files_hash = Some(h);
        guard.last_text_hash = None;
        guard.last_image_hash = None;
    }
    if write_os_clipboard_files(&paths) {
        paths.len()
    } else {
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_clipboard_roundtrip_preserves_pixels_and_dimensions() {
        let w = 16u32;
        let h = 12u32;
        let mut rgba = Vec::with_capacity((w * h * 4) as usize);
        for y in 0..h {
            for x in 0..w {
                rgba.extend_from_slice(&[(x * 15) as u8, (y * 20) as u8, 180, 255]);
            }
        }
        let (b64, ew, eh) = encode_rgba_to_png_b64(w, h, &rgba).expect("encode png");
        assert_eq!((ew, eh), (w, h));
        let (dw, dh, decoded) = decode_png_b64_to_rgba(&b64).expect("decode png");
        assert_eq!((dw, dh), (w, h));
        assert_eq!(decoded, rgba);
    }

    #[test]
    fn rejects_invalid_or_oversized_png_payloads() {
        assert!(decode_png_b64_to_rgba("").is_none());
        assert!(decode_png_b64_to_rgba("not-valid-base64!!!").is_none());
        assert!(encode_rgba_to_png_b64(0, 10, &[]).is_none());
    }

    #[test]
    fn uri_list_and_batch_validators_block_traversal() {
        let parsed = parse_file_uri_list("copy\nfile:///home/user/My%20Doc.pdf\n#comment\nfile://localhost/tmp/a.png\n");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0], PathBuf::from("/home/user/My Doc.pdf"));
        assert_eq!(parsed[1], PathBuf::from("/tmp/a.png"));

        assert!(is_safe_batch_id("cb_17341234_1"));
        assert!(!is_safe_batch_id("../escape"));
        assert!(sanitize_clip_filename("report.pdf").is_some());
        assert!(sanitize_clip_filename("..").is_none());
    }
}
