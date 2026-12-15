use clap::Parser;
use kestrel_agent::{
    create_control, load_or_create_identity, macos_permissions, normalize_ws_url, run_agent, tray,
    win_service, AgentConfig,
};
use kestrel_proto::{AccessMode, Capabilities};
use serde::Deserialize;
use std::path::PathBuf;
use sysinfo::System;

#[derive(Parser, Debug)]
#[command(
    name = "kestrel-agent",
    about = "Ultra-lightweight zero-port E2EE Kestrel remote host daemon"
)]
struct Cli {
    /// Server URL (e.g. https://remote.example.com or wss://remote.example.com/ws/agent)
    #[arg(long, env = "KESTREL_SERVER")]
    server: Option<String>,

    /// Enrollment token or Friends & Family Quick-Support invite token
    #[arg(long, env = "KESTREL_TOKEN")]
    token: Option<String>,

    /// Friendly display name for this device
    #[arg(long, env = "KESTREL_NAME")]
    name: Option<String>,

    /// Run in Quick One-Time Support mode (zero persistence, 6-digit pairing code)
    #[arg(long)]
    quick_support: bool,

    /// Hide the Windows console window when running as an unattended background agent
    #[arg(long)]
    background: bool,

    /// Disable system tray icon (for headless services or automated tests)
    #[arg(long, env = "KESTREL_NO_TRAY")]
    no_tray: bool,

    /// Disable automatic self-updates from the Kestrel Server
    #[arg(long, env = "KESTREL_NO_AUTO_UPDATE")]
    no_auto_update: bool,

    /// Custom path for persistent Ed25519 identity JSON
    #[arg(long, env = "KESTREL_IDENTITY_PATH")]
    identity: Option<PathBuf>,

    /// Trigger OS permission prompts (macOS Screen Recording, Accessibility, Full Disk Access) and exit
    #[arg(long)]
    request_permissions: bool,

    /// Check OS permissions silently without prompting (exits 0 if granted, 2 if missing)
    #[arg(long)]
    check_permissions: bool,

    /// Optional file path where `--check-permissions` writes its status summary (used with macOS `open -W`)
    #[arg(long, hide = true)]
    status_file: Option<PathBuf>,

    /// Run as the Windows LocalSystem boot service (invoked by Windows Service Control Manager)
    #[arg(long)]
    service: bool,

    /// Install/update and start the Windows LocalSystem boot service (requires Administrator)
    #[arg(long)]
    install_service: bool,

    /// Stop the Windows LocalSystem boot service cleanly
    #[arg(long)]
    stop_service: bool,

    /// Stop and uninstall the Windows LocalSystem boot service
    #[arg(long)]
    uninstall_service: bool,

    /// Internal flag: active-console child process managed by the Windows boot service
    #[arg(long, hide = true)]
    service_child: bool,

    /// Create the persistent host identity at `--identity <path>` (if missing) and exit (used by installers)
    #[arg(long, hide = true)]
    init_identity: bool,
}

#[derive(Debug, Default, Deserialize)]
struct SavedAgentConfig {
    server: Option<String>,
    token: Option<String>,
    name: Option<String>,
}

fn is_dir_actually_writable(dir: &std::path::Path) -> bool {
    let probe = dir.join(format!(".kestrel-write-probe-{}", std::process::id()));
    match std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&probe)
    {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

fn resolve_config_paths(service_child: bool, identity_arg: Option<&PathBuf>) -> (PathBuf, Option<PathBuf>) {
    let exe_cfg = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|d| d.join("agent-config.json")));

    if service_child {
        let svc_dir = win_service::service_data_dir();
        let _ = std::fs::create_dir_all(&svc_dir);
        #[cfg(windows)]
        {
            let _ = kestrel_agent::harden_windows_service_path_acl(&svc_dir, true);
        }
        let svc_cfg = svc_dir.join("agent-config.json");
        #[cfg(windows)]
        if svc_cfg.exists() {
            let _ = kestrel_agent::harden_windows_service_path_acl(&svc_cfg, false);
        }
        return (svc_cfg, exe_cfg);
    }

    // macOS / Unix system LaunchAgent: when `--identity <dir>/agent-identity.json` is passed,
    // read root-only `<dir>/agent-config.json` first so enroll_token is never stored in 0644 plist argv!
    if let Some(id_dir) = identity_arg.and_then(|p| p.parent()) {
        let sibling_cfg = id_dir.join("agent-config.json");
        if sibling_cfg.exists() {
            return (sibling_cfg, exe_cfg);
        }
    }

    let user_cfg = directories::ProjectDirs::from("io", "kestrel", "kestrel-agent")
        .map(|d| d.config_dir().join("agent-config.json"))
        .unwrap_or_else(|| PathBuf::from("agent-config.json"));

    // If user already saved overrides in per-user config dir, always read & write there.
    if user_cfg.exists() {
        return (user_cfg, exe_cfg);
    }
    // Otherwise prefer exe dir ONLY if genuinely writable (e.g. %LOCALAPPDATA%\Programs, NOT read-only Program Files).
    if let Some(ref next_to_exe) = exe_cfg {
        if let Some(parent) = next_to_exe.parent() {
            if is_dir_actually_writable(parent) {
                return (next_to_exe.clone(), None);
            }
        }
    }
    // Read-only install dir (e.g. Program Files): write future tray edits to user_cfg, fall back to exe_cfg on read
    (user_cfg, exe_cfg)
}

