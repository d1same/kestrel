#[cfg(not(any(target_os = "windows", target_os = "macos")))]
use enigo::Coordinate;
#[cfg(not(target_os = "macos"))]
use enigo::{Axis, Button, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use kestrel_proto::{MouseBtn, SpecialActionKind};
use std::sync::Arc;
#[cfg(not(target_os = "macos"))]
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

#[cfg(not(target_os = "macos"))]
fn silent_enigo_settings() -> Settings {
    Settings {
        open_prompt_to_get_permissions: false,
        ..Settings::default()
    }
}

#[cfg(not(target_os = "macos"))]
fn try_create_enigo() -> Option<Enigo> {
    Enigo::new(&silent_enigo_settings()).ok()
}

#[derive(Debug)]
enum InputCommand {
    MouseMove { monitor_idx: u32, nx: f32, ny: f32 },
    MouseDelta { dx: i32, dy: i32 },
    MouseButton { monitor_idx: u32, button: MouseBtn, pressed: bool, nx: f32, ny: f32 },
    MouseWheel { dx: i32, dy: i32 },
    KeyEvent {
        code: String,
        key: String,
        pressed: bool,
        ctrl: bool,
        alt: bool,
        shift: bool,
        meta: bool,
    },
    TextInput { text: String },
    SpecialAction { action: SpecialActionKind },
    ReleaseAllModifiers,
    WaitClipboardBarrier(Arc<crate::clipboard::ClipboardBarrier>),
}

#[derive(Default, Debug, Clone, Copy, PartialEq, Eq)]
struct HeldModifiers {
    lshift: bool,
    rshift: bool,
    lctrl: bool,
    rctrl: bool,
    lalt: bool,
    ralt: bool,
    lmeta: bool,
    rmeta: bool,
    #[cfg(any(target_os = "windows", target_os = "macos", test))]
    synth_ctrl: bool,
    #[cfg(any(target_os = "windows", target_os = "macos", test))]
    synth_alt: bool,
    #[cfg(any(target_os = "windows", target_os = "macos", test))]
    synth_shift: bool,
    #[cfg(any(target_os = "windows", target_os = "macos", test))]
    synth_meta: bool,
}

impl HeldModifiers {
    fn shift(&self) -> bool {
        self.lshift || self.rshift
    }

    fn ctrl(&self) -> bool {
        self.lctrl || self.rctrl
    }

    fn alt(&self) -> bool {
        self.lalt || self.ralt
    }

    fn meta(&self) -> bool {
        self.lmeta || self.rmeta
    }

    fn update_from_code(&mut self, code: &str, pressed: bool) -> bool {
        match code {
            "ShiftLeft" => {
                self.lshift = pressed;
                #[cfg(any(target_os = "windows", target_os = "macos", test))]
                {
                    self.synth_shift = false;
                }
            }
            "ShiftRight" => {
                self.rshift = pressed;
                #[cfg(any(target_os = "windows", target_os = "macos", test))]
                {
                    self.synth_shift = false;
                }
            }
            "ControlLeft" => {
                self.lctrl = pressed;
                #[cfg(any(target_os = "windows", target_os = "macos", test))]
                {
                    self.synth_ctrl = false;
                }
            }
            "ControlRight" => {
                self.rctrl = pressed;
                #[cfg(any(target_os = "windows", target_os = "macos", test))]
                {
                    self.synth_ctrl = false;
                }
            }
            "AltLeft" => {
                self.lalt = pressed;
                #[cfg(any(target_os = "windows", target_os = "macos", test))]
                {
                    self.synth_alt = false;
                }
            }
            "AltRight" => {
                self.ralt = pressed;
                #[cfg(any(target_os = "windows", target_os = "macos", test))]
                {
                    self.synth_alt = false;
                }
            }
            "MetaLeft" => {
                self.lmeta = pressed;
                #[cfg(any(target_os = "windows", target_os = "macos", test))]
                {
                    self.synth_meta = false;
                }
            }
            "MetaRight" => {
                self.rmeta = pressed;
                #[cfg(any(target_os = "windows", target_os = "macos", test))]
                {
                    self.synth_meta = false;
                }
            }
            _ => return false,
        }
        true
    }

    #[cfg(any(target_os = "windows", test))]
    fn drain_synth_releases(&mut self, out: &mut Vec<(u16, bool)>) {
        if self.synth_meta {
            out.push((0x5B, false));
            self.synth_meta = false;
        }
        if self.synth_shift {
            out.push((0xA0, false));
            self.synth_shift = false;
        }
        if self.synth_alt {
            out.push((0xA4, false));
            self.synth_alt = false;
        }
        if self.synth_ctrl {
            out.push((0xA2, false));
            self.synth_ctrl = false;
        }
    }

    fn clear(&mut self) {
        *self = Self::default();
    }
}

fn printable_single_char(key: &str) -> Option<char> {
    let mut it = key.chars();
    let ch = it.next()?;
    if it.next().is_some() || ch.is_control() || ch == ' ' {
        return None;
    }
    Some(ch)
}

/// Decide whether a non-shortcut printable key should be injected as an exact Unicode character
/// rather than a physical virtual key.
/// - Shortcuts (`ctrl`/`alt`/`meta`) and navigation/function/whitespace keys ALWAYS use physical VKs.
/// - Printable punctuation/symbols (like `?`, `/`, `!`, `@`, `:`, `"`, etc.) and non-ASCII/unmapped
///   keys use Unicode injection so Shift state or keyboard-layout mismatches can never turn `?` into `/`.
#[cfg(any(not(target_os = "macos"), test))]
fn prefer_unicode_char_injection(
    code: &str,
    key: &str,
    ctrl: bool,
    alt: bool,
    meta: bool,
    has_physical_vk: bool,
) -> Option<char> {
    if ctrl || alt || meta {
        return None;
    }
    let ch = printable_single_char(key)?;
    if !has_physical_vk || !ch.is_ascii_alphanumeric() {
        return Some(ch);
    }
    // Physical KeyA..Z / Digit0..9 normally match, unless local/remote layouts diverge (e.g. Digit key typing a symbol)
    if code.starts_with("Key") || code.starts_with("Digit") || code.starts_with("Numpad") {
        None
    } else {
        Some(ch)
    }
}

/// Thread-safe, `Send + Sync` input controller handle backed by a dedicated OS thread.
/// Keeping `Enigo` on one dedicated thread avoids `!Send` (`CGEventSource` on macOS) and never blocks Tokio.
#[derive(Clone)]
pub struct InputController {
    tx: mpsc::UnboundedSender<InputCommand>,
}

impl Default for InputController {
    fn default() -> Self {
        Self::new()
    }
}

impl InputController {
    pub fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel::<InputCommand>();
        #[cfg(target_os = "macos")]
        std::thread::spawn(move || macos_input::run_loop(rx));
        #[cfg(not(target_os = "macos"))]
        std::thread::spawn(move || run_enigo_loop(rx));
        Self { tx }
    }

    pub fn mouse_move(&self, monitor_idx: u32, nx: f32, ny: f32) {
        let _ = self.tx.send(InputCommand::MouseMove { monitor_idx, nx, ny });
    }

    /// Relative mouse delta for Pointer Lock (3D apps, CAD, games).
    pub fn mouse_delta(&self, dx: i32, dy: i32) {
        let _ = self.tx.send(InputCommand::MouseDelta { dx, dy });
    }

    pub fn mouse_button(&self, monitor_idx: u32, button: MouseBtn, pressed: bool, nx: f32, ny: f32) {
        let _ = self.tx.send(InputCommand::MouseButton {
            monitor_idx,
            button,
            pressed,
            nx,
            ny,
        });
    }

    pub fn mouse_wheel(&self, dx: i32, dy: i32) {
        let _ = self.tx.send(InputCommand::MouseWheel { dx, dy });
    }

    #[allow(clippy::too_many_arguments)]
    pub fn key_event(
        &self,
        code: &str,
        key: &str,
        pressed: bool,
        ctrl: bool,
        alt: bool,
        shift: bool,
        meta: bool,
    ) {
        let _ = self.tx.send(InputCommand::KeyEvent {
            code: code.to_string(),
            key: key.to_string(),
            pressed,
            ctrl,
            alt,
            shift,
            meta,
        });
    }

    pub fn text_input(&self, text: &str) {
        let _ = self.tx.send(InputCommand::TextInput {
            text: text.to_string(),
        });
    }

    pub fn special_action(&self, action: SpecialActionKind) {
        let _ = self.tx.send(InputCommand::SpecialAction { action });
    }

    /// Fail-safe release of held modifier keys & mouse buttons on session disconnect.
    pub fn release_all_modifiers(&self) {
        let _ = self.tx.send(InputCommand::ReleaseAllModifiers);
    }

    /// Block the OS input thread briefly (up to 900ms) until all previously queued host clipboard
    /// writes (`ClipboardSync` / `ClipboardImage` / `ClipboardFilesStage`) have committed to the
    /// OS clipboard, so `Ctrl+V` / `Cmd+V` never overtakes an image or file stage write.
    pub fn wait_clipboard_barrier(&self, barrier: Arc<crate::clipboard::ClipboardBarrier>) {
        let _ = self.tx.send(InputCommand::WaitClipboardBarrier(barrier));
    }
}

