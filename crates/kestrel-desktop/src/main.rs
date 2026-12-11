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
use wry::{WebContext, WebViewBuilder};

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

fn webview_data_dir() -> PathBuf {
    let base = ProjectDirs::from("io", "kestrel", "kestrel-desktop")
        .map(|d| d.data_local_dir().to_path_buf())
        .unwrap_or_else(|| std::env::temp_dir().join("kestrel-desktop"));
    let dir = base.join("webview2");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn origin_parts(url: &str) -> Option<(String, String, u16)> {
    let (scheme, rest) = url
        .strip_prefix("https://")
        .map(|r| ("https", r))
        .or_else(|| url.strip_prefix("http://").map(|r| ("http", r)))?;
    let authority = rest.split(['/', '?', '#']).next()?;
    if authority.is_empty() {
        return None;
    }
    // Strip optional userinfo if ever present
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let default_port = if scheme == "https" { 443 } else { 80 };
    let (host, port) = if let Some(stripped) = host_port.strip_prefix('[') {
        // IPv6 literal [::1]:8443
        let end = stripped.find(']')?;
        let h = &host_port[..=end + 1];
        let p = host_port[end + 2..]
            .strip_prefix(':')
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(default_port);
        (h.to_ascii_lowercase(), p)
    } else if let Some((h, p_str)) = host_port.rsplit_once(':') {
        let p = p_str.parse::<u16>().ok()?;
        (h.to_ascii_lowercase(), p)
    } else {
        (host_port.to_ascii_lowercase(), default_port)
    };
    if host.is_empty() {
        return None;
    }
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

/// Checks if two DNS hostnames share the same registrable parent domain (e.g. `rm.example.com`
/// and `auth.example.com` for Pangolin/SSO redirects). Returns false for raw IPs or single-label hosts.
fn same_parent_domain(a: &str, b: &str) -> bool {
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
    a_parts[a_parts.len() - 2..] == b_parts[b_parts.len() - 2..]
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
        let saved = load_config().server_url;
        if saved.is_some() {
            saved
        } else if let Some(boot) = std::env::current_exe()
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
    let popup_allowed_origin = Arc::clone(&allowed_origin);

    let mut web_context = WebContext::new(Some(webview_data_dir()));

    let mut builder = WebViewBuilder::with_web_context(&mut web_context)
        .with_background_color((9, 9, 11, 255))
        .with_initialization_script(DESKTOP_INIT_SCRIPT)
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
    }
}