fn load_saved_config(primary: &PathBuf, fallback: Option<&PathBuf>) -> SavedAgentConfig {
    for path in std::iter::once(primary).chain(fallback) {
        if let Ok(raw) = std::fs::read_to_string(path) {
            let trimmed = raw.trim_start_matches('\u{FEFF}');
            if let Ok(cfg) = serde_json::from_str::<SavedAgentConfig>(trimmed) {
                return cfg;
            }
        }
    }
    SavedAgentConfig::default()
}

#[cfg(windows)]
fn detach_windows_console() {
    extern "system" {
        fn FreeConsole() -> i32;
    }
    unsafe {
        FreeConsole();
    }
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

    if cli.service {
        return win_service::run_windows_service();
    }
    if cli.install_service {
        return win_service::install_windows_service();
    }
    if cli.stop_service {
        return win_service::stop_windows_service();
    }
    if cli.uninstall_service {
        return win_service::uninstall_windows_service();
    }
    if cli.init_identity {
        let Some(ref id_path) = cli.identity else {
            anyhow::bail!("--init-identity requires --identity <path>");
        };
        let id = load_or_create_identity(Some(id_path), false)?;
        println!("{}", id.device_id());
        return Ok(());
    }

    if cli.check_permissions {
        let perms = macos_permissions::check_permissions();
        let report = format!(
            "STATUS={}\nKestrel Host Agent — Permission Status:\n  Screen Recording : {}\n  Accessibility    : {}\n  Full Disk Access : {}\n",
            if perms.screen_recording && perms.accessibility { "GRANTED" } else { "MISSING" },
            if perms.screen_recording { "GRANTED" } else { "MISSING" },
            if perms.accessibility { "GRANTED" } else { "MISSING" },
            if perms.full_disk_access { "GRANTED" } else { "OPTIONAL" }
        );
        if let Some(ref sf) = cli.status_file {
            let _ = std::fs::write(sf, &report);
        }
        print!("{}", report);
        if perms.screen_recording && perms.accessibility {
            return Ok(());
        }
        std::process::exit(2);
    }

    if cli.request_permissions {
        let perms = macos_permissions::request_missing_permissions(true);
        println!("Kestrel Host Agent — Permission Status:");
        println!(
            "  Screen Recording : {}",
            if perms.screen_recording { "GRANTED" } else { "NEEDS APPROVAL (System Settings -> Privacy & Security -> Screen & System Audio Recording)" }
        );
        println!(
            "  Accessibility    : {}",
            if perms.accessibility { "GRANTED" } else { "NEEDS APPROVAL (System Settings -> Privacy & Security -> Accessibility)" }
        );
        println!(
            "  Full Disk Access : {}",
            if perms.full_disk_access { "GRANTED" } else { "OPTIONAL (enable in Privacy & Security -> Full Disk Access to browse Desktop/Documents/Downloads remotely)" }
        );
        return Ok(());
    }

    if cli.service_child {
        std::env::set_var("KESTREL_SERVICE_CHILD", "1");
    }

    // 2 Tokio worker threads are plenty for a single WebSocket daemon (avoids 16-32 idle threads on high-core hosts)
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?
        .block_on(async_main(cli))
}

