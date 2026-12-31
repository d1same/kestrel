//! Native zero-lag Wayland virtual pointer & keyboard driver for wlroots / Hyprland / Sway.
//! Fixes `enigo 0.3`'s broken `motion_absolute(..., u32::MAX, u32::MAX)` extent bug, eliminates
//! synchronous per-event Wayland roundtrips and per-keystroke tempfile keymap regeneration, and
//! avoids double-firing input into XWayland.

use std::ffi::CString;
use std::io::Write;
use std::os::fd::{AsFd, FromRawFd, OwnedFd};
use std::time::Instant;

use kestrel_proto::{MouseBtn, SpecialActionKind};
use wayland_client::protocol::{wl_output, wl_pointer, wl_registry, wl_seat};
use wayland_client::{Connection, Dispatch, EventQueue, QueueHandle};
use wayland_protocols_misc::zwp_virtual_keyboard_v1::client::{
    zwp_virtual_keyboard_manager_v1, zwp_virtual_keyboard_v1,
};
use wayland_protocols_wlr::virtual_pointer::v1::client::{
    zwlr_virtual_pointer_manager_v1, zwlr_virtual_pointer_v1,
};
use xkbcommon::xkb;

const ABS_EXTENT: u32 = 65_535;

// Linux evdev button codes (/usr/include/linux/input-event-codes.h)
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

// XKB standard modifier bitmasks (Shift=1<<0, Ctrl=1<<2, Alt=1<<3, Super/Logo=1<<6)
const MOD_SHIFT: u32 = 1 << 0;
const MOD_CTRL: u32 = 1 << 2;
const MOD_ALT: u32 = 1 << 3;
const MOD_SUPER: u32 = 1 << 6;

struct InputWaylandState {
    seat: Option<wl_seat::WlSeat>,
    outputs: Vec<wl_output::WlOutput>,
    vk_mgr: Option<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1>,
    vp_mgr: Option<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1>,
    vp_version: u32,
}

impl InputWaylandState {
    fn new() -> Self {
        Self {
            seat: None,
            outputs: Vec::new(),
            vk_mgr: None,
            vp_mgr: None,
            vp_version: 0,
        }
    }
}

impl Dispatch<wl_registry::WlRegistry, ()> for InputWaylandState {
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
                "wl_seat" => {
                    if state.seat.is_none() {
                        state.seat = Some(registry.bind::<wl_seat::WlSeat, _, _>(name, 1, qh, ()));
                    }
                }
                "wl_output" => {
                    state
                        .outputs
                        .push(registry.bind::<wl_output::WlOutput, _, _>(name, 1, qh, ()));
                }
                "zwp_virtual_keyboard_manager_v1" => {
                    state.vk_mgr = Some(
                        registry.bind::<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, _, _>(
                            name, 1, qh, (),
                        ),
                    );
                }
                "zwlr_virtual_pointer_manager_v1" => {
                    let v = version.min(2);
                    state.vp_version = v;
                    state.vp_mgr = Some(
                        registry.bind::<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1, _, _>(
                            name, v, qh, (),
                        ),
                    );
                }
                _ => {}
            }
        }
    }
}

