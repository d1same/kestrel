use serde::{Deserialize, Serialize};

/// Protocol version for forward-compatible negotiation.
pub const PROTOCOL_VERSION: u16 = 1;

/// Granular capability bitmask negotiated per E2EE session.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Capabilities {
    pub view_screen: bool,
    pub input_control: bool,
    pub clipboard: bool,
    pub file_transfer: bool,
    pub shell: bool,
    pub audio: bool,
    pub privacy_curtain: bool,
    pub annotation: bool,
}

impl Capabilities {
    pub fn full() -> Self {
        Self {
            view_screen: true,
            input_control: true,
            clipboard: true,
            file_transfer: true,
            shell: true,
            audio: true,
            privacy_curtain: true,
            annotation: true,
        }
    }

    pub fn quick_support_default() -> Self {
        Self {
            view_screen: true,
            input_control: true,
            clipboard: true,
            file_transfer: false,
            shell: false,
            audio: false,
            privacy_curtain: false,
            annotation: true,
        }
    }

    /// Intersect requested capabilities with host-allowed capabilities.
    pub fn intersect(self, other: Self) -> Self {
        Self {
            view_screen: self.view_screen && other.view_screen,
            input_control: self.input_control && other.input_control,
            clipboard: self.clipboard && other.clipboard,
            file_transfer: self.file_transfer && other.file_transfer,
            shell: self.shell && other.shell,
            audio: self.audio && other.audio,
            privacy_curtain: self.privacy_curtain && other.privacy_curtain,
            annotation: self.annotation && other.annotation,
        }
    }

    /// Canonical deterministic bytes for cryptographic transcript signing.
    pub fn to_bitmask(self) -> u32 {
        let mut mask = 0u32;
        if self.view_screen { mask |= 1 << 0; }
        if self.input_control { mask |= 1 << 1; }
        if self.clipboard { mask |= 1 << 2; }
        if self.file_transfer { mask |= 1 << 3; }
        if self.shell { mask |= 1 << 4; }
        if self.audio { mask |= 1 << 5; }
        if self.privacy_curtain { mask |= 1 << 6; }
        if self.annotation { mask |= 1 << 7; }
        mask
    }
}

/// Logical multiplexed channel IDs inside an E2EE session.
/// Adding future features only requires defining a new ChannelId (>= 0x80 for custom plugins).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[repr(u8)]
pub enum ChannelId {
    Control = 0x00,
    Video = 0x01,
    Input = 0x02,
    Clipboard = 0x03,
    Files = 0x04,
    Shell = 0x05,
    Audio = 0x06,
    Telemetry = 0x07,
    Annotation = 0x08,
    Chat = 0x09,
    Cursor = 0x0A,
    Plugin = 0x80,
}

impl ChannelId {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0x00 => Some(Self::Control),
            0x01 => Some(Self::Video),
            0x02 => Some(Self::Input),
            0x03 => Some(Self::Clipboard),
            0x04 => Some(Self::Files),
            0x05 => Some(Self::Shell),
            0x06 => Some(Self::Audio),
            0x07 => Some(Self::Telemetry),
            0x08 => Some(Self::Annotation),
            0x09 => Some(Self::Chat),
            0x0A => Some(Self::Cursor),
            0x80 => Some(Self::Plugin),
            _ => None,
        }
    }
}

/// Device operating system classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeviceOs {
    Windows,
    Macos,
    Linux,
    Other,
}

/// Whether a host is permanently enrolled or a one-time Quick Support guest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccessMode {
    Permanent,
    QuickOneTime,
}

/// Live machine telemetry reported to the dashboard.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceTelemetry {
    pub cpu_percent: f32,
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
    pub uptime_secs: u64,
    pub monitors: Vec<MonitorInfo>,
    pub mac_addresses: Vec<String>,
    pub preview_jpeg_b64: Option<String>,
    #[serde(default)]
    pub agent_build: Option<String>,
    #[serde(default)]
    pub input_ready: Option<bool>,
    #[serde(default)]
    pub screen_ready: Option<bool>,
    #[serde(default)]
    pub disk_percent: Option<f32>,
    #[serde(default)]
    pub disk_free_gb: Option<f32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub id: u32,
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
}

