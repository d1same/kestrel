use crate::auth::AuthManager;
use crate::db::{SavedScriptRecord, StoredPatchCache};
use crate::state::{AppState, OutgoingWs};
use crate::webhooks::{
    load_webhook_config, notify_webhook, save_webhook_config, send_webhook_now,
    validate_webhook_url, WebhookConfig,
};
use crate::rmm_extended_api::{can_access_device, require_admin, require_operator};
use crate::{extract_client_ip, resolve_auth_req};
use axum::{
    extract::{ConnectInfo, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::Utc;
use futures_util::future::join_all;
use kestrel_proto::{AccessMode, PatchInstallResult, PatchScanReport, RmmOp, SignalMessage};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

#[derive(Deserialize)]
pub struct PatchInstallReq {
    #[serde(default)]
    pub packages: Vec<String>,
    #[serde(default)]
    pub include_os: bool,
}

#[derive(Deserialize)]
pub struct ServiceActionReq {
    pub name: String,
    pub action: String,
}

#[derive(Deserialize)]
pub struct SavedScriptReq {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default = "default_shell")]
    pub shell: String,
    #[serde(default = "default_os_target")]
    pub os_target: String,
    pub body: String,
}

fn default_shell() -> String {
    "auto".into()
}

fn default_os_target() -> String {
    "all".into()
}

#[derive(Deserialize)]
pub struct RunScriptReq {
    #[serde(default)]
    pub script_id: Option<String>,
    #[serde(default)]
    pub shell: Option<String>,
    #[serde(default)]
    pub script: Option<String>,
    #[serde(default = "default_timeout_secs")]
    pub timeout_secs: u16,
}

fn default_timeout_secs() -> u16 {
    60
}

#[derive(Deserialize)]
pub struct BulkActionReq {
    pub device_ids: Vec<String>,
    pub action: String,
    #[serde(default)]
    pub script_id: Option<String>,
}

#[derive(Serialize)]
pub struct BulkDeviceOutcome {
    pub device_id: String,
    pub device_name: String,
    pub ok: bool,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
}

fn is_agent_outdated(agent_build: Option<&str>, server_version: &str) -> bool {
    let Some(build) = agent_build.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let clean = build.trim_start_matches('v');
    !clean.starts_with(server_version)
}

// ---------------------------------------------------------------------------
// 1-Click Agent Update & Fleet Update All
// ---------------------------------------------------------------------------

pub async fn api_update_device_agent(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if !can_access_device(&state, &auth, &device_id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(agent) = state.agents.get(&device_id) else {
        return (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({ "error": "Device is offline" })),
        )
            .into_response();
    };
    if agent.access_mode != AccessMode::Permanent {
        return (
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "Only Permanent Host Agents can self-update" })),
        )
            .into_response();
    }
    let device_name = agent.name.clone();
    let sent = agent
        .tx
        .try_send(OutgoingWs::signal(SignalMessage::HostAction {
            action: "update_now".into(),
        }))
        .is_ok();
    drop(agent);
    if !sent {
        return (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": "Failed to deliver update command to agent" })),
        )
            .into_response();
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "agent_update_triggered",
        Some(&device_id),
        Some(&ip),
        &format!("Triggered remote agent self-update on {}", device_name),
    );
    Json(serde_json::json!({
        "ok": true,
        "message": format!("Update check triggered on {} — agent will restart cleanly if newer", device_name),
    }))
    .into_response()
}

#[derive(Deserialize, Default)]
pub struct UpdateAllQuery {
    #[serde(default)]
    pub force: bool,
}

pub async fn api_update_all_agents(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<UpdateAllQuery>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_admin(&auth) {
        return resp;
    }
    let server_ver = env!("CARGO_PKG_VERSION");
    let meta_map = state.load_all_device_meta();
    let mut triggered = Vec::new();
    let mut skipped_up_to_date = 0usize;

    for entry in state.agents.iter() {
        let a = entry.value();
        if a.access_mode != AccessMode::Permanent {
            continue;
        }
        if meta_map
            .get(&a.device_id)
            .map(|m| m.rollout_channel.eq_ignore_ascii_case("pinned"))
            .unwrap_or(false)
        {
            skipped_up_to_date += 1;
            continue;
        }
        let build = a.telemetry.as_ref().and_then(|t| t.agent_build.as_deref());
        if !query.force && !is_agent_outdated(build, server_ver) {
            skipped_up_to_date += 1;
            continue;
        }
        if a.tx
            .try_send(OutgoingWs::signal(SignalMessage::HostAction {
                action: "update_now".into(),
            }))
            .is_ok()
        {
            triggered.push(a.name.clone());
        }
    }

    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "fleet_update_all",
        None,
        Some(&ip),
        &format!(
            "Triggered update on {} outdated agent(s) ({} already on v{})",
            triggered.len(),
            skipped_up_to_date,
            server_ver
        ),
    );

    Json(serde_json::json!({
        "ok": true,
        "triggered": triggered.len(),
        "skipped_up_to_date": skipped_up_to_date,
        "devices": triggered,
    }))
    .into_response()
}