impl Dispatch<wl_seat::WlSeat, ()> for InputWaylandState {
    fn event(
        _: &mut Self,
        _: &wl_seat::WlSeat,
        _: wl_seat::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<wl_output::WlOutput, ()> for InputWaylandState {
    fn event(
        _: &mut Self,
        _: &wl_output::WlOutput,
        _: wl_output::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1, ()>
    for InputWaylandState
{
    fn event(
        _: &mut Self,
        _: &zwp_virtual_keyboard_manager_v1::ZwpVirtualKeyboardManagerV1,
        _: zwp_virtual_keyboard_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1, ()> for InputWaylandState {
    fn event(
        _: &mut Self,
        _: &zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1,
        _: zwp_virtual_keyboard_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1, ()>
    for InputWaylandState
{
    fn event(
        _: &mut Self,
        _: &zwlr_virtual_pointer_manager_v1::ZwlrVirtualPointerManagerV1,
        _: zwlr_virtual_pointer_manager_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1, ()> for InputWaylandState {
    fn event(
        _: &mut Self,
        _: &zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1,
        _: zwlr_virtual_pointer_v1::Event,
        (): &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

pub struct WaylandInput {
    conn: Connection,
    _queue: EventQueue<InputWaylandState>,
    _state: InputWaylandState,
    vp: Option<zwlr_virtual_pointer_v1::ZwlrVirtualPointerV1>,
    vk: Option<zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1>,
    base_time: Instant,
    mods: u32,
}

impl WaylandInput {
    pub fn connect() -> Option<Self> {
        if std::env::var_os("WAYLAND_DISPLAY").is_none() {
            return None;
        }
        let conn = Connection::connect_to_env().ok()?;
        let mut queue = conn.new_event_queue();
        let qh = queue.handle();
        conn.display().get_registry(&qh, ());
        let mut state = InputWaylandState::new();
        queue.roundtrip(&mut state).ok()?;

        let vp = state.vp_mgr.as_ref().map(|mgr| {
            if state.vp_version >= 2 {
                mgr.create_virtual_pointer_with_output(
                    state.seat.as_ref(),
                    state.outputs.first(),
                    &qh,
                    (),
                )
            } else {
                mgr.create_virtual_pointer(state.seat.as_ref(), &qh, ())
            }
        });

        let vk = match (state.vk_mgr.as_ref(), state.seat.as_ref()) {
            (Some(mgr), Some(seat)) => {
                let kbd = mgr.create_virtual_keyboard(seat, &qh, ());
                if upload_us_xkb_keymap(&kbd) {
                    Some(kbd)
                } else {
                    kbd.destroy();
                    None
                }
            }
            _ => None,
        };

        if vp.is_none() && vk.is_none() {
            return None;
        }
        let _ = queue.roundtrip(&mut state);
        tracing::info!(
            pointer = vp.is_some(),
            keyboard = vk.is_some(),
            "native Wayland virtual pointer/keyboard active (0ms flush, exact 16-bit absolute coords)"
        );
        Some(Self {
            conn,
            _queue: queue,
            _state: state,
            vp,
            vk,
            base_time: Instant::now(),
            mods: 0,
        })
    }

    fn ts(&self) -> u32 {
        self.base_time.elapsed().as_millis().min(u32::MAX as u128) as u32
    }

    fn flush(&self) {
        let _ = self.conn.flush();
    }

    pub fn move_abs(&mut self, nx: f32, ny: f32) {
        if !nx.is_finite() || !ny.is_finite() {
            return;
        }
        if let Some(vp) = &self.vp {
            let x = (nx.clamp(0.0, 1.0) * ABS_EXTENT as f32).round() as u32;
            let y = (ny.clamp(0.0, 1.0) * ABS_EXTENT as f32).round() as u32;
            vp.motion_absolute(self.ts(), x, y, ABS_EXTENT, ABS_EXTENT);
            vp.frame();
            self.flush();
        }
    }

    pub fn move_rel(&mut self, dx: i32, dy: i32) {
        if dx == 0 && dy == 0 {
            return;
        }
        if let Some(vp) = &self.vp {
            vp.motion(
                self.ts(),
                dx.clamp(-2000, 2000) as f64,
                dy.clamp(-2000, 2000) as f64,
            );
            vp.frame();
            self.flush();
        }
    }

    pub fn button(&mut self, btn: MouseBtn, pressed: bool, nx: f32, ny: f32) {
        self.move_abs(nx, ny);
        if let Some(vp) = &self.vp {
            let code = match btn {
                MouseBtn::Left => BTN_LEFT,
                MouseBtn::Right => BTN_RIGHT,
                MouseBtn::Middle => BTN_MIDDLE,
            };
            let state = if pressed {
                wl_pointer::ButtonState::Pressed
            } else {
                wl_pointer::ButtonState::Released
            };
            vp.button(self.ts(), code, state);
            vp.frame();
            self.flush();
        }
    }

    pub fn scroll(&mut self, dx: i32, dy: i32) {
        if let Some(vp) = &self.vp {
            let t = self.ts();
            vp.axis_source(wl_pointer::AxisSource::Wheel);
            if dy != 0 {
                let steps = dy.clamp(-10, 10);
                vp.axis_discrete(
                    t,
                    wl_pointer::Axis::VerticalScroll,
                    (steps as f64) * 15.0,
                    steps,
                );
            }
            if dx != 0 {
                let steps = dx.clamp(-10, 10);
                vp.axis_discrete(
                    t,
                    wl_pointer::Axis::HorizontalScroll,
                    (steps as f64) * 15.0,
                    steps,
                );
            }
            vp.frame();
            self.flush();
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn key_event(
        &mut self,
        code: &str,
        key: &str,
        pressed: bool,
        ctrl: bool,
        alt: bool,
        shift: bool,
        meta: bool,
    ) {
        let Some(vk) = &self.vk else { return };
        let desired_mods = (if shift { MOD_SHIFT } else { 0 })
            | (if ctrl { MOD_CTRL } else { 0 })
            | (if alt { MOD_ALT } else { 0 })
            | (if meta { MOD_SUPER } else { 0 });

        if let Some(mod_bit) = dom_modifier_bit(code) {
            if pressed {
                self.mods |= mod_bit;
            } else {
                self.mods &= !mod_bit;
            }
            if let Some(sc) = dom_code_to_evdev(code) {
                vk.key(self.ts(), sc, u32::from(pressed));
            }
            vk.modifiers(self.mods, 0, 0, 0);
            self.flush();
            return;
        }

        if let Some(sc) = dom_code_to_evdev(code) {
            if self.mods != desired_mods {
                self.mods = desired_mods;
                vk.modifiers(self.mods, 0, 0, 0);
            }
            vk.key(self.ts(), sc, u32::from(pressed));
            self.flush();
            return;
        }

        // Fallback for synthetic single-char key events without DOM code (e.g. mobile keyboards)
        if pressed && key.chars().count() == 1 {
            if let Some(ch) = key.chars().next() {
                if let Some((sc, need_shift)) = ascii_to_evdev(ch) {
                    let prev = self.mods;
                    let target = desired_mods | if need_shift { MOD_SHIFT } else { 0 };
                    if target != self.mods {
                        vk.modifiers(target, 0, 0, 0);
                    }
                    let t = self.ts();
                    vk.key(t, sc, 1);
                    vk.key(t.wrapping_add(1), sc, 0);
                    if target != prev {
                        vk.modifiers(prev, 0, 0, 0);
                    }
                    self.flush();
                }
            }
        }
    }

    pub fn text_input(&mut self, text: &str) {
        let Some(vk) = &self.vk else { return };
        let prev = self.mods;
        for ch in text.chars() {
            if let Some((sc, need_shift)) = ascii_to_evdev(ch) {
                let m = if need_shift { MOD_SHIFT } else { 0 };
                vk.modifiers(m, 0, 0, 0);
                let t = self.ts();
                vk.key(t, sc, 1);
                vk.key(t.wrapping_add(1), sc, 0);
            }
        }
        vk.modifiers(prev, 0, 0, 0);
        self.flush();
    }

    pub fn special_action(&mut self, action: SpecialActionKind) {
        let Some(vk) = &self.vk else { return };
        let prev = self.mods;
        let t = self.ts();
        match action {
            SpecialActionKind::WinKey => {
                vk.key(t, 125, 1); // KEY_LEFTMETA
                vk.modifiers(MOD_SUPER, 0, 0, 0);
                vk.key(t.wrapping_add(5), 125, 0);
                vk.modifiers(0, 0, 0, 0);
            }
            SpecialActionKind::AltTab => {
                vk.modifiers(MOD_ALT, 0, 0, 0);
                vk.key(t, 15, 1); // KEY_TAB
                vk.key(t.wrapping_add(5), 15, 0);
                vk.modifiers(0, 0, 0, 0);
            }
            SpecialActionKind::LockScreen => {
                vk.modifiers(MOD_SUPER, 0, 0, 0);
                vk.key(t, 38, 1); // KEY_L
                vk.key(t.wrapping_add(5), 38, 0);
                vk.modifiers(0, 0, 0, 0);
            }
            SpecialActionKind::TaskManager | SpecialActionKind::CtrlAltDel => {
                vk.modifiers(MOD_CTRL | MOD_SHIFT, 0, 0, 0);
                vk.key(t, 1, 1); // KEY_ESC
                vk.key(t.wrapping_add(5), 1, 0);
                vk.modifiers(0, 0, 0, 0);
            }
        }
        self.mods = prev;
        if prev != 0 {
            vk.modifiers(prev, 0, 0, 0);
        }
        self.flush();
    }

    pub fn release_all(&mut self) {
        if let Some(vk) = &self.vk {
            if self.mods != 0 {
                self.mods = 0;
                vk.modifiers(0, 0, 0, 0);
                self.flush();
            }
        }
    }
}

impl Drop for WaylandInput {
    fn drop(&mut self) {
        self.release_all();
        if let Some(vk) = &self.vk {
            vk.destroy();
        }
        if let Some(vp) = &self.vp {
            vp.destroy();
        }
        self.flush();
    }
}

fn upload_us_xkb_keymap(vk: &zwp_virtual_keyboard_v1::ZwpVirtualKeyboardV1) -> bool {
    let ctx = xkb::Context::new(xkb::CONTEXT_NO_FLAGS);
    let Some(keymap) = xkb::Keymap::new_from_names(
        &ctx,
        "evdev",
        "pc105",
        "us",
        "",
        None,
        xkb::KEYMAP_COMPILE_NO_FLAGS,
    ) else {
        return false;
    };
    let mut bytes = keymap.get_as_string(xkb::KEYMAP_FORMAT_TEXT_V1).into_bytes();
    bytes.push(0); // NUL-terminated for XKB keymap fd

    let Ok(name) = CString::new("kestrel-xkb-keymap") else {
        return false;
    };
    let raw_fd = unsafe { libc::memfd_create(name.as_ptr(), libc::MFD_CLOEXEC) };
    if raw_fd < 0 {
        return false;
    }
    let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
    let mut file = std::fs::File::from(fd);
    if file.write_all(&bytes).is_err() {
        return false;
    }
    // Format 1 = WL_KEYBOARD_KEYMAP_FORMAT_XKB_V1
    vk.keymap(1, file.as_fd(), bytes.len() as u32);
    true
}

fn dom_modifier_bit(code: &str) -> Option<u32> {
    match code {
        "ShiftLeft" | "ShiftRight" => Some(MOD_SHIFT),
        "ControlLeft" | "ControlRight" => Some(MOD_CTRL),
        "AltLeft" | "AltRight" => Some(MOD_ALT),
        "MetaLeft" | "MetaRight" => Some(MOD_SUPER),
        _ => None,
    }
}

/// Map browser DOM `KeyboardEvent.code` to Linux evdev scancodes (`linux/input-event-codes.h`).
fn dom_code_to_evdev(code: &str) -> Option<u32> {
    let sc = match code {
        "Escape" => 1,
        "Digit1" => 2,
        "Digit2" => 3,
        "Digit3" => 4,
        "Digit4" => 5,
        "Digit5" => 6,
        "Digit6" => 7,
        "Digit7" => 8,
        "Digit8" => 9,
        "Digit9" => 10,
        "Digit0" => 11,
        "Minus" => 12,
        "Equal" => 13,
        "Backspace" => 14,
        "Tab" => 15,
        "KeyQ" => 16,
        "KeyW" => 17,
        "KeyE" => 18,
        "KeyR" => 19,
        "KeyT" => 20,
        "KeyY" => 21,
        "KeyU" => 22,
        "KeyI" => 23,
        "KeyO" => 24,
        "KeyP" => 25,
        "BracketLeft" => 26,
        "BracketRight" => 27,
        "Enter" => 28,
        "ControlLeft" => 29,
        "KeyA" => 30,
        "KeyS" => 31,
        "KeyD" => 32,
        "KeyF" => 33,
        "KeyG" => 34,
        "KeyH" => 35,
        "KeyJ" => 36,
        "KeyK" => 37,
        "KeyL" => 38,
        "Semicolon" => 39,
        "Quote" => 40,
        "Backquote" => 41,
        "ShiftLeft" => 42,
        "Backslash" => 43,
        "KeyZ" => 44,
        "KeyX" => 45,
        "KeyC" => 46,
        "KeyV" => 47,
        "KeyB" => 48,
        "KeyN" => 49,
        "KeyM" => 50,
        "Comma" => 51,
        "Period" => 52,
        "Slash" => 53,
        "ShiftRight" => 54,
        "NumpadMultiply" => 55,
        "AltLeft" => 56,
        "Space" => 57,
        "CapsLock" => 58,
        "F1" => 59,
        "F2" => 60,
        "F3" => 61,
        "F4" => 62,
        "F5" => 63,
        "F6" => 64,
        "F7" => 65,
        "F8" => 66,
        "F9" => 67,
        "F10" => 68,
        "NumLock" => 69,
        "ScrollLock" => 70,
        "Numpad7" => 71,
        "Numpad8" => 72,
        "Numpad9" => 73,
        "NumpadSubtract" => 74,
        "Numpad4" => 75,
        "Numpad5" => 76,
        "Numpad6" => 77,
        "NumpadAdd" => 78,
        "Numpad1" => 79,
        "Numpad2" => 80,
        "Numpad3" => 81,
        "Numpad0" => 82,
        "NumpadDecimal" => 83,
        "F11" => 87,
        "F12" => 88,
        "NumpadEnter" => 96,
        "ControlRight" => 97,
        "NumpadDivide" => 98,
        "PrintScreen" => 99,
        "AltRight" => 100,
        "Home" => 102,
        "ArrowUp" => 103,
        "PageUp" => 104,
        "ArrowLeft" => 105,
        "ArrowRight" => 106,
        "End" => 107,
        "ArrowDown" => 108,
        "PageDown" => 109,
        "Insert" => 110,
        "Delete" => 111,
        "MetaLeft" => 125,
        "MetaRight" => 126,
        "ContextMenu" => 127,
        _ => return None,
    };
    Some(sc)
}

fn ascii_to_evdev(ch: char) -> Option<(u32, bool)> {
    let pair = match ch {
        'a' => (30, false), 'A' => (30, true),
        'b' => (48, false), 'B' => (48, true),
        'c' => (46, false), 'C' => (46, true),
        'd' => (32, false), 'D' => (32, true),
        'e' => (18, false), 'E' => (18, true),
        'f' => (33, false), 'F' => (33, true),
        'g' => (34, false), 'G' => (34, true),
        'h' => (35, false), 'H' => (35, true),
        'i' => (23, false), 'I' => (23, true),
        'j' => (36, false), 'J' => (36, true),
        'k' => (37, false), 'K' => (37, true),
        'l' => (38, false), 'L' => (38, true),
        'm' => (50, false), 'M' => (50, true),
        'n' => (49, false), 'N' => (49, true),
        'o' => (24, false), 'O' => (24, true),
        'p' => (25, false), 'P' => (25, true),
        'q' => (16, false), 'Q' => (16, true),
        'r' => (19, false), 'R' => (19, true),
        's' => (31, false), 'S' => (31, true),
        't' => (20, false), 'T' => (20, true),
        'u' => (22, false), 'U' => (22, true),
        'v' => (47, false), 'V' => (47, true),
        'w' => (17, false), 'W' => (17, true),
        'x' => (45, false), 'X' => (45, true),
        'y' => (21, false), 'Y' => (21, true),
        'z' => (44, false), 'Z' => (44, true),
        '1' => (2, false),  '!' => (2, true),
        '2' => (3, false),  '@' => (3, true),
        '3' => (4, false),  '#' => (4, true),
        '4' => (5, false),  '$' => (5, true),
        '5' => (6, false),  '%' => (6, true),
        '6' => (7, false),  '^' => (7, true),
        '7' => (8, false),  '&' => (8, true),
        '8' => (9, false),  '*' => (9, true),
        '9' => (10, false), '(' => (10, true),
        '0' => (11, false), ')' => (11, true),
        '-' => (12, false), '_' => (12, true),
        '=' => (13, false), '+' => (13, true),
        '[' => (26, false), '{' => (26, true),
        ']' => (27, false), '}' => (27, true),
        ';' => (39, false), ':' => (39, true),
        '\'' => (40, false), '"' => (40, true),
        '`' => (41, false), '~' => (41, true),
        '\\' => (43, false), '|' => (43, true),
        ',' => (51, false), '<' => (51, true),
        '.' => (52, false), '>' => (52, true),
        '/' => (53, false), '?' => (53, true),
        ' ' => (57, false),
        '\t' => (15, false),
        '\n' | '\r' => (28, false),
        _ => return None,
    };
    Some(pair)
}
