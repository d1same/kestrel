use anyhow::{Context, Result};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, ImageEncoder, Rgb, RgbImage};
use kestrel_proto::MonitorInfo;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use xcap::Monitor;

type RectBounds = (i32, i32, u32, u32);
type BoundsCacheEntry = (Instant, Vec<RectBounds>, RectBounds);

#[cfg(windows)]
struct GdiScratch {
    mem_dc: windows_sys::Win32::Graphics::Gdi::HDC,
    hbm: windows_sys::Win32::Graphics::Gdi::HBITMAP,
    old_obj: windows_sys::Win32::Graphics::Gdi::HGDIOBJ,
    bits: *mut u8,
    width: u32,
    height: u32,
}

#[cfg(windows)]
unsafe impl Send for GdiScratch {}

#[cfg(windows)]
impl Drop for GdiScratch {
    fn drop(&mut self) {
        use windows_sys::Win32::Graphics::Gdi::{DeleteDC, DeleteObject, SelectObject};
        unsafe {
            if !self.mem_dc.is_null() && !self.old_obj.is_null() {
                SelectObject(self.mem_dc, self.old_obj);
            }
            if !self.hbm.is_null() {
                DeleteObject(self.hbm);
            }
            if !self.mem_dc.is_null() {
                DeleteDC(self.mem_dc);
            }
        }
    }
}

#[cfg(windows)]
static CAPTURE_LOCK: OnceLock<Mutex<Option<GdiScratch>>> = OnceLock::new();
#[cfg(not(windows))]
static CAPTURE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static BOUNDS_CACHE: OnceLock<Mutex<Option<BoundsCacheEntry>>> = OnceLock::new();

/// Free the cached Win32 DIBSection bitmap when no remote streaming session is active,
/// returning idle agent memory immediately to ~20-35 MB.
pub fn release_gdi_scratch() {
    crate::dxgi_capture::release_dxgi();
    #[cfg(windows)]
    {
        if let Some(lock) = CAPTURE_LOCK.get() {
            if let Ok(mut guard) = lock.lock() {
                *guard = None;
            }
        }
    }
}

/// Sentinel monitor ID meaning "capture/control ALL monitors combined as one virtual desktop".
pub const ALL_MONITORS_ID: u32 = 999;

/// Return all physical monitors sorted deterministically left-to-right, then top-to-bottom
/// by virtual desktop `(x, y)` coordinates so Display 1 / 2 / 3 always match physical desk layout.
pub fn sorted_monitors() -> Vec<Monitor> {
    #[cfg(target_os = "linux")]
    ensure_linux_display_env();
    let mut monitors = Monitor::all().unwrap_or_default();
    monitors.sort_by_key(|m| (m.x().unwrap_or(0), m.y().unwrap_or(0)));
    monitors
}

/// Spawn a short-lived helper command (`caffeinate`, `xset`, etc.) on a detached thread that
/// waits for exit so Unix hosts NEVER accumulate `<defunct>` zombie processes over 24/7 uptime.
#[cfg(not(windows))]
fn spawn_reaped(program: &'static str, args: &'static [&'static str]) {
    std::thread::spawn(move || {
        let _ = std::process::Command::new(program)
            .args(args)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status();
    });
}

/// When a Linux agent starts at boot before desktop login (`systemd --user` with linger or system
/// service), `DISPLAY`/`WAYLAND_DISPLAY`/`XAUTHORITY` may not be populated yet. Probe standard
/// X11/Wayland sockets & Xauthority cookies serialized by a Mutex and only latch done once a live
/// display socket is discovered (so post-boot GUI logins automatically come online!).
#[cfg(target_os = "linux")]
pub(crate) fn ensure_linux_display_env() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static READY: AtomicBool = AtomicBool::new(false);
    static PROBE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    if READY.load(Ordering::Acquire) {
        return;
    }
    let _guard = PROBE_LOCK.lock().unwrap();
    if READY.load(Ordering::Relaxed) {
        return;
    }
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    let my_uid = unsafe { libc::geteuid() };
    // Security: when running as a root headless systemd service (UID 0), NEVER adopt an
    // unprivileged local user's /run/user/<uid> directory or /tmp/.X11-unix socket into the
    // root daemon's global environment (which would expose root GUI/clipboard/RMM/shell
    // children to unprivileged user IPC sockets).
    if my_uid == 0 {
        READY.store(true, Ordering::Release);
        return;
    }

    // 1. Discover own-UID Wayland socket in XDG_RUNTIME_DIR (wayland-0 .. wayland-4; Hyprland/Omarchy often uses wayland-1)
    if std::env::var_os("WAYLAND_DISPLAY").is_none() {
        if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
            for idx in 0..=4 {
                let name = format!("wayland-{}", idx);
                let sock = std::path::Path::new(&runtime_dir).join(&name);
                if let Ok(m) = std::fs::symlink_metadata(&sock) {
                    if !m.file_type().is_symlink()
                        && m.file_type().is_socket()
                        && m.uid() == my_uid
                    {
                        std::env::set_var("WAYLAND_DISPLAY", &name);
                        break;
                    }
                }
            }
        }
    }

    // 2. Discover active X11 display socket owned by this user or root (:0..:4)
    if std::env::var_os("DISPLAY").is_none() {
        for idx in 0..=4 {
            let sock = format!("/tmp/.X11-unix/X{}", idx);
            if let Ok(m) = std::fs::symlink_metadata(&sock) {
                if !m.file_type().is_symlink()
                    && m.file_type().is_socket()
                    && (m.uid() == my_uid || m.uid() == 0)
                {
                    std::env::set_var("DISPLAY", format!(":{}", idx));
                    break;
                }
            }
        }
    }

    // 3. Discover own-UID XAUTHORITY cookie without following symlinks
    if std::env::var_os("XAUTHORITY").is_none() {
        let mut candidates: Vec<std::path::PathBuf> = Vec::new();
        if let Ok(home) = std::env::var("HOME") {
            candidates.push(std::path::PathBuf::from(home).join(".Xauthority"));
        }
        if let Ok(runtime_dir) = std::env::var("XDG_RUNTIME_DIR") {
            let rd = std::path::PathBuf::from(runtime_dir);
            candidates.push(rd.join("gdm").join("Xauthority"));
            if let Ok(rd_entries) = std::fs::read_dir(&rd) {
                for e in rd_entries.flatten() {
                    if e.file_name().to_string_lossy().starts_with(".mutter-Xwaylandauth") {
                        candidates.push(e.path());
                    }
                }
            }
        }
        if let Some(found) = candidates.into_iter().find(|p| {
            std::fs::symlink_metadata(p)
                .map(|m| !m.file_type().is_symlink() && m.is_file() && m.uid() == my_uid)
                .unwrap_or(false)
        }) {
            std::env::set_var("XAUTHORITY", found);
        }
    }

    if std::env::var_os("DISPLAY").is_some() || std::env::var_os("WAYLAND_DISPLAY").is_some() {
        READY.store(true, Ordering::Release);
    }
}

