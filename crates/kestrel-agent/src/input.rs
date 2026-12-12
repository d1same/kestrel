#[cfg(not(target_os = "windows"))]
use enigo::Coordinate;
use enigo::{Axis, Button, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use kestrel_proto::{MouseBtn, SpecialActionKind};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;

fn silent_enigo_settings() -> Settings {
    Settings {
        // Never let Enigo spam macOS TCC modal popups on reconnect or every mouse move;
        // permissions are requested once explicitly via `--request-permissions` during setup.
        open_prompt_to_get_permissions: false,
        ..Settings::default()
    }
}

fn try_create_enigo() -> Option<Enigo> {
    #[cfg(target_os = "macos")]
    if !crate::macos_permissions::check_permissions().accessibility {
        return None;
    }
    Enigo::new(&silent_enigo_settings()).ok()
}

#[derive(Debug)]
enum InputCommand {
    MouseMove { monitor_idx: u32, nx: f32, ny: f32 },
    MouseButton { monitor_idx: u32, button: MouseBtn, pressed: bool, nx: f32, ny: f32 },
    MouseWheel { dx: i32, dy: i32 },
    KeyEvent { code: String, key: String, pressed: bool },
    TextInput { text: String },
    SpecialAction { action: SpecialActionKind },
    ReleaseAllModifiers,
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
        let (tx, mut rx) = mpsc::unbounded_channel::<InputCommand>();
        std::thread::spawn(move || {
            crate::win_service::sync_thread_to_input_desktop();
            let mut enigo = try_create_enigo();
            let mut last_init_retry = Instant::now();
            let mut last_desk_sync = Instant::now();
            let mut deferred: Option<InputCommand> = None;
            loop {
                let first = match deferred.take() {
                    Some(cmd) => cmd,
                    None => match rx.blocking_recv() {
                        Some(cmd) => cmd,
                        None => break,
                    },
                };
                // Keep input thread attached to whichever Windows desktop is active (Login Screen / UAC / Default)
                if last_desk_sync.elapsed() >= Duration::from_millis(250)
                    || !matches!(first, InputCommand::MouseMove { .. })
                {
                    crate::win_service::sync_thread_to_input_desktop();
                    last_desk_sync = Instant::now();
                }
                if enigo.is_none() && last_init_retry.elapsed() >= Duration::from_secs(5) {
                    last_init_retry = Instant::now();
                    enigo = try_create_enigo();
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
                    InputCommand::MouseButton { monitor_idx, button, pressed, nx, ny } => {
                        move_abs(e, monitor_idx, nx, ny);
                        let btn = match button {
                            MouseBtn::Left => Button::Left,
                            MouseBtn::Right => Button::Right,
                            MouseBtn::Middle => Button::Middle,
                        };
                        let dir = if pressed { Direction::Press } else { Direction::Release };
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
                    InputCommand::KeyEvent { code, key, pressed } => {
                        let dir = if pressed { Direction::Press } else { Direction::Release };
                        if let Some(mapped) = map_dom_key(&code, &key) {
                            let _ = e.key(mapped, dir);
                        } else if pressed && key.chars().count() == 1 {
                            let _ = e.text(&key);
                        }
                    }
                    InputCommand::TextInput { text } => {
                        let _ = e.text(&text);
                    }
                    InputCommand::SpecialAction { action } => {
                        run_special_action(e, action);
                    }
                    InputCommand::ReleaseAllModifiers => {
                        for k in [Key::Control, Key::Shift, Key::Alt, Key::Meta] {
                            let _ = e.key(k, Direction::Release);
                        }
                        for b in [Button::Left, Button::Right, Button::Middle] {
                            let _ = e.button(b, Direction::Release);
                        }
                    }
                }
            }
        });
        Self { tx }
    }

    pub fn mouse_move(&self, monitor_idx: u32, nx: f32, ny: f32) {
        let _ = self.tx.send(InputCommand::MouseMove { monitor_idx, nx, ny });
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

    pub fn key_event(&self, code: &str, key: &str, pressed: bool) {
        let _ = self.tx.send(InputCommand::KeyEvent {
            code: code.to_string(),
            key: key.to_string(),
            pressed,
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
            #[cfg(target_os = "macos")]
            {
                let _ = std::process::Command::new("pmset")
                    .args(["displaysleepnow"])
                    .spawn();
            }
            #[cfg(target_os = "linux")]
            {
                let _ = std::process::Command::new("loginctl")
                    .args(["lock-session"])
                    .spawn();
            }
        }
        SpecialActionKind::TaskManager | SpecialActionKind::CtrlAltDel => {
            let _ = enigo.key(Key::Control, Direction::Press);
            let _ = enigo.key(Key::Shift, Direction::Press);
            let _ = enigo.key(Key::Escape, Direction::Click);
            let _ = enigo.key(Key::Shift, Direction::Release);
            let _ = enigo.key(Key::Control, Direction::Release);
        }
    }
}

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
        "ControlLeft" | "ControlRight" => Some(Key::Control),
        "ShiftLeft" | "ShiftRight" => Some(Key::Shift),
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
            #[cfg(target_os = "windows")]
            if let Some(vk) = dom_code_to_windows_vk(code) {
                return Some(Key::Other(vk));
            }
            if key.chars().count() == 1 {
                key.chars().next().map(Key::Unicode)
            } else {
                None
            }
        }
    }
}