#[cfg(not(target_os = "macos"))]
fn run_enigo_loop(mut rx: mpsc::UnboundedReceiver<InputCommand>) {
    crate::win_service::sync_thread_to_input_desktop();
    #[cfg(target_os = "linux")]
    let mut wl_input = {
        crate::capture::ensure_linux_display_env();
        crate::wayland_input::WaylandInput::connect()
    };
    #[cfg(target_os = "linux")]
    let mut enigo = if wl_input.is_some() {
        None
    } else {
        try_create_enigo()
    };
    #[cfg(not(target_os = "linux"))]
    let mut enigo = try_create_enigo();
    let mut last_init_retry = Instant::now();
    let mut last_desk_sync = Instant::now();
    let mut deferred: Option<InputCommand> = None;
    let mut held_mods = HeldModifiers::default();
    #[cfg(target_os = "windows")]
    let mut last_modified_keydown: Option<Instant> = None;
    loop {
        let first = match deferred.take() {
            Some(cmd) => cmd,
            None => match rx.blocking_recv() {
                Some(cmd) => cmd,
                None => break,
            },
        };
        if let InputCommand::WaitClipboardBarrier(barrier) = first {
            barrier.wait_idle(Duration::from_millis(900));
            continue;
        }
        // Keep input thread attached to whichever Windows desktop is active (Login Screen / UAC / Default)
        if last_desk_sync.elapsed() >= Duration::from_millis(250)
            || !matches!(first, InputCommand::MouseMove { .. })
        {
            crate::win_service::sync_thread_to_input_desktop();
            last_desk_sync = Instant::now();
        }
        #[cfg(target_os = "linux")]
        if wl_input.is_none() && enigo.is_none() && last_init_retry.elapsed() >= Duration::from_secs(5) {
            last_init_retry = Instant::now();
            crate::capture::ensure_linux_display_env();
            wl_input = crate::wayland_input::WaylandInput::connect();
            if wl_input.is_none() {
                enigo = try_create_enigo();
            }
        }
        #[cfg(not(target_os = "linux"))]
        if enigo.is_none() && last_init_retry.elapsed() >= Duration::from_secs(5) {
            last_init_retry = Instant::now();
            enigo = try_create_enigo();
        }
        #[cfg(target_os = "linux")]
        if let Some(ref mut wl) = wl_input {
            match first {
                InputCommand::MouseMove { mut nx, mut ny, .. } => {
                    while let Ok(next) = rx.try_recv() {
                        match next {
                            InputCommand::MouseMove { nx: x2, ny: y2, .. } => {
                                nx = x2;
                                ny = y2;
                            }
                            other => {
                                deferred = Some(other);
                                break;
                            }
                        }
                    }
                    wl.move_abs(nx, ny);
                }
                InputCommand::MouseDelta { mut dx, mut dy } => {
                    while let Ok(next) = rx.try_recv() {
                        match next {
                            InputCommand::MouseDelta { dx: x2, dy: y2 } => {
                                dx = dx.saturating_add(x2);
                                dy = dy.saturating_add(y2);
                            }
                            other => {
                                deferred = Some(other);
                                break;
                            }
                        }
                    }
                    wl.move_rel(dx, dy);
                }
                InputCommand::MouseButton {
                    button,
                    pressed,
                    nx,
                    ny,
                    ..
                } => wl.button(button, pressed, nx, ny),
                InputCommand::MouseWheel { dx, dy } => wl.scroll(dx, dy),
                InputCommand::KeyEvent {
                    code,
                    key,
                    pressed,
                    ctrl,
                    alt,
                    shift,
                    meta,
                } => wl.key_event(&code, &key, pressed, ctrl, alt, shift, meta),
                InputCommand::TextInput { text } => wl.text_input(&text),
                InputCommand::SpecialAction { action } => wl.special_action(action),
                InputCommand::ReleaseAllModifiers => wl.release_all(),
                InputCommand::WaitClipboardBarrier(_) => {}
            }
            continue;
        }
        #[cfg(target_os = "windows")]
        if let InputCommand::KeyEvent {
            code,
            key,
            pressed,
            ctrl,
            alt,
            shift,
            meta,
        } = first
        {
            // Keep Ctrl/Alt/Meta held for >=30ms after a modified keydown (e.g. Ctrl+V flushed in one
            // JS microtask burst) so target apps observe GetAsyncKeyState(VK_CONTROL) < 0 on WM_KEYDOWN!
            let is_mod_code = matches!(
                code.as_str(),
                "ControlLeft" | "ControlRight" | "AltLeft" | "AltRight" | "MetaLeft" | "MetaRight"
            );
            if !pressed && (is_mod_code || held_mods.synth_ctrl || held_mods.synth_alt || held_mods.synth_meta) {
                if let Some(t) = last_modified_keydown {
                    let min_hold = Duration::from_millis(30);
                    let elapsed = t.elapsed();
                    if elapsed < min_hold {
                        std::thread::sleep(min_hold - elapsed);
                    }
                    last_modified_keydown = None;
                }
            }
            if pressed && !is_mod_code && (ctrl || alt || meta) {
                last_modified_keydown = Some(Instant::now());
            }
            win_handle_key_event(&mut held_mods, &code, &key, pressed, ctrl, alt, shift, meta);
            continue;
        }
        let Some(ref mut e) = enigo else { continue };
        match first {
            InputCommand::MouseMove {
                mut monitor_idx,
                mut nx,
                mut ny,
            } => {
                // Coalesce any backlogged MouseMove burst so the cursor snaps immediately to
                // the latest pointer coordinate instead of lagging behind stale moves!
                while let Ok(next) = rx.try_recv() {
                    match next {
                        InputCommand::MouseMove {
                            monitor_idx: m2,
                            nx: x2,
                            ny: y2,
                        } => {
                            monitor_idx = m2;
                            nx = x2;
                            ny = y2;
                        }
                        other => {
                            deferred = Some(other);
                            break;
                        }
                    }
                }
                move_abs(e, monitor_idx, nx, ny);
            }
            InputCommand::MouseDelta { mut dx, mut dy } => {
                while let Ok(next) = rx.try_recv() {
                    match next {
                        InputCommand::MouseDelta { dx: x2, dy: y2 } => {
                            dx = dx.saturating_add(x2);
                            dy = dy.saturating_add(y2);
                        }
                        other => {
                            deferred = Some(other);
                            break;
                        }
                    }
                }
                move_rel(e, dx, dy);
            }
            InputCommand::MouseButton {
                monitor_idx,
                button,
                pressed,
                nx,
                ny,
            } => {
                move_abs(e, monitor_idx, nx, ny);
                let btn = match button {
                    MouseBtn::Left => Button::Left,
                    MouseBtn::Right => Button::Right,
                    MouseBtn::Middle => Button::Middle,
                };
                let dir = if pressed {
                    Direction::Press
                } else {
                    Direction::Release
                };
                let _ = e.button(btn, dir);
            }
            InputCommand::MouseWheel { dx, dy } => {
                if dy != 0 {
                    let _ = e.scroll(dy.clamp(-10, 10), Axis::Vertical);
                }
                if dx != 0 {
                    let _ = e.scroll(dx.clamp(-10, 10), Axis::Horizontal);
                }
            }
            InputCommand::KeyEvent {
                code,
                key,
                pressed,
                ctrl,
                alt,
                shift,
                meta,
            } => {
                #[cfg(target_os = "windows")]
                {
                    let _ = e;
                    win_handle_key_event(&mut held_mods, &code, &key, pressed, ctrl, alt, shift, meta);
                }
                #[cfg(not(target_os = "windows"))]
                {
                    let dir = if pressed {
                        Direction::Press
                    } else {
                        Direction::Release
                    };
                    if held_mods.update_from_code(&code, pressed) {
                        if let Some(mapped) = map_dom_key(&code, &key) {
                            let _ = e.key(mapped, dir);
                        }
                    } else if let Some(ch) =
                        prefer_unicode_char_injection(&code, &key, ctrl, alt, meta, map_dom_key(&code, &key).is_some())
                    {
                        if pressed {
                            // Heal any stuck physical modifiers before Unicode text injection
                            if !ctrl && held_mods.ctrl() {
                                held_mods.lctrl = false;
                                held_mods.rctrl = false;
                                let _ = e.key(Key::LControl, Direction::Release);
                                let _ = e.key(Key::RControl, Direction::Release);
                            }
                            if !alt && held_mods.alt() {
                                held_mods.lalt = false;
                                held_mods.ralt = false;
                                let _ = e.key(Key::Alt, Direction::Release);
                            }
                            if !meta && held_mods.meta() {
                                held_mods.lmeta = false;
                                held_mods.rmeta = false;
                                let _ = e.key(Key::Meta, Direction::Release);
                            }
                            let mut buf = [0u8; 4];
                            let _ = e.text(ch.encode_utf8(&mut buf));
                        }
                    } else if let Some(mapped) = map_dom_key(&code, &key) {
                        if pressed {
                            // Heal stuck physical modifiers when browser reports them released
                            if !ctrl && held_mods.ctrl() {
                                held_mods.lctrl = false;
                                held_mods.rctrl = false;
                                let _ = e.key(Key::LControl, Direction::Release);
                                let _ = e.key(Key::RControl, Direction::Release);
                            }
                            if !alt && held_mods.alt() {
                                held_mods.lalt = false;
                                held_mods.ralt = false;
                                let _ = e.key(Key::Alt, Direction::Release);
                            }
                            if !shift && held_mods.shift() {
                                held_mods.lshift = false;
                                held_mods.rshift = false;
                                let _ = e.key(Key::LShift, Direction::Release);
                                let _ = e.key(Key::RShift, Direction::Release);
                            }
                            if !meta && held_mods.meta() {
                                held_mods.lmeta = false;
                                held_mods.rmeta = false;
                                let _ = e.key(Key::Meta, Direction::Release);
                            }
                        }
                        // Synthesize ALL 4 modifiers on Linux when browser/mobile reports them active
                        // without a prior modifier keydown (fixes mobile Ctrl/Alt/Win shortcuts on Linux!)
                        let synth_ctrl = pressed && ctrl && !held_mods.ctrl();
                        let synth_alt = pressed && alt && !held_mods.alt();
                        let synth_shift = pressed && shift && !held_mods.shift();
                        let synth_meta = pressed && meta && !held_mods.meta();
                        if synth_ctrl {
                            let _ = e.key(Key::LControl, Direction::Press);
                        }
                        if synth_alt {
                            let _ = e.key(Key::Alt, Direction::Press);
                        }
                        if synth_shift {
                            let _ = e.key(Key::LShift, Direction::Press);
                        }
                        if synth_meta {
                            let _ = e.key(Key::Meta, Direction::Press);
                        }
                        let _ = e.key(mapped, dir);
                        if synth_meta {
                            let _ = e.key(Key::Meta, Direction::Release);
                        }
                        if synth_shift {
                            let _ = e.key(Key::LShift, Direction::Release);
                        }
                        if synth_alt {
                            let _ = e.key(Key::Alt, Direction::Release);
                        }
                        if synth_ctrl {
                            let _ = e.key(Key::LControl, Direction::Release);
                        }
                    } else if pressed && key.chars().count() == 1 {
                        let _ = e.text(&key);
                    }
                }
            }
            InputCommand::TextInput { text } => {
                #[cfg(target_os = "windows")]
                {
                    let _ = e;
                    win_send_unicode_str(&text);
                }
                #[cfg(not(target_os = "windows"))]
                {
                    let _ = e.text(&text);
                }
            }
            InputCommand::SpecialAction { action } => {
                run_special_action(e, action);
            }
            InputCommand::ReleaseAllModifiers => {
                held_mods.clear();
                #[cfg(target_os = "windows")]
                {
                    win_release_all_modifiers();
                }
                #[cfg(not(target_os = "windows"))]
                {
                    for k in [
                        Key::LControl,
                        Key::RControl,
                        Key::Control,
                        Key::LShift,
                        Key::RShift,
                        Key::Shift,
                        Key::Alt,
                        Key::Meta,
                    ] {
                        let _ = e.key(k, Direction::Release);
                    }
                }
                for b in [Button::Left, Button::Right, Button::Middle] {
                    let _ = e.button(b, Direction::Release);
                }
            }
            InputCommand::WaitClipboardBarrier(_) => {}
        }
    }
}

fn monitor_bounds(monitor_idx: u32) -> (i32, i32, u32, u32) {
    crate::capture::cached_monitor_bounds(monitor_idx)
}

#[cfg(target_os = "windows")]
fn move_abs_virtual_desktop(x: i32, y: i32) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_MOVE,
        MOUSEEVENTF_VIRTUALDESK, MOUSEINPUT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetSystemMetrics, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN, SM_XVIRTUALSCREEN,
        SM_YVIRTUALSCREEN,
    };
    unsafe {
        let vx = GetSystemMetrics(SM_XVIRTUALSCREEN) as i64;
        let vy = GetSystemMetrics(SM_YVIRTUALSCREEN) as i64;
        let vw = (GetSystemMetrics(SM_CXVIRTUALSCREEN) as i64).max(2);
        let vh = (GetSystemMetrics(SM_CYVIRTUALSCREEN) as i64).max(2);
        let dx = ((((x as i64 - vx) * 65535) + (vw - 1) / 2) / (vw - 1)).clamp(0, 65535) as i32;
        let dy = ((((y as i64 - vy) * 65535) + (vh - 1) / 2) / (vh - 1)).clamp(0, 65535) as i32;
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx,
                    dy,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
    }
}

#[cfg(not(target_os = "macos"))]
fn move_abs(enigo: &mut Enigo, monitor_idx: u32, nx: f32, ny: f32) {
    if !nx.is_finite() || !ny.is_finite() {
        return;
    }
    let (mx, my, mw, mh) = monitor_bounds(monitor_idx);
    let x = mx + ((nx.clamp(0.0, 1.0) * (mw.saturating_sub(1)) as f32).round() as i32);
    let y = my + ((ny.clamp(0.0, 1.0) * (mh.saturating_sub(1)) as f32).round() as i32);
    #[cfg(target_os = "windows")]
    {
        let _ = enigo;
        move_abs_virtual_desktop(x, y);
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enigo.move_mouse(x, y, Coordinate::Abs);
    }
}

#[cfg(not(target_os = "macos"))]
fn move_rel(enigo: &mut Enigo, dx: i32, dy: i32) {
    if dx == 0 && dy == 0 {
        return;
    }
    let dx = dx.clamp(-2000, 2000);
    let dy = dy.clamp(-2000, 2000);
    #[cfg(target_os = "windows")]
    {
        let _ = enigo;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT,
        };
        unsafe {
            let input = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx,
                        dy,
                        mouseData: 0,
                        dwFlags: MOUSEEVENTF_MOVE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            SendInput(1, &input, std::mem::size_of::<INPUT>() as i32);
        }
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = enigo.move_mouse(dx, dy, Coordinate::Rel);
    }
}

