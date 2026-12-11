mod auth;
mod db;
mod relay;
mod state;

use crate::auth::AuthManager;
use crate::db::Database;
use crate::state::AppState;
use axum::{
    extract::{ConnectInfo, Path, Query, State, WebSocketUpgrade},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use chrono::{Duration, Utc};
use kestrel_proto::SignalMessage;
use serde::{Deserialize, Serialize};
use std::net::{SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::Arc;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};
use tracing::info;

#[derive(Deserialize)]
struct AuthCredentials {
    username: String,
    password: String,
    #[serde(default)]
    ephemeral: bool,
}

#[derive(Serialize)]
struct AuthStatusResp {
    initialized: bool,
    authenticated: bool,
    username: Option<String>,
    ephemeral: bool,
    pangolin_proxy_detected: bool,
    enroll_token: Option<String>,
    server_version: &'static str,
}

#[derive(Deserialize)]
struct CreateSupportLinkReq {
    label: String,
    #[serde(default)]
    allow_permanent: bool,
    #[serde(default = "default_expiry_mins")]
    expires_in_mins: i64,
}
fn default_expiry_mins() -> i64 {
    60
}

#[derive(Deserialize)]
struct QrApproveReq {
    challenge_id: String,
}

#[derive(Deserialize)]
struct QrPollQuery {
    secret: String,
}

#[derive(Deserialize)]
struct WsTokenQuery {
    token: Option<String>,
}

#[derive(Deserialize)]
struct WolReq {
    mac_address: String,
}

fn extract_bearer(headers: &HeaderMap) -> Option<String> {
    let val = headers.get("authorization")?.to_str().ok()?;
    val.strip_prefix("Bearer ").map(|s| s.to_string())
}

fn extract_client_ip(headers: &HeaderMap, addr: SocketAddr) -> String {
    if let Some(xff) = headers.get("x-forwarded-for").and_then(|v| v.to_str().ok()) {
        if let Some(first) = xff.split(',').next() {
            let trimmed = first.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    addr.ip().to_string()
}

fn resolve_auth(state: &AppState, headers: &HeaderMap, query_token: Option<&str>) -> Option<(String, bool)> {
    // 1. Optional Pangolin Badger SSO trusted header (only when explicitly configured by admin).
    if let Some(ref hdr) = state.trust_proxy_header {
        if let Some(user) = headers.get(hdr).and_then(|v| v.to_str().ok()) {
            let trimmed = user.trim();
            if !trimmed.is_empty() {
                return Some((trimmed.to_string(), false));
            }
        }
    }
    // 2. Bearer token or WS query token.
    let tok = extract_bearer(headers).or_else(|| query_token.map(|s| s.to_string()))?;
    let sess = state.auth.validate_token(&tok)?;
    Some((sess.username, sess.ephemeral))
}

async fn api_health(State(state): State<Arc<AppState>>, headers: HeaderMap) -> impl IntoResponse {
    let pangolin = headers.contains_key("x-forwarded-for") || headers.contains_key("x-forwarded-proto");
    Json(serde_json::json!({
        "status": "ok",
        "service": "kestrel-server",
        "version": env!("CARGO_PKG_VERSION"),
        "online_agents": state.agents.len(),
        "active_sessions": state.sessions.len(),
        "pangolin_proxy_detected": pangolin,
        "zero_port_mode": true,
    }))
}

async fn api_auth_status(State(state): State<Arc<AppState>>, headers: HeaderMap) -> impl IntoResponse {
    let initialized = state.db.has_admin().unwrap_or(false);
    let auth = resolve_auth(&state, &headers, None);
    let pangolin = headers.contains_key("x-forwarded-for") || headers.contains_key("x-forwarded-proto");
    let (authenticated, username, ephemeral, enroll_token) = match auth {
        Some((u, eph)) => (true, Some(u), eph, Some(state.enroll_token.clone())),
        None => (false, None, false, None),
    };
    Json(AuthStatusResp {
        initialized,
        authenticated,
        username,
        ephemeral,
        pangolin_proxy_detected: pangolin,
        enroll_token,
        server_version: env!("CARGO_PKG_VERSION"),
    })
}

async fn api_auth_setup(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<AuthCredentials>,
) -> Response {
    if state.db.has_admin().unwrap_or(true) {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "admin already initialized" })),
        )
            .into_response();
    }
    if req.username.trim().len() < 3 || req.password.len() < 8 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "username >= 3 chars and password >= 8 chars required" })),
        )
            .into_response();
    }
    let Ok(hash) = AuthManager::hash_password(&req.password) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if state.db.create_admin(req.username.trim(), &hash).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let ip = extract_client_ip(&headers, addr);
    let _ = state.db.append_audit(
        req.username.trim(),
        "admin_initialized",
        None,
        Some(&ip),
        "initial admin account created",
    );
    let sess = state.auth.create_session(req.username.trim(), req.ephemeral);
    Json(serde_json::json!({
        "token": sess.token,
        "username": sess.username,
        "ephemeral": sess.ephemeral,
        "enroll_token": state.enroll_token,
    }))
    .into_response()
}