/// Public metadata of a device visible on the Fleet Dashboard.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DeviceSummary {
    pub device_id: String,
    pub name: String,
    pub os: DeviceOs,
    pub os_version: String,
    pub arch: String,
    pub public_key_b64: String,
    pub access_mode: AccessMode,
    pub online: bool,
    pub latency_ms: Option<u32>,
    pub connection_path: String,
    pub capabilities: Capabilities,
    pub last_seen: String,
    pub telemetry: Option<DeviceTelemetry>,
    pub pairing_code_active: bool,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub group: String,
    #[serde(default)]
    pub pinned: bool,
    #[serde(default)]
    pub auto_curtain: bool,
    #[serde(default)]
    pub auto_block_input: bool,
    #[serde(default)]
    pub auto_lock_on_disconnect: bool,
    #[serde(default = "default_rollout_channel")]
    pub rollout_channel: String,
}

fn default_rollout_channel() -> String {
    "stable".into()
}

/// Messages sent over the signaling WebSocket between Agent <-> Server <-> Controller.
/// Note: `RelayCiphertext` carries strictly opaque E2EE bytes that the server cannot decrypt.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum SignalMessage {
    /// Agent registers on connect with its Ed25519 identity.
    AgentHello {
        protocol_version: u16,
        device_id: String,
        name: String,
        os: DeviceOs,
        os_version: String,
        arch: String,
        public_key_b64: String,
        access_mode: AccessMode,
        enroll_token: Option<String>,
        pairing_code: Option<String>,
        capabilities: Capabilities,
        /// Ed25519 signature over `device_id|timestamp` proving key ownership.
        timestamp: i64,
        signature_b64: String,
    },
    AgentRegistered {
        device_id: String,
        server_time: i64,
    },
    AgentHeartbeat {
        device_id: String,
        telemetry: DeviceTelemetry,
        capabilities: Capabilities,
    },
    /// Controller requests a new E2EE session with a target host.
    SessionRequest {
        session_id: String,
        target_device_id: String,
        controller_name: String,
        client_eph_pub_b64: String,
        requested_caps: Capabilities,
        pairing_code: Option<String>,
    },
    /// Host accepts the session and returns its signed ephemeral X25519 public key.
    SessionAccept {
        session_id: String,
        host_eph_pub_b64: String,
        host_identity_pub_b64: String,
        transcript_sig_b64: String,
        granted_caps: Capabilities,
        monitors: Vec<MonitorInfo>,
    },
    /// Host or server rejects a session request.
    SessionReject {
        session_id: String,
        reason: String,
    },
    /// Blind E2EE encrypted frame routed transparently by kestrel-server.
    RelayCiphertext {
        session_id: String,
        channel: u8,
        seq: u64,
        /// Base64-encoded AES-256-GCM ciphertext + 16-byte auth tag.
        ciphertext_b64: String,
    },
    /// Explicit teardown from either peer (e.g. Host Panic Kill Switch or Controller Disconnect).
    SessionClose {
        session_id: String,
        reason: String,
    },
    /// Wake-on-LAN request forwarded to an online agent on the same LAN.
    WakeOnLan {
        mac_address: String,
    },
    /// Authenticated out-of-band host maintenance action (e.g. `"reboot"`, `"update_now"`) from Fleet Dashboard
    /// so operators can reboot or update Windows/macOS/Linux hosts even without opening a remote desktop session.
    HostAction {
        action: String,
    },
    /// Authenticated out-of-band Fleet RMM request (Patch Management, Services, Saved Scripts).
    /// Supports optional operator Ed25519 zero-trust signatures (`operator_pub_b64`, `operator_sig_b64`)
    /// so hardened agents reject unsigned server commands even if the relay server is compromised.
    RmmRequest {
        request_id: String,
        op: RmmOp,
        #[serde(default)]
        operator_pub_b64: Option<String>,
        #[serde(default)]
        operator_sig_b64: Option<String>,
    },
    /// Result of a Fleet RMM request sent back by a Permanent Host Agent.
    RmmResponse {
        request_id: String,
        ok: bool,
        payload_json: String,
        error: Option<String>,
    },
    /// Live ping/pong for relay latency display.
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
    },
    /// Optional WebRTC / P2P signaling relayed opaquely between active session peers.
    RtcOffer {
        session_id: String,
        sdp: String,
    },
    RtcAnswer {
        session_id: String,
        sdp: String,
    },
    RtcIceCandidate {
        session_id: String,
        candidate: String,
    },
    Error {
        message: String,
    },
}

