mod auth;
mod db;
mod db_rmm;
mod platform_api;
mod relay;
mod rmm_api;
mod rmm_engine;
mod rmm_extended_api;
mod state;
mod totp;
mod webhooks;

use crate::auth::AuthManager;
use crate::db::{Database, StoredAuthSession};
use crate::state::{AppState, OutgoingWs, WsTicketEntry};
use axum::{
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Path, Query, Request, State, WebSocketUpgrade},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use chrono::{DateTime, Duration, Utc};
use kestrel_proto::{Capabilities, SignalMessage, UserRole};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use tokio::sync::watch;
use tower_http::compression::CompressionLayer;
use tower_http::services::{ServeDir, ServeFile};
use tracing::info;

#[derive(Deserialize)]
struct AuthCredentials {
    username: String,
    password: String,
    #[serde(default)]
    ephemeral: bool,
    #[serde(default)]
    totp_code: Option<String>,
    #[serde(default)]
    trust_2fa: bool,
    #[serde(default)]
    device_trust_token: Option<String>,
}

#[derive(Deserialize)]
struct ChangePasswordReq {
    current_password: String,
    new_password: String,
}

#[derive(Deserialize)]
struct TotpEnableReq {
    #[serde(default)]
    secret: String,
    code: String,
    password: String,
}

#[derive(Deserialize)]
struct TotpDisableReq {
    password: String,
}

#[derive(Serialize)]
struct AuthStatusResp {
    initialized: bool,
    authenticated: bool,
    username: Option<String>,
    role: Option<UserRole>,
    allowed_groups: Vec<String>,
    ephemeral: bool,
    totp_enabled: bool,
    pangolin_proxy_detected: bool,
    public_url: Option<String>,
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
struct WsTokenQuery {
    token: Option<String>,
    ticket: Option<String>,
}

#[derive(Deserialize)]
struct WolReq {
    mac_address: String,
}

#[derive(Deserialize, Serialize)]
struct DeviceMetaReq {
    #[serde(default)]
    notes: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(default)]
    group: String,
    #[serde(default)]
    pinned: bool,
    #[serde(default)]
    auto_curtain: bool,
    #[serde(default)]
    auto_block_input: bool,
    #[serde(default)]
    auto_lock_on_disconnect: bool,
    #[serde(default = "default_rollout_channel_meta")]
    rollout_channel: String,
}

fn default_rollout_channel_meta() -> String {
    "stable".into()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct FleetPolicies {
    default_capabilities: Capabilities,
    system_inspector_enabled: bool,
    require_6digit_for_quick_support: bool,
    idle_lock_minutes: u32,
}

impl Default for FleetPolicies {
    fn default() -> Self {
        Self {
            default_capabilities: Capabilities::full(),
            system_inspector_enabled: true,
            require_6digit_for_quick_support: true,
            idle_lock_minutes: 0,
        }
    }
}

#[derive(Serialize)]
struct DownloadArtifact {
    id: &'static str,
    label: &'static str,
    platform: &'static str,
    filename: &'static str,
    description: &'static str,
    available: bool,
    size_bytes: Option<u64>,
    sha256: Option<String>,
    source: Option<String>,
    bundled_update_available: bool,
    download_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct BinMeta {
    source: String,
    sha256: String,
    version: String,
}

#[derive(Debug, Default, Serialize)]
struct BinSyncReport {
    installed: usize,
    updated: usize,
    up_to_date: usize,
    preserved_custom: usize,
    bundled_available: usize,
}

#[derive(Deserialize, Default)]
struct SyncBinsReq {
    #[serde(default)]
    force: bool,
}

const MANAGED_BINS: &[&str] = &[
    "Kestrel-Full-Setup.exe",
    "Kestrel-HostAgent-Setup.exe",
    "kestrel-quicksupport.exe",
    "Kestrel-Console-Setup.exe",
    "Kestrel-Console-macOS.dmg",
    "kestrel-agent_0.5.4_amd64.deb",
    "kestrel-android.apk",
    "kestrel-desktop.exe",
    "kestrel-desktop-macos",
    "kestrel-desktop-linux",
    "kestrel-agent.exe",
    "kestrel-agent-macos",
    "kestrel-agent-linux",
    "kestrel-agent-linux-arm64",
];

fn extract_bearer(headers: &HeaderMap) -> Option<String> {
    let val = headers.get("authorization")?.to_str().ok()?;
    val.strip_prefix("Bearer ").map(|s| s.to_string())
}

pub(crate) fn extract_client_ip(state: &AppState, headers: &HeaderMap, addr: SocketAddr) -> String {
    let peer = addr.ip();
    if state.trusted_proxies.contains(&peer) {
        // Concatenate ALL X-Forwarded-For header instances in order and walk from the rightmost
        // hop backwards so duplicate X-Forwarded-For headers cannot bypass IP rate limits.
        let mut hops: Vec<&str> = Vec::new();
        for val in headers.get_all("x-forwarded-for") {
            if let Ok(s) = val.to_str() {
                for part in s.split(',') {
                    let trimmed = part.trim();
                    if !trimmed.is_empty() {
                        hops.push(trimmed);
                    }
                }
            }
        }
        for part in hops.into_iter().rev() {
            if let Ok(parsed) = part.parse::<IpAddr>() {
                if !state.trusted_proxies.contains(&parsed) {
                    return parsed.to_string();
                }
            }
        }
    }
    peer.to_string()
}

fn is_valid_host_header(h: &str) -> bool {
    !h.is_empty()
        && h.len() <= 253
        && h.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b':' | b'[' | b']'))
}

fn is_valid_hex_token(t: &str) -> bool {
    t.len() >= 16 && t.len() <= 128 && t.bytes().all(|b| b.is_ascii_hexdigit())
}

fn is_valid_device_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn parse_mac_bytes(mac_str: &str) -> Option<[u8; 6]> {
    let parts: Vec<u8> = mac_str
        .trim()
        .split([':', '-'])
        .filter(|s| !s.is_empty())
        .map(|b| if b.len() == 2 { u8::from_str_radix(b, 16).ok() } else { None })
        .collect::<Option<Vec<_>>>()?;
    parts.try_into().ok()
}

fn sanitize_script_token(raw: &str) -> String {
    raw.chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.'))
        .take(128)
        .collect()
}

fn extract_user_agent(headers: &HeaderMap) -> String {
    headers
        .get("user-agent")
        .and_then(|v| v.to_str().ok())
        .unwrap_or("Unknown Client")
        .chars()
        .take(120)
        .collect()
}

fn resolve_public_base(state: &AppState, headers: &HeaderMap) -> String {
    if let Some(ref pub_url) = state.public_base_url {
        let trimmed = pub_url.trim().trim_end_matches('/');
        if (trimmed.starts_with("https://") || trimmed.starts_with("http://"))
            && trimmed
                .bytes()
                .all(|b| !b.is_ascii_control() && !matches!(b, b'\'' | b'"' | b'`' | b'$' | b'&' | b'|' | b';' | b'<' | b'>'))
        {
            return trimmed.to_string();
        }
    }
    let proto = match headers
        .get("x-forwarded-proto")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("https") => "https",
        _ => "http",
    };
    let host = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .filter(|h| is_valid_host_header(h))
        .unwrap_or("127.0.0.1:8443");
    format!("{}://{}", proto, host)
}

async fn verify_password_bounded(state: &AppState, password: String, hash: String) -> bool {
    let Ok(_permit) = state.argon2_sem.acquire().await else {
        return false;
    };
    tokio::task::spawn_blocking(move || AuthManager::verify_password(&password, &hash))
        .await
        .unwrap_or(false)
}

pub(crate) async fn hash_password_bounded(state: &AppState, password: String) -> Result<String, String> {
    let _permit = state
        .argon2_sem
        .acquire()
        .await
        .map_err(|_| "server busy".to_string())?;
    tokio::task::spawn_blocking(move || AuthManager::hash_password(&password))
        .await
        .map_err(|_| "hash task failed".to_string())?
}

pub(crate) struct ResolvedAuth {
    pub(crate) username: String,
    pub(crate) role: UserRole,
    pub(crate) allowed_groups: Vec<String>,
    pub(crate) ephemeral: bool,
    pub(crate) token: Option<String>,
    pub(crate) revoked_rx: Option<watch::Receiver<bool>>,
    pub(crate) expires_at: Option<DateTime<Utc>>,
}

fn resolve_auth_with_peer(
    state: &AppState,
    headers: &HeaderMap,
    query_token: Option<&str>,
    peer_ip: Option<IpAddr>,
    allow_proxy_header: bool,
) -> Option<ResolvedAuth> {
    if allow_proxy_header {
        if let (Some(ref hdr), Some(ip)) = (&state.trust_proxy_header, peer_ip) {
            if state.trusted_proxies.contains(&ip) {
                if let Some(user) = headers.get(hdr).and_then(|v| v.to_str().ok()) {
                    let trimmed = user.trim();
                    if !trimmed.is_empty()
                        && state.db.get_user_hash(trimmed).ok().flatten().is_some()
                    {
                        let (role, allowed_groups) =
                            state.db.get_user_access(trimmed).ok().flatten()?;
                        return Some(ResolvedAuth {
                            username: trimmed.to_string(),
                            role,
                            allowed_groups,
                            ephemeral: false,
                            token: None,
                            revoked_rx: None,
                            expires_at: None,
                        });
                    }
                }
            }
        }
    }
    let tok = extract_bearer(headers).or_else(|| query_token.map(|s| s.to_string()))?;
    if let Some(sess) = state.auth.validate_token(&tok) {
        let (role, allowed_groups) = state.db.get_user_access(&sess.username).ok().flatten()?;
        return Some(ResolvedAuth {
            username: sess.username,
            role,
            allowed_groups,
            ephemeral: sess.ephemeral,
            token: Some(tok),
            revoked_rx: Some(sess.revoked_tx.subscribe()),
            expires_at: Some(sess.expires_at),
        });
    }
    // Scoped API token authentication (`ksl_tok_...`) for CI, Terraform, and `kestrel-mcp`
    if tok.starts_with("ksl_tok_") {
        let hash = AuthManager::hash_token(&tok);
        if let Ok(Some(rec)) = state.db.lookup_api_token(&hash) {
            return Some(ResolvedAuth {
                username: format!("token:{}", rec.name),
                role: rec.role,
                allowed_groups: rec.allowed_groups,
                ephemeral: true,
                token: Some(tok),
                revoked_rx: None,
                expires_at: None,
            });
        }
    }
    None
}

pub(crate) fn resolve_auth_req(
    state: &AppState,
    headers: &HeaderMap,
    addr: SocketAddr,
    query_token: Option<&str>,
) -> Option<ResolvedAuth> {
    resolve_auth_with_peer(state, headers, query_token, Some(addr.ip()), true)
}

/// Strict authentication resolver that NEVER accepts reverse-proxy SSO headers.
/// Required for privileged handlers inside `/api/downloads/*` because Pangolin/Traefik
/// deployments configure a Path Bypass Rule on `/api/downloads/*`.
fn resolve_auth_no_proxy(
    state: &AppState,
    headers: &HeaderMap,
    addr: SocketAddr,
    query_token: Option<&str>,
) -> Option<ResolvedAuth> {
    resolve_auth_with_peer(state, headers, query_token, Some(addr.ip()), false)
}

fn origin_host_port(origin: &str) -> Option<String> {
    let parsed = reqwest::Url::parse(origin.trim()).ok()?;
    if !matches!(parsed.scheme(), "http" | "https") {
        return None;
    }
    let host = parsed.host_str()?.to_ascii_lowercase();
    match parsed.port() {
        Some(p) => Some(format!("{}:{}", host, p)),
        None => Some(host),
    }
}

fn is_same_origin_request(state: &AppState, headers: &HeaderMap) -> bool {
    if let Some(sfs) = headers.get("sec-fetch-site").and_then(|v| v.to_str().ok()) {
        if sfs.trim().eq_ignore_ascii_case("cross-site") {
            return false;
        }
    }
    let Some(origin_raw) = headers.get(header::ORIGIN).and_then(|v| v.to_str().ok()) else {
        return true;
    };
    let Some(origin_hp) = origin_host_port(origin_raw) else {
        return false;
    };
    if let Some(host_raw) = headers.get(header::HOST).and_then(|v| v.to_str().ok()) {
        let host_norm = host_raw.trim().to_ascii_lowercase();
        let host_only = host_norm
            .strip_suffix(":443")
            .or_else(|| host_norm.strip_suffix(":80"))
            .unwrap_or(&host_norm);
        if origin_hp == host_norm || origin_hp == host_only {
            return true;
        }
    }
    if let Some(ref pub_url) = state.public_base_url {
        if let Some(pub_hp) = origin_host_port(pub_url) {
            if origin_hp == pub_hp {
                return true;
            }
        }
    }
    false
}

async fn csrf_origin_middleware(
    State(state): State<Arc<AppState>>,
    req: Request,
    next: Next,
) -> Response {
    let is_state_changing = matches!(
        *req.method(),
        Method::POST | Method::PUT | Method::PATCH | Method::DELETE
    );
    if is_state_changing
        && req.uri().path().starts_with("/api/")
        && !is_same_origin_request(&state, req.headers())
    {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "cross-origin request blocked" })),
        )
            .into_response();
    }
    next.run(req).await
}

async fn security_headers_middleware(req: Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let is_api = path.starts_with("/api/");
    let is_immutable_asset = path.starts_with("/assets/");
    let mut resp = next.run(req).await;
    let h = resp.headers_mut();
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    if !is_api {
        h.insert(
            header::CONTENT_SECURITY_POLICY,
            HeaderValue::from_static(
                "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; connect-src 'self' ws: wss:; font-src 'self' data:; frame-ancestors 'none'; base-uri 'self'; form-action 'self'",
            ),
        );
    }
    if is_api {
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store, max-age=0"),
        );
    } else if !is_immutable_asset {
        // Ensure index.html and SPA routes always pick up fresh UI updates immediately
        h.insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-cache"),
        );
    }
    resp
}

async fn api_health(State(state): State<Arc<AppState>>, headers: HeaderMap) -> impl IntoResponse {
    let pangolin = headers.contains_key("x-forwarded-for")
        || headers.contains_key("x-forwarded-proto")
        || state.public_base_url.is_some();
    Json(serde_json::json!({
        "status": "ok",
        "service": "kestrel-server",
        "version": env!("CARGO_PKG_VERSION"),
        "online_agents": state.agents.len(),
        "active_sessions": state.sessions.len(),
        "pangolin_proxy_detected": pangolin,
        "public_url": state.public_base_url,
        "zero_port_mode": true,
    }))
}

