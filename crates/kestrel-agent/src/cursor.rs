//! Native OS hardware cursor shape watcher for zero-lag local cursor rendering.
//! Maps standard OS cursor handles directly to native CSS cursor names (0 bytes image overhead)
//! and falls back to cached RGBA PNG bitmaps for custom application cursors.

use kestrel_crypto::SessionCipher;
use kestrel_proto::Capabilities;
#[cfg(windows)]
use kestrel_proto::{ChannelId, E2eePayload};
use std::sync::{Arc, Mutex};
#[cfg(windows)]
use std::time::Duration;
use tokio::sync::{mpsc, watch};

use crate::AgentOutbound;
#[cfg(windows)]
use crate::send_encrypted_payload;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CursorSnapshot {
    pub cursor_id: u64,
    pub css_kind: String,
    pub hotspot_x: u16,
    pub hotspot_y: u16,
    pub width: u16,
    pub height: u16,
    pub rgba_png_b64: Option<String>,
    pub visible: bool,
}

#[cfg(windows)]
mod win_cursor {
    use super::CursorSnapshot;
    use base64::{engine::general_purpose::STANDARD as B64, Engine};
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    use image::{ColorType, ImageEncoder};
    use std::collections::HashMap;
    use windows_sys::Win32::Graphics::Gdi::{
        CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
        BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetCursorInfo, GetIconInfo, LoadCursorW, CURSORINFO, CURSOR_SHOWING, HCURSOR, ICONINFO,
        IDC_APPSTARTING, IDC_ARROW, IDC_CROSS, IDC_HAND, IDC_HELP, IDC_IBEAM, IDC_NO, IDC_SIZEALL,
        IDC_SIZENESW, IDC_SIZENS, IDC_SIZENWSE, IDC_SIZEWE, IDC_WAIT,
    };

    pub struct WinCursorTracker {
        std_map: Vec<(usize, &'static str)>,
        custom_cache: HashMap<usize, CursorSnapshot>,
        last_handle: usize,
        last_visible: bool,
    }

    impl WinCursorTracker {
        pub fn new() -> Self {
            let mut std_map = Vec::new();
            let pairs: &[(*const u16, &'static str)] = &[
                (IDC_ARROW, "default"),
                (IDC_IBEAM, "text"),
                (IDC_HAND, "pointer"),
                (IDC_WAIT, "wait"),
                (IDC_APPSTARTING, "progress"),
                (IDC_CROSS, "crosshair"),
                (IDC_SIZEWE, "ew-resize"),
                (IDC_SIZENS, "ns-resize"),
                (IDC_SIZENWSE, "nwse-resize"),
                (IDC_SIZENESW, "nesw-resize"),
                (IDC_SIZEALL, "move"),
                (IDC_NO, "not-allowed"),
                (IDC_HELP, "help"),
            ];
            unsafe {
                for &(id, css) in pairs {
                    let h = LoadCursorW(std::ptr::null_mut(), id);
                    if !h.is_null() {
                        std_map.push((h as usize, css));
                    }
                }
            }
            Self {
                std_map,
                custom_cache: HashMap::new(),
                last_handle: 0,
                last_visible: true,
            }
        }

        pub fn poll(&mut self) -> Option<CursorSnapshot> {
            let mut ci: CURSORINFO = unsafe { std::mem::zeroed() };
            ci.cbSize = std::mem::size_of::<CURSORINFO>() as u32;
            let ok = unsafe { GetCursorInfo(&mut ci) };
            if ok == 0 {
                return None;
            }
            let visible = (ci.flags & CURSOR_SHOWING) != 0;
            let handle = ci.hCursor as usize;
            if handle == self.last_handle && visible == self.last_visible {
                return None;
            }
            self.last_handle = handle;
            self.last_visible = visible;

            if !visible || handle == 0 {
                // Never hide the viewer's local cursor on headless/no-mouse Windows desktops or
                // lock screens (DXGI capture does not bake hardware cursors into video frames).
                return Some(CursorSnapshot {
                    cursor_id: 0,
                    css_kind: "default".into(),
                    hotspot_x: 0,
                    hotspot_y: 0,
                    width: 0,
                    height: 0,
                    rgba_png_b64: None,
                    visible: true,
                });
            }

            for &(std_h, css) in &self.std_map {
                if std_h == handle {
                    return Some(CursorSnapshot {
                        cursor_id: handle as u64,
                        css_kind: css.into(),
                        hotspot_x: 0,
                        hotspot_y: 0,
                        width: 0,
                        height: 0,
                        rgba_png_b64: None,
                        visible: true,
                    });
                }
            }

            if let Some(cached) = self.custom_cache.get(&handle) {
                return Some(cached.clone());
            }

            let snap = extract_custom_cursor(ci.hCursor).unwrap_or(CursorSnapshot {
                cursor_id: handle as u64,
                css_kind: "default".into(),
                hotspot_x: 0,
                hotspot_y: 0,
                width: 0,
                height: 0,
                rgba_png_b64: None,
                visible: true,
            });
            if self.custom_cache.len() >= 32 {
                self.custom_cache.clear();
            }
            self.custom_cache.insert(handle, snap.clone());
            Some(snap)
        }
    }