#[cfg(not(target_os = "macos"))]
fn run_special_action(enigo: &mut Enigo, action: SpecialActionKind) {
    match action {
        SpecialActionKind::WinKey => {
            let _ = enigo.key(Key::Meta, Direction::Click);
        }
        SpecialActionKind::AltTab => {
            let _ = enigo.key(Key::Alt, Direction::Press);
            let _ = enigo.key(Key::Tab, Direction::Click);
            let _ = enigo.key(Key::Alt, Direction::Release);
        }
        SpecialActionKind::LockScreen => {
            #[cfg(target_os = "windows")]
            {
                #[link(name = "user32")]
                extern "system" {
                    fn LockWorkStation() -> i32;
                }
                unsafe {
                    LockWorkStation();
                }
            }
            #[cfg(target_os = "linux")]
            {
                if let Ok(mut child) = std::process::Command::new("loginctl")
                    .args(["lock-session"])
                    .spawn()
                {
                    std::thread::spawn(move || {
                        let _ = child.wait();
                    });
                }
            }
        }
        SpecialActionKind::TaskManager => {
            let _ = enigo.key(Key::Control, Direction::Press);
            let _ = enigo.key(Key::Shift, Direction::Press);
            let _ = enigo.key(Key::Escape, Direction::Click);
            let _ = enigo.key(Key::Shift, Direction::Release);
            let _ = enigo.key(Key::Control, Direction::Release);
        }
        SpecialActionKind::CtrlAltDel => {
            #[cfg(target_os = "windows")]
            {
                // Invoke Windows Secure Attention Sequence via sas.dll SendSAS(FALSE) — works
                // natively on the Winlogon Login/Lock Screen when running as LocalSystem boot service.
                let sas_ok = unsafe {
                    use windows_sys::Win32::Foundation::FreeLibrary;
                    use windows_sys::Win32::System::LibraryLoader::{
                        GetProcAddress, LoadLibraryW,
                    };
                    let dll: Vec<u16> = "sas.dll\0".encode_utf16().collect();
                    let hmod = LoadLibraryW(dll.as_ptr());
                    if !hmod.is_null() {
                        let proc = GetProcAddress(hmod, c"SendSAS".as_ptr().cast());
                        let invoked = if let Some(f) = proc {
                            let send_sas: extern "system" fn(i32) = std::mem::transmute(f);
                            send_sas(0); // FALSE = calling as service/SYSTEM
                            true
                        } else {
                            false
                        };
                        FreeLibrary(hmod);
                        invoked
                    } else {
                        false
                    }
                };
                if !sas_ok {
                    let _ = enigo.key(Key::Control, Direction::Press);
                    let _ = enigo.key(Key::Shift, Direction::Press);
                    let _ = enigo.key(Key::Escape, Direction::Click);
                    let _ = enigo.key(Key::Shift, Direction::Release);
                    let _ = enigo.key(Key::Control, Direction::Release);
                }
            }
            #[cfg(not(target_os = "windows"))]
            {
                let _ = enigo.key(Key::Control, Direction::Press);
                let _ = enigo.key(Key::Shift, Direction::Press);
                let _ = enigo.key(Key::Escape, Direction::Click);
                let _ = enigo.key(Key::Shift, Direction::Release);
                let _ = enigo.key(Key::Control, Direction::Release);
            }
        }
    }
}

#[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
fn map_dom_key(code: &str, key: &str) -> Option<Key> {
    match code {
        "Enter" | "NumpadEnter" => Some(Key::Return),
        "Backspace" => Some(Key::Backspace),
        "Tab" => Some(Key::Tab),
        "Space" => Some(Key::Space),
        "Escape" => Some(Key::Escape),
        "Delete" => Some(Key::Delete),
        "Home" => Some(Key::Home),
        "End" => Some(Key::End),
        "PageUp" => Some(Key::PageUp),
        "PageDown" => Some(Key::PageDown),
        "ArrowUp" => Some(Key::UpArrow),
        "ArrowDown" => Some(Key::DownArrow),
        "ArrowLeft" => Some(Key::LeftArrow),
        "ArrowRight" => Some(Key::RightArrow),
        "ControlLeft" => Some(Key::LControl),
        "ControlRight" => Some(Key::RControl),
        "ShiftLeft" => Some(Key::LShift),
        "ShiftRight" => Some(Key::RShift),
        "AltLeft" | "AltRight" => Some(Key::Alt),
        "MetaLeft" | "MetaRight" => Some(Key::Meta),
        "CapsLock" => Some(Key::CapsLock),
        "F1" => Some(Key::F1),
        "F2" => Some(Key::F2),
        "F3" => Some(Key::F3),
        "F4" => Some(Key::F4),
        "F5" => Some(Key::F5),
        "F6" => Some(Key::F6),
        "F7" => Some(Key::F7),
        "F8" => Some(Key::F8),
        "F9" => Some(Key::F9),
        "F10" => Some(Key::F10),
        "F11" => Some(Key::F11),
        "F12" => Some(Key::F12),
        _ => {
            if key.chars().count() == 1 {
                key.chars().next().map(Key::Unicode)
            } else {
                None
            }
        }
    }
}

/// Map physical DOM `KeyboardEvent.code` to Win32 Virtual-Key codes (`VK_*`) with distinct
/// left/right modifiers so shortcuts (`Ctrl+C`, `Ctrl+/`, `Shift+ArrowLeft`, `Win+R`) and
/// physical keys work natively on every Windows desktop (Default, UAC, Login Screen).
#[cfg(any(target_os = "windows", test))]
fn dom_code_to_windows_vk(code: &str) -> Option<u16> {
    if let Some(rest) = code.strip_prefix("Key") {
        if rest.len() == 1 {
            let b = rest.as_bytes()[0];
            if b.is_ascii_uppercase() {
                return Some(b as u16); // VK_A (0x41) .. VK_Z (0x5A)
            }
        }
    }
    if let Some(rest) = code.strip_prefix("Digit") {
        if rest.len() == 1 {
            let b = rest.as_bytes()[0];
            if b.is_ascii_digit() {
                return Some(b as u16); // VK_0 (0x30) .. VK_9 (0x39)
            }
        }
    }
    if let Some(rest) = code.strip_prefix("Numpad") {
        if rest.len() == 1 {
            let b = rest.as_bytes()[0];
            if b.is_ascii_digit() {
                return Some(0x60 + (b - b'0') as u16); // VK_NUMPAD0..9
            }
        }
    }
    match code {
        "Enter" | "NumpadEnter" => Some(0x0D), // VK_RETURN
        "Backspace" => Some(0x08),             // VK_BACK
        "Tab" => Some(0x09),                   // VK_TAB
        "Space" => Some(0x20),                 // VK_SPACE
        "Escape" => Some(0x1B),                // VK_ESCAPE
        "CapsLock" => Some(0x14),              // VK_CAPITAL
        "ShiftLeft" => Some(0xA0),             // VK_LSHIFT
        "ShiftRight" => Some(0xA1),            // VK_RSHIFT
        "ControlLeft" => Some(0xA2),           // VK_LCONTROL
        "ControlRight" => Some(0xA3),          // VK_RCONTROL
        "AltLeft" => Some(0xA4),               // VK_LMENU
        "AltRight" => Some(0xA5),              // VK_RMENU
        "MetaLeft" => Some(0x5B),              // VK_LWIN
        "MetaRight" => Some(0x5C),             // VK_RWIN
        "PageUp" => Some(0x21),                // VK_PRIOR
        "PageDown" => Some(0x22),              // VK_NEXT
        "End" => Some(0x23),                   // VK_END
        "Home" => Some(0x24),                  // VK_HOME
        "ArrowLeft" => Some(0x25),             // VK_LEFT
        "ArrowUp" => Some(0x26),               // VK_UP
        "ArrowRight" => Some(0x27),            // VK_RIGHT
        "ArrowDown" => Some(0x28),             // VK_DOWN
        "PrintScreen" => Some(0x2C),           // VK_SNAPSHOT
        "Insert" => Some(0x2D),                // VK_INSERT
        "Delete" => Some(0x2E),                // VK_DELETE
        "F1" => Some(0x70),
        "F2" => Some(0x71),
        "F3" => Some(0x72),
        "F4" => Some(0x73),
        "F5" => Some(0x74),
        "F6" => Some(0x75),
        "F7" => Some(0x76),
        "F8" => Some(0x77),
        "F9" => Some(0x78),
        "F10" => Some(0x79),
        "F11" => Some(0x7A),
        "F12" => Some(0x7B),
        "NumLock" => Some(0x90),
        "ScrollLock" => Some(0x91),
        "Semicolon" => Some(0xBA),    // VK_OEM_1 (;:)
        "Equal" => Some(0xBB),        // VK_OEM_PLUS (=+)
        "Comma" => Some(0xBC),        // VK_OEM_COMMA (,<)
        "Minus" => Some(0xBD),        // VK_OEM_MINUS (-_)
        "Period" => Some(0xBE),       // VK_OEM_PERIOD (.>)
        "Slash" => Some(0xBF),        // VK_OEM_2 (/?)
        "Backquote" => Some(0xC0),    // VK_OEM_3 (`~)
        "BracketLeft" => Some(0xDB),  // VK_OEM_4 ([{)
        "Backslash" => Some(0xDC),    // VK_OEM_5 (\|)
        "BracketRight" => Some(0xDD), // VK_OEM_6 (]})
        "Quote" => Some(0xDE),        // VK_OEM_7 ('")
        "NumpadMultiply" => Some(0x6A),
        "NumpadAdd" => Some(0x6B),
        "NumpadSubtract" => Some(0x6D),
        "NumpadDecimal" => Some(0x6E),
        "NumpadDivide" => Some(0x6F),
        _ => None,
    }
}

#[cfg(target_os = "windows")]
fn win_is_extended_vk(vk: u16) -> bool {
    matches!(
        vk,
        0x21 | 0x22
            | 0x23
            | 0x24
            | 0x25
            | 0x26
            | 0x27
            | 0x28
            | 0x2C
            | 0x2D
            | 0x2E
            | 0x5B
            | 0x5C
            | 0x6F
            | 0x90
            | 0xA3
            | 0xA5
    )
}

#[cfg(target_os = "windows")]
fn win_send_vk_inputs(events: &[(u16, bool)]) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyboardLayout, MapVirtualKeyExW, MapVirtualKeyW, SendInput, INPUT, INPUT_0,
        INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY, KEYEVENTF_KEYUP, MAPVK_VK_TO_VSC,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetForegroundWindow, GetWindowThreadProcessId,
    };
    if events.is_empty() {
        return;
    }
    unsafe {
        let fg = GetForegroundWindow();
        let tid = if !fg.is_null() {
            GetWindowThreadProcessId(fg, std::ptr::null_mut())
        } else {
            0
        };
        let hkl = GetKeyboardLayout(tid);
        let mut batch = Vec::with_capacity(events.len());
        for &(vk, pressed) in events {
            let mut scan = if !hkl.is_null() {
                MapVirtualKeyExW(vk as u32, MAPVK_VK_TO_VSC, hkl) as u16
            } else {
                0
            };
            if scan == 0 {
                scan = MapVirtualKeyW(vk as u32, MAPVK_VK_TO_VSC) as u16;
            }
            let mut flags = 0u32;
            if win_is_extended_vk(vk) {
                flags |= KEYEVENTF_EXTENDEDKEY;
            }
            if !pressed {
                flags |= KEYEVENTF_KEYUP;
            }
            batch.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: vk,
                        wScan: scan,
                        dwFlags: flags,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
        SendInput(
            batch.len() as u32,
            batch.as_ptr(),
            std::mem::size_of::<INPUT>() as i32,
        );
    }
}

#[cfg(target_os = "windows")]
fn win_send_unicode_str(text: &str) {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    };
    if text.is_empty() {
        return;
    }
    let mut batch: Vec<INPUT> = Vec::with_capacity(text.len() * 2);
    let flush = |b: &mut Vec<INPUT>| {
        if !b.is_empty() {
            unsafe {
                SendInput(
                    b.len() as u32,
                    b.as_ptr(),
                    std::mem::size_of::<INPUT>() as i32,
                );
            }
            b.clear();
        }
    };
    for ch in text.chars() {
        match ch {
            '\n' => {
                flush(&mut batch);
                win_send_vk_inputs(&[(0x0D, true), (0x0D, false)]);
                continue;
            }
            '\r' => continue,
            '\t' => {
                flush(&mut batch);
                win_send_vk_inputs(&[(0x09, true), (0x09, false)]);
                continue;
            }
            '\0' => continue,
            _ => {}
        }
        let mut buf = [0u16; 2];
        for unit in ch.encode_utf16(&mut buf).iter().copied() {
            batch.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: 0,
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
            batch.push(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 {
                    ki: KEYBDINPUT {
                        wVk: 0,
                        wScan: unit,
                        dwFlags: KEYEVENTF_UNICODE | KEYEVENTF_KEYUP,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            });
        }
    }
    flush(&mut batch);
}

