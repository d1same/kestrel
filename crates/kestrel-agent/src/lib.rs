pub mod audio;
pub mod capture;
pub mod diagnostics;
pub mod files;
pub mod input;
pub mod privacy;
pub mod shell;
pub mod tray;
pub mod updater;
pub mod video_hw;

use anyhow::Result;
use chrono::Utc;
use directories::ProjectDirs;
use futures_util::{SinkExt, StreamExt};
use kestrel_crypto::{
    constant_time_str_eq, generate_pairing_code, handshake_transcript, DeviceIdentity,
    EphemeralKeyPair, SessionCipher,
};
use kestrel_proto::{
    AccessMode, Capabilities, ChannelId, DeviceOs, DeviceTelemetry, E2eePayload, SignalMessage,
    PROTOCOL_VERSION,
};
use std::collections::HashMap;
use std::net::UdpSocket;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use sysinfo::{Networks, System};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use tracing::{error, info, warn};

#[derive(Debug, Clone)]
pub enum AgentOutbound {
    Signal(SignalMessage),
    Binary(Vec<u8>),
    Ping(Vec<u8>),
    Pong(Vec<u8>),
}

#[derive(Debug, Clone)]
pub struct AgentConfig {
    pub server_ws_url: String,
    pub enroll_token: Option<String>,
    pub device_name: String,
    pub access_mode: AccessMode,
    pub capabilities: Capabilities,
    pub pairing_code: Option<String>,
    pub identity_path: Option<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct AgentRuntimeStatus {
    pub connected: bool,
    pub device_id: String,
    pub pairing_code: Option<String>,
    pub active_controller: Option<String>,
    pub status_text: String,
    pub chat_messages: Vec<(String, String)>,
}

#[derive(Clone)]
pub struct AgentControl {
    pub capabilities: Arc<Mutex<Capabilities>>,
    pub status: Arc<Mutex<AgentRuntimeStatus>>,
    pub live_config: Arc<Mutex<AgentConfig>>,
    pub paused: Arc<AtomicBool>,
    pub disconnect_tx: watch::Sender<bool>,
    pub reload_tx: watch::Sender<u64>,
    pub update_check_tx: watch::Sender<u64>,
    pub chat_out_tx: mpsc::UnboundedSender<String>,
}

impl AgentControl {
    pub fn trigger_panic_disconnect(&self) {
        let _ = self.disconnect_tx.send(true);
    }

    pub fn trigger_reload(&self) {
        let next = self.reload_tx.borrow().wrapping_add(1);
        let _ = self.reload_tx.send(next);
    }

    pub fn trigger_update_check(&self) {
        let next = self.update_check_tx.borrow().wrapping_add(1);
        let _ = self.update_check_tx.send(next);
    }

    pub fn set_paused(&self, paused: bool) {
        self.paused.store(paused, Ordering::Relaxed);
        self.trigger_reload();
    }

    pub fn is_paused(&self) -> bool {
        self.paused.load(Ordering::Relaxed)
    }

    pub fn update_connection_settings(
        &self,
        server_ws_url: String,
        enroll_token: Option<String>,
        device_name: String,
    ) {
        {
            let mut cfg = self.live_config.lock().unwrap();
            cfg.server_ws_url = server_ws_url;
            cfg.enroll_token = enroll_token;
            cfg.device_name = device_name;
        }
        self.paused.store(false, Ordering::Relaxed);
        self.trigger_reload();
    }
}

pub fn init_tls_provider() {
    // Enable Per-Monitor DPI Awareness V2 on Windows so multi-monitor capture & mouse input
    // always use exact physical pixel coordinates across mixed-DPI (e.g. 4K 150% + 1080p 100%) setups.
    #[cfg(target_os = "windows")]
    unsafe {
        let _ = windows_sys::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows_sys::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
    }
    // ring avoids native CMake/NASM build dependencies required by aws-lc-rs on Windows/cross-builds.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
}

pub fn normalize_ws_url(raw: &str) -> String {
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

pub fn ws_url_to_display_http(ws_url: &str) -> String {
    let trimmed = ws_url.trim().trim_end_matches("/ws/agent");
    if trimmed.starts_with("wss://") {
        trimmed.replacen("wss://", "https://", 1)
    } else if trimmed.starts_with("ws://") {
        trimmed.replacen("ws://", "http://", 1)
    } else {
        trimmed.to_string()
    }
}

pub fn current_os() -> DeviceOs {
    #[cfg(target_os = "windows")]
    {
        DeviceOs::Windows
    }
    #[cfg(target_os = "macos")]
    {
        DeviceOs::Macos
    }
    #[cfg(target_os = "linux")]
    {
        DeviceOs::Linux
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        DeviceOs::Other
    }
}

pub fn load_or_create_identity(path: Option<&PathBuf>, ephemeral: bool) -> Result<DeviceIdentity> {
    if ephemeral {
        return Ok(DeviceIdentity::generate());
    }
    let file_path = match path {
        Some(p) => p.clone(),
        None => {
            let dirs = ProjectDirs::from("io", "kestrel", "kestrel-agent")
                .map(|d| d.config_dir().to_path_buf())
                .unwrap_or_else(|| PathBuf::from("."));
            std::fs::create_dir_all(&dirs)?;
            dirs.join("identity.json")
        }
    };
    if let Ok(raw) = std::fs::read_to_string(&file_path) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(sec) = v.get("secret_b64").and_then(|s| s.as_str()) {
                if let Ok(id) = DeviceIdentity::from_secret_b64(sec) {
                    return Ok(id);
                }
            }
        }
    }
    let id = DeviceIdentity::generate();
    if let Some(parent) = file_path.parent() {
        std::fs::create_dir_all(parent)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let payload = serde_json::json!({
        "device_id": id.device_id(),
        "public_key_b64": id.public_key_b64(),
        "secret_b64": id.secret_b64(),
    });
    let json_bytes = serde_json::to_string_pretty(&payload)?;
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o600)
            .open(&file_path)?;
        f.write_all(json_bytes.as_bytes())?;
    }
    #[cfg(not(unix))]
    {
        std::fs::write(&file_path, json_bytes)?;
    }
    Ok(id)
}