/// Wake the host display on Windows (reclaim active/disconnected RDP to Console + DPMS wake),
/// macOS (`caffeinate -u` display wake), and Linux (`xset dpms force on` + `xset s reset`),
/// and invalidate cached capture buffers so the first frame is live non-black pixels.
pub fn prepare_display_for_remote_session() {
    invalidate_bounds_cache();
    #[cfg(windows)]
    {
        release_gdi_scratch();
        let _ = crate::win_service::reclaim_rdp_session_to_console();
        crate::win_service::wake_windows_display();
        let _ = crate::win_service::sync_thread_to_input_desktop();
        if crate::headless_display::ensure_usable_display_resolution(false) {
            invalidate_bounds_cache();
            release_gdi_scratch();
        }
    }
    #[cfg(target_os = "macos")]
    {
        spawn_reaped("/usr/bin/caffeinate", &["-u", "-t", "15"]);
    }
    #[cfg(target_os = "linux")]
    {
        ensure_linux_display_env();
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            spawn_reaped("hyprctl", &["dispatch", "dpms", "on"]);
        } else {
            spawn_reaped("xset", &["dpms", "force", "on"]);
            spawn_reaped("xset", &["s", "reset"]);
            if crate::headless_display::ensure_usable_display_resolution(false) {
                invalidate_bounds_cache();
            }
        }
    }
}

/// Keep the host display awake while a remote video session is actively streaming (throttled to
/// once every 25 seconds so there is zero overhead).
pub fn keep_display_awake_pulse() {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{SystemTime, UNIX_EPOCH};
    static LAST_PULSE_MS: AtomicU64 = AtomicU64::new(0);
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    let prev = LAST_PULSE_MS.load(Ordering::Relaxed);
    if now_ms.saturating_sub(prev) < 25_000 {
        return;
    }
    LAST_PULSE_MS.store(now_ms, Ordering::Relaxed);

    #[cfg(windows)]
    {
        use windows_sys::Win32::System::Power::{
            SetThreadExecutionState, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
        };
        unsafe {
            let _ = SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
        }
    }
    #[cfg(target_os = "macos")]
    {
        spawn_reaped("/usr/bin/caffeinate", &["-d", "-i", "-t", "35"]);
    }
    #[cfg(target_os = "linux")]
    {
        ensure_linux_display_env();
        spawn_reaped("xset", &["s", "reset"]);
    }
}

/// Fast sampled check (~512 pixels) for an all-black RGBA image from xcap (e.g. sleeping macOS/Linux display).
fn is_rgba_all_black(rgba: &[u8]) -> bool {
    let pixel_count = rgba.len() / 4;
    if pixel_count == 0 {
        return true;
    }
    let step = (pixel_count / 512).max(1);
    let mut idx = 0usize;
    while idx < pixel_count {
        let off = idx * 4;
        if rgba[off] > 2 || rgba[off + 1] > 2 || rgba[off + 2] > 2 {
            return false;
        }
        idx += step;
    }
    true
}

pub fn invalidate_bounds_cache() {
    if let Some(cache) = BOUNDS_CACHE.get() {
        if let Ok(mut guard) = cache.lock() {
            *guard = None;
        }
    }
}

/// Fast sampled check (~512 pixels in <5us) to detect a 100% pure-black GDI capture frame
/// (the classic signature of a stale post-RDP GDI context or sleeping Winlogon console display).
#[cfg(windows)]
fn is_bgra_all_black(bgra: &[u8]) -> bool {
    let pixel_count = bgra.len() / 4;
    if pixel_count == 0 {
        return true;
    }
    let step = (pixel_count / 512).max(1);
    let mut idx = 0usize;
    while idx < pixel_count {
        let off = idx * 4;
        if bgra[off] > 2 || bgra[off + 1] > 2 || bgra[off + 2] > 2 {
            return false;
        }
        idx += step;
    }
    true
}

/// Fast cached `(x, y, w, h)` lookup for mouse input (refreshes at most every 2s instead of
/// enumerating Win32 displays on every mouse pixel!).
pub fn cached_monitor_bounds(monitor_idx: u32) -> (i32, i32, u32, u32) {
    let cache = BOUNDS_CACHE.get_or_init(|| Mutex::new(None));
    let mut guard = cache.lock().unwrap();
    let needs_refresh = match *guard {
        Some((ts, _, _)) => ts.elapsed() > Duration::from_secs(2),
        None => true,
    };
    if needs_refresh {
        let mons = sorted_monitors();
        let per_mon: Vec<(i32, i32, u32, u32)> = mons
            .iter()
            .map(|m| {
                (
                    m.x().unwrap_or(0),
                    m.y().unwrap_or(0),
                    m.width().unwrap_or(1920),
                    m.height().unwrap_or(1080),
                )
            })
            .collect();
        let vbounds = compute_virtual_bounds(&per_mon);
        *guard = Some((Instant::now(), per_mon, vbounds));
    }
    if let Some((_, ref per_mon, vbounds)) = *guard {
        if monitor_idx == ALL_MONITORS_ID {
            return vbounds;
        }
        if let Some(&b) = per_mon.get(monitor_idx as usize).or_else(|| per_mon.first()) {
            return b;
        }
    }
    (0, 0, 1920, 1080)
}