// ---------------------------------------------------------------------------
// Patch Management (Scan, Cache & Install)
// ---------------------------------------------------------------------------

pub async fn api_list_patch_caches(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let rows = state.db.list_patch_caches().unwrap_or_default();
    let out: Vec<serde_json::Value> = rows
        .into_iter()
        .filter(|r| can_access_device(&state, &auth, &r.device_id))
        .map(|r| {
            let report: Option<PatchScanReport> = serde_json::from_str(&r.report_json).ok();
            serde_json::json!({
                "device_id": r.device_id,
                "checked_at": r.checked_at,
                "pending_count": r.pending_count,
                "security_count": r.security_count,
                "reboot_required": r.reboot_required,
                "report": report,
            })
        })
        .collect();
    Json(out).into_response()
}

async fn scan_device_patches_inner(
    state: &AppState,
    device_id: &str,
) -> Result<(String, PatchScanReport), (StatusCode, String)> {
    let (device_name, reply) = state
        .dispatch_rmm(device_id, RmmOp::ScanUpdates, Duration::from_secs(75))
        .await?;
    if !reply.ok {
        return Err((
            StatusCode::BAD_GATEWAY,
            reply.error.unwrap_or_else(|| "Patch scan failed".into()),
        ));
    }
    let report: PatchScanReport = serde_json::from_str(&reply.payload_json).map_err(|e| {
        (
            StatusCode::BAD_GATEWAY,
            format!("Invalid patch scan payload: {}", e),
        )
    })?;
    let sec_count = report.updates.iter().filter(|u| u.is_security).count() as i64;
    let _ = state.db.upsert_patch_cache(&StoredPatchCache {
        device_id: device_id.to_string(),
        checked_at: report.checked_at.clone(),
        pending_count: report.updates.len() as i64,
        security_count: sec_count,
        reboot_required: report.reboot_required,
        report_json: reply.payload_json,
    });
    Ok((device_name, report))
}

