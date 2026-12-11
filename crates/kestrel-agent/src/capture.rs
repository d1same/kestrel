use anyhow::{Context, Result};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, ImageEncoder, Rgb, RgbImage};
use kestrel_proto::MonitorInfo;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use xcap::Monitor;

static CAPTURE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static BOUNDS_CACHE: OnceLock<Mutex<Option<(Instant, Vec<(i32, i32, u32, u32)>, (i32, i32, u32, u32))>>> =
    OnceLock::new();

/// Sentinel monitor ID meaning "capture/control ALL monitors combined as one virtual desktop".
pub const ALL_MONITORS_ID: u32 = 999;

/// Return all physical monitors sorted deterministically left-to-right, then top-to-bottom
/// by virtual desktop `(x, y)` coordinates so Display 1 / 2 / 3 always match physical desk layout.
pub fn sorted_monitors() -> Vec<Monitor> {
    let mut monitors = Monitor::all().unwrap_or_default();
    monitors.sort_by_key(|m| (m.x().unwrap_or(0), m.y().unwrap_or(0)));
    monitors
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

/// Fast single-pass Windows GDI capture (`GetDC(NULL)` + `BitBlt` `SRCCOPY`) with fused BGRA->RGB
/// conversion and optional downscaling in ONE allocation (zero `Monitor::all()`, zero RGBA swap,
/// zero `DynamicImage` intermediate copies).
#[cfg(windows)]
fn capture_windows_gdi_rgb(
    x: i32,
    y: i32,
    orig_w: u32,
    orig_h: u32,
    target_w: u32,
    target_h: u32,
) -> Result<RgbImage> {
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };

    let w = orig_w as i32;
    let h = orig_h as i32;
    if w <= 0 || h <= 0 {
        anyhow::bail!("invalid monitor dimensions {}x{}", w, h);
    }

    let bgra = unsafe {
        let screen_dc = GetDC(std::ptr::null_mut());
        if screen_dc.is_null() {
            anyhow::bail!("GetDC(NULL) returned null");
        }
        let mem_dc = CreateCompatibleDC(screen_dc);
        if mem_dc.is_null() {
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            anyhow::bail!("CreateCompatibleDC failed");
        }
        let hbm = CreateCompatibleBitmap(screen_dc, w, h);
        if hbm.is_null() {
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            anyhow::bail!("CreateCompatibleBitmap failed");
        }
        let old = SelectObject(mem_dc, hbm);
        let blt_ok = BitBlt(mem_dc, 0, 0, w, h, screen_dc, x, y, SRCCOPY);
        if blt_ok == 0 {
            SelectObject(mem_dc, old);
            DeleteObject(hbm);
            DeleteDC(mem_dc);
            ReleaseDC(std::ptr::null_mut(), screen_dc);
            anyhow::bail!("BitBlt failed (desktop locked or non-interactive session)");
        }

        let mut bmi = BITMAPINFO {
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
            bmiColors: [std::mem::zeroed()],
        };

        let mut bgra = vec![0u8; (orig_w as usize) * (orig_h as usize) * 4];
        let lines = GetDIBits(
            mem_dc,
            hbm,
            0,
            orig_h,
            bgra.as_mut_ptr() as *mut _,
            &mut bmi,
            DIB_RGB_COLORS,
        );

        SelectObject(mem_dc, old);
        DeleteObject(hbm);
        DeleteDC(mem_dc);
        ReleaseDC(std::ptr::null_mut(), screen_dc);

        if lines == 0 {
            anyhow::bail!("GetDIBits failed");
        }
        bgra
    };

    let tw = target_w as usize;
    let th = target_h as usize;
    let ow = orig_w as usize;
    let oh = orig_h as usize;
    let mut rgb = vec![0u8; tw * th * 3];

    if tw == ow && th == oh {
        for (dst, src) in rgb.chunks_exact_mut(3).zip(bgra.chunks_exact(4)) {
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
            let dst_row = &mut rgb[ty * tw * 3..(ty + 1) * tw * 3];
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

    RgbImage::from_raw(target_w, target_h, rgb).context("construct RgbImage from GDI buffer")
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
    // Serialize OS capture calls across concurrent multi-monitor sessions (prevents GDI/DXGI contention)
    let _cap_guard = CAPTURE_LOCK.get_or_init(|| Mutex::new(())).lock().unwrap();

    // Fast path on Windows: single-pass GDI BitBlt + fused BGRA->RGB + fused downscale using cached
    // monitor bounds (zero `Monitor::all()` per frame, zero RGBA intermediate allocations).
    #[cfg(windows)]
    {
        let (x, y, orig_w, orig_h) = cached_monitor_bounds(monitor_idx);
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

        if let Ok(rgb) = capture_windows_gdi_rgb(x, y, orig_w, orig_h, target_w, target_h) {
            let hash = fast_frame_hash(rgb.as_raw());
            return Ok(RawCapturedImage {
                rgb,
                width: target_w,
                height: target_h,
                hash,
                is_headless_fallback: false,
            });
        }
    }

    let monitors = sorted_monitors();
    if monitors.is_empty() {
        return Ok(generate_headless_status_frame(
            max_width.unwrap_or(1280).min(1280),
            720,
        ));
    }

    let rgba_res = if monitor_idx == ALL_MONITORS_ID && monitors.len() > 1 {
        let (vx, vy, vw, vh) = virtual_desktop_bounds();
        let mut combined = image::RgbaImage::from_pixel(vw, vh, image::Rgba([6, 8, 13, 255]));
        for m in &monitors {
            if let Ok(img) = m.capture_image() {
                let ox = (m.x().unwrap_or(0) - vx).max(0) as i64;
                let oy = (m.y().unwrap_or(0) - vy).max(0) as i64;
                image::imageops::overlay(&mut combined, &img, ox, oy);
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
    };

    let rgba = match rgba_res {
        Ok(img) => img,
        Err(e) => {
            tracing::debug!(error = %e, "host display locked/headless; sending status frame");
            let w = max_width.unwrap_or(1280).min(1280);
            let h = (w * 9 / 16).max(180);
            return Ok(generate_headless_status_frame(w, h));
        }
    };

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
        // Fast direct RGBA -> RGB conversion without DynamicImage overhead
        let src = rgba.as_raw();
        let mut out = vec![0u8; (orig_w as usize) * (orig_h as usize) * 3];
        for (dst_px, src_px) in out.chunks_exact_mut(3).zip(src.chunks_exact(4)) {
            dst_px[0] = src_px[0];
            dst_px[1] = src_px[1];
            dst_px[2] = src_px[2];
        }
        RgbImage::from_raw(orig_w, orig_h, out).context("build RgbImage")?
    };
    let hash = fast_frame_hash(rgb.as_raw());

    Ok(RawCapturedImage {
        rgb,
        width: target_w,
        height: target_h,
        hash,
        is_headless_fallback: false,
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

/// Capture a tiny dashboard preview thumbnail (~12-20 KB).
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

        // 2. Verify capture_monitor_raw never panics even in locked/headless CI sessions
        let cap = capture_monitor_raw(0, 0.5, Some(640)).expect("capture or headless fallback");
        assert!(cap.width >= 320 && cap.height >= 180);
    }
}