fn compute_virtual_bounds(per_mon: &[(i32, i32, u32, u32)]) -> (i32, i32, u32, u32) {
    if per_mon.is_empty() {
        return (0, 0, 1920, 1080);
    }
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for &(x, y, w, h) in per_mon {
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + w as i32);
        max_y = max_y.max(y + h as i32);
    }
    (
        min_x,
        min_y,
        (max_x - min_x).max(1) as u32,
        (max_y - min_y).max(1) as u32,
    )
}

/// Bounding box `(min_x, min_y, total_w, total_h)` spanning all physical monitors.
pub fn virtual_desktop_bounds() -> (i32, i32, u32, u32) {
    cached_monitor_bounds(ALL_MONITORS_ID)
}

/// Ultra-fast strided FNV-1a frame fingerprint (<0.15ms on 4K vs ~15ms for full cryptographic BLAKE3).
#[inline]
fn fast_frame_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let step = if bytes.len() > 2_000_000 { 64 } else { 24 };
    let mut i = 0;
    while i + 8 <= bytes.len() {
        let word = u64::from_ne_bytes([
            bytes[i],
            bytes[i + 1],
            bytes[i + 2],
            bytes[i + 3],
            bytes[i + 4],
            bytes[i + 5],
            bytes[i + 6],
            bytes[i + 7],
        ]);
        h ^= word;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
        i += step;
    }
    h
}

pub fn list_monitors() -> Vec<MonitorInfo> {
    let monitors = sorted_monitors();
    monitors
        .into_iter()
        .enumerate()
        .map(|(idx, m)| MonitorInfo {
            id: idx as u32,
            name: m.name().unwrap_or_else(|_| format!("Display {}", idx + 1)),
            width: m.width().unwrap_or(1920),
            height: m.height().unwrap_or(1080),
            is_primary: m.is_primary().unwrap_or(idx == 0),
        })
        .collect()
}

pub struct RawCapturedImage {
    pub rgb: RgbImage,
    pub width: u32,
    pub height: u32,
    pub hash: u64,
    pub is_headless_fallback: bool,
}

pub struct EncodedFrame {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    pub codec_byte: u8, // 0 = JPEG, 1 = PNG Lossless 4:4:4
}

pub enum CaptureOutcome {
    Frame {
        frame: RawCapturedImage,
        bgra_hash: u64,
    },
    Unchanged {
        reuse_buf: Vec<u8>,
    },
}

