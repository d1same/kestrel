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
    /// Live ping/pong for latency display.
    Ping {
        nonce: u64,
    },
    Pong {
        nonce: u64,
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

    // --- Clipboard ---
    ClipboardSync {
        text: String,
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

/// Audit log record stored in SQLite.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuditLogEntry {
    pub id: i64,
    pub timestamp: String,
    pub actor: String,
    pub event_type: String,
    pub device_id: Option<String>,
    pub remote_ip: Option<String>,
    pub details: String,
}
