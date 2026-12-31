pub mod audio;
pub mod capture;
pub mod clipboard;
pub mod cursor;
pub mod diagnostics;
pub mod dxgi_capture;
pub mod files;
pub mod headless_display;
pub mod input;
pub mod macos_permissions;
pub mod privacy;
pub mod rmm;
pub mod rmm_extended;
pub mod shell;
pub mod tray;
pub mod updater;
pub mod video_hw;
#[cfg(target_os = "linux")]
pub mod wayland_capture;
#[cfg(target_os = "linux")]
pub mod wayland_input;
pub mod win_service;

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
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};
use sysinfo::{CpuRefreshKind, Disks, MemoryRefreshKind, Networks, RefreshKind, System};
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::{connect_async_with_config, tungstenite::Message};
use tracing::{error, info, warn};

#[derive(Debug, Clone)]
pub enum AgentOutbound {
    Signal(SignalMessage),
    BulkSignal(SignalMessage),
    Binary(Vec<u8>),
    AudioBinary(Vec<u8>),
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
    pub auto_update: bool,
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

#[derive(Debug, Clone)]
pub struct PairingState {
    pub code: Option<String>,
    pub expires_at: Instant,
    pub attempts: u8,
}

#[derive(Clone)]
pub struct AgentControl {
    pub capabilities: Arc<Mutex<Capabilities>>,
    pub status: Arc<Mutex<AgentRuntimeStatus>>,
    pub live_config: Arc<Mutex<AgentConfig>>,
    pub pairing_state: Arc<Mutex<PairingState>>,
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

#[cfg(windows)]
pub fn harden_windows_service_path_acl(path: &std::path::Path, is_dir: bool) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    if !lower.contains("\\programdata\\kestrel") {
        return true;
    }
    let grant_sys = if is_dir { "*S-1-5-18:(OI)(CI)F" } else { "*S-1-5-18:F" };
    let grant_adm = if is_dir { "*S-1-5-32-544:(OI)(CI)F" } else { "*S-1-5-32-544:F" };
    run_windows_icacls(path, &[grant_sys, grant_adm])
}

/// Clipboard staging under `C:\ProgramData\Kestrel\clipboard-staging`: writable only by SYSTEM and
/// Administrators, but readable by the INTERACTIVE logon user so Explorer can paste staged files.
#[cfg(windows)]
pub fn harden_windows_clipboard_staging_acl(path: &std::path::Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    if !lower.contains("\\programdata\\kestrel") {
        return true;
    }
    run_windows_icacls(
        path,
        &[
            "*S-1-5-18:(OI)(CI)F",
            "*S-1-5-32-544:(OI)(CI)F",
            "*S-1-5-4:(OI)(CI)RX",
        ],
    )
}

#[cfg(windows)]
fn run_windows_icacls(path: &std::path::Path, grants: &[&str]) -> bool {
    use std::os::windows::process::CommandExt;
    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    let icacls = std::path::PathBuf::from(sys_root)
        .join("System32")
        .join("icacls.exe");
    let mut cmd = std::process::Command::new(icacls);
    cmd.creation_flags(0x0800_0000)
        .arg(path.as_os_str())
        .args(["/inheritance:r", "/grant:r"])
        .args(grants)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    cmd.status().map(|s| s.success()).unwrap_or(false)
}

fn write_public_device_id_hint(identity_file: &std::path::Path, device_id: &str) {
    let Some(parent) = identity_file.parent() else {
        return;
    };
    let hint_path = parent.join("device-id.txt");
    // Never follow symlinks when writing or chmodding device-id.txt (defends against symlink
    // redirection in shared/root-executed directories such as macOS LoginWindow).
    if let Ok(sm) = std::fs::symlink_metadata(&hint_path) {
        if sm.file_type().is_symlink() {
            return;
        }
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .mode(0o644)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&hint_path)
        {
            let _ = f.write_all(format!("{}\n", device_id).as_bytes());
            let _ = f.set_permissions(std::fs::Permissions::from_mode(0o644));
        }
    }
    #[cfg(not(unix))]
    {
        let _ = std::fs::write(&hint_path, format!("{}\n", device_id));
        // Allow local interactive users read-only access to the non-secret device-id.txt hint
        // so standard-user Desktop Console reliably blocks accidental self-connections!
        #[cfg(windows)]
        {
            let lower = hint_path.to_string_lossy().to_ascii_lowercase();
            if lower.contains("\\programdata\\kestrel") {
                let _ = run_windows_icacls(
                    &hint_path,
                    &[
                        "*S-1-5-18:F",
                        "*S-1-5-32-544:F",
                        "*S-1-5-4:R",
                    ],
                );
            }
        }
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
    if let Some(parent) = file_path.parent() {
        let _ = std::fs::create_dir_all(parent);
        #[cfg(windows)]
        {
            let _ = harden_windows_service_path_acl(parent, true);
        }
    }
    if let Ok(raw) = std::fs::read_to_string(&file_path) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
            if let Some(sec) = v.get("secret_b64").and_then(|s| s.as_str()) {
                if let Ok(id) = DeviceIdentity::from_secret_b64(sec) {
                    // Always enforce strict permissions on pre-existing or installer-migrated identity files!
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        if let Some(parent) = file_path.parent() {
                            // On macOS, /Library/Application Support/Kestrel MUST stay 0755 so the
                            // logged-in Aqua LaunchAgent can traverse to the ACL-granted JSON files.
                            let keep_traversable = cfg!(target_os = "macos")
                                && unsafe { libc::geteuid() } == 0
                                && parent == std::path::Path::new("/Library/Application Support/Kestrel");
                            let mode = if keep_traversable { 0o755 } else { 0o700 };
                            let _ = std::fs::set_permissions(
                                parent,
                                std::fs::Permissions::from_mode(mode),
                            );
                        }
                        let _ = std::fs::set_permissions(
                            &file_path,
                            std::fs::Permissions::from_mode(0o600),
                        );
                    }
                    #[cfg(windows)]
                    {
                        let _ = harden_windows_service_path_acl(&file_path, false);
                    }
                    write_public_device_id_hint(&file_path, &id.device_id());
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
            let keep_traversable = cfg!(target_os = "macos")
                && unsafe { libc::geteuid() } == 0
                && parent == std::path::Path::new("/Library/Application Support/Kestrel");
            let mode = if keep_traversable { 0o755 } else { 0o700 };
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(mode));
        }
        #[cfg(windows)]
        {
            let _ = harden_windows_service_path_acl(parent, true);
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
        #[cfg(windows)]
        {
            let _ = harden_windows_service_path_acl(&file_path, false);
        }
    }
    write_public_device_id_hint(&file_path, &id.device_id());
    Ok(id)
}

/// Compact build identifier embedded at compile time (e.g. `0.1.0-abc1234` or `0.1.0-abc1234 (svc)`).
pub fn agent_build_label() -> String {
    let base = format!("{}-{}", env!("CARGO_PKG_VERSION"), env!("KESTREL_GIT_SHA"));
    if updater::is_supervised_by_service_manager() {
        format!("{} (svc)", base)
    } else {
        base
    }
}

/// Lightweight telemetry collector that keeps only CPU/RAM in `sysinfo::System` (never retaining
/// the entire OS process table in RAM while idle) and refreshes slow hardware probes (disks, MACs,
/// monitors, macOS TCC permissions) every 60s instead of every 8s.
struct TelemetryCollector {
    sys: System,
    networks: Networks,
    disks: Disks,
    last_slow_refresh: Option<Instant>,
    cached_macs: Vec<String>,
    cached_monitors: Vec<kestrel_proto::MonitorInfo>,
    cached_disk_pct: Option<f32>,
    cached_disk_free_gb: Option<f32>,
    cached_perms: macos_permissions::MacPermissions,
}

impl TelemetryCollector {
    fn new() -> Self {
        let sys = System::new_with_specifics(
            RefreshKind::nothing()
                .with_cpu(CpuRefreshKind::everything())
                .with_memory(MemoryRefreshKind::everything()),
        );
        Self {
            sys,
            networks: Networks::new(),
            disks: Disks::new(),
            last_slow_refresh: None,
            cached_macs: Vec::new(),
            cached_monitors: Vec::new(),
            cached_disk_pct: None,
            cached_disk_free_gb: None,
            cached_perms: macos_permissions::check_permissions(),
        }
    }

