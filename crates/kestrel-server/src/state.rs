use crate::auth::AuthManager;
use crate::db::{Database, StoredDevice};
use axum::body::Bytes;
use dashmap::DashMap;
use kestrel_proto::{AccessMode, Capabilities, DeviceOs, DeviceSummary, DeviceTelemetry, SignalMessage};
use std::sync::Arc;
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub enum OutgoingWs {
    Signal(Box<SignalMessage>),
    Binary(Bytes),
    Ping(Bytes),
}

impl OutgoingWs {
    #[inline]
    pub fn signal(msg: SignalMessage) -> Self {
        Self::Signal(Box::new(msg))
    }
}

pub type WsSender = mpsc::Sender<OutgoingWs>;

pub const WS_QUEUE_CAPACITY: usize = 256;
/// Small bounded low-latency media lane per client so Wi-Fi/mobile congestion never queues
/// 4-6 seconds of stale video in the relay!
pub const WS_MEDIA_QUEUE_CAPACITY: usize = 6;

#[derive(Clone)]
pub struct ConnectedAgent {
    pub conn_id: u64,
    pub device_id: String,
    pub name: String,
    pub os: DeviceOs,
    pub os_version: String,
    pub arch: String,
    pub public_key_b64: String,
    pub access_mode: AccessMode,
    pub capabilities: Capabilities,
    pub pairing_code: Option<String>,
    /// True when the host agent verifies the 6-digit pairing code end-to-end without sending it
    /// in plaintext to the blind relay (`AgentHello.pairing_code == Some("blind")`).
    pub pairing_blind: bool,
    pub pairing_attempts: u8,
    pub pairing_expires_at: Option<chrono::DateTime<chrono::Utc>>,
    pub telemetry: Option<DeviceTelemetry>,
    pub latency_ms: Option<u32>,
    pub remote_ip: String,
    pub tx: WsSender,
    pub last_persisted: std::time::Instant,
}

#[derive(Clone)]
pub struct ActiveSession {
    pub device_id: String,
    pub agent_conn_id: u64,
    pub client_conn_id: u64,
    pub agent_tx: WsSender,
    pub client_tx: WsSender,
    pub client_media_tx: WsSender,
    pub frames_relayed: Arc<std::sync::atomic::AtomicU64>,
    pub media_dropped: Arc<std::sync::atomic::AtomicU64>,
}

#[derive(Clone)]
pub struct WsTicketEntry {
    pub username: String,
    pub session_token: Option<String>,
    pub expires_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone)]
pub struct RmmReply {
    pub ok: bool,
    pub payload_json: String,
    pub error: Option<String>,
}

pub struct PendingRmmEntry {
    pub device_id: String,
    pub agent_conn_id: u64,
    pub reply_tx: tokio::sync::oneshot::Sender<RmmReply>,
}

struct PendingRmmGuard<'a> {
    map: &'a DashMap<String, PendingRmmEntry>,
    req_id: String,
}

impl Drop for PendingRmmGuard<'_> {
    fn drop(&mut self) {
        self.map.remove(&self.req_id);
    }
}

pub struct AppState {
    pub db: Arc<Database>,
    pub auth: Arc<AuthManager>,
    pub agents: DashMap<String, ConnectedAgent>,
    pub sessions: DashMap<String, ActiveSession>,
    pub pending_rmm: DashMap<String, PendingRmmEntry>,
    pub enroll_token: std::sync::RwLock<String>,
    pub trust_proxy_header: Option<String>,
    pub trusted_proxies: Vec<std::net::IpAddr>,
    pub public_base_url: Option<String>,
    pub bin_dir: std::path::PathBuf,
    pub bundled_bin_dir: std::path::PathBuf,
    pub argon2_sem: Arc<tokio::sync::Semaphore>,
    /// Caps concurrent unauthenticated `/ws/agent` sockets waiting for `AgentHello` (prevents FD/RAM DoS).
    pub unauth_agent_sem: Arc<tokio::sync::Semaphore>,
    /// Caps concurrent scheduled/bulk RMM job executions so large fleets cannot saturate SQLite/tasks.
    pub rmm_job_sem: Arc<tokio::sync::Semaphore>,
    pub download_tickets: DashMap<String, chrono::DateTime<chrono::Utc>>,
    pub ws_tickets: DashMap<String, WsTicketEntry>,
    pub sha256_cache: DashMap<std::path::PathBuf, (u64, std::time::SystemTime, String)>,
    pub device_meta_cache: std::sync::RwLock<Option<Arc<std::collections::HashMap<String, StoredDeviceMeta>>>>,
}

#[derive(Debug, Clone, Default)]
pub struct StoredDeviceMeta {
    pub notes: String,
    pub tags: Vec<String>,
    pub group: String,
    pub pinned: bool,
    pub auto_curtain: bool,
    pub auto_block_input: bool,
    pub auto_lock_on_disconnect: bool,
    pub rollout_channel: String,
}

