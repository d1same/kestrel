use clap::Parser;
use kestrel_agent::{create_control, load_or_create_identity, run_agent, AgentConfig};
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

    /// Custom path for persistent Ed25519 identity JSON
    #[arg(long, env = "KESTREL_IDENTITY_PATH")]
    identity: Option<PathBuf>,
}

#[derive(Debug, Default, Deserialize)]
struct SavedAgentConfig {
    server: Option<String>,
    token: Option<String>,
    name: Option<String>,
}

fn load_saved_config() -> SavedAgentConfig {
    let mut candidates = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            candidates.push(dir.join("agent-config.json"));
        }
    }
    if let Some(dirs) = directories::ProjectDirs::from("io", "kestrel", "kestrel-agent") {
        candidates.push(dirs.config_dir().join("agent-config.json"));
    }
    for path in candidates {
        if let Ok(raw) = std::fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<SavedAgentConfig>(&raw) {
                return cfg;
            }
        }
    }
    SavedAgentConfig::default()
}

fn normalize_ws_url(raw: &str) -> String {
    let mut u = raw.trim().trim_end_matches('/').to_string();
    if u.is_empty() {
        return "ws://127.0.0.1:8443/ws/agent".to_string();
    }
    if u.starts_with("https://") {
        u = u.replacen("https://", "wss://", 1);
    } else if u.starts_with("http://") {
        u = u.replacen("http://", "ws://", 1);
    } else if !u.starts_with("wss://") && !u.starts_with("ws://") {
        u = format!("wss://{}", u);
    }
    if !u.ends_with("/ws/agent") {
        u.push_str("/ws/agent");
    }
    u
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

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();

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

    let saved = load_saved_config();
    let raw_server = cli
        .server
        .filter(|s| !s.trim().is_empty())
        .or_else(|| saved.server.filter(|s| !s.trim().is_empty()))
        .unwrap_or_else(|| "ws://127.0.0.1:8443/ws/agent".to_string());
    let server_ws_url = normalize_ws_url(&raw_server);

    let enroll_token = cli
        .token
        .filter(|s| !s.trim().is_empty())
        .or_else(|| saved.token.filter(|s| !s.trim().is_empty()));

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

    let identity = load_or_create_identity(cli.identity.as_ref(), cli.quick_support)?;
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
        identity_path: cli.identity,
    };

    let (control, disconnect_rx, chat_out_rx) = create_control(&config, &identity);
    run_agent(config, identity, control, disconnect_rx, chat_out_rx).await
}

#[cfg(test)]
mod tests {
    use super::normalize_ws_url;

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
    }
}