#[cfg(any(target_os = "windows", test))]
#[derive(Debug, PartialEq, Eq)]
enum WinKeyAction {
    None,
    Vk(Vec<(u16, bool)>),
    Unicode(char),
}

#[cfg(any(target_os = "windows", test))]
#[allow(clippy::too_many_arguments)]
fn win_plan_key_event(
    mods: &mut HeldModifiers,
    code: &str,
    key: &str,
    pressed: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
) -> WinKeyAction {
    // If a right-side modifier UP arrives while a Left synthetic modifier is active, emit BOTH releases!
    if !pressed {
        let extra_left_vk = match code {
            "ControlRight" if mods.synth_ctrl => Some(0xA2u16),
            "ShiftRight" if mods.synth_shift => Some(0xA0u16),
            "AltRight" if mods.synth_alt => Some(0xA4u16),
            "MetaRight" if mods.synth_meta => Some(0x5Bu16),
            _ => None,
        };
        if mods.update_from_code(code, false) {
            let mut seq = Vec::with_capacity(2);
            if let Some(vk) = dom_code_to_windows_vk(code) {
                seq.push((vk, false));
            }
            if let Some(lvk) = extra_left_vk {
                seq.push((lvk, false));
            }
            return if seq.is_empty() {
                WinKeyAction::None
            } else {
                WinKeyAction::Vk(seq)
            };
        }
    } else if mods.update_from_code(code, true) {
        if let Some(vk) = dom_code_to_windows_vk(code) {
            return WinKeyAction::Vk(vec![(vk, true)]);
        }
        return WinKeyAction::None;
    }

    let physical_vk = dom_code_to_windows_vk(code);
    if let Some(ch) =
        prefer_unicode_char_injection(code, key, ctrl, alt, meta, physical_vk.is_some())
    {
        if pressed {
            return WinKeyAction::Unicode(ch);
        }
        return WinKeyAction::None;
    }

    if let Some(vk) = physical_vk {
        if pressed {
            let mut seq: Vec<(u16, bool)> = Vec::with_capacity(12);
            // Heal ALL lingering synthetic OR physical modifiers that are no longer reported active
            // (prevents stuck Ctrl/Alt/Meta/Shift after Alt+Tab, focus loss, or paste prompts).
            if !ctrl {
                if mods.synth_ctrl {
                    seq.push((0xA2, false));
                    mods.synth_ctrl = false;
                }
                if mods.lctrl {
                    seq.push((0xA2, false));
                    mods.lctrl = false;
                }
                if mods.rctrl {
                    seq.push((0xA3, false));
                    mods.rctrl = false;
                }
            }
            if !alt {
                if mods.synth_alt {
                    seq.push((0xA4, false));
                    mods.synth_alt = false;
                }
                if mods.lalt {
                    seq.push((0xA4, false));
                    mods.lalt = false;
                }
                if mods.ralt {
                    seq.push((0xA5, false));
                    mods.ralt = false;
                }
            }
            if !meta {
                if mods.synth_meta {
                    seq.push((0x5B, false));
                    mods.synth_meta = false;
                }
                if mods.lmeta {
                    seq.push((0x5B, false));
                    mods.lmeta = false;
                }
                if mods.rmeta {
                    seq.push((0x5C, false));
                    mods.rmeta = false;
                }
            }
            if !shift {
                if mods.synth_shift {
                    seq.push((0xA0, false));
                    mods.synth_shift = false;
                }
                if mods.lshift {
                    seq.push((0xA0, false));
                    mods.lshift = false;
                }
                if mods.rshift {
                    seq.push((0xA1, false));
                    mods.rshift = false;
                }
            }
            // If browser reports a modifier is active (e.g. Ctrl held before focus or rapid
            // synthetic dictation paste) without a prior keydown, hold it across keydown..keyup
            // instead of releasing it in the same SendInput batch (which flips GetAsyncKeyState
            // to UP before target apps process WM_KEYDOWN and causes bare 'v' instead of Ctrl+V).
            if ctrl && !mods.ctrl() && !mods.synth_ctrl {
                seq.push((0xA2, true));
                mods.synth_ctrl = true;
            }
            if alt && !mods.alt() && !mods.synth_alt {
                seq.push((0xA4, true));
                mods.synth_alt = true;
            }
            if shift && !mods.shift() && !mods.synth_shift {
                seq.push((0xA0, true));
                mods.synth_shift = true;
            }
            if meta && !mods.meta() && !mods.synth_meta {
                seq.push((0x5B, true));
                mods.synth_meta = true;
            }
            seq.push((vk, true));
            return WinKeyAction::Vk(seq);
        } else {
            let mut seq: Vec<(u16, bool)> = Vec::with_capacity(5);
            seq.push((vk, false));
            mods.drain_synth_releases(&mut seq);
            return WinKeyAction::Vk(seq);
        }
    } else if pressed {
        if let Some(ch) = printable_single_char(key) {
            return WinKeyAction::Unicode(ch);
        }
    }
    WinKeyAction::None
}

#[cfg(target_os = "windows")]
#[allow(clippy::too_many_arguments)]
fn win_handle_key_event(
    mods: &mut HeldModifiers,
    code: &str,
    key: &str,
    pressed: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
) {
    match win_plan_key_event(mods, code, key, pressed, ctrl, alt, shift, meta) {
        WinKeyAction::None => {}
        WinKeyAction::Vk(seq) => win_send_vk_inputs(&seq),
                WinKeyAction::Unicode(ch) => {
            // Heal any stuck physical/synthetic Ctrl/Alt/Meta before Unicode injection
            let mut heal: Vec<(u16, bool)> = Vec::new();
            if !ctrl {
                if mods.synth_ctrl || mods.lctrl {
                    heal.push((0xA2, false));
                    mods.synth_ctrl = false;
                    mods.lctrl = false;
                }
                if mods.rctrl {
                    heal.push((0xA3, false));
                    mods.rctrl = false;
                }
            }
            if !alt {
                if mods.synth_alt || mods.lalt {
                    heal.push((0xA4, false));
                    mods.synth_alt = false;
                    mods.lalt = false;
                }
                if mods.ralt {
                    heal.push((0xA5, false));
                    mods.ralt = false;
                }
            }
            if !meta {
                if mods.synth_meta || mods.lmeta {
                    heal.push((0x5B, false));
                    mods.synth_meta = false;
                    mods.lmeta = false;
                }
                if mods.rmeta {
                    heal.push((0x5C, false));
                    mods.rmeta = false;
                }
            }
            if !heal.is_empty() {
                win_send_vk_inputs(&heal);
            }
            let mut utf8 = [0u8; 4];
            win_send_unicode_str(ch.encode_utf8(&mut utf8));
        }
    }
}

#[cfg(target_os = "windows")]
fn win_release_all_modifiers() {
    win_send_vk_inputs(&[
        (0xA0, false), // VK_LSHIFT
        (0xA1, false), // VK_RSHIFT
        (0xA2, false), // VK_LCONTROL
        (0xA3, false), // VK_RCONTROL
        (0xA4, false), // VK_LMENU
        (0xA5, false), // VK_RMENU
        (0x5B, false), // VK_LWIN
        (0x5C, false), // VK_RWIN
    ]);
}

/// Map physical DOM `KeyboardEvent.code` to macOS ANSI virtual keycodes (`kVK_*`).
/// Works identically across all threads without touching Carbon `TISCopyCurrentKeyboardInputSource`
/// (which aborts with `SIGTRAP` when invoked off the main thread on modern macOS).
pub fn dom_code_to_macos_vk(code: &str) -> Option<u16> {
    match code {
        "KeyA" => Some(0x00),
        "KeyS" => Some(0x01),
        "KeyD" => Some(0x02),
        "KeyF" => Some(0x03),
        "KeyH" => Some(0x04),
        "KeyG" => Some(0x05),
        "KeyZ" => Some(0x06),
        "KeyX" => Some(0x07),
        "KeyC" => Some(0x08),
        "KeyV" => Some(0x09),
        "KeyB" => Some(0x0B),
        "KeyQ" => Some(0x0C),
        "KeyW" => Some(0x0D),
        "KeyE" => Some(0x0E),
        "KeyR" => Some(0x0F),
        "KeyY" => Some(0x10),
        "KeyT" => Some(0x11),
        "Digit1" => Some(0x12),
        "Digit2" => Some(0x13),
        "Digit3" => Some(0x14),
        "Digit4" => Some(0x15),
        "Digit6" => Some(0x16),
        "Digit5" => Some(0x17),
        "Equal" => Some(0x18),
        "Digit9" => Some(0x19),
        "Digit7" => Some(0x1A),
        "Minus" => Some(0x1B),
        "Digit8" => Some(0x1C),
        "Digit0" => Some(0x1D),
        "BracketRight" => Some(0x1E),
        "KeyO" => Some(0x1F),
        "KeyU" => Some(0x20),
        "BracketLeft" => Some(0x21),
        "KeyI" => Some(0x22),
        "KeyP" => Some(0x23),
        "Enter" => Some(0x24),
        "KeyL" => Some(0x25),
        "KeyJ" => Some(0x26),
        "Quote" => Some(0x27),
        "KeyK" => Some(0x28),
        "Semicolon" => Some(0x29),
        "Backslash" => Some(0x2A),
        "Comma" => Some(0x2B),
        "Slash" => Some(0x2C),
        "KeyN" => Some(0x2D),
        "KeyM" => Some(0x2E),
        "Period" => Some(0x2F),
        "Tab" => Some(0x30),
        "Space" => Some(0x31),
        "Backquote" => Some(0x32),
        "Backspace" => Some(0x33),
        "Escape" => Some(0x35),
        "MetaRight" => Some(0x36),
        "MetaLeft" => Some(0x37),
        "ShiftLeft" => Some(0x38),
        "CapsLock" => Some(0x39),
        "AltLeft" => Some(0x3A),
        "ControlLeft" => Some(0x3B),
        "ShiftRight" => Some(0x3C),
        "AltRight" => Some(0x3D),
        "ControlRight" => Some(0x3E),
        "NumpadDecimal" => Some(0x41),
        "NumpadMultiply" => Some(0x43),
        "NumpadAdd" => Some(0x45),
        "NumpadDivide" => Some(0x4B),
        "NumpadEnter" => Some(0x4C),
        "NumpadSubtract" => Some(0x4E),
        "Numpad0" => Some(0x52),
        "Numpad1" => Some(0x53),
        "Numpad2" => Some(0x54),
        "Numpad3" => Some(0x55),
        "Numpad4" => Some(0x56),
        "Numpad5" => Some(0x57),
        "Numpad6" => Some(0x58),
        "Numpad7" => Some(0x59),
        "Numpad8" => Some(0x5B),
        "Numpad9" => Some(0x5C),
        "F5" => Some(0x60),
        "F6" => Some(0x61),
        "F7" => Some(0x62),
        "F3" => Some(0x63),
        "F8" => Some(0x64),
        "F9" => Some(0x65),
        "F11" => Some(0x67),
        "F10" => Some(0x6D),
        "F12" => Some(0x6F),
        "Home" => Some(0x73),
        "PageUp" => Some(0x74),
        "Delete" => Some(0x75),
        "F4" => Some(0x76),
        "End" => Some(0x77),
        "F2" => Some(0x78),
        "PageDown" => Some(0x79),
        "F1" => Some(0x7A),
        "ArrowLeft" => Some(0x7B),
        "ArrowRight" => Some(0x7C),
        "ArrowDown" => Some(0x7D),
        "ArrowUp" => Some(0x7E),
        _ => None,
    }
}