async fn api_auth_status(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let initialized = state.db.has_admin().unwrap_or(false);
    let auth = resolve_auth_req(&state, &headers, addr, None);
    let pangolin = headers.contains_key("x-forwarded-for")
        || headers.contains_key("x-forwarded-proto")
        || state.public_base_url.is_some();
    let (authenticated, username, role, allowed_groups, ephemeral, enroll_token, totp_enabled) =
        match auth {
            Some(a) => {
                let has_totp = state
                    .db
                    .get_setting(&format!("totp:{}", a.username))
                    .ok()
                    .flatten()
                    .is_some();
                let tok = if a.role == UserRole::Admin {
                    Some(state.current_enroll_token())
                } else {
                    None
                };
                (
                    true,
                    Some(a.username),
                    Some(a.role),
                    a.allowed_groups,
                    a.ephemeral,
                    tok,
                    has_totp,
                )
            }
            None => (false, None, None, Vec::new(), false, None, false),
        };
    Json(AuthStatusResp {
        initialized,
        authenticated,
        username,
        role,
        allowed_groups,
        ephemeral,
        totp_enabled,
        pangolin_proxy_detected: pangolin,
        public_url: state.public_base_url.clone(),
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
    let ip = extract_client_ip(&state, &headers, addr);
    if !state.auth.check_rate_limit(&format!("setup:{}", ip), 10, 300) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({ "error": "too many setup attempts; retry later" })),
        )
            .into_response();
    }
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
    let Ok(hash) = hash_password_bounded(&state, req.password.clone()).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    match state.db.create_admin_if_empty(req.username.trim(), &hash) {
        Ok(true) => {}
        Ok(false) => {
            return (
                StatusCode::CONFLICT,
                Json(serde_json::json!({ "error": "admin already initialized" })),
            )
                .into_response();
        }
        Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let ua = extract_user_agent(&headers);
    let _ = state.db.append_audit(
        req.username.trim(),
        "admin_initialized",
        None,
        Some(&ip),
        "Initial vault administrator created",
    );
    let (raw_token, sess) = state
        .auth
        .create_session(req.username.trim(), req.ephemeral, ip, ua);
    if !sess.ephemeral {
        let _ = state.db.save_auth_session(&StoredAuthSession {
            token_hash: sess.token_hash.clone(),
            session_id: sess.session_id.clone(),
            username: sess.username.clone(),
            ip: sess.ip.clone(),
            user_agent: sess.user_agent.clone(),
            created_at: sess.created_at.to_rfc3339(),
            expires_at: sess.expires_at.to_rfc3339(),
        });
    }
    Json(serde_json::json!({
        "token": raw_token,
        "username": sess.username,
        "ephemeral": sess.ephemeral,
        "enroll_token": state.current_enroll_token(),
        "public_url": state.public_base_url,
    }))
    .into_response()
}

async fn api_auth_login(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<AuthCredentials>,
) -> Response {
    let ip = extract_client_ip(&state, &headers, addr);
    if !state.auth.check_rate_limit(&format!("login:{}", ip), 15, 300) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({ "error": "too many login attempts; wait 5 minutes" })),
        )
            .into_response();
    }
    let ua = extract_user_agent(&headers);
    let uname = req.username.trim();
    let user_hash = state.db.get_user_hash(uname).ok().flatten();
    let verify_target = user_hash
        .clone()
        .unwrap_or_else(|| state.auth.dummy_hash().to_string());
    let pw_ok = verify_password_bounded(&state, req.password.clone(), verify_target).await;
    if user_hash.is_none() || !pw_ok {
        let _ = state.db.append_audit(
            uname,
            "login_failed",
            None,
            Some(&ip),
            "Invalid credentials",
        );
        webhooks::notify_webhook(
            Arc::clone(&state.db),
            "login_failed",
            "Failed Vault Login".into(),
            format!("Invalid password attempt for '{}' from {}", uname, ip),
        );
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "invalid credentials" })),
        )
            .into_response();
    }

    // Enforce RFC 6238 TOTP 2FA with anti-replay step tracking unless this device holds
    // a valid 90-day trusted-device token (SHA-256 hash stored in SQLite).
    let mut issued_device_trust: Option<String> = None;
    let mut used_trusted_2fa = false;
    if let Ok(Some(totp_secret)) = state.db.get_setting(&format!("totp:{}", uname)) {
        let trusted_device_ok = req
            .device_trust_token
            .as_deref()
            .map(str::trim)
            .filter(|t| t.len() >= 32)
            .map(|raw| {
                let hash = AuthManager::hash_token(raw);
                state.db.has_valid_trusted_2fa(&hash, uname).unwrap_or(false)
            })
            .unwrap_or(false);

        if trusted_device_ok {
            used_trusted_2fa = true;
        } else {
            let Some(ref code) = req.totp_code else {
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(serde_json::json!({
                        "error": "2FA code required",
                        "totp_required": true
                    })),
                )
                    .into_response();
            };
            if !state.auth.check_rate_limit(&format!("totp:{}", uname), 10, 300) {
                return (
                    StatusCode::TOO_MANY_REQUESTS,
                    Json(serde_json::json!({
                        "error": "too many 2FA attempts; wait 5 minutes",
                        "totp_required": true
                    })),
                )
                    .into_response();
            }
            let now = Utc::now().timestamp().max(0) as u64;
            let matched = totp::verify_totp_step(&totp_secret, code, now);
            let step_accepted = match matched {
                Some(step) => state.db.try_advance_totp_step(uname, step).unwrap_or(false),
                None => false,
            };
            if !step_accepted {
                let _ = state.db.append_audit(
                    uname,
                    "login_failed",
                    None,
                    Some(&ip),
                    "Invalid or replayed 2FA authenticator code",
                );
                webhooks::notify_webhook(
                    Arc::clone(&state.db),
                    "login_failed",
                    "Failed 2FA Login".into(),
                    format!("Invalid TOTP code for '{}' from {}", uname, ip),
                );
                return (
                    StatusCode::UNAUTHORIZED,
                    Json(serde_json::json!({
                        "error": "invalid or already used 2FA code",
                        "totp_required": true
                    })),
                )
                    .into_response();
            }
            if req.trust_2fa && !req.ephemeral {
                let raw_trust = AuthManager::random_token(32);
                let trust_hash = AuthManager::hash_token(&raw_trust);
                let exp = (Utc::now() + Duration::days(90)).to_rfc3339();
                if state.db.save_trusted_2fa(&trust_hash, uname, &ua, &exp).is_ok() {
                    issued_device_trust = Some(raw_trust);
                }
            }
        }
    }

    let (raw_token, sess) = state.auth.create_session(uname, req.ephemeral, ip.clone(), ua);
    if !sess.ephemeral {
        let _ = state.db.save_auth_session(&StoredAuthSession {
            token_hash: sess.token_hash.clone(),
            session_id: sess.session_id.clone(),
            username: sess.username.clone(),
            ip: sess.ip.clone(),
            user_agent: sess.user_agent.clone(),
            created_at: sess.created_at.to_rfc3339(),
            expires_at: sess.expires_at.to_rfc3339(),
        });
    }
    let mode_label = if sess.ephemeral {
        "Temporary session (4h RAM-only)"
    } else if issued_device_trust.is_some() {
        "Remembered computer (90d + 2FA trusted)"
    } else if used_trusted_2fa {
        "Remembered computer (90d via trusted 2FA device)"
    } else {
        "Remembered computer (90d)"
    };
    let _ = state
        .db
        .append_audit(&sess.username, "login_success", None, Some(&ip), mode_label);
    let Some((role, allowed_groups)) = state.db.get_user_access(&sess.username).ok().flatten() else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let login_enroll = if role == UserRole::Admin {
        Some(state.current_enroll_token())
    } else {
        None
    };
    Json(serde_json::json!({
        "token": raw_token,
        "username": sess.username,
        "role": role,
        "allowed_groups": allowed_groups,
        "ephemeral": sess.ephemeral,
        "device_trust_token": issued_device_trust,
        "enroll_token": login_enroll,
        "public_url": state.public_base_url,
    }))
    .into_response()
}

async fn api_auth_logout(State(state): State<Arc<AppState>>, headers: HeaderMap) -> impl IntoResponse {
    if let Some(tok) = extract_bearer(&headers) {
        state.auth.revoke_token(&tok);
        let _ = state
            .db
            .delete_auth_session_by_hash(&AuthManager::hash_token(&tok));
    }
    Json(serde_json::json!({ "ok": true }))
}

async fn api_change_password(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<ChangePasswordReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let user = auth.username;
    let tok = auth.token;
    if !state.auth.check_rate_limit(&format!("pw_op:{}", user), 10, 300) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({ "error": "too many password attempts; wait 5 minutes" })),
        )
            .into_response();
    }
    if req.new_password.len() < 8 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "new password must be at least 8 characters" })),
        )
            .into_response();
    }
    let Ok(Some(current_hash)) = state.db.get_user_hash(&user) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !verify_password_bounded(&state, req.current_password.clone(), current_hash).await {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "current password is incorrect" })),
        )
            .into_response();
    }
    let Ok(new_hash) = hash_password_bounded(&state, req.new_password.clone()).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if state.db.update_user_password(&user, &new_hash).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let revoked = state.auth.revoke_other_sessions(&user, tok.as_deref());
    let keep_hash = tok.as_deref().map(AuthManager::hash_token);
    let _ = state
        .db
        .delete_other_auth_sessions(&user, keep_hash.as_deref());
    let _ = state.db.delete_trusted_2fa_for_user(&user);
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &user,
        "password_changed",
        None,
        Some(&ip),
        &format!("Vault password rotated via Argon2id (revoked {} other sessions & trusted 2FA devices)", revoked),
    );
    Json(serde_json::json!({ "ok": true, "revoked_other_sessions": revoked })).into_response()
}

async fn api_totp_setup(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let user = auth.username;
    if state.db.get_setting(&format!("totp:{}", user)).ok().flatten().is_some() {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "2FA is already enabled; disable it with your password first" })),
        )
            .into_response();
    }
    let secret = totp::generate_secret_base32();
    state.auth.store_pending_totp(&user, secret.clone());
    let otpauth_uri = totp::build_otpauth_uri(&user, &secret);
    Json(serde_json::json!({
        "secret": secret,
        "otpauth_uri": otpauth_uri,
    }))
    .into_response()
}

async fn api_totp_enable(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<TotpEnableReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let user = auth.username;
    if !state.auth.check_rate_limit(&format!("pw_op:{}", user), 10, 300) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({ "error": "too many verification attempts; wait 5 minutes" })),
        )
            .into_response();
    }
    if state.db.get_setting(&format!("totp:{}", user)).ok().flatten().is_some() {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "2FA is already enabled; disable it with your password first" })),
        )
            .into_response();
    }
    let Ok(Some(hash)) = state.db.get_user_hash(&user) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !verify_password_bounded(&state, req.password.clone(), hash).await {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "current vault password is incorrect" })),
        )
            .into_response();
    }
    let Some(server_secret) = state.auth.take_pending_totp(&user) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "2FA setup expired; click Enable TOTP 2FA again" })),
        )
            .into_response();
    };
    if !req.secret.trim().is_empty() && req.secret.trim() != server_secret {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "TOTP setup mismatch; restart 2FA setup" })),
        )
            .into_response();
    }
    let now = Utc::now().timestamp().max(0) as u64;
    let Some(step) = totp::verify_totp_step(&server_secret, &req.code, now) else {
        // Restore pending secret so user can retry typo without regenerating QR
        state.auth.store_pending_totp(&user, server_secret);
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "invalid 6-digit authenticator code" })),
        )
            .into_response();
    };
    if state
        .db
        .set_setting(&format!("totp:{}", user), &server_secret)
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let _ = state
        .db
        .set_setting(&format!("totp_last_step:{}", user), &step.to_string());
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &user,
        "totp_enabled",
        None,
        Some(&ip),
        "TOTP 2FA enabled on vault account",
    );
    Json(serde_json::json!({ "ok": true, "totp_enabled": true })).into_response()
}

async fn api_totp_disable(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<TotpDisableReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let user = auth.username;
    if !state.auth.check_rate_limit(&format!("pw_op:{}", user), 10, 300) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({ "error": "too many password attempts; wait 5 minutes" })),
        )
            .into_response();
    }
    let Ok(Some(hash)) = state.db.get_user_hash(&user) else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !verify_password_bounded(&state, req.password.clone(), hash).await {
        return (
            StatusCode::UNAUTHORIZED,
            Json(serde_json::json!({ "error": "invalid password" })),
        )
            .into_response();
    }
    let _ = state.db.delete_setting(&format!("totp:{}", user));
    let _ = state.db.delete_setting(&format!("totp_last_step:{}", user));
    let _ = state.db.delete_trusted_2fa_for_user(&user);
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &user,
        "totp_disabled",
        None,
        Some(&ip),
        "TOTP 2FA disabled on vault account",
    );
    Json(serde_json::json!({ "ok": true, "totp_enabled": false })).into_response()
}

async fn api_list_sessions(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let list = state.auth.list_sessions(&auth.username, auth.token.as_deref());
    Json(list).into_response()
}

async fn api_revoke_session(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(session_id): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let revoked = state.auth.revoke_session_by_id(&auth.username, &session_id);
    let _ = state.db.delete_auth_session_by_id(&auth.username, &session_id);
    Json(serde_json::json!({ "ok": true, "revoked": revoked })).into_response()
}

async fn api_revoke_all_other_sessions(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let revoked_count = state
        .auth
        .revoke_other_sessions(&auth.username, auth.token.as_deref());
    let keep_hash = auth.token.as_deref().map(AuthManager::hash_token);
    let _ = state
        .db
        .delete_other_auth_sessions(&auth.username, keep_hash.as_deref());
    let revoked_trusted = state
        .db
        .delete_trusted_2fa_for_user(&auth.username)
        .unwrap_or(0);
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "sessions_revoked",
        None,
        Some(&ip),
        &format!(
            "Revoked {} other active login session(s) and {} trusted 2FA device(s)",
            revoked_count, revoked_trusted
        ),
    );
    Json(serde_json::json!({
        "ok": true,
        "revoked_count": revoked_count,
        "revoked_trusted_devices": revoked_trusted
    }))
    .into_response()
}

async fn api_create_ws_ticket(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let now = Utc::now();
    state.ws_tickets.retain(|_, v| v.expires_at > now);
    if state.ws_tickets.len() >= 256 {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({ "error": "Too many pending WebSocket tickets" })),
        )
            .into_response();
    }
    let ticket = AuthManager::random_token(16);
    state.ws_tickets.insert(
        ticket.clone(),
        WsTicketEntry {
            username: auth.username,
            session_token: auth.token,
            expires_at: now + Duration::seconds(60),
        },
    );
    Json(serde_json::json!({ "ticket": ticket })).into_response()
}

async fn api_rotate_enroll_token(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = rmm_extended_api::require_admin(&auth) {
        return resp;
    }
    let user = auth.username;
    let next = format!("ksl_enroll_{}", AuthManager::random_token(16));
    if state.db.set_setting("enroll_token", &next).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    *state.enroll_token.write().unwrap() = next.clone();
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &user,
        "enroll_token_rotated",
        None,
        Some(&ip),
        "Generated new device enrollment token",
    );
    Json(serde_json::json!({ "enroll_token": next })).into_response()
}

async fn api_get_policies(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if resolve_auth_req(&state, &headers, addr, None).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let policies: FleetPolicies = state
        .db
        .get_setting("fleet_policies")
        .ok()
        .flatten()
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default();
    Json(policies).into_response()
}

async fn api_put_policies(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(mut policies): Json<FleetPolicies>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = rmm_extended_api::require_admin(&auth) {
        return resp;
    }
    policies.idle_lock_minutes = policies.idle_lock_minutes.min(1440);
    let user = auth.username;
    let Ok(json) = serde_json::to_string(&policies) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if state.db.set_setting("fleet_policies", &json).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &user,
        "policies_updated",
        None,
        Some(&ip),
        "Updated default fleet capability policies",
    );
    Json(policies).into_response()
}

