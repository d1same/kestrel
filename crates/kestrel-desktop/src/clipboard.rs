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
    /// Strict allowlist of file paths observed directly on the user's native OS clipboard.
    /// Prevents any WebView/server script from reading arbitrary local files via IPC.
    allowed_read_paths: HashSet<PathBuf>,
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
    Empty {
        #[serde(skip_serializing_if = "Option::is_none")]
        req_id: Option<String>,
    },
}

pub struct DesktopClipboard {
    tracker: Mutex<Tracker>,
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
fn read_os_clipboard_files() -> Vec<PathBuf> {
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
fn write_os_clipboard_files(paths: &[PathBuf]) -> bool {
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
        wide_chars.extend(p.to_string_lossy().encode_utf16());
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
fn read_os_clipboard_files() -> Vec<PathBuf> {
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
fn write_os_clipboard_files(paths: &[PathBuf]) -> bool {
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
fn read_os_clipboard_files() -> Vec<PathBuf> {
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
fn write_os_clipboard_files(paths: &[PathBuf]) -> bool {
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
fn read_os_clipboard_files() -> Vec<PathBuf> {
    Vec::new()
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

impl DesktopClipboard {
    pub fn new() -> Self {
        Self {
            tracker: Mutex::new(Tracker::default()),
            watching: AtomicBool::new(false),
        }
    }

    pub fn set_watching(&self, enabled: bool) {
        let was = self.watching.swap(enabled, Ordering::SeqCst);
        if !enabled {
            let mut g = self.tracker.lock().unwrap();
            g.allowed_read_paths.clear();
            return;
        }
        if enabled && !was {
            let mut g = self.tracker.lock().unwrap();
            let files = read_os_clipboard_files();
            if !files.is_empty() {
                g.last_files_hash = Some(hash_file_paths(&files));
                g.allowed_read_paths = files.into_iter().collect();
            }
            if let Ok(mut cb) = Clipboard::new() {
                if let Ok(t) = cb.get_text() {
                    if !t.is_empty() && t.len() <= MAX_CLIPBOARD_TEXT_BYTES {
                        g.last_text_hash = Some(hash_text(&t));
                    }
                }
                if let Ok(img) = cb.get_image() {
                    if img.width > 0 && img.height > 0 {
                        g.last_image_hash =
                            Some(hash_rgba(img.width as u32, img.height as u32, &img.bytes));
                    }
                }
            }
        }
    }

    pub fn is_watching(&self) -> bool {
        self.watching.load(Ordering::Relaxed)
    }

    pub fn write_text(&self, text: String) {
        if text.is_empty() || text.len() > MAX_CLIPBOARD_TEXT_BYTES {
            return;
        }
        {
            let mut g = self.tracker.lock().unwrap();
            g.last_text_hash = Some(hash_text(&text));
            g.last_image_hash = None;
            g.last_files_hash = None;
            g.allowed_read_paths.clear();
        }
        if let Ok(mut cb) = Clipboard::new() {
            let _ = cb.set_text(text);
        }
    }

    pub fn write_image_png_b64(&self, png_b64: &str) {
        let Some((w, h, rgba)) = decode_png_b64_to_rgba(png_b64) else {
            return;
        };
        let digest = hash_rgba(w, h, &rgba);
        {
            let mut g = self.tracker.lock().unwrap();
            g.last_image_hash = Some(digest);
            g.last_text_hash = None;
            g.last_files_hash = None;
            g.allowed_read_paths.clear();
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
                        self.tracker.lock().unwrap().last_image_hash = Some(actual_hash);
                    }
                }
            }
        }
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

    /// Writes a downloaded chunk from a remote copied file into the local temp clipboard staging folder.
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
        let Some(safe_name) = sanitize_clip_filename(filename) else {
            return false;
        };
        let root = staging_root();
        if let Ok(sm) = std::fs::symlink_metadata(&root) {
            if sm.file_type().is_symlink() || !is_safe_owned_dir(&root) {
                return false;
            }
        } else if std::fs::create_dir_all(&root).is_err() {
            return false;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700));
        }
        if !is_safe_owned_dir(&root) {
            return false;
        }
        if is_first {
            prune_old_staging_dirs(&root);
        }
        let dir = root.join(batch_id);
        if let Ok(sm) = std::fs::symlink_metadata(&dir) {
            if sm.file_type().is_symlink() || !is_safe_owned_dir(&dir) {
                return false;
            }
        } else if std::fs::create_dir_all(&dir).is_err() {
            return false;
        }
        let Ok(bytes) = B64.decode(data_b64.as_bytes()) else {
            return false;
        };
        // Hard cumulative disk quota (100 MiB across all staged clipboard files) prevents
        // a malicious remote host or Quick-Support guest from filling local disk!
        let existing_bytes = dir_size_bytes(&root);
        if existing_bytes.saturating_add(bytes.len() as u64) > MAX_CLIPBOARD_FILES_TOTAL_BYTES {
            return false;
        }
        let target = dir.join(&safe_name);
        if let Ok(sm) = std::fs::symlink_metadata(&target) {
            if sm.file_type().is_symlink() {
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
        let Ok(mut f) = opts.open(&target) else {
            return false;
        };
        f.write_all(&bytes).is_ok()
    }

    /// Loads locally staged remote files onto the local OS file clipboard (`CF_HDROP` / Finder / Linux)
    /// so `Ctrl+V` pastes the actual files right into local Explorer/Finder/apps!
    pub fn commit_staged_files(&self, batch_id: &str, filenames: &[String]) -> usize {
        if !is_safe_batch_id(batch_id) || filenames.is_empty() {
            return 0;
        }
        let dir = staging_root().join(batch_id);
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
            let mut g = self.tracker.lock().unwrap();
            g.last_files_hash = Some(h);
            g.last_text_hash = None;
            g.last_image_hash = None;
            g.allowed_read_paths = paths.iter().cloned().collect();
        }
        if write_os_clipboard_files(&paths) {
            paths.len()
        } else {
            0
        }
    }

    /// Reads the current local OS clipboard (files, text, or PNG image).
    pub fn read_current(&self, req_id: Option<String>, force: bool) -> NativeClipboardEvent {
        // 1. Check copied OS files first (Explorer / Finder / Linux Files)
        let raw_files = read_os_clipboard_files();
        if !raw_files.is_empty() {
            let valid = collect_valid_clipboard_files(&raw_files);
            if !valid.is_empty() {
                let valid_paths: Vec<PathBuf> = valid.iter().map(|(p, _)| p.clone()).collect();
                let h = hash_file_paths(&valid_paths);
                let changed = {
                    let mut g = self.tracker.lock().unwrap();
                    g.allowed_read_paths = valid_paths.into_iter().collect();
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
                    return NativeClipboardEvent::Files {
                        files: valid.into_iter().map(|(_, e)| e).collect(),
                        req_id,
                    };
                }
            }
            return NativeClipboardEvent::Empty { req_id };
        }

        // On explicit/paste reads (`force == true`), retry briefly if another app (e.g. a
        // voice-to-text tool like Whisper) is still closing its Windows clipboard lock.
        let attempts = if force { 3 } else { 1 };
        let mut cb_opt = None;
        let mut text_opt = None;
        for attempt in 0..attempts {
            match Clipboard::new() {
                Ok(mut cb) => match cb.get_text() {
                    Ok(t) => {
                        if !t.is_empty() && t.len() <= MAX_CLIPBOARD_TEXT_BYTES {
                            text_opt = Some(t);
                        }
                        cb_opt = Some(cb);
                        break;
                    }
                    Err(arboard::Error::ClipboardOccupied) if attempt + 1 < attempts => {}
                    Err(_) => {
                        cb_opt = Some(cb);
                        break;
                    }
                },
                Err(_) if attempt + 1 < attempts => {}
                Err(_) => break,
            }
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        let Some(mut cb) = cb_opt else {
            return NativeClipboardEvent::Empty { req_id };
        };

        // 2. Check text
        if let Some(ref text) = text_opt {
            let h = hash_text(text);
            let changed = {
                let mut g = self.tracker.lock().unwrap();
                if g.last_text_hash != Some(h) {
                    g.last_text_hash = Some(h);
                    g.last_image_hash = None;
                    g.last_files_hash = None;
                    g.allowed_read_paths.clear();
                    true
                } else {
                    false
                }
            };
            if changed {
                return NativeClipboardEvent::Text {
                    text: text.clone(),
                    req_id,
                };
            }
        }

        // 3. Check image
        let img_opt = cb
            .get_image()
            .ok()
            .filter(|i| i.width > 0 && i.height > 0);
        if let Some(img) = img_opt {
            let w = img.width as u32;
            let h = img.height as u32;
            let digest = hash_rgba(w, h, &img.bytes);
            let changed = {
                let mut g = self.tracker.lock().unwrap();
                if g.last_image_hash != Some(digest) {
                    g.last_image_hash = Some(digest);
                    g.last_text_hash = None;
                    g.last_files_hash = None;
                    g.allowed_read_paths.clear();
                    true
                } else {
                    false
                }
            };
            if changed || force {
                if let Some((png_b64, ew, eh)) = encode_rgba_to_png_b64(w, h, &img.bytes) {
                    return NativeClipboardEvent::Image {
                        png_b64,
                        width: ew,
                        height: eh,
                        req_id,
                    };
                }
            }
        }

        if force {
            if let Some(text) = text_opt {
                return NativeClipboardEvent::Text { text, req_id };
            }
        }

        NativeClipboardEvent::Empty { req_id }
    }

    /// Polls for any new local file, text, or image change (only called when `is_watching() == true`).
    pub fn poll_change(&self) -> Option<NativeClipboardEvent> {
        if !self.is_watching() {
            return None;
        }
        // On Windows, skip opening/decoding the clipboard completely when the OS sequence number
        // hasn't changed (eliminates 450ms RGBA image decode / arboard churn during active sessions).
        #[cfg(windows)]
        {
            use std::sync::atomic::AtomicU32;
            static LAST_WIN_CLIP_SEQ: AtomicU32 = AtomicU32::new(0);
            extern "system" {
                fn GetClipboardSequenceNumber() -> u32;
            }
            let seq = unsafe { GetClipboardSequenceNumber() };
            if seq != 0 && LAST_WIN_CLIP_SEQ.swap(seq, Ordering::Relaxed) == seq {
                return None;
            }
        }
        match self.read_current(None, false) {
            NativeClipboardEvent::Empty { .. } => None,
            ev => Some(ev),
        }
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
}