/// Expected character produced by a physical US ANSI macOS keycode + Shift state.
#[cfg(any(target_os = "macos", test))]
fn macos_us_ansi_char(code: &str, shift: bool) -> Option<char> {
    if let Some(rest) = code.strip_prefix("Key") {
        if rest.len() == 1 {
            let b = rest.as_bytes()[0];
            if b.is_ascii_uppercase() {
                return Some(if shift { b as char } else { (b + 32) as char });
            }
        }
    }
    match (code, shift) {
        ("Digit1", false) => Some('1'),
        ("Digit1", true) => Some('!'),
        ("Digit2", false) => Some('2'),
        ("Digit2", true) => Some('@'),
        ("Digit3", false) => Some('3'),
        ("Digit3", true) => Some('#'),
        ("Digit4", false) => Some('4'),
        ("Digit4", true) => Some('$'),
        ("Digit5", false) => Some('5'),
        ("Digit5", true) => Some('%'),
        ("Digit6", false) => Some('6'),
        ("Digit6", true) => Some('^'),
        ("Digit7", false) => Some('7'),
        ("Digit7", true) => Some('&'),
        ("Digit8", false) => Some('8'),
        ("Digit8", true) => Some('*'),
        ("Digit9", false) => Some('9'),
        ("Digit9", true) => Some('('),
        ("Digit0", false) => Some('0'),
        ("Digit0", true) => Some(')'),
        ("Minus", false) => Some('-'),
        ("Minus", true) => Some('_'),
        ("Equal", false) => Some('='),
        ("Equal", true) => Some('+'),
        ("BracketLeft", false) => Some('['),
        ("BracketLeft", true) => Some('{'),
        ("BracketRight", false) => Some(']'),
        ("BracketRight", true) => Some('}'),
        ("Backslash", false) => Some('\\'),
        ("Backslash", true) => Some('|'),
        ("Semicolon", false) => Some(';'),
        ("Semicolon", true) => Some(':'),
        ("Quote", false) => Some('\''),
        ("Quote", true) => Some('"'),
        ("Comma", false) => Some(','),
        ("Comma", true) => Some('<'),
        ("Period", false) => Some('.'),
        ("Period", true) => Some('>'),
        ("Slash", false) => Some('/'),
        ("Slash", true) => Some('?'),
        ("Backquote", false) => Some('`'),
        ("Backquote", true) => Some('~'),
        ("Space", _) => Some(' '),
        _ => None,
    }
}

/// Map an ASCII character to its physical macOS ANSI virtual keycode `(kVK_*, needs_shift)`.
/// Used so `TextInput` (e.g. mobile keyboards) and unmapped keys inject genuine HID keystrokes
/// that macOS `LoginWindow` and `NSSecureTextField` accept natively.
#[cfg(any(target_os = "macos", test))]
fn ascii_char_to_macos_vk(ch: char) -> Option<(u16, bool)> {
    let (code, shift) = match ch {
        'a'..='z' => {
            let upper = (ch as u8 - 32) as char;
            let code_str = match upper {
                'A' => "KeyA",
                'B' => "KeyB",
                'C' => "KeyC",
                'D' => "KeyD",
                'E' => "KeyE",
                'F' => "KeyF",
                'G' => "KeyG",
                'H' => "KeyH",
                'I' => "KeyI",
                'J' => "KeyJ",
                'K' => "KeyK",
                'L' => "KeyL",
                'M' => "KeyM",
                'N' => "KeyN",
                'O' => "KeyO",
                'P' => "KeyP",
                'Q' => "KeyQ",
                'R' => "KeyR",
                'S' => "KeyS",
                'T' => "KeyT",
                'U' => "KeyU",
                'V' => "KeyV",
                'W' => "KeyW",
                'X' => "KeyX",
                'Y' => "KeyY",
                'Z' => "KeyZ",
                _ => return None,
            };
            (code_str, false)
        }
        'A'..='Z' => {
            let code_str = match ch {
                'A' => "KeyA",
                'B' => "KeyB",
                'C' => "KeyC",
                'D' => "KeyD",
                'E' => "KeyE",
                'F' => "KeyF",
                'G' => "KeyG",
                'H' => "KeyH",
                'I' => "KeyI",
                'J' => "KeyJ",
                'K' => "KeyK",
                'L' => "KeyL",
                'M' => "KeyM",
                'N' => "KeyN",
                'O' => "KeyO",
                'P' => "KeyP",
                'Q' => "KeyQ",
                'R' => "KeyR",
                'S' => "KeyS",
                'T' => "KeyT",
                'U' => "KeyU",
                'V' => "KeyV",
                'W' => "KeyW",
                'X' => "KeyX",
                'Y' => "KeyY",
                'Z' => "KeyZ",
                _ => return None,
            };
            (code_str, true)
        }
        '0' => ("Digit0", false),
        '1' => ("Digit1", false),
        '2' => ("Digit2", false),
        '3' => ("Digit3", false),
        '4' => ("Digit4", false),
        '5' => ("Digit5", false),
        '6' => ("Digit6", false),
        '7' => ("Digit7", false),
        '8' => ("Digit8", false),
        '9' => ("Digit9", false),
        '!' => ("Digit1", true),
        '@' => ("Digit2", true),
        '#' => ("Digit3", true),
        '$' => ("Digit4", true),
        '%' => ("Digit5", true),
        '^' => ("Digit6", true),
        '&' => ("Digit7", true),
        '*' => ("Digit8", true),
        '(' => ("Digit9", true),
        ')' => ("Digit0", true),
        '-' => ("Minus", false),
        '_' => ("Minus", true),
        '=' => ("Equal", false),
        '+' => ("Equal", true),
        '[' => ("BracketLeft", false),
        '{' => ("BracketLeft", true),
        ']' => ("BracketRight", false),
        '}' => ("BracketRight", true),
        '\\' => ("Backslash", false),
        '|' => ("Backslash", true),
        ';' => ("Semicolon", false),
        ':' => ("Semicolon", true),
        '\'' => ("Quote", false),
        '"' => ("Quote", true),
        ',' => ("Comma", false),
        '<' => ("Comma", true),
        '.' => ("Period", false),
        '>' => ("Period", true),
        '/' => ("Slash", false),
        '?' => ("Slash", true),
        '`' => ("Backquote", false),
        '~' => ("Backquote", true),
        ' ' => ("Space", false),
        '\t' => ("Tab", false),
        '\n' => ("Enter", false),
        _ => return None,
    };
    dom_code_to_macos_vk(code).map(|vk| (vk, shift))
}

/// Decide whether a macOS `CGEvent` keyboard press should attach `CGEventKeyboardSetUnicodeString`.
/// - Never attach on keyup (`!pressed`) or modifier shortcuts (`ctrl`/`alt`/`meta`).
/// - Never override a physical `CGKeyCode` at `LoginWindow` or while Secure Event Input is active,
///   because `loginwindow` / `NSSecureTextField` reject or ignore Unicode-overridden synthetic events.
/// - Omit the override whenever `(code, shift)` natively maps to `key` on US ANSI (all ASCII letters,
///   digits, and US symbols), keeping events indistinguishable from a physical HID keyboard.
#[cfg(any(target_os = "macos", test))]
#[allow(clippy::too_many_arguments)]
fn macos_unicode_override(
    code: &str,
    key: &str,
    pressed: bool,
    ctrl: bool,
    alt: bool,
    shift: bool,
    meta: bool,
    has_physical_vk: bool,
    login_or_secure: bool,
) -> Option<char> {
    if !pressed || ctrl || alt || meta {
        return None;
    }
    let ch = printable_single_char(key)?;
    if has_physical_vk {
        if login_or_secure {
            return None;
        }
        if macos_us_ansi_char(code, shift) == Some(ch) {
            return None;
        }
    }
    Some(ch)
}

/// Native, 100% thread-safe CoreGraphics (`CGEvent`) input engine for macOS.
/// Avoids AppKit `NSEvent` and Carbon `TISCopyCurrentKeyboardInputSource` (which crash off the
/// main thread on macOS 14/15/26) and injects mouse, double-click, scroll, keyboard shortcuts, and
/// Unicode text cleanly at both `LoginWindow` and `Aqua`.
#[cfg(target_os = "macos")]
mod macos_input {
    use super::{
        ascii_char_to_macos_vk, dom_code_to_macos_vk, macos_unicode_override, monitor_bounds,
        printable_single_char, HeldModifiers, InputCommand,
    };
    use kestrel_proto::{MouseBtn, SpecialActionKind};
    use std::ffi::c_void;
    use std::time::{Duration, Instant};
    use tokio::sync::mpsc;
    use tracing::warn;

    #[repr(C)]
    #[derive(Copy, Clone)]
    struct CGPoint {
        x: f64,
        y: f64,
    }

    const K_CG_EVENT_SOURCE_COMBINED: i32 = 0;
    const K_CG_EVENT_SOURCE_HID_SYSTEM: i32 = 1;
    const K_CG_HID_EVENT_TAP: u32 = 0;

    const K_CG_EVENT_LEFT_MOUSE_DOWN: u32 = 1;
    const K_CG_EVENT_LEFT_MOUSE_UP: u32 = 2;
    const K_CG_EVENT_RIGHT_MOUSE_DOWN: u32 = 3;
    const K_CG_EVENT_RIGHT_MOUSE_UP: u32 = 4;
    const K_CG_EVENT_MOUSE_MOVED: u32 = 5;
    const K_CG_EVENT_LEFT_MOUSE_DRAGGED: u32 = 6;
    const K_CG_EVENT_RIGHT_MOUSE_DRAGGED: u32 = 7;
    const K_CG_EVENT_FLAGS_CHANGED: u32 = 12;
    const K_CG_EVENT_OTHER_MOUSE_DOWN: u32 = 25;
    const K_CG_EVENT_OTHER_MOUSE_UP: u32 = 26;
    const K_CG_EVENT_OTHER_MOUSE_DRAGGED: u32 = 27;

    const K_CG_MOUSE_BUTTON_LEFT: u32 = 0;
    const K_CG_MOUSE_BUTTON_RIGHT: u32 = 1;
    const K_CG_MOUSE_BUTTON_CENTER: u32 = 2;

    const K_CG_MOUSE_EVENT_CLICK_STATE: u32 = 1;
    const K_CG_MOUSE_EVENT_DELTA_X: u32 = 4;
    const K_CG_MOUSE_EVENT_DELTA_Y: u32 = 5;
    const K_CG_SCROLL_UNIT_LINE: u32 = 1;

