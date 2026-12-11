use clap::Parser;
use kestrel_agent::{create_control, load_or_create_identity, run_agent, AgentConfig};
use kestrel_proto::{AccessMode, Capabilities};
use std::path::PathBuf;
use sysinfo::System;

#[derive(Parser, Debug)]
#[command(
    name = "kestrel-agent",
    about = "Ultra-lightweight zero-port E2EE Kestrel remote host daemon"
)]
struct Cli {
    /// WebSocket URL of kestrel-server (e.g. wss://remote.example.com/ws/agent)
    #[arg(long, env = "KESTREL_SERVER", default_value = "ws://127.0.0.1:8443/ws/agent")]
    server: String,

    /// Enrollment token or Friends & Family Quick-Support invite token
    #[arg(long, env = "KESTREL_TOKEN")]
    token: Option<String>,

    /// Friendly display name for this device
    #[arg(long, env = "KESTREL_NAME")]
    name: Option<String>,

    /// Run in Quick One-Time Support mode (zero persistence, 6-digit pairing code)
    #[arg(long)]
    quick_support: bool,

    /// Custom path for persistent Ed25519 identity JSON
    #[arg(long, env = "KESTREL_IDENTITY_PATH")]
    identity: Option<PathBuf>,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "kestrel_agent=info".into()),
        )
        .init();

    let cli = Cli::parse();
    let device_name = cli
        .name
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
        server_ws_url: cli.server,
        enroll_token: cli.token,
        device_name,
        access_mode,
        capabilities,
        pairing_code,
        identity_path: cli.identity,
    };

    let (control, disconnect_rx, chat_out_rx) = create_control(&config, &identity);
    run_agent(config, identity, control, disconnect_rx, chat_out_rx).await
}