fn collect_telemetry(sys: &mut System, include_preview: bool) -> DeviceTelemetry {
    sys.refresh_cpu_usage();
    sys.refresh_memory();
    let cpu = sys.global_cpu_usage();
    let ram_used = sys.used_memory() / (1024 * 1024);
    let ram_total = sys.total_memory() / (1024 * 1024);
    let uptime = System::uptime();
    let networks = Networks::new_with_refreshed_list();
    let macs: Vec<String> = networks
        .values()
        .map(|n| n.mac_address().to_string())
        .filter(|m| m != "00:00:00:00:00:00")
        .collect();
    let preview = if include_preview {
        capture::capture_thumbnail_b64()
    } else {
        None
    };
    DeviceTelemetry {
        cpu_percent: (cpu * 10.0).round() / 10.0,
        ram_used_mb: ram_used,
        ram_total_mb: ram_total,
        uptime_secs: uptime,
        monitors: capture::list_monitors(),
        mac_addresses: macs,
        preview_jpeg_b64: preview,
    }
}

fn send_wol_local(mac_str: &str) {
    let parts: Result<Vec<u8>, _> = mac_str
        .split([':', '-'])
        .filter(|s| !s.is_empty())
        .map(|b| u8::from_str_radix(b, 16))
        .collect();
    let Ok(parts) = parts else { return };
    if parts.len() != 6 {
        return;
    }
    let mut packet = [0xFFu8; 102];
    for i in 0..16 {
        packet[6 + i * 6..12 + i * 6].copy_from_slice(&parts);
    }
    if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
        let _ = sock.set_broadcast(true);
        let _ = sock.send_to(&packet, "255.255.255.255:9");
    }
}

struct PeerSession {
    session_id: String,
    controller_name: String,
    cipher: Arc<Mutex<SessionCipher>>,
    granted_caps: Arc<Mutex<Capabilities>>,
    stream_cfg: Arc<Mutex<StreamSettings>>,
    stop_tx: watch::Sender<bool>,
    audio_stop_tx: Arc<Mutex<Option<watch::Sender<bool>>>>,
    privacy: privacy::PrivacyController,
    last_clipboard: Arc<Mutex<String>>,
}

#[derive(Clone)]
struct StreamSettings {
    monitor_id: u32,
    fps: u8,
    quality: u8,
    scale: f32,
    paused: bool,
    lossless_sharpen: bool,
    native_res: bool,
    prefer_hw_h264: bool,
    audio_enabled: bool,
    force_keyframe: bool,
}

impl Default for StreamSettings {
    fn default() -> Self {
        Self {
            monitor_id: 0,
            fps: 24,
            quality: 78,
            scale: 1.0,
            paused: false,
            lossless_sharpen: true,
            native_res: true,
            prefer_hw_h264: false,
            audio_enabled: false,
            force_keyframe: true,
        }
    }
}

pub fn create_control(
    config: &AgentConfig,
    identity: &DeviceIdentity,
) -> (
    AgentControl,
    watch::Receiver<bool>,
    mpsc::UnboundedReceiver<String>,
) {
    let (disconnect_tx, disconnect_rx) = watch::channel(false);
    let (reload_tx, _reload_rx) = watch::channel(0u64);
    let (update_check_tx, _update_check_rx) = watch::channel(0u64);
    let (chat_out_tx, chat_out_rx) = mpsc::unbounded_channel();
    let control = AgentControl {
        capabilities: Arc::new(Mutex::new(config.capabilities)),
        status: Arc::new(Mutex::new(AgentRuntimeStatus {
            connected: false,
            device_id: identity.device_id(),
            pairing_code: config.pairing_code.clone(),
            active_controller: None,
            status_text: "Connecting to Kestrel relay...".into(),
            chat_messages: Vec::new(),
        })),
        live_config: Arc::new(Mutex::new(config.clone())),
        paused: Arc::new(AtomicBool::new(false)),
        disconnect_tx,
        reload_tx,
        update_check_tx,
        chat_out_tx,
    };
    (control, disconnect_rx, chat_out_rx)
}

pub async fn run_agent(
    mut config: AgentConfig,
    identity: DeviceIdentity,
    control: AgentControl,
    mut disconnect_rx: watch::Receiver<bool>,
    mut chat_out_rx: mpsc::UnboundedReceiver<String>,
) -> Result<()> {
    init_tls_provider();
    updater::cleanup_old_binary();

    if config.access_mode == AccessMode::QuickOneTime && config.pairing_code.is_none() {
        let code = generate_pairing_code();
        config.pairing_code = Some(code.clone());
        control.status.lock().unwrap().pairing_code = Some(code);
    }
    *control.live_config.lock().unwrap() = config.clone();
    let mut reload_rx = control.reload_tx.subscribe();

    if config.access_mode == AccessMode::Permanent
        && std::env::var("KESTREL_NO_AUTO_UPDATE").is_err()
    {
        updater::spawn_auto_updater(control.clone());
    }

    let mut backoff_secs = 1u64;
    loop {
        if *disconnect_rx.borrow() {
            info!("agent stopped by disconnect signal");
            break;
        }
        config = control.live_config.lock().unwrap().clone();

        if control.is_paused() {
            {
                let mut st = control.status.lock().unwrap();
                st.connected = false;
                st.active_controller = None;
                st.status_text = "Paused (local privacy lock)".into();
            }
            tokio::select! {
                _ = reload_rx.changed() => {}
                _ = disconnect_rx.changed() => {
                    if *disconnect_rx.borrow() {
                        break;
                    }
                }
            }
            backoff_secs = 1;
            continue;
        }

        match run_connection_once(
            &config,
            &identity,
            &control,
            &mut disconnect_rx,
            &mut reload_rx,
            &mut chat_out_rx,
        )
        .await
        {
            Ok(should_exit) => {
                backoff_secs = 1;
                if should_exit {
                    break;
                }
            }
            Err(e) => {
                let err_str = e.to_string();
                warn!(error = %err_str, "agent connection interrupted; reconnecting");
                {
                    let mut st = control.status.lock().unwrap();
                    st.connected = false;
                    st.active_controller = None;
                    st.status_text = if err_str.contains("401")
                        || err_str.contains("403")
                        || err_str.contains("302")
                    {
                        "Blocked by proxy auth (bypass /ws/agent in Pangolin)".into()
                    } else {
                        format!("Reconnecting in {}s...", backoff_secs)
                    };
                }
            }
        }
        if config.access_mode == AccessMode::QuickOneTime && *disconnect_rx.borrow() {
            break;
        }
        if control.is_paused() {
            continue;
        }
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(backoff_secs)) => {}
            _ = reload_rx.changed() => {
                backoff_secs = 1;
                continue;
            }
            _ = disconnect_rx.changed() => {
                if *disconnect_rx.borrow() {
                    break;
                }
            }
        }
        backoff_secs = (backoff_secs * 2).min(15);
    }
    Ok(())
}

