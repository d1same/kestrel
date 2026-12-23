//! Enterprise & AI-ops platform APIs:
//! - Tamper-evident SHA-256 audit chain verification (`/api/audit/verify`)
//! - Scoped, revocable API tokens (`/api/tokens`) for CI, Terraform, and `kestrel-mcp`
//! - Human-in-the-loop Approval Queue (`/api/approvals`) for MCP / automated fleet mutations
//! - Enterprise OIDC / Passkey readiness config (`/api/settings/oidc`)

use crate::auth::AuthManager;
use crate::db::{ApiTokenRecord, ApprovalRequestRecord};
use crate::state::AppState;
use crate::{extract_client_ip, resolve_auth_req};
use axum::{
    extract::{ConnectInfo, Path, State},
    http::{HeaderMap, StatusCode},
    response::IntoResponse,
    Json,
};
use chrono::{Duration, Utc};
use kestrel_proto::{RmmOp, UserRole};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::Arc;

#[derive(Deserialize)]
pub struct CreateApiTokenReq {
    pub name: String,
    #[serde(default)]
    pub role: UserRole,
    #[serde(default)]
    pub allowed_groups: Vec<String>,
    #[serde(default)]
    pub scopes: Vec<String>,
    #[serde(default)]
    pub expires_in_days: Option<i64>,
}

#[derive(Serialize)]
pub struct CreateApiTokenResp {
    pub token: String,
    pub record: ApiTokenRecord,
}

#[derive(Deserialize)]
pub struct CreateApprovalReq {
    pub action: String,
    pub device_id: String,
    #[serde(default)]
    pub payload_json: String,
    #[serde(default)]
    pub reason: String,
}