    fn extract_custom_cursor(hcursor: HCURSOR) -> Option<CursorSnapshot> {
        let mut ii: ICONINFO = unsafe { std::mem::zeroed() };
        if unsafe { GetIconInfo(hcursor, &mut ii) } == 0 {
            return None;
        }
        let cleanup = || unsafe {
            if !ii.hbmColor.is_null() {
                DeleteObject(ii.hbmColor);
            }
            if !ii.hbmMask.is_null() {
                DeleteObject(ii.hbmMask);
            }
        };

        if ii.hbmColor.is_null() {
            cleanup();
            return None;
        }

        let mut bmp: BITMAP = unsafe { std::mem::zeroed() };
        let got = unsafe {
            GetObjectW(
                ii.hbmColor,
                std::mem::size_of::<BITMAP>() as i32,
                &mut bmp as *mut BITMAP as *mut std::ffi::c_void,
            )
        };
        if got == 0 || bmp.bmWidth <= 0 || bmp.bmHeight <= 0 || bmp.bmWidth > 64 || bmp.bmHeight > 64
        {
            cleanup();
            return None;
        }

        let w = bmp.bmWidth as u32;
        let h = bmp.bmHeight as u32;
        let dc = unsafe { CreateCompatibleDC(std::ptr::null_mut()) };
        if dc.is_null() {
            cleanup();
            return None;
        }

        let mut bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w as i32,
                biHeight: -(h as i32), // top-down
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
        let mut bgra = vec![0u8; (w * h * 4) as usize];
        let lines = unsafe {
            GetDIBits(
                dc,
                ii.hbmColor,
                0,
                h,
                bgra.as_mut_ptr() as *mut std::ffi::c_void,
                &mut bmi,
                DIB_RGB_COLORS,
            )
        };
        unsafe { DeleteDC(dc) };
        cleanup();

        if lines == 0 {
            return None;
        }

        // Convert BGRA -> RGBA and verify non-empty alpha
        let mut rgba = vec![0u8; bgra.len()];
        let mut any_alpha = false;
        let (dst_chunks, _) = rgba.as_chunks_mut::<4>();
        let (src_chunks, _) = bgra.as_chunks::<4>();
        for (dst, src) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
            dst[0] = src[2];
            dst[1] = src[1];
            dst[2] = src[0];
            dst[3] = src[3];
            if src[3] > 0 {
                any_alpha = true;
            }
        }
        if !any_alpha {
            return None;
        }

        // Chromium/WebView2 can reject CSS url() cursors larger than 32x32 on HiDPI displays.
        // Downscale oversized custom cursors cleanly to 32x32 while scaling hotspot proportionally.
        let (final_rgba, final_w, final_h, hx, hy) = if w > 32 || h > 32 {
            let img = image::RgbaImage::from_raw(w, h, rgba)?;
            let resized = image::imageops::resize(
                &img,
                32,
                32,
                image::imageops::FilterType::Triangle,
            );
            let sx = ((ii.xHotspot as u32) * 32 / w.max(1)).min(31) as u16;
            let sy = ((ii.yHotspot as u32) * 32 / h.max(1)).min(31) as u16;
            (resized.into_raw(), 32u32, 32u32, sx, sy)
        } else {
            (
                rgba,
                w,
                h,
                (ii.xHotspot as u16).min(w.saturating_sub(1) as u16),
                (ii.yHotspot as u16).min(h.saturating_sub(1) as u16),
            )
        };

        let mut png = Vec::with_capacity(1024);
        let enc = PngEncoder::new_with_quality(&mut png, CompressionType::Fast, FilterType::Sub);
        enc.write_image(&final_rgba, final_w, final_h, ColorType::Rgba8.into()).ok()?;

        Some(CursorSnapshot {
            cursor_id: hcursor as usize as u64,
            css_kind: "custom".into(),
            hotspot_x: hx,
            hotspot_y: hy,
            width: final_w as u16,
            height: final_h as u16,
            rgba_png_b64: Some(B64.encode(&png)),
            visible: true,
        })
    }
}

/// Spawn a lightweight per-session cursor shape watcher (~25 Hz) that only transmits when the
/// OS cursor shape or visibility actually changes.
pub fn spawn_cursor_watcher(
    session_id: String,
    cipher: Arc<Mutex<SessionCipher>>,
    granted_caps: Arc<Mutex<Capabilities>>,
    live_host_caps: Arc<Mutex<Capabilities>>,
    out_tx: mpsc::UnboundedSender<AgentOutbound>,
    stop_rx: watch::Receiver<bool>,
) {
    #[cfg(not(windows))]
    {
        let _ = (session_id, cipher, granted_caps, live_host_caps, out_tx, stop_rx);
    }

    #[cfg(windows)]
    std::thread::spawn(move || {
        crate::win_service::sync_thread_to_input_desktop();
        let mut tracker = win_cursor::WinCursorTracker::new();
        while !*stop_rx.borrow() {
            let allowed = granted_caps
                .lock()
                .unwrap()
                .intersect(*live_host_caps.lock().unwrap())
                .view_screen;
            if allowed {
                crate::win_service::sync_thread_to_input_desktop();
                if let Some(snap) = tracker.poll() {
                    let payload = E2eePayload::CursorUpdate {
                        cursor_id: snap.cursor_id,
                        css_kind: snap.css_kind,
                        hotspot_x: snap.hotspot_x,
                        hotspot_y: snap.hotspot_y,
                        width: snap.width,
                        height: snap.height,
                        rgba_png_b64: snap.rgba_png_b64,
                        visible: snap.visible,
                    };
                    if !send_encrypted_payload(
                        &session_id,
                        ChannelId::Cursor,
                        &payload,
                        &cipher,
                        &out_tx,
                    ) {
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(40));
        }
    });
}