async fn api_auth_login(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<AuthCredentials>,
) -> Response {
    let ip = extract_client_ip(&headers, addr);
    let Ok(Some(hash)) = state.db.get_user_hash(req.username.trim()) else {
        let _ = state.db.append_audit(
            req.username.trim(),
            "login_failed",
            None,
            Some(&ip),
            "unknown user",
        );
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "invalid credentials" })),
        )
            .into_response();
    };
    if !AuthManager::verify_password(&req.password, &hash) {
        let _ = state.db.append_audit(
            req.username.trim(),
            "login_failed",
            None,
            Some(&ip),
            "wrong password",
        );
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "invalid credentials" })),
        )
            .into_response();
    }
    let sess = state.auth.create_session(req.username.trim(), req.ephemeral);
    let _ = state.db.append_audit(
        &sess.username,
        "login_success",
        None,
        Some(&ip),
        &format!("ephemeral={}", sess.ephemeral),
    );
    Json(serde_json::json!({
        "token": sess.token,
        "username": sess.username,
        "ephemeral": sess.ephemeral,
        "enroll_token": state.enroll_token,
    }))
    .into_response()
}

async fn api_auth_logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> impl IntoResponse {
    if let Some(tok) = extract_bearer(&headers) {
        state.auth.revoke_token(&tok);
    }
    Json(serde_json::json!({ "ok": true }))
}

async fn api_qr_create(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    let ch = state.auth.create_qr_challenge();
    Json(serde_json::json!({
        "challenge_id": ch.challenge_id,
        "poll_secret": ch.poll_secret,
        "expires_at": ch.expires_at.to_rfc3339(),
        "qr_payload": format!("kestrel-qr:{}", ch.challenge_id),
    }))
}

async fn api_qr_approve(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<QrApproveReq>,
) -> Response {
    let Some((user, _)) = resolve_auth(&state, &headers, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let clean_id = req
        .challenge_id
        .trim()
        .strip_prefix("kestrel-qr:")
        .unwrap_or(req.challenge_id.trim());
    match state.auth.approve_qr_challenge(clean_id, &user) {
        Ok(()) => {
            let ip = extract_client_ip(&headers, addr);
            let _ = state.db.append_audit(
                &user,
                "qr_login_approved",
                None,
                Some(&ip),
                &format!("approved public-PC ephemeral login challenge={}", clean_id),
            );
            Json(serde_json::json!({ "ok": true })).into_response()
        }
        Err(e) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": e })),
        )
            .into_response(),
    }
}

async fn api_qr_poll(
    State(state): State<Arc<AppState>>,
    Path(challenge_id): Path<String>,
    Query(q): Query<QrPollQuery>,
) -> Response {
    match state.auth.poll_qr_challenge(&challenge_id, &q.secret) {
        Ok(Some((token, username))) => Json(serde_json::json!({
            "status": "approved",
            "token": token,
            "username": username,
            "ephemeral": true,
        }))
        .into_response(),
        Ok(None) => Json(serde_json::json!({ "status": "pending" })).into_response(),
        Err(e) => (
            StatusCode::GONE,
            Json(serde_json::json!({ "status": e })),
        )
            .into_response(),
    }
}

async fn api_list_devices(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if resolve_auth(&state, &headers, None).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(state.list_device_summaries()).into_response()
}

