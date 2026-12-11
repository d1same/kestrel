use anyhow::{Context, Result};
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::{CompressionType, FilterType as PngFilter, PngEncoder};
use image::imageops::FilterType;
use image::{DynamicImage, ImageEncoder, Rgb, RgbImage};
#[cfg(windows)]
use image::RgbaImage;
use kestrel_proto::MonitorInfo;
use std::sync::{Mutex, OnceLock};
use xcap::Monitor;

static CAPTURE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

/// Sentinel monitor ID meaning "capture/control ALL monitors combined as one virtual desktop".
pub const ALL_MONITORS_ID: u32 = 999;

/// Return all physical monitors sorted deterministically left-to-right, then top-to-bottom
/// by virtual desktop `(x, y)` coordinates so Display 1 / 2 / 3 always match physical desk layout.
pub fn sorted_monitors() -> Vec<Monitor> {
    let mut monitors = Monitor::all().unwrap_or_default();
    monitors.sort_by_key(|m| (m.x().unwrap_or(0), m.y().unwrap_or(0)));
    monitors
}

/// Bounding box `(min_x, min_y, total_w, total_h)` spanning all physical monitors.
pub fn virtual_desktop_bounds() -> (i32, i32, u32, u32) {
    let monitors = sorted_monitors();
    if monitors.is_empty() {
        return (0, 0, 1920, 1080);
    }
    let mut min_x = i32::MAX;
    let mut min_y = i32::MAX;
    let mut max_x = i32::MIN;
    let mut max_y = i32::MIN;
    for m in &monitors {
        let x = m.x().unwrap_or(0);
        let y = m.y().unwrap_or(0);
        let w = m.width().unwrap_or(1920) as i32;
        let h = m.height().unwrap_or(1080) as i32;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x + w);
        max_y = max_y.max(y + h);
    }
    (
        min_x,
        min_y,
        (max_x - min_x).max(1) as u32,
        (max_y - min_y).max(1) as u32,
    )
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
    pub hash: [u8; 32],
    pub is_headless_fallback: bool,
}

pub struct EncodedFrame {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
    pub codec_byte: u8, // 0 = JPEG, 1 = PNG Lossless 4:4:4
}

/// Native Windows GDI fallback using `GetDC(NULL)` + `BitBlt` (`SRCCOPY`) for RDP / Virtual Displays
/// where `CreateDCW(monitor_name)` fails.
#[cfg(windows)]
fn capture_windows_gdi_region(x: i32, y: i32, width: u32, height: u32) -> Result<RgbaImage> {
    use windows_sys::Win32::Graphics::Gdi::{
        BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DeleteDC, DeleteObject, GetDC,
        GetDIBits, ReleaseDC, SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
        SRCCOPY,
    };

    let w = width as i32;
    let h = height as i32;
    if w <= 0 || h <= 0 {
        anyhow::bail!("invalid monitor dimensions {}x{}", w, h);
    }

    unsafe {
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

        let mut bgra = vec![0u8; (width * height * 4) as usize];
        let lines = GetDIBits(
            mem_dc,
            hbm,
            0,
            height,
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

        for px in bgra.chunks_exact_mut(4) {
            px.swap(0, 2);
            px[3] = 255;
        }

        RgbaImage::from_raw(width, height, bgra).context("construct RgbaImage from GDI buffer")
    }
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

    let hash = *blake3::hash(img.as_raw()).as_bytes();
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
    let monitors = sorted_monitors();
    if monitors.is_empty() {
        return Ok(generate_headless_status_frame(
            max_width.unwrap_or(1280).min(1280),
            720,
        ));
    }

    let rgba_res = if monitor_idx == ALL_MONITORS_ID && monitors.len() > 1 {
        let (vx, vy, vw, vh) = virtual_desktop_bounds();
        #[cfg(windows)]
        {
            capture_windows_gdi_region(vx, vy, vw, vh)
        }
        #[cfg(not(windows))]
        {
            let mut combined = image::RgbaImage::from_pixel(vw, vh, image::Rgba([6, 8, 13, 255]));
            for m in &monitors {
                if let Ok(img) = m.capture_image() {
                    let ox = (m.x().unwrap_or(0) - vx).max(0) as i64;
                    let oy = (m.y().unwrap_or(0) - vy).max(0) as i64;
                    image::imageops::overlay(&mut combined, &img, ox, oy);
                }
            }
            Ok(combined)
        }
    } else {
        let monitor = monitors
            .get(monitor_idx as usize)
            .or_else(|| monitors.first())
            .unwrap();
        match monitor.capture_image() {
            Ok(img) => Ok(img),
            Err(xcap_err) => {
                #[cfg(windows)]
                {
                    capture_windows_gdi_region(
                        monitor.x().unwrap_or(0),
                        monitor.y().unwrap_or(0),
                        monitor.width().unwrap_or(1920),
                        monitor.height().unwrap_or(1080),
                    )
                    .with_context(|| format!("xcap failed ({}) and GDI fallback failed", xcap_err))
                }
                #[cfg(not(windows))]
                {
                    Err(anyhow::anyhow!("capture screen: {}", xcap_err))
                }
            }
        }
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
    target_w = target_w.max(16);
    target_h = target_h.max(16);

    let dyn_img = DynamicImage::ImageRgba8(rgba);
    let resized = if target_w != orig_w || target_h != orig_h {
        dyn_img.resize_exact(target_w, target_h, FilterType::Triangle)
    } else {
        dyn_img
    };
    let rgb: RgbImage = resized.to_rgb8();
    let hash = *blake3::hash(rgb.as_raw()).as_bytes();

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