/// Zero-copy, zero-`GetDIBits` Windows GDI capture (`CreateDIBSection` + `BitBlt` `SRCCOPY` + `GdiFlush`)
/// reusing both the DIBSection surface and the caller's RGB buffer across frames.
/// When `skip_if_unchanged` is true and the DIBSection pixel hash matches `prev_bgra_hash`,
/// skips BGRA->RGB conversion completely (<0.2ms idle check!).
#[cfg(windows)]
#[allow(clippy::too_many_arguments)]
fn capture_windows_gdi_reuse(
    scratch_slot: &mut Option<GdiScratch>,
    x: i32,
    y: i32,
    orig_w: u32,
    orig_h: u32,
    target_w: u32,
    target_h: u32,
    mut reuse_rgb: Vec<u8>,
    prev_bgra_hash: Option<u64>,
    skip_if_unchanged: bool,
    keep_scratch: bool,
) -> Result<CaptureOutcome> {
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, GdiFlush, GetDC, ReleaseDC,
        SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, SRCCOPY,
    };

    let w = orig_w as i32;
    let h = orig_h as i32;
    if w <= 0 || h <= 0 {
        anyhow::bail!("invalid monitor dimensions {}x{}", w, h);
    }

    // Prefer native Windows DXGI Desktop Duplication GPU capture (0-CPU idle wait, zero GDI BitBlt).
    // Automatically falls back to Win32 GDI BitBlt on Winlogon/UAC or virtual all-monitors desktop.
    if keep_scratch {
        match crate::dxgi_capture::try_capture_dxgi((x, y, orig_w, orig_h), skip_if_unchanged) {
            crate::dxgi_capture::DxgiFrameResult::Unchanged => {
                return Ok(CaptureOutcome::Unchanged {
                    reuse_buf: reuse_rgb,
                });
            }
            crate::dxgi_capture::DxgiFrameResult::Captured { bgra, width, height }
                if width == orig_w && height == orig_h && !is_bgra_all_black(&bgra) =>
            {
                let bgra_hash = fast_frame_hash(&bgra);
                if skip_if_unchanged && prev_bgra_hash == Some(bgra_hash) {
                    return Ok(CaptureOutcome::Unchanged {
                        reuse_buf: reuse_rgb,
                    });
                }
                let tw = target_w as usize;
                let th = target_h as usize;
                let ow = orig_w as usize;
                let oh = orig_h as usize;
                reuse_rgb.resize(tw * th * 3, 0);
                if tw == ow && th == oh {
                    let (dst_chunks, _) = reuse_rgb.as_chunks_mut::<3>();
                    let (src_chunks, _) = bgra.as_chunks::<4>();
                    for (dst, src) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
                        dst[0] = src[2];
                        dst[1] = src[1];
                        dst[2] = src[0];
                    }
                } else {
                    let x_step = (ow << 16) / tw;
                    let y_step = (oh << 16) / th;
                    let mut sy_fp = 0usize;
                    for ty in 0..th {
                        let sy = (sy_fp >> 16).min(oh - 1);
                        let src_row = &bgra[sy * ow * 4..(sy + 1) * ow * 4];
                        let dst_row = &mut reuse_rgb[ty * tw * 3..(ty + 1) * tw * 3];
                        let mut sx_fp = 0usize;
                        for tx in 0..tw {
                            let sx = ((sx_fp >> 16).min(ow - 1)) * 4;
                            let di = tx * 3;
                            dst_row[di] = src_row[sx + 2];
                            dst_row[di + 1] = src_row[sx + 1];
                            dst_row[di + 2] = src_row[sx];
                            sx_fp += x_step;
                        }
                        sy_fp += y_step;
                    }
                }
                let hash = fast_frame_hash(&reuse_rgb);
                let rgb = RgbImage::from_raw(target_w, target_h, reuse_rgb)
                    .context("construct RgbImage from DXGI staging texture")?;
                return Ok(CaptureOutcome::Frame {
                    frame: RawCapturedImage {
                        rgb,
                        width: target_w,
                        height: target_h,
                        hash,
                        is_headless_fallback: false,
                    },
                    bgra_hash,
                });
            }
            _ => {}
        }
    }

    // Input desktop sync is already handled once per frame in `capture_monitor_internal`.
    let screen_dc = unsafe { GetDC(std::ptr::null_mut()) };
    if screen_dc.is_null() {
        anyhow::bail!("GetDC(NULL) returned null");
    }

    let need_alloc = match scratch_slot.as_ref() {
        Some(s) => s.width != orig_w || s.height != orig_h,
        None => true,
    };
    if need_alloc {
        *scratch_slot = None;
        let mem_dc = unsafe { CreateCompatibleDC(screen_dc) };
        if mem_dc.is_null() {
            unsafe { ReleaseDC(std::ptr::null_mut(), screen_dc) };
            anyhow::bail!("CreateCompatibleDC failed");
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            bmiColors: [unsafe { std::mem::zeroed() }],
        };
        let mut bits_ptr: *mut std::ffi::c_void = std::ptr::null_mut();
        let hbm = unsafe {
            CreateDIBSection(
                mem_dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits_ptr,
                std::ptr::null_mut(),
                0,
            )
        };
        if hbm.is_null() || bits_ptr.is_null() {
            unsafe {
                DeleteDC(mem_dc);
                ReleaseDC(std::ptr::null_mut(), screen_dc);
            }
            anyhow::bail!("CreateDIBSection failed");
        }
        let old_obj = unsafe { SelectObject(mem_dc, hbm) };
        *scratch_slot = Some(GdiScratch {
            mem_dc,
            hbm,
            old_obj,
            bits: bits_ptr as *mut u8,
            width: orig_w,
            height: orig_h,
        });
    }

    let scratch = scratch_slot.as_ref().unwrap();
    let blt_ok = unsafe { BitBlt(scratch.mem_dc, 0, 0, w, h, screen_dc, x, y, SRCCOPY) };
    unsafe {
        if blt_ok != 0 {
            GdiFlush();
        }
        ReleaseDC(std::ptr::null_mut(), screen_dc);
    }
    if blt_ok == 0 {
        *scratch_slot = None;
        anyhow::bail!("BitBlt failed (desktop locked or non-interactive session)");
    }

    let bgra_len = (orig_w as usize) * (orig_h as usize) * 4;
    let bgra = unsafe { std::slice::from_raw_parts(scratch.bits, bgra_len) };
    {
        use std::sync::atomic::{AtomicU32, Ordering};
        static CONSECUTIVE_BLACK_GDI: AtomicU32 = AtomicU32::new(0);
        if is_bgra_all_black(bgra) {
            let streak = CONSECUTIVE_BLACK_GDI.fetch_add(1, Ordering::Relaxed) + 1;
            // Require sustained (~12+) all-black frames before assuming stale RDP/sleeping display,
            // so transient dark video fades or pure-black wallpapers never thrash GDI or tscon.
            if streak >= 12 {
                CONSECUTIVE_BLACK_GDI.store(0, Ordering::Relaxed);
                *scratch_slot = None;
                invalidate_bounds_cache();
                let _ = crate::win_service::reclaim_rdp_session_to_console();
                crate::win_service::wake_windows_display();
                anyhow::bail!(
                    "GDI BitBlt returned sustained all-black frames (post-RDP or sleeping display)"
                );
            }
        } else {
            CONSECUTIVE_BLACK_GDI.store(0, Ordering::Relaxed);
        }
    }
    let bgra_hash = fast_frame_hash(bgra);

    if skip_if_unchanged && prev_bgra_hash == Some(bgra_hash) {
        if !keep_scratch {
            *scratch_slot = None;
        }
        return Ok(CaptureOutcome::Unchanged {
            reuse_buf: reuse_rgb,
        });
    }

    let tw = target_w as usize;
    let th = target_h as usize;
    let ow = orig_w as usize;
    let oh = orig_h as usize;
    let rgb_len = tw * th * 3;
    reuse_rgb.resize(rgb_len, 0);

    if tw == ow && th == oh {
        let (dst_chunks, _) = reuse_rgb.as_chunks_mut::<3>();
        let (src_chunks, _) = bgra.as_chunks::<4>();
        for (dst, src) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
        }
    } else {
        // Fused downscale + BGRA->RGB in one tight pass (4x less memory bandwidth on 4K->1080p)
        let x_step = (ow << 16) / tw;
        let y_step = (oh << 16) / th;
        let mut sy_fp = 0usize;
        for ty in 0..th {
            let sy = (sy_fp >> 16).min(oh - 1);
            let src_row = &bgra[sy * ow * 4..(sy + 1) * ow * 4];
            let dst_row = &mut reuse_rgb[ty * tw * 3..(ty + 1) * tw * 3];
            let mut sx_fp = 0usize;
            for tx in 0..tw {
                let sx = ((sx_fp >> 16).min(ow - 1)) * 4;
                let di = tx * 3;
                dst_row[di] = src_row[sx + 2];
                dst_row[di + 1] = src_row[sx + 1];
                dst_row[di + 2] = src_row[sx];
                sx_fp += x_step;
            }
            sy_fp += y_step;
        }
    }

    if !keep_scratch {
        *scratch_slot = None;
    }

    let hash = fast_frame_hash(&reuse_rgb);
    let rgb = RgbImage::from_raw(target_w, target_h, reuse_rgb)
        .context("construct RgbImage from DIBSection")?;
    Ok(CaptureOutcome::Frame {
        frame: RawCapturedImage {
            rgb,
            width: target_w,
            height: target_h,
            hash,
            is_headless_fallback: false,
        },
        bgra_hash,
    })
}