async fn api_delete_device(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
) -> Response {
    let Some((user, _)) = resolve_auth(&state, &headers, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Some((_, agent)) = state.agents.remove(&device_id) {
        let _ = agent.tx.send(crate::state::OutgoingWs::Signal(SignalMessage::Error {
            message: "device revoked by admin".into(),
        }));
    }
    let deleted = state.db.delete_device(&device_id).unwrap_or(false);
    let ip = extract_client_ip(&headers, addr);
    let _ = state.db.append_audit(
        &user,
        "device_revoked",
        Some(&device_id),
        Some(&ip),
        "removed from fleet",
    );
    Json(serde_json::json!({ "ok": true, "deleted": deleted })).into_response()
}

/// Send Wake-on-LAN magic packet both directly from server LAN (great on Unraid!) and via any online LAN agent.
async fn api_wake_device(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
    Json(req): Json<WolReq>,
) -> Response {
    let Some((user, _)) = resolve_auth(&state, &headers, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let mac = req.mac_address.trim().to_string();
    let local_sent = send_wol_packet(&mac).is_ok();
    let mut relays_notified = 0usize;
    for entry in state.agents.iter() {
        if entry.key() != &device_id {
            let _ = entry.value().tx.send(crate::state::OutgoingWs::Signal(SignalMessage::WakeOnLan {
                mac_address: mac.clone(),
            }));
            relays_notified += 1;
        }
    }
    let ip = extract_client_ip(&headers, addr);
    let _ = state.db.append_audit(
        &user,
        "wake_on_lan",
        Some(&device_id),
        Some(&ip),
        &format!("mac={} local={} relays={}", mac, local_sent, relays_notified),
    );
    Json(serde_json::json!({
        "ok": true,
        "local_broadcast_sent": local_sent,
        "relays_notified": relays_notified,
    }))
    .into_response()
}

fn send_wol_packet(mac_str: &str) -> anyhow::Result<()> {
    let parts: Vec<u8> = mac_str
        .split([':', '-'])
        .filter(|s| !s.is_empty())
        .map(|b| u8::from_str_radix(b, 16))
        .collect::<Result<Vec<_>, _>>()?;
    if parts.len() != 6 {
        anyhow::bail!("invalid MAC address");
    }
    let mut packet = [0xFFu8; 102];
    for i in 0..16 {
        packet[6 + i * 6..12 + i * 6].copy_from_slice(&parts);
    }
    let sock = UdpSocket::bind("0.0.0.0:0")?;
    sock.set_broadcast(true)?;
    sock.send_to(&packet, "255.255.255.255:9")?;
    Ok(())
}

async fn api_create_support_link(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<CreateSupportLinkReq>,
) -> Response {
    let Some((user, _)) = resolve_auth(&state, &headers, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let token = AuthManager::random_token(8);
    let mins = req.expires_in_mins.clamp(5, 60 * 24 * 7);
    let expires_at = (Utc::now() + Duration::minutes(mins)).to_rfc3339();
    let label = if req.label.trim().is_empty() {
        "Quick Support".to_string()
    } else {
        req.label.trim().to_string()
    };
    match state
        .db
        .create_support_link(&token, &label, req.allow_permanent, &expires_at)
    {
        Ok(rec) => {
            let ip = extract_client_ip(&headers, addr);
            let _ = state.db.append_audit(
                &user,
                "support_link_created",
                None,
                Some(&ip),
                &format!("label={} allow_permanent={}", rec.label, rec.allow_permanent),
            );
            Json(rec).into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn api_list_support_links(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if resolve_auth(&state, &headers, None).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let links = state.db.list_support_links().unwrap_or_default();
    Json(links).into_response()
}

async fn api_delete_support_link(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(token): Path<String>,
) -> Response {
    if resolve_auth(&state, &headers, None).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let deleted = state.db.delete_support_link(&token).unwrap_or(false);
    Json(serde_json::json!({ "ok": true, "deleted": deleted })).into_response()
}

/// Public endpoint consumed by `/help/:token` for Friends & Family one-click Quick Support download.
async fn api_public_support_info(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(token): Path<String>,
) -> Response {
    let Ok(Some(link)) = state.db.get_support_link(&token) else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Support link not found or expired" })),
        )
            .into_response();
    };
    let expired = chrono::DateTime::parse_from_rfc3339(&link.expires_at)
        .map(|dt| dt.with_timezone(&Utc) < Utc::now())
        .unwrap_or(true);
    if expired {
        return (
            StatusCode::GONE,
            Json(serde_json::json!({ "error": "Support link has expired" })),
        )
            .into_response();
    }
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("http");
    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost:8443");
    let base_url = state
        .public_base_url
        .clone()
        .unwrap_or_else(|| format!("{}://{}", proto, host));
    let ws_url = base_url
        .replace("https://", "wss://")
        .replace("http://", "ws://")
        + "/ws/agent";

    Json(serde_json::json!({
        "token": link.token,
        "label": link.label,
        "allow_permanent": link.allow_permanent,
        "expires_at": link.expires_at,
        "server_ws_url": ws_url,
        "downloads": {
            "windows_exe": format!("/api/downloads/kestrel-quicksupport-windows.exe?token={}", link.token),
            "windows_cmd": format!("/api/downloads/kestrel-quick-windows.cmd?token={}", link.token),
            "macos_sh": format!("/api/downloads/kestrel-quick-macos.command?token={}", link.token),
            "linux_sh": format!("/api/downloads/kestrel-quick-linux.sh?token={}", link.token),
        }
    }))
    .into_response()
}

/// Serve pre-configured Quick-Support binary or launcher script for Friends & Family.
async fn api_download_helper(
    State(state): State<Arc<AppState>>,
    headers: HeaderMap,
    Path(filename): Path<String>,
    Query(q): Query<WsTokenQuery>,
) -> Response {
    let proto = headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("http");
    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("localhost:8443");
    let base_url = state
        .public_base_url
        .clone()
        .unwrap_or_else(|| format!("{}://{}", proto, host));
    let ws_url = base_url
        .replace("https://", "wss://")
        .replace("http://", "ws://")
        + "/ws/agent";
    let token = q.token.unwrap_or_default();

    if filename.ends_with(".exe") {
        let candidate = state.bin_dir.join("kestrel-quicksupport.exe");
        if let Ok(bytes) = tokio::fs::read(&candidate).await {
            return (
                StatusCode::OK,
                [
                    ("content-type", "application/octet-stream"),
                    (
                        "content-disposition",
                        "attachment; filename=\"KestrelQuickSupport.exe\"",
                    ),
                ],
                bytes,
            )
                .into_response();
        }
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": "Prebuilt Windows QuickSupport binary not mounted in KESTREL_BIN_DIR yet; use the launcher script or build with `cargo build --release -p kestrel-quicksupport`."
            })),
        )
            .into_response();
    }

    if filename.ends_with(".cmd") {
        let script = format!(
            "@echo off\r\ntitle Kestrel Quick Support\r\necho Starting Kestrel Quick Support (Zero-Install E2EE)...\r\nset KESTREL_SERVER={}\r\nset KESTREL_TOKEN={}\r\nif exist kestrel-quicksupport.exe (\r\n  kestrel-quicksupport.exe --server \"%KESTREL_SERVER%\" --token \"%KESTREL_TOKEN%\"\r\n) else (\r\n  echo Downloading Kestrel Quick Support...\r\n  curl -L -o \"%TEMP%\\KestrelQuickSupport.exe\" \"{}/api/downloads/kestrel-quicksupport-windows.exe?token={}\"\r\n  \"%TEMP%\\KestrelQuickSupport.exe\" --server \"%KESTREL_SERVER%\" --token \"%KESTREL_TOKEN%\"\r\n)\r\n",
            ws_url, token, base_url, token
        );
        return (
            StatusCode::OK,
            [
                ("content-type", "text/plain; charset=utf-8"),
                (
                    "content-disposition",
                    "attachment; filename=\"Kestrel-Quick-Help.cmd\"",
                ),
            ],
            script,
        )
            .into_response();
    }

    let sh_script = format!(
        "#!/usr/bin/env bash\nset -euo pipefail\nexport KESTREL_SERVER=\"{}\"\nexport KESTREL_TOKEN=\"{}\"\necho \"Launching Kestrel Quick Support (E2EE)...\"\nif command -v kestrel-quicksupport >/dev/null 2>&1; then\n  exec kestrel-quicksupport --server \"$KESTREL_SERVER\" --token \"$KESTREL_TOKEN\"\nelif command -v kestrel-agent >/dev/null 2>&1; then\n  exec kestrel-agent --server \"$KESTREL_SERVER\" --token \"$KESTREL_TOKEN\" --quick-support\nelse\n  echo \"Place kestrel-quicksupport binary in PATH or run from project build.\"\n  exit 1\nfi\n",
        ws_url, token
    );
    (
        StatusCode::OK,
        [
            ("content-type", "text/x-shellscript; charset=utf-8"),
            (
                "content-disposition",
                "attachment; filename=\"kestrel-quick-help.sh\"",
            ),
        ],
        sh_script,
    )
        .into_response()
}