    const FLAG_CAPS: u64 = 0x0001_0000;
    const FLAG_SHIFT: u64 = 0x0002_0000;
    const FLAG_CTRL: u64 = 0x0004_0000;
    const FLAG_ALT: u64 = 0x0008_0000;
    const FLAG_CMD: u64 = 0x0010_0000;
    const FLAG_NON_COALESCED: u64 = 0x0000_0100;

    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventSourceCreate(state_id: i32) -> *const c_void;
        fn CGEventSourceSetLocalEventsSuppressionInterval(source: *const c_void, seconds: f64);
        fn CGSessionCopyCurrentDictionary() -> *const c_void;
        fn CGEventCreateMouseEvent(
            source: *const c_void,
            mouse_type: u32,
            mouse_cursor_position: CGPoint,
            mouse_button: u32,
        ) -> *mut c_void;
        fn CGEventCreateKeyboardEvent(
            source: *const c_void,
            virtual_key: u16,
            key_down: bool,
        ) -> *mut c_void;
        fn CGEventKeyboardSetUnicodeString(
            event: *mut c_void,
            string_length: usize,
            unicode_string: *const u16,
        );
        fn CGEventCreateScrollWheelEvent2(
            source: *const c_void,
            units: u32,
            wheel_count: u32,
            wheel1: i32,
            wheel2: i32,
            wheel3: i32,
        ) -> *mut c_void;
        fn CGEventSetType(event: *mut c_void, event_type: u32);
        fn CGEventSetFlags(event: *mut c_void, flags: u64);
        fn CGEventSetIntegerValueField(event: *mut c_void, field: u32, value: i64);
        fn CGEventPost(tap: u32, event: *mut c_void);
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFDictionaryGetValue(the_dict: *const c_void, key: *const c_void) -> *const c_void;
        fn CFBooleanGetValue(boolean: *const c_void) -> u8;
        fn CFStringCreateWithCString(
            alloc: *const c_void,
            c_str: *const std::ffi::c_char,
            encoding: u32,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "Carbon", kind = "framework")]
    extern "C" {
        fn IsSecureEventInputEnabled() -> u8;
    }

    fn is_login_or_secure_input() -> bool {
        if unsafe { libc::geteuid() } == 0 {
            return true;
        }
        if unsafe { IsSecureEventInputEnabled() } != 0 {
            return true;
        }
        unsafe {
            let dict = CGSessionCopyCurrentDictionary();
            if dict.is_null() {
                return true;
            }
            let key = CFStringCreateWithCString(
                std::ptr::null(),
                c"kCGSessionLoginDoneKey".as_ptr(),
                K_CF_STRING_ENCODING_UTF8,
            );
            let login_done = if !key.is_null() {
                let val = CFDictionaryGetValue(dict, key);
                CFRelease(key);
                !val.is_null() && CFBooleanGetValue(val) != 0
            } else {
                true
            };
            CFRelease(dict);
            !login_done
        }
    }

    fn create_hid_event_source() -> *const c_void {
        unsafe {
            let mut src = CGEventSourceCreate(K_CG_EVENT_SOURCE_HID_SYSTEM);
            if src.is_null() {
                src = CGEventSourceCreate(K_CG_EVENT_SOURCE_COMBINED);
            }
            if !src.is_null() {
                CGEventSourceSetLocalEventsSuppressionInterval(src, 0.0);
            }
            src
        }
    }

    struct MacInputState {
        source: *const c_void,
        flags: u64,
        held_mods: HeldModifiers,
        pressed_buttons: u8,
        last_x: f64,
        last_y: f64,
        last_click_at: Option<Instant>,
        last_click_pos: (f64, f64),
        click_count: i64,
        last_perm_check: Option<Instant>,
    }

    impl Drop for MacInputState {
        fn drop(&mut self) {
            if !self.source.is_null() {
                unsafe { CFRelease(self.source) };
            }
        }
    }

    impl MacInputState {
        fn new() -> Self {
            let source = create_hid_event_source();
            Self {
                source,
                flags: 0,
                held_mods: HeldModifiers::default(),
                pressed_buttons: 0,
                last_x: 0.0,
                last_y: 0.0,
                last_click_at: None,
                last_click_pos: (0.0, 0.0),
                click_count: 1,
                last_perm_check: None,
            }
        }

        fn ensure_source(&mut self) -> *const c_void {
            if self.source.is_null() {
                self.source = create_hid_event_source();
            }
            self.source
        }

        /// Log a rate-limited diagnostic warning if an Aqua user session lacks Accessibility
        /// permission, WITHOUT ever dropping `CGEventPost` calls — because at `LoginWindow`
        /// (running as root before user login), `AXIsProcessTrusted()` / `CGPreflightPostEventAccess()`
        /// can return `false` even when HID `CGEventPost` succeeds.
        fn warn_if_untrusted(&mut self) {
            if unsafe { libc::geteuid() } == 0 {
                return;
            }
            let due = self
                .last_perm_check
                .map(|t| t.elapsed() >= Duration::from_secs(30))
                .unwrap_or(true);
            if !due {
                return;
            }
            self.last_perm_check = Some(Instant::now());
            if !crate::macos_permissions::has_post_event_access() {
                warn!("macOS Accessibility not granted: enable 'Kestrel Host Agent' under System Settings -> Privacy & Security -> Accessibility / Device Control and Data Access");
            }
        }

        fn to_point(monitor_idx: u32, nx: f32, ny: f32) -> Option<CGPoint> {
            if !nx.is_finite() || !ny.is_finite() {
                return None;
            }
            let (mx, my, mw, mh) = monitor_bounds(monitor_idx);
            let x = mx as f64 + (nx.clamp(0.0, 1.0) as f64 * mw.saturating_sub(1) as f64).round();
            let y = my as f64 + (ny.clamp(0.0, 1.0) as f64 * mh.saturating_sub(1) as f64).round();
            Some(CGPoint { x, y })
        }

        fn move_abs(&mut self, monitor_idx: u32, nx: f32, ny: f32) {
            let Some(pt) = Self::to_point(monitor_idx, nx, ny) else {
                return;
            };
            let dx = (pt.x - self.last_x).round() as i64;
            let dy = (pt.y - self.last_y).round() as i64;
            self.last_x = pt.x;
            self.last_y = pt.y;

            let (ev_type, btn) = if self.pressed_buttons & 1 != 0 {
                (K_CG_EVENT_LEFT_MOUSE_DRAGGED, K_CG_MOUSE_BUTTON_LEFT)
            } else if self.pressed_buttons & 2 != 0 {
                (K_CG_EVENT_RIGHT_MOUSE_DRAGGED, K_CG_MOUSE_BUTTON_RIGHT)
            } else if self.pressed_buttons & 4 != 0 {
                (K_CG_EVENT_OTHER_MOUSE_DRAGGED, K_CG_MOUSE_BUTTON_CENTER)
            } else {
                (K_CG_EVENT_MOUSE_MOVED, K_CG_MOUSE_BUTTON_LEFT)
            };

            let src = self.ensure_source();
            unsafe {
                let ev = CGEventCreateMouseEvent(src, ev_type, pt, btn);
                if !ev.is_null() {
                    CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_DELTA_X, dx);
                    CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_DELTA_Y, dy);
                    CGEventSetFlags(ev, self.flags | FLAG_NON_COALESCED);
                    CGEventPost(K_CG_HID_EVENT_TAP, ev);
                    CFRelease(ev.cast());
                }
            }
        }

        fn move_rel(&mut self, dx: i32, dy: i32) {
            if dx == 0 && dy == 0 {
                return;
            }
            let dx = dx.clamp(-2000, 2000) as f64;
            let dy = dy.clamp(-2000, 2000) as f64;
            self.last_x += dx;
            self.last_y += dy;
            let pt = CGPoint {
                x: self.last_x,
                y: self.last_y,
            };
            let (ev_type, btn) = if self.pressed_buttons & 1 != 0 {
                (K_CG_EVENT_LEFT_MOUSE_DRAGGED, K_CG_MOUSE_BUTTON_LEFT)
            } else if self.pressed_buttons & 2 != 0 {
                (K_CG_EVENT_RIGHT_MOUSE_DRAGGED, K_CG_MOUSE_BUTTON_RIGHT)
            } else if self.pressed_buttons & 4 != 0 {
                (K_CG_EVENT_OTHER_MOUSE_DRAGGED, K_CG_MOUSE_BUTTON_CENTER)
            } else {
                (K_CG_EVENT_MOUSE_MOVED, K_CG_MOUSE_BUTTON_LEFT)
            };
            let src = self.ensure_source();
            unsafe {
                let ev = CGEventCreateMouseEvent(src, ev_type, pt, btn);
                if !ev.is_null() {
                    CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_DELTA_X, dx.round() as i64);
                    CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_DELTA_Y, dy.round() as i64);
                    CGEventSetFlags(ev, self.flags | FLAG_NON_COALESCED);
                    CGEventPost(K_CG_HID_EVENT_TAP, ev);
                    CFRelease(ev.cast());
                }
            }
        }

        fn mouse_button(
            &mut self,
            monitor_idx: u32,
            button: MouseBtn,
            pressed: bool,
            nx: f32,
            ny: f32,
        ) {
            let Some(pt) = Self::to_point(monitor_idx, nx, ny) else {
                return;
            };
            self.last_x = pt.x;
            self.last_y = pt.y;
            let (mask, cg_btn, ev_type) = match button {
                MouseBtn::Left => (
                    1u8,
                    K_CG_MOUSE_BUTTON_LEFT,
                    if pressed {
                        K_CG_EVENT_LEFT_MOUSE_DOWN
                    } else {
                        K_CG_EVENT_LEFT_MOUSE_UP
                    },
                ),
                MouseBtn::Right => (
                    2u8,
                    K_CG_MOUSE_BUTTON_RIGHT,
                    if pressed {
                        K_CG_EVENT_RIGHT_MOUSE_DOWN
                    } else {
                        K_CG_EVENT_RIGHT_MOUSE_UP
                    },
                ),
                MouseBtn::Middle => (
                    4u8,
                    K_CG_MOUSE_BUTTON_CENTER,
                    if pressed {
                        K_CG_EVENT_OTHER_MOUSE_DOWN
                    } else {
                        K_CG_EVENT_OTHER_MOUSE_UP
                    },
                ),
            };
            if pressed {
                self.pressed_buttons |= mask;
                let near = (pt.x - self.last_click_pos.0).abs() <= 6.0
                    && (pt.y - self.last_click_pos.1).abs() <= 6.0;
                let within_double_click = self
                    .last_click_at
                    .map(|t| t.elapsed() <= Duration::from_millis(500))
                    .unwrap_or(false);
                if within_double_click && near {
                    self.click_count = (self.click_count + 1).min(3);
                } else {
                    self.click_count = 1;
                }
                self.last_click_at = Some(Instant::now());
                self.last_click_pos = (pt.x, pt.y);
            } else {
                self.pressed_buttons &= !mask;
            }
            let src = self.ensure_source();
            unsafe {
                let ev = CGEventCreateMouseEvent(src, ev_type, pt, cg_btn);
                if !ev.is_null() {
                    CGEventSetIntegerValueField(ev, K_CG_MOUSE_EVENT_CLICK_STATE, self.click_count);
                    CGEventSetFlags(ev, self.flags | FLAG_NON_COALESCED);
                    CGEventPost(K_CG_HID_EVENT_TAP, ev);
                    CFRelease(ev.cast());
                }
            }
        }

        fn scroll(&mut self, dx: i32, dy: i32) {
            let v = -dy.clamp(-10, 10);
            let h = -dx.clamp(-10, 10);
            if v == 0 && h == 0 {
                return;
            }
            let src = self.ensure_source();
            unsafe {
                let ev = CGEventCreateScrollWheelEvent2(
                    src,
                    K_CG_SCROLL_UNIT_LINE,
                    2,
                    v,
                    h,
                    0,
                );
                if !ev.is_null() {
                    CGEventSetFlags(ev, self.flags | FLAG_NON_COALESCED);
                    CGEventPost(K_CG_HID_EVENT_TAP, ev);
                    CFRelease(ev.cast());
                }
            }
        }

        fn post_vk_with_flags(
            &mut self,
            vk: u16,
            pressed: bool,
            is_modifier: bool,
            flags: u64,
            unicode_char: Option<char>,
        ) {
            let src = self.ensure_source();
            unsafe {
                let ev = CGEventCreateKeyboardEvent(src, vk, pressed);
                if !ev.is_null() {
                    if is_modifier {
                        CGEventSetType(ev, K_CG_EVENT_FLAGS_CHANGED);
                    }
                    CGEventSetFlags(ev, flags | FLAG_NON_COALESCED);
                    if pressed {
                        if let Some(ch) = unicode_char {
                            let mut buf = [0u16; 2];
                            let slice = ch.encode_utf16(&mut buf);
                            CGEventKeyboardSetUnicodeString(ev, slice.len(), slice.as_ptr());
                        }
                    }
                    CGEventPost(K_CG_HID_EVENT_TAP, ev);
                    CFRelease(ev.cast());
                }
            }
        }

        fn post_vk(&mut self, vk: u16, pressed: bool, is_modifier: bool) {
            let flags = self.flags;
            self.post_vk_with_flags(vk, pressed, is_modifier, flags, None);
        }

        fn rebuild_modifier_flags(&mut self) {
            let caps = self.flags & FLAG_CAPS;
            let mut next = caps;
            if self.held_mods.shift() || self.held_mods.synth_shift {
                next |= FLAG_SHIFT;
            }
            if self.held_mods.ctrl() || self.held_mods.synth_ctrl {
                next |= FLAG_CTRL;
            }
            if self.held_mods.alt() || self.held_mods.synth_alt {
                next |= FLAG_ALT;
            }
            if self.held_mods.meta() || self.held_mods.synth_meta {
                next |= FLAG_CMD;
            }
            self.flags = next;
        }

        fn release_synth_modifiers(&mut self) {
            if self.held_mods.synth_meta {
                self.held_mods.synth_meta = false;
                self.rebuild_modifier_flags();
                self.post_vk(0x37, false, true);
            }
            if self.held_mods.synth_shift {
                self.held_mods.synth_shift = false;
                self.rebuild_modifier_flags();
                self.post_vk(0x38, false, true);
            }
            if self.held_mods.synth_alt {
                self.held_mods.synth_alt = false;
                self.rebuild_modifier_flags();
                self.post_vk(0x3A, false, true);
            }
            if self.held_mods.synth_ctrl {
                self.held_mods.synth_ctrl = false;
                self.rebuild_modifier_flags();
                self.post_vk(0x3B, false, true);
            }
        }

        fn tap_physical_vk(&mut self, vk: u16, needs_shift: bool) {
            let synth_shift = needs_shift && !self.held_mods.shift() && !self.held_mods.synth_shift;
            if synth_shift {
                self.held_mods.synth_shift = true;
                self.rebuild_modifier_flags();
                self.post_vk(0x38, true, true);
            }
            let flags = self.flags;
            self.post_vk_with_flags(vk, true, false, flags, None);
            self.post_vk_with_flags(vk, false, false, flags, None);
            if synth_shift {
                self.held_mods.synth_shift = false;
                self.rebuild_modifier_flags();
                self.post_vk(0x38, false, true);
            }
        }

        #[allow(clippy::too_many_arguments)]
        fn key_event(
            &mut self,
            code: &str,
            key: &str,
            pressed: bool,
            ctrl: bool,
            alt: bool,
            shift: bool,
            meta: bool,
        ) {
            if code == "CapsLock" {
                if pressed {
                    self.flags ^= FLAG_CAPS;
                }
                if let Some(vk) = dom_code_to_macos_vk(code) {
                    self.post_vk(vk, pressed, true);
                }
                return;
            }
            let prev_synth = (
                self.held_mods.synth_ctrl,
                self.held_mods.synth_alt,
                self.held_mods.synth_shift,
                self.held_mods.synth_meta,
            );
            if self.held_mods.update_from_code(code, pressed) {
                self.rebuild_modifier_flags();
                if let Some(vk) = dom_code_to_macos_vk(code) {
                    self.post_vk(vk, pressed, true);
                }
                // If a Right-side modifier UP cleared a synthetic Left modifier, also release the Left VK
                if !pressed {
                    if code == "ControlRight" && prev_synth.0 {
                        self.post_vk(0x3B, false, true);
                    } else if code == "AltRight" && prev_synth.1 {
                        self.post_vk(0x3A, false, true);
                    } else if code == "ShiftRight" && prev_synth.2 {
                        self.post_vk(0x38, false, true);
                    } else if code == "MetaRight" && prev_synth.3 {
                        self.post_vk(0x37, false, true);
                    }
                }
                return;
            }

            if let Some(vk) = dom_code_to_macos_vk(code) {
                if pressed {
                    // Heal ANY lingering synthetic OR stuck physical modifiers no longer reported active
                    if !ctrl && (self.held_mods.synth_ctrl || self.held_mods.ctrl()) {
                        let (l, r) = (self.held_mods.lctrl || self.held_mods.synth_ctrl, self.held_mods.rctrl);
                        self.held_mods.synth_ctrl = false;
                        self.held_mods.lctrl = false;
                        self.held_mods.rctrl = false;
                        self.rebuild_modifier_flags();
                        if l { self.post_vk(0x3B, false, true); }
                        if r { self.post_vk(0x3E, false, true); }
                    }
                    if !alt && (self.held_mods.synth_alt || self.held_mods.alt()) {
                        let (l, r) = (self.held_mods.lalt || self.held_mods.synth_alt, self.held_mods.ralt);
                        self.held_mods.synth_alt = false;
                        self.held_mods.lalt = false;
                        self.held_mods.ralt = false;
                        self.rebuild_modifier_flags();
                        if l { self.post_vk(0x3A, false, true); }
                        if r { self.post_vk(0x3D, false, true); }
                    }
                    if !shift && (self.held_mods.synth_shift || self.held_mods.shift()) {
                        let (l, r) = (self.held_mods.lshift || self.held_mods.synth_shift, self.held_mods.rshift);
                        self.held_mods.synth_shift = false;
                        self.held_mods.lshift = false;
                        self.held_mods.rshift = false;
                        self.rebuild_modifier_flags();
                        if l { self.post_vk(0x38, false, true); }
                        if r { self.post_vk(0x3C, false, true); }
                    }
                    if !meta && (self.held_mods.synth_meta || self.held_mods.meta()) {
                        let (l, r) = (self.held_mods.lmeta || self.held_mods.synth_meta, self.held_mods.rmeta);
                        self.held_mods.synth_meta = false;
                        self.held_mods.lmeta = false;
                        self.held_mods.rmeta = false;
                        self.rebuild_modifier_flags();
                        if l { self.post_vk(0x37, false, true); }
                        if r { self.post_vk(0x36, false, true); }
                    }
                    // Emit real FLAGS_CHANGED presses for missing active modifiers so LoginWindow
                    // and Secure Event Input see true hardware modifier state (uppercase/symbols/Cmd+V).
                    if ctrl && !self.held_mods.ctrl() && !self.held_mods.synth_ctrl {
                        self.held_mods.synth_ctrl = true;
                        self.rebuild_modifier_flags();
                        self.post_vk(0x3B, true, true);
                    }
                    if alt && !self.held_mods.alt() && !self.held_mods.synth_alt {
                        self.held_mods.synth_alt = true;
                        self.rebuild_modifier_flags();
                        self.post_vk(0x3A, true, true);
                    }
                    if shift && !self.held_mods.shift() && !self.held_mods.synth_shift {
                        self.held_mods.synth_shift = true;
                        self.rebuild_modifier_flags();
                        self.post_vk(0x38, true, true);
                    }
                    if meta && !self.held_mods.meta() && !self.held_mods.synth_meta {
                        self.held_mods.synth_meta = true;
                        self.rebuild_modifier_flags();
                        self.post_vk(0x37, true, true);
                    }
                }

                let mut effective_flags = self.flags & FLAG_CAPS;
                if shift || self.held_mods.shift() || self.held_mods.synth_shift {
                    effective_flags |= FLAG_SHIFT;
                }
                if ctrl || self.held_mods.ctrl() || self.held_mods.synth_ctrl {
                    effective_flags |= FLAG_CTRL;
                }
                if alt || self.held_mods.alt() || self.held_mods.synth_alt {
                    effective_flags |= FLAG_ALT;
                }
                if meta || self.held_mods.meta() || self.held_mods.synth_meta {
                    effective_flags |= FLAG_CMD;
                }

                let login_or_secure = is_login_or_secure_input();
                let unicode_override = macos_unicode_override(
                    code,
                    key,
                    pressed,
                    ctrl,
                    alt,
                    shift,
                    meta,
                    true,
                    login_or_secure,
                );
                self.post_vk_with_flags(vk, pressed, false, effective_flags, unicode_override);

                if !pressed {
                    self.release_synth_modifiers();
                }
            } else if pressed {
                if let Some(ch) = printable_single_char(key) {
                    if let Some((vk, needs_shift)) = ascii_char_to_macos_vk(ch) {
                        self.tap_physical_vk(vk, needs_shift);
                    } else {
                        let mut utf8 = [0u8; 4];
                        self.type_unicode(ch.encode_utf8(&mut utf8));
                    }
                }
            }
        }

        fn post_unicode_utf16_chunks(&mut self, utf16: &[u16]) {
            if utf16.is_empty() {
                return;
            }
            let src = self.ensure_source();
            for chunk in utf16.chunks(20) {
                unsafe {
                    let down = CGEventCreateKeyboardEvent(src, 0, true);
                    if !down.is_null() {
                        CGEventKeyboardSetUnicodeString(down, chunk.len(), chunk.as_ptr());
                        CGEventSetFlags(down, FLAG_NON_COALESCED);
                        CGEventPost(K_CG_HID_EVENT_TAP, down);
                        CFRelease(down.cast());
                    }
                    let up = CGEventCreateKeyboardEvent(src, 0, false);
                    if !up.is_null() {
                        CGEventSetFlags(up, FLAG_NON_COALESCED);
                        CGEventPost(K_CG_HID_EVENT_TAP, up);
                        CFRelease(up.cast());
                    }
                }
            }
        }

        fn type_unicode(&mut self, text: &str) {
            let mut non_ascii_utf16: Vec<u16> = Vec::new();
            for ch in text.chars() {
                if ch == '\r' || ch == '\0' {
                    continue;
                }
                if let Some((vk, needs_shift)) = ascii_char_to_macos_vk(ch) {
                    if !non_ascii_utf16.is_empty() {
                        self.post_unicode_utf16_chunks(&non_ascii_utf16);
                        non_ascii_utf16.clear();
                    }
                    self.tap_physical_vk(vk, needs_shift);
                } else {
                    let mut buf = [0u16; 2];
                    non_ascii_utf16.extend_from_slice(ch.encode_utf16(&mut buf));
                }
            }
            if !non_ascii_utf16.is_empty() {
                self.post_unicode_utf16_chunks(&non_ascii_utf16);
            }
        }

        fn special_action(&mut self, action: SpecialActionKind) {
            match action {
                SpecialActionKind::WinKey => {
                    // Cmd+Space opens Spotlight on macOS
                    let prev = self.flags;
                    self.flags |= FLAG_CMD;
                    self.post_vk(0x37, true, true);
                    self.post_vk(0x31, true, false);
                    self.post_vk(0x31, false, false);
                    self.flags = prev;
                    self.post_vk(0x37, false, true);
                }
                SpecialActionKind::AltTab => {
                    // Cmd+Tab switches apps on macOS
                    let prev = self.flags;
                    self.flags |= FLAG_CMD;
                    self.post_vk(0x37, true, true);
                    self.post_vk(0x30, true, false);
                    self.post_vk(0x30, false, false);
                    self.flags = prev;
                    self.post_vk(0x37, false, true);
                }
                SpecialActionKind::LockScreen => {
                    if let Ok(mut child) = std::process::Command::new("pmset")
                        .args(["displaysleepnow"])
                        .spawn()
                    {
                        std::thread::spawn(move || {
                            let _ = child.wait();
                        });
                    }
                }
                SpecialActionKind::TaskManager | SpecialActionKind::CtrlAltDel => {
                    // Cmd+Option+Esc opens Force Quit on macOS
                    let prev = self.flags;
                    self.flags |= FLAG_CMD | FLAG_ALT;
                    self.post_vk(0x37, true, true);
                    self.post_vk(0x3A, true, true);
                    self.post_vk(0x35, true, false);
                    self.post_vk(0x35, false, false);
                    self.flags = prev;
                    self.post_vk(0x3A, false, true);
                    self.post_vk(0x37, false, true);
                }
            }
        }

        fn release_all(&mut self) {
            let had_flags = self.flags;
            self.flags = 0;
            self.held_mods.clear();
            if had_flags & FLAG_SHIFT != 0 {
                self.post_vk(0x38, false, true);
                self.post_vk(0x3C, false, true);
            }
            if had_flags & FLAG_CTRL != 0 {
                self.post_vk(0x3B, false, true);
                self.post_vk(0x3E, false, true);
            }
            if had_flags & FLAG_ALT != 0 {
                self.post_vk(0x3A, false, true);
                self.post_vk(0x3D, false, true);
            }
            if had_flags & FLAG_CMD != 0 {
                self.post_vk(0x37, false, true);
                self.post_vk(0x36, false, true);
            }
            let pt = CGPoint {
                x: self.last_x,
                y: self.last_y,
            };
            let btns = self.pressed_buttons;
            self.pressed_buttons = 0;
            let src = self.ensure_source();
            for (mask, ev_type, cg_btn) in [
                (1u8, K_CG_EVENT_LEFT_MOUSE_UP, K_CG_MOUSE_BUTTON_LEFT),
                (2u8, K_CG_EVENT_RIGHT_MOUSE_UP, K_CG_MOUSE_BUTTON_RIGHT),
                (4u8, K_CG_EVENT_OTHER_MOUSE_UP, K_CG_MOUSE_BUTTON_CENTER),
            ] {
                if btns & mask != 0 {
                    unsafe {
                        let ev = CGEventCreateMouseEvent(src, ev_type, pt, cg_btn);
                        if !ev.is_null() {
                            CGEventPost(K_CG_HID_EVENT_TAP, ev);
                            CFRelease(ev.cast());
                        }
                    }
                }
            }
        }
    }

    pub fn run_loop(mut rx: mpsc::UnboundedReceiver<InputCommand>) {
        let mut state = MacInputState::new();
        let mut deferred: Option<InputCommand> = None;
        loop {
            let first = match deferred.take() {
                Some(cmd) => cmd,
                None => match rx.blocking_recv() {
                    Some(cmd) => cmd,
                    None => break,
                },
            };
            state.warn_if_untrusted();
            match first {
                InputCommand::MouseMove {
                    mut monitor_idx,
                    mut nx,
                    mut ny,
                } => {
                    while let Ok(next) = rx.try_recv() {
                        match next {
                            InputCommand::MouseMove {
                                monitor_idx: m2,
                                nx: x2,
                                ny: y2,
                            } => {
                                monitor_idx = m2;
                                nx = x2;
                                ny = y2;
                            }
                            other => {
                                deferred = Some(other);
                                break;
                            }
                        }
                    }
                    state.move_abs(monitor_idx, nx, ny);
                }
                InputCommand::MouseDelta { mut dx, mut dy } => {
                    while let Ok(next) = rx.try_recv() {
                        match next {
                            InputCommand::MouseDelta { dx: x2, dy: y2 } => {
                                dx = dx.saturating_add(x2);
                                dy = dy.saturating_add(y2);
                            }
                            other => {
                                deferred = Some(other);
                                break;
                            }
                        }
                    }
                    state.move_rel(dx, dy);
                }
                InputCommand::MouseButton {
                    monitor_idx,
                    button,
                    pressed,
                    nx,
                    ny,
                } => state.mouse_button(monitor_idx, button, pressed, nx, ny),
                InputCommand::MouseWheel { dx, dy } => state.scroll(dx, dy),
                InputCommand::KeyEvent {
                    code,
                    key,
                    pressed,
                    ctrl,
                    alt,
                    shift,
                    meta,
                } => state.key_event(&code, &key, pressed, ctrl, alt, shift, meta),
                InputCommand::TextInput { text } => state.type_unicode(&text),
                InputCommand::SpecialAction { action } => state.special_action(action),
                InputCommand::ReleaseAllModifiers => state.release_all(),
                InputCommand::WaitClipboardBarrier(barrier) => {
                    barrier.wait_idle(Duration::from_millis(900));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_shifted_letters_and_shortcuts_consistently() {
        assert_eq!(dom_code_to_macos_vk("KeyA"), Some(0x00));
        assert_eq!(dom_code_to_macos_vk("KeyC"), Some(0x08));
        assert_eq!(dom_code_to_macos_vk("Slash"), Some(0x2C));
        assert_eq!(dom_code_to_macos_vk("Enter"), Some(0x24));
        assert_eq!(dom_code_to_macos_vk("MetaLeft"), Some(0x37));
        assert_eq!(dom_code_to_macos_vk("ArrowUp"), Some(0x7E));

        assert_eq!(dom_code_to_windows_vk("KeyC"), Some(b'C' as u16));
        assert_eq!(dom_code_to_windows_vk("Digit5"), Some(b'5' as u16));
        assert_eq!(dom_code_to_windows_vk("Slash"), Some(0xBF));
        assert_eq!(dom_code_to_windows_vk("ShiftLeft"), Some(0xA0));
        assert_eq!(dom_code_to_windows_vk("ShiftRight"), Some(0xA1));
        assert_eq!(dom_code_to_windows_vk("ControlLeft"), Some(0xA2));
        assert_eq!(dom_code_to_windows_vk("ControlRight"), Some(0xA3));
    }

    #[test]
    fn question_mark_and_shifted_symbols_never_fall_back_to_unshifted_slash() {
        // Shift + Slash ('?') without Ctrl/Alt/Meta routes to exact Unicode '?' injection
        assert_eq!(
            prefer_unicode_char_injection("Slash", "?", false, false, false, true),
            Some('?')
        );
        // Unshifted Slash ('/') routes to exact Unicode '/' injection
        assert_eq!(
            prefer_unicode_char_injection("Slash", "/", false, false, false, true),
            Some('/')
        );
        // Other shifted punctuation symbols route to exact Unicode characters
        for (code, key, expected) in [
            ("Digit1", "!", '!'),
            ("Digit2", "@", '@'),
            ("Semicolon", ":", ':'),
            ("Quote", "\"", '"'),
            ("Comma", "<", '<'),
            ("Period", ">", '>'),
            ("", "?", '?'),
        ] {
            assert_eq!(
                prefer_unicode_char_injection(code, key, false, false, false, !code.is_empty()),
                Some(expected),
                "expected exact Unicode injection for {code} -> {key}"
            );
        }
        // Shortcuts (Ctrl+/, Ctrl+C, Cmd+C) and navigation/alphanumeric keys stay on physical VK path
        assert_eq!(
            prefer_unicode_char_injection("Slash", "/", true, false, false, true),
            None
        );
        assert_eq!(
            prefer_unicode_char_injection("KeyC", "c", true, false, false, true),
            None
        );
        assert_eq!(
            prefer_unicode_char_injection("KeyA", "A", false, false, false, true),
            None
        );
        assert_eq!(
            prefer_unicode_char_injection("Space", " ", false, false, false, true),
            None
        );
        assert_eq!(
            prefer_unicode_char_injection("ArrowLeft", "ArrowLeft", false, false, false, true),
            None
        );
    }

    #[test]
    fn held_modifiers_track_left_and_right_independently() {
        let mut mods = HeldModifiers::default();
        assert!(mods.update_from_code("ShiftLeft", true));
        assert!(mods.update_from_code("ShiftRight", true));
        assert!(mods.shift());
        // Releasing ShiftRight while ShiftLeft is still held must keep Shift active
        assert!(mods.update_from_code("ShiftRight", false));
        assert!(mods.shift());
        assert!(mods.update_from_code("ShiftLeft", false));
        assert!(!mods.shift());
        assert!(!mods.update_from_code("Slash", true));
        assert!(!mods.ctrl());
        assert!(!mods.alt());
        assert!(!mods.meta());
    }

    #[test]
    fn windows_ctrl_v_holds_synthetic_ctrl_until_v_keyup_and_heals_if_missed() {
        let mut mods = HeldModifiers::default();
        // Normal ordered Ctrl+V: Ctrl DOWN -> V DOWN -> V UP -> Ctrl UP
        assert_eq!(
            win_plan_key_event(&mut mods, "ControlLeft", "Control", true, true, false, false, false),
            WinKeyAction::Vk(vec![(0xA2, true)])
        );
        assert_eq!(
            win_plan_key_event(&mut mods, "KeyV", "v", true, true, false, false, false),
            WinKeyAction::Vk(vec![(b'V' as u16, true)])
        );
        assert_eq!(
            win_plan_key_event(&mut mods, "KeyV", "v", false, true, false, false, false),
            WinKeyAction::Vk(vec![(b'V' as u16, false)])
        );
        assert_eq!(
            win_plan_key_event(&mut mods, "ControlLeft", "Control", false, false, false, false, false),
            WinKeyAction::Vk(vec![(0xA2, false)])
        );

        // Missing Ctrl DOWN (e.g. rapid synthetic dictation paste): Ctrl MUST stay held across V DOWN
        // and release only after V UP so GetAsyncKeyState(VK_CONTROL) stays true for the target app.
        assert_eq!(
            win_plan_key_event(&mut mods, "KeyV", "v", true, true, false, false, false),
            WinKeyAction::Vk(vec![(0xA2, true), (b'V' as u16, true)])
        );
        assert_eq!(
            win_plan_key_event(&mut mods, "KeyV", "v", false, false, false, false, false),
            WinKeyAction::Vk(vec![(b'V' as u16, false), (0xA2, false)])
        );
        assert!(!mods.synth_ctrl);

        // If V UP was ever dropped, a subsequent non-ctrl key press heals synthetic Ctrl first.
        assert_eq!(
            win_plan_key_event(&mut mods, "KeyV", "v", true, true, false, false, false),
            WinKeyAction::Vk(vec![(0xA2, true), (b'V' as u16, true)])
        );
        assert_eq!(
            win_plan_key_event(&mut mods, "KeyA", "a", true, false, false, false, false),
            WinKeyAction::Vk(vec![(0xA2, false), (b'A' as u16, true)])
        );
        assert!(!mods.synth_ctrl);

        // Stuck physical ControlLeft (e.g. lost keyup across window blur) must heal before typing 'a'.
        assert_eq!(
            win_plan_key_event(&mut mods, "ControlLeft", "Control", true, true, false, false, false),
            WinKeyAction::Vk(vec![(0xA2, true)])
        );
        assert_eq!(
            win_plan_key_event(&mut mods, "KeyA", "a", true, false, false, false, false),
            WinKeyAction::Vk(vec![(0xA2, false), (b'A' as u16, true)])
        );
        assert!(!mods.lctrl);

        // Right-side modifier UP must also release synth Left Ctrl if browser reported ctrl=true before CtrlRight UP.
        assert_eq!(
            win_plan_key_event(&mut mods, "KeyV", "v", true, true, false, false, false),
            WinKeyAction::Vk(vec![(0xA2, true), (b'V' as u16, true)])
        );
        assert_eq!(
            win_plan_key_event(&mut mods, "ControlRight", "Control", false, false, false, false, false),
            WinKeyAction::Vk(vec![(0xA3, false), (0xA2, false)])
        );
        assert!(!mods.synth_ctrl);
    }

    #[test]
    fn macos_login_window_uses_pure_hid_keycodes_and_maps_all_printable_ascii() {
        // Every printable ASCII character (32..=126), plus Tab & Enter, must map to a valid
        // physical macOS HID virtual keycode so passwords work at LoginWindow & mobile keyboards.
        for b in 32u8..=126u8 {
            let ch = b as char;
            let mapped = ascii_char_to_macos_vk(ch);
            assert!(
                mapped.is_some(),
                "missing macOS physical keycode mapping for ASCII {:?}",
                ch
            );
        }
        assert_eq!(ascii_char_to_macos_vk('\n'), Some((0x24, false)));
        assert_eq!(ascii_char_to_macos_vk('\t'), Some((0x30, false)));
        assert_eq!(ascii_char_to_macos_vk('?'), Some((0x2C, true)));
        assert_eq!(ascii_char_to_macos_vk('A'), Some((0x00, true)));
        assert_eq!(ascii_char_to_macos_vk('a'), Some((0x00, false)));

        // Standard US ANSI keys & LoginWindow/Secure Input must NEVER attach Unicode overrides
        assert_eq!(
            macos_unicode_override("KeyA", "a", true, false, false, false, false, true, false),
            None
        );
        assert_eq!(
            macos_unicode_override("KeyA", "A", true, false, false, true, false, true, false),
            None
        );
        assert_eq!(
            macos_unicode_override("Slash", "?", true, false, false, true, false, true, false),
            None
        );
        // Keyup NEVER attaches a Unicode override
        assert_eq!(
            macos_unicode_override("KeyE", "é", false, false, false, false, false, true, false),
            None
        );
        // LoginWindow / Secure Event Input suppresses Unicode override even for layout-divergent keys
        assert_eq!(
            macos_unicode_override("KeyE", "é", true, false, false, false, false, true, true),
            None
        );
        // Aqua desktop session still overrides non-ASCII / layout-divergent characters on keydown
        assert_eq!(
            macos_unicode_override("KeyE", "é", true, false, false, false, false, true, false),
            Some('é')
        );
        // Shortcuts (Cmd+V, Ctrl+C) NEVER attach a Unicode override
        assert_eq!(
            macos_unicode_override("KeyV", "v", true, false, false, false, true, true, false),
            None
        );
    }
}
