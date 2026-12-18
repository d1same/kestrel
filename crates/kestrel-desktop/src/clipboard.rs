use arboard::{Clipboard, ImageData};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use image::{
    codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder},
    imageops::FilterType,
    ColorType, ImageEncoder, RgbaImage,
};
use kestrel_proto::ClipboardFileEntry;
use serde::Serialize;
use std::borrow::Cow;
use std::collections::HashSet;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Mutex,
};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_CLIPBOARD_TEXT_BYTES: usize = 512 * 1024;
const MAX_CLIPBOARD_PNG_BYTES: usize = 5_500_000;
const MAX_CLIPBOARD_PNG_B64_CHARS: usize = 8_000_000;
const MAX_CLIPBOARD_IMAGE_DIM: u32 = 8192;
const MAX_CLIPBOARD_FILES_COUNT: usize = 20;
const MAX_CLIPBOARD_FILES_TOTAL_BYTES: u64 = 100 * 1024 * 1024;
const MAX_CHUNK_READ_BYTES: usize = 256 * 1024;

#[derive(Default)]
struct Tracker {
    last_text_hash: Option<[u8; 32]>,
    last_image_hash: Option<[u8; 32]>,
    last_files_hash: Option<[u8; 32]>,
    #[cfg(target_os = "windows")]
    last_win_seq: Option<u32>,
    #[cfg(target_os = "macos")]
    last_mac_change_count: Option<i64>,
    watching_windows: HashSet<u64>,
    failed_batches: HashSet<String>,
    /// Strict allowlist of file paths observed directly on the user's native OS clipboard.
    /// Prevents any WebView/server script from reading arbitrary local files via IPC.
    allowed_read_paths: HashSet<PathBuf>,
}