pub fn is_private_lan_ip(raw: &str) -> bool {
    let Ok(ip) = raw.trim().parse::<std::net::IpAddr>() else {
        return false;
    };
    match ip {
        std::net::IpAddr::V4(v4) => {
            v4.is_loopback() || v4.is_private() || v4.is_link_local()
        }
        std::net::IpAddr::V6(v6) => {
            v6.is_loopback() || ((v6.segments()[0] & 0xfe00) == 0xfc00)
        }
    }
}

impl AppState {
    pub fn current_enroll_token(&self) -> String {
        self.enroll_token.read().unwrap().clone()
    }
    pub fn list_device_summaries(&self) -> Vec<DeviceSummary> {
        let mut by_id: std::collections::HashMap<String, DeviceSummary> =
            std::collections::HashMap::new();
        let meta_map = self.load_all_device_meta();

        if let Ok(stored) = self.db.list_devices() {
            for d in stored {
                let meta = meta_map.get(&d.device_id).cloned().unwrap_or_default();
                by_id.insert(
                    d.device_id.clone(),
                    DeviceSummary {
                        device_id: d.device_id,
                        name: d.name,
                        os: d.os,
                        os_version: d.os_version,
                        arch: d.arch,
                        public_key_b64: d.public_key_b64,
                        access_mode: d.access_mode,
                        online: false,
                        latency_ms: None,
                        connection_path: "Offline".into(),
                        capabilities: d.capabilities,
                        last_seen: d.last_seen,
                        telemetry: if d.mac_addresses.is_empty() {
                            None
                        } else {
                            // Preserve saved MAC addresses on offline devices so 1-click Wake & Connect
                            // works immediately without falling back to window.prompt().
                            Some(DeviceTelemetry {
                                cpu_percent: 0.0,
                                ram_used_mb: 0,
                                ram_total_mb: 0,
                                uptime_secs: 0,
                                monitors: Vec::new(),
                                mac_addresses: d.mac_addresses,
                                preview_jpeg_b64: None,
                                agent_build: None,
                                input_ready: None,
                                screen_ready: None,
                                disk_percent: None,
                                disk_free_gb: None,
                            })
                        },
                        pairing_code_active: false,
                        notes: meta.notes,
                        tags: meta.tags,
                        group: meta.group,
                        pinned: meta.pinned,
                        auto_curtain: meta.auto_curtain,
                        auto_block_input: meta.auto_block_input,
                        auto_lock_on_disconnect: meta.auto_lock_on_disconnect,
                        rollout_channel: if meta.rollout_channel.is_empty() {
                            "stable".into()
                        } else {
                            meta.rollout_channel
                        },
                    },
                );
            }
        }

        for entry in self.agents.iter() {
            let a = entry.value();
            let path = if is_private_lan_ip(&a.remote_ip) {
                "LAN Direct".to_string()
            } else {
                "Pangolin WSS Relay".to_string()
            };

            let meta = meta_map.get(&a.device_id).cloned().unwrap_or_default();
            by_id.insert(
                a.device_id.clone(),
                DeviceSummary {
                    device_id: a.device_id.clone(),
                    name: a.name.clone(),
                    os: a.os,
                    os_version: a.os_version.clone(),
                    arch: a.arch.clone(),
                    public_key_b64: a.public_key_b64.clone(),
                    access_mode: a.access_mode,
                    online: true,
                    latency_ms: a.latency_ms,
                    connection_path: path,
                    capabilities: a.capabilities,
                    last_seen: chrono::Utc::now().to_rfc3339(),
                    telemetry: a.telemetry.clone(),
                    pairing_code_active: a.pairing_code.is_some() || a.pairing_blind,
                    notes: meta.notes,
                    tags: meta.tags,
                    group: meta.group,
                    pinned: meta.pinned,
                    auto_curtain: meta.auto_curtain,
                    auto_block_input: meta.auto_block_input,
                    auto_lock_on_disconnect: meta.auto_lock_on_disconnect,
                    rollout_channel: if meta.rollout_channel.is_empty() {
                        "stable".into()
                    } else {
                        meta.rollout_channel
                    },
                },
            );
        }

        let mut list: Vec<DeviceSummary> = by_id.into_values().collect();
        list.sort_by(|a, b| {
            b.pinned
                .cmp(&a.pinned)
                .then_with(|| b.online.cmp(&a.online))
                .then_with(|| a.name.cmp(&b.name))
        });
        list
    }

    pub fn invalidate_device_meta_cache(&self) {
        if let Ok(mut guard) = self.device_meta_cache.write() {
            *guard = None;
        }
    }