/// Generate a sleek dark obsidian diagnostic status frame when the host OS display is locked,
/// headless, or awaiting Screen Recording permission — keeping the E2EE video pipeline alive
/// until interactive desktop pixels resume.
fn generate_headless_status_frame(width: u32, height: u32) -> RawCapturedImage {
    let w = width.clamp(320, 1280);
    let h = height.clamp(180, 720);
    let mut img = RgbImage::from_pixel(w, h, Rgb([11, 14, 20]));

    // Draw subtle obsidian grid & centered cyan/emerald status card frame
    for y in (0..h).step_by(32) {
        for x in 0..w {
            img.put_pixel(x, y, Rgb([17, 23, 34]));
        }
    }
    for x in (0..w).step_by(32) {
        for y in 0..h {
            img.put_pixel(x, y, Rgb([17, 23, 34]));
        }
    }

    let cw = (w * 52 / 100).max(200);
    let ch = (h * 34 / 100).max(90);
    let cx = (w - cw) / 2;
    let cy = (h - ch) / 2;

    for y in cy..(cy + ch) {
        for x in cx..(cx + cw) {
            let border = x == cx || x == cx + cw - 1 || y == cy || y == cy + ch - 1;
            let top_accent = y >= cy && y < cy + 3;
            if top_accent {
                img.put_pixel(x, y, Rgb([34, 211, 238])); // Kestrel cyan top accent
            } else if border {
                img.put_pixel(x, y, Rgb([31, 41, 55]));
            } else {
                img.put_pixel(x, y, Rgb([19, 24, 34]));
            }
        }
    }

    // Draw an emerald shield indicator in center of status card
    let sx = w / 2;
    let sy = cy + ch / 2;
    let r = (ch / 5).max(10) as i32;
    for dy in -r..=r {
        for dx in -r..=r {
            if dx * dx + dy * dy <= r * r {
                let px = (sx as i32 + dx).clamp(0, w as i32 - 1) as u32;
                let py = (sy as i32 + dy).clamp(0, h as i32 - 1) as u32;
                img.put_pixel(px, py, Rgb([16, 185, 129]));
            }
        }
    }

    let hash = fast_frame_hash(img.as_raw());
    RawCapturedImage {
        rgb: img,
        width: w,
        height: h,
        hash,
        is_headless_fallback: true,
    }
}

/// Capture raw RGB pixels for the selected monitor with automatic OS/virtual-display fallback.
pub fn capture_monitor_raw(
    monitor_idx: u32,
    scale: f32,
    max_width: Option<u32>,
) -> Result<RawCapturedImage> {
    match capture_monitor_internal(monitor_idx, scale, max_width, Vec::new(), None, false, false)? {
        CaptureOutcome::Frame { frame, .. } => Ok(frame),
        CaptureOutcome::Unchanged { .. } => unreachable!("skip_if_unchanged was false"),
    }
}

/// High-throughput streaming capture that reuses the Win32 DIBSection surface AND the caller's
/// RGB pixel buffer (`reuse_rgb`) with zero per-frame allocations in steady state.
pub fn capture_monitor_reuse(
    monitor_idx: u32,
    scale: f32,
    max_width: Option<u32>,
    reuse_rgb: Vec<u8>,
    prev_bgra_hash: Option<u64>,
    skip_if_unchanged: bool,
) -> Result<CaptureOutcome> {
    capture_monitor_internal(
        monitor_idx,
        scale,
        max_width,
        reuse_rgb,
        prev_bgra_hash,
        skip_if_unchanged,
        true,
    )
}