    fn collect(&mut self) -> DeviceTelemetry {
        self.sys.refresh_cpu_usage();
        self.sys.refresh_memory();
        let cpu = self.sys.global_cpu_usage();
        let ram_used = self.sys.used_memory() / (1024 * 1024);
        let ram_total = self.sys.total_memory() / (1024 * 1024);
        let uptime = System::uptime();

        let slow_due = self
            .last_slow_refresh
            .map(|t| t.elapsed() >= Duration::from_secs(60))
            .unwrap_or(true);
        if slow_due {
            self.last_slow_refresh = Some(Instant::now());
            self.networks.refresh(true);
            self.cached_macs = self
                .networks
                .values()
                .map(|n| n.mac_address().to_string())
                .filter(|m| m != "00:00:00:00:00:00")
                .collect();
            self.cached_perms = macos_permissions::check_permissions();
            self.cached_monitors = capture::list_monitors();
            self.disks.refresh(true);
            let mut worst_disk_pct: Option<f32> = None;
            let mut worst_disk_free_gb: Option<f32> = None;
            for d in self.disks.list() {
                let total = d.total_space();
                if total < 1024 * 1024 * 1024 {
                    continue;
                }
                let avail = d.available_space();
                let used = total.saturating_sub(avail);
                let pct = ((used as f64 / total as f64) * 1000.0).round() as f32 / 10.0;
                let free_gb =
                    ((avail as f64 / (1024.0 * 1024.0 * 1024.0)) * 10.0).round() as f32 / 10.0;
                if worst_disk_pct.map(|cur| pct > cur).unwrap_or(true) {
                    worst_disk_pct = Some(pct);
                    worst_disk_free_gb = Some(free_gb);
                }
            }
            self.cached_disk_pct = worst_disk_pct;
            self.cached_disk_free_gb = worst_disk_free_gb;
        }

        DeviceTelemetry {
            cpu_percent: (cpu * 10.0).round() / 10.0,
            ram_used_mb: ram_used,
            ram_total_mb: ram_total,
            uptime_secs: uptime,
            monitors: self.cached_monitors.clone(),
            mac_addresses: self.cached_macs.clone(),
            // Never wake up screen capture or JPEG-encode desktop thumbnails while idle
            preview_jpeg_b64: None,
            agent_build: Some(agent_build_label()),
            input_ready: Some(self.cached_perms.accessibility),
            screen_ready: Some(self.cached_perms.screen_recording),
            disk_percent: self.cached_disk_pct,
            disk_free_gb: self.cached_disk_free_gb,
        }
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

enum ClipboardWorkerCmd {
    WriteText { seq: u64, text: String },
    WriteImage { seq: u64, png_b64: String },
    StageFiles { seq: u64, batch_id: String, filenames: Vec<String> },
    WakePoll,
}

#[derive(Debug, Clone)]
struct LiveStreamMetrics {
    capture_ms: u16,
    encode_ms: u16,
    bitrate_kbps: u32,
    video_backend: String,
    audio_backend: String,
    fps_actual: u8,
    /// Live ABR control targets adjusted from ViewerFeedback
    abr_bitrate_kbps: u32,
    abr_fps_cap: u8,
    abr_quality_drop: u8,
    last_feedback_at: Option<Instant>,
}

impl Default for LiveStreamMetrics {
    fn default() -> Self {
        let (audio_backend, _) = audio::detect_audio_backend();
        Self {
            capture_ms: 0,
            encode_ms: 0,
            bitrate_kbps: 8000,
            video_backend: "Dirty-Tile Delta".into(),
            audio_backend,
            fps_actual: 0,
            abr_bitrate_kbps: 10_000,
            abr_fps_cap: 60,
            abr_quality_drop: 0,
            last_feedback_at: None,
        }
    }
}

struct PeerSession {
    session_id: String,
    controller_name: String,
    cipher: Arc<Mutex<SessionCipher>>,
    granted_caps: Arc<Mutex<Capabilities>>,
    stream_cfg: Arc<Mutex<StreamSettings>>,
    stream_metrics: Arc<Mutex<LiveStreamMetrics>>,
    input_wake: Arc<(Mutex<u64>, Condvar)>,
    stop_tx: watch::Sender<bool>,
    audio_stop_tx: Arc<Mutex<Option<watch::Sender<bool>>>>,
    privacy: privacy::PrivacyController,
    clip_cmd_tx: Option<std::sync::mpsc::Sender<ClipboardWorkerCmd>>,
    clip_barrier: Arc<clipboard::ClipboardBarrier>,
    clipboard_tracker: Arc<Mutex<clipboard::ClipboardTracker>>,
    file_mgr: Arc<Mutex<files::FileManager>>,
    shell_mgr: Arc<Mutex<shell::ShellManager>>,
    pairing_unlocked: bool,
}

fn wake_capture(wake: &(Mutex<u64>, Condvar)) {
    if let Ok(mut seq) = wake.0.lock() {
        *seq = seq.wrapping_add(1);
        wake.1.notify_all();
    }
}

impl Drop for PeerSession {
    fn drop(&mut self) {
        let _ = self.stop_tx.send(true);
        wake_capture(&self.input_wake);
        if let Ok(mut audio_slot) = self.audio_stop_tx.lock() {
            if let Some(atx) = audio_slot.take() {
                let _ = atx.send(true);
            }
        }
        if let Ok(mut fm) = self.file_mgr.lock() {
            fm.cleanup_aborted();
        }
    }
}

fn push_chat_capped(list: &mut Vec<(String, String)>, sender: String, text: String) {
    const MAX_CHAT: usize = 200;
    if list.len() >= MAX_CHAT {
        list.drain(0..=(list.len() - MAX_CHAT));
    }
    list.push((sender, text));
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
        pairing_state: Arc::new(Mutex::new(PairingState {
            code: config.pairing_code.clone(),
            expires_at: Instant::now() + Duration::from_secs(10 * 60),
            attempts: 0,
        })),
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

    #[cfg(target_os = "macos")]
    {
        // Silent check only on background startup (zero modal dialog spam on launchd restarts);
        // interactive TCC prompts are triggered once via `--request-permissions` during install.
        let perms = macos_permissions::check_permissions();
        info!(
            screen_recording = perms.screen_recording,
            accessibility = perms.accessibility,
            full_disk_access = perms.full_disk_access,
            "macOS TCC permissions status"
        );
        if !perms.screen_recording || !perms.accessibility {
            warn!(
                "macOS Screen Recording ({}) or Accessibility ({}) not yet granted — approve Kestrel Host Agent in System Settings -> Privacy & Security (remove stale entry with '-' first if upgrading)",
                perms.screen_recording, perms.accessibility
            );
        }
    }

    if config.access_mode == AccessMode::QuickOneTime && config.pairing_code.is_none() {
        let code = generate_pairing_code();
        config.pairing_code = Some(code.clone());
        control.status.lock().unwrap().pairing_code = Some(code.clone());
        let mut ps = control.pairing_state.lock().unwrap();
        ps.code = Some(code);
        ps.expires_at = Instant::now() + Duration::from_secs(10 * 60);
        ps.attempts = 0;
    }
    *control.live_config.lock().unwrap() = config.clone();
    let mut reload_rx = control.reload_tx.subscribe();

    if config.auto_update
        && config.access_mode == AccessMode::Permanent
        && std::env::var("KESTREL_NO_AUTO_UPDATE").is_err()
    {
        updater::spawn_auto_updater(control.clone());
    }

    // Spawn a tiny loopback-only (127.0.0.1:47821) read-only identity beacon so ANY local web
    // browser or Kestrel Desktop Console automatically identifies "This PC" and blocks self-login!
    if config.access_mode == AccessMode::Permanent {
        spawn_local_identity_beacon(identity.device_id(), config.device_name.clone());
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

/// Loopback-only (`127.0.0.1:47821`) read-only identity beacon returning ONLY the public
/// non-secret `device_id` and `name`. Unreachable from LAN/WAN; enables browsers and Desktop
/// Console on this same PC to reliably block accidental self-connections.
fn spawn_local_identity_beacon(device_id: String, device_name: String) {
    tokio::spawn(async move {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let Ok(listener) = tokio::net::TcpListener::bind("127.0.0.1:47821").await else {
            return;
        };
        let body = serde_json::json!({
            "device_id": device_id,
            "name": device_name,
        })
        .to_string();
        loop {
            let Ok((mut sock, _)) = listener.accept().await else {
                break;
            };
            let payload = body.clone();
            tokio::spawn(async move {
                let mut req_buf = [0u8; 1024];
                let n = tokio::time::timeout(
                    Duration::from_millis(400),
                    sock.read(&mut req_buf),
                )
                .await
                .ok()
                .and_then(|r| r.ok())
                .unwrap_or(0);
                if n == 0 {
                    return;
                }
                let head = String::from_utf8_lossy(&req_buf[..n]);
                let resp = if head.starts_with("OPTIONS ") {
                    "HTTP/1.1 204 No Content\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Methods: GET, OPTIONS\r\nAccess-Control-Allow-Private-Network: true\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                } else if head.starts_with("GET /kestrel-local-id") {
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nAccess-Control-Allow-Origin: *\r\nAccess-Control-Allow-Private-Network: true\r\nCache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                        payload.len(),
                        payload
                    )
                } else {
                    "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_string()
                };
                let _ = sock.write_all(resp.as_bytes()).await;
            });
        }
    });
}

async fn run_connection_once(
    config: &AgentConfig,
    identity: &DeviceIdentity,
    control: &AgentControl,
    disconnect_rx: &mut watch::Receiver<bool>,
    reload_rx: &mut watch::Receiver<u64>,
    chat_out_rx: &mut mpsc::UnboundedReceiver<String>,
) -> Result<bool> {
    // Disable Nagle's algorithm (`TCP_NODELAY = true`) to eliminate 40-200ms delayed-ACK stalls on
    // small mouse/keystroke/tile-delta packets!
    let (ws_stream, _) = connect_async_with_config(&config.server_ws_url, None, true).await?;
    let (mut ws_tx, mut ws_rx) = ws_stream.split();
    let (out_tx, mut out_rx) = mpsc::unbounded_channel::<AgentOutbound>();
    let pending_video = Arc::new(AtomicUsize::new(0));
    let pending_audio = Arc::new(AtomicUsize::new(0));
    let pending_bulk = Arc::new(AtomicUsize::new(0));
    let writer_pending_video = Arc::clone(&pending_video);
    let writer_pending_audio = Arc::clone(&pending_audio);
    let writer_pending_bulk = Arc::clone(&pending_bulk);

    let mut writer = tokio::spawn(async move {
        let dec_sat = |counter: &AtomicUsize| {
            let mut cur = counter.load(Ordering::SeqCst);
            while cur > 0 {
                match counter.compare_exchange_weak(
                    cur,
                    cur - 1,
                    Ordering::SeqCst,
                    Ordering::Relaxed,
                ) {
                    Ok(_) => break,
                    Err(actual) => cur = actual,
                }
            }
        };

        let mut batch = Vec::with_capacity(8);
        while let Some(first) = out_rx.recv().await {
            batch.clear();
            batch.push(first);
            while batch.len() < 8 {
                match out_rx.try_recv() {
                    Ok(next) => batch.push(next),
                    Err(_) => break,
                }
            }
            let mut write_failed = false;
            for out in batch.drain(..) {
                let res = match out {
                    AgentOutbound::Signal(msg) => match serde_json::to_string(&msg) {
                        Ok(text) => ws_tx.feed(Message::Text(text.into())).await,
                        Err(_) => continue,
                    },
                    AgentOutbound::BulkSignal(msg) => {
                        let r = match serde_json::to_string(&msg) {
                            Ok(text) => ws_tx.feed(Message::Text(text.into())).await,
                            Err(_) => {
                                dec_sat(&writer_pending_bulk);
                                continue;
                            }
                        };
                        dec_sat(&writer_pending_bulk);
                        r
                    }
                    AgentOutbound::Binary(bin) => {
                        let r = ws_tx.feed(Message::Binary(bin.into())).await;
                        dec_sat(&writer_pending_video);
                        r
                    }
                    AgentOutbound::AudioBinary(bin) => {
                        let r = ws_tx.feed(Message::Binary(bin.into())).await;
                        dec_sat(&writer_pending_audio);
                        r
                    }
                    AgentOutbound::Ping(data) => ws_tx.feed(Message::Ping(data.into())).await,
                    AgentOutbound::Pong(data) => ws_tx.feed(Message::Pong(data.into())).await,
                };
                if res.is_err() {
                    write_failed = true;
                    break;
                }
            }
            if write_failed || ws_tx.flush().await.is_err() {
                break;
            }
        }
    });

    let device_id = identity.device_id();
    let timestamp = Utc::now().timestamp();
    let sign_msg = format!("{}|{}", device_id, timestamp);
    let signature_b64 = identity.sign_b64(sign_msg.as_bytes());
    let caps = *control.capabilities.lock().unwrap();
    // Never transmit the secret 6-digit Quick-Support pairing code in plaintext to the blind relay!
    // Advertise the non-secret `"blind"` sentinel only while the agent-lifetime pairing code is
    // still active (unconsumed, unlocked, and unexpired).
    let hello_pairing = if config.access_mode == AccessMode::QuickOneTime {
        let mut ps = control.pairing_state.lock().unwrap();
        if Instant::now() > ps.expires_at || ps.attempts >= 5 {
            ps.code = None;
        }
        if ps.code.is_some() {
            Some("blind".to_string())
        } else {
            None
        }
    } else {
        None
    };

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
        pairing_code: hello_pairing,
        capabilities: caps,
        timestamp,
        signature_b64,
    }));