async fn run_connection_once(
    config: &AgentConfig,
    identity: &DeviceIdentity,
    control: &AgentControl,
    disconnect_rx: &mut watch::Receiver<bool>,
    reload_rx: &mut watch::Receiver<u64>,
    chat_out_rx: &mut mpsc::UnboundedReceiver<String>,
) -> Result<bool> {
    let (ws_stream, _) = connect_async(&config.server_ws_url).await?;
    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<AgentOutbound>();
    let pending_video = Arc::new(AtomicUsize::new(0));
    let writer_pending_video = Arc::clone(&pending_video);

    let mut writer = tokio::spawn(async move {
        while let Some(out) = out_rx.recv().await {
            let res = match out {
                AgentOutbound::Signal(msg) => match serde_json::to_string(&msg) {
                    Ok(text) => ws_tx.send(Message::Text(text.into())).await,
                    Err(_) => continue,
                },
                AgentOutbound::Binary(bin) => {
                    let r = ws_tx.send(Message::Binary(bin.into())).await;
                    let mut cur = writer_pending_video.load(Ordering::SeqCst);
                    while cur > 0 {
                        match writer_pending_video.compare_exchange_weak(
                            cur,
                            cur - 1,
                            Ordering::SeqCst,
                            Ordering::Relaxed,
                        ) {
                            Ok(_) => break,
                            Err(actual) => cur = actual,
                        }
                    }
                    r
                }
                AgentOutbound::Ping(data) => ws_tx.send(Message::Ping(data.into())).await,
                AgentOutbound::Pong(data) => ws_tx.send(Message::Pong(data.into())).await,
            };
            if res.is_err() {
                break;
            }
        }
    });

    let device_id = identity.device_id();
    let timestamp = Utc::now().timestamp();
    let sign_msg = format!("{}|{}", device_id, timestamp);
    let signature_b64 = identity.sign_b64(sign_msg.as_bytes());
    let caps = *control.capabilities.lock().unwrap();

    let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::AgentHello {
        protocol_version: PROTOCOL_VERSION,
        device_id: device_id.clone(),
        name: config.device_name.clone(),
        os: current_os(),
        os_version: System::long_os_version().unwrap_or_else(|| "Unknown OS".into()),
        arch: std::env::consts::ARCH.to_string(),
        public_key_b64: identity.public_key_b64(),
        access_mode: config.access_mode,
        enroll_token: config.enroll_token.clone(),
        pairing_code: config.pairing_code.clone(),
        capabilities: caps,
        timestamp,
        signature_b64,
    }));

    let sys = Arc::new(Mutex::new(System::new_all()));
    let mut heartbeat_tick = tokio::time::interval(Duration::from_secs(8));
    let mut keepalive_tick = tokio::time::interval(Duration::from_secs(15));
    keepalive_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_server_activity = Instant::now();
    let mut ping_nonce = 0u64;
    let mut heartbeat_count = 0u64;

    let mut sessions: HashMap<String, PeerSession> = HashMap::new();
    let input_ctrl = input::InputController::new();
    let file_mgr = Arc::new(Mutex::new(files::FileManager::new()));
    let shell_mgr = Arc::new(Mutex::new(shell::ShellManager::new()));

    let mut local_pairing_code = config.pairing_code.clone();
    let local_pairing_expires_at = Instant::now() + Duration::from_secs(10 * 60);
    let mut local_pairing_attempts: u8 = 0;

    let mut should_exit = false;

    loop {
        tokio::select! {
            _ = &mut writer => {
                warn!("agent websocket writer exited; reconnecting");
                break;
            }

            _ = keepalive_tick.tick() => {
                // Detect half-open/dead TCP sockets behind NAT, Pangolin, or OS sleep/wake
                if last_server_activity.elapsed() > Duration::from_secs(45) {
                    warn!("no pong/activity from server for >45s; reconnecting");
                    break;
                }
                ping_nonce = ping_nonce.wrapping_add(1);
                let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::Ping { nonce: ping_nonce }));
                let _ = out_tx.send(AgentOutbound::Ping(ping_nonce.to_be_bytes().to_vec()));
            }

            _ = reload_rx.changed() => {
                for (sid, sess) in sessions.drain() {
                    let _ = sess.stop_tx.send(true);
                    let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::SessionClose {
                        session_id: sid,
                        reason: if control.is_paused() {
                            "host user paused remote access".into()
                        } else {
                            "agent settings updated; reconnecting".into()
                        },
                    }));
                }
                break;
            }

            _ = disconnect_rx.changed() => {
                if *disconnect_rx.borrow() {
                    for (sid, sess) in sessions.drain() {
                        let _ = sess.stop_tx.send(true);
                        let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::SessionClose {
                            session_id: sid,
                            reason: "host user clicked Instant Disconnect & Revoke".into(),
                        }));
                    }
                    should_exit = true;
                    break;
                }
            }

            Some(chat_text) = chat_out_rx.recv() => {
                let payload = E2eePayload::ChatMessage {
                    sender: config.device_name.clone(),
                    text: chat_text.clone(),
                    timestamp: Utc::now().timestamp(),
                };
                if let Ok(bytes) = serde_json::to_vec(&payload) {
                    for sess in sessions.values() {
                        if let Ok((seq, ct_b64)) = sess.cipher.lock().unwrap().encrypt_b64(ChannelId::Chat as u8, &bytes) {
                            let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::RelayCiphertext {
                                session_id: sess.session_id.clone(),
                                channel: ChannelId::Chat as u8,
                                seq,
                                ciphertext_b64: ct_b64,
                            }));
                        }
                    }
                }
                control.status.lock().unwrap().chat_messages.push(("You".into(), chat_text));
            }

            _ = heartbeat_tick.tick() => {
                heartbeat_count += 1;
                let live_caps = *control.capabilities.lock().unwrap();
                // Skip preview thumbnails during active remote sessions so heartbeats never contend with
                // CAPTURE_LOCK, and offload telemetry collection off the WebSocket input/control loop!
                let include_preview = sessions.is_empty()
                    && live_caps.view_screen
                    && config.access_mode == AccessMode::Permanent
                    && (heartbeat_count == 1 || heartbeat_count % 3 == 0);
                let sys_bg = Arc::clone(&sys);
                let out_bg = out_tx.clone();
                let dev_id_bg = device_id.clone();
                tokio::task::spawn_blocking(move || {
                    let telemetry = {
                        let mut guard = sys_bg.lock().unwrap();
                        collect_telemetry(&mut guard, include_preview)
                    };
                    let _ = out_bg.send(AgentOutbound::Signal(SignalMessage::AgentHeartbeat {
                        device_id: dev_id_bg,
                        telemetry,
                        capabilities: live_caps,
                    }));
                });
            }

            maybe_frame = ws_rx.next() => {
                let Some(Ok(frame)) = maybe_frame else { break };
                last_server_activity = Instant::now();
                let text = match frame {
                    Message::Text(t) => t.to_string(),
                    Message::Ping(p) => {
                        let _ = out_tx.send(AgentOutbound::Pong(p.to_vec()));
                        continue;
                    }
                    Message::Pong(_) => continue,
                    Message::Close(_) => break,
                    _ => continue,
                };
                let Ok(msg) = serde_json::from_str::<SignalMessage>(&text) else {
                    continue;
                };

                match msg {
                    SignalMessage::AgentRegistered { .. } => {
                        info!(device_id = %device_id, "registered with Kestrel server");
                        {
                            let mut st = control.status.lock().unwrap();
                            st.connected = true;
                            st.status_text = "Encrypted & Ready (0 open ports)".into();
                        }
                        let live_caps = *control.capabilities.lock().unwrap();
                        let include_preview =
                            live_caps.view_screen && config.access_mode == AccessMode::Permanent;
                        let sys_bg = Arc::clone(&sys);
                        let out_bg = out_tx.clone();
                        let dev_id_bg = device_id.clone();
                        tokio::task::spawn_blocking(move || {
                            let telemetry = {
                                let mut guard = sys_bg.lock().unwrap();
                                collect_telemetry(&mut guard, include_preview)
                            };
                            let _ = out_bg.send(AgentOutbound::Signal(SignalMessage::AgentHeartbeat {
                                device_id: dev_id_bg,
                                telemetry,
                                capabilities: live_caps,
                            }));
                        });
                    }

                    SignalMessage::WakeOnLan { mac_address } => {
                        info!(mac = %mac_address, "broadcasting LAN Wake-on-LAN magic packet");
                        send_wol_local(&mac_address);
                    }

                    SignalMessage::SessionRequest {
                        session_id,
                        controller_name,
                        client_eph_pub_b64,
                        requested_caps,
                        pairing_code: req_pairing_code,
                        ..
                    } => {
                        // Local host-side enforcement of Quick-Support 6-digit pairing code (defends against compromised relay!)
                        if config.access_mode == AccessMode::QuickOneTime {
                            if Instant::now() > local_pairing_expires_at {
                                local_pairing_code = None;
                            }
                            let Some(ref expected) = local_pairing_code else {
                                let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::SessionReject {
                                    session_id,
                                    reason: "host pairing code expired or already used".into(),
                                }));
                                continue;
                            };
                            let provided = req_pairing_code
                                .as_deref()
                                .unwrap_or("")
                                .replace([' ', '-'], "");
                            if !constant_time_str_eq(&provided, expected) {
                                local_pairing_attempts = local_pairing_attempts.saturating_add(1);
                                if local_pairing_attempts >= 5 {
                                    local_pairing_code = None;
                                }
                                let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::SessionReject {
                                    session_id,
                                    reason: "invalid 6-digit host pairing code".into(),
                                }));
                                continue;
                            }
                            // Consume single-use pairing code locally
                            local_pairing_code = None;
                        }

                        if sessions.contains_key(&session_id) {
                            let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::SessionReject {
                                session_id,
                                reason: "duplicate session_id rejected".into(),
                            }));
                            continue;
                        }

                        let allowed_caps = *control.capabilities.lock().unwrap();
                        let granted_caps = requested_caps.intersect(allowed_caps);

                        let host_eph = EphemeralKeyPair::generate();
                        let host_eph_pub_b64 = host_eph.public_b64();
                        let transcript = handshake_transcript(
                            &session_id,
                            &client_eph_pub_b64,
                            &host_eph_pub_b64,
                            granted_caps,
                        );
                        let transcript_sig_b64 = identity.sign_b64(&transcript);

                        let Ok(cipher) = host_eph.derive_session(&client_eph_pub_b64, &session_id, true) else {
                            let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::SessionReject {
                                session_id,
                                reason: "E2EE key derivation failed".into(),
                            }));
                            continue;
                        };

                        let cipher = Arc::new(Mutex::new(cipher));
                        let granted_arc = Arc::new(Mutex::new(granted_caps));
                        let stream_cfg = Arc::new(Mutex::new(StreamSettings::default()));
                        let last_clipboard = Arc::new(Mutex::new(String::new()));
                        let (stop_tx, stop_rx) = watch::channel(false);

                        let monitors = capture::list_monitors();
                        let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::SessionAccept {
                            session_id: session_id.clone(),
                            host_eph_pub_b64,
                            host_identity_pub_b64: identity.public_key_b64(),
                            transcript_sig_b64,
                            granted_caps,
                            monitors,
                        }));

                        if granted_caps.view_screen {
                            spawn_video_streamer(
                                session_id.clone(),
                                Arc::clone(&cipher),
                                Arc::clone(&stream_cfg),
                                Arc::clone(&granted_arc),
                                Arc::clone(&control.capabilities),
                                Arc::clone(&pending_video),
                                out_tx.clone(),
                                stop_rx.clone(),
                            );
                        }

                        if granted_caps.clipboard {
                            spawn_clipboard_watcher(
                                session_id.clone(),
                                Arc::clone(&cipher),
                                Arc::clone(&granted_arc),
                                Arc::clone(&control.capabilities),
                                Arc::clone(&last_clipboard),
                                out_tx.clone(),
                                stop_rx,
                            );
                        }

                        {
                            let mut st = control.status.lock().unwrap();
                            st.active_controller = Some(controller_name.clone());
                            st.status_text = format!("Active E2EE Session: {}", controller_name);
                        }

                        sessions.insert(
                            session_id.clone(),
                            PeerSession {
                                session_id,
                                controller_name,
                                cipher,
                                granted_caps: granted_arc,
                                stream_cfg,
                                stop_tx,
                                audio_stop_tx: Arc::new(Mutex::new(None)),
                                privacy: privacy::PrivacyController::new(),
                                last_clipboard,
                            },
                        );
                    }

                    SignalMessage::RelayCiphertext {
                        session_id,
                        channel,
                        seq,
                        ciphertext_b64,
                    } => {
                        let Some(sess) = sessions.get(&session_id) else {
                            continue;
                        };
                        let plaintext = {
                            let mut c = sess.cipher.lock().unwrap();
                            c.decrypt_b64(channel, seq, &ciphertext_b64)
                        };
                        let Ok(pt) = plaintext else {
                            warn!(session_id = %session_id, "dropped invalid/tampered E2EE frame");
                            continue;
                        };
                        let Ok(payload) = serde_json::from_slice::<E2eePayload>(&pt) else {
                            continue;
                        };
                        let granted = *sess.granted_caps.lock().unwrap();
                        let live_host_caps = *control.capabilities.lock().unwrap();
                        let effective = granted.intersect(live_host_caps);

                        handle_e2ee_payload(
                            &session_id,
                            payload,
                            effective,
                            sess,
                            &input_ctrl,
                            &file_mgr,
                            &shell_mgr,
                            &out_tx,
                            control,
                        );
                    }

                    SignalMessage::SessionClose { session_id, .. } => {
                        if let Some(sess) = sessions.remove(&session_id) {
                            let _ = sess.stop_tx.send(true);
                            if let Some(atx) = sess.audio_stop_tx.lock().unwrap().take() {
                                let _ = atx.send(true);
                            }
                            info!(controller = %sess.controller_name, "session closed");
                        }
                        if sessions.is_empty() {
                            let mut st = control.status.lock().unwrap();
                            st.active_controller = None;
                            st.status_text = "Encrypted & Ready (0 open ports)".into();
                        }
                    }

                    SignalMessage::Error { message } => {
                        error!(msg = %message, "server returned error");
                        control.status.lock().unwrap().status_text = format!("Error: {}", message);
                        break;
                    }

                    _ => {}
                }
            }
        }
    }

    for (_, sess) in sessions.drain() {
        let _ = sess.stop_tx.send(true);
    }
    writer.abort();
    Ok(should_exit)
}