fn capture_monitor_internal(
    monitor_idx: u32,
    scale: f32,
    max_width: Option<u32>,
    mut reuse_rgb: Vec<u8>,
    prev_bgra_hash: Option<u64>,
    skip_if_unchanged: bool,
    keep_scratch: bool,
) -> Result<CaptureOutcome> {
    // Serialize OS capture calls across concurrent multi-monitor sessions (prevents GDI/DXGI contention)
    #[cfg(windows)]
    let mut cap_guard = CAPTURE_LOCK.get_or_init(|| Mutex::new(None)).lock().unwrap();
    #[cfg(not(windows))]
    let _cap_guard = CAPTURE_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();

    // Fast path on Windows: zero-copy CreateDIBSection BitBlt + fused BGRA->RGB + fused downscale
    // reusing both the GDI surface and `reuse_rgb` buffer across frames!
    #[cfg(windows)]
    {
        if crate::win_service::sync_thread_to_input_desktop() {
            *cap_guard = None;
            invalidate_bounds_cache();
        }
        let (mut x, mut y, mut orig_w, mut orig_h) = cached_monitor_bounds(monitor_idx);
        // If a physical monitor was unplugged mid-session and Windows dropped to 640x480 / 800x600
        // headless fallback, automatically recover to 1920x1080 (throttled to once per 15s).
        if orig_w <= 800 && orig_h <= 600 && crate::headless_display::ensure_usable_display_resolution(false) {
            *cap_guard = None;
            invalidate_bounds_cache();
            let refreshed = cached_monitor_bounds(monitor_idx);
            x = refreshed.0;
            y = refreshed.1;
            orig_w = refreshed.2;
            orig_h = refreshed.3;
        }
        let mut target_w = ((orig_w as f32) * scale.clamp(0.2, 1.0)).round() as u32;
        let mut target_h = ((orig_h as f32) * scale.clamp(0.2, 1.0)).round() as u32;
        if let Some(mw) = max_width {
            if target_w > mw && target_w > 0 {
                let ratio = mw as f32 / target_w as f32;
                target_w = mw;
                target_h = ((target_h as f32) * ratio).round().max(1.0) as u32;
            }
        }
        target_w = (target_w & !1).max(16);
        target_h = (target_h & !1).max(16);

        if let Ok(outcome) = capture_windows_gdi_reuse(
            &mut cap_guard,
            x,
            y,
            orig_w,
            orig_h,
            target_w,
            target_h,
            reuse_rgb,
            prev_bgra_hash,
            skip_if_unchanged,
            keep_scratch,
        ) {
            return Ok(outcome);
        }
        reuse_rgb = Vec::new();
    }
    #[cfg(not(windows))]
    let _ = keep_scratch;

    #[cfg(target_os = "linux")]
    let wayland_rgba = {
        ensure_linux_display_env();
        crate::wayland_capture::try_capture_rgba(monitor_idx)
    };
    #[cfg(not(target_os = "linux"))]
    let wayland_rgba: Option<image::RgbaImage> = None;

    let rgba_res = if let Some(img) = wayland_rgba {
        Ok(img)
    } else {
        let monitors = sorted_monitors();
        if monitors.is_empty() {
            let frame = generate_headless_status_frame(max_width.unwrap_or(1280).min(1280), 720);
            let hash = frame.hash;
            return Ok(CaptureOutcome::Frame {
                frame,
                bgra_hash: hash,
            });
        }

        if monitor_idx == ALL_MONITORS_ID && monitors.len() > 1 {
            let (vx, vy, vw, vh) = virtual_desktop_bounds();
            let mut combined = image::RgbaImage::from_pixel(vw, vh, image::Rgba([6, 8, 13, 255]));
            for m in &monitors {
                if let Ok(img) = m.capture_image() {
                    let ox = (m.x().unwrap_or(0) - vx).max(0) as i64;
                    let oy = (m.y().unwrap_or(0) - vy).max(0) as i64;
                    let mw = m.width().unwrap_or(img.width()).max(1);
                    let mh = m.height().unwrap_or(img.height()).max(1);
                    // On macOS Retina displays, `capture_image()` returns 2x physical pixels while
                    // `Monitor::x/y/width/height` are logical points — scale to logical bounds so
                    // displays never clip or overlap adjacent monitors.
                    if img.width() != mw || img.height() != mh {
                        let fitted = image::imageops::resize(
                            &img,
                            mw,
                            mh,
                            image::imageops::FilterType::Triangle,
                        );
                        image::imageops::overlay(&mut combined, &fitted, ox, oy);
                    } else {
                        image::imageops::overlay(&mut combined, &img, ox, oy);
                    }
                }
            }
            Ok(combined)
        } else {
            let monitor = monitors
                .get(monitor_idx as usize)
                .or_else(|| monitors.first())
                .unwrap();
            monitor
                .capture_image()
                .map_err(|xcap_err| anyhow::anyhow!("capture screen: {}", xcap_err))
        }
    };

    let rgba = match rgba_res {
        Ok(img) => {
            if is_rgba_all_black(img.as_raw()) {
                // Display is likely asleep or recovering from RDP/DPMS blank; wake asynchronously (reaped)
                #[cfg(target_os = "macos")]
                spawn_reaped("/usr/bin/caffeinate", &["-u", "-t", "5"]);
                #[cfg(target_os = "linux")]
                spawn_reaped("xset", &["dpms", "force", "on"]);
                #[cfg(windows)]
                {
                    let _ = crate::win_service::reclaim_rdp_session_to_console();
                    crate::win_service::wake_windows_display();
                }
            }
            img
        }
        Err(e) => {
            tracing::debug!(error = %e, "host display locked/headless; waking display & sending status frame");
            #[cfg(target_os = "macos")]
            spawn_reaped("/usr/bin/caffeinate", &["-u", "-t", "5"]);
            #[cfg(target_os = "linux")]
            {
                ensure_linux_display_env();
                spawn_reaped("xset", &["dpms", "force", "on"]);
            }
            #[cfg(windows)]
            {
                let _ = crate::win_service::reclaim_rdp_session_to_console();
                crate::win_service::wake_windows_display();
            }
            let w = max_width.unwrap_or(1280).min(1280);
            let h = (w * 9 / 16).max(180);
            let frame = generate_headless_status_frame(w, h);
            let hash = frame.hash;
            return Ok(CaptureOutcome::Frame {
                frame,
                bgra_hash: hash,
            });
        }
    };

    // Short-circuit unchanged static desktops on macOS/Linux BEFORE resizing & RGB conversion!
    let raw_rgba_hash = fast_frame_hash(rgba.as_raw());
    if skip_if_unchanged && prev_bgra_hash == Some(raw_rgba_hash) {
        return Ok(CaptureOutcome::Unchanged {
            reuse_buf: reuse_rgb,
        });
    }

    let orig_w = rgba.width();
    let orig_h = rgba.height();

    let mut target_w = ((orig_w as f32) * scale.clamp(0.2, 1.0)).round() as u32;
    let mut target_h = ((orig_h as f32) * scale.clamp(0.2, 1.0)).round() as u32;
    if let Some(mw) = max_width {
        if target_w > mw && target_w > 0 {
            let ratio = mw as f32 / target_w as f32;
            target_w = mw;
            target_h = ((target_h as f32) * ratio).round().max(1.0) as u32;
        }
    }
    target_w = (target_w & !1).max(16);
    target_h = (target_h & !1).max(16);

    let rgb: RgbImage = if target_w != orig_w || target_h != orig_h {
        let dyn_img = DynamicImage::ImageRgba8(rgba);
        dyn_img
            .resize_exact(target_w, target_h, FilterType::Nearest)
            .to_rgb8()
    } else {
        // Fast direct RGBA -> RGB conversion reusing caller buffer without DynamicImage overhead
        let src = rgba.as_raw();
        reuse_rgb.resize((orig_w as usize) * (orig_h as usize) * 3, 0);
        let (dst_chunks, _) = reuse_rgb.as_chunks_mut::<3>();
        let (src_chunks, _) = src.as_chunks::<4>();
        for (dst_px, src_px) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
            dst_px[0] = src_px[0];
            dst_px[1] = src_px[1];
            dst_px[2] = src_px[2];
        }
        RgbImage::from_raw(orig_w, orig_h, reuse_rgb).context("build RgbImage")?
    };
    let hash = fast_frame_hash(rgb.as_raw());

    Ok(CaptureOutcome::Frame {
        frame: RawCapturedImage {
            rgb,
            width: target_w,
            height: target_h,
            hash,
            is_headless_fallback: false,
        },
        bgra_hash: raw_rgba_hash,
    })
}