async fn async_main(cli: Cli) -> anyhow::Result<()> {
    if cli.no_auto_update {
        std::env::set_var("KESTREL_NO_AUTO_UPDATE", "1");
    }

    #[cfg(windows)]
    if cli.background {
        detach_windows_console();
    }

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "kestrel_agent=info".into()),
        )
        .init();

    let (config_path, fallback_config_path) =
        resolve_config_paths(cli.service_child, cli.identity.as_ref());
    let identity_path = cli.identity.clone().or_else(|| {
        if cli.service_child {
            let dir = win_service::service_data_dir();
            let _ = std::fs::create_dir_all(&dir);
            Some(dir.join("agent-identity.json"))
        } else {
            None
        }
    });
    let saved = load_saved_config(&config_path, fallback_config_path.as_ref());
    // Unsigned executable filename bootstrap (`__ksl_<b64url>`) is disabled by default so renaming a
    // signed binary cannot silently enroll a host into an attacker relay with Permanent capabilities.
    let exe_boot = if std::env::var("KESTREL_ALLOW_FILENAME_BOOTSTRAP")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false)
    {
        std::env::current_exe()
            .ok()
            .and_then(|p| kestrel_proto::decode_bootstrap_from_path(&p))
    } else {
        None
    };
    let raw_server = cli
        .server
        .filter(|s| !s.trim().is_empty())
        .or_else(|| saved.server.filter(|s| !s.trim().is_empty()))
        .or_else(|| exe_boot.as_ref().map(|b| b.server.clone()))
        .unwrap_or_else(|| "ws://127.0.0.1:8443/ws/agent".to_string());
    let server_ws_url = normalize_ws_url(&raw_server);

    let enroll_token = cli
        .token
        .filter(|s| !s.trim().is_empty())
        .or_else(|| saved.token.filter(|s| !s.trim().is_empty()))
        .or_else(|| exe_boot.as_ref().and_then(|b| b.token.clone()));

    let device_name = cli
        .name
        .filter(|s| !s.trim().is_empty())
        .or_else(|| saved.name.filter(|s| !s.trim().is_empty()))
        .or_else(System::host_name)
        .unwrap_or_else(|| "Kestrel-Host".into());

    let access_mode = if cli.quick_support {
        AccessMode::QuickOneTime
    } else {
        AccessMode::Permanent
    };
    let capabilities = if cli.quick_support {
        Capabilities::quick_support_default()
    } else {
        Capabilities::full()
    };

    let identity = load_or_create_identity(identity_path.as_ref(), cli.quick_support)?;
    let pairing_code = if cli.quick_support {
        Some(kestrel_crypto::generate_pairing_code())
    } else {
        None
    };

    if let Some(ref code) = pairing_code {
        println!("==============================================");
        println!("  KESTREL QUICK SUPPORT (One-Time E2EE Mode)");
        println!("  Pairing Code: {} {}", &code[..3], &code[3..]);
        println!("==============================================");
    }

    let config = AgentConfig {
        server_ws_url,
        enroll_token,
        device_name,
        access_mode,
        capabilities,
        pairing_code,
        identity_path,
        auto_update: !cli.no_auto_update && !cli.quick_support,
    };

    let (control, disconnect_rx, chat_out_rx) = create_control(&config, &identity);

    if !cli.no_tray && !cli.quick_support {
        tray::start_tray_thread(control.clone(), config_path);
    }

    run_agent(config, identity, control, disconnect_rx, chat_out_rx).await
}

#[cfg(test)]
mod tests {
    use kestrel_agent::{init_tls_provider, normalize_ws_url, ws_url_to_display_http};

    #[test]
    fn normalizes_http_https_and_bare_host_to_agent_ws() {
        assert_eq!(
            normalize_ws_url("https://remote.example.com"),
            "wss://remote.example.com/ws/agent"
        );
        assert_eq!(
            normalize_ws_url("https://remote.example.com/"),
            "wss://remote.example.com/ws/agent"
        );
        assert_eq!(
            normalize_ws_url("http://192.0.2.10:8443"),
            "ws://192.0.2.10:8443/ws/agent"
        );
        assert_eq!(
            normalize_ws_url("wss://remote.example.com/ws/agent"),
            "wss://remote.example.com/ws/agent"
        );
        assert_eq!(
            normalize_ws_url("remote.example.com"),
            "wss://remote.example.com/ws/agent"
        );
        assert_eq!(
            ws_url_to_display_http("wss://remote.example.com/ws/agent"),
            "https://remote.example.com"
        );
    }

    #[test]
    fn rustls_ring_provider_installs_cleanly_for_wss() {
        init_tls_provider();
        assert!(rustls::crypto::CryptoProvider::get_default().is_some());
    }

    #[test]
    fn load_saved_config_handles_windows_utf8_bom() {
        let p = std::env::temp_dir().join(format!("kestrel_cfg_bom_{}.json", std::process::id()));
        std::fs::write(
            &p,
            "\u{FEFF}{\"server\":\"https://remote.example.com\",\"token\":\"tok123\",\"name\":\"HomePC\"}",
        )
        .unwrap();
        let loaded = super::load_saved_config(&p, None);
        let _ = std::fs::remove_file(&p);
        assert_eq!(loaded.server.as_deref(), Some("https://remote.example.com"));
        assert_eq!(loaded.token.as_deref(), Some("tok123"));
        assert_eq!(loaded.name.as_deref(), Some("HomePC"));
    }
}
