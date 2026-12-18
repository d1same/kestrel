#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod clipboard;
mod updater;

use clap::Parser;
use directories::ProjectDirs;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicBool, Ordering},
    Arc, Mutex,
};
use std::time::{Duration, Instant};
use tao::{
    dpi::{LogicalSize, PhysicalPosition, PhysicalSize},
    event::{Event, WindowEvent},
    event_loop::{ControlFlow, EventLoopBuilder},
    window::{Fullscreen, Icon, Window, WindowBuilder, WindowId},
};
use wry::{WebContext, WebView, WebViewBuilder};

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
    ToggleFullscreen(Option<WindowId>),
    MinimizeWindow(Option<WindowId>),
    PollExitFullscreen(WindowId),
    ConfirmMinimized(WindowId),
    ShowLauncher,
    SpreadMonitors {
        origin: String,
        device_id: String,
        count: usize,
    },
    PopoutMonitor {
        url: String,
        monitor_idx: usize,
    },
    UpdateReady,
    UpdateNeedsInstaller,
    RestartApp,
    NativeClipboard(Option<WindowId>, String),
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

fn webview_data_dir() -> PathBuf {
    let base = ProjectDirs::from("io", "kestrel", "kestrel-desktop")
        .map(|d| d.data_local_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("kestrel-desktop"));
    let dir = base.join("webview2");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn origin_parts(url: &str) -> Option<(String, String, u16)> {
    // Use WHATWG-compliant URL parser and reject backslashes/userinfo in the authority so
    // backslash authority differentials (`https://evil.org\@rm.example.com` or `\@`) are always blocked.
    let trimmed = url.trim();
    if let Some((_, rest)) = trimmed.split_once("://") {
        let raw_auth = rest.split(['/', '?', '#']).next().unwrap_or("");
        if raw_auth.contains('\\') || raw_auth.contains('@') {
            return None;
        }
    }
    let parsed = reqwest::Url::parse(trimmed).ok()?;
    let scheme = parsed.scheme();
    if scheme != "https" && scheme != "http" {
        return None;
    }
    if !parsed.username().is_empty() || parsed.password().is_some() {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host.is_empty() {
        return None;
    }
    let port = parsed.port_or_known_default()?;
    Some((scheme.to_string(), host, port))
}

fn origin_key(url: &str) -> Option<String> {
    let (scheme, host, port) = origin_parts(url)?;
    let default_port = if scheme == "https" { 443 } else { 80 };
    if port == default_port {
        Some(format!("{}://{}", scheme, host))
    } else {
        Some(format!("{}://{}:{}", scheme, host, port))
    }
}

fn is_ipc_from_pinned_origin(req_uri: &str, allowed_origin: Option<&str>) -> bool {
    match (origin_key(req_uri), allowed_origin.and_then(origin_key)) {
        (Some(caller), Some(pinned)) => caller == pinned,
        _ => false,
    }
}

fn is_ipc_from_launcher(req_uri: &str, launcher_active: bool) -> bool {
    if !launcher_active {
        return false;
    }
    // The built-in launcher is loaded via `with_html`/`load_html`, which each WebView engine reports
    // differently (about:blank, data:, wry custom scheme, or http://localhost). Accept any local or
    // non-network document, but NEVER a real remote http(s) origin.
    match origin_parts(req_uri) {
        None => true,
        Some((_, host, _)) => host == "localhost" || host.ends_with(".localhost"),
    }
}

/// Common multi-label public suffixes where matching only the final 2 labels would permit
/// cross-tenant sibling navigation (e.g. `myhome.co.uk` matching `evil.co.uk`, or `a.ts.net` matching `b.ts.net`).
const MULTI_LABEL_PUBLIC_SUFFIXES: &[(&str, &str)] = &[
    ("co", "uk"),
    ("org", "uk"),
    ("ac", "uk"),
    ("gov", "uk"),
    ("com", "au"),
    ("net", "au"),
    ("org", "au"),
    ("co", "nz"),
    ("co", "jp"),
    ("ne", "jp"),
    ("or", "jp"),
    ("com", "br"),
    ("com", "mx"),
    ("com", "sg"),
    ("com", "hk"),
    ("com", "tw"),
    ("co", "kr"),
    ("co", "in"),
    ("co", "za"),
    ("com", "tr"),
    ("ts", "net"),
    ("tailscale", "net"),
    ("trycloudflare", "com"),
    ("cfargotunnel", "com"),
    ("duckdns", "org"),
    ("github", "io"),
    ("gitlab", "io"),
    ("pages", "dev"),
    ("workers", "dev"),
    ("vercel", "app"),
    ("netlify", "app"),
    ("fly", "dev"),
    ("ondigitalocean", "app"),
    ("railway", "app"),
    ("onrender", "com"),
    ("herokuapp", "com"),
    ("azurewebsites", "net"),
    ("azurecontainerapps", "io"),
    ("cloudfront", "net"),
    ("amazonaws", "com"),
    ("appspot", "com"),
    ("firebaseapp", "com"),
    ("web", "app"),
    ("run", "app"),
    ("koyeb", "app"),
    ("zeabur", "app"),
    ("ngrok-free", "app"),
    ("ngrok", "io"),
    ("replit", "dev"),
    ("repl", "co"),
    ("glitch", "me"),
    ("hf", "space"),
    ("pythonanywhere", "com"),
    ("nip", "io"),
    ("sslip", "io"),
    ("ddns", "net"),
    ("no-ip", "org"),
    ("dynu", "net"),
    ("synology", "me"),
    ("myfritz", "net"),
];

/// 3-label shared hosting/cloud public suffixes where even 3 labels are shared across tenants
/// (e.g. `tenant-a.up.railway.app` vs `tenant-b.up.railway.app`).
const THREE_LABEL_PUBLIC_SUFFIXES: &[(&str, &str, &str)] = &[
    ("up", "railway", "app"),
    ("s3", "amazonaws", "com"),
    ("compute", "amazonaws", "com"),
    ("elb", "amazonaws", "com"),
    ("execute-api", "amazonaws", "com"),
    ("a", "run", "app"),
    ("storage", "googleapis", "com"),
];

/// Checks if two DNS hostnames share the same registrable parent domain (e.g. `rm.example.com`
/// and `auth.example.com` for Pangolin/SSO redirects). Returns false for raw IPs, single-label hosts,
/// or unrelated tenants on shared 2-label/3-label public suffixes.
fn same_parent_domain(a: &str, b: &str) -> bool {
    if a == b {
        return true;
    }
    let a = a.trim_end_matches('.');
    let b = b.trim_end_matches('.');
    if a == b {
        return true;
    }
    if a.parse::<std::net::IpAddr>().is_ok() || b.parse::<std::net::IpAddr>().is_ok() {
        return false;
    }
    let a_parts: Vec<&str> = a.split('.').collect();
    let b_parts: Vec<&str> = b.split('.').collect();
    if a_parts.len() < 2 || b_parts.len() < 2 {
        return false;
    }
    if a_parts.len() >= 3 && b_parts.len() >= 3 {
        let tail3_a = (
            a_parts[a_parts.len() - 3],
            a_parts[a_parts.len() - 2],
            a_parts[a_parts.len() - 1],
        );
        let tail3_b = (
            b_parts[b_parts.len() - 3],
            b_parts[b_parts.len() - 2],
            b_parts[b_parts.len() - 1],
        );
        if THREE_LABEL_PUBLIC_SUFFIXES.contains(&tail3_a)
            || THREE_LABEL_PUBLIC_SUFFIXES.contains(&tail3_b)
        {
            if tail3_a != tail3_b || a_parts.len() < 4 || b_parts.len() < 4 {
                return false;
            }
            return a_parts[a_parts.len() - 4] == b_parts[b_parts.len() - 4];
        }
    }
    let tail_a = (a_parts[a_parts.len() - 2], a_parts[a_parts.len() - 1]);
    let tail_b = (b_parts[b_parts.len() - 2], b_parts[b_parts.len() - 1]);
    if tail_a != tail_b {
        return false;
    }
    if MULTI_LABEL_PUBLIC_SUFFIXES.contains(&tail_a) {
        if a_parts.len() < 3 || b_parts.len() < 3 {
            return false;
        }
        return a_parts[a_parts.len() - 3] == b_parts[b_parts.len() - 3];
    }
    true
}

fn is_safe_device_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn is_navigation_allowed(target_url: &str, launcher_active: bool, allowed_origin: Option<&str>) -> bool {
    // Allow built-in launcher HTML (about:blank or data:text/html on WebView2/WKWebView/WebKitGTK)
    if launcher_active
        && (target_url == "about:blank"
            || target_url.is_empty()
            || target_url.starts_with("data:text/html"))
    {
        return true;
    }
    // Allow same-origin blob: URLs for in-app screenshot/file downloads
    if let Some(inner) = target_url.strip_prefix("blob:") {
        return match (allowed_origin.and_then(origin_key), origin_key(inner)) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
    }
    let Some((t_scheme, t_host, t_port)) = origin_parts(target_url) else {
        return false;
    };
    let Some((a_scheme, a_host, a_port)) = allowed_origin.and_then(origin_parts) else {
        return false;
    };
    // Exact normalized origin match (handles default :443 / :80 stripping)
    if t_scheme == a_scheme && t_host == a_host && t_port == a_port {
        return true;
    }
    // Allow automatic HTTP -> HTTPS upgrade on the same host (e.g. reverse proxy / Pangolin redirect)
    if a_scheme == "http" && t_scheme == "https" && t_host == a_host {
        return true;
    }
    // Allow HTTPS redirects within the same parent domain (e.g. Pangolin / SSO portal on sibling subdomain)
    if t_scheme == "https" && same_parent_domain(&a_host, &t_host) {
        return true;
    }
    false
}

const LAUNCHER_HTML: &str = r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8" />
<meta name="viewport" content="width=device-width,initial-scale=1" />
<title>Kestrel Console</title>
<style>
  * { box-sizing: border-box; font-family: "IBM Plex Sans", -apple-system, BlinkMacSystemFont, "Segoe UI", sans-serif; }
  body { margin: 0; background: #0d0f13; background-image: radial-gradient(640px circle at 50% -10%, rgba(232,93,42,0.12), transparent 60%); color: #eef1f6; min-height: 100vh; display: flex; align-items: center; justify-content: center; padding: 24px; }
  .card { width: 100%; max-width: 400px; background: #151921; border: 1px solid rgba(255,255,255,0.14); border-radius: 12px; padding: 24px; box-shadow: 0 24px 64px rgba(0,0,0,0.65), inset 0 1px 0 rgba(255,255,255,0.06); }
  h1 { margin: 0 0 4px; font-size: 16px; font-weight: 600; letter-spacing: -0.01em; }
  p { margin: 0 0 20px; font-size: 12px; color: #8f98a8; line-height: 1.5; }
  label { display: block; font-size: 12px; font-weight: 500; color: #8f98a8; margin-bottom: 6px; }
  input { width: 100%; padding: 9px 12px; background: #0d0f13; color: #eef1f6; border: 1px solid rgba(255,255,255,0.09); border-radius: 6px; font-size: 13px; font-family: "JetBrains Mono", ui-monospace, monospace; outline: none; transition: border-color 140ms ease, box-shadow 140ms ease; }
  input:focus { border-color: #e85d2a; box-shadow: 0 0 0 2px rgba(232,93,42,0.14); }
  button { width: 100%; margin-top: 14px; padding: 10px; background: #e85d2a; color: #ffffff; border: 1px solid rgba(255,255,255,0.08); border-radius: 6px; font-size: 13px; font-weight: 500; cursor: pointer; box-shadow: inset 0 1px 0 rgba(255,255,255,0.16); transition: background-color 140ms ease; }
  button:hover { background: #f26d3c; }
  .keys { margin-top: 14px; padding-top: 12px; border-top: 1px solid rgba(255,255,255,0.06); font-size: 11px; color: #626b7d; display: flex; justify-content: space-between; }
</style>
</head>
<body>
  <div class="card">
    <h1>Kestrel Console</h1>
    <p>Enter your Kestrel server address to connect.</p>
    <form id="f">
      <label for="u">Server URL</label>
      <input id="u" type="text" placeholder="https://remote.example.com" autofocus required />
      <button type="submit">Connect</button>
    </form>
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
  window.__KESTREL_NATIVE_CLIPBOARD__ = true;
  window.__KESTREL_CLIPBOARD_PROTO__ = 2;
  window.__KESTREL_FULLSCREEN__ = false;
  window.addEventListener('keydown', (e) => {
    if (e.key === 'F11') {
      e.preventDefault();
      e.stopImmediatePropagation();
      window.ipc && window.ipc.postMessage('toggle_fullscreen');
    } else if (e.ctrlKey && e.altKey && e.key.toLowerCase() === 'm') {
      e.preventDefault();
      e.stopImmediatePropagation();
      window.ipc && window.ipc.postMessage('minimize_window');
    } else if (e.ctrlKey && e.shiftKey && e.key.toLowerCase() === 'l') {
      e.preventDefault();
      e.stopImmediatePropagation();
      window.ipc && window.ipc.postMessage('show_launcher');
    }
  }, true);
"#;

fn push_unique_trimmed(list: &mut Vec<String>, raw: &str, lowercase: bool) {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return;
    }
    let val = if lowercase {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_string()
    };
    if !list.contains(&val) {
        list.push(val);
    }
}

/// Discovers the local machine's enrolled Kestrel Host Agent device ID(s) and hostnames
/// so the console can block accidental self-connections (infinite mirror loops & self-lockout).
fn detect_local_host_identity() -> (Vec<String>, Vec<String>) {
    let mut device_ids: Vec<String> = Vec::new();
    let mut hostnames: Vec<String> = Vec::new();

    let mut candidate_dirs: Vec<PathBuf> = Vec::new();
    if let Some(pd) = ProjectDirs::from("io", "kestrel", "kestrel-agent") {
        candidate_dirs.push(pd.config_dir().to_path_buf());
    }
    #[cfg(target_os = "windows")]
    {
        if let Ok(prog_data) = std::env::var("PROGRAMDATA") {
            candidate_dirs.push(PathBuf::from(prog_data).join("Kestrel"));
        } else {
            candidate_dirs.push(PathBuf::from(r"C:\ProgramData\Kestrel"));
        }
    }
    #[cfg(target_os = "macos")]
    {
        candidate_dirs.push(PathBuf::from("/Library/Application Support/Kestrel"));
        if let Ok(home) = std::env::var("HOME") {
            candidate_dirs.push(
                PathBuf::from(&home).join("Library/Application Support/Kestrel"),
            );
            candidate_dirs.push(
                PathBuf::from(&home).join("Library/Application Support/io.kestrel.kestrel-agent"),
            );
        }
    }
    #[cfg(target_os = "linux")]
    {
        candidate_dirs.push(PathBuf::from("/etc/kestrel"));
        candidate_dirs.push(PathBuf::from("/var/lib/kestrel"));
        if let Ok(home) = std::env::var("HOME") {
            candidate_dirs.push(PathBuf::from(&home).join(".config/kestrel-agent"));
        }
    }

    for dir in candidate_dirs {
        if let Ok(txt) = std::fs::read_to_string(dir.join("device-id.txt")) {
            let trimmed = txt.trim();
            if is_safe_device_id(trimmed) {
                push_unique_trimmed(&mut device_ids, trimmed, false);
            }
        }
        for name in ["agent-identity.json", "identity.json"] {
            if let Ok(raw) = std::fs::read_to_string(dir.join(name)) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&raw) {
                    if let Some(id) = val.get("device_id").and_then(|v| v.as_str()) {
                        if is_safe_device_id(id) {
                            push_unique_trimmed(&mut device_ids, id, false);
                        }
                    }
                }
            }
        }
    }

    for env_key in ["COMPUTERNAME", "HOSTNAME"] {
        if let Ok(h) = std::env::var(env_key) {
            push_unique_trimmed(&mut hostnames, &h, true);
            if let Some(stripped) = h.trim().to_ascii_lowercase().strip_suffix(".local") {
                push_unique_trimmed(&mut hostnames, stripped, true);
            }
        }
    }
    #[cfg(target_os = "linux")]
    if let Ok(h) = std::fs::read_to_string("/etc/hostname") {
        push_unique_trimmed(&mut hostnames, &h, true);
    }
    #[cfg(unix)]
    if let Ok(out) = std::process::Command::new("hostname").output() {
        if out.status.success() {
            let h = String::from_utf8_lossy(&out.stdout);
            push_unique_trimmed(&mut hostnames, &h, true);
            if let Some(stripped) = h.trim().to_ascii_lowercase().strip_suffix(".local") {
                push_unique_trimmed(&mut hostnames, stripped, true);
            }
        }
    }

    (device_ids, hostnames)
}

fn build_desktop_init_script() -> String {
    let (device_ids, hostnames) = detect_local_host_identity();
    let payload = serde_json::json!({
        "deviceIds": device_ids,
        "hostnames": hostnames,
    });
    format!(
        "{DESKTOP_INIT_SCRIPT}\nwindow.__KESTREL_LOCAL_HOST__ = {};\n",
        payload
    )
}

type SavedWindowBounds = Option<(PhysicalPosition<i32>, PhysicalSize<u32>)>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum FsMinimizePhase {
    #[default]
    Idle,
    /// `set_fullscreen(None)` was requested; waiting for async OS transition to settle before minimizing.
    ExitingFullscreenToMinimize { started_at: Instant },
    /// Native minimize was requested; waiting for OS to positively confirm minimized/unfocused state.
    WaitingForMinimized { issued_at: Instant, retried: bool },
    /// Confirmed minimized from fullscreen — will snap straight back to fullscreen once restored.
    MinimizedFromFullscreen { confirmed_at: Instant },
}

#[derive(Default)]
struct WindowUiState {
    saved_bounds: SavedWindowBounds,
    phase: FsMinimizePhase,
}

impl WindowUiState {
    fn reset_minimize_flow(&mut self) {
        self.phase = FsMinimizePhase::Idle;
    }

    /// Pure state transition helper (unit-tested) when the window receives a focus/resize signal.
    /// Returns `true` ONLY when the window should snap back into fullscreen after a confirmed minimize.
    fn on_window_activity(&mut self, is_minimized: bool, focused: Option<bool>, now: Instant) -> bool {
        match self.phase {
            FsMinimizePhase::WaitingForMinimized { .. } => {
                // Positively confirm minimize: `is_minimized` on Win/Mac/X11, or focus loss on Wayland.
                if is_minimized || focused == Some(false) {
                    self.phase = FsMinimizePhase::MinimizedFromFullscreen { confirmed_at: now };
                }
                false
            }
            FsMinimizePhase::MinimizedFromFullscreen { confirmed_at } => {
                // Only re-enter fullscreen when OS confirms the window is no longer minimized
                // and at least 250ms elapsed since minimize confirmation (filters stray animation events).
                if !is_minimized
                    && focused != Some(false)
                    && now.saturating_duration_since(confirmed_at) >= Duration::from_millis(250)
                {
                    self.phase = FsMinimizePhase::Idle;
                    true
                } else {
                    false
                }
            }
            FsMinimizePhase::Idle | FsMinimizePhase::ExitingFullscreenToMinimize { .. } => false,
        }
    }
}

fn perform_native_minimize(win: &Window) {
    #[cfg(windows)]
    {
        // Post WM_SYSCOMMAND/SC_MINIMIZE directly to the Win32 message queue (plus ShowWindow fallback),
        // bypassing tao 0.33's `apply_diff` bug where `SW_SHOW` immediately runs after `SW_MINIMIZE`.
        use tao::platform::windows::WindowExtWindows;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            PostMessageW, ShowWindow, SC_MINIMIZE, SW_MINIMIZE, WM_SYSCOMMAND,
        };
        unsafe {
            let hwnd = win.hwnd() as _;
            if PostMessageW(hwnd, WM_SYSCOMMAND, SC_MINIMIZE as usize, 0) == 0 {
                ShowWindow(hwnd, SW_MINIMIZE);
            }
        }
    }
    #[cfg(not(windows))]
    {
        win.set_minimized(true);
    }
}

fn schedule_delayed_event(
    proxy: &tao::event_loop::EventLoopProxy<UserEvent>,
    delay: Duration,
    event: UserEvent,
) {
    let p = proxy.clone();
    std::thread::spawn(move || {
        std::thread::sleep(delay);
        let _ = p.send_event(event);
    });
}

fn start_minimize_window(
    win: &Window,
    win_id: WindowId,
    state: &mut WindowUiState,
    proxy: &tao::event_loop::EventLoopProxy<UserEvent>,
) {
    // Ignore rapid double-clicks while a fullscreen-minimize transition is already in flight
    if matches!(
        state.phase,
        FsMinimizePhase::ExitingFullscreenToMinimize { .. }
            | FsMinimizePhase::WaitingForMinimized { .. }
    ) {
        return;
    }

    if win.fullscreen().is_some() {
        // Cross-platform fix (Windows 11 DWM + macOS Cocoa + Linux GNOME/KWin):
        // Exit fullscreen FIRST and wait until tao's async transition settles before invoking
        // native minimize; only re-enter fullscreen after OS positively confirms minimize -> restore.
        state.phase = FsMinimizePhase::ExitingFullscreenToMinimize {
            started_at: Instant::now(),
        };
        win.set_fullscreen(None);
        win.set_decorations(true);
        #[cfg(target_os = "macos")]
        let delay = Duration::from_millis(750);
        #[cfg(not(target_os = "macos"))]
        let delay = Duration::from_millis(140);
        schedule_delayed_event(proxy, delay, UserEvent::PollExitFullscreen(win_id));
    } else {
        state.reset_minimize_flow();
        perform_native_minimize(win);
    }
}

fn emit_fullscreen_state(wv: &WebView, is_fs: bool) {
    let script = format!(
        "window.__KESTREL_FULLSCREEN__={0};window.dispatchEvent(new CustomEvent('kestrel-fullscreen-change',{{detail:{{fullscreen:{0}}}}}));",
        if is_fs { "true" } else { "false" }
    );
    let _ = wv.evaluate_script(&script);
}

fn handle_poll_exit_fullscreen(
    win: &Window,
    wv: &WebView,
    win_id: WindowId,
    state: &mut WindowUiState,
    proxy: &tao::event_loop::EventLoopProxy<UserEvent>,
) {
    let FsMinimizePhase::ExitingFullscreenToMinimize { started_at } = state.phase else {
        return;
    };
    if win.fullscreen().is_some() {
        if started_at.elapsed() < Duration::from_millis(1600) {
            schedule_delayed_event(
                proxy,
                Duration::from_millis(80),
                UserEvent::PollExitFullscreen(win_id),
            );
            return;
        }
        // OS refused to exit fullscreen — abort safely rather than bouncing
        state.reset_minimize_flow();
        emit_fullscreen_state(wv, win.fullscreen().is_some());
        return;
    }

    state.phase = FsMinimizePhase::WaitingForMinimized {
        issued_at: Instant::now(),
        retried: false,
    };
    perform_native_minimize(win);
    schedule_delayed_event(
        proxy,
        Duration::from_millis(140),
        UserEvent::ConfirmMinimized(win_id),
    );
}

fn handle_confirm_minimized(
    win: &Window,
    wv: &WebView,
    win_id: WindowId,
    state: &mut WindowUiState,
    proxy: &tao::event_loop::EventLoopProxy<UserEvent>,
) {
    let FsMinimizePhase::WaitingForMinimized { issued_at, retried } = state.phase else {
        return;
    };
    if win.is_minimized() {
        state.phase = FsMinimizePhase::MinimizedFromFullscreen {
            confirmed_at: Instant::now(),
        };
        return;
    }
    if !retried {
        // Retry once with direct ShowWindow(SW_MINIMIZE) in case SC_MINIMIZE raced with DWM
        state.phase = FsMinimizePhase::WaitingForMinimized {
            issued_at,
            retried: true,
        };
        #[cfg(windows)]
        {
            use tao::platform::windows::WindowExtWindows;
            use windows_sys::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_MINIMIZE};
            unsafe {
                ShowWindow(win.hwnd() as _, SW_MINIMIZE);
            }
        }
        #[cfg(not(windows))]
        win.set_minimized(true);
        schedule_delayed_event(
            proxy,
            Duration::from_millis(220),
            UserEvent::ConfirmMinimized(win_id),
        );
    } else if issued_at.elapsed() < Duration::from_millis(600) {
        // Wait out the remaining confirmation window instead of getting stuck in WaitingForMinimized!
        let remaining = Duration::from_millis(620).saturating_sub(issued_at.elapsed());
        schedule_delayed_event(proxy, remaining, UserEvent::ConfirmMinimized(win_id));
    } else {
        // Never bounce back into fullscreen if the OS did not confirm minimize (e.g. Wayland);
        // reset cleanly and sync UI fullscreen state so Minimize works again immediately.
        state.reset_minimize_flow();
        emit_fullscreen_state(wv, win.fullscreen().is_some());
    }
}

fn handle_window_activity(
    win: &Window,
    wv: &WebView,
    state: &mut WindowUiState,
    focused: Option<bool>,
) {
    if state.on_window_activity(win.is_minimized(), focused, Instant::now()) {
        win.set_fullscreen(Some(Fullscreen::Borderless(None)));
        let _ = wv.evaluate_script(
            "window.__KESTREL_FULLSCREEN__=true;window.dispatchEvent(new CustomEvent('kestrel-fullscreen-change',{detail:{fullscreen:true}}));",
        );
    }
}

fn toggle_window_fullscreen(win: &Window, wv: &WebView, state: &mut WindowUiState) {
    state.reset_minimize_flow();
    let currently_fs = win.fullscreen().is_some();
    if !currently_fs {
        if !win.is_maximized() {
            if let Ok(pos) = win.outer_position() {
                let sz = win.inner_size();
                if sz.width >= 400 && sz.height >= 300 {
                    state.saved_bounds = Some((pos, sz));
                }
            }
        } else {
            // Un-maximize before entering borderless fullscreen so Windows restores cleanly later
            win.set_maximized(false);
        }
        win.set_fullscreen(Some(Fullscreen::Borderless(None)));
        let _ = wv.evaluate_script(
            "window.__KESTREL_FULLSCREEN__=true;window.dispatchEvent(new CustomEvent('kestrel-fullscreen-change',{detail:{fullscreen:true}}));",
        );
    } else {
        win.set_fullscreen(None);
        win.set_maximized(false);
        win.set_decorations(true);
        win.set_resizable(true);
        if let Some((pos, sz)) = state.saved_bounds {
            win.set_inner_size(sz);
            win.set_outer_position(pos);
        } else {
            win.set_inner_size(LogicalSize::new(1280.0, 768.0));
        }
        let _ = wv.evaluate_script(
            "window.__KESTREL_FULLSCREEN__=false;window.dispatchEvent(new CustomEvent('kestrel-fullscreen-change',{detail:{fullscreen:false}}));",
        );
    }
}

fn window_id_key(id: WindowId) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

#[derive(serde::Deserialize)]
struct StageChunkIpc {
    batch_id: String,
    filename: String,
    is_first: bool,
    data_b64: String,
}

#[derive(serde::Deserialize)]
struct StageCommitIpc {
    batch_id: String,
    filenames: Vec<String>,
}

enum StageCmd {
    Watch {
        win_key: u64,
        enabled: bool,
    },
    Chunk {
        batch_id: String,
        filename: String,
        is_first: bool,
        data_b64: String,
    },
    Commit {
        win_id: WindowId,
        batch_id: String,
        filenames: Vec<String>,
    },
    Abort(String),
    SetText(String),
    SetImage(String),
}

fn handle_clipboard_ipc(
    body: &str,
    win_id: WindowId,
    cb: &Arc<clipboard::DesktopClipboard>,
    stage_tx: &std::sync::mpsc::Sender<StageCmd>,
    proxy: &tao::event_loop::EventLoopProxy<UserEvent>,
) -> bool {
    if body == "clipboard_watch:on" {
        let _ = stage_tx.send(StageCmd::Watch {
            win_key: window_id_key(win_id),
            enabled: true,
        });
        return true;
    }
    if body == "clipboard_watch:off" {
        let _ = stage_tx.send(StageCmd::Watch {
            win_key: window_id_key(win_id),
            enabled: false,
        });
        return true;
    }
    if let Some(rest) = body.strip_prefix("clipboard_read:") {
        let (req_id_raw, force_raw) = rest.split_once('|').unwrap_or((rest, "0"));
        let req_id = if req_id_raw.is_empty() {
            None
        } else {
            Some(req_id_raw.chars().take(64).collect())
        };
        let force = force_raw == "1";
        let cb_bg = Arc::clone(cb);
        let p = proxy.clone();
        std::thread::spawn(move || {
            let ev = cb_bg.read_current(req_id, force);
            if let Ok(json) = serde_json::to_string(&ev) {
                let _ = p.send_event(UserEvent::NativeClipboard(Some(win_id), json));
            }
        });
        return true;
    }
    if let Some(rest) = body.strip_prefix("clipboard_read_file_chunk:") {
        // Format: <req_id>|<offset>|<len>|<path>
        let mut parts = rest.splitn(4, '|');
        if let (Some(req_id), Some(off_s), Some(len_s), Some(path)) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        {
            if let (Ok(offset), Ok(len)) = (off_s.parse::<u64>(), len_s.parse::<usize>()) {
                let req_owned: String = req_id.chars().take(64).collect();
                let path_owned = path.to_string();
                let cb_bg = Arc::clone(cb);
                let p = proxy.clone();
                std::thread::spawn(move || {
                    let ev = cb_bg.read_allowed_file_chunk(req_owned, &path_owned, offset, len);
                    if let Ok(json) = serde_json::to_string(&ev) {
                        let _ = p.send_event(UserEvent::NativeClipboard(Some(win_id), json));
                    }
                });
            }
        }
        return true;
    }
    if let Some(rest) = body.strip_prefix("clipboard_stage_chunk:") {
        if let Ok(parsed) = serde_json::from_str::<StageChunkIpc>(rest) {
            let _ = stage_tx.send(StageCmd::Chunk {
                batch_id: parsed.batch_id,
                filename: parsed.filename,
                is_first: parsed.is_first,
                data_b64: parsed.data_b64,
            });
        } else {
            // Legacy pipe-delimited fallback: <batch_id>|<is_first:0|1>|<filename>|<data_b64>
            let mut parts = rest.splitn(4, '|');
            if let (Some(batch_id), Some(first_s), Some(filename), Some(data_b64)) =
                (parts.next(), parts.next(), parts.next(), parts.next())
            {
                let _ = stage_tx.send(StageCmd::Chunk {
                    batch_id: batch_id.to_string(),
                    filename: filename.to_string(),
                    is_first: first_s == "1",
                    data_b64: data_b64.to_string(),
                });
            }
        }
        return true;
    }
    if let Some(rest) = body.strip_prefix("clipboard_stage_commit:") {
        if let Ok(parsed) = serde_json::from_str::<StageCommitIpc>(rest) {
            let _ = stage_tx.send(StageCmd::Commit {
                win_id,
                batch_id: parsed.batch_id,
                filenames: parsed.filenames,
            });
        } else if let Some((batch_id, names_raw)) = rest.split_once('|') {
            let filenames: Vec<String> = names_raw
                .lines()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|s| s.to_string())
                .collect();
            let _ = stage_tx.send(StageCmd::Commit {
                win_id,
                batch_id: batch_id.to_string(),
                filenames,
            });
        }
        return true;
    }
    if let Some(batch_id) = body.strip_prefix("clipboard_stage_abort:") {
        let _ = stage_tx.send(StageCmd::Abort(batch_id.trim().to_string()));
        return true;
    }
    if let Some(text) = body.strip_prefix("clipboard_set_text:") {
        let _ = stage_tx.send(StageCmd::SetText(text.to_string()));
        return true;
    }
    if let Some(png_b64) = body.strip_prefix("clipboard_set_image:") {
        let _ = stage_tx.send(StageCmd::SetImage(png_b64.to_string()));
        return true;
    }
    false
}

fn dispatch_native_clipboard(wv: &WebView, payload_json: &str) {
    let safe_json = payload_json
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029");
    let script = format!(
        "window.dispatchEvent(new CustomEvent('kestrel-native-clipboard',{{detail:{}}}));",
        safe_json
    );
    let _ = wv.evaluate_script(&script);
}

fn main() -> anyhow::Result<()> {
    // Capture current executable path BEFORE any Linux atomic self-update rename turns
    // `/proc/self/exe` into `... (deleted)`!
    let startup_exe = std::env::current_exe().ok();
    updater::cleanup_old_binary();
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
        let saved = load_config().server_url;
        if saved.is_some() {
            saved
        } else if std::env::var("KESTREL_ALLOW_FILENAME_BOOTSTRAP")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false)
        {
            if let Some(boot) = std::env::current_exe()
                .ok()
                .and_then(|p| kestrel_proto::decode_bootstrap_from_path(&p))
            {
                let norm = normalize_url(&boot.server);
                if let Some(ref u) = norm {
                    save_server_url(u);
                }
                norm
            } else {
                None
            }
        } else {
            None
        }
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
        .with_window_icon(window_icon.clone())
        .with_inner_size(LogicalSize::new(1366.0, 768.0))
        .with_min_inner_size(LogicalSize::new(640.0, 420.0))
        .build(&event_loop)?;
    let main_window_id = window.id();

    let launcher_active = Arc::new(AtomicBool::new(initial_url.is_none()));
    let allowed_origin = Arc::new(Mutex::new(
        initial_url.as_deref().and_then(origin_key),
    ));

    // Spawn lightweight background SHA-256 self-updater (checks on startup & every 4 hours)
    {
        let upd_origin = Arc::clone(&allowed_origin);
        let upd_proxy = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_secs(6));
            loop {
                let target = upd_origin.lock().unwrap().clone();
                if let Some(url) = target {
                    match updater::check_and_stage_update(&url) {
                        Ok(updater::UpdateStatus::StagedReady) => {
                            let _ = upd_proxy.send_event(UserEvent::UpdateReady);
                            break;
                        }
                        Ok(updater::UpdateStatus::NeedsManualInstall) => {
                            let _ = upd_proxy.send_event(UserEvent::UpdateNeedsInstaller);
                            break;
                        }
                        _ => {}
                    }
                    std::thread::sleep(std::time::Duration::from_secs(4 * 3600));
                } else {
                    // User hasn't entered a server URL in the launcher yet; re-check shortly
                    std::thread::sleep(std::time::Duration::from_secs(5));
                }
            }
        });
    }

    let desktop_clipboard = Arc::new(clipboard::DesktopClipboard::new());
    let (stage_tx, stage_rx) = std::sync::mpsc::channel::<StageCmd>();

    // Single ordered reliable FIFO worker for watch toggles, clipboard writes, PNG decode, and staged remote file commits
    {
        let cb_stage = Arc::clone(&desktop_clipboard);
        let stage_proxy = proxy.clone();
        std::thread::spawn(move || {
            while let Ok(cmd) = stage_rx.recv() {
                match cmd {
                    StageCmd::Watch { win_key, enabled } => {
                        cb_stage.set_window_watching(win_key, enabled);
                    }
                    StageCmd::Chunk {
                        batch_id,
                        filename,
                        is_first,
                        data_b64,
                    } => {
                        cb_stage.stage_download_chunk(&batch_id, &filename, is_first, &data_b64);
                    }
                    StageCmd::Commit {
                        win_id,
                        batch_id,
                        filenames,
                    } => {
                        let count = cb_stage.commit_staged_files(&batch_id, &filenames);
                        let ev = clipboard::NativeClipboardEvent::StageResult {
                            batch_id,
                            ok: count > 0,
                            count,
                        };
                        if let Ok(json) = serde_json::to_string(&ev) {
                            let _ = stage_proxy
                                .send_event(UserEvent::NativeClipboard(Some(win_id), json));
                        }
                    }
                    StageCmd::Abort(batch_id) => {
                        cb_stage.abort_staged_batch(&batch_id);
                    }
                    StageCmd::SetText(text) => {
                        cb_stage.write_text(text);
                    }
                    StageCmd::SetImage(png_b64) => {
                        cb_stage.write_image_png_b64(&png_b64);
                    }
                }
            }
        });
    }

    // Background native OS clipboard watcher (active ONLY while a remote session is open; 0% CPU when idle)
    {
        let cb_watch = Arc::clone(&desktop_clipboard);
        let cb_proxy = proxy.clone();
        std::thread::spawn(move || {
            let mut delay_ms = 350u64;
            loop {
                std::thread::sleep(Duration::from_millis(delay_ms));
                match cb_watch.poll_change() {
                    clipboard::PollResult::Event(ev) => {
                        delay_ms = 350;
                        if let Ok(json) = serde_json::to_string(&ev) {
                            let _ = cb_proxy.send_event(UserEvent::NativeClipboard(None, json));
                        }
                    }
                    clipboard::PollResult::Unchanged => {
                        delay_ms = 350;
                    }
                    clipboard::PollResult::Busy => {
                        // Transient OS clipboard lock (e.g. another app mid-Ctrl+C): retry fast!
                        delay_ms = 50;
                    }
                }
            }
        });
    }

    let ipc_proxy = proxy.clone();
    let ipc_clipboard = Arc::clone(&desktop_clipboard);
    let ipc_stage_tx = stage_tx.clone();
    let ipc_launcher_active = Arc::clone(&launcher_active);
    let ipc_allowed_origin = Arc::clone(&allowed_origin);
    let nav_launcher_active = Arc::clone(&launcher_active);
    let nav_allowed_origin = Arc::clone(&allowed_origin);
    let popup_allowed_origin = Arc::clone(&allowed_origin);
    let spread_allowed_origin = Arc::clone(&allowed_origin);

    let mut web_context = WebContext::new(Some(webview_data_dir()));
    let desktop_init_script = build_desktop_init_script();

    let mut builder = WebViewBuilder::with_web_context(&mut web_context)
        .with_clipboard(true)
        .with_background_color((13, 15, 19, 255))
        .with_initialization_script(&desktop_init_script)
        .with_new_window_req_handler(move |target_url| {
            let allowed = popup_allowed_origin.lock().unwrap().clone();
            is_navigation_allowed(&target_url, false, allowed.as_deref())
        })
        .with_navigation_handler(move |target_url| {
            let is_launcher = nav_launcher_active.load(Ordering::SeqCst);
            let mut guard = nav_allowed_origin.lock().unwrap();
            let allow = is_navigation_allowed(&target_url, is_launcher, guard.as_deref());
            // Auto-upgrade pinned origin when server redirects HTTP -> HTTPS on the same host
            if allow && !is_launcher {
                if let (Some((a_s, a_h, _)), Some((t_s, t_h, _))) = (
                    guard.as_deref().and_then(origin_parts),
                    origin_parts(&target_url),
                ) {
                    if a_s == "http" && t_s == "https" && a_h == t_h {
                        if let Some(upgraded) = origin_key(&target_url) {
                            *guard = Some(upgraded);
                        }
                    }
                }
            }
            if std::env::var_os("KESTREL_DEBUG").is_some() {
                eprintln!("[kestrel-desktop] nav target={target_url:?} launcher={is_launcher} allowed={:?} -> {allow}", *guard);
            }
            allow
        })
        .with_ipc_handler(move |req| {
            let body = req.body();
            let caller_uri = req.uri().to_string();
            if let Some(raw_url) = body.strip_prefix("connect:") {
                // Only accept `connect:` from the local built-in launcher page (never from remote origins!)
                if !is_ipc_from_launcher(&caller_uri, ipc_launcher_active.load(Ordering::SeqCst)) {
                    return;
                }
                if let Some(url) = normalize_url(raw_url) {
                    *ipc_allowed_origin.lock().unwrap() = origin_key(&url);
                    ipc_launcher_active.store(false, Ordering::SeqCst);
                    save_server_url(&url);
                    let _ = ipc_proxy.send_event(UserEvent::Navigate(url));
                }
                return;
            }
            // Enforce EXACT pinned-origin verification on every native IPC command so sibling SSO
            // subdomains or untrusted pages can NEVER read OS clipboard, stage files, or hijack server_url!
            let pinned = ipc_allowed_origin.lock().unwrap().clone();
            if !is_ipc_from_pinned_origin(&caller_uri, pinned.as_deref()) {
                return;
            }
            if body == "toggle_fullscreen" {
                let _ = ipc_proxy.send_event(UserEvent::ToggleFullscreen(Some(main_window_id)));
            } else if body == "minimize_window" {
                let _ = ipc_proxy.send_event(UserEvent::MinimizeWindow(Some(main_window_id)));
            } else if body == "show_launcher" {
                let _ = ipc_proxy.send_event(UserEvent::ShowLauncher);
            } else if body == "restart_app" {
                let _ = ipc_proxy.send_event(UserEvent::RestartApp);
            } else if handle_clipboard_ipc(
                body,
                main_window_id,
                &ipc_clipboard,
                &ipc_stage_tx,
                &ipc_proxy,
            ) {
                // Handled by native OS clipboard bridge
            } else if let Some(spec) = body.strip_prefix("spread_monitors:") {
                let parts: Vec<&str> = spec.splitn(3, '|').collect();
                if parts.len() == 3 && is_safe_device_id(parts[1]) {
                    if let Ok(count) = parts[2].parse::<usize>() {
                        let _ = ipc_proxy.send_event(UserEvent::SpreadMonitors {
                            origin: parts[0].to_string(),
                            device_id: parts[1].to_string(),
                            count: count.clamp(1, 5),
                        });
                    }
                }
            } else if let Some(spec) = body.strip_prefix("popout_monitor:") {
                let (url, mon_idx) = match spec.rsplit_once('|') {
                    Some((u, i)) => (u.to_string(), i.parse::<usize>().unwrap_or(0)),
                    None => (spec.to_string(), 0),
                };
                let _ = ipc_proxy.send_event(UserEvent::PopoutMonitor {
                    url,
                    monitor_idx: mon_idx,
                });
            }
        });

    if let Some(ref url) = initial_url {
        builder = builder.with_url(url);
    } else {
        builder = builder.with_html(LAUNCHER_HTML);
    }

    let webview = builder.build(&window)?;
    let mut main_ui_state = WindowUiState::default();
    let mut active_window_id = main_window_id;
    // Tuple order: WebView BEFORE Window so the child WebView always drops before its parent native Window.
    let mut secondary_windows: HashMap<WindowId, (WebView, Window, WindowUiState)> = HashMap::new();
    let loop_proxy = proxy.clone();

    event_loop.run(move |event, elwt, control_flow| {
        *control_flow = ControlFlow::Wait;
        match event {
            Event::WindowEvent {
                window_id,
                event: WindowEvent::CloseRequested,
                ..
            } => {
                if window_id == main_window_id {
                    desktop_clipboard.clear_all_watching();
                    secondary_windows.clear();
                    *control_flow = ControlFlow::Exit;
                } else {
                    desktop_clipboard.set_window_watching(window_id_key(window_id), false);
                    secondary_windows.remove(&window_id);
                    if active_window_id == window_id {
                        active_window_id = main_window_id;
                    }
                }
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::Focused(is_focused),
                ..
            } => {
                if is_focused {
                    active_window_id = window_id;
                }
                if window_id == main_window_id {
                    handle_window_activity(&window, &webview, &mut main_ui_state, Some(is_focused));
                } else if let Some((swv, swin, sstate)) = secondary_windows.get_mut(&window_id) {
                    handle_window_activity(swin, swv, sstate, Some(is_focused));
                }
            }
            Event::WindowEvent {
                window_id,
                event: WindowEvent::Resized(_),
                ..
            } => {
                if window_id == main_window_id {
                    handle_window_activity(&window, &webview, &mut main_ui_state, None);
                } else if let Some((swv, swin, sstate)) = secondary_windows.get_mut(&window_id) {
                    handle_window_activity(swin, swv, sstate, None);
                }
            }
            Event::UserEvent(UserEvent::Navigate(url)) => {
                let _ = webview.load_url(&url);
            }
            Event::UserEvent(UserEvent::ToggleFullscreen(target_id)) => {
                let tid = target_id.unwrap_or(main_window_id);
                if tid == main_window_id {
                    toggle_window_fullscreen(&window, &webview, &mut main_ui_state);
                } else if let Some((swv, swin, sstate)) = secondary_windows.get_mut(&tid) {
                    toggle_window_fullscreen(swin, swv, sstate);
                }
            }
            Event::UserEvent(UserEvent::MinimizeWindow(target_id)) => {
                let tid = target_id.unwrap_or(main_window_id);
                if tid == main_window_id {
                    start_minimize_window(&window, main_window_id, &mut main_ui_state, &loop_proxy);
                } else if let Some((_, swin, sstate)) = secondary_windows.get_mut(&tid) {
                    start_minimize_window(swin, tid, sstate, &loop_proxy);
                }
            }
            Event::UserEvent(UserEvent::PollExitFullscreen(tid)) => {
                if tid == main_window_id {
                    handle_poll_exit_fullscreen(
                        &window,
                        &webview,
                        main_window_id,
                        &mut main_ui_state,
                        &loop_proxy,
                    );
                } else if let Some((swv, swin, sstate)) = secondary_windows.get_mut(&tid) {
                    handle_poll_exit_fullscreen(swin, swv, tid, sstate, &loop_proxy);
                }
            }
            Event::UserEvent(UserEvent::ConfirmMinimized(tid)) => {
                if tid == main_window_id {
                    handle_confirm_minimized(
                        &window,
                        &webview,
                        main_window_id,
                        &mut main_ui_state,
                        &loop_proxy,
                    );
                } else if let Some((swv, swin, sstate)) = secondary_windows.get_mut(&tid) {
                    handle_confirm_minimized(swin, swv, tid, sstate, &loop_proxy);
                }
            }
            Event::UserEvent(UserEvent::ShowLauncher) => {
                // Only mark launcher active when actually switching back to built-in launcher HTML
                desktop_clipboard.clear_all_watching();
                launcher_active.store(true, Ordering::SeqCst);
                let _ = webview.load_html(LAUNCHER_HTML);
            }
            Event::UserEvent(UserEvent::SpreadMonitors {
                origin,
                device_id,
                count,
            }) => {
                let allowed = spread_allowed_origin.lock().unwrap().clone();
                if !is_navigation_allowed(&origin, false, allowed.as_deref()) {
                    return;
                }
                // Sort all local physical monitors strictly left-to-right by (x, y)
                let mut local_mons: Vec<_> = elwt.available_monitors().collect();
                local_mons.sort_by_key(|m| (m.position().x, m.position().y));

                for sid in secondary_windows.keys() {
                    desktop_clipboard.set_window_watching(window_id_key(*sid), false);
                }
                secondary_windows.clear();
                active_window_id = main_window_id;

                // Place main window (Display 1 / index 0) cleanly on the leftmost local monitor
                if let Some(m0) = local_mons.first() {
                    window.set_fullscreen(None);
                    let _ = webview.evaluate_script(
                        "window.__KESTREL_FULLSCREEN__=false;window.dispatchEvent(new CustomEvent('kestrel-fullscreen-change',{detail:{fullscreen:false}}));",
                    );
                    window.set_maximized(false);
                    window.set_outer_position(m0.position());
                    window.set_maximized(true);
                }

                // Open each additional remote display (1..count) on its matching local monitor (left -> right)
                for remote_idx in 1..count {
                    let target_url = format!(
                        "{}/?popout={}&monitor={}",
                        origin.trim_end_matches('/'),
                        device_id,
                        remote_idx
                    );
                    let mut wb = WindowBuilder::new()
                        .with_title(format!("Kestrel Console — Display {}", remote_idx + 1))
                        .with_window_icon(window_icon.clone())
                        .with_inner_size(LogicalSize::new(1280.0, 800.0))
                        .with_min_inner_size(LogicalSize::new(640.0, 420.0));
                    if let Some(m) = local_mons.get(remote_idx) {
                        wb = wb.with_position(m.position());
                    }
                    let Ok(sec_win) = wb.build(elwt) else {
                        continue;
                    };
                    if local_mons.get(remote_idx).is_some() {
                        sec_win.set_maximized(true);
                    }
                    let sec_id = sec_win.id();
                    let sec_nav_allowed = Arc::clone(&spread_allowed_origin);
                    let sec_popup_allowed = Arc::clone(&spread_allowed_origin);
                    let sec_ipc_allowed = Arc::clone(&spread_allowed_origin);
                    let sec_proxy = loop_proxy.clone();
                    let sec_cb = Arc::clone(&desktop_clipboard);
                    let sec_stage = stage_tx.clone();
                    let sec_wv = WebViewBuilder::with_web_context(&mut web_context)
                        .with_clipboard(true)
                        .with_background_color((13, 15, 19, 255))
                        .with_initialization_script(&desktop_init_script)
                        .with_new_window_req_handler(move |u| {
                            let a = sec_popup_allowed.lock().unwrap().clone();
                            is_navigation_allowed(&u, false, a.as_deref())
                        })
                        .with_navigation_handler(move |u| {
                            let a = sec_nav_allowed.lock().unwrap().clone();
                            is_navigation_allowed(&u, false, a.as_deref())
                        })
                        .with_ipc_handler(move |r| {
                            let pinned = sec_ipc_allowed.lock().unwrap().clone();
                            if !is_ipc_from_pinned_origin(&r.uri().to_string(), pinned.as_deref()) {
                                return;
                            }
                            if r.body() == "toggle_fullscreen" {
                                let _ = sec_proxy.send_event(UserEvent::ToggleFullscreen(Some(sec_id)));
                            } else if r.body() == "minimize_window" {
                                let _ = sec_proxy.send_event(UserEvent::MinimizeWindow(Some(sec_id)));
                            } else {
                                handle_clipboard_ipc(r.body(), sec_id, &sec_cb, &sec_stage, &sec_proxy);
                            }
                        })
                        .with_url(&target_url)
                        .build(&sec_win);
                    if let Ok(wv) = sec_wv {
                        secondary_windows.insert(sec_id, (wv, sec_win, WindowUiState::default()));
                    }
                }
            }
            Event::UserEvent(UserEvent::PopoutMonitor { url, monitor_idx }) => {
                const MAX_POPOUT_WINDOWS: usize = 4;
                if secondary_windows.len() >= MAX_POPOUT_WINDOWS {
                    return;
                }
                let allowed = spread_allowed_origin.lock().unwrap().clone();
                if !is_ipc_from_pinned_origin(&url, allowed.as_deref()) {
                    return;
                }
                let mut local_mons: Vec<_> = elwt.available_monitors().collect();
                local_mons.sort_by_key(|m| (m.position().x, m.position().y));

                let mut wb = WindowBuilder::new()
                    .with_title(format!("Kestrel Console — Display {}", monitor_idx + 1))
                    .with_window_icon(window_icon.clone())
                    .with_inner_size(LogicalSize::new(1280.0, 800.0))
                    .with_min_inner_size(LogicalSize::new(640.0, 420.0));
                if let Some(m) = local_mons.get(monitor_idx) {
                    wb = wb.with_position(m.position());
                }
                if let Ok(sec_win) = wb.build(elwt) {
                    let sec_id = sec_win.id();
                    let sec_nav_allowed = Arc::clone(&spread_allowed_origin);
                    let sec_popup_allowed = Arc::clone(&spread_allowed_origin);
                    let sec_ipc_allowed = Arc::clone(&spread_allowed_origin);
                    let sec_proxy = loop_proxy.clone();
                    let sec_cb = Arc::clone(&desktop_clipboard);
                    let sec_stage = stage_tx.clone();
                    if let Ok(wv) = WebViewBuilder::with_web_context(&mut web_context)
                        .with_clipboard(true)
                        .with_background_color((13, 15, 19, 255))
                        .with_initialization_script(&desktop_init_script)
                        .with_new_window_req_handler(move |u| {
                            let a = sec_popup_allowed.lock().unwrap().clone();
                            is_navigation_allowed(&u, false, a.as_deref())
                        })
                        .with_navigation_handler(move |u| {
                            let a = sec_nav_allowed.lock().unwrap().clone();
                            is_navigation_allowed(&u, false, a.as_deref())
                        })
                        .with_ipc_handler(move |r| {
                            let pinned = sec_ipc_allowed.lock().unwrap().clone();
                            if !is_ipc_from_pinned_origin(&r.uri().to_string(), pinned.as_deref()) {
                                return;
                            }
                            if r.body() == "toggle_fullscreen" {
                                let _ = sec_proxy.send_event(UserEvent::ToggleFullscreen(Some(sec_id)));
                            } else if r.body() == "minimize_window" {
                                let _ = sec_proxy.send_event(UserEvent::MinimizeWindow(Some(sec_id)));
                            } else {
                                handle_clipboard_ipc(r.body(), sec_id, &sec_cb, &sec_stage, &sec_proxy);
                            }
                        })
                        .with_url(&url)
                        .build(&sec_win)
                    {
                        secondary_windows.insert(sec_id, (wv, sec_win, WindowUiState::default()));
                    }
                }
            }
            Event::UserEvent(UserEvent::UpdateReady) => {
                let _ = webview.evaluate_script(
                    r#"(function(){
                        if (document.getElementById('ksl-upd-banner')) return;
                        var b = document.createElement('div');
                        b.id = 'ksl-upd-banner';
                        b.style.cssText = 'position:fixed;bottom:16px;right:16px;z-index:99999;background:#111114;color:#fafafa;border:1px solid #27272a;border-radius:12px;padding:10px 14px;font-family:Inter,system-ui,sans-serif;font-size:12px;display:flex;align-items:center;gap:10px;box-shadow:0 12px 32px rgba(0,0,0,0.45);';
                        b.innerHTML = '<span>Kestrel Console updated</span><button id="ksl-upd-btn" style="background:#fafafa;color:#09090b;border:none;border-radius:8px;padding:5px 10px;font-size:11px;font-weight:600;cursor:pointer;">Restart</button><button id="ksl-upd-x" style="background:none;border:none;color:#a1a1aa;cursor:pointer;font-size:14px;padding:0 2px;">×</button>';
                        document.body.appendChild(b);
                        document.getElementById('ksl-upd-btn').onclick = function(){ window.ipc && window.ipc.postMessage('restart_app'); };
                        document.getElementById('ksl-upd-x').onclick = function(){ b.remove(); };
                    })();"#,
                );
            }
            Event::UserEvent(UserEvent::UpdateNeedsInstaller) => {
                let _ = webview.evaluate_script(
                    r#"(function(){
                        if (document.getElementById('ksl-upd-banner')) return;
                        var b = document.createElement('div');
                        b.id = 'ksl-upd-banner';
                        b.style.cssText = 'position:fixed;bottom:16px;right:16px;z-index:99999;background:#111114;color:#fafafa;border:1px solid #f59e0b55;border-radius:12px;padding:10px 14px;font-family:Inter,system-ui,sans-serif;font-size:12px;display:flex;align-items:center;gap:10px;box-shadow:0 12px 32px rgba(0,0,0,0.45);';
                        b.innerHTML = '<span>New Kestrel Console available (run Full Installer to update)</span><button id="ksl-upd-x" style="background:none;border:none;color:#a1a1aa;cursor:pointer;font-size:14px;padding:0 2px;">×</button>';
                        document.body.appendChild(b);
                        document.getElementById('ksl-upd-x').onclick = function(){ b.remove(); };
                    })();"#,
                );
            }
            Event::UserEvent(UserEvent::NativeClipboard(target_id, payload_json)) => {
                match target_id {
                    Some(tid) if tid != main_window_id => {
                        if let Some((swv, _, _)) = secondary_windows.get(&tid) {
                            dispatch_native_clipboard(swv, &payload_json);
                        }
                    }
                    Some(_) => {
                        dispatch_native_clipboard(&webview, &payload_json);
                    }
                    None => {
                        // Background poll event: route to the active Kestrel window ONLY if it
                        // actually registered `clipboard_watch:on` (popout monitor windows start
                        // with clipboardSync=false!), else fall back to main window or any watcher.
                        if active_window_id != main_window_id
                            && desktop_clipboard.is_window_watching(window_id_key(active_window_id))
                        {
                            if let Some((swv, _, _)) = secondary_windows.get(&active_window_id) {
                                dispatch_native_clipboard(swv, &payload_json);
                                return;
                            }
                        }
                        if desktop_clipboard.is_window_watching(window_id_key(main_window_id)) {
                            dispatch_native_clipboard(&webview, &payload_json);
                            return;
                        }
                        for (sid, (swv, _, _)) in &secondary_windows {
                            if desktop_clipboard.is_window_watching(window_id_key(*sid)) {
                                dispatch_native_clipboard(swv, &payload_json);
                                return;
                            }
                        }
                        dispatch_native_clipboard(&webview, &payload_json);
                    }
                }
            }
            Event::UserEvent(UserEvent::RestartApp) => {
                if let Some(exe) = startup_exe.clone().or_else(|| std::env::current_exe().ok()) {
                    #[cfg(target_os = "macos")]
                    {
                        let launched_bundle = exe
                            .parent()
                            .and_then(std::path::Path::parent)
                            .and_then(std::path::Path::parent)
                            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("app"))
                            .and_then(|bundle| {
                                std::process::Command::new("open")
                                    .arg("-n")
                                    .arg(bundle)
                                    .spawn()
                                    .ok()
                            })
                            .is_some();
                        if !launched_bundle {
                            let _ = std::process::Command::new(exe).spawn();
                        }
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        let _ = std::process::Command::new(exe).spawn();
                    }
                }
                secondary_windows.clear();
                *control_flow = ControlFlow::Exit;
            }
            _ => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_policy_allows_redirects_and_blocks_evil_origins() {
        // Exact match & default port normalization
        assert!(is_navigation_allowed(
            "https://rm.example.com/",
            false,
            Some("https://rm.example.com:443")
        ));
        // HTTP -> HTTPS automatic upgrade on same host (e.g. Pangolin / reverse proxy)
        assert!(is_navigation_allowed(
            "https://rm.example.com/",
            false,
            Some("http://rm.example.com")
        ));
        // Sibling subdomain HTTPS SSO (e.g. Pangolin / Authelia portal)
        assert!(is_navigation_allowed(
            "https://auth.example.com/login",
            false,
            Some("https://rm.example.com")
        ));
        // Same-origin blob download (screenshots / file transfer)
        assert!(is_navigation_allowed(
            "blob:https://rm.example.com/1234-5678",
            false,
            Some("https://rm.example.com")
        ));
        // Launcher HTML data URI allowed ONLY when launcher is active
        assert!(is_navigation_allowed(
            "data:text/html;charset=utf-8;base64,PGh0bWw+",
            true,
            None
        ));
        assert!(!is_navigation_allowed(
            "data:text/html;charset=utf-8;base64,PGh0bWw+",
            false,
            Some("https://rm.example.com")
        ));
        // Untrusted third-party & dangerous schemes strictly blocked
        assert!(!is_navigation_allowed(
            "https://evil.org/phish",
            false,
            Some("https://rm.example.com")
        ));
        assert!(!is_navigation_allowed(
            "file:///C:/Windows/win.ini",
            false,
            Some("https://rm.example.com")
        ));
        assert!(!is_navigation_allowed(
            "javascript:alert(1)",
            false,
            Some("https://rm.example.com")
        ));
        // Raw IPs never match sibling IPs via parent-domain check
        assert!(!is_navigation_allowed(
            "https://192.0.2.99/",
            false,
            Some("http://192.0.2.10:8443")
        ));
        // Multi-label public suffixes must never match unrelated tenants!
        assert!(!is_navigation_allowed(
            "https://evil.co.uk/phish",
            false,
            Some("https://kestrel.myhome.co.uk")
        ));
        assert!(!is_navigation_allowed(
            "https://attacker.ts.net/phish",
            false,
            Some("https://mybox.mycorp.ts.net")
        ));
        assert!(!is_navigation_allowed(
            "https://evil.duckdns.org/",
            false,
            Some("https://myhome.duckdns.org")
        ));
        // Same tenant under multi-label public suffix IS allowed (e.g. SSO subdomain)
        assert!(is_navigation_allowed(
            "https://auth.myhome.co.uk/login",
            false,
            Some("https://kestrel.myhome.co.uk")
        ));
        // 3-label and unlisted PaaS public suffixes must NOT match unrelated tenants
        assert!(!is_navigation_allowed(
            "https://evil.up.railway.app/",
            false,
            Some("https://mybox.up.railway.app")
        ));
        assert!(!is_navigation_allowed(
            "https://evil.trycloudflare.com/",
            false,
            Some("https://mybox.trycloudflare.com")
        ));
        // Backslash & userinfo authority differentials must always be blocked in both directions
        assert!(!is_navigation_allowed(
            r"https://evil.org\@rm.example.com/phish",
            false,
            Some("https://rm.example.com")
        ));
        assert!(!is_navigation_allowed(
            r"https://rm.example.com\@evil.org/phish",
            false,
            Some("https://rm.example.com")
        ));
        // IPC origin guard: exact pinned origin only (sibling SSO subdomain must be rejected)
        assert!(is_ipc_from_pinned_origin(
            "https://rm.example.com/session",
            Some("https://rm.example.com")
        ));
        assert!(!is_ipc_from_pinned_origin(
            "https://auth.example.com/login",
            Some("https://rm.example.com")
        ));
        assert!(!is_ipc_from_launcher("https://rm.example.com/", true));
        assert!(is_ipc_from_launcher("about:blank", true));
        assert!(!is_ipc_from_launcher("about:blank", false));
    }

    #[test]
    fn fullscreen_minimize_state_machine_never_bounces_early() {
        let t0 = Instant::now();
        let mut st = WindowUiState {
            saved_bounds: None,
            phase: FsMinimizePhase::ExitingFullscreenToMinimize { started_at: t0 },
        };
        // Intermediate Resize while exiting fullscreen must NEVER bounce back to fullscreen
        assert!(!st.on_window_activity(false, None, t0 + Duration::from_millis(50)));
        assert!(!st.on_window_activity(false, Some(true), t0 + Duration::from_millis(100)));

        // Move to WaitingForMinimized: non-minimized events must not bounce back either
        st.phase = FsMinimizePhase::WaitingForMinimized {
            issued_at: t0 + Duration::from_millis(140),
            retried: false,
        };
        assert!(!st.on_window_activity(false, None, t0 + Duration::from_millis(180)));

        // OS confirms minimized -> transitions cleanly to MinimizedFromFullscreen
        assert!(!st.on_window_activity(true, Some(false), t0 + Duration::from_millis(200)));
        assert!(matches!(
            st.phase,
            FsMinimizePhase::MinimizedFromFullscreen { .. }
        ));

        // Stray resize within 250ms debounce must not bounce
        assert!(!st.on_window_activity(false, None, t0 + Duration::from_millis(300)));
        // Still minimized after 1s must not bounce
        assert!(!st.on_window_activity(true, None, t0 + Duration::from_millis(1200)));

        // User restores from taskbar/dock after >= 250ms -> snaps straight back into Fullscreen!
        assert!(st.on_window_activity(false, Some(true), t0 + Duration::from_millis(1500)));
        assert_eq!(st.phase, FsMinimizePhase::Idle);
    }

    #[test]
    fn desktop_init_script_exposes_valid_local_host_json() {
        let script = build_desktop_init_script();
        assert!(script.contains("window.__KESTREL_DESKTOP__ = true;"));
        let marker = "window.__KESTREL_LOCAL_HOST__ = ";
        let idx = script.find(marker).expect("missing __KESTREL_LOCAL_HOST__");
        let rest = &script[idx + marker.len()..];
        let end = rest.find(';').expect("missing statement terminator");
        let parsed: serde_json::Value =
            serde_json::from_str(&rest[..end]).expect("local host payload must be valid JSON");
        assert!(parsed.get("deviceIds").and_then(|v| v.as_array()).is_some());
        assert!(parsed.get("hostnames").and_then(|v| v.as_array()).is_some());
    }
}