async fn api_list_devices(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let devices: Vec<_> = state
        .list_device_summaries()
        .into_iter()
        .filter(|d| rmm_extended_api::can_access_group(&auth, &d.group))
        .collect();
    Json(devices).into_response()
}

async fn api_update_device_meta(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
    Json(req): Json<DeviceMetaReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = rmm_extended_api::require_operator(&auth) {
        return resp;
    }
    if !rmm_extended_api::can_access_device(&state, &auth, &device_id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !is_valid_device_id(&device_id) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "invalid device_id" })),
        )
            .into_response();
    }
    let clean_tags: Vec<String> = req
        .tags
        .into_iter()
        .map(|t| t.trim().chars().take(32).collect::<String>())
        .filter(|t| !t.is_empty())
        .take(8)
        .collect();
    let clean_group: String = req.group.trim().chars().take(48).collect();
    if auth.role != UserRole::Admin && !auth.allowed_groups.is_empty() {
        let allowed = !clean_group.is_empty()
            && auth
                .allowed_groups
                .iter()
                .any(|g| g.eq_ignore_ascii_case(&clean_group));
        if !allowed {
            return (
                StatusCode::FORBIDDEN,
                Json(serde_json::json!({ "error": "Cannot assign device outside your allowed groups" })),
            )
                .into_response();
        }
    }
    let clean_channel = match req.rollout_channel.trim().to_ascii_lowercase().as_str() {
        "canary" => "canary".to_string(),
        "pinned" => "pinned".to_string(),
        _ => "stable".to_string(),
    };
    let payload = DeviceMetaReq {
        notes: req.notes.chars().take(500).collect(),
        tags: clean_tags,
        group: clean_group,
        pinned: req.pinned,
        auto_curtain: req.auto_curtain,
        auto_block_input: req.auto_block_input,
        auto_lock_on_disconnect: req.auto_lock_on_disconnect,
        rollout_channel: clean_channel,
    };
    let Ok(json) = serde_json::to_string(&payload) else {
        return StatusCode::BAD_REQUEST.into_response();
    };
    if state
        .db
        .set_setting(&format!("device_meta:{}", device_id), &json)
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    state.invalidate_device_meta_cache();
    Json(payload).into_response()
}

async fn api_delete_device(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = rmm_extended_api::require_admin(&auth) {
        return resp;
    }
    let user = auth.username;
    if let Some((_, agent)) = state.agents.remove(&device_id) {
        let _ = agent.tx.try_send(OutgoingWs::signal(SignalMessage::Error {
            message: "device revoked by admin".into(),
        }));
    }
    let active_sids: Vec<String> = state
        .sessions
        .iter()
        .filter(|e| e.value().device_id == device_id)
        .map(|e| e.key().clone())
        .collect();
    for sid in active_sids {
        if let Some((_, sess)) = state.sessions.remove(&sid) {
            let _ = sess.client_tx.try_send(OutgoingWs::signal(SignalMessage::SessionClose {
                session_id: sid.clone(),
                reason: "device revoked by admin".into(),
            }));
            let _ = sess.agent_tx.try_send(OutgoingWs::signal(SignalMessage::SessionClose {
                session_id: sid,
                reason: "device revoked by admin".into(),
            }));
        }
    }
    let deleted = state.db.delete_device(&device_id).unwrap_or(false);
    state.invalidate_device_meta_cache();
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &user,
        "device_revoked",
        Some(&device_id),
        Some(&ip),
        "Removed device from fleet",
    );
    Json(serde_json::json!({ "ok": true, "deleted": deleted })).into_response()
}

async fn api_wake_device(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
    Json(req): Json<WolReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = rmm_extended_api::require_operator(&auth) {
        return resp;
    }
    if !rmm_extended_api::can_access_device(&state, &auth, &device_id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let user = auth.username;
    let mac = req.mac_address.trim().to_string();
    let Some(mac_bytes) = parse_mac_bytes(&mac) else {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "invalid MAC address format (expected AA:BB:CC:DD:EE:FF)" })),
        )
            .into_response();
    };
    let local_sent = send_wol_packet_bytes(&mac_bytes).is_ok();
    let mut relays_notified = 0usize;
    for entry in state.agents.iter() {
        if entry.key() != &device_id {
            let _ = entry.value().tx.try_send(OutgoingWs::signal(SignalMessage::WakeOnLan {
                mac_address: mac.clone(),
            }));
            relays_notified += 1;
        }
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &user,
        "wake_on_lan",
        Some(&device_id),
        Some(&ip),
        &format!("MAC {} (local={}, relays={})", mac, local_sent, relays_notified),
    );
    Json(serde_json::json!({
        "ok": true,
        "local_broadcast_sent": local_sent,
        "relays_notified": relays_notified,
    }))
    .into_response()
}

async fn api_reboot_device(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = rmm_extended_api::require_operator(&auth) {
        return resp;
    }
    if !rmm_extended_api::can_access_device(&state, &auth, &device_id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(agent) = state.agents.get(&device_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Device is offline" })),
        )
            .into_response();
    };
    let device_name = agent.name.clone();
    let sent = agent
        .tx
        .try_send(OutgoingWs::signal(SignalMessage::HostAction {
            action: "reboot".into(),
        }))
        .is_ok();
    drop(agent);
    if !sent {
        return (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": "Failed to deliver reboot command to agent" })),
        )
            .into_response();
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "device_reboot",
        Some(&device_id),
        Some(&ip),
        &format!("Sent remote force-reboot to {}", device_name),
    );
    Json(serde_json::json!({
        "ok": true,
        "message": format!("Reboot command sent to {} — it will reconnect automatically after boot", device_name),
    }))
    .into_response()
}

pub(crate) fn send_wol_packet(mac_str: &str) -> anyhow::Result<()> {
    let mac = parse_mac_bytes(mac_str).ok_or_else(|| anyhow::anyhow!("invalid MAC"))?;
    send_wol_packet_bytes(&mac)
}

fn send_wol_packet_bytes(mac: &[u8; 6]) -> anyhow::Result<()> {
    let mut packet = [0xFFu8; 102];
    for i in 0..16 {
        packet[6 + i * 6..12 + i * 6].copy_from_slice(mac);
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
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if req.allow_permanent {
        if let Err(resp) = rmm_extended_api::require_admin(&auth) {
            return resp;
        }
    } else if let Err(resp) = rmm_extended_api::require_operator(&auth) {
        return resp;
    }
    let user = auth.username;
    let token = AuthManager::random_token(16);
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
            let ip = extract_client_ip(&state, &headers, addr);
            let _ = state.db.append_audit(
                &user,
                "support_link_created",
                None,
                Some(&ip),
                &format!(
                    "{} ({})",
                    rec.label,
                    if rec.allow_permanent {
                        "Quick + Permanent"
                    } else {
                        "One-Time Only"
                    }
                ),
            );
            Json(rec).into_response()
        }
        Err(_) => StatusCode::INTERNAL_SERVER_ERROR.into_response(),
    }
}

async fn api_list_support_links(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = rmm_extended_api::require_operator(&auth) {
        return resp;
    }
    let mut links = state.db.list_support_links().unwrap_or_default();
    if auth.role != UserRole::Admin {
        links.retain(|l| !l.allow_permanent);
    }
    Json(links).into_response()
}

async fn api_delete_support_link(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(token): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = rmm_extended_api::require_operator(&auth) {
        return resp;
    }
    if auth.role != UserRole::Admin {
        if let Ok(Some(link)) = state.db.get_support_link(&token) {
            if link.allow_permanent {
                return StatusCode::FORBIDDEN.into_response();
            }
        }
    }
    let deleted = state.db.delete_support_link(&token).unwrap_or(false);
    Json(serde_json::json!({ "ok": true, "deleted": deleted })).into_response()
}

fn is_support_link_usable(link: &crate::db::SupportLinkRecord) -> bool {
    let unexpired = chrono::DateTime::parse_from_rfc3339(&link.expires_at)
        .map(|dt| dt.with_timezone(&Utc) > Utc::now())
        .unwrap_or(false);
    if !unexpired {
        return false;
    }
    if !link.allow_permanent && link.used_count > 0 {
        return false;
    }
    true
}

async fn api_public_support_info(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(token): Path<String>,
) -> Response {
    let ip = extract_client_ip(&state, &headers, addr);
    if !state.auth.check_rate_limit(&format!("pub_support:{}", ip), 60, 300) {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({ "error": "too many requests; retry shortly" })),
        )
            .into_response();
    }
    let Ok(Some(link)) = state.db.get_support_link(&token) else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Support link not found or expired" })),
        )
            .into_response();
    };
    if !is_support_link_usable(&link) {
        let msg = if !link.allow_permanent && link.used_count > 0 {
            "One-time support link has already been used"
        } else {
            "Support link has expired"
        };
        return (StatusCode::GONE, Json(serde_json::json!({ "error": msg }))).into_response();
    }
    let base_url = resolve_public_base(&state, &headers);
    let ws_url = base_url
        .replace("https://", "wss://")
        .replace("http://", "ws://")
        + "/ws/agent";

    let exe_present = state.bin_dir.join("kestrel-quicksupport.exe").exists()
        || state.bundled_bin_dir.join("kestrel-quicksupport.exe").exists();

    Json(serde_json::json!({
        "token": link.token,
        "label": link.label,
        "allow_permanent": link.allow_permanent,
        "expires_at": link.expires_at,
        "server_ws_url": ws_url,
        "windows_exe_ready": exe_present,
        "downloads": {
            "windows_exe": format!("/api/downloads/kestrel-quicksupport.exe?token={}", link.token),
            "windows_cmd": format!("/api/downloads/kestrel-quick-windows.cmd?token={}", link.token),
            "macos_sh": format!("/api/downloads/kestrel-quick-macos.command?token={}", link.token),
            "linux_sh": format!("/api/downloads/kestrel-quick-linux.sh?token={}", link.token),
        }
    }))
    .into_response()
}

fn sha256_file(path: &std::path::Path) -> Option<(u64, String)> {
    use std::io::Read;
    let file = std::fs::File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    let size = meta.len();
    if size < 1024 {
        return None;
    }
    // Stream in 64 KiB chunks so hashing 20-64 MB installers never spikes server RAM.
    let mut reader = std::io::BufReader::with_capacity(64 * 1024, file);
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total: u64 = 0;
    loop {
        let n = reader.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        total += n as u64;
    }
    if total < 1024 {
        return None;
    }
    Some((total, hex::encode(hasher.finalize())))
}

/// Stat-cached SHA-256 lookup so repeated `/api/downloads` and `/api/downloads/manifest.json`
/// requests never re-read or re-hash ~100 MB of binaries on the Tokio runtime.
fn sha256_file_cached(
    cache: &dashmap::DashMap<PathBuf, (u64, std::time::SystemTime, String)>,
    path: &std::path::Path,
) -> Option<(u64, String)> {
    let meta = std::fs::metadata(path).ok()?;
    let size = meta.len();
    if size < 1024 {
        cache.remove(path);
        return None;
    }
    let mtime = meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH);
    if let Some(entry) = cache.get(path) {
        if entry.0 == size && entry.1 == mtime {
            return Some((size, entry.2.clone()));
        }
    }
    let (actual_size, hash) = sha256_file(path)?;
    cache.insert(path.to_path_buf(), (actual_size, mtime, hash.clone()));
    Some((actual_size, hash))
}

fn read_bin_meta(db: &Database, filename: &str) -> Option<BinMeta> {
    let raw = db.get_setting(&format!("bin_meta:{}", filename)).ok()??;
    serde_json::from_str(&raw).ok()
}

fn write_bin_meta(db: &Database, filename: &str, source: &str, sha256: &str) {
    let meta = BinMeta {
        source: source.to_string(),
        sha256: sha256.to_string(),
        version: env!("CARGO_PKG_VERSION").to_string(),
    };
    if let Ok(json) = serde_json::to_string(&meta) {
        let _ = db.set_setting(&format!("bin_meta:{}", filename), &json);
    }
}

fn atomic_write_bin(dest_dir: &std::path::Path, filename: &str, bytes: &[u8]) -> std::io::Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    static TMP_SEQ: AtomicU64 = AtomicU64::new(1);
    std::fs::create_dir_all(dest_dir)?;
    let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp = dest_dir.join(format!(".{}.{}.{}.tmp", filename, std::process::id(), seq));
    let dest = dest_dir.join(filename);
    std::fs::write(&tmp, bytes)?;
    if std::fs::rename(&tmp, &dest).is_err() {
        let _ = std::fs::remove_file(&dest);
        if let Err(e) = std::fs::rename(&tmp, &dest) {
            let _ = std::fs::remove_file(&tmp);
            return Err(e);
        }
    }
    Ok(())
}

fn sync_bundled_bins(
    bundled_dir: &std::path::Path,
    bin_dir: &std::path::Path,
    db: &Database,
    force: bool,
) -> BinSyncReport {
    let mut report = BinSyncReport::default();
    if !bundled_dir.exists() || bundled_dir == bin_dir {
        return report;
    }
    let _ = std::fs::create_dir_all(bin_dir);

    for &filename in MANAGED_BINS {
        let src_path = bundled_dir.join(filename);
        let Ok(src_bytes) = std::fs::read(&src_path) else {
            continue;
        };
        if src_bytes.len() < 1024 {
            continue;
        }
        report.bundled_available += 1;
        let bundled_sha = hex::encode(Sha256::digest(&src_bytes));
        let existing = sha256_file(&bin_dir.join(filename));
        let meta = read_bin_meta(db, filename);

        match existing {
            None => {
                if atomic_write_bin(bin_dir, filename, &src_bytes).is_ok() {
                    write_bin_meta(db, filename, "bundled", &bundled_sha);
                    report.installed += 1;
                }
            }
            Some((_, cur_sha)) if cur_sha == bundled_sha => {
                if meta.is_none() {
                    write_bin_meta(db, filename, "bundled", &bundled_sha);
                }
                report.up_to_date += 1;
            }
            Some(_) => {
                let is_custom = meta
                    .as_ref()
                    .map(|m| m.source == "custom")
                    .unwrap_or(false);
                if force || !is_custom {
                    if atomic_write_bin(bin_dir, filename, &src_bytes).is_ok() {
                        write_bin_meta(db, filename, "bundled", &bundled_sha);
                        report.updated += 1;
                    }
                } else {
                    report.preserved_custom += 1;
                }
            }
        }
    }
    report
}

fn inspect_bin(
    state: &AppState,
    filename: &str,
) -> (bool, Option<u64>, Option<String>, Option<String>, bool) {
    let bundled = sha256_file_cached(&state.sha256_cache, &state.bundled_bin_dir.join(filename));
    if let Some((size, hash)) = sha256_file_cached(&state.sha256_cache, &state.bin_dir.join(filename))
    {
        let meta = read_bin_meta(&state.db, filename);
        let source = meta
            .as_ref()
            .map(|m| m.source.clone())
            .unwrap_or_else(|| {
                if bundled.as_ref().map(|(_, bh)| bh == &hash).unwrap_or(false) {
                    "bundled".to_string()
                } else {
                    "custom".to_string()
                }
            });
        let bundled_update_available = bundled
            .as_ref()
            .map(|(_, bh)| bh != &hash)
            .unwrap_or(false);
        return (
            true,
            Some(size),
            Some(hash),
            Some(source),
            bundled_update_available,
        );
    }
    if let Some((size, hash)) = bundled {
        return (true, Some(size), Some(hash), Some("bundled".to_string()), false);
    }
    (false, None, None, None, false)
}

