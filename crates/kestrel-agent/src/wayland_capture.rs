//! Native zero-portal Wayland screen capture via `zwlr_screencopy_manager_v1` + persistent `wl_shm` mmap.
//! Works on Hyprland (Omarchy), Sway, River, LabWC, Niri, and other wlroots-based compositors at 60 FPS
//! with zero D-Bus screenshot portal spam and zero disk I/O.

use std::ffi::CString;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::sync::{Mutex, OnceLock};

use image::RgbaImage;
use wayland_client::protocol::{wl_buffer, wl_output, wl_registry, wl_shm, wl_shm_pool};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle, WEnum};
use wayland_protocols_wlr::screencopy::v1::client::{
    zwlr_screencopy_frame_v1, zwlr_screencopy_manager_v1,
};

struct OutputEntry {
    output: wl_output::WlOutput,
    x: i32,
    y: i32,
    width: u32,
    height: u32,
}

#[derive(Clone, Copy)]
struct FrameBufferDesc {
    format: wl_shm::Format,
    width: u32,
    height: u32,
    stride: u32,
}

struct CaptureState {
    shm: Option<wl_shm::WlShm>,
    manager: Option<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1>,
    manager_version: u32,
    outputs: Vec<OutputEntry>,
    pending_desc: Option<FrameBufferDesc>,
    buffer_done: bool,
    y_invert: bool,
    ready: bool,
    failed: bool,
}