pub fn encode_jpeg(raw: &RawCapturedImage, quality: u8) -> Result<EncodedFrame> {
    let mut bytes = Vec::with_capacity((raw.width * raw.height / 10) as usize);
    let mut enc = JpegEncoder::new_with_quality(&mut bytes, quality.clamp(30, 96));
    enc.encode(
        raw.rgb.as_raw(),
        raw.width,
        raw.height,
        image::ExtendedColorType::Rgb8,
    )
    .context("encode jpeg")?;
    Ok(EncodedFrame {
        width: raw.width,
        height: raw.height,
        bytes,
        codec_byte: 0,
    })
}

/// Fast 100% pixel-exact lossless 4:4:4 RGB PNG encoder for photo/video grading still frames.
pub fn encode_png_lossless(raw: &RawCapturedImage) -> Result<EncodedFrame> {
    let mut bytes = Vec::with_capacity((raw.width * raw.height / 3) as usize);
    let enc = PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, PngFilter::Sub);
    enc.write_image(
        raw.rgb.as_raw(),
        raw.width,
        raw.height,
        image::ExtendedColorType::Rgb8,
    )
    .context("encode lossless png")?;
    Ok(EncodedFrame {
        width: raw.width,
        height: raw.height,
        bytes,
        codec_byte: 1,
    })
}

/// Dirty screen rectangle in pixel coordinates `(x, y, w, h)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirtyRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

impl DirtyRect {
    pub fn union(self, other: Self) -> Self {
        let min_x = self.x.min(other.x);
        let min_y = self.y.min(other.y);
        let max_x = (self.x + self.w).max(other.x + other.w);
        let max_y = (self.y + self.h).max(other.y + other.h);
        Self {
            x: min_x,
            y: min_y,
            w: max_x - min_x,
            h: max_y - min_y,
        }
    }
}

/// Compare two RGB24 frames of equal `(width, height)` in 64x64 pixel tiles using SIMD `memcmp`
/// (<0.5ms for 1080p) and merge contiguous dirty tiles into compact rectangles.
/// Returns `(merged_rects, total_dirty_pixels)`.
pub fn find_dirty_rects(
    prev_rgb: &[u8],
    curr_rgb: &[u8],
    width: u32,
    height: u32,
) -> (Vec<DirtyRect>, u64) {
    const TILE: u32 = 64;
    let stride = (width as usize) * 3;
    let expected = stride * (height as usize);
    if prev_rgb.len() != expected || curr_rgb.len() != expected || width == 0 || height == 0 {
        return (
            vec![DirtyRect {
                x: 0,
                y: 0,
                w: width,
                h: height,
            }],
            (width as u64) * (height as u64),
        );
    }

    let cols = width.div_ceil(TILE);
    let rows = height.div_ceil(TILE);
    let mut row_runs: Vec<DirtyRect> = Vec::new();
    let mut dirty_pixels = 0u64;

    for ty in 0..rows {
        let y0 = ty * TILE;
        let th = TILE.min(height - y0);
        let mut run_start_x: Option<u32> = None;
        let mut run_w: u32 = 0;

        for tx in 0..cols {
            let x0 = tx * TILE;
            let tw = TILE.min(width - x0);
            let row_bytes = (tw as usize) * 3;
            let x_off = (x0 as usize) * 3;

            let mut tile_dirty = false;
            for dy in 0..th {
                let off = ((y0 + dy) as usize) * stride + x_off;
                if prev_rgb[off..off + row_bytes] != curr_rgb[off..off + row_bytes] {
                    tile_dirty = true;
                    break;
                }
            }

            if tile_dirty {
                dirty_pixels += (tw as u64) * (th as u64);
                if run_start_x.is_some() {
                    run_w += tw;
                } else {
                    run_start_x = Some(x0);
                    run_w = tw;
                }
            } else if let Some(sx) = run_start_x.take() {
                row_runs.push(DirtyRect {
                    x: sx,
                    y: y0,
                    w: run_w,
                    h: th,
                });
                run_w = 0;
            }
        }
        if let Some(sx) = run_start_x {
            row_runs.push(DirtyRect {
                x: sx,
                y: y0,
                w: run_w,
                h: th,
            });
        }
    }

    if row_runs.is_empty() {
        return (Vec::new(), 0);
    }

    // Merge vertically adjacent runs with matching (x, w)
    let mut merged: Vec<DirtyRect> = Vec::with_capacity(row_runs.len());
    for r in row_runs {
        if let Some(prev) = merged
            .iter_mut()
            .rev()
            .find(|p| p.x == r.x && p.w == r.w && p.y + p.h == r.y)
        {
            prev.h += r.h;
        } else {
            merged.push(r);
        }
    }

    // Cap fragmentation: if > 20 scattered rects, collapse into one tight bounding box
    if merged.len() > 20 {
        let bbox = merged.into_iter().reduce(DirtyRect::union).unwrap();
        let bbox_px = (bbox.w as u64) * (bbox.h as u64);
        return (vec![bbox], bbox_px);
    }

    (merged, dirty_pixels)
}