async fn api_list_downloads(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if resolve_auth_req(&state, &headers, addr, None).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let catalog: &[(&str, &str, &str, &str, &str)] = &[
        (
            "full-win-setup",
            "Kestrel Full (Console + Host Agent) — Windows Installer",
            "Windows 10/11 x64",
            "Kestrel-Full-Setup.exe",
            "All-in-one installer for your own PC: installs the Kestrel Console viewer app AND the 24/7 Host Agent boot service pre-connected to your server.",
        ),
        (
            "agent-win-setup",
            "Kestrel Host Agent — Windows Installer",
            "Windows 10/11 x64",
            "Kestrel-HostAgent-Setup.exe",
            "Installs ONLY the 24/7 background boot service on a PC you want to connect TO (works at the Windows Login Screen after reboot).",
        ),
        (
            "agent-linux-deb",
            "Kestrel Host Agent — Linux Package (.deb)",
            "Debian / Ubuntu x64",
            "kestrel-agent_0.5.4_amd64.deb",
            "Installs kestrel-agent + systemd background auto-start service on Linux desktops or servers you want to reach anytime.",
        ),
        (
            "quicksupport-win",
            "Kestrel Quick Support (Zero Install)",
            "Windows 10/11",
            "kestrel-quicksupport.exe",
            "Single file for friends & family. No installation: shows a 6-digit code, live permission toggles, and a red Panic Disconnect button.",
        ),
        (
            "console-win-setup",
            "Kestrel Console — Windows Installer (Viewer Only)",
            "Windows 10/11 x64",
            "Kestrel-Console-Setup.exe",
            "Installs ONLY the desktop viewer app + Desktop & Start Menu shortcuts (no background Host Agent).",
        ),
        (
            "console-macos-dmg",
            "Kestrel Console — macOS Installer (Viewer Only)",
            "macOS 12.3+",
            "Kestrel-Console-macOS.dmg",
            "Drag Kestrel Console.app to Applications to view and control your remote computers from a Mac.",
        ),
        (
            "console-android-apk",
            "Kestrel Console — Android App",
            "Android 8+",
            "kestrel-android.apk",
            "Native Android app with virtual trackpad and quick keys to control your PCs from your phone.",
        ),
        (
            "console-win-portable",
            "Kestrel Console (Portable .exe)",
            "Windows 10/11",
            "kestrel-desktop.exe",
            "Standalone ~0.7 MB viewer executable with no installer (run from USB or any folder).",
        ),
        (
            "console-linux-bin",
            "Kestrel Console (Linux Binary)",
            "Linux x86_64",
            "kestrel-desktop-linux",
            "Standalone Linux desktop viewer binary installed automatically by the Linux Full setup script.",
        ),
        (
            "agent-win-portable",
            "Kestrel Host Agent (Portable .exe)",
            "Windows 10/11",
            "kestrel-agent.exe",
            "Standalone ~2.1 MB host agent binary used by PowerShell scripts and automated deployments.",
        ),
        (
            "agent-macos-bin",
            "Kestrel Host Agent (macOS Binary)",
            "macOS Apple Silicon / Intel",
            "kestrel-agent-macos",
            "Standalone ScreenCaptureKit + VideoToolbox host daemon installed by the macOS .sh setup script.",
        ),
        (
            "agent-linux-bin",
            "Kestrel Host Agent (Linux x86_64 Binary)",
            "Linux x86_64",
            "kestrel-agent-linux",
            "Standalone PipeWire/X11 + VAAPI/NVENC host daemon installed by the Linux .sh setup script.",
        ),
        (
            "agent-linux-arm64-bin",
            "Kestrel Host Agent (Linux ARM64 / Raspberry Pi)",
            "Linux ARM64",
            "kestrel-agent-linux-arm64",
            "Native ARM64 host daemon for Raspberry Pi, Orange Pi, Ampere, and ARM64 Linux servers.",
        ),
    ];

    let mut out = Vec::with_capacity(catalog.len());
    for &(id, label, platform, filename, description) in catalog {
        let (available, size_bytes, sha256, source, bundled_update_available) =
            inspect_bin(&state, filename);
        out.push(DownloadArtifact {
            id,
            label,
            platform,
            filename,
            description,
            available,
            size_bytes,
            sha256,
            source,
            bundled_update_available,
            download_url: format!("/api/downloads/{}", filename),
        });
    }
    Json(out).into_response()
}

async fn api_sync_bundled_bins(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Option<Json<SyncBinsReq>>,
) -> Response {
    let Some(auth) = resolve_auth_no_proxy(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = rmm_extended_api::require_admin(&auth) {
        return resp;
    }
    let user = auth.username;
    let force = body.map(|b| b.0.force).unwrap_or(true);
    let report = sync_bundled_bins(&state.bundled_bin_dir, &state.bin_dir, &state.db, force);
    state.sha256_cache.clear();
    if report.installed + report.updated > 0 {
        let ip = extract_client_ip(&state, &headers, addr);
        let _ = state.db.append_audit(
            &user,
            "bins_synced",
            None,
            Some(&ip),
            &format!(
                "Synced bundled installers (installed={}, updated={}, up_to_date={}, force={})",
                report.installed, report.updated, report.up_to_date, force
            ),
        );
    }
    Json(report).into_response()
}

async fn api_create_download_ticket(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_no_proxy(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = rmm_extended_api::require_admin(&auth) {
        return resp;
    }
    let now = Utc::now();
    state.download_tickets.retain(|_, exp| *exp > now);
    if state.download_tickets.len() >= 256 {
        return (
            StatusCode::TOO_MANY_REQUESTS,
            Json(serde_json::json!({ "error": "Too many pending download tickets" })),
        )
            .into_response();
    }
    let ticket = AuthManager::random_token(16);
    state
        .download_tickets
        .insert(ticket.clone(), now + chrono::Duration::seconds(90));
    Json(serde_json::json!({ "ticket": ticket })).into_response()
}

fn consume_download_ticket(state: &AppState, ticket: Option<&str>) -> bool {
    let Some(t) = ticket.filter(|s| is_valid_hex_token(s)) else {
        return false;
    };
    if let Some((_, exp)) = state.download_tickets.remove(t) {
        return exp > Utc::now();
    }
    false
}

async fn api_download_helper(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(filename): Path<String>,
    Query(q): Query<WsTokenQuery>,
) -> Response {
    let base_url = resolve_public_base(&state, &headers);
    let ws_url = base_url
        .replace("https://", "wss://")
        .replace("http://", "ws://")
        + "/ws/agent";

    if filename == "manifest.json" {
        let ip = extract_client_ip(&state, &headers, addr);
        if !state.auth.check_rate_limit(&format!("manifest:{}", ip), 60, 60) {
            return (
                StatusCode::TOO_MANY_REQUESTS,
                Json(serde_json::json!({ "error": "rate limit exceeded" })),
            )
                .into_response();
        }
        let mut entries = serde_json::Map::new();
        for &bin in MANAGED_BINS {
            let (available, size_bytes, sha256, source, _) = inspect_bin(&state, bin);
            if available {
                let sig_name = format!("{}.sig", bin);
                let signature_b64 = std::fs::read_to_string(state.bin_dir.join(&sig_name))
                    .or_else(|_| std::fs::read_to_string(state.bundled_bin_dir.join(&sig_name)))
                    .ok()
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty());
                let mut entry = serde_json::json!({
                    "filename": bin,
                    "version": env!("CARGO_PKG_VERSION"),
                    "size_bytes": size_bytes,
                    "sha256": sha256,
                    "source": source,
                    // Use relative same-origin path so agents/consoles connected via Tailscale,
                    // LAN, or Pangolin never fail same-origin validation due to KESTREL_PUBLIC_URL.
                    "download_url": format!("/api/downloads/{}", bin),
                });
                if let (Some(sig), Some(obj)) = (signature_b64, entry.as_object_mut()) {
                    obj.insert("signature_b64".into(), serde_json::Value::String(sig));
                }
                entries.insert(bin.to_string(), entry);
            }
        }
        return Json(serde_json::json!({
            "server_version": env!("CARGO_PKG_VERSION"),
            "artifacts": entries,
        }))
        .into_response();
    }

    // Allowlist strictly safe filenames (zero path traversal)
    let allowed_bins = [
        "Kestrel-Full-Setup.exe",
        "Kestrel-Console-Setup.exe",
        "Kestrel-HostAgent-Setup.exe",
        "Kestrel-Console-macOS.dmg",
        "Kestrel-macOS.dmg",
        "kestrel-agent_0.5.4_amd64.deb",
        "kestrel-desktop.exe",
        "kestrel-desktop-macos",
        "kestrel-desktop-linux",
        "kestrel-agent.exe",
        "kestrel-quicksupport.exe",
        "kestrel-quicksupport-windows.exe",
        "kestrel-android.apk",
        "kestrel-agent-macos",
        "kestrel-agent-linux",
        "kestrel-agent-linux-arm64",
    ];

    let is_ticket_authed = consume_download_ticket(&state, q.ticket.as_deref());
    let is_admin_authed = is_ticket_authed
        || resolve_auth_no_proxy(&state, &headers, addr, q.token.as_deref())
            .map(|a| a.role == UserRole::Admin)
            .unwrap_or(false);

    if allowed_bins.contains(&filename.as_str()) {
        let actual_name = match filename.as_str() {
            "kestrel-quicksupport-windows.exe" => "kestrel-quicksupport.exe",
            "Kestrel-macOS.dmg" => "Kestrel-Console-macOS.dmg",
            other => other,
        };
        let candidate = state.bin_dir.join(actual_name);
        let chosen_path = match tokio::fs::metadata(&candidate).await {
            Ok(m) if m.is_file() && m.len() >= 1024 => Some((candidate, m.len())),
            _ => {
                let bundled = state.bundled_bin_dir.join(actual_name);
                match tokio::fs::metadata(&bundled).await {
                    Ok(m) if m.is_file() && m.len() >= 1024 => Some((bundled, m.len())),
                    _ => None,
                }
            }
        };
        if let Some((path, file_len)) = chosen_path {
            if let Ok(file) = tokio::fs::File::open(&path).await {
                use tokio::io::AsyncReadExt;
                let content_type = if actual_name.ends_with(".apk") {
                    "application/vnd.android.package-archive"
                } else {
                    "application/octet-stream"
                };
                // Stream file in 64KB chunks instead of buffering 64MB installers into RAM per download
                let stream = futures_util::stream::try_unfold(file, |mut f| async move {
                    let mut buf = vec![0u8; 64 * 1024];
                    match f.read(&mut buf).await {
                        Ok(0) => Ok(None),
                        Ok(n) => {
                            buf.truncate(n);
                            Ok(Some((axum::body::Bytes::from(buf), f)))
                        }
                        Err(e) => Err(e),
                    }
                });
                let disp = format!("attachment; filename=\"{}\"", actual_name);
                let len_str = file_len.to_string();
                return (
                    StatusCode::OK,
                    [
                        ("content-type", content_type),
                        ("content-disposition", disp.as_str()),
                        ("content-length", len_str.as_str()),
                    ],
                    axum::body::Body::from_stream(stream),
                )
                    .into_response();
            }
        }
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({
                "error": format!("{} not placed in KESTREL_BIN_DIR (/bins) yet.", actual_name)
            })),
        )
            .into_response();
    }

    let token = q.token.unwrap_or_default();

    if filename == "kestrel-install-linux.sh"
        || filename == "kestrel-install-full-linux.sh"
        || filename == "kestrel-install-macos.sh"
        || filename == "kestrel-install-full-macos.sh"
    {
        let enroll_tok = if is_admin_authed {
            sanitize_script_token(&state.current_enroll_token())
        } else {
            "PASTE_ENROLL_TOKEN".to_string()
        };
        let install_sh = if filename == "kestrel-install-full-macos.sh" {
            render_macos_full_install_script(&base_url, &ws_url, &enroll_tok)
        } else if filename == "kestrel-install-macos.sh" {
            render_macos_install_script(&base_url, "kestrel-agent-macos", &ws_url, &enroll_tok)
        } else if filename == "kestrel-install-full-linux.sh" {
            render_linux_full_install_script(&base_url, &ws_url, &enroll_tok)
        } else {
            render_linux_install_script(&base_url, "kestrel-agent-linux", &ws_url, &enroll_tok)
        };
        let disp = format!("attachment; filename=\"{}\"", filename);
        return (
            StatusCode::OK,
            [
                ("content-type", "text/x-shellscript; charset=utf-8"),
                ("content-disposition", disp.as_str()),
            ],
            install_sh,
        )
            .into_response();
    }

    if filename == "kestrel-install-windows.ps1" {
        // Requires valid single-use download ticket or auth token to embed enrollment token
        let enroll_tok = if is_admin_authed {
            sanitize_script_token(&state.current_enroll_token())
        } else {
            "PASTE_ENROLL_TOKEN".to_string()
        };
        let ps1 = format!(
            "$ErrorActionPreference = 'Stop'\r\n$isAdmin = ([Security.Principal.WindowsPrincipal][Security.Principal.WindowsIdentity]::GetCurrent()).IsInRole([Security.Principal.WindowsBuiltInRole]::Administrator)\r\n$installDir = if ($isAdmin) {{ Join-Path $env:ProgramFiles 'Kestrel Host Agent' }} else {{ Join-Path $env:LOCALAPPDATA 'Kestrel' }}\r\nNew-Item -ItemType Directory -Force -Path $installDir | Out-Null\r\n$exe = Join-Path $installDir 'kestrel-agent.exe'\r\nif ($isAdmin -and (Test-Path $exe)) {{ & $exe --stop-service 2>$null | Out-Null; Start-Sleep -Milliseconds 400 }}\r\nStop-Process -Name 'kestrel-agent' -Force -ErrorAction SilentlyContinue\r\nStart-Sleep -Milliseconds 300\r\nRemove-Item -Force (Join-Path $installDir 'kestrel-agent.exe*.old') -ErrorAction SilentlyContinue\r\n$tmpExe = Join-Path $installDir '.kestrel-agent.download.exe'\r\nWrite-Host 'Downloading kestrel-agent.exe...' -ForegroundColor Cyan\r\nInvoke-WebRequest -Uri '{}/api/downloads/kestrel-agent.exe' -OutFile $tmpExe\r\n$hdr = [IO.File]::ReadAllBytes($tmpExe)\r\nif ($hdr.Length -lt 1024 -or $hdr[0] -ne 0x4D -or $hdr[1] -ne 0x5A) {{ Remove-Item -Force $tmpExe -ErrorAction SilentlyContinue; throw 'Downloaded file is not a valid Windows executable (check Pangolin bypass for /api/downloads/*)' }}\r\nMove-Item -Force $tmpExe $exe\r\n$cfgJson = @{{ server = '{}'; token = '{}'; name = '' }} | ConvertTo-Json\r\n$utf8NoBom = [Text.UTF8Encoding]::new($false)\r\nif ($isAdmin) {{\r\n  $svcDir = Join-Path $env:ProgramData 'Kestrel'\r\n  New-Item -ItemType Directory -Force -Path $svcDir | Out-Null\r\n  $icacls = Join-Path $env:SystemRoot 'System32\\icacls.exe'\r\n  & $icacls $svcDir /inheritance:r /grant:r '*S-1-5-18:(OI)(CI)F' '*S-1-5-32-544:(OI)(CI)F' | Out-Null\r\n  if ($LASTEXITCODE -ne 0) {{ throw 'Failed to secure C:\\ProgramData\\Kestrel NTFS ACLs' }}\r\n  [IO.File]::WriteAllText((Join-Path $svcDir 'agent-config.json'), $cfgJson, $utf8NoBom)\r\n  $oldId = Join-Path $env:APPDATA 'kestrel\\kestrel-agent\\config\\identity.json'\r\n  $svcId = Join-Path $svcDir 'agent-identity.json'\r\n  if ((Test-Path $oldId) -and -not (Test-Path $svcId)) {{ Copy-Item $oldId $svcId -Force }}\r\n  & $icacls (Join-Path $svcDir 'agent-config.json') /inheritance:r /grant:r '*S-1-5-18:F' '*S-1-5-32-544:F' | Out-Null\r\n  if (Test-Path $svcId) {{ & $icacls $svcId /inheritance:r /grant:r '*S-1-5-18:F' '*S-1-5-32-544:F' | Out-Null }}\r\n  Remove-Item -Force (Join-Path $installDir 'agent-config.json') -ErrorAction SilentlyContinue\r\n  Remove-ItemProperty -Path 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Run' -Name 'KestrelHostAgent' -ErrorAction SilentlyContinue\r\n  Remove-Item -Path 'HKCU:\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall\\{{9F4E2B71-6A1C-4E33-8D20-4B9A1F7C2002}}_is1' -Recurse -Force -ErrorAction SilentlyContinue\r\n  Unregister-ScheduledTask -TaskName 'KestrelHostAgent' -Confirm:$false -ErrorAction SilentlyContinue\r\n  foreach ($oldDir in @((Join-Path $env:LOCALAPPDATA 'Programs\\Kestrel Host Agent'), (Join-Path $env:LOCALAPPDATA 'Kestrel'))) {{ if ((Test-Path $oldDir) -and ($oldDir -ne $installDir)) {{ Remove-Item -Recurse -Force $oldDir -ErrorAction SilentlyContinue }} }}\r\n  & $exe --install-service\r\n  Write-Host 'Kestrel Host Agent installed as Windows Boot Service (online even at Login Screen after reboot)!' -ForegroundColor Green\r\n}} else {{\r\n  [IO.File]::WriteAllText((Join-Path $installDir 'agent-config.json'), $cfgJson, $utf8NoBom)\r\n  $action = New-ScheduledTaskAction -Execute $exe -Argument '--background'\r\n  $trigger = New-ScheduledTaskTrigger -AtLogOn\r\n  Register-ScheduledTask -TaskName 'KestrelHostAgent' -Action $action -Trigger $trigger -Force | Out-Null\r\n  Start-Process -FilePath $exe -ArgumentList '--background' -WindowStyle Hidden\r\n  Write-Host 'Kestrel Host Agent installed (user-logon mode). Re-run PowerShell as Administrator to install the pre-login Boot Service.' -ForegroundColor Green\r\n}}\r\n",
            base_url, ws_url, enroll_tok
        );
        return (
            StatusCode::OK,
            [
                ("content-type", "text/plain; charset=utf-8"),
                (
                    "content-disposition",
                    "attachment; filename=\"kestrel-install-windows.ps1\"",
                ),
            ],
            ps1,
        )
            .into_response();
    }

    let is_quick_cmd = filename == "kestrel-quick-windows.cmd";
    let is_quick_unix =
        filename == "kestrel-quick-macos.command" || filename == "kestrel-quick-linux.sh";

    if !is_quick_cmd && !is_quick_unix {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "unknown download artifact" })),
        )
            .into_response();
    }

    // Strict validation: Quick-Support helper scripts MUST carry an active, usable hex support token
    if !is_valid_hex_token(&token) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "invalid support token" })),
        )
            .into_response();
    }
    let valid_link = state
        .db
        .get_support_link(&token)
        .ok()
        .flatten()
        .map(|l| is_support_link_usable(&l))
        .unwrap_or(false);
    if !valid_link {
        return (
            StatusCode::GONE,
            Json(serde_json::json!({ "error": "support link expired, used, or not found" })),
        )
            .into_response();
    }

    if is_quick_cmd {
        let (_, _, expected_sha, _, _) = inspect_bin(&state, "kestrel-quicksupport.exe");
        let pin_sha = expected_sha.unwrap_or_default();
        let script = format!(
            "@echo off\r\nsetlocal\r\ntitle Kestrel Quick Support\r\necho Starting Kestrel Quick Support (Zero-Install E2EE)...\r\nset \"KESTREL_SERVER={}\"\r\nset \"KESTREL_TOKEN={}\"\r\nset \"KSL_DIR=%LOCALAPPDATA%\\KestrelQuickSupport\"\r\nif not exist \"%KSL_DIR%\" mkdir \"%KSL_DIR%\"\r\nset \"BIN=%KSL_DIR%\\KestrelQuickSupport.exe\"\r\necho Downloading KestrelQuickSupport.exe from {} ...\r\n\"%SystemRoot%\\System32\\curl.exe\" -fSL -o \"%BIN%\" \"{}/api/downloads/kestrel-quicksupport.exe?token={}\"\r\nif errorlevel 1 (\r\n  del /q \"%BIN%\" 2>nul\r\n  echo.\r\n  echo [ERROR] Could not download KestrelQuickSupport.exe.\r\n  echo Make sure kestrel-quicksupport.exe is available in /bins\r\n  echo and /api/downloads/* is allowed through Pangolin/proxy.\r\n  pause\r\n  exit /b 1\r\n)\r\n\"%SystemRoot%\\System32\\WindowsPowerShell\\v1.0\\powershell.exe\" -NoProfile -Command \"$b=[IO.File]::ReadAllBytes('%BIN%'); if ($b.Length -lt 1024 -or $b[0] -ne 0x4D -or $b[1] -ne 0x5A) {{ exit 1 }}; $exp='{}'; if ($exp.Length -eq 64) {{ $got=(Get-FileHash -Algorithm SHA256 -Path '%BIN%').Hash.ToLowerInvariant(); if ($got -ne $exp.ToLowerInvariant()) {{ exit 2 }} }}\"\r\nif errorlevel 1 (\r\n  del /q \"%BIN%\" 2>nul\r\n  echo.\r\n  echo [ERROR] Downloaded file failed executable or SHA-256 verification.\r\n  echo Add a Pangolin bypass rule for /api/downloads/*, /api/public/*, /help/*, and /ws/agent.\r\n  pause\r\n  exit /b 1\r\n)\r\n\"%BIN%\" --server \"%KESTREL_SERVER%\" --token \"%KESTREL_TOKEN%\"\r\n",
            ws_url, token, base_url, base_url, token, pin_sha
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
        "#!/usr/bin/env bash\nset -euo pipefail\nexport KESTREL_SERVER='{}'\nexport KESTREL_TOKEN='{}'\necho \"Launching Kestrel Quick Support (E2EE)...\"\nif command -v kestrel-quicksupport >/dev/null 2>&1; then\n  exec kestrel-quicksupport --server \"$KESTREL_SERVER\" --token \"$KESTREL_TOKEN\"\nelif command -v kestrel-agent >/dev/null 2>&1; then\n  exec kestrel-agent --server \"$KESTREL_SERVER\" --token \"$KESTREL_TOKEN\" --quick-support\nelse\n  echo 'Place kestrel-quicksupport binary in PATH or download from {}/api/downloads.'\n  exit 1\nfi\n",
        ws_url, token, base_url
    );
    let disp_header = if filename == "kestrel-quick-macos.command" {
        "attachment; filename=\"kestrel-quick-help.command\""
    } else {
        "attachment; filename=\"kestrel-quick-help.sh\""
    };
    (
        StatusCode::OK,
        [
            ("content-type", "text/x-shellscript; charset=utf-8"),
            ("content-disposition", disp_header),
        ],
        sh_script,
    )
        .into_response()
}