pub async fn api_scan_device_patches(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !can_access_device(&state, &auth, &device_id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match scan_device_patches_inner(&state, &device_id).await {
        Ok((device_name, report)) => {
            let ip = extract_client_ip(&state, &headers, addr);
            let _ = state.db.append_audit(
                &auth.username,
                "patch_scan",
                Some(&device_id),
                Some(&ip),
                &format!(
                    "Scanned {}: {} pending updates ({})",
                    device_name,
                    report.updates.len(),
                    report.package_manager
                ),
            );
            Json(report).into_response()
        }
        Err((code, msg)) => (code, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

pub async fn api_install_device_patches(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
    Json(req): Json<PatchInstallReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if !can_access_device(&state, &auth, &device_id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let pkg_count = req.packages.len();
    match state
        .dispatch_rmm(
            &device_id,
            RmmOp::InstallUpdates {
                packages: req.packages,
                include_os: req.include_os,
            },
            Duration::from_secs(300),
        )
        .await
    {
        Ok((device_name, reply)) => {
            let result: PatchInstallResult = serde_json::from_str(&reply.payload_json)
                .unwrap_or_else(|_| PatchInstallResult {
                    ok: reply.ok,
                    installed_count: 0,
                    reboot_required: false,
                    summary: reply.error.unwrap_or_else(|| "Patch task finished".into()),
                    output: String::new(),
                });
            let ip = extract_client_ip(&state, &headers, addr);
            let _ = state.db.append_audit(
                &auth.username,
                "patch_install",
                Some(&device_id),
                Some(&ip),
                &format!(
                    "Patched {} (requested={}, ok={}, reboot_required={}): {}",
                    device_name, pkg_count, result.ok, result.reboot_required, result.summary
                ),
            );
            notify_webhook(
                Arc::clone(&state.db),
                "patch_completed",
                format!("Patching Complete: {}", device_name),
                format!("{} — {} (by {})", device_name, result.summary, auth.username),
            );
            // Refresh cached patch list in background after installing
            let st_bg = Arc::clone(&state);
            let dev_bg = device_id.clone();
            tokio::spawn(async move {
                let _ = scan_device_patches_inner(&st_bg, &dev_bg).await;
            });
            Json(result).into_response()
        }
        Err((code, msg)) => (code, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

// ---------------------------------------------------------------------------
// Remote Services Manager
// ---------------------------------------------------------------------------

pub async fn api_list_device_services(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !can_access_device(&state, &auth, &device_id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match state
        .dispatch_rmm(&device_id, RmmOp::ListServices, Duration::from_secs(30))
        .await
    {
        Ok((_, reply)) => {
            if !reply.ok {
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(serde_json::json!({ "error": reply.error.unwrap_or_else(|| "Failed to list services".into()) })),
                )
                    .into_response();
            }
            let parsed: serde_json::Value =
                serde_json::from_str(&reply.payload_json).unwrap_or_else(|_| serde_json::json!([]));
            Json(parsed).into_response()
        }
        Err((code, msg)) => (code, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

pub async fn api_control_device_service(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
    Json(req): Json<ServiceActionReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if !can_access_device(&state, &auth, &device_id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let action = req.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "start" | "stop" | "restart") {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "action must be start, stop, or restart" })),
        )
            .into_response();
    }
    match state
        .dispatch_rmm(
            &device_id,
            RmmOp::ServiceAction {
                name: req.name.clone(),
                action: action.clone(),
            },
            Duration::from_secs(45),
        )
        .await
    {
        Ok((device_name, reply)) => {
            let ip = extract_client_ip(&state, &headers, addr);
            let _ = state.db.append_audit(
                &auth.username,
                "service_action",
                Some(&device_id),
                Some(&ip),
                &format!(
                    "{} service '{}' on {} (ok={})",
                    action, req.name, device_name, reply.ok
                ),
            );
            let mut parsed: serde_json::Value = serde_json::from_str(&reply.payload_json)
                .unwrap_or_else(|_| {
                    serde_json::json!({
                        "ok": reply.ok,
                        "message": reply.error.clone().unwrap_or_default()
                    })
                });
            if !reply.ok {
                if let Some(obj) = parsed.as_object_mut() {
                    if !obj.contains_key("error") {
                        let msg = obj
                            .get("message")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                            .or_else(|| reply.error.clone())
                            .unwrap_or_else(|| "Service action failed".into());
                        obj.insert("error".into(), serde_json::Value::String(msg));
                    }
                }
            }
            let status = if reply.ok {
                StatusCode::OK
            } else {
                StatusCode::BAD_REQUEST
            };
            (status, Json(parsed)).into_response()
        }
        Err((code, msg)) => (code, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

// ---------------------------------------------------------------------------
// Saved Script Library & Runner
// ---------------------------------------------------------------------------

pub async fn api_list_scripts(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if resolve_auth_req(&state, &headers, addr, None).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    let scripts = state.db.list_saved_scripts().unwrap_or_default();
    Json(scripts).into_response()
}

pub async fn api_create_script(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<SavedScriptReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_admin(&auth) {
        return resp;
    }
    let name = req.name.trim();
    if name.is_empty() || req.body.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Script name and body are required" })),
        )
            .into_response();
    }
    if req.body.len() > 64 * 1024 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Script body exceeds 64 KB limit" })),
        )
            .into_response();
    }
    let now = Utc::now().to_rfc3339();
    let rec = SavedScriptRecord {
        id: format!("scr_{}", AuthManager::random_token(8)),
        name: name.chars().take(80).collect(),
        description: req.description.trim().chars().take(240).collect(),
        shell: req.shell.trim().to_ascii_lowercase().chars().take(16).collect(),
        os_target: req.os_target.trim().to_ascii_lowercase().chars().take(16).collect(),
        body: req.body,
        created_at: now.clone(),
        updated_at: now,
    };
    if state.db.upsert_saved_script(&rec).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "script_saved",
        None,
        Some(&ip),
        &format!("Created script '{}' ({})", rec.name, rec.shell),
    );
    Json(rec).into_response()
}

pub async fn api_update_script(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<SavedScriptReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_admin(&auth) {
        return resp;
    }
    let name = req.name.trim();
    if name.is_empty() || req.body.trim().is_empty() {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Script name and body are required" })),
        )
            .into_response();
    }
    if req.body.len() > 64 * 1024 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Script body exceeds 64 KB limit" })),
        )
            .into_response();
    }
    let created_at = state
        .db
        .get_saved_script(&id)
        .ok()
        .flatten()
        .map(|s| s.created_at)
        .unwrap_or_else(|| Utc::now().to_rfc3339());
    let rec = SavedScriptRecord {
        id,
        name: name.chars().take(80).collect(),
        description: req.description.trim().chars().take(240).collect(),
        shell: req.shell.trim().to_ascii_lowercase().chars().take(16).collect(),
        os_target: req.os_target.trim().to_ascii_lowercase().chars().take(16).collect(),
        body: req.body,
        created_at,
        updated_at: Utc::now().to_rfc3339(),
    };
    if state.db.upsert_saved_script(&rec).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    Json(rec).into_response()
}

pub async fn api_delete_script(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_admin(&auth) {
        return resp;
    }
    let deleted = state.db.delete_saved_script(&id).unwrap_or(false);
    Json(serde_json::json!({ "ok": true, "deleted": deleted })).into_response()
}

pub async fn api_run_device_script(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
    Json(req): Json<RunScriptReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if !can_access_device(&state, &auth, &device_id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (label, shell, script_body) = if let Some(ref sid) = req.script_id {
        let Ok(Some(saved)) = state.db.get_saved_script(sid) else {
            return (
                StatusCode::NOT_FOUND,
                Json(serde_json::json!({ "error": "Saved script not found" })),
            )
                .into_response();
        };
        (saved.name, saved.shell, saved.body)
    } else {
        let body = req.script.unwrap_or_default();
        if body.trim().is_empty() {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": "script_id or script body required" })),
            )
                .into_response();
        }
        (
            "Ad-hoc script".into(),
            req.shell.unwrap_or_else(|| "auto".into()),
            body,
        )
    };

    let timeout_secs = req.timeout_secs.clamp(5, 300);
    match state
        .dispatch_rmm(
            &device_id,
            RmmOp::RunScript {
                shell: shell.clone(),
                script: script_body,
                timeout_secs,
            },
            Duration::from_secs(timeout_secs as u64 + 15),
        )
        .await
    {
        Ok((device_name, reply)) => {
            let ip = extract_client_ip(&state, &headers, addr);
            let _ = state.db.append_audit(
                &auth.username,
                "script_executed",
                Some(&device_id),
                Some(&ip),
                &format!(
                    "Ran '{}' ({}) on {} (ok={})",
                    label, shell, device_name, reply.ok
                ),
            );
            let parsed: serde_json::Value = serde_json::from_str(&reply.payload_json)
                .unwrap_or_else(|_| {
                    serde_json::json!({
                        "ok": reply.ok,
                        "exit_code": if reply.ok { 0 } else { 1 },
                        "stdout": "",
                        "stderr": reply.error.unwrap_or_default(),
                        "duration_ms": 0,
                        "timed_out": false,
                    })
                });
            Json(parsed).into_response()
        }
        Err((code, msg)) => (code, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

// ---------------------------------------------------------------------------
// Bulk Fleet Actions (Update / Reboot / Scan Patches / Run Saved Script)
// ---------------------------------------------------------------------------

pub async fn api_bulk_action(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<BulkActionReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if req.device_ids.iter().any(|id| !can_access_device(&state, &auth, id)) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if req.device_ids.is_empty() || req.device_ids.len() > 64 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Provide between 1 and 64 device_ids" })),
        )
            .into_response();
    }
    let action = req.action.trim().to_ascii_lowercase();
    if !matches!(action.as_str(), "update" | "reboot" | "scan_patches" | "run_script") {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Unsupported bulk action" })),
        )
            .into_response();
    }
    let saved_script = if action == "run_script" {
        let Some(ref sid) = req.script_id else {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": "script_id required for bulk run_script" })),
            )
                .into_response();
        };
        match state.db.get_saved_script(sid) {
            Ok(Some(s)) => Some(s),
            _ => {
                return (
                    StatusCode::NOT_FOUND,
                    Json(serde_json::json!({ "error": "Saved script not found" })),
                )
                    .into_response();
            }
        }
    } else {
        None
    };

    let futs = req.device_ids.into_iter().map(|dev_id| {
        let st = Arc::clone(&state);
        let act = action.clone();
        let scr = saved_script.clone();
        async move {
            let dev_name = st
                .agents
                .get(&dev_id)
                .map(|a| a.name.clone())
                .unwrap_or_else(|| dev_id.clone());
            match act.as_str() {
                "update" | "reboot" => {
                    let host_act = if act == "update" { "update_now" } else { "reboot" };
                    if let Some(a) = st.agents.get(&dev_id) {
                        if a.access_mode != AccessMode::Permanent {
                            return BulkDeviceOutcome {
                                device_id: dev_id,
                                device_name: dev_name,
                                ok: false,
                                message: "Skipped Quick Support guest".into(),
                                data: None,
                            };
                        }
                        let ok = a
                            .tx
                            .try_send(OutgoingWs::signal(SignalMessage::HostAction {
                                action: host_act.into(),
                            }))
                            .is_ok();
                        BulkDeviceOutcome {
                            device_id: dev_id,
                            device_name: dev_name,
                            ok,
                            message: if ok {
                                format!("Sent {} command", act)
                            } else {
                                "Failed to queue command".into()
                            },
                            data: None,
                        }
                    } else {
                        BulkDeviceOutcome {
                            device_id: dev_id,
                            device_name: dev_name,
                            ok: false,
                            message: "Offline".into(),
                            data: None,
                        }
                    }
                }
                "scan_patches" => match scan_device_patches_inner(&st, &dev_id).await {
                    Ok((name, rep)) => BulkDeviceOutcome {
                        device_id: dev_id,
                        device_name: name,
                        ok: true,
                        message: format!("{} updates pending", rep.updates.len()),
                        data: serde_json::to_value(rep).ok(),
                    },
                    Err((_, err)) => BulkDeviceOutcome {
                        device_id: dev_id,
                        device_name: dev_name,
                        ok: false,
                        message: err,
                        data: None,
                    },
                },
                "run_script" => {
                    let s = scr.unwrap();
                    match st
                        .dispatch_rmm(
                            &dev_id,
                            RmmOp::RunScript {
                                shell: s.shell,
                                script: s.body,
                                timeout_secs: 90,
                            },
                            Duration::from_secs(105),
                        )
                        .await
                    {
                        Ok((name, reply)) => {
                            let val = serde_json::from_str::<serde_json::Value>(&reply.payload_json).ok();
                            BulkDeviceOutcome {
                                device_id: dev_id,
                                device_name: name,
                                ok: reply.ok,
                                message: if reply.ok {
                                    "Completed cleanly".into()
                                } else {
                                    reply.error.unwrap_or_else(|| "Script failed".into())
                                },
                                data: val,
                            }
                        }
                        Err((_, err)) => BulkDeviceOutcome {
                            device_id: dev_id,
                            device_name: dev_name,
                            ok: false,
                            message: err,
                            data: None,
                        },
                    }
                }
                _ => BulkDeviceOutcome {
                    device_id: dev_id,
                    device_name: dev_name,
                    ok: false,
                    message: "Unknown action".into(),
                    data: None,
                },
            }
        }
    });

    let results = join_all(futs).await;
    let succeeded = results.iter().filter(|r| r.ok).count();
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "bulk_fleet_action",
        None,
        Some(&ip),
        &format!(
            "Bulk '{}' across {} device(s): {}/{} succeeded",
            action,
            results.len(),
            succeeded,
            results.len()
        ),
    );
    Json(serde_json::json!({
        "ok": true,
        "action": action,
        "succeeded": succeeded,
        "total": results.len(),
        "results": results,
    }))
    .into_response()
}

