#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use clap::Parser;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use tao::{
    dpi::LogicalSize,
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Fullscreen, Icon, WindowBuilder},
};
use wry::WebViewBuilder;

#[derive(Parser, Debug)]
#[command(
    name = "kestrel-desktop",
    about = "Ultra-lightweight native Windows/macOS/Linux controller for Kestrel Remote Desktop"
)]
struct Cli {
    /// Kestrel server URL (e.g. https://remote.example.com or Tailscale VPN URL)
    #[arg(long, env = "KESTREL_SERVER_URL")]
    server: Option<String>,

    /// Reset saved server URL and open the server chooser
    #[arg(long)]
    reset: bool,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct DesktopConfig {
    server_url: Option<String>,
}

enum UserEvent {
    Navigate(String),
    ToggleFullscreen,
    ShowLauncher,
}

fn config_path() -> PathBuf {
    let base = ProjectDirs::from("io", "kestrel", "kestrel-desktop")
        .map(|d| d.config_dir().to_path_buf())
        .unwrap_or_else(|| PathBuf::from("."));
    let _ = std::fs::create_dir_all(&base);
    base.join("desktop.json")
}

fn load_config() -> DesktopConfig {
    std::fs::read_to_string(config_path())
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

fn save_server_url(url: &str) {
    let cfg = DesktopConfig {
        server_url: Some(url.to_string()),
    };
    if let Ok(json) = serde_json::to_string_pretty(&cfg) {
        let _ = std::fs::write(config_path(), json);
    }
}

fn normalize_url(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed
            .bytes()
            .any(|b| b.is_ascii_control() || b.is_ascii_whitespace())
    {
        return None;
    }
    if trimmed.starts_with("https://") || trimmed.starts_with("http://") {
        Some(trimmed.to_string())
    } else if trimmed.contains("://") {
        // Reject non-HTTP(S) schemes such as javascript:, file:, data:
        None
    } else {
        Some(format!("https://{}", trimmed))
    }
}

fn origin_key(url: &str) -> Option<String> {
    let rest = url
        .strip_prefix("https://")
        .map(|r| ("https", r))
        .or_else(|| url.strip_prefix("http://").map(|r| ("http", r)))?;
    let host_port = rest.1.split(['/', '?', '#']).next()?;
    if host_port.is_empty() {
        return None;
    }
    Some(format!("{}://{}", rest.0, host_port.to_ascii_lowercase()))
}

const LAUNCHER_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>Kestrel Console</title>
<style>
  * { box-sizing: border-box; font-family: Inter, -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; }
  body { margin: 0; background: #09090b; color: #fafafa; min-height: 100vh; display: flex; align-items: center; justify-content: center; padding: 24px; }
  .card { width: 100%; max-width: 420px; background: #111114; border: 1px solid #27272a; border-radius: 12px; padding: 24px; }
  h1 { margin: 0 0 4px; font-size: 18px; font-weight: 600; letter-spacing: -0.01em; }
  p { margin: 0 0 20px; font-size: 12px; color: #a1a1aa; line-height: 1.5; }
  label { display: block; font-size: 12px; font-weight: 500; color: #a1a1aa; margin-bottom: 6px; }
  input { width: 100%; padding: 10px 12px; background: #09090b; color: #fafafa; border: 1px solid #27272a; border-radius: 8px; font-size: 13px; font-family: ui-monospace, monospace; outline: none; }
  input:focus { border-color: #71717a; }
  button { width: 100%; margin-top: 14px; padding: 10px; background: #fafafa; color: #09090b; border: none; border-radius: 8px; font-size: 13px; font-weight: 600; cursor: pointer; }
  button:hover { background: #e4e4e7; }
  .hint { margin-top: 16px; padding: 12px; background: #18181b; border: 1px solid #27272a; border-radius: 8px; font-size: 11px; color: #a1a1aa; line-height: 1.5; }
  .hint strong { color: #fafafa; }
  .keys { margin-top: 10px; font-size: 11px; color: #71717a; display: flex; justify-content: space-between; }
</style>
</head>
<body>
  <div class="card">
    <h1>Kestrel Console</h1>
    <p>Native desktop app to pick and control your remote computers — connects over Pangolin, Tailscale/WireGuard VPN, or LAN.</p>
    <form id="f">
      <label for="u">Kestrel Server URL</label>
      <input id="u" type="text" placeholder="https://remote.example.com or http://192.0.2.10:8443" autofocus required />
      <button type="submit">Connect to Server</button>
    </form>
    <div class="hint">
      <strong>Photo &amp; Video Editing Ready:</strong> Native WebView2 hardware WebCodecs decoding without browser tabs stealing Ctrl+W / Ctrl+N / Alt+Tab shortcuts.
    </div>
    <div class="keys">
      <span>F11: Fullscreen</span>
      <span>Ctrl+Shift+L: Switch Server</span>
    </div>
  </div>
  <script>
    document.getElementById('f').addEventListener('submit', (e) => {
      e.preventDefault();
      const val = document.getElementById('u').value.trim();
      if (val) window.ipc.postMessage('connect:' + val);
    });
  </script>
</body>
</html>"#;

/// Init script injected into loaded Kestrel web app so desktop hotkeys work natively
/// without browser tab interception (`F11` fullscreen, `Ctrl+Shift+L` server switcher).
const DESKTOP_INIT_SCRIPT: &str = r#"
  window.__KESTREL_DESKTOP__ = true;
  window.addEventListener('keydown', (e) => {
    if (e.key === 'F11') {
      e.preventDefault();
      window.ipc && window.ipc.postMessage('toggle_fullscreen');
    } else if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === 'l') {
      e.preventDefault();
      window.ipc && window.ipc.postMessage('show_launcher');
    }
  }, true);
"#;

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let initial_url = if cli.reset {
        None
    } else if let Some(ref s) = cli.server {
        let norm = normalize_url(s);
        if let Some(ref u) = norm {
            save_server_url(u);
        }
        norm
    } else {
        load_config().server_url
    };

    let event_loop = EventLoopBuilder::<UserEvent>::with_user_event().build();
    let proxy = event_loop.create_proxy();

    let window_icon = Icon::from_rgba(
        include_bytes!("../../../assets/kestrel-icon-64.rgba").to_vec(),
        64,
        64,
    )
    .ok();

    let window = WindowBuilder::new()
        .with_title("Kestrel Console")
        .with_window_icon(window_icon)
        .with_inner_size(LogicalSize::new(1360.0, 860.0))
        .with_min_inner_size(LogicalSize::new(900.0, 600.0))
        .build(&event_loop)?;

    let launcher_active = Arc::new(AtomicBool::new(initial_url.is_none()));
    let allowed_origin = Arc::new(Mutex::new(
        initial_url.as_deref().and_then(origin_key),
    ));

    let ipc_proxy = proxy.clone();
    let ipc_launcher_active = Arc::clone(&launcher_active);
    let ipc_allowed_origin = Arc::clone(&allowed_origin);
    let nav_launcher_active = Arc::clone(&launcher_active);
    let nav_allowed_origin = Arc::clone(&allowed_origin);

    let mut builder = WebViewBuilder::new()
        .with_initialization_script(DESKTOP_INIT_SCRIPT)
        .with_navigation_handler(move |target_url| {
            // Allow launcher internal pages
            if nav_launcher_active.load(Ordering::SeqCst)
                && (target_url == "about:blank" || target_url.starts_with("data:"))
            {
                return true;
            }
            // Pin all remote navigation strictly to the user's configured server origin
            let allowed = nav_allowed_origin.lock().unwrap().clone();
            match (allowed, origin_key(&target_url)) {
                (Some(a), Some(b)) => a == b,
                _ => false,
            }
        })
        .with_ipc_handler(move |req| {
            let body = req.body();
            if let Some(raw_url) = body.strip_prefix("connect:") {
                // Only accept `connect:` from the trusted built-in launcher page!
                if !ipc_launcher_active.load(Ordering::SeqCst) {
                    return;
                }
                if let Some(url) = normalize_url(raw_url) {
                    *ipc_allowed_origin.lock().unwrap() = origin_key(&url);
                    ipc_launcher_active.store(false, Ordering::SeqCst);
                    save_server_url(&url);
                    let _ = ipc_proxy.send_event(UserEvent::Navigate(url));
                }
            } else if body == "toggle_fullscreen" {
                let _ = ipc_proxy.send_event(UserEvent::ToggleFullscreen);
            } else if body == "show_launcher" {
                ipc_launcher_active.store(true, Ordering::SeqCst);
                let _ = ipc_proxy.send_event(UserEvent::ShowLauncher);
            }
        });

    if let Some(ref url) = initial_url {
        builder = builder.with_url(url);
    } else {
        builder = builder.with_html(LAUNCHER_HTML);
    }

    let webview = builder.build(&window)?;
    let mut is_fullscreen = false;

    event_loop.run(move |event, _, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                event: WindowEvent::CloseRequested,
                ..
            } => *control_flow = ControlFlow::Exit,
            Event::UserEvent(UserEvent::Navigate(url)) => {
                let _ = webview.load_url(&url);
            }
            Event::UserEvent(UserEvent::ToggleFullscreen) => {
                is_fullscreen = !is_fullscreen;
                window.set_fullscreen(if is_fullscreen {
                    Some(Fullscreen::Borderless(None))
                } else {
                    None
                });
            }
            Event::UserEvent(UserEvent::ShowLauncher) => {
                let _ = webview.load_html(LAUNCHER_HTML);
            }
            _ => {}
        }
    });
}