async fn api_upload_binary(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(filename): Path<String>,
    body: Body,
) -> Response {
    // Authenticate and validate filename BEFORE buffering up to 64 MiB of upload bytes into RAM,
    // and never trust reverse-proxy SSO headers inside the bypassed `/api/downloads/*` prefix.
    let Some(auth) = resolve_auth_no_proxy(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = rmm_extended_api::require_admin(&auth) {
        return resp;
    }
    let user = auth.username;
    if !MANAGED_BINS.contains(&filename.as_str()) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "unsupported binary filename" })),
        )
            .into_response();
    }
    let Ok(body) = axum::body::to_bytes(body, 64 * 1024 * 1024).await else {
        return (
            StatusCode::PAYLOAD_TOO_LARGE,
            Json(serde_json::json!({ "error": "binary upload exceeds 64 MiB limit" })),
        )
            .into_response();
    };
    if body.len() < 1024 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "file too small to be a valid binary" })),
        )
            .into_response();
    }
    if let Err(e) = atomic_write_bin(&state.bin_dir, &filename, &body) {
        return (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response();
    }
    state.sha256_cache.remove(&state.bin_dir.join(&filename));
    let sha = hex::encode(Sha256::digest(&body));
    write_bin_meta(&state.db, &filename, "custom", &sha);
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &user,
        "binary_uploaded",
        None,
        Some(&ip),
        &format!("Uploaded {} ({} bytes) to /bins", filename, body.len()),
    );
    Json(serde_json::json!({
        "ok": true,
        "filename": filename,
        "size_bytes": body.len(),
    }))
    .into_response()
}

async fn api_audit_logs(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = rmm_extended_api::require_admin(&auth) {
        return resp;
    }
    let logs = state.db.list_audit_logs(200).unwrap_or_default();
    Json(logs).into_response()
}