fn send_encrypted_payload(
    session_id: &str,
    channel: ChannelId,
    payload: &E2eePayload,
    cipher: &Arc<Mutex<SessionCipher>>,
    out_tx: &mpsc::UnboundedSender<AgentOutbound>,
) {
    if let Ok(bytes) = serde_json::to_vec(payload) {
        if let Ok((seq, ct_b64)) = cipher.lock().unwrap().encrypt_b64(channel as u8, &bytes) {
            let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::RelayCiphertext {
                session_id: session_id.to_string(),
                channel: channel as u8,
                seq,
                ciphertext_b64: ct_b64,
            }));
        }
    }
}

/// Encrypt and transmit a raw binary E2EE video frame (ZERO Base64, ZERO JSON overhead).
/// Increments `pending_video` ONLY when the binary packet is actually queued on `out_tx`.
#[allow(clippy::too_many_arguments)]
fn send_binary_video_frame(
    session_id: &str,
    frame_id: u64,
    monitor_id: u32,
    width: u32,
    height: u32,
    codec_byte: u8,
    bytes: &[u8],
    is_keyframe: bool,
    is_lossless_sharpen: bool,
    capture_ms: u16,
    cipher: &Arc<Mutex<SessionCipher>>,
    pending_video: &Arc<AtomicUsize>,
    out_tx: &mpsc::UnboundedSender<AgentOutbound>,
) -> bool {
    let mut pt = Vec::with_capacity(24 + bytes.len());
    pt.extend_from_slice(&frame_id.to_be_bytes());
    pt.extend_from_slice(&monitor_id.to_be_bytes());
    pt.extend_from_slice(&width.to_be_bytes());
    pt.extend_from_slice(&height.to_be_bytes());
    pt.push(codec_byte);
    let flags = if is_keyframe { 0x01u8 } else { 0 }
        | if is_lossless_sharpen { 0x02u8 } else { 0 };
    pt.push(flags);
    pt.extend_from_slice(&capture_ms.to_be_bytes());
    pt.extend_from_slice(bytes);

    let Ok((seq, ct)) = cipher
        .lock()
        .unwrap()
        .encrypt(ChannelId::Video as u8, &pt)
    else {
        return false;
    };

    let sid_bytes = session_id.as_bytes();
    if sid_bytes.len() > 255 {
        return false;
    }
    let mut pkt = Vec::with_capacity(2 + sid_bytes.len() + 1 + 8 + ct.len());
    pkt.push(0x4B); // 'K' binary frame magic
    pkt.push(sid_bytes.len() as u8);
    pkt.extend_from_slice(sid_bytes);
    pkt.push(ChannelId::Video as u8);
    pkt.extend_from_slice(&seq.to_be_bytes());
    pkt.extend_from_slice(&ct);

    pending_video.fetch_add(1, Ordering::SeqCst);
    if out_tx.send(AgentOutbound::Binary(pkt)).is_err() {
        pending_video.fetch_sub(1, Ordering::SeqCst);
        return false;
    }
    true
}