/// Map physical DOM `KeyboardEvent.code` to Win32 Virtual-Key codes (`VK_*`) so that
/// `Shift+C`, `Ctrl+C`, `Ctrl+V`, `Alt+...`, punctuation, and numpad keys work natively
/// in every Windows app instead of getting eaten by `KEYEVENTF_UNICODE` while Shift/Ctrl is held.
#[cfg(target_os = "windows")]
fn dom_code_to_windows_vk(code: &str) -> Option<u32> {
    if let Some(rest) = code.strip_prefix("Key") {
        if rest.len() == 1 {
            let b = rest.as_bytes()[0];
            if b.is_ascii_uppercase() {
                return Some(b as u32); // VK_A (0x41) .. VK_Z (0x5A)
            }
        }
    }
    if let Some(rest) = code.strip_prefix("Digit") {
        if rest.len() == 1 {
            let b = rest.as_bytes()[0];
            if b.is_ascii_digit() {
                return Some(b as u32); // VK_0 (0x30) .. VK_9 (0x39)
            }
        }
    }
    if let Some(rest) = code.strip_prefix("Numpad") {
        if rest.len() == 1 {
            let b = rest.as_bytes()[0];
            if b.is_ascii_digit() {
                return Some(0x60 + (b - b'0') as u32); // VK_NUMPAD0..9
            }
        }
    }
    match code {
        "Insert" => Some(0x2D),
        "PrintScreen" => Some(0x2C),
        "NumLock" => Some(0x90),
        "ScrollLock" => Some(0x91),
        "Semicolon" => Some(0xBA),     // VK_OEM_1 (;:)
        "Equal" => Some(0xBB),         // VK_OEM_PLUS (=+)
        "Comma" => Some(0xBC),         // VK_OEM_COMMA (,<)
        "Minus" => Some(0xBD),         // VK_OEM_MINUS (-_)
        "Period" => Some(0xBE),        // VK_OEM_PERIOD (.>)
        "Slash" => Some(0xBF),         // VK_OEM_2 (/?)
        "Backquote" => Some(0xC0),     // VK_OEM_3 (`~)
        "BracketLeft" => Some(0xDB),   // VK_OEM_4 ([{)
        "Backslash" => Some(0xDC),     // VK_OEM_5 (\|)
        "BracketRight" => Some(0xDD),  // VK_OEM_6 (]})
        "Quote" => Some(0xDE),         // VK_OEM_7 ('")
        "NumpadMultiply" => Some(0x6A),
        "NumpadAdd" => Some(0x6B),
        "NumpadSubtract" => Some(0x6D),
        "NumpadDecimal" => Some(0x6E),
        "NumpadDivide" => Some(0x6F),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_shifted_letters_and_shortcuts_consistently() {
        let upper_c = map_dom_key("KeyC", "C");
        let lower_c = map_dom_key("KeyC", "c");
        assert!(upper_c.is_some());
        #[cfg(target_os = "windows")]
        {
            assert_eq!(upper_c, Some(Key::Other(b'C' as u32)));
            assert_eq!(lower_c, Some(Key::Other(b'C' as u32)));
            assert_eq!(map_dom_key("Digit5", "%"), Some(Key::Other(b'5' as u32)));
            assert_eq!(map_dom_key("Slash", "?"), Some(Key::Other(0xBF)));
        }
        #[cfg(not(target_os = "windows"))]
        {
            assert_eq!(upper_c, Some(Key::Unicode('C')));
            assert_eq!(lower_c, Some(Key::Unicode('c')));
        }
    }
}