async fn ws_agent_upgrade(
    ws: WebSocketUpgrade,
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let ip = extract_client_ip(&state, &headers, addr);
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
    if !is_same_origin_request(&state, &headers) {
        return StatusCode::FORBIDDEN.into_response();
    }
    // Prefer single-use short-lived WS ticket (keeps vault bearer token out of proxy URL logs)
    let resolved = if let Some(ticket) = q.ticket.as_deref().filter(|t| is_valid_hex_token(t)) {
        match state.ws_tickets.remove(ticket) {
            Some((_, entry)) if entry.expires_at > Utc::now() => {
                if let Some(ref tok) = entry.session_token {
                    state.auth.validate_token(tok).and_then(|sess| {
                        let (role, allowed_groups) =
                            state.db.get_user_access(&sess.username).ok().flatten()?;
                        Some(ResolvedAuth {
                            username: sess.username,
                            role,
                            allowed_groups,
                            ephemeral: sess.ephemeral,
                            token: Some(tok.clone()),
                            revoked_rx: Some(sess.revoked_tx.subscribe()),
                            expires_at: Some(sess.expires_at),
                        })
                    })
                } else {
                    state
                        .db
                        .get_user_access(&entry.username)
                        .ok()
                        .flatten()
                        .map(|(role, allowed_groups)| ResolvedAuth {
                            username: entry.username,
                            role,
                            allowed_groups,
                            ephemeral: false,
                            token: None,
                            revoked_rx: None,
                            expires_at: None,
                        })
                }
            }
            _ => None,
        }
    } else {
        resolve_auth_req(&state, &headers, addr, q.token.as_deref())
    };
    let Some(auth) = resolved else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let ip = extract_client_ip(&state, &headers, addr);
    ws.max_message_size(16 * 1024 * 1024).on_upgrade(move |socket| {
        relay::handle_client_ws(
            socket,
            state,
            relay::ClientWsAuth {
                username: auth.username,
                role: auth.role,
                allowed_groups: auth.allowed_groups,
                remote_ip: ip,
                revoked_rx: auth.revoked_rx,
                expires_at: auth.expires_at,
            },
        )
    })
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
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
    let bundled_bin_dir = PathBuf::from(
        std::env::var("KESTREL_BUNDLED_BIN_DIR")
            .unwrap_or_else(|_| "/opt/kestrel/bundled-bins".into()),
    );
    let trust_proxy_header = std::env::var("KESTREL_TRUST_PROXY_USER_HEADER")
        .ok()
        .filter(|s| !s.trim().is_empty());
    let trusted_proxies: Vec<IpAddr> = std::env::var("KESTREL_TRUSTED_PROXIES")
        .unwrap_or_default()
        .split(',')
        .filter_map(|s| s.trim().parse::<IpAddr>().ok())
        .collect();
    let public_base_url = std::env::var("KESTREL_PUBLIC_URL")
        .ok()
        .filter(|s| !s.trim().is_empty());

    let db = Arc::new(Database::open(&data_dir.join("kestrel.db"))?);
    if let Ok(recovered) = db.recover_stale_running_jobs() {
        if recovered > 0 {
            info!(recovered, "Recovered stale 'running' RMM job rows from prior restart");
        }
    }
    let sync_report = sync_bundled_bins(&bundled_bin_dir, &bin_dir, &db, false);
    if sync_report.bundled_available > 0 {
        info!(
            installed = sync_report.installed,
            updated = sync_report.updated,
            up_to_date = sync_report.up_to_date,
            preserved_custom = sync_report.preserved_custom,
            "Auto-synced bundled platform installers into /bins"
        );
        if sync_report.installed + sync_report.updated > 0 {
            let _ = db.append_audit(
                "system",
                "bins_auto_synced",
                None,
                None,
                &format!(
                    "Auto-synced bundled installers v{} (installed={}, updated={}, up_to_date={}, preserved_custom={})",
                    env!("CARGO_PKG_VERSION"),
                    sync_report.installed,
                    sync_report.updated,
                    sync_report.up_to_date,
                    sync_report.preserved_custom
                ),
            );
        }
    }
    let default_enroll = format!("ksl_enroll_{}", AuthManager::random_token(16));
    let enroll_token = std::env::var("KESTREL_ENROLL_TOKEN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .inspect(|tok| {
            let _ = db.set_setting("enroll_token", tok);
        })
        .unwrap_or_else(|| {
            db.get_or_create_setting("enroll_token", &default_enroll)
                .unwrap_or(default_enroll)
        });

    let auth = Arc::new(AuthManager::new());
    if let Ok(stored) = db.load_valid_auth_sessions() {
        let restored = auth.load_persisted_sessions(stored);
        if restored > 0 {
            info!(restored, "Restored remembered vault sessions from SQLite");
        }
    }

    let state = Arc::new(AppState {
        db,
        auth,
        agents: dashmap::DashMap::new(),
        sessions: dashmap::DashMap::new(),
        pending_rmm: dashmap::DashMap::new(),
        enroll_token: RwLock::new(enroll_token),
        trust_proxy_header,
        trusted_proxies,
        public_base_url,
        bin_dir,
        bundled_bin_dir,
        argon2_sem: Arc::new(tokio::sync::Semaphore::new(3)),
        unauth_agent_sem: Arc::new(tokio::sync::Semaphore::new(64)),
        rmm_job_sem: Arc::new(tokio::sync::Semaphore::new(24)),
        download_tickets: dashmap::DashMap::new(),
        ws_tickets: dashmap::DashMap::new(),
        sha256_cache: dashmap::DashMap::new(),
        device_meta_cache: RwLock::new(None),
    });

    rmm_engine::spawn_rmm_supervisor(Arc::clone(&state));

    let api_router = Router::new()
        .route("/api/health", get(api_health))
        .route("/api/auth/status", get(api_auth_status))
        .route("/api/auth/setup", post(api_auth_setup))
        .route("/api/auth/login", post(api_auth_login))
        .route("/api/auth/logout", post(api_auth_logout))
        .route("/api/auth/ws-ticket", post(api_create_ws_ticket))
        .route("/api/auth/change-password", post(api_change_password))
        .route("/api/auth/totp/setup", post(api_totp_setup))
        .route("/api/auth/totp/enable", post(api_totp_enable))
        .route("/api/auth/totp/disable", post(api_totp_disable))
        .route("/api/auth/sessions", get(api_list_sessions))
        .route("/api/auth/sessions/revoke-all", post(api_revoke_all_other_sessions))
        .route("/api/auth/sessions/{session_id}", delete(api_revoke_session))
        .route("/api/settings/rotate-enroll-token", post(api_rotate_enroll_token))
        .route("/api/settings/policies", get(api_get_policies).put(api_put_policies))
        .route(
            "/api/settings/webhooks",
            get(rmm_api::api_get_webhooks).put(rmm_api::api_put_webhooks),
        )
        .route("/api/settings/webhooks/test", post(rmm_api::api_test_webhook))
        .route("/api/devices", get(api_list_devices))
        .route("/api/devices/update-all", post(rmm_api::api_update_all_agents))
        .route("/api/devices/bulk-action", post(rmm_api::api_bulk_action))
        .route("/api/devices/{device_id}", delete(api_delete_device))
        .route("/api/devices/{device_id}/meta", axum::routing::put(api_update_device_meta))
        .route("/api/devices/{device_id}/wol", post(api_wake_device))
        .route("/api/devices/{device_id}/reboot", post(api_reboot_device))
        .route("/api/devices/{device_id}/update", post(rmm_api::api_update_device_agent))
        .route("/api/devices/{device_id}/patches/scan", post(rmm_api::api_scan_device_patches))
        .route("/api/devices/{device_id}/patches/install", post(rmm_api::api_install_device_patches))
        .route("/api/devices/{device_id}/services", get(rmm_api::api_list_device_services))
        .route("/api/devices/{device_id}/services/action", post(rmm_api::api_control_device_service))
        .route("/api/devices/{device_id}/run-script", post(rmm_api::api_run_device_script))
        .route("/api/rmm/patches", get(rmm_api::api_list_patch_caches))
        .route(
            "/api/rmm/scripts",
            get(rmm_api::api_list_scripts).post(rmm_api::api_create_script),
        )
        .route(
            "/api/rmm/scripts/{id}",
            axum::routing::put(rmm_api::api_update_script).delete(rmm_api::api_delete_script),
        )
        .route(
            "/api/rmm/alerts/rules",
            get(rmm_extended_api::api_list_alert_rules).post(rmm_extended_api::api_create_alert_rule),
        )
        .route(
            "/api/rmm/alerts/rules/{id}",
            axum::routing::put(rmm_extended_api::api_update_alert_rule)
                .delete(rmm_extended_api::api_delete_alert_rule),
        )
        .route("/api/rmm/alerts/events", get(rmm_extended_api::api_list_alert_events))
        .route(
            "/api/rmm/alerts/events/{id}/ack",
            post(rmm_extended_api::api_ack_alert_event),
        )
        .route(
            "/api/rmm/schedules",
            get(rmm_extended_api::api_list_schedules).post(rmm_extended_api::api_create_schedule),
        )
        .route(
            "/api/rmm/schedules/{id}",
            axum::routing::put(rmm_extended_api::api_update_schedule)
                .delete(rmm_extended_api::api_delete_schedule),
        )
        .route(
            "/api/rmm/schedules/{id}/run",
            post(rmm_extended_api::api_run_schedule_now),
        )
        .route("/api/rmm/jobs", get(rmm_extended_api::api_list_job_runs))
        .route("/api/rmm/jobs/queue", post(rmm_extended_api::api_queue_job_run))
        .route("/api/rmm/jobs/{id}", delete(rmm_extended_api::api_cancel_queued_job))
        .route("/api/rmm/software", get(rmm_extended_api::api_list_software_fleet))
        .route(
            "/api/devices/{device_id}/software/scan",
            post(rmm_extended_api::api_scan_device_software),
        )
        .route(
            "/api/devices/{device_id}/software/action",
            post(rmm_extended_api::api_device_software_action),
        )
        .route(
            "/api/devices/{device_id}/metrics",
            get(rmm_extended_api::api_device_metrics),
        )
        .route(
            "/api/devices/{device_id}/event-logs",
            get(rmm_extended_api::api_device_event_logs),
        )
        .route(
            "/api/devices/{device_id}/disk-health",
            get(rmm_extended_api::api_device_disk_health),
        )
        .route(
            "/api/devices/{device_id}/power",
            post(rmm_extended_api::api_device_power_action),
        )
        .route("/api/rmm/export", get(rmm_extended_api::api_export_fleet_assets))
        .route(
            "/api/users",
            get(rmm_extended_api::api_list_users).post(rmm_extended_api::api_create_user),
        )
        .route(
            "/api/users/{username}",
            axum::routing::put(rmm_extended_api::api_update_user)
                .delete(rmm_extended_api::api_delete_user),
        )
        .route("/api/public/branding", get(rmm_extended_api::api_public_branding))
        .route(
            "/api/settings/branding",
            axum::routing::put(rmm_extended_api::api_put_branding),
        )
        .route(
            "/api/support-links",
            get(api_list_support_links).post(api_create_support_link),
        )
        .route("/api/support-links/{token}", delete(api_delete_support_link))
        .route("/api/public/support/{token}", get(api_public_support_info))
        .route("/api/downloads", get(api_list_downloads))
        .route("/api/downloads/ticket", post(api_create_download_ticket))
        .route("/api/downloads/sync", post(api_sync_bundled_bins))
        .route("/api/downloads/{filename}", get(api_download_helper))
        .route(
            "/api/downloads/upload/{filename}",
            post(api_upload_binary).layer(DefaultBodyLimit::max(64 * 1024 * 1024)),
        )
        .route("/api/audit-logs", get(api_audit_logs))
        .route("/api/audit/verify", get(platform_api::api_audit_verify))
        .route(
            "/api/tokens",
            get(platform_api::api_list_tokens).post(platform_api::api_create_token),
        )
        .route("/api/tokens/{id}", delete(platform_api::api_revoke_token))
        .route(
            "/api/approvals",
            get(platform_api::api_list_approvals).post(platform_api::api_create_approval),
        )
        .route("/api/approvals/{id}", get(platform_api::api_get_approval))
        .route(
            "/api/approvals/{id}/decide",
            post(platform_api::api_decide_approval),
        )
        .route(
            "/api/settings/oidc",
            get(platform_api::api_get_oidc_config).put(platform_api::api_put_oidc_config),
        )
        .route("/api/auth/passkeys", get(platform_api::api_list_passkeys))
        .route(
            "/api/auth/passkeys/register/begin",
            post(platform_api::api_register_passkey_begin),
        )
        .route(
            "/api/auth/passkeys/register/finish",
            post(platform_api::api_register_passkey_finish),
        )
        .route(
            "/api/auth/passkeys/{credential_id}",
            delete(platform_api::api_delete_passkey),
        )
        .route("/ws/agent", get(ws_agent_upgrade))
        .route("/ws/client", get(ws_client_upgrade))
        .layer(middleware::from_fn_with_state(
            Arc::clone(&state),
            csrf_origin_middleware,
        ))
        .with_state(state);

    let index_file = web_dir.join("index.html");
    let app = api_router
        .fallback_service(ServeDir::new(&web_dir).fallback(ServeFile::new(index_file)))
        .layer(CompressionLayer::new())
        .layer(middleware::from_fn(security_headers_middleware));

    let listener = tokio::net::TcpListener::bind(&bind_addr).await?;
    info!(
        bind = %bind_addr,
        "Kestrel blind E2EE relay server ready (Pangolin / VPN / LAN 0-port mode)"
    );
    axum::serve(
        listener,
        app.into_make_service_with_connect_info::<SocketAddr>(),
    )
    .await?;

    Ok(())
}

fn render_macos_full_install_script(
    base_url: &str,
    ws_url: &str,
    enroll_tok: &str,
) -> String {
    let console_step = format!(
        concat!(
            "#!/usr/bin/env bash\n",
            "set -euo pipefail\n",
            "echo \"=== Installing Kestrel Full (Console + 24/7 Host Agent) ===\"\n",
            "CONSOLE_APP=\"/Applications/Kestrel Console.app\"\n",
            "TMP_DMG=\"$(mktemp /tmp/kestrel-console.XXXXXX.dmg)\"\n",
            "TMP_MNT=\"$(mktemp -d /tmp/kestrel-mnt.XXXXXX)\"\n",
            "cleanup_dmg() {{\n",
            "  hdiutil detach \"$TMP_MNT\" -quiet 2>/dev/null || true\n",
            "  rm -rf \"$TMP_DMG\" \"$TMP_MNT\"\n",
            "}}\n",
            "trap cleanup_dmg EXIT\n",
            "echo \"[1/2] Downloading Kestrel Console.app for macOS...\"\n",
            "if curl -fSL '{}/api/downloads/Kestrel-Console-macOS.dmg' -o \"$TMP_DMG\" && hdiutil attach -nobrowse -quiet -mountpoint \"$TMP_MNT\" \"$TMP_DMG\"; then\n",
            "  if [ -d \"$TMP_MNT/Kestrel Console.app\" ]; then\n",
            "    pkill -x kestrel-desktop 2>/dev/null || true\n",
            "    sudo rm -rf \"$CONSOLE_APP\"\n",
            "    sudo ditto \"$TMP_MNT/Kestrel Console.app\" \"$CONSOLE_APP\"\n",
            "    sudo chown -R \"$(id -un)\":staff \"$CONSOLE_APP\"\n",
            "    xattr -dr com.apple.quarantine \"$CONSOLE_APP\" 2>/dev/null || true\n",
            "    CFG_DIR=\"$HOME/Library/Application Support/io.kestrel.kestrel-desktop\"\n",
            "    mkdir -p \"$CFG_DIR\"\n",
            "    printf '{{\\n  \"server_url\": \"%s\"\\n}}\\n' '{}' > \"$CFG_DIR/desktop.json\"\n",
            "    echo \"Installed /Applications/Kestrel Console.app (pre-configured for {})!\"\n",
            "  else\n",
            "    echo \"WARNING: Kestrel Console.app not found inside DMG; continuing with Host Agent install.\"\n",
            "  fi\n",
            "  hdiutil detach \"$TMP_MNT\" -quiet 2>/dev/null || true\n",
            "else\n",
            "  echo \"WARNING: Could not download or mount Kestrel-Console-macOS.dmg; continuing with Host Agent install.\"\n",
            "fi\n",
            "rm -rf \"$TMP_DMG\" \"$TMP_MNT\"\n",
            "trap - EXIT\n",
            "echo \"\"\n",
            "echo \"[2/2] Installing Kestrel Host Agent boot service...\"\n"
        ),
        base_url, base_url, base_url
    );
    let agent_script = render_macos_install_script(base_url, "kestrel-agent-macos", ws_url, enroll_tok);
    let agent_body = agent_script
        .strip_prefix("#!/usr/bin/env bash\nset -euo pipefail\n")
        .unwrap_or(&agent_script);
    format!("{}{}", console_step, agent_body)
}