// ---------------------------------------------------------------------------
// Webhook Alert Settings
// ---------------------------------------------------------------------------

pub async fn api_get_webhooks(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_admin(&auth) {
        return resp;
    }
    Json(load_webhook_config(&state.db)).into_response()
}

pub async fn api_put_webhooks(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(mut cfg): Json<WebhookConfig>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_admin(&auth) {
        return resp;
    }
    match validate_webhook_url(&cfg.url) {
        Ok(clean) => cfg.url = clean,
        Err(msg) => {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": msg })),
            )
                .into_response();
        }
    }
    if save_webhook_config(&state.db, &cfg).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "webhooks_updated",
        None,
        Some(&ip),
        &format!("enabled={}", cfg.enabled),
    );
    Json(cfg).into_response()
}

pub async fn api_test_webhook(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    body: Option<Json<WebhookConfig>>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_admin(&auth) {
        return resp;
    }
    let url = body
        .map(|b| b.0.url)
        .filter(|u| !u.trim().is_empty())
        .unwrap_or_else(|| load_webhook_config(&state.db).url);
    match send_webhook_now(
        &url,
        "test",
        "Kestrel Fleet Test Alert",
        &format!(
            "Webhook connectivity verified by {} (Kestrel v{}).",
            auth.username,
            env!("CARGO_PKG_VERSION")
        ),
    )
    .await
    {
        Ok(code) => Json(serde_json::json!({
            "ok": true,
            "status": code,
            "message": format!("Test alert delivered (HTTP {})", code),
        }))
        .into_response(),
        Err(msg) => (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "ok": false, "error": msg })),
        )
            .into_response(),
    }
}