    let telemetry_col = Arc::new(Mutex::new(TelemetryCollector::new()));
    let telemetry_in_flight = Arc::new(AtomicBool::new(false));
    let mut heartbeat_tick = tokio::time::interval(Duration::from_secs(8));
    heartbeat_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut keepalive_tick = tokio::time::interval(Duration::from_secs(15));
    keepalive_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    let mut last_server_activity = Instant::now();
    let mut ping_nonce = 0u64;

    let mut sessions: HashMap<String, PeerSession> = HashMap::new();
    let input_ctrl = input::InputController::new();
    let rmm_sem = Arc::new(tokio::sync::Semaphore::new(4));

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
                    drop(sess);
                    let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::SessionClose {
                        session_id: sid,
                        reason: if control.is_paused() {
                            "host user paused remote access".into()
                        } else {
                            "agent settings updated; reconnecting".into()
                        },
                    }));
                }
                input_ctrl.release_all_modifiers();
                break;
            }

            _ = disconnect_rx.changed() => {
                if *disconnect_rx.borrow() {
                    for (sid, sess) in sessions.drain() {
                        drop(sess);
                        let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::SessionClose {
                            session_id: sid,
                            reason: "host user clicked Instant Disconnect & Revoke".into(),
                        }));
                    }
                    input_ctrl.release_all_modifiers();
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
                for sess in sessions.values() {
                    send_encrypted_payload(
                        &sess.session_id,
                        ChannelId::Chat,
                        &payload,
                        &sess.cipher,
                        &out_tx,
                    );
                }
                push_chat_capped(
                    &mut control.status.lock().unwrap().chat_messages,
                    "You".into(),
                    chat_text,
                );
                tray::refresh_chat_window();
            }

            _ = heartbeat_tick.tick() => {
                // Prevent blocking-thread pileup if a slow/hung SMB/NFS mount stalls disk refresh
                if telemetry_in_flight.swap(true, Ordering::AcqRel) {
                    continue;
                }
                let live_caps = *control.capabilities.lock().unwrap();
                let col_bg = Arc::clone(&telemetry_col);
                let flag_bg = Arc::clone(&telemetry_in_flight);
                let out_bg = out_tx.clone();
                let dev_id_bg = device_id.clone();
                tokio::task::spawn_blocking(move || {
                    let telemetry = {
                        let mut guard = col_bg.lock().unwrap();
                        guard.collect()
                    };
                    flag_bg.store(false, Ordering::Release);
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
                    Message::Binary(bin) => {
                        // Fast-path: compact zero-JSON binary E2EE packets from controller (MouseMove / MouseDelta / MouseWheel)
                        if bin.len() >= 13 && bin[0] == 0x4B {
                            let sid_len = bin[1] as usize;
                            let hdr_end = 2 + sid_len + 1 + 8;
                            if sid_len > 0 && sid_len <= 64 && bin.len() > hdr_end {
                                if let Ok(sid) = std::str::from_utf8(&bin[2..2 + sid_len]) {
                                    let channel = bin[2 + sid_len];
                                    let seq = u64::from_be_bytes(
                                        bin[3 + sid_len..11 + sid_len].try_into().unwrap_or([0; 8]),
                                    );
                                    let ct = &bin[hdr_end..];
                                    if let Some(sess) = sessions.get(sid) {
                                        if sess.pairing_unlocked {
                                            let pt_res = {
                                                let mut c = sess.cipher.lock().unwrap();
                                                c.decrypt(channel, seq, ct)
                                            };
                                            if let Ok(pt) = pt_res {
                                                let granted = *sess.granted_caps.lock().unwrap();
                                                let live_host_caps =
                                                    *control.capabilities.lock().unwrap();
                                                let eff = granted.intersect(live_host_caps);
                                                if channel == ChannelId::Input as u8
                                                    && eff.input_control
                                                    && pt.len() >= 9
                                                {
                                                    match pt[0] {
                                                        0x01 => {
                                                            let x = f32::from_be_bytes([
                                                                pt[1], pt[2], pt[3], pt[4],
                                                            ]);
                                                            let y = f32::from_be_bytes([
                                                                pt[5], pt[6], pt[7], pt[8],
                                                            ]);
                                                            let mon = sess
                                                                .stream_cfg
                                                                .lock()
                                                                .unwrap()
                                                                .monitor_id;
                                                            input_ctrl.mouse_move(mon, x, y);
                                                            wake_capture(&sess.input_wake);
                                                        }
                                                        0x02 => {
                                                            let dx = i32::from_be_bytes([
                                                                pt[1], pt[2], pt[3], pt[4],
                                                            ]);
                                                            let dy = i32::from_be_bytes([
                                                                pt[5], pt[6], pt[7], pt[8],
                                                            ]);
                                                            input_ctrl.mouse_delta(dx, dy);
                                                            wake_capture(&sess.input_wake);
                                                        }
                                                        0x03 => {
                                                            let dx = i32::from_be_bytes([
                                                                pt[1], pt[2], pt[3], pt[4],
                                                            ]);
                                                            let dy = i32::from_be_bytes([
                                                                pt[5], pt[6], pt[7], pt[8],
                                                            ]);
                                                            input_ctrl.mouse_wheel(dx, dy);
                                                            wake_capture(&sess.input_wake);
                                                        }
                                                        _ => {}
                                                    }
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        continue;
                    }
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
                        let col_bg = Arc::clone(&telemetry_col);
                        let out_bg = out_tx.clone();
                        let dev_id_bg = device_id.clone();
                        tokio::task::spawn_blocking(move || {
                            let telemetry = {
                                let mut guard = col_bg.lock().unwrap();
                                guard.collect()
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

                    SignalMessage::HostAction { action } => {
                        // Strict allowlist for out-of-band Fleet Dashboard commands (never arbitrary shell)
                        if config.access_mode == AccessMode::Permanent {
                            if action == "reboot" {
                                info!("executing authenticated remote reboot from Fleet Dashboard");
                                tokio::task::spawn_blocking(|| {
                                    let (ok, msg) = diagnostics::run_maintenance_command("reboot");
                                    if !ok {
                                        warn!(message = %msg, "remote reboot command failed");
                                    }
                                });
                            } else if action == "update_now" {
                                info!("triggering immediate self-update check from Fleet Dashboard");
                                control.trigger_update_check();
                            }
                        }
                    }

                    SignalMessage::RmmRequest {
                        request_id,
                        op,
                        operator_pub_b64,
                        operator_sig_b64,
                    } => {
                        if config.access_mode != AccessMode::Permanent {
                            let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::RmmResponse {
                                request_id,
                                ok: false,
                                payload_json: "{}".into(),
                                error: Some("RMM operations are disabled on Quick Support guests".into()),
                            }));
                            continue;
                        }
                        // Zero-trust operator signature enforcement: when KESTREL_TRUSTED_OPERATOR_PUBKEYS
                        // is configured on the host, reject any RMM command not signed by a pinned operator Ed25519 key!
                        if let Ok(trusted_raw) = std::env::var("KESTREL_TRUSTED_OPERATOR_PUBKEYS") {
                            let trusted: Vec<&str> = trusted_raw
                                .split(',')
                                .map(str::trim)
                                .filter(|s| !s.is_empty())
                                .collect();
                            if !trusted.is_empty() {
                                let verified = match (
                                    operator_pub_b64.as_deref(),
                                    operator_sig_b64.as_deref(),
                                    serde_json::to_string(&op).ok(),
                                ) {
                                    (Some(pub_k), Some(sig), Some(op_json))
                                        if trusted.iter().any(|&t| constant_time_str_eq(t, pub_k)) =>
                                    {
                                        let msg = format!("kestrel-rmm-v1|{}|{}", request_id, op_json);
                                        kestrel_crypto::verify_ed25519_b64(pub_k, msg.as_bytes(), sig).is_ok()
                                    }
                                    _ => false,
                                };
                                if !verified {
                                    warn!(request_id = %request_id, "blocked unsigned/untrusted RMM request under KESTREL_TRUSTED_OPERATOR_PUBKEYS");
                                    let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::RmmResponse {
                                        request_id,
                                        ok: false,
                                        payload_json: "{}".into(),
                                        error: Some("Host requires a valid pinned operator Ed25519 signature for RMM commands".into()),
                                    }));
                                    continue;
                                }
                            }
                        }
                        let live_caps = *control.capabilities.lock().unwrap();
                        let requires_shell = matches!(
                            op,
                            kestrel_proto::RmmOp::InstallUpdates { .. }
                                | kestrel_proto::RmmOp::ServiceAction { .. }
                                | kestrel_proto::RmmOp::RunScript { .. }
                                | kestrel_proto::RmmOp::SoftwareAction { .. }
                                | kestrel_proto::RmmOp::PowerAction { .. }
                        );
                        if requires_shell && !live_caps.shell {
                            let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::RmmResponse {
                                request_id,
                                ok: false,
                                payload_json: "{}".into(),
                                error: Some("Host has disabled remote shell/admin capability".into()),
                            }));
                            continue;
                        }
                        let out_bg = out_tx.clone();
                        let sem = Arc::clone(&rmm_sem);
                        tokio::spawn(async move {
                            let Ok(_permit) = sem.acquire_owned().await else {
                                return;
                            };
                            let (ok, payload_json, error) =
                                tokio::task::spawn_blocking(move || rmm::execute_rmm_op(op))
                                    .await
                                    .unwrap_or_else(|e| {
                                        (false, "{}".into(), Some(format!("RMM task panicked: {}", e)))
                                    });
                            let _ = out_bg.send(AgentOutbound::Signal(SignalMessage::RmmResponse {
                                request_id,
                                ok,
                                payload_json,
                                error,
                            }));
                        });
                    }

                    SignalMessage::SessionRequest {
                        session_id,
                        controller_name,
                        client_eph_pub_b64,
                        requested_caps,
                        pairing_code: req_pairing_code,
                        ..
                    } => {
                        // Agent-lifetime host-side enforcement of Quick-Support 6-digit pairing code:
                        // - Preferred `e2ee-v3`: zero exposure on signaling wire; pairing proof is verified
                        //   inside the authenticated X25519 tunnel via `E2eePayload::PairingVerify`.
                        // - Legacy `v2:` / raw fallback remains supported for older clients.
                        let mut defer_pairing_v3 = false;
                        if config.access_mode == AccessMode::QuickOneTime {
                            let mut ps = control.pairing_state.lock().unwrap();
                            if Instant::now() > ps.expires_at || ps.attempts >= 5 {
                                ps.code = None;
                            }
                            let Some(expected) = ps.code.clone() else {
                                let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::SessionReject {
                                    session_id,
                                    reason: "host pairing code expired or already used".into(),
                                }));
                                continue;
                            };
                            let raw_provided = req_pairing_code.as_deref().unwrap_or("").trim();
                            if raw_provided == "e2ee-v3" {
                                defer_pairing_v3 = true;
                            } else {
                                let expected_v2 = {
                                    let msg = format!(
                                        "kestrel-pairing-v2:{}:{}:{}:{}",
                                        session_id, device_id, client_eph_pub_b64, expected
                                    );
                                    format!("v2:{}", blake3::hash(msg.as_bytes()).to_hex())
                                };
                                let matched = if raw_provided.starts_with("v2:") {
                                    constant_time_str_eq(raw_provided, &expected_v2)
                                } else {
                                    let clean = raw_provided.replace([' ', '-'], "");
                                    constant_time_str_eq(&clean, &expected)
                                };
                                if !matched {
                                    ps.attempts = ps.attempts.saturating_add(1);
                                    if ps.attempts >= 5 {
                                        ps.code = None;
                                    }
                                    let _ = out_tx.send(AgentOutbound::Signal(
                                        SignalMessage::SessionReject {
                                            session_id,
                                            reason: "invalid 6-digit host pairing code".into(),
                                        },
                                    ));
                                    continue;
                                }
                                // Consume single-use pairing code permanently across reconnects
                                ps.code = None;
                            }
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
                        let stream_metrics = Arc::new(Mutex::new(LiveStreamMetrics::default()));
                        let input_wake = Arc::new((Mutex::new(0u64), Condvar::new()));
                        let clipboard_tracker = Arc::new(Mutex::new(clipboard::ClipboardTracker::default()));
                        let (stop_tx, stop_rx) = watch::channel(false);

                        if granted_caps.view_screen && !defer_pairing_v3 {
                            // Wake sleeping displays (Windows/macOS/Linux) and reclaim active/disconnected
                            // Windows RDP sessions back to the physical console GPU BEFORE enumerating monitors!
                            let _ = tokio::task::spawn_blocking(
                                capture::prepare_display_for_remote_session,
                            )
                            .await;
                        }

                        let monitors = capture::list_monitors();
                        let _ = out_tx.send(AgentOutbound::Signal(SignalMessage::SessionAccept {
                            session_id: session_id.clone(),
                            host_eph_pub_b64,
                            host_identity_pub_b64: identity.public_key_b64(),
                            transcript_sig_b64,
                            granted_caps,
                            monitors,
                        }));

                        let clip_barrier = Arc::new(clipboard::ClipboardBarrier::default());
                        let mut clip_cmd_tx = None;

                        if !defer_pairing_v3 {
                            if granted_caps.view_screen {
                                spawn_video_streamer(
                                    session_id.clone(),
                                    Arc::clone(&cipher),
                                    Arc::clone(&stream_cfg),
                                    Arc::clone(&stream_metrics),
                                    Arc::clone(&granted_arc),
                                    Arc::clone(&control.capabilities),
                                    Arc::clone(&pending_video),
                                    Arc::clone(&input_wake),
                                    out_tx.clone(),
                                    stop_rx.clone(),
                                );
                                cursor::spawn_cursor_watcher(
                                    session_id.clone(),
                                    Arc::clone(&cipher),
                                    Arc::clone(&granted_arc),
                                    Arc::clone(&control.capabilities),
                                    out_tx.clone(),
                                    stop_rx.clone(),
                                );
                            }
                            if granted_caps.clipboard {
                                clip_cmd_tx = Some(spawn_clipboard_worker(
                                    session_id.clone(),
                                    Arc::clone(&cipher),
                                    Arc::clone(&granted_arc),
                                    Arc::clone(&control.capabilities),
                                    Arc::clone(&clipboard_tracker),
                                    Arc::clone(&clip_barrier),
                                    out_tx.clone(),
                                    stop_rx,
                                ));
                            }
                            emit_stream_status(&session_id, &cipher, &out_tx);
                            {
                                let mut st = control.status.lock().unwrap();
                                st.active_controller = Some(controller_name.clone());
                                st.status_text = format!("Active E2EE Session: {}", controller_name);
                            }
                        }

                        sessions.insert(
                            session_id.clone(),
                            PeerSession {
                                session_id,
                                controller_name,
                                cipher,
                                granted_caps: granted_arc,
                                stream_cfg,
                                stream_metrics,
                                input_wake,
                                stop_tx,
                                audio_stop_tx: Arc::new(Mutex::new(None)),
                                privacy: privacy::PrivacyController::new(),
                                clip_cmd_tx,
                                clip_barrier,
                                clipboard_tracker,
                                file_mgr: Arc::new(Mutex::new(files::FileManager::new())),
                                shell_mgr: Arc::new(Mutex::new(shell::ShellManager::new())),
                                pairing_unlocked: !defer_pairing_v3,
                            },
                        );
                    }

                    SignalMessage::RelayCiphertext {
                        session_id,
                        channel,
                        seq,
                        ciphertext_b64,
                    } => {
                        let Some(sess) = sessions.get_mut(&session_id) else {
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

                        if !sess.pairing_unlocked {
                            if let E2eePayload::PairingVerify { proof_hex } = payload {
                                let verify_res = {
                                    let mut ps = control.pairing_state.lock().unwrap();
                                    if Instant::now() > ps.expires_at || ps.attempts >= 5 {
                                        ps.code = None;
                                    }
                                    if let Some(expected) = ps.code.clone() {
                                        let expected_v3 = sess
                                            .cipher
                                            .lock()
                                            .unwrap()
                                            .pairing_proof_v3(&device_id, &expected);
                                        if constant_time_str_eq(&proof_hex, &expected_v3) {
                                            ps.code = None;
                                            Ok(())
                                        } else {
                                            ps.attempts = ps.attempts.saturating_add(1);
                                            if ps.attempts >= 5 {
                                                ps.code = None;
                                                Err("too many invalid pairing attempts; code locked")
                                            } else {
                                                Err("invalid 6-digit host pairing code")
                                            }
                                        }
                                    } else {
                                        Err("host pairing code expired or already used")
                                    }
                                };
                                match verify_res {
                                    Ok(()) => {
                                        sess.pairing_unlocked = true;
                                        let ack = E2eePayload::PairingVerified {
                                            ok: true,
                                            reason: None,
                                        };
                                        send_encrypted_payload(
                                            &session_id,
                                            ChannelId::Control,
                                            &ack,
                                            &sess.cipher,
                                            &out_tx,
                                        );
                                        let granted_caps = *sess.granted_caps.lock().unwrap();
                                        let stop_rx = sess.stop_tx.subscribe();
                                        if granted_caps.view_screen {
                                            let _ = tokio::task::spawn_blocking(
                                                capture::prepare_display_for_remote_session,
                                            )
                                            .await;
                                            spawn_video_streamer(
                                                session_id.clone(),
                                                Arc::clone(&sess.cipher),
                                                Arc::clone(&sess.stream_cfg),
                                                Arc::clone(&sess.stream_metrics),
                                                Arc::clone(&sess.granted_caps),
                                                Arc::clone(&control.capabilities),
                                                Arc::clone(&pending_video),
                                                Arc::clone(&sess.input_wake),
                                                out_tx.clone(),
                                                stop_rx.clone(),
                                            );
                                            cursor::spawn_cursor_watcher(
                                                session_id.clone(),
                                                Arc::clone(&sess.cipher),
                                                Arc::clone(&sess.granted_caps),
                                                Arc::clone(&control.capabilities),
                                                out_tx.clone(),
                                                stop_rx.clone(),
                                            );
                                        }
                                        if granted_caps.clipboard {
                                            sess.clip_cmd_tx = Some(spawn_clipboard_worker(
                                                session_id.clone(),
                                                Arc::clone(&sess.cipher),
                                                Arc::clone(&sess.granted_caps),
                                                Arc::clone(&control.capabilities),
                                                Arc::clone(&sess.clipboard_tracker),
                                                Arc::clone(&sess.clip_barrier),
                                                out_tx.clone(),
                                                stop_rx,
                                            ));
                                        }
                                        emit_stream_status(&session_id, &sess.cipher, &out_tx);
                                        {
                                            let mut st = control.status.lock().unwrap();
                                            st.active_controller = Some(sess.controller_name.clone());
                                            st.status_text = format!(
                                                "Active E2EE Session: {}",
                                                sess.controller_name
                                            );
                                        }
                                    }
                                    Err(reason) => {
                                        let ack = E2eePayload::PairingVerified {
                                            ok: false,
                                            reason: Some(reason.into()),
                                        };
                                        send_encrypted_payload(
                                            &session_id,
                                            ChannelId::Control,
                                            &ack,
                                            &sess.cipher,
                                            &out_tx,
                                        );
                                        sessions.remove(&session_id);
                                    }
                                }
                            }
                            continue;
                        }

                        let granted = *sess.granted_caps.lock().unwrap();
                        let live_host_caps = *control.capabilities.lock().unwrap();
                        let effective = granted.intersect(live_host_caps);

                        handle_e2ee_payload(
                            &session_id,
                            payload,
                            effective,
                            sess,
                            &input_ctrl,
                            &pending_bulk,
                            &pending_audio,
                            &out_tx,
                            control,
                        );
                    }

                    SignalMessage::SessionClose { session_id, .. } => {
                        if let Some(sess) = sessions.remove(&session_id) {
                            info!(controller = %sess.controller_name, "session closed");
                            drop(sess);
                            input_ctrl.release_all_modifiers();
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

    sessions.clear();
    input_ctrl.release_all_modifiers();
    writer.abort();
    Ok(should_exit)
}

pub(crate) fn send_encrypted_payload(
    session_id: &str,
    channel: ChannelId,
    payload: &E2eePayload,
    cipher: &Arc<Mutex<SessionCipher>>,
    out_tx: &mpsc::UnboundedSender<AgentOutbound>,
) -> bool {
    let Ok(bytes) = serde_json::to_vec(payload) else {
        return false;
    };
    // Hold cipher lock across BOTH encrypt and channel enqueue so monotonic seq order is strictly preserved!
    let mut guard = cipher.lock().unwrap();
    let Ok((seq, ct_b64)) = guard.encrypt_b64(channel as u8, &bytes) else {
        return false;
    };
    out_tx
        .send(AgentOutbound::Signal(SignalMessage::RelayCiphertext {
            session_id: session_id.to_string(),
            channel: channel as u8,
            seq,
            ciphertext_b64: ct_b64,
        }))
        .is_ok()
}

fn send_bulk_encrypted_payload(
    session_id: &str,
    channel: ChannelId,
    payload: &E2eePayload,
    cipher: &Arc<Mutex<SessionCipher>>,
    pending_bulk: &Arc<AtomicUsize>,
    out_tx: &mpsc::UnboundedSender<AgentOutbound>,
) -> bool {
    let Ok(bytes) = serde_json::to_vec(payload) else {
        return false;
    };
    let mut guard = cipher.lock().unwrap();
    let Ok((seq, ct_b64)) = guard.encrypt_b64(channel as u8, &bytes) else {
        return false;
    };
    pending_bulk.fetch_add(1, Ordering::SeqCst);
    if out_tx
        .send(AgentOutbound::BulkSignal(SignalMessage::RelayCiphertext {
            session_id: session_id.to_string(),
            channel: channel as u8,
            seq,
            ciphertext_b64: ct_b64,
        }))
        .is_err()
    {
        pending_bulk.fetch_sub(1, Ordering::SeqCst);
        return false;
    }
    true
}

/// Encrypt and transmit a raw binary E2EE video frame (ZERO Base64, ZERO JSON overhead).
/// Holds `cipher` mutex across encrypt + channel enqueue so sequence numbers never reorder across threads.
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
    let sid_bytes = session_id.as_bytes();
    if sid_bytes.len() > 255 {
        return false;
    }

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

    let mut guard = cipher.lock().unwrap();
    let Ok((seq, ct)) = guard.encrypt(ChannelId::Video as u8, &pt) else {
        return false;
    };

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

/// Single dedicated FIFO clipboard worker thread per session:
/// - Attaches to the active Windows input desktop (`sync_thread_to_input_desktop`) before every OS clipboard op.
/// - Keeps a persistent `arboard::Clipboard` on Unix so Linux X11 clipboard ownership never vanishes on drop.
/// - Processes incoming remote writes strictly in FIFO order, signaling `clip_barrier` on completion so
///   `Ctrl+V` / `Cmd+V` never overtakes an image or file stage write.
/// - Polls for local host copies without racing writes, retrying quickly on `Busy` instead of dropping copies,
///   and wakes immediately (~75ms) after remote `Ctrl+C` / `Ctrl+X`.
#[allow(clippy::too_many_arguments)]
fn spawn_clipboard_worker(
    session_id: String,
    cipher: Arc<Mutex<SessionCipher>>,
    granted_caps: Arc<Mutex<Capabilities>>,
    live_host_caps: Arc<Mutex<Capabilities>>,
    tracker: Arc<Mutex<clipboard::ClipboardTracker>>,
    barrier: Arc<clipboard::ClipboardBarrier>,
    out_tx: mpsc::UnboundedSender<AgentOutbound>,
    stop_rx: watch::Receiver<bool>,
) -> std::sync::mpsc::Sender<ClipboardWorkerCmd> {
    let (cmd_tx, cmd_rx) = std::sync::mpsc::channel::<ClipboardWorkerCmd>();
    std::thread::spawn(move || {
        crate::win_service::sync_thread_to_input_desktop();
        let mut persistent_cb: Option<arboard::Clipboard> = arboard::Clipboard::new().ok();
        if let Some(ref mut cb) = persistent_cb {
            clipboard::seed_tracker(cb, &tracker);
        }

        let mut next_poll_wait = Duration::from_millis(350);
        let mut busy_streak: u8 = 0;
        while !*stop_rx.borrow() {
            let mut woke_for_copy = false;
            match cmd_rx.recv_timeout(next_poll_wait) {
                Ok(first_cmd) => {
                    crate::win_service::sync_thread_to_input_desktop();
                    let mut handle_cmd = |cmd: ClipboardWorkerCmd| {
                        match cmd {
                            ClipboardWorkerCmd::WriteText { seq, text } => {
                                if persistent_cb.is_none() {
                                    persistent_cb = arboard::Clipboard::new().ok();
                                }
                                if let Some(ref mut cb) = persistent_cb {
                                    let _ = clipboard::write_host_text_with(cb, text, &tracker);
                                }
                                barrier.finish_write(seq);
                            }
                            ClipboardWorkerCmd::WriteImage { seq, png_b64 } => {
                                if persistent_cb.is_none() {
                                    persistent_cb = arboard::Clipboard::new().ok();
                                }
                                if let Some(ref mut cb) = persistent_cb {
                                    let _ = clipboard::write_host_image_png_b64_with(
                                        cb, &png_b64, &tracker,
                                    );
                                }
                                barrier.finish_write(seq);
                            }
                            ClipboardWorkerCmd::StageFiles {
                                seq,
                                batch_id,
                                filenames,
                            } => {
                                let _ = clipboard::stage_host_files_to_clipboard(
                                    &batch_id, &filenames, &tracker,
                                );
                                barrier.finish_write(seq);
                            }
                            ClipboardWorkerCmd::WakePoll => {
                                woke_for_copy = true;
                            }
                        }
                    };
                    handle_cmd(first_cmd);
                    while let Ok(more) = cmd_rx.try_recv() {
                        handle_cmd(more);
                    }
                    if woke_for_copy {
                        // Brief pause so the target app finishes populating the OS clipboard after Ctrl+C
                        std::thread::sleep(Duration::from_millis(75));
                    } else {
                        next_poll_wait = Duration::from_millis(350);
                        continue;
                    }
                }
                Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
            }

            if *stop_rx.borrow() {
                break;
            }
            let eff = granted_caps
                .lock()
                .unwrap()
                .intersect(*live_host_caps.lock().unwrap());
            if !eff.clipboard {
                next_poll_wait = Duration::from_millis(450);
                continue;
            }

            crate::win_service::sync_thread_to_input_desktop();
            if persistent_cb.is_none() {
                persistent_cb = arboard::Clipboard::new().ok();
            }
            let Some(ref mut cb) = persistent_cb else {
                next_poll_wait = Duration::from_millis(450);
                continue;
            };
            match clipboard::poll_clipboard_change(cb, &tracker, eff.file_transfer) {
                clipboard::PollOutcome::Changed(change) => {
                    busy_streak = 0;
                    next_poll_wait = Duration::from_millis(350);
                    let payload = match change {
                        clipboard::ClipboardChange::Text(text) => E2eePayload::ClipboardSync { text },
                        clipboard::ClipboardChange::Image {
                            png_b64,
                            width,
                            height,
                        } => E2eePayload::ClipboardImage {
                            png_b64,
                            width,
                            height,
                        },
                        clipboard::ClipboardChange::Files { batch_id, files } => {
                            E2eePayload::ClipboardFilesOffer { batch_id, files }
                        }
                    };
                    send_encrypted_payload(
                        &session_id,
                        ChannelId::Clipboard,
                        &payload,
                        &cipher,
                        &out_tx,
                    );
                }
                clipboard::PollOutcome::Busy => {
                    // Clipboard was transiently locked/rendering by another app; retry quickly up to 8 times
                    // (~360ms) then relax cadence so a wedged OLE clipboard owner cannot spin CPU!
                    busy_streak = busy_streak.saturating_add(1);
                    next_poll_wait = if busy_streak <= 8 {
                        Duration::from_millis(45)
                    } else {
                        Duration::from_millis(350)
                    };
                }
                clipboard::PollOutcome::Unchanged => {
                    busy_streak = 0;
                    next_poll_wait = Duration::from_millis(350);
                }
            }
        }
    });
    cmd_tx
}

fn emit_stream_status(
    session_id: &str,
    cipher: &Arc<Mutex<SessionCipher>>,
    out_tx: &mpsc::UnboundedSender<AgentOutbound>,
) {
    let (video_backend, hw_h264_available) = video_hw::video_hw_status();
    let (audio_backend, audio_available) = audio::detect_audio_backend();
    let note = if !hw_h264_available {
        Some("Install or place ffmpeg next to kestrel-agent to enable hardware 60 FPS H.264".into())
    } else if !audio_available {
        Some(audio_backend.clone())
    } else {
        None
    };
    let status = E2eePayload::StreamStatus {
        video_backend,
        audio_backend,
        hw_h264_available,
        audio_available,
        note,
    };
    send_encrypted_payload(session_id, ChannelId::Telemetry, &status, cipher, out_tx);
}

#[allow(clippy::too_many_arguments)]
fn spawn_video_streamer(
    session_id: String,
    cipher: Arc<Mutex<SessionCipher>>,
    stream_cfg: Arc<Mutex<StreamSettings>>,
    stream_metrics: Arc<Mutex<LiveStreamMetrics>>,
    granted_caps: Arc<Mutex<Capabilities>>,
    live_host_caps: Arc<Mutex<Capabilities>>,
    pending_video: Arc<AtomicUsize>,
    input_wake: Arc<(Mutex<u64>, Condvar)>,
    out_tx: mpsc::UnboundedSender<AgentOutbound>,
    stop_rx: watch::Receiver<bool>,
) {
    std::thread::spawn(move || {
        struct ScratchGuard;
        impl Drop for ScratchGuard {
            fn drop(&mut self) {
                capture::release_gdi_scratch();
            }
        }
        let _scratch_guard = ScratchGuard;

        let mut frame_id = 0u64;
        let mut prev_frame: Option<(u32, u32, Vec<u8>)> = None;
        let mut spare_rgb: Vec<u8> = Vec::new();
        let mut prev_bgra_hash: Option<u64> = None;
        let mut pending_sharpen_rect: Option<capture::DirtyRect> = None;
        let mut last_change_at = Instant::now();
        let mut last_input_at = Instant::now();
        let mut sharpened_current = false;
        let mut motion_streak: u32 = 0;
        let mut idle_ticks: u32 = 0;
        let mut congestion_level: u8 = 0;
        let mut clean_send_streak: u32 = 0;
        let mut seen_wake = *input_wake.0.lock().unwrap();
        // Lazily probe H.264 hardware encoders ONLY when an H.264 preset is requested (zero startup delay on Tile-Delta!)
        let mut hw_candidates: Option<Vec<video_hw::HwEncoderKind>> = None;
        let mut hw_candidate_idx: usize = 0;
        let mut hw_enc: Option<video_hw::H264StreamEncoder> = None;
        let mut hw_empty_streak: u32 = 0;
        let mut hw_needs_flush = false;
        let mut hw_spawned_at = Instant::now();
        let mut fps_window_start = Instant::now();
        let mut fps_window_frames: u32 = 0;

        while !*stop_rx.borrow() {
            let eff = granted_caps
                .lock()
                .unwrap()
                .intersect(*live_host_caps.lock().unwrap());
            let cfg = stream_cfg.lock().unwrap().clone();
            let (abr_kbps, abr_fps_cap, abr_q_drop) = {
                let m = stream_metrics.lock().unwrap();
                (m.abr_bitrate_kbps, m.abr_fps_cap, m.abr_quality_drop)
            };
            let effective_fps = cfg.fps.clamp(2, 60).min(abr_fps_cap.max(8));
            let base_interval_ms = (1000u64 / effective_fps as u64).max(16);

            // Live consent revocation: immediately stop capturing/streaming if view_screen is unchecked!
            if cfg.paused || !eff.view_screen {
                let guard = input_wake.0.lock().unwrap();
                let _ = input_wake.1.wait_timeout(guard, Duration::from_millis(120));
                continue;
            }
            capture::keep_display_awake_pulse();

            // Real-time congestion control: keep max 1-2 video frames in flight (zero bufferbloat!)
            let in_flight = pending_video.load(Ordering::Relaxed);
            if in_flight >= 2 {
                congestion_level = (congestion_level + 1).min(4);
                clean_send_streak = 0;
                std::thread::sleep(Duration::from_millis(4));
                continue;
            } else if in_flight == 0 {
                clean_send_streak = clean_send_streak.saturating_add(1);
                if clean_send_streak >= 20 && congestion_level > 0 {
                    congestion_level -= 1;
                    clean_send_streak = 0;
                }
            }

            let cur_wake = *input_wake.0.lock().unwrap();
            if cur_wake != seen_wake {
                seen_wake = cur_wake;
                last_input_at = Instant::now();
            }

            let force = {
                let mut lock = stream_cfg.lock().unwrap();
                let f = lock.force_keyframe;
                lock.force_keyframe = false;
                f
            };
            if force {
                prev_frame = None;
                prev_bgra_hash = None;
                pending_sharpen_rect = None;
                sharpened_current = false;
                motion_streak = 0;
                // Avoid thrashing ffmpeg subprocess if it was just spawned <1.2s ago
                if hw_spawned_at.elapsed() >= Duration::from_millis(1200) {
                    hw_enc = None;
                    hw_needs_flush = false;
                }
            }

            let recent_input = last_input_at.elapsed() < Duration::from_millis(1200);
            let sharpen_due = cfg.lossless_sharpen
                && !cfg.prefer_hw_h264
                && !sharpened_current
                && last_change_at.elapsed() >= Duration::from_millis(650);
            // Skip BGRA->RGB & full dirty-tile diff on completely idle desktop (periodic exact audit every 12th tick)
            let allow_fast_skip = prev_frame.is_some()
                && !force
                && !hw_needs_flush
                && motion_streak == 0
                && !recent_input
                && !sharpen_due
                && !idle_ticks.is_multiple_of(12);

            let max_w = if cfg.native_res { None } else { Some(1920) };
            let t0 = Instant::now();
            let reuse_in = std::mem::take(&mut spare_rgb);
            match capture::capture_monitor_reuse(
                cfg.monitor_id,
                cfg.scale,
                max_w,
                reuse_in,
                prev_bgra_hash,
                allow_fast_skip,
            ) {
                Ok(capture::CaptureOutcome::Unchanged { reuse_buf }) => {
                    spare_rgb = reuse_buf;
                    idle_ticks = idle_ticks.saturating_add(1);
                }
                Ok(capture::CaptureOutcome::Frame {
                    frame: raw,
                    bgra_hash,
                }) => {
                    prev_bgra_hash = Some(bgra_hash);

                    let res_changed = match prev_frame {
                        Some((pw, ph, _)) => pw != raw.width || ph != raw.height,
                        None => false,
                    };

                    if res_changed {
                        prev_frame = None;
                        pending_sharpen_rect = None;
                        sharpened_current = false;
                        motion_streak = 0;
                        hw_enc = None;
                        hw_needs_flush = false;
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
                        idle_ticks = 0;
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
                                    let base_kbps = if cfg.quality >= 85 { 14_000u32 } else { 8_000u32 };
                                    let target_kbps = base_kbps.min(abr_kbps).clamp(1500, 24_000);
                                    let need_spawn = match hw_enc {
                                        Some(ref e) => {
                                            let br_diff = e.bitrate_kbps.abs_diff(target_kbps);
                                            e.width != even_w
                                                || e.height != even_h
                                                || (br_diff * 100 > e.bitrate_kbps * 35
                                                    && hw_spawned_at.elapsed() >= Duration::from_secs(3))
                                        }
                                        None => true,
                                    };
                                    if need_spawn {
                                        hw_empty_streak = 0;
                                        hw_needs_flush = false;
                                        match video_hw::H264StreamEncoder::spawn(
                                            even_w,
                                            even_h,
                                            effective_fps,
                                            target_kbps,
                                            kind,
                                        ) {
                                            Ok(enc) => {
                                                hw_spawned_at = Instant::now();
                                                hw_enc = Some(enc);
                                            }
                                            Err(e) => {
                                                warn!(encoder = %kind.label(), error = %e, "H.264 encoder failed to start; trying next fallback");
                                                hw_enc = None;
                                                hw_candidate_idx += 1;
                                            }
                                        }
                                    }
                                    if let Some(ref mut enc) = hw_enc {
                                        let enc_kbps = enc.bitrate_kbps;
                                        let enc_t0 = Instant::now();
                                        let push_res = enc.push_rgb_frame(raw.rgb.as_raw());
                                        match push_res {
                                            Ok(units) => {
                                                let enc_ms = enc_t0.elapsed().as_millis().min(65535) as u16;
                                                hw_needs_flush = true;
                                                if units.is_empty() {
                                                    hw_empty_streak += 1;
                                                    if hw_empty_streak > 15 {
                                                        warn!(encoder = %kind.label(), "H.264 encoder produced no output; advancing fallback");
                                                        hw_enc = None;
                                                        hw_needs_flush = false;
                                                        hw_candidate_idx += 1;
                                                    }
                                                } else {
                                                    hw_empty_streak = 0;
                                                }
                                                for u in units {
                                                    frame_id += 1;
                                                    fps_window_frames += 1;
                                                    let capture_ms =
                                                        t0.elapsed().as_millis().min(65535) as u16;
                                                    if let Ok(mut m) = stream_metrics.lock() {
                                                        m.capture_ms = capture_ms.saturating_sub(enc_ms);
                                                        m.encode_ms = enc_ms;
                                                        m.bitrate_kbps = enc_kbps;
                                                        m.video_backend = kind.label().into();
                                                    }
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
                                                hw_needs_flush = false;
                                                hw_candidate_idx += 1;
                                            }
                                        }
                                    }
                                }
                            }
                        } else {
                            hw_enc = None;
                            hw_needs_flush = false;
                        }

                        if !sent_h264 {
                            // Use ultra-fast 64x64 Dirty-Tile Delta when <= 55% of screen changed
                            // (typical desktop/office/photo editing: 3-30 KB & 1-4ms encode vs 500 KB!)
                            let use_tile_delta = prev_frame.is_some()
                                && !force
                                && !dirty_rects.is_empty()
                                && dirty_pixels * 100 <= total_pixels * 55;

                            let motion_drop =
                                if !use_tile_delta && motion_streak >= 3 && cfg.quality > 62 {
                                    14u8
                                } else {
                                    0u8
                                };
                            let congestion_drop =
                                congestion_level.saturating_mul(6).saturating_add(abr_q_drop);
                            let effective_q = cfg
                                .quality
                                .saturating_sub(motion_drop)
                                .saturating_sub(congestion_drop)
                                .max(38);

                            let enc_t0 = Instant::now();
                            let encoded_res = if use_tile_delta {
                                capture::encode_tile_delta(&raw, &dirty_rects, effective_q, false)
                            } else {
                                capture::encode_jpeg(&raw, effective_q)
                            };

                            if let Ok(encoded) = encoded_res {
                                let enc_ms = enc_t0.elapsed().as_millis().min(65535) as u16;
                                frame_id += 1;
                                fps_window_frames += 1;
                                let capture_ms = t0.elapsed().as_millis().min(65535) as u16;
                                if let Ok(mut m) = stream_metrics.lock() {
                                    m.capture_ms = capture_ms.saturating_sub(enc_ms);
                                    m.encode_ms = enc_ms;
                                    m.bitrate_kbps =
                                        ((encoded.bytes.len() as u64 * 8 * effective_fps as u64)
                                            / 1000) as u32;
                                    m.video_backend = if dxgi_capture::is_dxgi_active() {
                                        if use_tile_delta {
                                            "DXGI GPU + Dirty-Tile".into()
                                        } else {
                                            "DXGI GPU + JPEG".into()
                                        }
                                    } else if use_tile_delta {
                                        "Dirty-Tile Delta".into()
                                    } else {
                                        "JPEG Frame".into()
                                    };
                                }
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

                        // Swap reference RGB frame with spare buffer for zero per-frame allocations!
                        if let Some((_, _, old_buf)) =
                            prev_frame.replace((raw.width, raw.height, raw.rgb.into_raw()))
                        {
                            spare_rgb = old_buf;
                        }
                    } else if hw_needs_flush && cfg.prefer_hw_h264 {
                        // Flush final pending Annex-B NAL out of ffmpeg stdout splitter so the last
                        // keystroke/click before desktop idle is displayed immediately instead of sitting buffered!
                        hw_needs_flush = false;
                        motion_streak = 0;
                        if let Some(ref mut enc) = hw_enc {
                            if raw.width == enc.width && raw.height == enc.height {
                                if let Ok(units) = enc.push_rgb_frame(raw.rgb.as_raw()) {
                                    for u in units {
                                        frame_id += 1;
                                        let capture_ms = t0.elapsed().as_millis().min(65535) as u16;
                                        send_binary_video_frame(
                                            &session_id,
                                            frame_id,
                                            cfg.monitor_id,
                                            enc.width,
                                            enc.height,
                                            3,
                                            &u.bytes,
                                            u.is_keyframe,
                                            false,
                                            capture_ms,
                                            &cipher,
                                            &pending_video,
                                            &out_tx,
                                        );
                                    }
                                }
                            }
                        }
                        spare_rgb = raw.rgb.into_raw();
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
                        spare_rgb = raw.rgb.into_raw();
                    } else if sharpen_due && pending_video.load(Ordering::Relaxed) == 0 {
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
                        spare_rgb = raw.rgb.into_raw();
                    } else {
                        idle_ticks = idle_ticks.saturating_add(1);
                        spare_rgb = raw.rgb.into_raw();
                    }
                }
                Err(e) => {
                    warn!(error = %e, "video frame capture failed");
                    std::thread::sleep(Duration::from_millis(250));
                }
            }

            if fps_window_start.elapsed() >= Duration::from_secs(1) {
                let secs = fps_window_start.elapsed().as_secs_f32().max(0.1);
                let actual = (fps_window_frames as f32 / secs).round().min(255.0) as u8;
                if let Ok(mut m) = stream_metrics.lock() {
                    m.fps_actual = actual;
                }
                fps_window_frames = 0;
                fps_window_start = Instant::now();
            }

            // Adaptive cadence: full target FPS during active motion/input, smoothly relax polling when
            // desktop is completely static (5-8x less idle CPU), and wake in ~4ms on any user input!
            let since_activity = last_change_at.elapsed().min(last_input_at.elapsed());
            let target_ms = if since_activity < Duration::from_secs(2) {
                base_interval_ms + (congestion_level as u64) * 6
            } else if since_activity < Duration::from_secs(8) {
                base_interval_ms.max(65)
            } else {
                base_interval_ms.max(120)
            };

            let elapsed = t0.elapsed().as_millis() as u64;
            if elapsed < target_ms {
                let wait_ms = target_ms - elapsed;
                let guard = input_wake.0.lock().unwrap();
                if *guard == seen_wake && !*stop_rx.borrow() {
                    let (guard_after, _) = input_wake
                        .1
                        .wait_timeout(guard, Duration::from_millis(wait_ms))
                        .unwrap();
                    if *guard_after != seen_wake {
                        seen_wake = *guard_after;
                        last_input_at = Instant::now();
                        drop(guard_after);
                        // Brief 3ms coalesce so the OS window repaints the click/keystroke before capture
                        if t0.elapsed() < Duration::from_millis(4) {
                            std::thread::sleep(Duration::from_millis(3));
                        }
                    }
                }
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
    pending_bulk: &Arc<AtomicUsize>,
    pending_audio: &Arc<AtomicUsize>,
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
            drop(cfg);
            wake_capture(&sess.input_wake);

            let mut audio_slot = sess.audio_stop_tx.lock().unwrap();
            if audio_enabled && caps.audio && audio_slot.is_none() {
                let (atx, arx) = watch::channel(false);
                audio::spawn_audio_streamer(
                    session_id.to_string(),
                    Arc::clone(&sess.cipher),
                    out_tx.clone(),
                    Arc::clone(pending_audio),
                    arx,
                    Arc::clone(&control.capabilities),
                    Arc::clone(&sess.granted_caps),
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
            wake_capture(&sess.input_wake);
        }
        E2eePayload::E2eePing {
            nonce,
            client_ts_ms,
        } => {
            let m = sess.stream_metrics.lock().unwrap().clone();
            let pong = E2eePayload::E2eePong {
                nonce,
                client_ts_ms,
                capture_ms: m.capture_ms,
                encode_ms: m.encode_ms,
                bitrate_kbps: m.bitrate_kbps,
                video_backend: m.video_backend,
                audio_backend: m.audio_backend,
                fps_actual: m.fps_actual,
            };
            send_encrypted_payload(session_id, ChannelId::Telemetry, &pong, &sess.cipher, out_tx);
        }
        E2eePayload::ViewerFeedback {
            decode_queue_depth,
            rtt_ms,
            dropped_frames,
            ..
        } => {
            let mut m = sess.stream_metrics.lock().unwrap();
            let congested = decode_queue_depth >= 4 || rtt_ms >= 180 || dropped_frames > 0;
            if congested {
                // Step down smoothly (multiplicative decrease) on congestion/Wi-Fi jitter
                m.abr_bitrate_kbps = ((m.abr_bitrate_kbps * 7) / 10).max(1800);
                m.abr_fps_cap = m.abr_fps_cap.saturating_sub(6).max(15);
                m.abr_quality_drop = (m.abr_quality_drop + 6).min(24);
            } else if rtt_ms < 85 && decode_queue_depth <= 1 {
                // Additive recovery when link is clean
                m.abr_bitrate_kbps = (m.abr_bitrate_kbps + 1200).min(16_000);
                m.abr_fps_cap = (m.abr_fps_cap + 4).min(60);
                m.abr_quality_drop = m.abr_quality_drop.saturating_sub(3);
            }
            m.last_feedback_at = Some(Instant::now());
        }
        E2eePayload::MouseMove { x, y } if caps.input_control => {
            let mon = sess.stream_cfg.lock().unwrap().monitor_id;
            input_ctrl.mouse_move(mon, x, y);
            wake_capture(&sess.input_wake);
        }
        E2eePayload::MouseDelta { dx, dy } if caps.input_control => {
            input_ctrl.mouse_delta(dx, dy);
            wake_capture(&sess.input_wake);
        }
        E2eePayload::MouseButton {
            button,
            pressed,
            x,
            y,
        } if caps.input_control => {
            let mon = sess.stream_cfg.lock().unwrap().monitor_id;
            input_ctrl.mouse_button(mon, button, pressed, x, y);
            wake_capture(&sess.input_wake);
        }
        E2eePayload::MouseWheel { dx, dy } if caps.input_control => {
            input_ctrl.mouse_wheel(dx, dy);
            wake_capture(&sess.input_wake);
        }
        E2eePayload::KeyEvent {
            code,
            key,
            pressed,
            ctrl,
            alt,
            shift,
            meta,
        } if caps.input_control => {
            // If this is a paste shortcut, ensure all queued ClipboardSync / ClipboardImage /
            // ClipboardFilesStage writes finish committing to the OS clipboard BEFORE Ctrl+V fires!
            let is_paste = pressed
                && (((ctrl || meta) && code == "KeyV") || (shift && code == "Insert"));
            if is_paste && caps.clipboard {
                input_ctrl.wait_clipboard_barrier(Arc::clone(&sess.clip_barrier));
            }
            let is_copy_combo = (ctrl || meta)
                && (code == "KeyC" || code == "KeyX" || code == "Insert");
            input_ctrl.key_event(&code, &key, pressed, ctrl, alt, shift, meta);
            if is_copy_combo {
                if let Some(ref tx) = sess.clip_cmd_tx {
                    let _ = tx.send(ClipboardWorkerCmd::WakePoll);
                }
            }
            wake_capture(&sess.input_wake);
        }
        E2eePayload::TextInput { text } if caps.input_control => {
            input_ctrl.text_input(&text);
            wake_capture(&sess.input_wake);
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
            wake_capture(&sess.input_wake);
        }
        E2eePayload::ClipboardSync { text } if caps.clipboard => {
            if let Some(ref tx) = sess.clip_cmd_tx {
                let seq = sess.clip_barrier.begin_write();
                if tx.send(ClipboardWorkerCmd::WriteText { seq, text }).is_err() {
                    sess.clip_barrier.finish_write(seq);
                }
            }
        }
        E2eePayload::ClipboardImage { png_b64, .. } if caps.clipboard => {
            if let Some(ref tx) = sess.clip_cmd_tx {
                let seq = sess.clip_barrier.begin_write();
                if tx
                    .send(ClipboardWorkerCmd::WriteImage { seq, png_b64 })
                    .is_err()
                {
                    sess.clip_barrier.finish_write(seq);
                }
            }
        }
        E2eePayload::ClipboardFilesStage {
            batch_id,
            filenames,
        } if caps.clipboard && caps.file_transfer => {
            if let Some(ref tx) = sess.clip_cmd_tx {
                let seq = sess.clip_barrier.begin_write();
                if tx
                    .send(ClipboardWorkerCmd::StageFiles {
                        seq,
                        batch_id,
                        filenames,
                    })
                    .is_err()
                {
                    sess.clip_barrier.finish_write(seq);
                }
            }
        }
        E2eePayload::FileListReq { req_id, path } if caps.file_transfer => {
            let confined = !caps.shell;
            let resp = sess.file_mgr.lock().unwrap().list_dir(req_id, &path, confined);
            send_encrypted_payload(session_id, ChannelId::Files, &resp, &sess.cipher, out_tx);
        }
        E2eePayload::FileDownloadReq { transfer_id, path } if caps.file_transfer => {
            let is_offered_clip = (transfer_id.starts_with("cbdl_")
                || transfer_id.starts_with("dl_clip_"))
                && caps.clipboard
                && clipboard::is_offered_clipboard_path(&sess.clipboard_tracker, &path);
            let confined = !caps.shell && !is_offered_clip;
            let cipher = Arc::clone(&sess.cipher);
            let tx = out_tx.clone();
            let bulk = Arc::clone(pending_bulk);
            let sid = session_id.to_string();
            let stop_rx = sess.stop_tx.subscribe();
            let live_caps_ref = Arc::clone(&control.capabilities);
            let granted_caps_ref = Arc::clone(&sess.granted_caps);
            std::thread::spawn(move || {
                let res = files::FileManager::stream_file_chunks(
                    transfer_id.clone(),
                    &path,
                    confined,
                    |chunk| {
                        let allowed = granted_caps_ref
                            .lock()
                            .unwrap()
                            .intersect(*live_caps_ref.lock().unwrap())
                            .file_transfer;
                        if !allowed {
                            return false;
                        }
                        // Pace bulk file chunks so downloads never head-of-line block live video or PTY shell!
                        while bulk.load(Ordering::Relaxed) >= 4 {
                            if *stop_rx.borrow()
                                || !granted_caps_ref
                                    .lock()
                                    .unwrap()
                                    .intersect(*live_caps_ref.lock().unwrap())
                                    .file_transfer
                            {
                                return false;
                            }
                            std::thread::sleep(Duration::from_millis(4));
                        }
                        if *stop_rx.borrow() {
                            return false;
                        }
                        send_bulk_encrypted_payload(&sid, ChannelId::Files, &chunk, &cipher, &bulk, &tx)
                    },
                );
                if let Err(e) = res {
                    let ack = E2eePayload::FileTransferAck {
                        transfer_id,
                        ok: false,
                        message: e.to_string(),
                    };
                    send_encrypted_payload(&sid, ChannelId::Files, &ack, &cipher, &tx);
                }
            });
        }
        E2eePayload::FileUploadStart {
            transfer_id,
            dest_dir,
            filename,
            ..
        } if caps.file_transfer => {
            // Clipboard staging uploads require BOTH clipboard AND file_transfer capabilities;
            // prevents bypassing confined upload mode when host disabled Clipboard Sync!
            if dest_dir.starts_with("__kestrel_clipboard__/") && !caps.clipboard {
                let ack = E2eePayload::FileTransferAck {
                    transfer_id,
                    ok: false,
                    message: "clipboard capability is disabled on this host".into(),
                };
                send_encrypted_payload(session_id, ChannelId::Files, &ack, &sess.cipher, out_tx);
                return;
            }
            let confined = !caps.shell;
            let ack = sess
                .file_mgr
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
            if let Some(ack) = sess.file_mgr.lock().unwrap().write_upload_chunk(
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
            let (sh_tx, mut sh_rx) = mpsc::channel::<E2eePayload>(64);
            if sess
                .shell_mgr
                .lock()
                .unwrap()
                .open_shell(shell_id.clone(), cols, rows, sh_tx)
                .is_ok()
            {
                let sid = session_id.to_string();
                let cipher = Arc::clone(&sess.cipher);
                let out = out_tx.clone();
                let live_caps_ref = Arc::clone(&control.capabilities);
                let granted_caps_ref = Arc::clone(&sess.granted_caps);
                let mut stop_rx = sess.stop_tx.subscribe();
                tokio::spawn(async move {
                    loop {
                        let ev = tokio::select! {
                            _ = stop_rx.changed() => {
                                if *stop_rx.borrow() {
                                    break;
                                }
                                continue;
                            }
                            maybe = sh_rx.recv() => match maybe {
                                Some(ev) => ev,
                                None => break,
                            }
                        };
                        let shell_allowed = granted_caps_ref
                            .lock()
                            .unwrap()
                            .intersect(*live_caps_ref.lock().unwrap())
                            .shell;
                        if !shell_allowed {
                            break;
                        }
                        if !send_encrypted_payload(&sid, ChannelId::Shell, &ev, &cipher, &out) {
                            break;
                        }
                    }
                });
            }
        }
        E2eePayload::ShellInput { shell_id, data_b64 } if caps.shell => {
            sess.shell_mgr.lock().unwrap().write_input(&shell_id, &data_b64);
        }
        E2eePayload::ShellResize {
            shell_id,
            cols,
            rows,
        } if caps.shell => {
            sess.shell_mgr.lock().unwrap().resize(&shell_id, cols, rows);
        }
        E2eePayload::ShellClose { shell_id } if caps.shell => {
            sess.shell_mgr.lock().unwrap().close(&shell_id);
        }
        E2eePayload::ChatMessage { sender, text, .. } => {
            push_chat_capped(
                &mut control.status.lock().unwrap().chat_messages,
                sender.clone(),
                text.clone(),
            );
            tray::notify_incoming_chat(control, &sender, &text);
        }
        E2eePayload::PluginMessage {
            plugin_id,
            action,
            payload_json,
        } if plugin_id == "system-inspector" => match action.as_str() {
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
                    payload_json: serde_json::json!({ "ok": ok, "message": message }).to_string(),
                };
                send_encrypted_payload(session_id, ChannelId::Plugin, &resp, &sess.cipher, out_tx);
            }
            "set_resolution" if caps.view_screen && caps.input_control => {
                let parsed = serde_json::from_str::<serde_json::Value>(&payload_json).ok();
                let monitor_id = parsed
                    .as_ref()
                    .and_then(|v| v.get("monitor_id").and_then(|m| m.as_u64()))
                    .unwrap_or(0) as u32;
                let width = parsed
                    .as_ref()
                    .and_then(|v| v.get("width").and_then(|w| w.as_u64()))
                    .unwrap_or(0) as u32;
                let height = parsed
                    .as_ref()
                    .and_then(|v| v.get("height").and_then(|h| h.as_u64()))
                    .unwrap_or(0) as u32;
                let sid = session_id.to_string();
                let cipher = Arc::clone(&sess.cipher);
                let stream_cfg = Arc::clone(&sess.stream_cfg);
                let input_wake = Arc::clone(&sess.input_wake);
                let tx = out_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let (ok, message) =
                        headless_display::set_display_resolution(monitor_id, width, height);
                    if ok {
                        stream_cfg.lock().unwrap().force_keyframe = true;
                        wake_capture(&input_wake);
                    }
                    let monitors = capture::list_monitors();
                    let resp = E2eePayload::PluginMessage {
                        plugin_id: "system-inspector".into(),
                        action: "action_result".into(),
                        payload_json: serde_json::json!({
                            "ok": ok,
                            "message": message,
                            "monitors": monitors,
                        })
                        .to_string(),
                    };
                    send_encrypted_payload(&sid, ChannelId::Plugin, &resp, &cipher, &tx);
                });
            }
            "maintenance" if caps.shell => {
                let cmd = serde_json::from_str::<serde_json::Value>(&payload_json)
                    .ok()
                    .and_then(|v| v.get("cmd").and_then(|c| c.as_str()).map(|s| s.to_string()))
                    .unwrap_or_default();
                let sid = session_id.to_string();
                let cipher = Arc::clone(&sess.cipher);
                let tx = out_tx.clone();
                tokio::task::spawn_blocking(move || {
                    let (ok, message) = diagnostics::run_maintenance_command(&cmd);
                    let resp = E2eePayload::PluginMessage {
                        plugin_id: "system-inspector".into(),
                        action: "action_result".into(),
                        payload_json: serde_json::json!({ "ok": ok, "message": message })
                            .to_string(),
                    };
                    send_encrypted_payload(&sid, ChannelId::Plugin, &resp, &cipher, &tx);
                });
            }
            _ => {}
        },
        _ => {}
    }
}
