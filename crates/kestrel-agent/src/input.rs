use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use kestrel_proto::{MouseBtn, SpecialActionKind};
use tokio::sync::mpsc;
use xcap::Monitor;

#[derive(Debug)]
enum InputCommand {
    MouseMove { monitor_idx: u32, nx: f32, ny: f32 },
    MouseButton { monitor_idx: u32, button: MouseBtn, pressed: bool, nx: f32, ny: f32 },
    MouseWheel { dx: i32, dy: i32 },
    KeyEvent { code: String, key: String, pressed: bool },
    TextInput { text: String },
    SpecialAction { action: SpecialActionKind },
}

/// Thread-safe, `Send + Sync` input controller handle backed by a dedicated OS thread.
/// Keeping `Enigo` on one dedicated thread avoids `!Send` (`CGEventSource` on macOS) and never blocks Tokio.
#[derive(Clone)]
pub struct InputController {
    tx: mpsc::UnboundedSender<InputCommand>,
}

impl InputController {
    pub fn new() -> Self {
        let (tx, mut rx) = mpsc::unbounded_channel::<InputCommand>();
        std::thread::spawn(move || {
            let mut enigo = Enigo::new(&Settings::default()).ok();
            while let Some(cmd) = rx.blocking_recv() {
                let Some(ref mut e) = enigo else { continue };
                match cmd {
                    InputCommand::MouseMove { monitor_idx, nx, ny } => {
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
}

fn monitor_bounds(monitor_idx: u32) -> (i32, i32, u32, u32) {
    if let Ok(monitors) = Monitor::all() {
        if let Some(m) = monitors.get(monitor_idx as usize).or_else(|| monitors.first()) {
            return (
                m.x().unwrap_or(0),
                m.y().unwrap_or(0),
                m.width().unwrap_or(1920),
                m.height().unwrap_or(1080),
            );
        }
    }
    (0, 0, 1920, 1080)
}

fn move_abs(enigo: &mut Enigo, monitor_idx: u32, nx: f32, ny: f32) {
    let (mx, my, mw, mh) = monitor_bounds(monitor_idx);
    let x = mx + ((nx.clamp(0.0, 1.0) * mw as f32).round() as i32);
    let y = my + ((ny.clamp(0.0, 1.0) * mh as f32).round() as i32);
    let _ = enigo.move_mouse(x, y, Coordinate::Abs);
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
                let _ = std::process::Command::new("rundll32.exe")
                    .args(["user32.dll,LockWorkStation"])
                    .spawn();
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
            if key.chars().count() == 1 {
                key.chars().next().map(Key::Unicode)
            } else {
                None
            }
        }
    }
}