/// Lightweight host-to-client clipboard watcher (runs only during an active session).
/// Polls every 600ms and sends E2EE `ClipboardSync` when the remote host's clipboard text changes.
fn spawn_clipboard_watcher(
    session_id: String,
    cipher: Arc<Mutex<SessionCipher>>,
    granted_caps: Arc<Mutex<Capabilities>>,
    live_host_caps: Arc<Mutex<Capabilities>>,
    last_clipboard: Arc<Mutex<String>>,
    out_tx: mpsc::UnboundedSender<AgentOutbound>,
    stop_rx: watch::Receiver<bool>,
) {
    std::thread::spawn(move || {
        if let Ok(mut cb) = arboard::Clipboard::new() {
            if let Ok(initial) = cb.get_text() {
                *last_clipboard.lock().unwrap() = initial;
            }
        }
        while !*stop_rx.borrow() {
            std::thread::sleep(Duration::from_millis(600));
            if *stop_rx.borrow() {
                break;
            }
            let eff = granted_caps
                .lock()
                .unwrap()
                .intersect(*live_host_caps.lock().unwrap());
            if !eff.clipboard {
                continue;
            }
            if let Ok(mut cb) = arboard::Clipboard::new() {
                if let Ok(text) = cb.get_text() {
                    if text.is_empty() || text.len() > 256 * 1024 {
                        continue;
                    }
                    let mut last = last_clipboard.lock().unwrap();
                    if *last != text {
                        *last = text.clone();
                        drop(last);
                        let payload = E2eePayload::ClipboardSync { text };
                        send_encrypted_payload(
                            &session_id,
                            ChannelId::Clipboard,
                            &payload,
                            &cipher,
                            &out_tx,
                        );
                    }
                }
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn spawn_video_streamer(
    session_id: String,
    cipher: Arc<Mutex<SessionCipher>>,
    stream_cfg: Arc<Mutex<StreamSettings>>,
    granted_caps: Arc<Mutex<Capabilities>>,
    live_host_caps: Arc<Mutex<Capabilities>>,
    pending_video: Arc<AtomicUsize>,
    out_tx: mpsc::UnboundedSender<AgentOutbound>,
    stop_rx: watch::Receiver<bool>,
) {
    std::thread::spawn(move || {
        let mut frame_id = 0u64;
        let mut prev_frame: Option<(u32, u32, Vec<u8>)> = None;
        let mut pending_sharpen_rect: Option<capture::DirtyRect> = None;
        let mut last_change_at = Instant::now();
        let mut sharpened_current = false;
        let mut motion_streak: u32 = 0;
        // Lazily probe H.264 hardware encoders ONLY when an H.264 preset is requested (zero startup delay on Tile-Delta!)
        let mut hw_candidates: Option<Vec<video_hw::HwEncoderKind>> = None;
        let mut hw_candidate_idx: usize = 0;
        let mut hw_enc: Option<video_hw::H264StreamEncoder> = None;
        let mut hw_empty_streak: u32 = 0;

        while !*stop_rx.borrow() {
            let eff = granted_caps
                .lock()
                .unwrap()
                .intersect(*live_host_caps.lock().unwrap());
            let cfg = stream_cfg.lock().unwrap().clone();
            let interval_ms = (1000u64 / cfg.fps.clamp(2, 60) as u64).max(16);

            // Live consent revocation: immediately stop capturing/streaming if view_screen is unchecked!
            if cfg.paused || !eff.view_screen {
                std::thread::sleep(Duration::from_millis(120));
                continue;
            }

            // Real-time backpressure: never pile up stale frames when TCP/relay is busy!
            if pending_video.load(Ordering::Relaxed) >= 3 {
                std::thread::sleep(Duration::from_millis(6));
                continue;
            }

            let max_w = if cfg.native_res { None } else { Some(1920) };
            let t0 = Instant::now();
            match capture::capture_monitor_raw(cfg.monitor_id, cfg.scale, max_w) {
                Ok(raw) => {
                    let force = {
                        let mut lock = stream_cfg.lock().unwrap();
                        let f = lock.force_keyframe;
                        lock.force_keyframe = false;
                        f
                    };

                    if force {
                        // Force a fresh full keyframe (both for Tile-Delta AND for H.264 IDR!)
                        prev_frame = None;
                        hw_enc = None;
                    }

                    // Determine exact changed 64x64 tiles against previous frame (<0.5ms SIMD memcmp!)
                    let total_pixels = (raw.width as u64) * (raw.height as u64);
                    let (dirty_rects, dirty_pixels) = match prev_frame {
                        Some((pw, ph, ref prev_rgb)) if pw == raw.width && ph == raw.height => {
                            capture::find_dirty_rects(prev_rgb, raw.rgb.as_raw(), raw.width, raw.height)
                        }
                        _ => (
                            vec![capture::DirtyRect {
                                x: 0,
                                y: 0,
                                w: raw.width,
                                h: raw.height,
                            }],
                            total_pixels,
                        ),
                    };
                    let changed = dirty_pixels > 0;

                    if changed || force {
                        last_change_at = Instant::now();
                        sharpened_current = false;
                        motion_streak = motion_streak.saturating_add(1);

                        let mut sent_h264 = false;
                        if cfg.prefer_hw_h264 {
                            let candidates = hw_candidates.get_or_insert_with(|| {
                                let found = video_hw::detect_hw_encoders();
                                if let Some(kind) = found.first() {
                                    info!(encoder = %kind.label(), candidates = found.len(), "verified hardware/zero-latency H.264 encoder ready");
                                }
                                found
                            });
                            if let Some(&kind) = candidates.get(hw_candidate_idx) {
                                let even_w = (raw.width & !1).max(32);
                                let even_h = (raw.height & !1).max(32);
                                if raw.width == even_w && raw.height == even_h {
                                    let need_spawn = match hw_enc {
                                        Some(ref e) => e.width != even_w || e.height != even_h,
                                        None => true,
                                    };
                                    if need_spawn {
                                        hw_empty_streak = 0;
                                        let kbps = if cfg.quality >= 85 { 14_000 } else { 8_000 };
                                        match video_hw::H264StreamEncoder::spawn(
                                            even_w, even_h, cfg.fps, kbps, kind,
                                        ) {
                                            Ok(enc) => hw_enc = Some(enc),
                                            Err(e) => {
                                                warn!(encoder = %kind.label(), error = %e, "H.264 encoder failed to start; trying next fallback");
                                                hw_enc = None;
                                                hw_candidate_idx += 1;
                                            }
                                        }
                                    }
                                    if let Some(ref mut enc) = hw_enc {
                                        match enc.push_rgb_frame(raw.rgb.as_raw()) {
                                            Ok(units) => {
                                                if units.is_empty() {
                                                    hw_empty_streak += 1;
                                                    if hw_empty_streak > 15 {
                                                        warn!(encoder = %kind.label(), "H.264 encoder produced no output; advancing fallback");
                                                        hw_enc = None;
                                                        hw_candidate_idx += 1;
                                                    }
                                                } else {
                                                    hw_empty_streak = 0;
                                                }
                                                for u in units {
                                                    frame_id += 1;
                                                    let capture_ms =
                                                        t0.elapsed().as_millis().min(65535) as u16;
                                                    send_binary_video_frame(
                                                        &session_id,
                                                        frame_id,
                                                        cfg.monitor_id,
                                                        even_w,
                                                        even_h,
                                                        3, // H.264 Annex-B for browser WebCodecs
                                                        &u.bytes,
                                                        u.is_keyframe,
                                                        false,
                                                        capture_ms,
                                                        &cipher,
                                                        &pending_video,
                                                        &out_tx,
                                                    );
                                                    sent_h264 = true;
                                                }
                                            }
                                            Err(e) => {
                                                warn!(encoder = %kind.label(), error = %e, "H.264 encoder exited; advancing fallback");
                                                hw_enc = None;
                                                hw_candidate_idx += 1;
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            hw_enc = None;
                        }

                        if !sent_h264 {
                            // Use ultra-fast 64x64 Dirty-Tile Delta when <= 55% of screen changed
                            // (typical desktop/office/photo editing: 3-30 KB & 1-4ms encode vs 500 KB!)
                            let use_tile_delta = prev_frame.is_some()
                                && !force
                                && !dirty_rects.is_empty()
                                && dirty_pixels * 100 <= total_pixels * 55;

                            let effective_q = if !use_tile_delta && motion_streak >= 3 && cfg.quality > 62 {
                                (cfg.quality - 14).max(56)
                            } else {
                                cfg.quality
                            };

                            let encoded_res = if use_tile_delta {
                                capture::encode_tile_delta(&raw, &dirty_rects, effective_q, false)
                            } else {
                                capture::encode_jpeg(&raw, effective_q)
                            };

                            if let Ok(encoded) = encoded_res {
                                frame_id += 1;
                                let capture_ms = t0.elapsed().as_millis().min(65535) as u16;
                                send_binary_video_frame(
                                    &session_id,
                                    frame_id,
                                    cfg.monitor_id,
                                    encoded.width,
                                    encoded.height,
                                    encoded.codec_byte,
                                    &encoded.bytes,
                                    !use_tile_delta,
                                    false,
                                    capture_ms,
                                    &cipher,
                                    &pending_video,
                                    &out_tx,
                                );
                            }

                            // Accumulate dirty bounding box for tiny lossless 4:4:4 sharpen patch on idle
                            if let Some(frame_dirty_box) =
                                dirty_rects.iter().copied().reduce(capture::DirtyRect::union)
                            {
                                pending_sharpen_rect = Some(match pending_sharpen_rect {
                                    Some(acc) => acc.union(frame_dirty_box),
                                    None => frame_dirty_box,
                                });
                            }
                        }

                        // Save reference RGB frame for next tick's 64x64 dirty-tile comparison
                        prev_frame = Some((raw.width, raw.height, raw.rgb.into_raw()));
                    } else if motion_streak > 0 {
                        // Motion just paused -> reset streak and send crisp full-quality frame if we stepped down
                        let was_fast_motion =
                            motion_streak >= 3 && cfg.quality > 62 && !cfg.prefer_hw_h264;
                        motion_streak = 0;
                        if was_fast_motion && pending_video.load(Ordering::Relaxed) == 0 {
                            if let Ok(encoded) = capture::encode_jpeg(&raw, cfg.quality) {
                                frame_id += 1;
                                let capture_ms = t0.elapsed().as_millis().min(65535) as u16;
                                send_binary_video_frame(
                                    &session_id,
                                    frame_id,
                                    cfg.monitor_id,
                                    encoded.width,
                                    encoded.height,
                                    encoded.codec_byte,
                                    &encoded.bytes,
                                    true,
                                    false,
                                    capture_ms,
                                    &cipher,
                                    &pending_video,
                                    &out_tx,
                                );
                            }
                        }
                    } else if cfg.lossless_sharpen
                        && !cfg.prefer_hw_h264
                        && !sharpened_current
                        && last_change_at.elapsed() >= Duration::from_millis(650)
                        && pending_video.load(Ordering::Relaxed) == 0
                    {
                        // Motion settled -> send pixel-exact lossless 4:4:4 PNG ONLY for the changed region!
                        sharpened_current = true;
                        let sharpen_box = pending_sharpen_rect.take();
                        let encoded_res = match sharpen_box {
                            Some(rect)
                                if (rect.w as u64) * (rect.h as u64) * 100 <= total_pixels * 60 =>
                            {
                                capture::encode_tile_delta(&raw, &[rect], 96, true)
                            }
                            _ => capture::encode_png_lossless(&raw),
                        };
                        if let Ok(encoded) = encoded_res {
                            frame_id += 1;
                            let capture_ms = t0.elapsed().as_millis().min(65535) as u16;
                            send_binary_video_frame(
                                &session_id,
                                frame_id,
                                cfg.monitor_id,
                                encoded.width,
                                encoded.height,
                                encoded.codec_byte,
                                &encoded.bytes,
                                encoded.codec_byte == 1,
                                true,
                                capture_ms,
                                &cipher,
                                &pending_video,
                                &out_tx,
                            );
                        }
                    }
                }
                Err(e) => {
                    warn!(error = %e, "video frame capture failed");
                    std::thread::sleep(Duration::from_millis(250));
                }
            }

            let elapsed = t0.elapsed().as_millis() as u64;
            if elapsed < interval_ms {
                std::thread::sleep(Duration::from_millis(interval_ms - elapsed));
            }
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn handle_e2ee_payload(
    session_id: &str,
    payload: E2eePayload,
    caps: Capabilities,
    sess: &PeerSession,
    input_ctrl: &input::InputController,
    file_mgr: &Arc<Mutex<files::FileManager>>,
    shell_mgr: &Arc<Mutex<shell::ShellManager>>,
    out_tx: &mpsc::UnboundedSender<AgentOutbound>,
    control: &AgentControl,
) {
    match payload {
        E2eePayload::StreamConfig {
            monitor_id,
            fps,
            quality,
            scale,
            paused,
            lossless_sharpen,
            native_res,
            prefer_hw_h264,
            audio_enabled,
        } => {
            let mut cfg = sess.stream_cfg.lock().unwrap();
            cfg.monitor_id = monitor_id;
            cfg.fps = fps.clamp(2, 60);
            cfg.quality = quality.clamp(30, 96);
            cfg.scale = scale.clamp(0.25, 1.0);
            cfg.paused = paused;
            cfg.lossless_sharpen = lossless_sharpen;
            cfg.native_res = native_res;
            cfg.prefer_hw_h264 = prefer_hw_h264;
            cfg.audio_enabled = audio_enabled;
            cfg.force_keyframe = true;

            let mut audio_slot = sess.audio_stop_tx.lock().unwrap();
            if audio_enabled && caps.audio && audio_slot.is_none() {
                let (atx, arx) = watch::channel(false);
                audio::spawn_audio_streamer(
                    session_id.to_string(),
                    Arc::clone(&sess.cipher),
                    out_tx.clone(),
                    arx,
                );
                *audio_slot = Some(atx);
            } else if (!audio_enabled || !caps.audio) && audio_slot.is_some() {
                if let Some(atx) = audio_slot.take() {
                    let _ = atx.send(true);
                }
            }
        }
        E2eePayload::RequestKeyframe => {
            sess.stream_cfg.lock().unwrap().force_keyframe = true;
        }
        E2eePayload::MouseMove { x, y } if caps.input_control => {
            let mon = sess.stream_cfg.lock().unwrap().monitor_id;
            input_ctrl.mouse_move(mon, x, y);
        }
        E2eePayload::MouseButton {
            button,
            pressed,
            x,
            y,
        } if caps.input_control => {
            let mon = sess.stream_cfg.lock().unwrap().monitor_id;
            input_ctrl.mouse_button(mon, button, pressed, x, y);
        }
        E2eePayload::MouseWheel { dx, dy } if caps.input_control => {
            input_ctrl.mouse_wheel(dx, dy);
        }
        E2eePayload::KeyEvent {
            code,
            key,
            pressed,
            ..
        } if caps.input_control => {
            input_ctrl.key_event(&code, &key, pressed);
        }
        E2eePayload::TextInput { text } if caps.input_control => {
            input_ctrl.text_input(&text);
        }
        E2eePayload::PrivacyCurtain { enabled } if caps.privacy_curtain => {
            let msg = sess.privacy.set_curtain(enabled);
            let resp = E2eePayload::PluginMessage {
                plugin_id: "system-inspector".into(),
                action: "action_result".into(),
                payload_json: serde_json::json!({ "ok": true, "message": msg }).to_string(),
            };
            send_encrypted_payload(session_id, ChannelId::Plugin, &resp, &sess.cipher, out_tx);
        }
        E2eePayload::BlockRemoteInput { enabled } if caps.privacy_curtain && caps.input_control => {
            let msg = sess.privacy.set_block_input(enabled);
            let resp = E2eePayload::PluginMessage {
                plugin_id: "system-inspector".into(),
                action: "action_result".into(),
                payload_json: serde_json::json!({ "ok": true, "message": msg }).to_string(),
            };
            send_encrypted_payload(session_id, ChannelId::Plugin, &resp, &sess.cipher, out_tx);
        }
        E2eePayload::SpecialAction { action } if caps.input_control => {
            input_ctrl.special_action(action);
        }
        E2eePayload::ClipboardSync { text } if caps.clipboard => {
            *sess.last_clipboard.lock().unwrap() = text.clone();
            if let Ok(mut cb) = arboard::Clipboard::new() {
                let _ = cb.set_text(text);
            }
        }
        E2eePayload::FileListReq { req_id, path } if caps.file_transfer => {
            let confined = !caps.shell;
            let resp = file_mgr.lock().unwrap().list_dir(req_id, &path, confined);
            send_encrypted_payload(session_id, ChannelId::Files, &resp, &sess.cipher, out_tx);
        }
        E2eePayload::FileDownloadReq { transfer_id, path } if caps.file_transfer => {
            let confined = !caps.shell;
            let mgr = Arc::clone(file_mgr);
            let cipher = Arc::clone(&sess.cipher);
            let tx = out_tx.clone();
            let sid = session_id.to_string();
            std::thread::spawn(move || {
                match mgr
                    .lock()
                    .unwrap()
                    .read_file_chunks(transfer_id.clone(), &path, confined)
                {
                    Ok(chunks) => {
                        for chunk in chunks {
                            send_encrypted_payload(&sid, ChannelId::Files, &chunk, &cipher, &tx);
                        }
                    }
                    Err(e) => {
                        let ack = E2eePayload::FileTransferAck {
                            transfer_id,
                            ok: false,
                            message: e.to_string(),
                        };
                        send_encrypted_payload(&sid, ChannelId::Files, &ack, &cipher, &tx);
                    }
                }
            });
        }
        E2eePayload::FileUploadStart {
            transfer_id,
            dest_dir,
            filename,
            ..
        } if caps.file_transfer => {
            let confined = !caps.shell;
            let ack = file_mgr
                .lock()
                .unwrap()
                .start_upload(transfer_id, &dest_dir, &filename, confined);
            send_encrypted_payload(session_id, ChannelId::Files, &ack, &sess.cipher, out_tx);
        }
        E2eePayload::FileChunk {
            transfer_id,
            data_b64,
            blake3_hex,
            is_last,
            ..
        } if caps.file_transfer => {
            if let Some(ack) = file_mgr.lock().unwrap().write_upload_chunk(
                transfer_id,
                &data_b64,
                blake3_hex.as_deref(),
                is_last,
            ) {
                send_encrypted_payload(session_id, ChannelId::Files, &ack, &sess.cipher, out_tx);
            }
        }
        E2eePayload::ShellOpen {
            shell_id,
            cols,
            rows,
        } if caps.shell => {
            let (sh_tx, mut sh_rx) = mpsc::unbounded_channel::<E2eePayload>();
            if shell_mgr
                .lock()
                .unwrap()
                .open_shell(shell_id.clone(), cols, rows, sh_tx)
                .is_ok()
            {
                let sid = session_id.to_string();
                let cipher = Arc::clone(&sess.cipher);
                let out = out_tx.clone();
                tokio::spawn(async move {
                    while let Some(ev) = sh_rx.recv().await {
                        send_encrypted_payload(&sid, ChannelId::Shell, &ev, &cipher, &out);
                    }
                });
            }
        }
        E2eePayload::ShellInput { shell_id, data_b64 } if caps.shell => {
            shell_mgr.lock().unwrap().write_input(&shell_id, &data_b64);
        }
        E2eePayload::ShellResize {
            shell_id,
            cols,
            rows,
        } if caps.shell => {
            shell_mgr.lock().unwrap().resize(&shell_id, cols, rows);
        }
        E2eePayload::ShellClose { shell_id } if caps.shell => {
            shell_mgr.lock().unwrap().close(&shell_id);
        }
        E2eePayload::ChatMessage { sender, text, .. } => {
            control
                .status
                .lock()
                .unwrap()
                .chat_messages
                .push((sender, text));
        }
        E2eePayload::PluginMessage {
            plugin_id,
            action,
            payload_json,
        } => {
            if plugin_id == "system-inspector" {
                match action.as_str() {
                    "summary" | "full_report" if caps.view_screen || caps.shell => {
                        let sid = session_id.to_string();
                        let cipher = Arc::clone(&sess.cipher);
                        let tx = out_tx.clone();
                        std::thread::spawn(move || {
                            let report = diagnostics::collect_full_report();
                            if let Ok(json) = serde_json::to_string(&report) {
                                let resp = E2eePayload::PluginMessage {
                                    plugin_id: "system-inspector".into(),
                                    action: "full_report_result".into(),
                                    payload_json: json,
                                };
                                send_encrypted_payload(&sid, ChannelId::Plugin, &resp, &cipher, &tx);
                            }
                        });
                    }
                    "kill_process" if caps.shell => {
                        let pid = serde_json::from_str::<serde_json::Value>(&payload_json)
                            .ok()
                            .and_then(|v| v.get("pid").and_then(|p| p.as_u64()))
                            .unwrap_or(0) as u32;
                        let (ok, message) = diagnostics::kill_process_by_pid(pid);
                        let resp = E2eePayload::PluginMessage {
                            plugin_id: "system-inspector".into(),
                            action: "action_result".into(),
                            payload_json: serde_json::json!({ "ok": ok, "message": message })
                                .to_string(),
                        };
                        send_encrypted_payload(session_id, ChannelId::Plugin, &resp, &sess.cipher, out_tx);
                    }
                    "maintenance" if caps.shell => {
                        let cmd = serde_json::from_str::<serde_json::Value>(&payload_json)
                            .ok()
                            .and_then(|v| v.get("cmd").and_then(|c| c.as_str()).map(|s| s.to_string()))
                            .unwrap_or_default();
                        let (ok, message) = diagnostics::run_maintenance_command(&cmd);
                        let resp = E2eePayload::PluginMessage {
                            plugin_id: "system-inspector".into(),
                            action: "action_result".into(),
                            payload_json: serde_json::json!({ "ok": ok, "message": message })
                                .to_string(),
                        };
                        send_encrypted_payload(session_id, ChannelId::Plugin, &resp, &sess.cipher, out_tx);
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
}