async fn api_audit_logs(State(state): State<Arc<AppState>>, headers: HeaderMap) -> Response {
    if resolve_auth(&state, &headers, None).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let logs = state.db.list_audit_logs(100).unwrap_or_default();
    Json(logs).into_response()
}

async fn ws_agent_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let ip = extract_client_ip(&headers, addr);
    ws.max_message_size(16 * 1024 * 1024)
        .on_upgrade(move |socket| relay::handle_agent_ws(socket, state, ip))
}

async fn ws_client_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<WsTokenQuery>,
) -> Response {
    let Some((user, _)) = resolve_auth(&state, &headers, q.token.as_deref()) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let ip = extract_client_ip(&headers, addr);
    ws.max_message_size(16 * 1024 * 1024)
        .on_upgrade(move |socket| relay::handle_client_ws(socket, state, user, ip))
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| "kestrel_server=info,tower_http=warn".into()),
        )
        .init();

    let bind_addr = std::env::var("KESTREL_BIND").unwrap_or_else(|_| "0.0.0.0:8443".into());
    let data_dir = PathBuf::from(std::env::var("KESTREL_DATA_DIR").unwrap_or_else(|_| "./data".into()));
    let web_dir = PathBuf::from(std::env::var("KESTREL_WEB_DIR").unwrap_or_else(|_| "./apps/web/dist".into()));
    let bin_dir = PathBuf::from(std::env::var("KESTREL_BIN_DIR").unwrap_or_else(|_| "./target/release".into()));
    let trust_proxy_header = std::env::var("KESTREL_TRUST_PROXY_USER_HEADER")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let public_base_url = std::env::var("KESTREL_PUBLIC_URL")
        .ok()
        .filter(|s| !s.trim().is_empty());

    let db = Arc::new(Database::open(&data_dir.join("kestrel.db"))?);
    let default_enroll = format!("ksl_enroll_{}", AuthManager::random_token(16));
    let enroll_token = std::env::var("KESTREL_ENROLL_TOKEN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(|tok| {
            let _ = db.set_setting("enroll_token", &tok);
            tok
        })
        .unwrap_or_else(|| {
            db.get_or_create_setting("enroll_token", &default_enroll)
                .unwrap_or(default_enroll)
        });

    let state = Arc::new(AppState {
        db,
        auth: Arc::new(AuthManager::new()),
        agents: dashmap::DashMap::new(),
        sessions: dashmap::DashMap::new(),
        enroll_token: enroll_token.clone(),
        trust_proxy_header,
        public_base_url,
        bin_dir,
    });

    let api_router = Router::new()
        .route("/api/health", get(api_health))
        .route("/api/auth/status", get(api_auth_status))
        .route("/api/auth/setup", post(api_auth_setup))
        .route("/api/auth/login", post(api_auth_login))
        .route("/api/auth/logout", post(api_auth_logout))
        .route("/api/auth/qr/create", post(api_qr_create))
        .route("/api/auth/qr/approve", post(api_qr_approve))
        .route("/api/auth/qr/poll/{challenge_id}", get(api_qr_poll))
        .route("/api/devices", get(api_list_devices))
        .route("/api/devices/{device_id}", delete(api_delete_device))
        .route("/api/devices/{device_id}/wol", post(api_wake_device))
        .route(
            "/api/support-links",
            get(api_list_support_links).post(api_create_support_link),
        )
        .route("/api/support-links/{token}", delete(api_delete_support_link))
        .route("/api/public/support/{token}", get(api_public_support_info))
        .route("/api/downloads/{filename}", get(api_download_helper))
        .route("/api/audit-logs", get(api_audit_logs))
        .route("/ws/agent", get(ws_agent_upgrade))
        .route("/ws/client", get(ws_client_upgrade))
        .with_state(state);

    let index_file = web_dir.join("index.html");
    let app = api_router
        .fallback_service(ServeDir::new(&web_dir).fallback(ServeFile::new(index_file)))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        );

    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    info!(
        bind = %bind_addr,
        enroll_token = %enroll_token,
        "Kestrel blind E2EE relay server ready (Pangolin/Unraid 0-port mode)"
    );
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;

    Ok(())
}