fn render_macos_install_script(
    base_url: &str,
    bin_name: &str,
    ws_url: &str,
    enroll_tok: &str,
) -> String {
    format!(
        concat!(
            "#!/usr/bin/env bash\n",
            "set -euo pipefail\n",
            "APP_DIR=\"/Applications/Kestrel Host Agent.app\"\n",
            "BIN=\"$APP_DIR/Contents/MacOS/kestrel-agent\"\n",
            "SYS_DATA=\"/Library/Application Support/Kestrel\"\n",
            "SIGN_KC=\"$SYS_DATA/signing.keychain-db\"\n",
            "SIGN_PASS=\"$SYS_DATA/signing.pass\"\n",
            "CERT_CN=\"Kestrel Local Signing\"\n",
            "PLIST=\"/Library/LaunchAgents/io.kestrel.agent.plist\"\n",
            "OLD_USER_PLIST=\"$HOME/Library/LaunchAgents/io.kestrel.agent.plist\"\n",
            "OLD_USER_APP=\"$HOME/Applications/Kestrel Host Agent.app\"\n",
            "CUR_USER=\"$(id -un)\"\n",
            "CUR_UID=\"$(id -u)\"\n",
            "echo \"Stopping any previous Kestrel Host Agent...\"\n",
            "launchctl bootout \"gui/$CUR_UID\" \"$OLD_USER_PLIST\" 2>/dev/null || launchctl unload \"$OLD_USER_PLIST\" 2>/dev/null || true\n",
            "rm -f \"$OLD_USER_PLIST\"\n",
            "launchctl bootout \"gui/$CUR_UID\" \"$PLIST\" 2>/dev/null || sudo launchctl bootout \"gui/$CUR_UID\" \"$PLIST\" 2>/dev/null || launchctl unload \"$PLIST\" 2>/dev/null || true\n",
            "sudo pkill -x kestrel-agent 2>/dev/null || true\n",
            "rm -rf \"$OLD_USER_APP\"\n",
            "# Replace the .app bundle cleanly (keeps $SYS_DATA identity & persistent signing cert intact!)\n",
            "sudo rm -rf \"$APP_DIR\"\n",
            "sudo mkdir -p \"$APP_DIR/Contents/MacOS\" \"$APP_DIR/Contents/Resources\" \"$SYS_DATA\" /Library/LaunchAgents\n",
            "mkdir -p \"$HOME/.local/bin\"\n",
            "echo \"Downloading Kestrel Host Agent for macOS...\"\n",
            "TMP_BIN=\"$(mktemp)\"\n",
            "curl -fSL '{}/api/downloads/{}' -o \"$TMP_BIN\"\n",
            "if ! file \"$TMP_BIN\" | grep -q 'Mach-O'; then\n",
            "  rm -f \"$TMP_BIN\"\n",
            "  echo \"ERROR: Downloaded file is not a valid macOS Mach-O binary (check Pangolin bypass for /api/downloads/*).\"\n",
            "  exit 1\n",
            "fi\n",
            "sudo mv \"$TMP_BIN\" \"$BIN\"\n",
            "sudo chmod 755 \"$BIN\"\n",
            "sudo tee \"$APP_DIR/Contents/Info.plist\" >/dev/null <<'EOF'\n",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
            "<plist version=\"1.0\"><dict>\n",
            "  <key>CFBundleName</key><string>Kestrel Host Agent</string>\n",
            "  <key>CFBundleDisplayName</key><string>Kestrel Host Agent</string>\n",
            "  <key>CFBundleIdentifier</key><string>io.kestrel.agent</string>\n",
            "  <key>CFBundleVersion</key><string>0.5.4</string>\n",
            "  <key>CFBundleShortVersionString</key><string>0.5.4</string>\n",
            "  <key>CFBundleExecutable</key><string>kestrel-agent</string>\n",
            "  <key>CFBundlePackageType</key><string>APPL</string>\n",
            "  <key>LSUIElement</key><true/>\n",
            "  <key>NSScreenCaptureUsageDescription</key><string>Kestrel Host Agent needs Screen Recording permission to stream your Mac screen over E2EE remote access.</string>\n",
            "  <key>NSMicrophoneUsageDescription</key><string>Kestrel Host Agent optionally uses audio capture when remote host audio streaming is enabled.</string>\n",
            "  <key>NSLocalNetworkUsageDescription</key><string>Kestrel Host Agent connects to your Kestrel server over local network and supports Wake-on-LAN.</string>\n",
            "</dict></plist>\n",
            "EOF\n",
            "for OLD_ID in \"$HOME/Library/Application Support/io.kestrel.kestrel-agent/identity.json\" \"$HOME/Library/Application Support/io.kestrel.kestrel-agent/agent-identity.json\"; do\n",
            "  if [ -f \"$OLD_ID\" ] && [ ! -f \"$SYS_DATA/agent-identity.json\" ]; then\n",
            "    sudo install -o root -g wheel -m 600 \"$OLD_ID\" \"$SYS_DATA/agent-identity.json\"\n",
            "  fi\n",
            "done\n",
            "# Lock .app strictly to root:wheel so the LoginWindow (root) LaunchAgent can never run a user-replaceable binary\n",
            "sudo chown -R root:wheel \"$APP_DIR\"\n",
            "sudo chmod -R go-w \"$APP_DIR\"\n",
            "sudo xattr -dr com.apple.quarantine \"$APP_DIR\" 2>/dev/null || true\n",
            "# System data dir is root-owned and not writable by any non-root user\n",
            "sudo chown root:wheel \"$SYS_DATA\"\n",
            "sudo chmod 755 \"$SYS_DATA\"\n",
            "# Write server URL and fleet enroll token into root-owned 0600 agent-config.json (never in world-readable plist ProgramArguments!)\n",
            "sudo sh -c 'umask 077; printf '\\''{{\"server\":\"%s\",\"token\":\"%s\",\"name\":\"\"}}\\n'\\'' \"$1\" \"$2\" > \"$3/agent-config.json\" && chown root:wheel \"$3/agent-config.json\" && chmod 600 \"$3/agent-config.json\"' _ '{}' '{}' \"$SYS_DATA\"\n",
            "# Pre-create the host identity as root so LoginWindow (root) and the user session share ONE device\n",
            "sudo \"$BIN\" --init-identity --identity \"$SYS_DATA/agent-identity.json\"\n",
            "# Ensure $SYS_DATA stays 0755 (traversable by Aqua user LaunchAgent) while secret files stay 0600 + user ACL\n",
            "sudo chown root:wheel \"$SYS_DATA\" \"$SYS_DATA/agent-identity.json\" \"$SYS_DATA/agent-config.json\"\n",
            "sudo chmod 755 \"$SYS_DATA\"\n",
            "sudo chmod 600 \"$SYS_DATA/agent-identity.json\" \"$SYS_DATA/agent-config.json\"\n",
            "# Record pre-signing SHA-256 so the self-updater knows this exact build is installed even after local codesign mutates the Mach-O binary\n",
            "sudo sh -c 'shasum -a 256 \"$1\" | awk '\\''{{print $1}}'\\'' > \"$2/agent-applied.sha256\" && chown root:wheel \"$2/agent-applied.sha256\" && chmod 644 \"$2/agent-applied.sha256\"' _ \"$BIN\" \"$SYS_DATA\"\n",
            "# Grant ONLY the installing user read access (macOS ACL) so the logged-in Aqua agent can load identity & config\n",
            "sudo chmod -N \"$SYS_DATA/agent-identity.json\" \"$SYS_DATA/agent-config.json\" 2>/dev/null || true\n",
            "sudo chmod +a \"user:$CUR_USER allow read,readattr,readextattr,readsecurity\" \"$SYS_DATA/agent-identity.json\" \"$SYS_DATA/agent-config.json\"\n",
            "# Provision a persistent root-only local code-signing identity so macOS TCC permissions survive future updates without exposing the private key to non-root processes\n",
            "CERT_CREATED=0\n",
            "HAS_SIGN_CERT=0\n",
            "if sudo test -f \"$SIGN_KC\" && sudo test -f \"$SIGN_PASS\"; then\n",
            "  sudo sh -c 'security unlock-keychain -p \"$(cat \"$1\")\" \"$2\"' _ \"$SIGN_PASS\" \"$SIGN_KC\" 2>/dev/null || true\n",
            "  if sudo security find-identity -v -p codesigning \"$SIGN_KC\" 2>/dev/null | grep -q \"$CERT_CN\"; then\n",
            "    HAS_SIGN_CERT=1\n",
            "  fi\n",
            "fi\n",
            "if [ \"$HAS_SIGN_CERT\" -eq 0 ]; then\n",
            "  echo \"Creating persistent root-only signing identity ('$CERT_CN') so macOS permissions never reset on update...\"\n",
            "  TMP_SIGN=\"$(sudo mktemp -d)\"\n",
            "  sudo chmod 700 \"$TMP_SIGN\"\n",
            "  KC_PASS=\"$(openssl rand -hex 24)\"\n",
            "  sudo tee \"$TMP_SIGN/cert.cnf\" >/dev/null <<'EOF'\n",
            "[req]\n",
            "distinguished_name = dn\n",
            "x509_extensions = v3_ext\n",
            "prompt = no\n",
            "[dn]\n",
            "CN = Kestrel Local Signing\n",
            "O = Kestrel Remote\n",
            "[v3_ext]\n",
            "basicConstraints = critical,CA:FALSE\n",
            "keyUsage = critical,digitalSignature\n",
            "extendedKeyUsage = critical,codeSigning\n",
            "EOF\n",
            "  # Keychain passphrase reaches the root shell via stdin only (never sudo argv or environment)\n",
            "  if printf '%s' \"$KC_PASS\" | sudo sh -c 'set -e; KC_PASS=\"$(cat)\"; export KC_PASS; umask 077; T=\"$1\"; K=\"$2\"; P=\"$3\"; openssl req -x509 -newkey rsa:2048 -nodes -days 7300 -keyout \"$T/k.key\" -out \"$T/k.crt\" -config \"$T/cert.cnf\" 2>/dev/null; openssl pkcs12 -export -legacy -in \"$T/k.crt\" -inkey \"$T/k.key\" -out \"$T/k.p12\" -passout env:KC_PASS 2>/dev/null || openssl pkcs12 -export -in \"$T/k.crt\" -inkey \"$T/k.key\" -out \"$T/k.p12\" -passout env:KC_PASS; rm -f \"$K\" \"$P\"; security delete-certificate -c \"Kestrel Local Signing\" /Library/Keychains/System.keychain 2>/dev/null || true; security create-keychain -p \"$KC_PASS\" \"$K\"; security set-keychain-settings \"$K\"; security unlock-keychain -p \"$KC_PASS\" \"$K\"; security import \"$T/k.p12\" -k \"$K\" -f pkcs12 -P \"$KC_PASS\" -T /usr/bin/codesign >/dev/null; security add-trusted-cert -d -r trustRoot -p codeSign -k /Library/Keychains/System.keychain \"$T/k.crt\"; security set-key-partition-list -S apple-tool:,apple: -s -k \"$KC_PASS\" \"$K\" >/dev/null 2>&1 || true; printf \"%s\" \"$KC_PASS\" > \"$P\"; chown root:wheel \"$K\" \"$P\"; chmod 600 \"$K\" \"$P\"' _ \"$TMP_SIGN\" \"$SIGN_KC\" \"$SIGN_PASS\"; then\n",
            "    HAS_SIGN_CERT=1\n",
            "    CERT_CREATED=1\n",
            "  fi\n",
            "  KC_PASS=\"\"\n",
            "  sudo rm -rf \"$TMP_SIGN\"\n",
            "fi\n",
            "SIGNED_OK=0\n",
            "if [ \"$HAS_SIGN_CERT\" -eq 1 ]; then\n",
            "  sudo sh -c 'security unlock-keychain -p \"$(cat \"$1\")\" \"$2\"' _ \"$SIGN_PASS\" \"$SIGN_KC\" 2>/dev/null || true\n",
            "  if sudo codesign --force --deep --keychain \"$SIGN_KC\" --identifier io.kestrel.agent --sign \"$CERT_CN\" \"$APP_DIR\" 2>/dev/null; then\n",
            "    SIGNED_OK=1\n",
            "  fi\n",
            "fi\n",
            "if [ \"$SIGNED_OK\" -eq 0 ]; then\n",
            "  sudo codesign --force --deep --identifier io.kestrel.agent --sign - \"$APP_DIR\" 2>/dev/null || true\n",
            "  CERT_CREATED=1\n",
            "fi\n",
            "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f \"$APP_DIR\" 2>/dev/null || true\n",
            "if [ \"$CERT_CREATED\" -eq 1 ]; then\n",
            "  # Clear any stale ad-hoc TCC entries once when migrating to the persistent signing certificate\n",
            "  sudo tccutil reset Accessibility io.kestrel.agent 2>/dev/null || tccutil reset Accessibility io.kestrel.agent 2>/dev/null || true\n",
            "  sudo tccutil reset ScreenCapture io.kestrel.agent 2>/dev/null || tccutil reset ScreenCapture io.kestrel.agent 2>/dev/null || true\n",
            "fi\n",
            "ln -sf \"$BIN\" \"$HOME/.local/bin/kestrel-agent\"\n",
            "sudo tee \"$PLIST\" >/dev/null <<'EOF'\n",
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n",
            "<!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n",
            "<plist version=\"1.0\"><dict>\n",
            "  <key>Label</key><string>io.kestrel.agent</string>\n",
            "  <key>AssociatedBundleIdentifiers</key>\n",
            "  <array>\n",
            "    <string>io.kestrel.agent</string>\n",
            "  </array>\n",
            "  <key>LimitLoadToSessionType</key>\n",
            "  <array>\n",
            "    <string>LoginWindow</string>\n",
            "    <string>Aqua</string>\n",
            "  </array>\n",
            "  <key>ProgramArguments</key>\n",
            "  <array>\n",
            "    <string>__BIN__</string>\n",
            "    <string>--identity</string><string>__ID__</string>\n",
            "  </array>\n",
            "  <key>RunAtLoad</key><true/>\n",
            "  <key>KeepAlive</key><true/>\n",
            "</dict></plist>\n",
            "EOF\n",
            "sudo sed -i '' \"s|__BIN__|$BIN|g; s|__ID__|$SYS_DATA/agent-identity.json|g\" \"$PLIST\"\n",
            "sudo chown root:wheel \"$PLIST\"\n",
            "sudo chmod 644 \"$PLIST\"\n",
            "TMP_STAT=\"$(mktemp)\"\n",
            "check_app_perms() {{\n",
            "  : > \"$TMP_STAT\"\n",
            "  open -W -n \"$APP_DIR\" --args --check-permissions --status-file \"$TMP_STAT\" 2>/dev/null || true\n",
            "  grep -q '^STATUS=GRANTED$' \"$TMP_STAT\" 2>/dev/null\n",
            "}}\n",
            "if ! check_app_perms; then\n",
            "  echo \"\"\n",
            "  echo \"=== macOS Permission Setup (one-time — preserved across future updates) ===\"\n",
            "  open -W -n \"$APP_DIR\" --args --request-permissions 2>/dev/null || true\n",
            "  echo \"In System Settings -> Privacy & Security:\"\n",
            "  echo \"  1. If an old 'kestrel-agent' entry exists, select it and click '-' to remove it.\"\n",
            "  echo \"  2. Toggle ON 'Kestrel Host Agent' under BOTH:\"\n",
            "  echo \"       - Screen & System Audio Recording\"\n",
            "  echo \"       - Accessibility  (shown as 'Device Control and Data Access' on macOS Tahoe)\"\n",
            "  echo \"  3. (Optional) Toggle ON 'Kestrel Host Agent' under Full Disk Access for remote file browsing.\"\n",
            "  if [ -r /dev/tty ]; then\n",
            "    echo \"\"\n",
            "    printf \"Press Enter AFTER enabling 'Kestrel Host Agent' in System Settings: \"\n",
            "    read -r </dev/tty || true\n",
            "    if ! check_app_perms; then\n",
            "      open -W -n \"$APP_DIR\" --args --request-permissions 2>/dev/null || true\n",
            "      printf \"One permission still needs toggling in System Settings — enable it, then press Enter to launch: \"\n",
            "      read -r </dev/tty || true\n",
            "    fi\n",
            "  fi\n",
            "fi\n",
            "launchctl bootstrap \"gui/$CUR_UID\" \"$PLIST\" 2>/dev/null || launchctl load \"$PLIST\"\n",
            "launchctl kickstart -k \"gui/$CUR_UID/io.kestrel.agent\" 2>/dev/null || true\n",
            "echo \"\"\n",
            "check_app_perms || true\n",
            "grep -v '^STATUS=' \"$TMP_STAT\" 2>/dev/null || true\n",
            "rm -f \"$TMP_STAT\"\n",
            "echo \"Kestrel Host Agent.app installed as system-wide boot LaunchAgent (LoginWindow + Aqua, persistent signing cert, 0 open ports)!\"\n"
        ),
        base_url, bin_name, ws_url, enroll_tok
    )
}

fn render_linux_full_install_script(
    base_url: &str,
    ws_url: &str,
    enroll_tok: &str,
) -> String {
    let console_step = format!(
        concat!(
            "#!/usr/bin/env bash\n",
            "set -euo pipefail\n",
            "echo \"=== Installing Kestrel Full (Console + 24/7 Host Agent) for Linux ===\"\n",
            "echo \"[1/2] Downloading Kestrel Console for Linux...\"\n",
            "TMP_CONSOLE=\"$(mktemp)\"\n",
            "cleanup_console() {{ rm -f \"$TMP_CONSOLE\"; }}\n",
            "trap cleanup_console EXIT\n",
            "if curl -fSL '{}/api/downloads/kestrel-desktop-linux' -o \"$TMP_CONSOLE\" && \\\n",
            "   od -An -tx1 -N4 \"$TMP_CONSOLE\" | tr -d ' \\n' | grep -qi '^7f454c46'; then\n",
            "  pkill -x kestrel-desktop 2>/dev/null || true\n",
            "  mkdir -p \"$HOME/.local/bin\" \"${{XDG_CONFIG_HOME:-$HOME/.config}}/kestrel-desktop\" \"$HOME/.local/share/applications\"\n",
            "  mv -f \"$TMP_CONSOLE\" \"$HOME/.local/bin/kestrel-desktop\"\n",
            "  chmod 755 \"$HOME/.local/bin/kestrel-desktop\"\n",
            "  printf '{{\\n  \"server_url\": \"%s\"\\n}}\\n' '{}' > \"${{XDG_CONFIG_HOME:-$HOME/.config}}/kestrel-desktop/desktop.json\"\n",
            "  cat > \"$HOME/.local/share/applications/kestrel-console.desktop\" <<EOF\n",
            "[Desktop Entry]\n",
            "Type=Application\n",
            "Name=Kestrel Console\n",
            "Comment=Private Zero-Port E2EE Remote Desktop Console\n",
            "Exec=$HOME/.local/bin/kestrel-desktop\n",
            "Terminal=false\n",
            "Categories=Network;RemoteAccess;\n",
            "EOF\n",
            "  echo \"Installed Kestrel Console ($HOME/.local/bin/kestrel-desktop + app menu launcher, pre-configured for {})!\"\n",
            "  if command -v ldd >/dev/null 2>&1 && ldd \"$HOME/.local/bin/kestrel-desktop\" 2>/dev/null | grep -q 'libwebkit2gtk-4.1.*not found'; then\n",
            "    echo \"Note: Kestrel Console needs WebKitGTK 4.1. Install it with:\"\n",
            "    echo \"  Arch/Omarchy : sudo pacman -S --needed webkit2gtk-4.1\"\n",
            "    echo \"  Ubuntu/Debian: sudo apt-get install -y libwebkit2gtk-4.1-0\"\n",
            "    echo \"  Fedora       : sudo dnf install -y webkit2gtk4.1\"\n",
            "  fi\n",
            "else\n",
            "  echo \"WARNING: Could not download valid kestrel-desktop-linux binary; continuing with Host Agent install.\"\n",
            "fi\n",
            "rm -f \"$TMP_CONSOLE\"\n",
            "trap - EXIT\n",
            "echo \"\"\n",
            "echo \"[2/2] Installing Kestrel Host Agent boot service...\"\n"
        ),
        base_url, base_url, base_url
    );
    let agent_script = render_linux_install_script(base_url, "kestrel-agent-linux", ws_url, enroll_tok);
    let agent_body = agent_script
        .strip_prefix("#!/usr/bin/env bash\nset -euo pipefail\n")
        .unwrap_or(&agent_script);
    format!("{}{}", console_step, agent_body)
}