    pub fn load_all_device_meta(&self) -> Arc<std::collections::HashMap<String, StoredDeviceMeta>> {
        if let Ok(guard) = self.device_meta_cache.read() {
            if let Some(ref cached) = *guard {
                return Arc::clone(cached);
            }
        }
        let mut map = std::collections::HashMap::new();
        if let Ok(rows) = self.db.list_settings_with_prefix("device_meta:") {
            for (k, raw) in rows {
                if let Some(dev_id) = k.strip_prefix("device_meta:") {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) {
                        let notes = v
                            .get("notes")
                            .and_then(|s| s.as_str())
                            .unwrap_or("")
                            .to_string();
                        let tags = v
                            .get("tags")
                            .and_then(|a| a.as_array())
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|x| x.as_str().map(|s| s.to_string()))
                                    .collect()
                            })
                            .unwrap_or_default();
                        let group = v
                            .get("group")
                            .and_then(|s| s.as_str())
                            .unwrap_or("")
                            .to_string();
                        let pinned = v.get("pinned").and_then(|b| b.as_bool()).unwrap_or(false);
                        let auto_curtain = v
                            .get("auto_curtain")
                            .and_then(|b| b.as_bool())
                            .unwrap_or(false);
                        let auto_block_input = v
                            .get("auto_block_input")
                            .and_then(|b| b.as_bool())
                            .unwrap_or(false);
                        let auto_lock_on_disconnect = v
                            .get("auto_lock_on_disconnect")
                            .and_then(|b| b.as_bool())
                            .unwrap_or(false);
                        let rollout_channel = v
                            .get("rollout_channel")
                            .and_then(|s| s.as_str())
                            .unwrap_or("stable")
                            .to_string();
                        map.insert(
                            dev_id.to_string(),
                            StoredDeviceMeta {
                                notes,
                                tags,
                                group,
                                pinned,
                                auto_curtain,
                                auto_block_input,
                                auto_lock_on_disconnect,
                                rollout_channel,
                            },
                        );
                    }
                }
            }
        }
        let arc = Arc::new(map);
        if let Ok(mut guard) = self.device_meta_cache.write() {
            *guard = Some(Arc::clone(&arc));
        }
        arc
    }

    pub fn persist_connected_agent(&self, agent: &ConnectedAgent) {
        if agent.access_mode == AccessMode::QuickOneTime {
            return;
        }
        let macs = agent
            .telemetry
            .as_ref()
            .map(|t| t.mac_addresses.clone())
            .unwrap_or_default();
        let _ = self.db.upsert_device(&StoredDevice {
            device_id: agent.device_id.clone(),
            name: agent.name.clone(),
            os: agent.os,
            os_version: agent.os_version.clone(),
            arch: agent.arch.clone(),
            public_key_b64: agent.public_key_b64.clone(),
            access_mode: agent.access_mode,
            capabilities: agent.capabilities,
            mac_addresses: macs,
            last_seen: chrono::Utc::now().to_rfc3339(),
        });
    }

    /// Dispatch an authenticated RMM request to a connected Permanent Host Agent and await its reply.
    pub async fn dispatch_rmm(
        &self,
        device_id: &str,
        op: kestrel_proto::RmmOp,
        timeout: std::time::Duration,
    ) -> Result<(String, RmmReply), (axum::http::StatusCode, String)> {
        let (device_name, agent_conn_id, tx) = {
            let Some(agent) = self.agents.get(device_id) else {
                return Err((
                    axum::http::StatusCode::NOT_FOUND,
                    "Device is offline".into(),
                ));
            };
            if agent.access_mode != AccessMode::Permanent {
                return Err((
                    axum::http::StatusCode::FORBIDDEN,
                    "RMM is only available on Permanent Host Agents".into(),
                ));
            }
            (agent.name.clone(), agent.conn_id, agent.tx.clone())
        };

        let req_id = format!("rmm_{}", AuthManager::random_token(12));
        let (reply_tx, reply_rx) = tokio::sync::oneshot::channel::<RmmReply>();
        self.pending_rmm.insert(
            req_id.clone(),
            PendingRmmEntry {
                device_id: device_id.to_string(),
                agent_conn_id,
                reply_tx,
            },
        );
        // RAII guard ensures `pending_rmm` never leaks if the HTTP caller cancels mid-flight
        let _guard = PendingRmmGuard {
            map: &self.pending_rmm,
            req_id: req_id.clone(),
        };

        if tx
            .send(OutgoingWs::signal(SignalMessage::RmmRequest {
                request_id: req_id.clone(),
                op,
                operator_pub_b64: None,
                operator_sig_b64: None,
            }))
            .await
            .is_err()
        {
            return Err((
                axum::http::StatusCode::BAD_GATEWAY,
                "Failed to deliver RMM request to agent".into(),
            ));
        }

        match tokio::time::timeout(timeout, reply_rx).await {
            Ok(Ok(reply)) => Ok((device_name, reply)),
            Ok(Err(_)) => Err((
                axum::http::StatusCode::BAD_GATEWAY,
                "Agent disconnected before completing RMM task".into(),
            )),
            Err(_) => Err((
                axum::http::StatusCode::GATEWAY_TIMEOUT,
                format!(
                    "RMM task on {} timed out after {}s (update agent to v0.3.0+ if older)",
                    device_name,
                    timeout.as_secs()
                ),
            )),
        }
    }
}