#[derive(Deserialize)]
pub struct DecideApprovalReq {
    pub approve: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct OidcConfig {
    pub enabled: bool,
    pub issuer_url: String,
    pub client_id: String,
    #[serde(default)]
    pub auto_provision_role: String,
    #[serde(default)]
    pub passkeys_enabled: bool,
}

pub async fn api_audit_verify(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    if auth.role != UserRole::Admin {
        return (StatusCode::FORBIDDEN, Json(serde_json::json!({ "error": "admin role required" })))
            .into_response();
    }
    match state.db.verify_audit_chain() {
        Ok(report) => (StatusCode::OK, Json(report)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub async fn api_list_tokens(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    if auth.role != UserRole::Admin {
        return (StatusCode::FORBIDDEN, Json(serde_json::json!({ "error": "admin role required" })))
            .into_response();
    }
    match state.db.list_api_tokens() {
        Ok(list) => (StatusCode::OK, Json(list)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub async fn api_create_token(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<CreateApiTokenReq>,
) -> impl IntoResponse {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    if auth.role != UserRole::Admin {
        return (StatusCode::FORBIDDEN, Json(serde_json::json!({ "error": "admin role required" })))
            .into_response();
    }
    let clean_name = body.name.trim();
    if clean_name.is_empty() || clean_name.len() > 80 {
        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": "invalid token name" })))
            .into_response();
    }
    let raw_token = format!("ksl_tok_{}", AuthManager::random_token(28));
    let token_hash = AuthManager::hash_token(&raw_token);
    let id = format!("tok_{}", AuthManager::random_token(8));
    let expires_at = body
        .expires_in_days
        .filter(|&d| d > 0 && d <= 3650)
        .map(|d| (Utc::now() + Duration::days(d)).to_rfc3339());
    let scopes = if body.scopes.is_empty() {
        vec!["read".into(), "mcp".into()]
    } else {
        body.scopes
    };
    match state.db.create_api_token(
        &id,
        clean_name,
        &token_hash,
        body.role,
        &body.allowed_groups,
        &scopes,
        &auth.username,
        expires_at.as_deref(),
    ) {
        Ok(record) => {
            let ip = extract_client_ip(&state, &headers, addr);
            let _ = state.db.append_audit(
                &auth.username,
                "api_token_created",
                None,
                Some(&ip),
                &format!("name={} role={}", clean_name, body.role.as_str()),
            );
            (
                StatusCode::CREATED,
                Json(CreateApiTokenResp {
                    token: raw_token,
                    record,
                }),
            )
                .into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub async fn api_revoke_token(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    if auth.role != UserRole::Admin {
        return (StatusCode::FORBIDDEN, Json(serde_json::json!({ "error": "admin role required" })))
            .into_response();
    }
    match state.db.revoke_api_token(&id) {
        Ok(true) => {
            let ip = extract_client_ip(&state, &headers, addr);
            let _ = state.db.append_audit(
                &auth.username,
                "api_token_revoked",
                None,
                Some(&ip),
                &format!("id={}", id),
            );
            (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response()
        }
        Ok(false) => (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "token not found" })))
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub async fn api_list_approvals(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let Some(_auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    match state.db.list_approval_requests(100) {
        Ok(list) => (StatusCode::OK, Json(list)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub async fn api_get_approval(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> impl IntoResponse {
    let Some(_auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    match state.db.get_approval_request(&id) {
        Ok(Some(rec)) => (StatusCode::OK, Json(rec)).into_response(),
        Ok(None) => (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "not found" })))
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub async fn api_create_approval(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<CreateApprovalReq>,
) -> impl IntoResponse {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    let action = body.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "run_script" | "install_patches" | "reboot") {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "action must be run_script, install_patches, or reboot" })),
        )
            .into_response();
    }
    let dev_name = state
        .agents
        .get(&body.device_id)
        .map(|a| a.name.clone())
        .or_else(|| {
            state
                .db
                .get_device(&body.device_id)
                .ok()
                .flatten()
                .map(|d| d.name)
        })
        .unwrap_or_else(|| body.device_id.clone());

    let rec = ApprovalRequestRecord {
        id: format!("apr_{}", AuthManager::random_token(8)),
        requester: auth.username.clone(),
        action,
        device_id: body.device_id.clone(),
        device_name: dev_name,
        payload_json: if body.payload_json.trim().is_empty() {
            "{}".into()
        } else {
            body.payload_json
        },
        reason: body.reason.chars().take(400).collect(),
        status: "pending".into(),
        created_at: Utc::now().to_rfc3339(),
        decided_by: None,
        decided_at: None,
        result_json: None,
    };
    match state.db.create_approval_request(&rec) {
        Ok(()) => {
            let ip = extract_client_ip(&state, &headers, addr);
            let _ = state.db.append_audit(
                &auth.username,
                "approval_requested",
                Some(&body.device_id),
                Some(&ip),
                &format!("id={} action={}", rec.id, rec.action),
            );
            (StatusCode::CREATED, Json(rec)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub async fn api_decide_approval(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(body): Json<DecideApprovalReq>,
) -> impl IntoResponse {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    if auth.role != UserRole::Admin {
        return (StatusCode::FORBIDDEN, Json(serde_json::json!({ "error": "admin role required to decide approvals" })))
            .into_response();
    }
    let Ok(Some(req)) = state.db.get_approval_request(&id) else {
        return (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "approval not found" })))
            .into_response();
    };
    if req.status != "pending" {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "approval already decided" })),
        )
            .into_response();
    }

    let ip = extract_client_ip(&state, &headers, addr);
    if !body.approve {
        let _ = state
            .db
            .update_approval_decision(&id, "rejected", &auth.username, None);
        let _ = state.db.append_audit(
            &auth.username,
            "approval_rejected",
            Some(&req.device_id),
            Some(&ip),
            &format!("id={} action={}", id, req.action),
        );
        return (StatusCode::OK, Json(serde_json::json!({ "status": "rejected" }))).into_response();
    }

    let payload: serde_json::Value =
        serde_json::from_str(&req.payload_json).unwrap_or_else(|_| serde_json::json!({}));
    let op = match req.action.as_str() {
        "run_script" => RmmOp::RunScript {
            shell: payload
                .get("shell")
                .and_then(|s| s.as_str())
                .unwrap_or("auto")
                .to_string(),
            script: payload
                .get("script")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string(),
            timeout_secs: payload
                .get("timeout_secs")
                .and_then(|n| n.as_u64())
                .unwrap_or(60)
                .clamp(5, 300) as u16,
        },
        "install_patches" => RmmOp::InstallUpdates {
            packages: payload
                .get("packages")
                .and_then(|a| a.as_array())
                .map(|arr| {
                    arr.iter()
                        .filter_map(|v| v.as_str().map(|s| s.to_string()))
                        .collect()
                })
                .unwrap_or_default(),
            include_os: payload
                .get("include_os")
                .and_then(|b| b.as_bool())
                .unwrap_or(false),
        },
        "reboot" => RmmOp::PowerAction {
            action: "reboot".into(),
        },
        _ => {
            return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": "unsupported action" })))
                .into_response();
        }
    };

    match state
        .dispatch_rmm(&req.device_id, op, std::time::Duration::from_secs(180))
        .await
    {
        Ok((_, reply)) => {
            let result = serde_json::json!({
                "ok": reply.ok,
                "payload": serde_json::from_str::<serde_json::Value>(&reply.payload_json)
                    .unwrap_or(serde_json::Value::String(reply.payload_json)),
                "error": reply.error,
            });
            let result_str = result.to_string();
            let _ = state.db.update_approval_decision(
                &id,
                if reply.ok { "executed" } else { "failed" },
                &auth.username,
                Some(&result_str),
            );
            let _ = state.db.append_audit(
                &auth.username,
                "approval_executed",
                Some(&req.device_id),
                Some(&ip),
                &format!("id={} action={} ok={}", id, req.action, reply.ok),
            );
            (StatusCode::OK, Json(serde_json::json!({ "status": "executed", "result": result })))
                .into_response()
        }
        Err((code, msg)) => {
            let err_json = serde_json::json!({ "ok": false, "error": msg }).to_string();
            let _ = state
                .db
                .update_approval_decision(&id, "failed", &auth.username, Some(&err_json));
            (code, Json(serde_json::json!({ "error": msg }))).into_response()
        }
    }
}

pub async fn api_get_oidc_config(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    if auth.role != UserRole::Admin {
        return (StatusCode::FORBIDDEN, Json(serde_json::json!({ "error": "admin role required" })))
            .into_response();
    }
    let cfg: OidcConfig = state
        .db
        .get_setting("oidc_config")
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
        .unwrap_or_default();
    (StatusCode::OK, Json(cfg)).into_response()
}

pub async fn api_put_oidc_config(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<OidcConfig>,
) -> impl IntoResponse {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    if auth.role != UserRole::Admin {
        return (StatusCode::FORBIDDEN, Json(serde_json::json!({ "error": "admin role required" })))
            .into_response();
    }
    if body.enabled && !body.issuer_url.starts_with("https://") {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "OIDC issuer_url must start with https://" })),
        )
            .into_response();
    }
    if let Ok(raw) = serde_json::to_string(&body) {
        let _ = state.db.set_setting("oidc_config", &raw);
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "oidc_config_updated",
        None,
        Some(&ip),
        &format!("enabled={} passkeys={}", body.enabled, body.passkeys_enabled),
    );
    (StatusCode::OK, Json(body)).into_response()
}

#[derive(Deserialize)]
pub struct RegisterPasskeyReq {
    pub credential_id: String,
    pub label: String,
    pub public_key_b64: String,
}

pub async fn api_list_passkeys(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    match state.db.list_passkeys_for_user(&auth.username) {
        Ok(list) => (StatusCode::OK, Json(list)).into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub async fn api_register_passkey_begin(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> impl IntoResponse {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    let challenge = AuthManager::random_token(32);
    let rp_id = headers
        .get("host")
        .and_then(|v| v.to_str().ok())
        .map(|h| h.split(':').next().unwrap_or("localhost").to_string())
        .unwrap_or_else(|| "localhost".into());
    (
        StatusCode::OK,
        Json(serde_json::json!({
            "challenge": challenge,
            "rp_id": rp_id,
            "username": auth.username,
        })),
    )
        .into_response()
}

pub async fn api_register_passkey_finish(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(body): Json<RegisterPasskeyReq>,
) -> impl IntoResponse {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    let cid = body.credential_id.trim();
    let label = body.label.trim();
    if cid.is_empty() || cid.len() > 256 || label.is_empty() || label.len() > 80 {
        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": "invalid passkey fields" })))
            .into_response();
    }
    match state
        .db
        .save_passkey(cid, &auth.username, label, body.public_key_b64.trim())
    {
        Ok(rec) => {
            let ip = extract_client_ip(&state, &headers, addr);
            let _ = state.db.append_audit(
                &auth.username,
                "passkey_registered",
                None,
                Some(&ip),
                &format!("label={}", label),
            );
            (StatusCode::CREATED, Json(rec)).into_response()
        }
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}

pub async fn api_delete_passkey(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(credential_id): Path<String>,
) -> impl IntoResponse {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": "unauthorized" })))
            .into_response();
    };
    match state.db.delete_passkey(&auth.username, &credential_id) {
        Ok(true) => (StatusCode::OK, Json(serde_json::json!({ "ok": true }))).into_response(),
        Ok(false) => (StatusCode::NOT_FOUND, Json(serde_json::json!({ "error": "passkey not found" })))
            .into_response(),
        Err(e) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(serde_json::json!({ "error": e.to_string() })),
        )
            .into_response(),
    }
}