pub enum PollResult {
    Event(NativeClipboardEvent),
    Unchanged,
    Busy,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NativeClipboardEvent {
    Text {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        req_id: Option<String>,
    },
    Image {
        png_b64: String,
        width: u32,
        height: u32,
        #[serde(skip_serializing_if = "Option::is_none")]
        req_id: Option<String>,
    },
    Files {
        files: Vec<ClipboardFileEntry>,
        #[serde(skip_serializing_if = "Option::is_none")]
        req_id: Option<String>,
    },
    FileChunk {
        req_id: String,
        data_b64: String,
        eof: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    StageResult {
        batch_id: String,
        ok: bool,
        count: usize,
    },
    Empty {
        #[serde(skip_serializing_if = "Option::is_none")]
        req_id: Option<String>,
    },
}

struct ActiveStageFile {
    batch_id: String,
    safe_name: String,
    file: std::fs::File,
    root_bytes_est: u64,
}

pub struct DesktopClipboard {
    tracker: Mutex<Tracker>,
    /// Serializes OS clipboard reads & writes so writes never race `poll_change()` and
    /// holds a persistent `arboard::Clipboard` so Linux X11 clipboard ownership never drops!
    io_cb: Mutex<Option<Clipboard>>,
    /// Keeps the current staged remote file open across chunks so Windows Defender never
    /// triggers `ERROR_SHARING_VIOLATION` between chunks and avoids O(N^2) dir walks.
    stage_writer: Mutex<Option<ActiveStageFile>>,
    watching: AtomicBool,
}

impl Default for DesktopClipboard {
    fn default() -> Self {
        Self::new()
    }
}

fn hash_text(text: &str) -> [u8; 32] {
    *blake3::hash(text.as_bytes()).as_bytes()
}

fn hash_rgba(width: u32, height: u32, rgba: &[u8]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    h.update(&width.to_le_bytes());
    h.update(&height.to_le_bytes());
    h.update(rgba);
    *h.finalize().as_bytes()
}

fn hash_file_paths(paths: &[PathBuf]) -> [u8; 32] {
    let mut h = blake3::Hasher::new();
    for p in paths {
        let full = p.to_string_lossy();
        h.update(full.as_bytes());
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

fn is_windows_reserved_filename(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or(name)
        .trim()
        .to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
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
    // Deterministically replace Windows-illegal chars (`:*?"<>|`) so files copied from
    // macOS/Linux (e.g. timestamps with colons) stage cleanly on Windows too!
    let mut cleaned: String = base
        .chars()
        .map(|c| match c {
            ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    while cleaned.ends_with(['.', ' ']) {
        cleaned.pop();
    }
    if cleaned.is_empty() || cleaned == "." || cleaned == ".." {
        return None;
    }
    if is_windows_reserved_filename(&cleaned) {
        cleaned.insert(0, '_');
    }
    Some(cleaned)
}

fn staging_root() -> PathBuf {
    #[cfg(unix)]
    {
        if let Ok(xdg) = std::env::var("XDG_RUNTIME_DIR") {
            if !xdg.trim().is_empty() {
                return PathBuf::from(xdg).join("kestrel-clipboard-local");
            }
        }
    }
    if let Some(proj) = directories::ProjectDirs::from("io", "kestrel", "kestrel-desktop") {
        return proj.cache_dir().join("clipboard-local");
    }
    std::env::temp_dir().join(format!("kestrel-clipboard-local-{}", std::process::id()))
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

fn dir_size_bytes(dir: &Path) -> u64 {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return 0;
    };
    let mut total = 0u64;
    for entry in rd.flatten() {
        if let Ok(m) = std::fs::symlink_metadata(entry.path()) {
            if m.is_file() {
                total = total.saturating_add(m.len());
            } else if m.is_dir() && !m.file_type().is_symlink() {
                total = total.saturating_add(dir_size_bytes(&entry.path()));
            }
        }
    }
    total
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
            if cur_w.max(cur_h) <= max_edge {
                continue;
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
    let mut reader = image::ImageReader::new(std::io::Cursor::new(&bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_CLIPBOARD_IMAGE_DIM);
    limits.max_image_height = Some(MAX_CLIPBOARD_IMAGE_DIM);
    limits.max_alloc = Some(256 * 1024 * 1024);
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
    dec_limits.max_alloc = Some(256 * 1024 * 1024);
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

#[cfg(any(target_os = "linux", test))]
fn parse_file_uri_list(raw: &str) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let t = line.trim();
        if t.is_empty() || t.starts_with('#') || t == "copy" || t == "cut" {
            continue;
        }
        if let Some(rest) = t.strip_prefix("file://") {
            let path_part = rest.strip_prefix("localhost").unwrap_or(rest);
            let bytes = path_part.as_bytes();
            let mut decoded = Vec::with_capacity(bytes.len());
            let mut i = 0;
            while i < bytes.len() {
                if bytes[i] == b'%' && i + 2 < bytes.len() {
                    let hi = (bytes[i + 1] as char).to_digit(16);
                    let lo = (bytes[i + 2] as char).to_digit(16);
                    if let (Some(h), Some(l)) = (hi, lo) {
                        decoded.push(((h << 4) | l) as u8);
                        i += 3;
                        continue;
                    }
                }
                decoded.push(bytes[i]);
                i += 1;
            }
            let s = String::from_utf8_lossy(&decoded).into_owned();
            if !s.is_empty() {
                out.push(PathBuf::from(s));
            }
        }
    }
    out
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
fn windows_clipboard_seq() -> u32 {
    extern "system" {
        fn GetClipboardSequenceNumber() -> u32;
    }
    unsafe { GetClipboardSequenceNumber() }
}

#[cfg(target_os = "macos")]
fn macos_pasteboard_change_count() -> Option<i64> {
    use std::ffi::c_void;
    #[link(name = "AppKit", kind = "framework")]
    extern "C" {
        fn objc_getClass(name: *const std::ffi::c_char) -> *mut c_void;
        fn sel_registerName(name: *const std::ffi::c_char) -> *mut c_void;
        fn objc_msgSend(obj: *mut c_void, sel: *mut c_void) -> *mut c_void;
    }
    unsafe {
        let cls = objc_getClass(c"NSPasteboard".as_ptr());
        if cls.is_null() {
            return None;
        }
        let sel_gp = sel_registerName(c"generalPasteboard".as_ptr());
        let sel_cc = sel_registerName(c"changeCount".as_ptr());
        let pb = objc_msgSend(cls, sel_gp);
        if pb.is_null() {
            return None;
        }
        Some(objc_msgSend(pb, sel_cc) as isize as i64)
    }
}

#[cfg(target_os = "windows")]
unsafe fn open_clipboard_with_retry() -> bool {
    use windows_sys::Win32::System::DataExchange::OpenClipboard;
    for attempt in 0..12 {
        if OpenClipboard(std::ptr::null_mut()) != 0 {
            return true;
        }
        if attempt < 11 {
            std::thread::sleep(Duration::from_millis(10));
        }
    }
    false
}

#[cfg(target_os = "windows")]
fn read_os_clipboard_files_checked() -> Result<Vec<PathBuf>, ()> {
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, IsClipboardFormatAvailable,
    };
    use windows_sys::Win32::UI::Shell::DragQueryFileW;

    const CF_HDROP: u32 = 15;
    unsafe {
        if IsClipboardFormatAvailable(CF_HDROP) == 0 {
            return Ok(Vec::new());
        }
        if !open_clipboard_with_retry() {
            return Err(());
        }
        let mut paths = Vec::new();
        let hdrop = GetClipboardData(CF_HDROP);
        if hdrop.is_null() {
            CloseClipboard();
            return Err(());
        }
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
        CloseClipboard();
        Ok(paths)
    }
}

#[cfg(target_os = "windows")]
fn write_os_clipboard_files(paths: &[PathBuf]) -> bool {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, RegisterClipboardFormatW, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{
        GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE, GMEM_ZEROINIT,
    };
    use windows_sys::Win32::UI::Shell::DROPFILES;

    const CF_HDROP: u32 = 15;
    const DROPEFFECT_COPY: u32 = 1;
    if paths.is_empty() {
        return false;
    }

    let mut wide_chars: Vec<u16> = Vec::new();
    for p in paths {
        let s = p.to_string_lossy();
        let cleaned = s.strip_prefix(r"\\?\").unwrap_or(&s);
        wide_chars.extend(std::ffi::OsStr::new(cleaned).encode_wide());
        wide_chars.push(0);
    }
    wide_chars.push(0);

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

        if !open_clipboard_with_retry() {
            GlobalFree(hmem);
            return false;
        }
        if EmptyClipboard() == 0 {
            CloseClipboard();
            GlobalFree(hmem);
            return false;
        }
        let ok = !SetClipboardData(CF_HDROP, hmem).is_null();
        if ok {
            let fmt_name: Vec<u16> = "Preferred DropEffect\0".encode_utf16().collect();
            let cf_drop_effect = RegisterClipboardFormatW(fmt_name.as_ptr());
            if cf_drop_effect != 0 {
                let heff = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, 4);
                if !heff.is_null() {
                    let eptr = GlobalLock(heff) as *mut u32;
                    if !eptr.is_null() {
                        *eptr = DROPEFFECT_COPY;
                        GlobalUnlock(heff);
                        if SetClipboardData(cf_drop_effect, heff).is_null() {
                            GlobalFree(heff);
                        }
                    } else {
                        GlobalFree(heff);
                    }
                }
            }
        }
        CloseClipboard();
        if !ok {
            GlobalFree(hmem);
        }
        ok
    }
}

#[cfg(target_os = "macos")]
fn read_os_clipboard_files_checked() -> Result<Vec<PathBuf>, ()> {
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
        return Ok(Vec::new());
    };
    if !out.status.success() {
        return Ok(Vec::new());
    }
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter(|l| !l.is_empty())
        .take(MAX_CLIPBOARD_FILES_COUNT)
        .map(PathBuf::from)
        .collect())
}

#[cfg(target_os = "macos")]
fn write_os_clipboard_files(paths: &[PathBuf]) -> bool {
    if paths.is_empty() {
        return false;
    }
    // `use framework "AppKit"` MUST be at top-level (before `on run argv`) in AppleScript!
    let script = r#"use framework "AppKit"
on run argv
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
fn read_os_clipboard_files_checked() -> Result<Vec<PathBuf>, ()> {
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
        return Ok(Vec::new());
    };
    Ok(parse_file_uri_list(&String::from_utf8_lossy(&o.stdout))
        .into_iter()
        .take(MAX_CLIPBOARD_FILES_COUNT)
        .collect())
}

#[cfg(target_os = "linux")]
fn write_os_clipboard_files(paths: &[PathBuf]) -> bool {
    use std::process::{Command, Stdio};

    if paths.is_empty() {
        return false;
    }
    let uris: Vec<String> = paths.iter().map(|p| percent_encode_file_uri(p)).collect();
    let payload = format!("{}\r\n", uris.join("\r\n"));
    let is_wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let mut cmd = if is_wayland {
        let mut c = Command::new("wl-copy");
        c.args(["--type", "text/uri-list"]);
        c
    } else {
        let mut c = Command::new("xclip");
        c.args(["-selection", "clipboard", "-i", "-t", "text/uri-list"]);
        c
    };
    if let Ok(mut child) = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    {
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(payload.as_bytes());
        }
        return child.wait().map(|s| s.success()).unwrap_or(false);
    }
    false
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn read_os_clipboard_files_checked() -> Result<Vec<PathBuf>, ()> {
    Ok(Vec::new())
}

#[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
fn write_os_clipboard_files(_paths: &[PathBuf]) -> bool {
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

fn text_looks_like_image_accompaniment(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() {
        return true;
    }
    !t.contains('\n')
        && (t.starts_with("http://")
            || t.starts_with("https://")
            || t.starts_with("data:image/")
            || t.starts_with("file://"))
}

fn record_os_seq(g: &mut Tracker) {
    #[cfg(target_os = "windows")]
    {
        let seq = windows_clipboard_seq();
        if seq != 0 {
            g.last_win_seq = Some(seq);
        }
    }
    #[cfg(target_os = "macos")]
    {
        g.last_mac_change_count = macos_pasteboard_change_count();
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        let _ = g;
    }
}

fn evict_other_staging_batches(root: &Path, keep_batch_id: &str) {
    let Ok(rd) = std::fs::read_dir(root) else {
        return;
    };
    let mut dirs: Vec<(SystemTime, PathBuf)> = Vec::new();
    for entry in rd.flatten() {
        let path = entry.path();
        if path.file_name().and_then(|n| n.to_str()) == Some(keep_batch_id) {
            continue;
        }
        if let Ok(meta) = std::fs::symlink_metadata(&path) {
            if meta.is_dir() && !meta.file_type().is_symlink() {
                let mtime = meta.modified().unwrap_or(UNIX_EPOCH);
                dirs.push((mtime, path));
            }
        }
    }
    dirs.sort_by_key(|(t, _)| *t);
    for (_, path) in dirs {
        let _ = std::fs::remove_dir_all(path);
    }
}

impl DesktopClipboard {
    pub fn new() -> Self {
        Self {
            tracker: Mutex::new(Tracker::default()),
            io_cb: Mutex::new(None),
            stage_writer: Mutex::new(None),
            watching: AtomicBool::new(false),
        }
    }

    /// Track clipboard watching per-window so opening or closing a secondary popout window
    /// NEVER disables watching or wipes `allowed_read_paths` for an active main session!
    pub fn set_window_watching(&self, win_key: u64, enabled: bool) {
        let (should_seed, now_any) = {
            let mut g = self.tracker.lock().unwrap();
            let was_empty = g.watching_windows.is_empty();
            if enabled {
                g.watching_windows.insert(win_key);
            } else {
                g.watching_windows.remove(&win_key);
            }
            let is_empty = g.watching_windows.is_empty();
            if is_empty {
                g.allowed_read_paths.clear();
            }
            (was_empty && !is_empty, !is_empty)
        };
        if !now_any {
            self.watching.store(false, Ordering::SeqCst);
            return;
        }
        if should_seed {
            // Seed OS clipboard hashes BEFORE enabling the background poller so stale pre-session
            // content isn't blasted to the remote host on connect!
            let _io = self.io_cb.lock().unwrap();
            let files_opt = read_os_clipboard_files_checked().ok().and_then(|raw| {
                let valid = collect_valid_clipboard_files(&raw);
                if valid.is_empty() {
                    None
                } else {
                    let paths: Vec<PathBuf> = valid.into_iter().map(|(p, _)| p).collect();
                    let h = hash_file_paths(&paths);
                    Some((h, paths))
                }
            });
            let (text_opt, img_opt) = if let Ok(mut cb) = Clipboard::new() {
                let t = cb
                    .get_text()
                    .ok()
                    .filter(|t| !t.is_empty() && t.len() <= MAX_CLIPBOARD_TEXT_BYTES)
                    .map(|t| hash_text(&t));
                let i = cb
                    .get_image()
                    .ok()
                    .filter(|img| img.width > 0 && img.height > 0)
                    .map(|img| hash_rgba(img.width as u32, img.height as u32, &img.bytes));
                (t, i)
            } else {
                (None, None)
            };
            drop(_io);
            let mut g = self.tracker.lock().unwrap();
            if let Some((h, paths)) = files_opt {
                g.last_files_hash = Some(h);
                for p in paths {
                    g.allowed_read_paths.insert(p);
                }
            }
            g.last_text_hash = text_opt;
            g.last_image_hash = img_opt;
            record_os_seq(&mut g);
        }
        self.watching.store(true, Ordering::SeqCst);
    }

    pub fn clear_all_watching(&self) {
        self.watching.store(false, Ordering::SeqCst);
        let mut g = self.tracker.lock().unwrap();
        g.watching_windows.clear();
        g.allowed_read_paths.clear();
    }

    pub fn is_watching(&self) -> bool {
        self.watching.load(Ordering::Relaxed)
    }

    pub fn is_window_watching(&self, win_key: u64) -> bool {
        self.tracker.lock().unwrap().watching_windows.contains(&win_key)
    }

    pub fn write_text(&self, text: String) {
        if text.is_empty() || text.len() > MAX_CLIPBOARD_TEXT_BYTES {
            return;
        }
        let clean = if text.contains('\0') {
            text.replace('\0', "")
        } else {
            text
        };
        let mut io = self.io_cb.lock().unwrap();
        if io.is_none() {
            *io = Clipboard::new().ok();
        }
        let Some(ref mut cb) = *io else { return };
        if cb.set_text(clean.clone()).is_err() {
            // Re-open clipboard handle once in case the OS handle went stale
            *io = Clipboard::new().ok();
            if let Some(ref mut cb2) = *io {
                if cb2.set_text(clean.clone()).is_err() {
                    return;
                }
            } else {
                return;
            }
        }
        let mut g = self.tracker.lock().unwrap();
        g.last_text_hash = Some(hash_text(&clean));
        g.last_image_hash = None;
        g.last_files_hash = None;
        record_os_seq(&mut g);
    }

    pub fn write_image_png_b64(&self, png_b64: &str) {
        let Some((w, h, rgba)) = decode_png_b64_to_rgba(png_b64) else {
            return;
        };
        let digest = hash_rgba(w, h, &rgba);
        let mut io = self.io_cb.lock().unwrap();
        if io.is_none() {
            *io = Clipboard::new().ok();
        }
        let Some(ref mut cb) = *io else { return };
        let img = ImageData {
            width: w as usize,
            height: h as usize,
            bytes: Cow::Owned(rgba),
        };
        if cb.set_image(img).is_err() {
            return;
        }
        let actual_hash = cb
            .get_image()
            .ok()
            .filter(|a| a.width > 0 && a.height > 0)
            .map(|a| hash_rgba(a.width as u32, a.height as u32, &a.bytes))
            .unwrap_or(digest);
        let mut g = self.tracker.lock().unwrap();
        g.last_image_hash = Some(actual_hash);
        g.last_text_hash = None;
        g.last_files_hash = None;
        record_os_seq(&mut g);
    }

    /// Streams a chunk of a file that is strictly present in `allowed_read_paths` (observed on OS clipboard).
    pub fn read_allowed_file_chunk(
        &self,
        req_id: String,
        raw_path: &str,
        offset: u64,
        len: usize,
    ) -> NativeClipboardEvent {
        let candidate = PathBuf::from(raw_path);
        let allowed = {
            let g = self.tracker.lock().unwrap();
            g.allowed_read_paths.contains(&candidate)
        };
        if !allowed {
            return NativeClipboardEvent::FileChunk {
                req_id,
                data_b64: String::new(),
                eof: true,
                error: Some("path is not on the local OS clipboard".into()),
            };
        }
        let read_len = len.clamp(1, MAX_CHUNK_READ_BYTES);
        let Ok(mut f) = std::fs::File::open(&candidate) else {
            return NativeClipboardEvent::FileChunk {
                req_id,
                data_b64: String::new(),
                eof: true,
                error: Some("could not open copied file".into()),
            };
        };
        let total = f.metadata().map(|m| m.len()).unwrap_or(0);
        if offset >= total {
            return NativeClipboardEvent::FileChunk {
                req_id,
                data_b64: String::new(),
                eof: true,
                error: None,
            };
        }
        if f.seek(SeekFrom::Start(offset)).is_err() {
            return NativeClipboardEvent::FileChunk {
                req_id,
                data_b64: String::new(),
                eof: true,
                error: Some("seek failed".into()),
            };
        }
        let mut buf = vec![0u8; read_len];
        let Ok(n) = f.read(&mut buf) else {
            return NativeClipboardEvent::FileChunk {
                req_id,
                data_b64: String::new(),
                eof: true,
                error: Some("read failed".into()),
            };
        };
        buf.truncate(n);
        let eof = n == 0 || offset.saturating_add(n as u64) >= total;
        NativeClipboardEvent::FileChunk {
            req_id,
            data_b64: B64.encode(&buf),
            eof,
            error: None,
        }
    }

    fn mark_batch_failed(&self, batch_id: &str) {
        let mut g = self.tracker.lock().unwrap();
        if g.failed_batches.len() >= 64 {
            g.failed_batches.clear();
        }
        g.failed_batches.insert(batch_id.to_string());
    }

    fn close_stage_writer(&self) {
        if let Some(active) = self.stage_writer.lock().unwrap().take() {
            let _ = active.file.sync_all();
            drop(active.file);
        }
    }

    pub fn abort_staged_batch(&self, batch_id: &str) {
        if !is_safe_batch_id(batch_id) {
            return;
        }
        {
            let mut sw = self.stage_writer.lock().unwrap();
            if sw.as_ref().map(|a| a.batch_id.as_str()) == Some(batch_id) {
                sw.take();
            }
        }
        self.mark_batch_failed(batch_id);
        let dir = staging_root().join(batch_id);
        if is_safe_owned_dir(&dir) {
            let _ = std::fs::remove_dir_all(&dir);
        }
    }

    /// Writes a downloaded chunk from a remote copied file into the local temp clipboard staging folder.
    /// Keeps the file handle open across consecutive chunks of the same file so Windows Defender
    /// real-time scanning never locks the file between chunks (`ERROR_SHARING_VIOLATION`) and
    /// avoids rescanning the staging directory tree on every chunk.
    pub fn stage_download_chunk(
        &self,
        batch_id: &str,
        filename: &str,
        is_first: bool,
        data_b64: &str,
    ) -> bool {
        if !is_safe_batch_id(batch_id) {
            return false;
        }
        {
            let g = self.tracker.lock().unwrap();
            if g.failed_batches.contains(batch_id) {
                return false;
            }
        }
        let Some(safe_name) = sanitize_clip_filename(filename) else {
            self.close_stage_writer();
            self.mark_batch_failed(batch_id);
            return false;
        };
        let Ok(bytes) = B64.decode(data_b64.as_bytes()) else {
            self.close_stage_writer();
            self.mark_batch_failed(batch_id);
            return false;
        };

        // Fast path: continue streaming into the already-open file handle for this file!
        if !is_first {
            let mut sw = self.stage_writer.lock().unwrap();
            if let Some(ref mut active) = *sw {
                if active.batch_id == batch_id && active.safe_name == safe_name {
                    let next_total = active.root_bytes_est.saturating_add(bytes.len() as u64);
                    if next_total > MAX_CLIPBOARD_FILES_TOTAL_BYTES {
                        let root = staging_root();
                        evict_other_staging_batches(&root, batch_id);
                        let refreshed = dir_size_bytes(&root);
                        if refreshed.saturating_add(bytes.len() as u64)
                            > MAX_CLIPBOARD_FILES_TOTAL_BYTES
                        {
                            *sw = None;
                            drop(sw);
                            self.mark_batch_failed(batch_id);
                            return false;
                        }
                        active.root_bytes_est = refreshed;
                    }
                    if active.file.write_all(&bytes).is_err() {
                        *sw = None;
                        drop(sw);
                        self.mark_batch_failed(batch_id);
                        return false;
                    }
                    active.root_bytes_est = active.root_bytes_est.saturating_add(bytes.len() as u64);
                    return true;
                }
            }
        }

        // Switching files or starting a new file: close any prior open staging handle cleanly.
        self.close_stage_writer();

        let root = staging_root();
        if let Ok(sm) = std::fs::symlink_metadata(&root) {
            if sm.file_type().is_symlink() || !is_safe_owned_dir(&root) {
                self.mark_batch_failed(batch_id);
                return false;
            }
        } else if std::fs::create_dir_all(&root).is_err() {
            self.mark_batch_failed(batch_id);
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700));
        }
        if !is_safe_owned_dir(&root) {
            self.mark_batch_failed(batch_id);
            return false;
        }
        if is_first {
            prune_old_staging_dirs(&root);
        }
        let dir = root.join(batch_id);
        if let Ok(sm) = std::fs::symlink_metadata(&dir) {
            if sm.file_type().is_symlink() || !is_safe_owned_dir(&dir) {
                self.mark_batch_failed(batch_id);
                return false;
            }
        } else if std::fs::create_dir_all(&dir).is_err() {
            self.mark_batch_failed(batch_id);
            return false;
        }
        // Hard cumulative disk quota (100 MiB across all staged clipboard files) prevents
        // a malicious remote host or Quick-Support guest from filling local disk. If old
        // batches are consuming quota, evict them before rejecting the new transfer!
        let mut existing_bytes = dir_size_bytes(&root);
        if existing_bytes.saturating_add(bytes.len() as u64) > MAX_CLIPBOARD_FILES_TOTAL_BYTES {
            evict_other_staging_batches(&root, batch_id);
            existing_bytes = dir_size_bytes(&root);
            if existing_bytes.saturating_add(bytes.len() as u64) > MAX_CLIPBOARD_FILES_TOTAL_BYTES {
                self.mark_batch_failed(batch_id);
                return false;
            }
        }
        let target = dir.join(&safe_name);
        if let Ok(sm) = std::fs::symlink_metadata(&target) {
            if sm.file_type().is_symlink() {
                self.mark_batch_failed(batch_id);
                return false;
            }
        }
        let mut opts = std::fs::OpenOptions::new();
        opts.create(true).write(true);
        if is_first {
            opts.truncate(true);
        } else {
            opts.append(true);
        }
        let mut opened = None;
        for attempt in 0..8 {
            match opts.open(&target) {
                Ok(f) => {
                    opened = Some(f);
                    break;
                }
                Err(_) if attempt < 7 => {
                    std::thread::sleep(Duration::from_millis(25));
                }
                Err(_) => break,
            }
        }
        let Some(mut f) = opened else {
            self.mark_batch_failed(batch_id);
            return false;
        };
        if f.write_all(&bytes).is_err() {
            drop(f);
            self.mark_batch_failed(batch_id);
            return false;
        }
        *self.stage_writer.lock().unwrap() = Some(ActiveStageFile {
            batch_id: batch_id.to_string(),
            safe_name,
            file: f,
            root_bytes_est: existing_bytes.saturating_add(bytes.len() as u64),
        });
        true
    }

    /// Loads locally staged remote files onto the local OS file clipboard (`CF_HDROP` / Finder / Linux)
    /// so `Ctrl+V` pastes the actual files right into local Explorer/Finder/apps!
    pub fn commit_staged_files(&self, batch_id: &str, filenames: &[String]) -> usize {
        // Flush and close the active open staging file handle BEFORE Explorer/Finder reads it!
        self.close_stage_writer();
        if !is_safe_batch_id(batch_id) || filenames.is_empty() {
            return 0;
        }
        let had_failure = {
            let mut g = self.tracker.lock().unwrap();
            g.failed_batches.remove(batch_id)
        };
        let dir = staging_root().join(batch_id);
        if had_failure {
            let _ = std::fs::remove_dir_all(&dir);
            return 0;
        }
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
        // Serialize against background reads & write OS clipboard FIRST; update tracker ONLY on success!
        let wrote = {
            let _io = self.io_cb.lock().unwrap();
            write_os_clipboard_files(&paths)
        };
        if !wrote {
            return 0;
        }
        {
            let mut g = self.tracker.lock().unwrap();
            g.last_files_hash = Some(h);
            g.last_text_hash = None;
            g.last_image_hash = None;
            record_os_seq(&mut g);
        }
        paths.len()
    }

    fn read_current_checked(&self, req_id: Option<String>, force: bool) -> PollResult {
        // Hold `io_cb` only across raw OS clipboard access so PNG encoding never blocks writes.
        let (files_res, text_opt, img_opt, occupied) = {
            let mut io = self.io_cb.lock().unwrap();
            let files_res = read_os_clipboard_files_checked();
            match &files_res {
                Err(()) => return PollResult::Busy,
                Ok(raw) if !raw.is_empty() => (files_res, None, None, false),
                Ok(_) => {
                    // On explicit/paste reads (`force == true`), retry briefly if another app (e.g. a
                    // voice-to-text tool like Whisper) is still closing its Windows clipboard lock.
                    let attempts = if force { 5 } else { 2 };
                    let mut text_out = None;
                    let mut img_out = None;
                    let mut was_occupied = false;
                    for attempt in 0..attempts {
                        if io.is_none() {
                            *io = Clipboard::new().ok();
                        }
                        let Some(ref mut cb) = *io else {
                            was_occupied = true;
                            if attempt + 1 < attempts {
                                std::thread::sleep(Duration::from_millis(10));
                            }
                            continue;
                        };
                        was_occupied = false;
                        match cb.get_text() {
                            Ok(t) => {
                                if !t.is_empty() && t.len() <= MAX_CLIPBOARD_TEXT_BYTES {
                                    text_out = Some(t);
                                }
                            }
                            Err(arboard::Error::ClipboardOccupied) => {
                                was_occupied = true;
                            }
                            Err(_) => {}
                        }
                        match cb.get_image() {
                            Ok(img) if img.width > 0 && img.height > 0 => {
                                img_out = Some((
                                    img.width as u32,
                                    img.height as u32,
                                    img.bytes.into_owned(),
                                ));
                            }
                            Err(arboard::Error::ClipboardOccupied) => {
                                was_occupied = true;
                            }
                            _ => {}
                        }
                        if !was_occupied || text_out.is_some() || img_out.is_some() {
                            break;
                        }
                        if attempt + 1 < attempts {
                            std::thread::sleep(Duration::from_millis(10));
                        }
                    }
                    (files_res, text_out, img_out, was_occupied)
                }
            }
        };

        // 1. Copied OS files (Explorer / Finder / Linux Files)
        if let Ok(raw_files) = files_res {
            if !raw_files.is_empty() {
                let valid = collect_valid_clipboard_files(&raw_files);
                if !valid.is_empty() {
                    let valid_paths: Vec<PathBuf> = valid.iter().map(|(p, _)| p.clone()).collect();
                    let stage_root = staging_root();
                    // Never re-upload our own locally staged remote files back to the remote host!
                    if valid_paths.iter().all(|p| p.starts_with(&stage_root)) {
                        let mut g = self.tracker.lock().unwrap();
                        record_os_seq(&mut g);
                        return PollResult::Unchanged;
                    }
                    let h = hash_file_paths(&valid_paths);
                    let changed = {
                        let mut g = self.tracker.lock().unwrap();
                        if g.allowed_read_paths.len().saturating_add(valid_paths.len()) > 64 {
                            g.allowed_read_paths.clear();
                        }
                        for p in valid_paths {
                            g.allowed_read_paths.insert(p);
                        }
                        record_os_seq(&mut g);
                        if g.last_files_hash != Some(h) {
                            g.last_files_hash = Some(h);
                            g.last_text_hash = None;
                            g.last_image_hash = None;
                            true
                        } else {
                            false
                        }
                    };
                    if changed || force {
                        return PollResult::Event(NativeClipboardEvent::Files {
                            files: valid.into_iter().map(|(_, e)| e).collect(),
                            req_id,
                        });
                    }
                    return PollResult::Unchanged;
                }
                let mut g = self.tracker.lock().unwrap();
                record_os_seq(&mut g);
                return PollResult::Unchanged;
            }
        }

        if occupied && text_opt.is_none() && img_opt.is_none() {
            return PollResult::Busy;
        }

        let text_hash = text_opt.as_deref().map(hash_text);
        let img_hash = img_opt
            .as_ref()
            .map(|(w, h, bytes)| hash_rgba(*w, *h, bytes));

        let (text_changed, img_changed) = {
            let g = self.tracker.lock().unwrap();
            (
                text_hash.is_some() && g.last_text_hash != text_hash,
                img_hash.is_some() && g.last_image_hash != img_hash,
            )
        };

        // Multi-format Text + Image decision: store BOTH hashes together so dual-format copies
        // (e.g. "Copy Image" in Chrome putting URL text + bitmap, or Excel putting cells + bitmap)
        // NEVER ping-pong between Text and Image on consecutive polls!
        let prefer_image = match (&text_opt, &img_opt) {
            (Some(t), Some(_)) => {
                if img_changed && (!text_changed || text_looks_like_image_accompaniment(t)) {
                    true
                } else if text_changed {
                    false
                } else {
                    force && text_looks_like_image_accompaniment(t)
                }
            }
            (None, Some(_)) => img_changed || force,
            _ => false,
        };

        if prefer_image {
            if let Some((w, h, ref bytes)) = img_opt {
                if let Some((png_b64, ew, eh)) = encode_rgba_to_png_b64(w, h, bytes) {
                    let mut g = self.tracker.lock().unwrap();
                    g.last_image_hash = img_hash;
                    g.last_text_hash = text_hash;
                    g.last_files_hash = None;
                    record_os_seq(&mut g);
                    return PollResult::Event(NativeClipboardEvent::Image {
                        png_b64,
                        width: ew,
                        height: eh,
                        req_id,
                    });
                }
            }
        }

        if let Some(text) = text_opt {
            if text_changed || force {
                let mut g = self.tracker.lock().unwrap();
                g.last_text_hash = text_hash;
                g.last_image_hash = img_hash;
                g.last_files_hash = None;
                record_os_seq(&mut g);
                return PollResult::Event(NativeClipboardEvent::Text { text, req_id });
            }
        }

        if let Some((w, h, bytes)) = img_opt {
            if img_changed || force {
                if let Some((png_b64, ew, eh)) = encode_rgba_to_png_b64(w, h, &bytes) {
                    let mut g = self.tracker.lock().unwrap();
                    g.last_image_hash = img_hash;
                    g.last_text_hash = text_hash;
                    g.last_files_hash = None;
                    record_os_seq(&mut g);
                    return PollResult::Event(NativeClipboardEvent::Image {
                        png_b64,
                        width: ew,
                        height: eh,
                        req_id,
                    });
                }
            }
        }

        {
            let mut g = self.tracker.lock().unwrap();
            if text_hash.is_none() {
                g.last_text_hash = None;
            }
            if img_hash.is_none() {
                g.last_image_hash = None;
            }
            record_os_seq(&mut g);
        }
        PollResult::Unchanged
    }

    /// Reads the current local OS clipboard (files, text, or PNG image).
    pub fn read_current(&self, req_id: Option<String>, force: bool) -> NativeClipboardEvent {
        match self.read_current_checked(req_id.clone(), force) {
            PollResult::Event(ev) => ev,
            PollResult::Unchanged | PollResult::Busy => NativeClipboardEvent::Empty { req_id },
        }
    }

    /// Polls for any new local file, text, or image change (only called when `is_watching() == true`).
    /// Never advances OS sequence numbers when `PollResult::Busy` so transient clipboard locks retry!
    pub fn poll_change(&self) -> PollResult {
        if !self.is_watching() {
            return PollResult::Unchanged;
        }
        #[cfg(target_os = "windows")]
        {
            let seq = windows_clipboard_seq();
            if seq != 0 && self.tracker.lock().unwrap().last_win_seq == Some(seq) {
                return PollResult::Unchanged;
            }
        }
        #[cfg(target_os = "macos")]
        {
            if let Some(cnt) = macos_pasteboard_change_count() {
                if self.tracker.lock().unwrap().last_mac_change_count == Some(cnt) {
                    return PollResult::Unchanged;
                }
            }
        }
        self.read_current_checked(None, false)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn desktop_clipboard_png_roundtrip_and_allowlist_guard() {
        let rgba = vec![255u8, 64, 32, 255, 0, 128, 255, 255, 10, 20, 30, 255, 90, 80, 70, 255];
        let (b64, w, h) = encode_rgba_to_png_b64(2, 2, &rgba).expect("encode");
        assert_eq!((w, h), (2, 2));
        let (dw, dh, out) = decode_png_b64_to_rgba(&b64).expect("decode");
        assert_eq!((dw, dh), (2, 2));
        assert_eq!(out, rgba);

        // Security: arbitrary file reads not observed on OS clipboard MUST be rejected!
        let cb = DesktopClipboard::new();
        let ev = cb.read_allowed_file_chunk("r1".into(), "/etc/passwd", 0, 1024);
        match ev {
            NativeClipboardEvent::FileChunk { error, .. } => assert!(error.is_some()),
            _ => panic!("expected FileChunk error"),
        }

        // URI parsing & traversal checks
        let parsed = parse_file_uri_list("copy\nfile:///tmp/hello%20world.txt\n");
        assert_eq!(parsed, vec![PathBuf::from("/tmp/hello world.txt")]);
        assert!(!is_safe_batch_id("../bad"));
        assert!(sanitize_clip_filename("..").is_none());
    }

    #[test]
    fn multi_window_watching_and_failed_batch_blocking() {
        let cb = DesktopClipboard::new();
        assert!(!cb.is_watching());
        cb.set_window_watching(101, true);
        assert!(cb.is_watching());
        cb.set_window_watching(202, true);
        assert!(cb.is_watching());
        // Closing secondary popout window 202 must keep watching active for main window 101
        cb.set_window_watching(202, false);
        assert!(cb.is_watching());
        cb.set_window_watching(101, false);
        assert!(!cb.is_watching());

        // A failed chunk (invalid base64) poisons the batch so commit_staged_files refuses to commit!
        let batch = "test_fail_batch_99";
        assert!(cb.stage_download_chunk(batch, "a.txt", true, "aGVsbG8="));
        assert!(!cb.stage_download_chunk(batch, "a.txt", false, "!!!not-base64!!!"));
        assert_eq!(cb.commit_staged_files(batch, &["a.txt".to_string()]), 0);
    }

    #[test]
    fn multi_chunk_staging_cross_os_filenames_and_abort_cleanup() {
        // Cross-OS filenames (macOS/Linux colons, Windows reserved names, trailing dots) sanitize deterministically
        assert_eq!(
            sanitize_clip_filename("Screenshot 12:30:45.png").as_deref(),
            Some("Screenshot 12_30_45.png")
        );
        assert_eq!(sanitize_clip_filename("CON.txt").as_deref(), Some("_CON.txt"));
        assert_eq!(sanitize_clip_filename("notes... ").as_deref(), Some("notes"));

        let cb = DesktopClipboard::new();
        let batch = format!("test_multi_chunk_{}", std::process::id());
        let part1 = vec![0x41u8; 200_000];
        let part2 = vec![0x42u8; 150_000];
        let part3 = b"FINAL-TAIL".to_vec();
        let raw_name = "report 12:34.bin";
        assert!(cb.stage_download_chunk(&batch, raw_name, true, &B64.encode(&part1)));
        assert!(cb.stage_download_chunk(&batch, raw_name, false, &B64.encode(&part2)));
        assert!(cb.stage_download_chunk(&batch, raw_name, false, &B64.encode(&part3)));
        cb.close_stage_writer();

        let staged_path = staging_root()
            .join(&batch)
            .join(sanitize_clip_filename(raw_name).unwrap());
        let assembled = std::fs::read(&staged_path).expect("staged file readable");
        assert_eq!(assembled.len(), part1.len() + part2.len() + part3.len());
        assert_eq!(&assembled[..part1.len()], &part1[..]);
        assert_eq!(&assembled[part1.len()..part1.len() + part2.len()], &part2[..]);
        assert_eq!(&assembled[part1.len() + part2.len()..], &part3[..]);

        // Abort closes handle, deletes staged folder, and prevents subsequent commit
        cb.abort_staged_batch(&batch);
        assert!(!staging_root().join(&batch).exists());
        assert_eq!(cb.commit_staged_files(&batch, &[raw_name.to_string()]), 0);
    }
}
