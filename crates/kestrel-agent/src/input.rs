use enigo::{Axis, Button, Coordinate, Direction, Enigo, Key, Keyboard, Mouse, Settings};
use kestrel_proto::{MouseBtn, SpecialActionKind};
use xcap::Monitor;

pub struct InputController {
    enigo: Option<Enigo>,
}

impl InputController {
    pub fn new() -> Self {
        let enigo = Enigo::new(&Settings::default()).ok();
        Self { enigo }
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

    pub fn mouse_move(&mut self, monitor_idx: u32, nx: f32, ny: f32) {
        let Some(ref mut enigo) = self.enigo else {
            return;
        };
        let (mx, my, mw, mh) = Self::monitor_bounds(monitor_idx);
        let x = mx + ((nx.clamp(0.0, 1.0) * mw as f32).round() as i32);
        let y = my + ((ny.clamp(0.0, 1.0) * mh as f32).round() as i32);
        let _ = enigo.move_mouse(x, y, Coordinate::Abs);
    }

    pub fn mouse_button(
        &mut self,
        monitor_idx: u32,
        button: MouseBtn,
        pressed: bool,
        nx: f32,
        ny: f32,
    ) {
        self.mouse_move(monitor_idx, nx, ny);
        let Some(ref mut enigo) = self.enigo else {
            return;
        };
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
        let _ = enigo.button(btn, dir);
    }

    pub fn mouse_wheel(&mut self, dx: i32, dy: i32) {
        let Some(ref mut enigo) = self.enigo else {
            return;
        };
        if dy != 0 {
            let _ = enigo.scroll(dy.clamp(-10, 10), Axis::Vertical);
        }
        if dx != 0 {
            let _ = enigo.scroll(dx.clamp(-10, 10), Axis::Horizontal);
        }
    }

    pub fn key_event(&mut self, code: &str, key: &str, pressed: bool) {
        let Some(ref mut enigo) = self.enigo else {
            return;
        };
        let dir = if pressed {
            Direction::Press
        } else {
            Direction::Release
        };
        if let Some(mapped) = map_dom_key(code, key) {
            let _ = enigo.key(mapped, dir);
        } else if pressed && key.chars().count() == 1 {
            let _ = enigo.text(key);
        }
    }

    pub fn text_input(&mut self, text: &str) {
        if let Some(ref mut enigo) = self.enigo {
            let _ = enigo.text(text);
        }
    }

    pub fn special_action(&mut self, action: SpecialActionKind) {
        let Some(ref mut enigo) = self.enigo else {
            return;
        };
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
            SpecialActionKind::TaskManager => {
                let _ = enigo.key(Key::Control, Direction::Press);
                let _ = enigo.key(Key::Shift, Direction::Press);
                let _ = enigo.key(Key::Escape, Direction::Click);
                let _ = enigo.key(Key::Shift, Direction::Release);
                let _ = enigo.key(Key::Control, Direction::Release);
            }
            SpecialActionKind::CtrlAltDel => {
                // Standard user-space apps cannot inject SAS on Windows without SYSTEM service;
                // fallback opens Task Manager / Security screen where possible.
                let _ = enigo.key(Key::Control, Direction::Press);
                let _ = enigo.key(Key::Shift, Direction::Press);
                let _ = enigo.key(Key::Escape, Direction::Click);
                let _ = enigo.key(Key::Shift, Direction::Release);
                let _ = enigo.key(Key::Control, Direction::Release);
            }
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