impl CaptureState {
    fn new() -> Self {
        Self {
            shm: None,
            manager: None,
            manager_version: 0,
            outputs: Vec::new(),
            pending_desc: None,
            buffer_done: false,
            y_invert: false,
            ready: false,
            failed: false,
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for CaptureState {
    fn event(
        state: &mut Self,
        registry: &wl_registry::WlRegistry,
        event: wl_registry::Event,
        (): &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        if let wl_registry::Event::Global {
            name,
            interface,
            version,
        } = event
        {
            match interface.as_str() {
                "wl_shm" => {
                    state.shm = Some(registry.bind::<wl_shm::WlShm, _, _>(name, 1, qh, ()));
                }
                "zwlr_screencopy_manager_v1" => {
                    let v = version.min(3);
                    state.manager_version = v;
                    state.manager = Some(
                        registry.bind::<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, _, _>(
                            name,
                            v,
                            qh,
                            (),
                        ),
                    );
                }
                "wl_output" => {
                    let idx = state.outputs.len();
                    let out =
                        registry.bind::<wl_output::WlOutput, _, _>(name, version.min(4), qh, idx);
                    state.outputs.push(OutputEntry {
                        output: out,
                        x: 0,
                        y: 0,
                        width: 0,
                        height: 0,
                    });
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_shm::WlShm, ()> for CaptureState {
    fn event(
        _: &mut Self,
        _: &wl_shm::WlShm,
        _: wl_shm::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_shm_pool::WlShmPool, ()> for CaptureState {
    fn event(
        _: &mut Self,
        _: &wl_shm_pool::WlShmPool,
        _: wl_shm_pool::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_buffer::WlBuffer, ()> for CaptureState {
    fn event(
        _: &mut Self,
        _: &wl_buffer::WlBuffer,
        _: wl_buffer::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, usize> for CaptureState {
    fn event(
        state: &mut Self,
        _: &wl_output::WlOutput,
        event: wl_output::Event,
        &idx: &usize,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let Some(entry) = state.outputs.get_mut(idx) {
            match event {
                wl_output::Event::Geometry { x, y, .. } => {
                    entry.x = x;
                    entry.y = y;
                }
                wl_output::Event::Mode {
                    flags,
                    width,
                    height,
                    ..
                } => {
                    let is_current = match flags {
                        WEnum::Value(f) => f.contains(wl_output::Mode::Current),
                        WEnum::Unknown(bits) => (bits & 1) != 0,
                    };
                    if is_current || (entry.width == 0 && entry.height == 0) {
                        entry.width = width.max(0) as u32;
                        entry.height = height.max(0) as u32;
                    }
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1, ()> for CaptureState {
    fn event(
        _: &mut Self,
        _: &zwlr_screencopy_manager_v1::ZwlrScreencopyManagerV1,
        _: zwlr_screencopy_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1, ()> for CaptureState {
    fn event(
        state: &mut Self,
        _: &zwlr_screencopy_frame_v1::ZwlrScreencopyFrameV1,
        event: zwlr_screencopy_frame_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            zwlr_screencopy_frame_v1::Event::Buffer {
                format,
                width,
                height,
                stride,
            } => {
                if let WEnum::Value(fmt) = format {
                    if matches!(
                        fmt,
                        wl_shm::Format::Argb8888
                            | wl_shm::Format::Xrgb8888
                            | wl_shm::Format::Abgr8888
                            | wl_shm::Format::Xbgr8888
                    ) {
                        state.pending_desc = Some(FrameBufferDesc {
                            format: fmt,
                            width,
                            height,
                            stride,
                        });
                    }
                }
            }
            zwlr_screencopy_frame_v1::Event::BufferDone => {
                state.buffer_done = true;
            }
            zwlr_screencopy_frame_v1::Event::Flags { flags } => {
                state.y_invert = match flags {
                    WEnum::Value(f) => f.contains(zwlr_screencopy_frame_v1::Flags::YInvert),
                    WEnum::Unknown(bits) => (bits & 1) != 0,
                };
            }
            zwlr_screencopy_frame_v1::Event::Ready { .. } => {
                state.ready = true;
            }
            zwlr_screencopy_frame_v1::Event::Failed => {
                state.failed = true;
            }
            _ => {}
        }
    }
}

struct ShmSlot {
    _fd: OwnedFd,
    pool: wl_shm_pool::WlShmPool,
    buffer: wl_buffer::WlBuffer,
    ptr: *mut u8,
    size: usize,
    desc: FrameBufferDesc,
}

unsafe impl Send for ShmSlot {}

impl Drop for ShmSlot {
    fn drop(&mut self) {
        self.buffer.destroy();
        self.pool.destroy();
        if !self.ptr.is_null() && self.size > 0 {
            unsafe {
                libc::munmap(self.ptr as *mut libc::c_void, self.size);
            }
        }
    }
}

impl ShmSlot {
    fn create(
        shm: &wl_shm::WlShm,
        qh: &QueueHandle<CaptureState>,
        desc: FrameBufferDesc,
    ) -> Option<Self> {
        let size = (desc.stride as usize).checked_mul(desc.height as usize)?;
        if size == 0 || size > 128 * 1024 * 1024 {
            return None;
        }
        let name = CString::new("kestrel-screencopy").ok()?;
        let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
        if raw_fd < 0 {
            return None;
        }
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        if unsafe { libc::ftruncate(raw_fd, size as libc::off_t) } != 0 {
            return None;
        }
        let ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                raw_fd,
                0,
            )
        };
        if ptr == libc::MAP_FAILED {
            return None;
        }
        let pool = shm.create_pool(fd.as_fd(), size as i32, qh, ());
        let buffer = pool.create_buffer(
            0,
            desc.width as i32,
            desc.height as i32,
            desc.stride as i32,
            desc.format,
            qh,
            (),
        );
        Some(Self {
            _fd: fd,
            pool,
            buffer,
            ptr: ptr as *mut u8,
            size,
            desc,
        })
    }

    fn matches(&self, d: FrameBufferDesc) -> bool {
        self.desc.format == d.format
            && self.desc.width == d.width
            && self.desc.height == d.height
            && self.desc.stride == d.stride
    }
}

struct WlrScreencopySession {
    _conn: Connection,
    queue: EventQueue<CaptureState>,
    state: CaptureState,
    slot: Option<ShmSlot>,
}

impl WlrScreencopySession {
    fn connect() -> Option<Self> {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return None;
        }
        let conn = Connection::connect_to_env().ok()?;
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        let mut state = CaptureState::new();
        queue.roundtrip(&mut state).ok()?;
        // Second roundtrip receives wl_output geometry & current mode events
        queue.roundtrip(&mut state).ok()?;
        state.shm.as_ref()?;
        state.manager.as_ref()?;
        if state.outputs.is_empty() {
            return None;
        }
        state.outputs.sort_by_key(|o| (o.x, o.y));
        tracing::info!(
            outputs = state.outputs.len(),
            version = state.manager_version,
            "native Wayland zwlr_screencopy capture active (zero portal overhead)"
        );
        Some(Self {
            _conn: conn,
            queue,
            state,
            slot: None,
        })
    }

    fn capture_rgba(&mut self, monitor_idx: u32) -> Result<RgbaImage, ()> {
        let idx = (monitor_idx as usize).min(self.state.outputs.len().saturating_sub(1));
        let output = self.state.outputs.get(idx).ok_or(())?.output.clone();
        let manager = self.state.manager.clone().ok_or(())?;
        let shm = self.state.shm.clone().ok_or(())?;
        let qh = self.queue.handle();

        self.state.pending_desc = None;
        self.state.buffer_done = false;
        self.state.y_invert = false;
        self.state.ready = false;
        self.state.failed = false;

        // overlay_cursor = 1 so the compositor paints the hardware cursor onto the Wayland frame
        let frame = manager.capture_output(1, &output, &qh, ());
        if self.state.manager_version >= 3 {
            while !self.state.buffer_done && !self.state.failed {
                if self.queue.blocking_dispatch(&mut self.state).is_err() {
                    frame.destroy();
                    return Err(());
                }
            }
        } else if self.queue.roundtrip(&mut self.state).is_err() {
            frame.destroy();
            return Err(());
        }

        let Some(desc) = self.state.pending_desc else {
            frame.destroy();
            return Err(());
        };
        if self.state.failed || desc.width == 0 || desc.height == 0 {
            frame.destroy();
            return Err(());
        }

        if self.slot.as_ref().is_none_or(|s| !s.matches(desc)) {
            self.slot = ShmSlot::create(&shm, &qh, desc);
        }
        let Some(slot) = self.slot.as_ref() else {
            frame.destroy();
            return Err(());
        };

        frame.copy(&slot.buffer);
        while !self.state.ready && !self.state.failed {
            if self.queue.blocking_dispatch(&mut self.state).is_err() {
                frame.destroy();
                return Err(());
            }
        }
        frame.destroy();
        if self.state.failed || !self.state.ready {
            return Err(());
        }

        let w = desc.width as usize;
        let h = desc.height as usize;
        let stride = desc.stride as usize;
        let mut rgba = vec![0u8; w * h * 4];
        let src = unsafe { std::slice::from_raw_parts(slot.ptr, slot.size) };
        let is_bgra = matches!(
            desc.format,
            wl_shm::Format::Argb8888 | wl_shm::Format::Xrgb8888
        );
        let y_invert = self.state.y_invert;

        for y in 0..h {
            let src_y = if y_invert { h - 1 - y } else { y };
            let src_row = &src[src_y * stride..src_y * stride + w * 4];
            let dst_row = &mut rgba[y * w * 4..(y + 1) * w * 4];
            if is_bgra {
                let (dst_chunks, _) = dst_row.as_chunks_mut::<4>();
                let (src_chunks, _) = src_row.as_chunks::<4>();
                for (d, s) in dst_chunks.iter_mut().zip(src_chunks.iter()) {
                    d[0] = s[2];
                    d[1] = s[1];
                    d[2] = s[0];
                    d[3] = 255;
                }
            } else {
                dst_row.copy_from_slice(src_row);
                let (dst_chunks, _) = dst_row.as_chunks_mut::<4>();
                for d in dst_chunks.iter_mut() {
                    d[3] = 255;
                }
            }
        }

        RgbaImage::from_raw(desc.width, desc.height, rgba).ok_or(())
    }
}

enum SessionSlot {
    Uninit,
    Unsupported,
    Ready(WlrScreencopySession),
}

static SESSION: OnceLock<Mutex<SessionSlot>> = OnceLock::new();

/// Attempt fast native Wayland `zwlr_screencopy` capture.
/// Returns `Some(RgbaImage)` on wlroots/Hyprland/Sway compositors, or `None` to fall back to `xcap`.
pub fn try_capture_rgba(monitor_idx: u32) -> Option<RgbaImage> {
    let lock = SESSION.get_or_init(|| Mutex::new(SessionSlot::Uninit));
    let mut guard = lock.lock().ok()?;
    if matches!(*guard, SessionSlot::Uninit) {
        match WlrScreencopySession::connect() {
            Some(sess) => *guard = SessionSlot::Ready(sess),
            None => {
                *guard = SessionSlot::Unsupported;
                return None;
            }
        }
    }
    if let SessionSlot::Ready(ref mut sess) = *guard {
        match sess.capture_rgba(monitor_idx) {
            Ok(img) => return Some(img),
            Err(()) => {
                // Compositor or output may have reloaded; reconnect once on next frame
                *guard = SessionSlot::Uninit;
                return None;
            }
        }
    }
    None
}