/// Encode only the dirty rectangles into a single `codec_byte = 5` (`tile_delta`) binary packet:
/// `[rect_count: u16 BE]` followed by `[x: u16, y: u16, w: u16, h: u16, fmt: u8 (0=jpeg, 1=png), len: u32, data...]`.
pub fn encode_tile_delta(
    raw: &RawCapturedImage,
    rects: &[DirtyRect],
    quality: u8,
    lossless_png: bool,
) -> Result<EncodedFrame> {
    let stride = (raw.width as usize) * 3;
    let src = raw.rgb.as_raw();
    let max_count = rects.len().min(u16::MAX as usize);
    let mut out = Vec::with_capacity(2 + max_count * 4096);
    out.extend_from_slice(&0u16.to_be_bytes()); // Patched with exact written rect count below
    let mut written: u16 = 0;

    let mut scratch: Vec<u8> = Vec::new();
    let mut img_buf: Vec<u8> = Vec::new();

    for r in rects.iter().take(max_count) {
        if r.w == 0
            || r.h == 0
            || r.x > u16::MAX as u32
            || r.y > u16::MAX as u32
            || r.w > u16::MAX as u32
            || r.h > u16::MAX as u32
            || r.x.saturating_add(r.w) > raw.width
            || r.y.saturating_add(r.h) > raw.height
        {
            continue;
        }
        let rw = r.w as usize;
        let rh = r.h as usize;
        let row_bytes = rw * 3;
        scratch.clear();
        scratch.reserve(row_bytes * rh);
        let x_off = (r.x as usize) * 3;
        for dy in 0..rh {
            let off = ((r.y as usize) + dy) * stride + x_off;
            scratch.extend_from_slice(&src[off..off + row_bytes]);
        }

        img_buf.clear();
        let fmt_byte = if lossless_png {
            let enc = PngEncoder::new_with_quality(&mut img_buf, CompressionType::Fast, PngFilter::Sub);
            enc.write_image(&scratch, r.w, r.h, image::ExtendedColorType::Rgb8)
                .context("encode dirty tile png")?;
            1u8
        } else {
            let mut enc = JpegEncoder::new_with_quality(&mut img_buf, quality.clamp(35, 96));
            enc.encode(&scratch, r.w, r.h, image::ExtendedColorType::Rgb8)
                .context("encode dirty tile jpeg")?;
            0u8
        };

        out.extend_from_slice(&(r.x as u16).to_be_bytes());
        out.extend_from_slice(&(r.y as u16).to_be_bytes());
        out.extend_from_slice(&(r.w as u16).to_be_bytes());
        out.extend_from_slice(&(r.h as u16).to_be_bytes());
        out.push(fmt_byte);
        out.extend_from_slice(&(img_buf.len() as u32).to_be_bytes());
        out.extend_from_slice(&img_buf);
        written += 1;
    }

    out[0..2].copy_from_slice(&written.to_be_bytes());

    Ok(EncodedFrame {
        width: raw.width,
        height: raw.height,
        bytes: out,
        codec_byte: 5,
    })
}

/// Capture a tiny dashboard preview thumbnail (~12-20 KB), kept for optional diagnostics.
#[allow(dead_code)]
pub fn capture_thumbnail_b64() -> Option<String> {
    use base64::{engine::general_purpose::STANDARD as B64, Engine};
    match capture_monitor_raw(0, 0.5, Some(400)).and_then(|r| encode_jpeg(&r, 62)) {
        Ok(frame) => Some(B64.encode(frame.bytes)),
        Err(e) => {
            tracing::warn!(error = %e, "thumbnail capture failed");
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_lossless_444_roundtrip_and_capture_resilience() {
        // 1. Verify exact 4:4:4 RGB pixel preservation (zero chroma blur for photo/video grading)
        let raw = generate_headless_status_frame(320, 180);
        let jpg = encode_jpeg(&raw, 90).expect("jpeg encode");
        let png = encode_png_lossless(&raw).expect("png lossless encode");
        assert!(jpg.bytes.len() > 200);
        assert!(png.bytes.len() > 200);
        assert_eq!(png.codec_byte, 1);

        let decoded = image::load_from_memory_with_format(&png.bytes, image::ImageFormat::Png)
            .expect("decode png")
            .to_rgb8();
        assert_eq!(decoded.as_raw(), raw.rgb.as_raw(), "4:4:4 lossless PNG must preserve every RGB byte");

        // 2. Verify 64x64 dirty-tile delta detects exact changed patch & encodes compact tile packet
        let mut modified = raw.rgb.clone();
        for y in 10..40 {
            for x in 10..50 {
                modified.put_pixel(x, y, Rgb([255, 40, 10]));
            }
        }
        let (rects_same, px_same) = find_dirty_rects(raw.rgb.as_raw(), raw.rgb.as_raw(), raw.width, raw.height);
        assert!(rects_same.is_empty() && px_same == 0);
        let (rects_diff, px_diff) = find_dirty_rects(raw.rgb.as_raw(), modified.as_raw(), raw.width, raw.height);
        assert_eq!(rects_diff.len(), 1);
        assert_eq!(rects_diff[0], DirtyRect { x: 0, y: 0, w: 64, h: 64 });
        assert_eq!(px_diff, 64 * 64);
        let mod_raw = RawCapturedImage {
            rgb: modified,
            width: raw.width,
            height: raw.height,
            hash: 1,
            is_headless_fallback: true,
        };
        let delta = encode_tile_delta(&mod_raw, &rects_diff, 80, false).expect("encode tile delta");
        assert_eq!(delta.codec_byte, 5);
        assert_eq!(u16::from_be_bytes([delta.bytes[0], delta.bytes[1]]), 1);
        assert_eq!(delta.bytes[10], 0); // JPEG tile

        // Out-of-bounds rects must be skipped AND header count must reflect only actually encoded rects
        let mixed = vec![
            rects_diff[0],
            DirtyRect {
                x: 9999,
                y: 9999,
                w: 64,
                h: 64,
            },
        ];
        let delta2 = encode_tile_delta(&mod_raw, &mixed, 80, false).expect("encode mixed rects");
        assert_eq!(u16::from_be_bytes([delta2.bytes[0], delta2.bytes[1]]), 1);

        // 3. Verify capture_monitor_raw & zero-alloc capture_monitor_reuse never panic and clean up scratch
        let cap = capture_monitor_raw(0, 0.5, Some(640)).expect("capture or headless fallback");
        assert!(cap.width >= 320 && cap.height >= 180);

        let reuse = capture_monitor_reuse(0, 0.5, Some(640), Vec::new(), None, false)
            .expect("reuse capture first frame");
        let (buf, h) = match reuse {
            CaptureOutcome::Frame { frame, bgra_hash } => (frame.rgb.into_raw(), bgra_hash),
            CaptureOutcome::Unchanged { .. } => panic!("first frame with no hash must return Frame"),
        };
        let reuse2 = capture_monitor_reuse(0, 0.5, Some(640), buf, Some(h), true)
            .expect("reuse capture second frame");
        assert!(matches!(
            reuse2,
            CaptureOutcome::Frame { .. } | CaptureOutcome::Unchanged { .. }
        ));
        release_gdi_scratch();
    }
}