/// Decrypted application payloads exchanged end-to-end inside `RelayCiphertext`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum E2eePayload {
    // --- Control / Stream Settings ---
    StreamConfig {
        monitor_id: u32,
        fps: u8,
        quality: u8,
        scale: f32,
        paused: bool,
        #[serde(default)]
        lossless_sharpen: bool,
        #[serde(default)]
        native_res: bool,
        #[serde(default)]
        prefer_hw_h264: bool,
        #[serde(default)]
        audio_enabled: bool,
    },
    RequestKeyframe,
    UpdateCapabilities {
        granted_caps: Capabilities,
    },
    PrivacyCurtain {
        enabled: bool,
    },
    BlockRemoteInput {
        enabled: bool,
    },
    SpecialAction {
        action: SpecialActionKind,
    },
    /// End-to-end controller <-> host ping/pong measuring true host RTT & pipeline timings.
    E2eePing {
        nonce: u64,
        client_ts_ms: u64,
    },
    E2eePong {
        nonce: u64,
        client_ts_ms: u64,
        capture_ms: u16,
        encode_ms: u16,
        bitrate_kbps: u32,
        video_backend: String,
        audio_backend: String,
        fps_actual: u8,
    },
    /// Viewer telemetry feedback driving live Adaptive Bitrate (ABR) & FPS control on the host.
    ViewerFeedback {
        last_frame_id: u64,
        decode_queue_depth: u16,
        fps_received: u8,
        rtt_ms: u16,
        dropped_frames: u32,
    },
    /// Active video/audio backend capability report from host to viewer.
    StreamStatus {
        video_backend: String,
        audio_backend: String,
        hw_h264_available: bool,
        audio_available: bool,
        #[serde(default)]
        note: Option<String>,
    },
    /// Zero-exposure E2EE Quick-Support pairing verification (never exposed to relay).
    PairingVerify {
        proof_hex: String,
    },
    PairingVerified {
        ok: bool,
        #[serde(default)]
        reason: Option<String>,
    },
    /// Separate hardware cursor shape & visibility updates for zero-lag local cursor rendering.
    CursorUpdate {
        cursor_id: u64,
        css_kind: String,
        hotspot_x: u16,
        hotspot_y: u16,
        width: u16,
        height: u16,
        #[serde(default)]
        rgba_png_b64: Option<String>,
        visible: bool,
    },
    /// Relative mouse delta for Pointer Lock (3D viewports, CAD, games).
    MouseDelta {
        dx: i32,
        dy: i32,
    },

    // --- Video Frame (Encoded JPEG/WebP/Tile or H.264 chunk) ---
    VideoFrame {
        frame_id: u64,
        monitor_id: u32,
        width: u32,
        height: u32,
        codec: VideoCodec,
        is_keyframe: bool,
        /// Optional sub-rectangle for dirty-tile delta updates.
        rect: Option<FrameRect>,
        data_b64: String,
        capture_ms: u16,
    },

    // --- Input Control ---
    MouseMove {
        /// Normalized 0.0..1.0 across active monitor.
        x: f32,
        y: f32,
    },
    MouseButton {
        button: MouseBtn,
        pressed: bool,
        x: f32,
        y: f32,
    },
    MouseWheel {
        dx: i32,
        dy: i32,
    },
    KeyEvent {
        code: String,
        key: String,
        pressed: bool,
        ctrl: bool,
        alt: bool,
        shift: bool,
        meta: bool,
    },
    TextInput {
        text: String,
    },

    // --- Clipboard (Text, PNG Image & OS File Copy/Paste) ---
    ClipboardSync {
        text: String,
    },
    ClipboardImage {
        png_b64: String,
        width: u32,
        height: u32,
    },
    ClipboardFilesOffer {
        batch_id: String,
        files: Vec<ClipboardFileEntry>,
    },
    ClipboardFilesStage {
        batch_id: String,
        filenames: Vec<String>,
    },

    // --- File Browser & Encrypted Chunked Transfer ---
    FileListReq {
        req_id: String,
        path: String,
    },
    FileListResp {
        req_id: String,
        path: String,
        entries: Vec<FileEntry>,
        error: Option<String>,
    },
    FileDownloadReq {
        transfer_id: String,
        path: String,
    },
    FileChunk {
        transfer_id: String,
        filename: String,
        offset: u64,
        total_size: u64,
        data_b64: String,
        blake3_hex: Option<String>,
        is_last: bool,
    },
    FileUploadStart {
        transfer_id: String,
        dest_dir: String,
        filename: String,
        total_size: u64,
    },
    FileTransferAck {
        transfer_id: String,
        ok: bool,
        message: String,
    },

    // --- Headless PTY Shell ---
    ShellOpen {
        shell_id: String,
        cols: u16,
        rows: u16,
    },
    ShellInput {
        shell_id: String,
        data_b64: String,
    },
    ShellOutput {
        shell_id: String,
        data_b64: String,
    },
    ShellResize {
        shell_id: String,
        cols: u16,
        rows: u16,
    },
    ShellClose {
        shell_id: String,
    },

    // --- Support Chat & On-Screen Laser Annotation ---
    ChatMessage {
        sender: String,
        text: String,
        timestamp: i64,
    },
    AnnotationPoint {
        x: f32,
        y: f32,
        color: String,
        clear: bool,
    },

    // --- Extensible Custom Plugin Envelope ---
    PluginMessage {
        plugin_id: String,
        action: String,
        payload_json: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpecialActionKind {
    CtrlAltDel,
    LockScreen,
    WinKey,
    AltTab,
    TaskManager,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    Jpeg,
    PngLossless,
    Webp,
    H264,
    Av1,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct FrameRect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MouseBtn {
    Left,
    Right,
    Middle,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileEntry {
    pub name: String,
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
    pub modified: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ClipboardFileEntry {
    pub name: String,
    pub path: String,
    pub size: u64,
}

/// Audit log record stored in SQLite (with tamper-evident SHA-256 hash chain).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditLogEntry {
    pub id: i64,
    pub timestamp: String,
    pub actor: String,
    pub event_type: String,
    pub device_id: Option<String>,
    pub remote_ip: Option<String>,
    pub details: String,
    #[serde(default)]
    pub prev_hash: Option<String>,
    #[serde(default)]
    pub entry_hash: Option<String>,
}

/// Out-of-band Fleet RMM operations executed by Permanent Host Agents.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum RmmOp {
    ScanUpdates,
    InstallUpdates {
        #[serde(default)]
        packages: Vec<String>,
        #[serde(default)]
        include_os: bool,
    },
    ListServices,
    ServiceAction {
        name: String,
        action: String,
    },
    RunScript {
        shell: String,
        script: String,
        #[serde(default = "default_rmm_script_timeout")]
        timeout_secs: u16,
    },
    ListSoftware,
    SoftwareAction {
        action: String,
        package_id: String,
        #[serde(default)]
        manager: Option<String>,
    },
    EventLogs {
        #[serde(default = "default_event_log_limit")]
        max_entries: u16,
        #[serde(default = "default_event_log_level")]
        level: String,
    },
    DiskHealth,
    PowerAction {
        action: String,
    },
}

fn default_rmm_script_timeout() -> u16 {
    60
}

fn default_event_log_limit() -> u16 {
    50
}

fn default_event_log_level() -> String {
    "error".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PendingPatch {
    pub id: String,
    pub name: String,
    pub current_version: String,
    pub available_version: String,
    pub source: String,
    #[serde(default)]
    pub is_security: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchScanReport {
    pub checked_at: String,
    pub package_manager: String,
    pub updates: Vec<PendingPatch>,
    pub reboot_required: bool,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PatchInstallResult {
    pub ok: bool,
    pub installed_count: usize,
    pub reboot_required: bool,
    pub summary: String,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceInfo {
    pub name: String,
    pub display_name: String,
    pub status: String,
    pub start_type: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScriptRunResult {
    pub ok: bool,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub timed_out: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledSoftwareItem {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub publisher: String,
    #[serde(default)]
    pub package_id: String,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub install_date: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoftwareInventoryReport {
    pub collected_at: String,
    pub package_manager: String,
    pub items: Vec<InstalledSoftwareItem>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SoftwareActionResult {
    pub ok: bool,
    pub action: String,
    pub package_id: String,
    pub summary: String,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SystemEventEntry {
    pub timestamp: String,
    pub level: String,
    pub source: String,
    #[serde(default)]
    pub event_id: Option<String>,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventLogsReport {
    pub collected_at: String,
    pub log_source: String,
    pub entries: Vec<SystemEventEntry>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskHealthItem {
    pub name: String,
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub media_type: String,
    pub health_status: String,
    #[serde(default)]
    pub size_gb: f32,
    #[serde(default)]
    pub temperature_c: Option<i32>,
    #[serde(default)]
    pub wear_percent: Option<u8>,
    #[serde(default)]
    pub power_on_hours: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskHealthReport {
    pub collected_at: String,
    pub encryption_status: String,
    #[serde(default)]
    pub encryption_details: String,
    pub disks: Vec<DiskHealthItem>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum UserRole {
    #[default]
    Admin,
    Technician,
    Viewer,
}

impl UserRole {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Admin => "admin",
            Self::Technician => "technician",
            Self::Viewer => "viewer",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "admin" => Some(Self::Admin),
            "technician" | "tech" => Some(Self::Technician),
            "viewer" | "readonly" | "read_only" => Some(Self::Viewer),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BrandingConfig {
    pub brand_name: String,
    pub tagline: String,
    pub accent_color: String,
    #[serde(default)]
    pub logo_data_url: Option<String>,
}

impl Default for BrandingConfig {
    fn default() -> Self {
        Self {
            brand_name: "Kestrel".into(),
            tagline: "Zero-Port E2EE Remote Desktop & RMM".into(),
            accent_color: "#f97316".into(),
            logo_data_url: None,
        }
    }
}

/// Portal bootstrap configuration embedded into a downloaded installer or executable filename
/// (`<base>__ksl_<base64url>.exe`) without modifying a single byte of the binary, preserving
/// Authenticode / SHA-256 integrity across all platforms.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BootstrapConfig {
    pub server: String,
    pub token: Option<String>,
}

const B64URL_ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

fn b64url_encode_nopad(input: &[u8]) -> String {
    let mut out = String::with_capacity((input.len() * 4).div_ceil(3));
    let mut i = 0;
    while i < input.len() {
        let b0 = input[i];
        let b1 = if i + 1 < input.len() { input[i + 1] } else { 0 };
        let b2 = if i + 2 < input.len() { input[i + 2] } else { 0 };
        out.push(B64URL_ALPHA[(b0 >> 2) as usize] as char);
        out.push(B64URL_ALPHA[(((b0 & 0x03) << 4) | (b1 >> 4)) as usize] as char);
        if i + 1 < input.len() {
            out.push(B64URL_ALPHA[(((b1 & 0x0F) << 2) | (b2 >> 6)) as usize] as char);
        }
        if i + 2 < input.len() {
            out.push(B64URL_ALPHA[(b2 & 0x3F) as usize] as char);
        }
        i += 3;
    }
    out
}

fn b64url_decode_nopad(input: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(input.len());
    for b in input.bytes() {
        let v = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            b'=' => continue,
            _ => return None,
        };
        vals.push(v);
    }
    if vals.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    let mut i = 0;
    while i < vals.len() {
        let v0 = vals[i];
        let v1 = *vals.get(i + 1)?;
        out.push((v0 << 2) | (v1 >> 4));
        if let Some(&v2) = vals.get(i + 2) {
            out.push((v1 << 4) | (v2 >> 2));
            if let Some(&v3) = vals.get(i + 3) {
                out.push((v2 << 6) | v3);
            }
        }
        i += 4;
    }
    Some(out)
}

/// Encode server URL + optional enrollment/support token into a filename-safe `__ksl_<b64url>` tag.
pub fn encode_bootstrap_tag(server: &str, token: Option<&str>) -> String {
    let payload = match token.map(str::trim).filter(|t| !t.is_empty()) {
        Some(tok) => format!("{}|{}", server.trim(), tok),
        None => server.trim().to_string(),
    };
    format!("__ksl_{}", b64url_encode_nopad(payload.as_bytes()))
}

/// Extract a pre-configured `BootstrapConfig` from a filename such as
/// `Kestrel-HostAgent-Setup__ksl_aHR0cHM6Ly9... (1).exe`.
pub fn decode_bootstrap_from_filename(filename: &str) -> Option<BootstrapConfig> {
    let idx = filename.find("__ksl_")?;
    let rest = &filename[idx + 6..];
    let encoded: String = rest
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    if encoded.len() < 8 || encoded.len() > 220 {
        return None;
    }
    let bytes = b64url_decode_nopad(&encoded)?;
    let decoded = String::from_utf8(bytes).ok()?;
    if decoded.bytes().any(|b| b.is_ascii_control() || b.is_ascii_whitespace()) {
        return None;
    }
    let (server_raw, token_raw) = match decoded.split_once('|') {
        Some((s, t)) => (s, Some(t)),
        None => (decoded.as_str(), None),
    };
    if !(server_raw.starts_with("https://")
        || server_raw.starts_with("http://")
        || server_raw.starts_with("wss://")
        || server_raw.starts_with("ws://"))
    {
        return None;
    }
    let token = token_raw
        .map(str::trim)
        .filter(|t| !t.is_empty() && t.len() <= 160)
        .map(|t| t.to_string());
    Some(BootstrapConfig {
        server: server_raw.to_string(),
        token,
    })
}

pub fn decode_bootstrap_from_path(path: &std::path::Path) -> Option<BootstrapConfig> {
    let name = path.file_name()?.to_str()?;
    decode_bootstrap_from_filename(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bootstrap_filename_roundtrip_and_duplicate_suffix() {
        let tag = encode_bootstrap_tag("https://remote.example.com", Some("ksl_enroll_abcdef123456"));
        let fname = format!("Kestrel-HostAgent-Setup{} (1).exe", tag);
        let parsed = decode_bootstrap_from_filename(&fname).expect("decode with (1) suffix");
        assert_eq!(parsed.server, "https://remote.example.com");
        assert_eq!(parsed.token.as_deref(), Some("ksl_enroll_abcdef123456"));

        let console_tag = encode_bootstrap_tag("https://remote.example.com", None);
        let console_fname = format!("Kestrel-Console-Setup{}.exe", console_tag);
        let parsed_console = decode_bootstrap_from_filename(&console_fname).expect("decode console");
        assert_eq!(parsed_console.server, "https://remote.example.com");
        assert_eq!(parsed_console.token, None);

        // Reject dangerous schemes
        let bad = format!("Evil{}.exe", encode_bootstrap_tag("javascript:alert(1)", None));
        assert!(decode_bootstrap_from_filename(&bad).is_none());
    }
}