fn render_linux_install_script(
    base_url: &str,
    bin_name: &str,
    ws_url: &str,
    enroll_tok: &str,
) -> String {
    format!(
        concat!(
            "#!/usr/bin/env bash\n",
            "set -euo pipefail\n",
            "ENROLL_TOK='{}'\n",
            "EXISTING_ENV=\"\"\n",
            "if [ -n \"${{DISPLAY:-}}\" ] || [ -n \"${{WAYLAND_DISPLAY:-}}\" ]; then\n",
            "  EXISTING_ENV=\"$HOME/.config/kestrel/agent.env\"\n",
            "else\n",
            "  EXISTING_ENV=\"/etc/kestrel/agent.env\"\n",
            "fi\n",
            "if [ \"$ENROLL_TOK\" = \"PASTE_ENROLL_TOKEN\" ]; then\n",
            "  OLD_TOK=\"$(grep -m1 '^KESTREL_TOKEN=' \"$EXISTING_ENV\" 2>/dev/null | cut -d= -f2- || true)\"\n",
            "  if [ -n \"$OLD_TOK\" ] && [ \"$OLD_TOK\" != \"PASTE_ENROLL_TOKEN\" ]; then\n",
            "    ENROLL_TOK=\"$OLD_TOK\"\n",
            "  else\n",
            "    echo \"ERROR: One-time install ticket expired or was already used.\" >&2\n",
            "    echo \"Click 'Copy Command' again in Kestrel -> Installers (valid 90s) and run it once.\" >&2\n",
            "    exit 1\n",
            "  fi\n",
            "fi\n",
            "ARCH=\"$(uname -m)\"\n",
            "BIN_NAME='{}'\n",
            "if [ \"$ARCH\" = \"aarch64\" ] || [ \"$ARCH\" = \"arm64\" ]; then\n",
            "  BIN_NAME='kestrel-agent-linux-arm64'\n",
            "fi\n",
            "TMP_BIN=\"$(mktemp)\"\n",
            "trap 'rm -f \"$TMP_BIN\"' EXIT\n",
            "echo \"Downloading Kestrel Host Agent for Linux ($ARCH -> $BIN_NAME)...\"\n",
            "curl -fSL '{}/api/downloads/'\"$BIN_NAME\" -o \"$TMP_BIN\"\n",
            "chmod 755 \"$TMP_BIN\"\n",
            "if [ -n \"${{DISPLAY:-}}\" ] || [ -n \"${{WAYLAND_DISPLAY:-}}\" ]; then\n",
            "  # Desktop Linux: cleanly replace binary and run as user systemd service (inherits X11/Wayland/PipeWire)\n",
            "  systemctl --user stop kestrel-agent 2>/dev/null || true\n",
            "  sudo -n systemctl disable --now kestrel-agent 2>/dev/null || true\n",
            "  mkdir -p \"$HOME/.local/bin\" \"$HOME/.config/kestrel\" \"$HOME/.config/systemd/user\"\n",
            "  chmod 700 \"$HOME/.config/kestrel\"\n",
            "  rm -f \"$HOME/.local/bin/kestrel-agent\"\n",
            "  mv \"$TMP_BIN\" \"$HOME/.local/bin/kestrel-agent\"\n",
            "  (umask 077; printf 'KESTREL_SERVER=%s\\nKESTREL_TOKEN=%s\\n' '{}' \"$ENROLL_TOK\" > \"$HOME/.config/kestrel/agent.env\")\n",
            "  chmod 600 \"$HOME/.config/kestrel/agent.env\"\n",
            "  cat > \"$HOME/.config/systemd/user/kestrel-agent.service\" <<'EOF'\n",
            "[Unit]\n",
            "Description=Kestrel Zero-Port E2EE Remote Host Agent\n",
            "After=graphical-session.target network-online.target\n",
            "[Service]\n",
            "Type=simple\n",
            "EnvironmentFile=%h/.config/kestrel/agent.env\n",
            "ExecStart=%h/.local/bin/kestrel-agent\n",
            "Restart=always\n",
            "RestartSec=3\n",
            "[Install]\n",
            "WantedBy=default.target\n",
            "EOF\n",
            "  systemctl --user import-environment DISPLAY WAYLAND_DISPLAY XDG_RUNTIME_DIR HYPRLAND_INSTANCE_SIGNATURE 2>/dev/null || true\n",
            "  systemctl --user daemon-reload\n",
            "  systemctl --user enable --now kestrel-agent\n",
            "  systemctl --user restart kestrel-agent\n",
            "  loginctl enable-linger \"$USER\" 2>/dev/null || true\n",
            "  echo \"Kestrel Host Agent cleanly installed & running as user desktop boot service (0 open ports)!\"\n",
            "  if [ -n \"${{WAYLAND_DISPLAY:-}}\" ]; then\n",
            "    echo \"Note (Wayland): Accept the desktop Screen Share portal prompt on first connect.\"\n",
            "  fi\n",
            "else\n",
            "  # Headless Linux server: install owned by root:root (0755) with 0700/0600 secrets and PrivateTmp=yes\n",
            "  sudo systemctl stop kestrel-agent 2>/dev/null || true\n",
            "  sudo rm -f /usr/local/bin/kestrel-agent\n",
            "  sudo install -o root -g root -m 755 \"$TMP_BIN\" /usr/local/bin/kestrel-agent\n",
            "  rm -f \"$TMP_BIN\"\n",
            "  sudo install -d -o root -g root -m 700 /etc/kestrel\n",
            "  sudo install -o root -g root -m 600 /dev/null /etc/kestrel/agent.env\n",
            "  printf 'KESTREL_SERVER=%s\\nKESTREL_TOKEN=%s\\n' '{}' \"$ENROLL_TOK\" | sudo sh -c 'umask 077; cat > /etc/kestrel/agent.env && chown root:root /etc/kestrel/agent.env && chmod 600 /etc/kestrel/agent.env'\n",
            "  sudo tee /etc/systemd/system/kestrel-agent.service >/dev/null <<'EOF'\n",
            "[Unit]\n",
            "Description=Kestrel Zero-Port E2EE Remote Host Agent\n",
            "After=network-online.target\n",
            "[Service]\n",
            "Type=simple\n",
            "PrivateTmp=yes\n",
            "EnvironmentFile=/etc/kestrel/agent.env\n",
            "ExecStart=/usr/local/bin/kestrel-agent\n",
            "Restart=always\n",
            "RestartSec=3\n",
            "[Install]\n",
            "WantedBy=multi-user.target\n",
            "EOF\n",
            "  sudo systemctl daemon-reload\n",
            "  sudo systemctl enable --now kestrel-agent\n",
            "  sudo systemctl restart kestrel-agent\n",
            "  echo \"Kestrel Host Agent cleanly installed & running as headless systemd boot service (0 open ports)!\"\n",
            "fi\n"
        ),
        enroll_tok, bin_name, base_url, ws_url, ws_url
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_bins_auto_install_auto_update_and_preserve_custom() {
        let base = std::env::temp_dir().join(format!(
            "kestrel_sync_test_{}_{}",
            std::process::id(),
            rand::random::<u32>()
        ));
        let bundled = base.join("bundled");
        let bins = base.join("bins");
        std::fs::create_dir_all(&bundled).unwrap();
        std::fs::create_dir_all(&bins).unwrap();
        let db = Database::open(&base.join("test.db")).unwrap();

        // 1. Fresh install: empty /bins auto-populates from bundled image
        let v1 = vec![0x4Du8; 2048];
        std::fs::write(bundled.join("Kestrel-Console-Setup.exe"), &v1).unwrap();
        let r1 = sync_bundled_bins(&bundled, &bins, &db, false);
        assert_eq!(r1.installed, 1);
        assert_eq!(r1.updated, 0);
        assert_eq!(std::fs::read(bins.join("Kestrel-Console-Setup.exe")).unwrap(), v1);

        // 2. Server image update: newer bundled bytes auto-update /bins
        let v2 = vec![0x5Au8; 2048];
        std::fs::write(bundled.join("Kestrel-Console-Setup.exe"), &v2).unwrap();
        let r2 = sync_bundled_bins(&bundled, &bins, &db, false);
        assert_eq!(r2.updated, 1);
        assert_eq!(std::fs::read(bins.join("Kestrel-Console-Setup.exe")).unwrap(), v2);

        // 3. User custom-uploads their own signed binary -> preserved on normal restart
        let custom = vec![0x99u8; 2048];
        atomic_write_bin(&bins, "Kestrel-Console-Setup.exe", &custom).unwrap();
        write_bin_meta(
            &db,
            "Kestrel-Console-Setup.exe",
            "custom",
            &hex::encode(Sha256::digest(&custom)),
        );
        let v3 = vec![0x77u8; 2048];
        std::fs::write(bundled.join("Kestrel-Console-Setup.exe"), &v3).unwrap();
        let r3 = sync_bundled_bins(&bundled, &bins, &db, false);
        assert_eq!(r3.preserved_custom, 1);
        assert_eq!(std::fs::read(bins.join("Kestrel-Console-Setup.exe")).unwrap(), custom);

        // 4. Explicit force sync restores bundled binary
        let r4 = sync_bundled_bins(&bundled, &bins, &db, true);
        assert_eq!(r4.updated, 1);
        assert_eq!(std::fs::read(bins.join("Kestrel-Console-Setup.exe")).unwrap(), v3);

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn mac_validation_totp_atomic_step_and_script_sanitization() {
        assert_eq!(
            parse_mac_bytes("AA:BB:CC:DD:EE:FF"),
            Some([0xAA, 0xBB, 0xCC, 0xDD, 0xEE, 0xFF])
        );
        assert_eq!(
            parse_mac_bytes("00-11-22-33-44-55"),
            Some([0x00, 0x11, 0x22, 0x33, 0x44, 0x55])
        );
        assert!(parse_mac_bytes("invalid-mac").is_none());
        assert!(parse_mac_bytes("AA:BB:CC").is_none());
        assert!(parse_mac_bytes("AAA:BB:CC:DD:EE:FF").is_none());

        assert_eq!(
            sanitize_script_token("ksl_abc'$(whoami)|123"),
            "ksl_abcwhoami123"
        );

        let db_path = std::env::temp_dir().join(format!(
            "kestrel_totp_step_test_{}_{}.db",
            std::process::id(),
            rand::random::<u32>()
        ));
        let db = Database::open(&db_path).unwrap();
        assert!(db.try_advance_totp_step("admin", 100).unwrap());
        assert!(!db.try_advance_totp_step("admin", 100).unwrap());
        assert!(!db.try_advance_totp_step("admin", 99).unwrap());
        assert!(db.try_advance_totp_step("admin", 101).unwrap());
        let _ = std::fs::remove_file(&db_path);
    }

    #[test]
    fn macos_install_script_renders_valid_bash_with_persistent_signing_and_bundle_id() {
        let script = render_macos_install_script(
            "https://remote.example.com",
            "kestrel-agent-macos",
            "wss://remote.example.com/ws/agent",
            "ksl_testtoken123",
        );
        assert!(script.contains("Kestrel Local Signing"));
        assert!(script.contains("AssociatedBundleIdentifiers"));
        assert!(script.contains("signing.keychain-db"));
        assert!(script.contains("open -W -n \"$APP_DIR\" --args --check-permissions"));
        assert!(script.contains("sudo chown -R root:wheel \"$APP_DIR\""));
        assert!(script.contains("sudo chown root:wheel \"$SYS_DATA\""));
        assert!(script.contains("--init-identity --identity \"$SYS_DATA/agent-identity.json\""));
        assert!(script.contains("chmod +a \"user:$CUR_USER allow read"));
        assert!(script.contains("printf '%s' \"$KC_PASS\" | sudo sh -c"));
        assert!(!script.contains("sudo KC_PASS="));
        assert!(!script.contains("chmod 775"));
        assert!(!script.contains("chmod 660"));
        assert!(!script.contains(" -A "));
        assert!(!script.contains("<string>--token</string>"));
        assert!(!script.contains("{{"));
        assert!(!script.contains("}}"));
        let full_mac_script = render_macos_full_install_script(
            "https://remote.example.com",
            "wss://remote.example.com/ws/agent",
            "ksl_testtoken123",
        );
        assert!(full_mac_script.contains("Kestrel-Console-macOS.dmg"));
        assert!(full_mac_script.contains("io.kestrel.kestrel-desktop"));
        assert!(full_mac_script.contains("Kestrel Local Signing"));
        assert!(!full_mac_script.contains("{{"));
        assert!(!full_mac_script.contains("}}"));
        let linux_script = render_linux_install_script(
            "https://remote.example.com",
            "kestrel-agent-linux",
            "wss://remote.example.com/ws/agent",
            "ksl_testtoken123",
        );
        assert!(linux_script.contains("TMP_BIN="));
        assert!(linux_script.contains("sudo install -o root -g root -m 755"));
        assert!(linux_script.contains("sudo install -d -o root -g root -m 700 /etc/kestrel"));
        assert!(linux_script.contains("PrivateTmp=yes"));
        assert!(!linux_script.contains("{{"));
        let full_linux_script = render_linux_full_install_script(
            "https://remote.example.com",
            "wss://remote.example.com/ws/agent",
            "ksl_testtoken123",
        );
        assert!(full_linux_script.contains("kestrel-desktop-linux"));
        assert!(full_linux_script.contains("kestrel-console.desktop"));
        assert!(full_linux_script.contains("TMP_BIN="));
        assert!(!full_linux_script.contains("{{"));
        assert!(!full_linux_script.contains("}}"));
        #[cfg(unix)]
        {
            for (tag, body) in [
                ("mac", &script),
                ("mac_full", &full_mac_script),
                ("linux", &linux_script),
                ("linux_full", &full_linux_script),
            ] {
                let tmp = std::env::temp_dir().join(format!(
                    "kestrel_{}_sh_{}.sh",
                    tag,
                    std::process::id()
                ));
                std::fs::write(&tmp, body).unwrap();
                let status = std::process::Command::new("bash")
                    .args(["-n"])
                    .arg(&tmp)
                    .status()
                    .expect("bash -n should execute on unix");
                let _ = std::fs::remove_file(&tmp);
                assert!(status.success(), "{} install script must pass bash -n syntax check", tag);
            }
        }
    }
}
