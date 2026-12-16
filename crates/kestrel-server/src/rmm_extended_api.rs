use crate::auth::AuthManager;
use crate::db_rmm::{
    AlertRuleRecord, JobRunRecord, ScheduledJobRecord, StoredSoftwareCache,
};
use crate::rmm_engine::{execute_job_run, next_cron_rfc3339, trigger_scheduled_job};
use crate::state::AppState;
use crate::{extract_client_ip, hash_password_bounded, resolve_auth_req, ResolvedAuth};
use axum::{
    extract::{ConnectInfo, Path, Query, State},
    http::{HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    Json,
};
use chrono::Utc;
use kestrel_proto::{
    AccessMode, BrandingConfig, DiskHealthReport, EventLogsReport, RmmOp, SoftwareActionResult,
    SoftwareInventoryReport, UserRole,
};
use serde::Deserialize;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

// ---------------------------------------------------------------------------
// RBAC Helpers
// ---------------------------------------------------------------------------

pub fn require_admin(auth: &ResolvedAuth) -> Result<(), Response> {
    if auth.role == UserRole::Admin {
        Ok(())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "Admin role required" })),
        )
            .into_response())
    }
}

pub fn require_operator(auth: &ResolvedAuth) -> Result<(), Response> {
    if matches!(auth.role, UserRole::Admin | UserRole::Technician) {
        Ok(())
    } else {
        Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "Technician or Admin role required" })),
        )
            .into_response())
    }
}

pub fn can_access_group(auth: &ResolvedAuth, group: &str) -> bool {
    if auth.role == UserRole::Admin || auth.allowed_groups.is_empty() {
        return true;
    }
    let g = group.trim();
    auth.allowed_groups
        .iter()
        .any(|allowed| allowed.eq_ignore_ascii_case(g))
}

pub fn can_access_device(state: &AppState, auth: &ResolvedAuth, device_id: &str) -> bool {
    if auth.role == UserRole::Admin || auth.allowed_groups.is_empty() {
        return true;
    }
    let meta = state.load_all_device_meta();
    let group = meta
        .get(device_id)
        .map(|m| m.group.as_str())
        .unwrap_or("");
    can_access_group(auth, group)
}

// ---------------------------------------------------------------------------
// 1. Alerting & Auto-Remediation Rules API
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct AlertRuleReq {
    pub name: String,
    pub metric: String,
    #[serde(default = "default_op")]
    pub operator: String,
    #[serde(default)]
    pub threshold: f64,
    #[serde(default = "default_duration_secs")]
    pub duration_secs: i64,
    #[serde(default)]
    pub group_filter: String,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default = "default_cooldown")]
    pub cooldown_mins: i64,
    #[serde(default)]
    pub auto_remediate_action: String,
    #[serde(default)]
    pub auto_remediate_target: String,
}

fn default_op() -> String {
    "gt".into()
}
fn default_duration_secs() -> i64 {
    60
}
fn default_enabled() -> bool {
    true
}
fn default_cooldown() -> i64 {
    30
}

fn validate_alert_rule(req: &AlertRuleReq) -> Result<(), String> {
    if req.name.trim().is_empty() || req.name.trim().len() > 80 {
        return Err("Alert rule name must be 1-80 characters".into());
    }
    if !matches!(
        req.metric.as_str(),
        "offline_mins"
            | "cpu_percent"
            | "ram_percent"
            | "disk_percent"
            | "reboot_required"
            | "pending_patches"
    ) {
        return Err(format!("Unsupported alert metric '{}'", req.metric));
    }
    if !matches!(req.operator.as_str(), "gt" | "gte" | "eq" | "lt" | "lte") {
        return Err("Operator must be gt, gte, eq, lt, or lte".into());
    }
    if !matches!(
        req.auto_remediate_action.trim(),
        "" | "restart_service" | "run_script" | "wol"
    ) {
        return Err("Auto-remediation action must be empty, restart_service, run_script, or wol".into());
    }
    Ok(())
}

pub async fn api_list_alert_rules(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if resolve_auth_req(&state, &headers, addr, None).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(state.db.list_alert_rules().unwrap_or_default()).into_response()
}

fn check_alert_rule_scope(auth: &ResolvedAuth, group_filter: &str) -> Result<(), Response> {
    if auth.role == UserRole::Admin || auth.allowed_groups.is_empty() {
        return Ok(());
    }
    let gf = group_filter.trim();
    if gf.is_empty() || !can_access_group(auth, gf) {
        return Err((
            StatusCode::FORBIDDEN,
            Json(serde_json::json!({ "error": "Alert rule must target one of your allowed groups" })),
        )
            .into_response());
    }
    Ok(())
}

fn check_schedule_scope(
    state: &AppState,
    auth: &ResolvedAuth,
    target_type: &str,
    target_value: &str,
) -> Result<(), Response> {
    if auth.role == UserRole::Admin || auth.allowed_groups.is_empty() {
        return Ok(());
    }
    let tv = target_value.trim();
    match target_type {
        "group" if !tv.is_empty() && can_access_group(auth, tv) => return Ok(()),
        "device" if !tv.is_empty() && can_access_device(state, auth, tv) => return Ok(()),
        _ => {}
    }
    Err((
        StatusCode::FORBIDDEN,
        Json(serde_json::json!({ "error": "Schedule target exceeds your allowed group scope" })),
    )
        .into_response())
}

pub async fn api_create_alert_rule(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<AlertRuleReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if let Err(resp) = check_alert_rule_scope(&auth, &req.group_filter) {
        return resp;
    }
    if let Err(msg) = validate_alert_rule(&req) {
        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": msg }))).into_response();
    }
    let now = Utc::now().to_rfc3339();
    let rec = AlertRuleRecord {
        id: format!("ar_{}", AuthManager::random_token(8)),
        name: req.name.trim().to_string(),
        metric: req.metric,
        operator: req.operator,
        threshold: req.threshold,
        duration_secs: req.duration_secs.clamp(0, 86400),
        group_filter: req.group_filter.trim().to_string(),
        enabled: req.enabled,
        cooldown_mins: req.cooldown_mins.clamp(1, 1440),
        auto_remediate_action: req.auto_remediate_action.trim().to_string(),
        auto_remediate_target: req.auto_remediate_target.trim().to_string(),
        created_at: now.clone(),
        updated_at: now,
    };
    if state.db.upsert_alert_rule(&rec).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "alert_rule_created",
        None,
        Some(&ip),
        &format!("Created alert rule '{}' ({})", rec.name, rec.metric),
    );
    Json(rec).into_response()
}

pub async fn api_update_alert_rule(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<AlertRuleReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if let Ok(Some(existing)) = state.db.get_alert_rule(&id) {
        if let Err(resp) = check_alert_rule_scope(&auth, &existing.group_filter) {
            return resp;
        }
    }
    if let Err(resp) = check_alert_rule_scope(&auth, &req.group_filter) {
        return resp;
    }
    if let Err(msg) = validate_alert_rule(&req) {
        return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": msg }))).into_response();
    }
    let now = Utc::now().to_rfc3339();
    let rec = AlertRuleRecord {
        id,
        name: req.name.trim().to_string(),
        metric: req.metric,
        operator: req.operator,
        threshold: req.threshold,
        duration_secs: req.duration_secs.clamp(0, 86400),
        group_filter: req.group_filter.trim().to_string(),
        enabled: req.enabled,
        cooldown_mins: req.cooldown_mins.clamp(1, 1440),
        auto_remediate_action: req.auto_remediate_action.trim().to_string(),
        auto_remediate_target: req.auto_remediate_target.trim().to_string(),
        created_at: now.clone(),
        updated_at: now,
    };
    if state.db.upsert_alert_rule(&rec).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    Json(rec).into_response()
}

pub async fn api_delete_alert_rule(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if let Ok(Some(existing)) = state.db.get_alert_rule(&id) {
        if let Err(resp) = check_alert_rule_scope(&auth, &existing.group_filter) {
            return resp;
        }
    }
    let deleted = state.db.delete_alert_rule(&id).unwrap_or(false);
    Json(serde_json::json!({ "ok": deleted })).into_response()
}

pub async fn api_list_alert_events(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let events: Vec<_> = state
        .db
        .list_alert_events(200)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| can_access_device(&state, &auth, &e.device_id))
        .collect();
    Json(events).into_response()
}

pub async fn api_ack_alert_event(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if let Ok(Some(dev_id)) = state.db.get_alert_event_device_id(&id) {
        if !can_access_device(&state, &auth, &dev_id) {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let ok = state.db.acknowledge_alert_event(&id).unwrap_or(false);
    Json(serde_json::json!({ "ok": ok })).into_response()
}

// ---------------------------------------------------------------------------
// 2 & 3 & 10. Scheduled Jobs (Maintenance, WoL & Power) + Offline Job Queue
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct ScheduleReq {
    pub name: String,
    pub cron_expr: String,
    pub action: String,
    #[serde(default = "default_target_type")]
    pub target_type: String,
    #[serde(default)]
    pub target_value: String,
    #[serde(default)]
    pub payload: serde_json::Value,
    #[serde(default = "default_enabled")]
    pub queue_if_offline: bool,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
}

fn default_target_type() -> String {
    "all".into()
}

fn validate_schedule(req: &ScheduleReq) -> Result<Option<String>, String> {
    if req.name.trim().is_empty() || req.name.trim().len() > 80 {
        return Err("Schedule name must be 1-80 characters".into());
    }
    if !matches!(
        req.action.as_str(),
        "patch_scan"
            | "patch_install"
            | "run_script"
            | "update_agent"
            | "wol"
            | "reboot"
            | "shutdown"
            | "sleep"
            | "software_scan"
    ) {
        return Err(format!("Unsupported schedule action '{}'", req.action));
    }
    if !matches!(req.target_type.as_str(), "all" | "group" | "device") {
        return Err("target_type must be all, group, or device".into());
    }
    match next_cron_rfc3339(&req.cron_expr, Utc::now())? {
        Some(next) => Ok(Some(next)),
        None => Err("Cron expression does not match any future date in the next year".into()),
    }
}

pub async fn api_list_schedules(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    if resolve_auth_req(&state, &headers, addr, None).is_none() {
        return StatusCode::UNAUTHORIZED.into_response();
    }
    Json(state.db.list_scheduled_jobs().unwrap_or_default()).into_response()
}

pub async fn api_create_schedule(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<ScheduleReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if let Err(resp) = check_schedule_scope(&state, &auth, &req.target_type, &req.target_value) {
        return resp;
    }
    let next_run = match validate_schedule(&req) {
        Ok(n) => n,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": msg })))
                .into_response()
        }
    };
    let now = Utc::now().to_rfc3339();
    let payload_json = if req.payload.is_null() {
        "{}".to_string()
    } else {
        req.payload.to_string()
    };
    let rec = ScheduledJobRecord {
        id: format!("sch_{}", AuthManager::random_token(8)),
        name: req.name.trim().to_string(),
        cron_expr: req.cron_expr.trim().to_string(),
        action: req.action,
        target_type: req.target_type,
        target_value: req.target_value.trim().to_string(),
        payload_json,
        queue_if_offline: req.queue_if_offline,
        enabled: req.enabled,
        last_run_at: None,
        next_run_at: next_run,
        created_at: now.clone(),
        updated_at: now,
    };
    if state.db.upsert_scheduled_job(&rec).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "schedule_created",
        None,
        Some(&ip),
        &format!("Scheduled '{}' ({}) cron='{}'", rec.name, rec.action, rec.cron_expr),
    );
    Json(rec).into_response()
}

pub async fn api_update_schedule(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
    Json(req): Json<ScheduleReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    let existing = state.db.get_scheduled_job(&id).ok().flatten();
    if let Some(ref ex) = existing {
        if let Err(resp) = check_schedule_scope(&state, &auth, &ex.target_type, &ex.target_value) {
            return resp;
        }
    }
    if let Err(resp) = check_schedule_scope(&state, &auth, &req.target_type, &req.target_value) {
        return resp;
    }
    let next_run = match validate_schedule(&req) {
        Ok(n) => n,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": msg })))
                .into_response()
        }
    };
    let now = Utc::now().to_rfc3339();
    let payload_json = if req.payload.is_null() {
        "{}".to_string()
    } else {
        req.payload.to_string()
    };
    let rec = ScheduledJobRecord {
        id,
        name: req.name.trim().to_string(),
        cron_expr: req.cron_expr.trim().to_string(),
        action: req.action,
        target_type: req.target_type,
        target_value: req.target_value.trim().to_string(),
        payload_json,
        queue_if_offline: req.queue_if_offline,
        enabled: req.enabled,
        last_run_at: existing.as_ref().and_then(|e| e.last_run_at.clone()),
        next_run_at: next_run,
        created_at: existing.map(|e| e.created_at).unwrap_or_else(|| now.clone()),
        updated_at: now,
    };
    if state.db.upsert_scheduled_job(&rec).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    Json(rec).into_response()
}

pub async fn api_delete_schedule(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if let Ok(Some(ex)) = state.db.get_scheduled_job(&id) {
        if let Err(resp) = check_schedule_scope(&state, &auth, &ex.target_type, &ex.target_value) {
            return resp;
        }
    }
    let ok = state.db.delete_scheduled_job(&id).unwrap_or(false);
    Json(serde_json::json!({ "ok": ok })).into_response()
}

pub async fn api_run_schedule_now(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    let Some(job) = state.db.get_scheduled_job(&id).ok().flatten() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if let Err(resp) = check_schedule_scope(&state, &auth, &job.target_type, &job.target_value) {
        return resp;
    }
    let dispatched = trigger_scheduled_job(Arc::clone(&state), &job, &auth.username).await;
    Json(serde_json::json!({ "ok": true, "dispatched": dispatched })).into_response()
}

#[derive(Deserialize)]
pub struct QueueJobReq {
    pub device_id: String,
    pub action: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub payload: serde_json::Value,
    #[serde(default)]
    pub force_queue: bool,
}

pub async fn api_list_job_runs(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let runs: Vec<_> = state
        .db
        .list_job_runs(200)
        .unwrap_or_default()
        .into_iter()
        .filter(|r| can_access_device(&state, &auth, &r.device_id))
        .collect();
    Json(runs).into_response()
}

pub async fn api_queue_job_run(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<QueueJobReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if !can_access_device(&state, &auth, &req.device_id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    if !matches!(
        req.action.as_str(),
        "patch_scan"
            | "patch_install"
            | "run_script"
            | "update_agent"
            | "software_scan"
            | "reboot"
            | "shutdown"
            | "sleep"
            | "wol"
    ) {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Unsupported job action" })),
        )
            .into_response();
    }
    let dev_name = state
        .agents
        .get(&req.device_id)
        .map(|a| a.name.clone())
        .or_else(|| {
            state
                .db
                .get_device(&req.device_id)
                .ok()
                .flatten()
                .map(|d| d.name)
        })
        .unwrap_or_else(|| req.device_id.clone());

    let online = state.agents.contains_key(&req.device_id);
    let now_iso = Utc::now().to_rfc3339();
    let payload_json = if req.payload.is_null() {
        "{}".to_string()
    } else {
        req.payload.to_string()
    };
    let job_name = if req.name.trim().is_empty() {
        format!("Manual: {}", req.action)
    } else {
        req.name.trim().to_string()
    };

    let run_immediately = (online || req.action == "wol") && !req.force_queue;
    let run = JobRunRecord {
        id: format!("run_{}", AuthManager::random_token(8)),
        job_id: None,
        job_name,
        device_id: req.device_id.clone(),
        device_name: dev_name,
        action: req.action,
        payload_json,
        status: if run_immediately { "running" } else { "queued" }.into(),
        exit_code: None,
        summary: if run_immediately {
            "Dispatched immediately".into()
        } else {
            "Queued — will execute automatically when host comes back online".into()
        },
        output: String::new(),
        created_by: auth.username.clone(),
        created_at: now_iso.clone(),
        started_at: if run_immediately { Some(now_iso) } else { None },
        finished_at: None,
    };
    if state.db.insert_job_run(&run).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    if run_immediately {
        tokio::spawn(execute_job_run(Arc::clone(&state), run.clone()));
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "rmm_job_queued",
        Some(&req.device_id),
        Some(&ip),
        &format!("Job '{}' ({}) -> {}", run.job_name, run.action, run.status),
    );
    Json(run).into_response()
}

pub async fn api_cancel_queued_job(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_operator(&auth) {
        return resp;
    }
    if let Ok(Some(dev_id)) = state.db.get_job_run_device_id(&id) {
        if !can_access_device(&state, &auth, &dev_id) {
            return StatusCode::FORBIDDEN.into_response();
        }
    }
    let ok = state.db.delete_queued_job_run(&id).unwrap_or(false);
    Json(serde_json::json!({ "ok": ok })).into_response()
}

// ---------------------------------------------------------------------------
// 4. Software Inventory & Fleet Search API
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct SoftwareQuery {
    #[serde(default)]
    pub q: String,
}

pub async fn api_list_software_fleet(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(query): Query<SoftwareQuery>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let q_lower = query.q.trim().to_ascii_lowercase();
    let caches = state.db.list_software_caches().unwrap_or_default();
    let out: Vec<serde_json::Value> = caches
        .into_iter()
        .filter(|c| can_access_device(&state, &auth, &c.device_id))
        .map(|c| {
            let mut report: Option<SoftwareInventoryReport> =
                serde_json::from_str(&c.report_json).ok();
            if !q_lower.is_empty() {
                if let Some(ref mut rep) = report {
                    rep.items.retain(|i| {
                        i.name.to_ascii_lowercase().contains(&q_lower)
                            || i.publisher.to_ascii_lowercase().contains(&q_lower)
                            || i.package_id.to_ascii_lowercase().contains(&q_lower)
                            || i.version.to_ascii_lowercase().contains(&q_lower)
                    });
                }
            }
            let matched = report.as_ref().map(|r| r.items.len()).unwrap_or(0);
            serde_json::json!({
                "device_id": c.device_id,
                "collected_at": c.collected_at,
                "package_manager": c.package_manager,
                "item_count": c.item_count,
                "matched_count": matched,
                "report": report,
            })
        })
        .collect();
    Json(out).into_response()
}

pub async fn api_scan_device_software(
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
        .dispatch_rmm(&device_id, RmmOp::ListSoftware, Duration::from_secs(45))
        .await
    {
        Ok((device_name, reply)) if reply.ok => {
            let Ok(report) = serde_json::from_str::<SoftwareInventoryReport>(&reply.payload_json)
            else {
                return (
                    StatusCode::BAD_GATEWAY,
                    Json(serde_json::json!({ "error": "Invalid software inventory payload" })),
                )
                    .into_response();
            };
            let _ = state.db.upsert_software_cache(&StoredSoftwareCache {
                device_id: device_id.clone(),
                collected_at: report.collected_at.clone(),
                package_manager: report.package_manager.clone(),
                item_count: report.items.len() as i64,
                report_json: reply.payload_json,
            });
            let ip = extract_client_ip(&state, &headers, addr);
            let _ = state.db.append_audit(
                &auth.username,
                "software_scan",
                Some(&device_id),
                Some(&ip),
                &format!("Indexed {} apps on {}", report.items.len(), device_name),
            );
            Json(report).into_response()
        }
        Ok((_, reply)) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": reply.error.unwrap_or_else(|| "Software scan failed".into()) })),
        )
            .into_response(),
        Err((code, msg)) => (code, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

#[derive(Deserialize)]
pub struct SoftwareActionReq {
    pub action: String,
    pub package_id: String,
    #[serde(default)]
    pub manager: Option<String>,
}

pub async fn api_device_software_action(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
    Json(req): Json<SoftwareActionReq>,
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
    match state
        .dispatch_rmm(
            &device_id,
            RmmOp::SoftwareAction {
                action: req.action.clone(),
                package_id: req.package_id.clone(),
                manager: req.manager,
            },
            Duration::from_secs(260),
        )
        .await
    {
        Ok((device_name, reply)) => {
            let res: SoftwareActionResult = serde_json::from_str(&reply.payload_json)
                .unwrap_or_else(|_| SoftwareActionResult {
                    ok: reply.ok,
                    action: req.action.clone(),
                    package_id: req.package_id.clone(),
                    summary: reply.error.unwrap_or_else(|| "Software action finished".into()),
                    output: String::new(),
                });
            let ip = extract_client_ip(&state, &headers, addr);
            let _ = state.db.append_audit(
                &auth.username,
                "software_action",
                Some(&device_id),
                Some(&ip),
                &format!(
                    "{} '{}' on {} (ok={})",
                    req.action, req.package_id, device_name, res.ok
                ),
            );
            Json(res).into_response()
        }
        Err((code, msg)) => (code, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

// ---------------------------------------------------------------------------
// 5 & 6. Telemetry History, Event Logs, Disk Health & Power Actions
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct MetricsQuery {
    #[serde(default = "default_metrics_hours")]
    pub hours: i64,
}

fn default_metrics_hours() -> i64 {
    24
}

pub async fn api_device_metrics(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
    Query(q): Query<MetricsQuery>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !can_access_device(&state, &auth, &device_id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    let hours = q.hours.clamp(1, 24 * 30);
    let since = Utc::now().timestamp() - hours * 3600;
    let points = state
        .db
        .query_telemetry_history(&device_id, since, 180)
        .unwrap_or_default();
    let (total, online_count, raw_avg_cpu, raw_avg_ram) = state
        .db
        .query_telemetry_summary(&device_id, since)
        .unwrap_or((0, 0, 0.0, 0.0));
    let uptime_percent = if total > 0 {
        ((online_count as f64 / total as f64) * 1000.0).round() / 10.0
    } else if state.agents.contains_key(&device_id) {
        100.0
    } else {
        0.0
    };
    let avg_cpu = if online_count > 0 {
        (raw_avg_cpu * 10.0).round() / 10.0
    } else {
        0.0
    };
    let avg_ram = if online_count > 0 {
        (raw_avg_ram * 10.0).round() / 10.0
    } else {
        0.0
    };
    Json(serde_json::json!({
        "device_id": device_id,
        "hours": hours,
        "uptime_percent": uptime_percent,
        "avg_cpu_percent": avg_cpu,
        "avg_ram_percent": avg_ram,
        "points": points,
    }))
    .into_response()
}

#[derive(Deserialize)]
pub struct EventLogsQuery {
    #[serde(default = "default_ev_limit")]
    pub limit: u16,
    #[serde(default = "default_ev_level")]
    pub level: String,
}

fn default_ev_limit() -> u16 {
    50
}
fn default_ev_level() -> String {
    "error".into()
}

pub async fn api_device_event_logs(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
    Query(q): Query<EventLogsQuery>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if !can_access_device(&state, &auth, &device_id) {
        return StatusCode::FORBIDDEN.into_response();
    }
    match state
        .dispatch_rmm(
            &device_id,
            RmmOp::EventLogs {
                max_entries: q.limit.clamp(10, 200),
                level: q.level,
            },
            Duration::from_secs(30),
        )
        .await
    {
        Ok((_, reply)) if reply.ok => {
            if let Ok(rep) = serde_json::from_str::<EventLogsReport>(&reply.payload_json) {
                Json(rep).into_response()
            } else {
                (
                    StatusCode::BAD_GATEWAY,
                    Json(serde_json::json!({ "error": "Invalid event log payload" })),
                )
                    .into_response()
            }
        }
        Ok((_, reply)) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": reply.error.unwrap_or_else(|| "Event log fetch failed".into()) })),
        )
            .into_response(),
        Err((code, msg)) => (code, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

pub async fn api_device_disk_health(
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
        .dispatch_rmm(&device_id, RmmOp::DiskHealth, Duration::from_secs(30))
        .await
    {
        Ok((_, reply)) if reply.ok => {
            if let Ok(rep) = serde_json::from_str::<DiskHealthReport>(&reply.payload_json) {
                Json(rep).into_response()
            } else {
                (
                    StatusCode::BAD_GATEWAY,
                    Json(serde_json::json!({ "error": "Invalid disk health payload" })),
                )
                    .into_response()
            }
        }
        Ok((_, reply)) => (
            StatusCode::BAD_GATEWAY,
            Json(serde_json::json!({ "error": reply.error.unwrap_or_else(|| "Disk health fetch failed".into()) })),
        )
            .into_response(),
        Err((code, msg)) => (code, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

#[derive(Deserialize)]
pub struct PowerActionReq {
    pub action: String,
}

pub async fn api_device_power_action(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(device_id): Path<String>,
    Json(req): Json<PowerActionReq>,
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
    match state
        .dispatch_rmm(
            &device_id,
            RmmOp::PowerAction {
                action: req.action.clone(),
            },
            Duration::from_secs(15),
        )
        .await
    {
        Ok((device_name, reply)) => {
            let ip = extract_client_ip(&state, &headers, addr);
            let _ = state.db.append_audit(
                &auth.username,
                "device_power_action",
                Some(&device_id),
                Some(&ip),
                &format!("Power action '{}' on {} (ok={})", req.action, device_name, reply.ok),
            );
            Json(serde_json::json!({
                "ok": reply.ok,
                "message": reply.error.unwrap_or_else(|| format!("Power action '{}' sent to {}", req.action, device_name)),
            }))
            .into_response()
        }
        Err((code, msg)) => (code, Json(serde_json::json!({ "error": msg }))).into_response(),
    }
}

// ---------------------------------------------------------------------------
// 8. Fleet Asset Export (CSV / JSON with CSV formula-injection neutralization)
// ---------------------------------------------------------------------------

pub fn csv_escape_cell(raw: &str) -> String {
    let clean = raw.replace(['\r', '\n'], " ");
    // Neutralize Excel/Sheets formula injection (`=`, `+`, `-`, `@`, tab)
    let safe = if clean.starts_with(['=', '+', '-', '@', '\t']) {
        format!("'{}", clean)
    } else {
        clean
    };
    if safe.contains([',', '"']) {
        format!("\"{}\"", safe.replace('"', "\"\""))
    } else {
        safe
    }
}

#[derive(Deserialize)]
pub struct ExportQuery {
    #[serde(default = "default_export_fmt")]
    pub format: String,
}

fn default_export_fmt() -> String {
    "csv".into()
}

pub async fn api_export_fleet_assets(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Query(q): Query<ExportQuery>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    let devices: Vec<_> = state
        .list_device_summaries()
        .into_iter()
        .filter(|d| d.access_mode == AccessMode::Permanent && can_access_group(&auth, &d.group))
        .collect();
    let patch_map: HashMap<_, _> = state
        .db
        .list_patch_caches()
        .unwrap_or_default()
        .into_iter()
        .map(|p| (p.device_id.clone(), p))
        .collect();
    let sw_map: HashMap<_, _> = state
        .db
        .list_software_caches()
        .unwrap_or_default()
        .into_iter()
        .map(|s| (s.device_id.clone(), s))
        .collect();

    if q.format.eq_ignore_ascii_case("json") {
        let rows: Vec<serde_json::Value> = devices
            .iter()
            .map(|d| {
                let p = patch_map.get(&d.device_id);
                let s = sw_map.get(&d.device_id);
                let ram_pct = d.telemetry.as_ref().and_then(|t| {
                    (t.ram_total_mb > 0).then(|| {
                        ((t.ram_used_mb as f64 / t.ram_total_mb as f64) * 1000.0).round() / 10.0
                    })
                });
                serde_json::json!({
                    "device_id": d.device_id,
                    "name": d.name,
                    "os": d.os,
                    "os_version": d.os_version,
                    "arch": d.arch,
                    "online": d.online,
                    "group": d.group,
                    "tags": d.tags,
                    "notes": d.notes,
                    "last_seen": d.last_seen,
                    "agent_build": d.telemetry.as_ref().and_then(|t| t.agent_build.as_deref()),
                    "cpu_percent": d.telemetry.as_ref().map(|t| t.cpu_percent),
                    "ram_percent": ram_pct,
                    "disk_percent": d.telemetry.as_ref().and_then(|t| t.disk_percent),
                    "pending_patches": p.map(|x| x.pending_count).unwrap_or(0),
                    "reboot_required": p.map(|x| x.reboot_required).unwrap_or(false),
                    "installed_apps": s.map(|x| x.item_count).unwrap_or(0),
                    "mac_addresses": d.telemetry.as_ref().map(|t| t.mac_addresses.clone()).unwrap_or_default(),
                })
            })
            .collect();
        return (
            StatusCode::OK,
            [
                ("content-type", "application/json; charset=utf-8"),
                (
                    "content-disposition",
                    "attachment; filename=\"kestrel-fleet-assets.json\"",
                ),
            ],
            serde_json::to_string_pretty(&rows).unwrap_or_else(|_| "[]".into()),
        )
            .into_response();
    }

    let mut csv = String::from(
        "device_id,name,os,os_version,arch,online,group,tags,agent_build,cpu_percent,ram_percent,disk_percent,pending_patches,reboot_required,installed_apps,last_seen,notes\n",
    );
    for d in &devices {
        let p = patch_map.get(&d.device_id);
        let s = sw_map.get(&d.device_id);
        let cpu = d
            .telemetry
            .as_ref()
            .map(|t| format!("{:.1}", t.cpu_percent))
            .unwrap_or_default();
        let ram = d
            .telemetry
            .as_ref()
            .filter(|t| t.ram_total_mb > 0)
            .map(|t| format!("{:.1}", (t.ram_used_mb as f64 / t.ram_total_mb as f64) * 100.0))
            .unwrap_or_default();
        let disk = d
            .telemetry
            .as_ref()
            .and_then(|t| t.disk_percent)
            .map(|v| format!("{:.1}", v))
            .unwrap_or_default();
        let build = d
            .telemetry
            .as_ref()
            .and_then(|t| t.agent_build.as_deref())
            .unwrap_or("");
        let row = [
            csv_escape_cell(&d.device_id),
            csv_escape_cell(&d.name),
            csv_escape_cell(&format!("{:?}", d.os)),
            csv_escape_cell(&d.os_version),
            csv_escape_cell(&d.arch),
            if d.online { "true".into() } else { "false".into() },
            csv_escape_cell(&d.group),
            csv_escape_cell(&d.tags.join(";")),
            csv_escape_cell(build),
            cpu,
            ram,
            disk,
            p.map(|x| x.pending_count.to_string()).unwrap_or_else(|| "0".into()),
            p.map(|x| x.reboot_required.to_string()).unwrap_or_else(|| "false".into()),
            s.map(|x| x.item_count.to_string()).unwrap_or_else(|| "0".into()),
            csv_escape_cell(&d.last_seen),
            csv_escape_cell(&d.notes),
        ];
        csv.push_str(&row.join(","));
        csv.push('\n');
    }
    (
        StatusCode::OK,
        [
            ("content-type", "text/csv; charset=utf-8"),
            (
                "content-disposition",
                "attachment; filename=\"kestrel-fleet-assets.csv\"",
            ),
        ],
        csv,
    )
        .into_response()
}

// ---------------------------------------------------------------------------
// 7. Multi-User RBAC Management API (Admin-Only)
// ---------------------------------------------------------------------------

#[derive(Deserialize)]
pub struct CreateUserReq {
    pub username: String,
    pub password: String,
    pub role: UserRole,
    #[serde(default)]
    pub allowed_groups: Vec<String>,
}

#[derive(Deserialize)]
pub struct UpdateUserReq {
    pub role: UserRole,
    #[serde(default)]
    pub allowed_groups: Vec<String>,
    #[serde(default)]
    pub new_password: Option<String>,
}

pub async fn api_list_users(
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
    Json(state.db.list_users().unwrap_or_default()).into_response()
}

pub async fn api_create_user(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<CreateUserReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_admin(&auth) {
        return resp;
    }
    let uname = req.username.trim();
    if uname.len() < 3
        || uname.len() > 48
        || !uname
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Username must be 3-48 alphanumeric/._- characters" })),
        )
            .into_response();
    }
    if req.password.len() < 8 {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Password must be at least 8 characters" })),
        )
            .into_response();
    }
    if state.db.get_user_hash(uname).ok().flatten().is_some() {
        return (
            StatusCode::CONFLICT,
            Json(serde_json::json!({ "error": "Username already exists" })),
        )
            .into_response();
    }
    let Ok(hash) = hash_password_bounded(&state, req.password).await else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    let groups: Vec<String> = req
        .allowed_groups
        .into_iter()
        .map(|g| g.trim().to_string())
        .filter(|g| !g.is_empty())
        .take(32)
        .collect();
    if state.db.create_user(uname, &hash, req.role, &groups).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "user_created",
        None,
        Some(&ip),
        &format!("Created user '{}' (role={:?}, groups={:?})", uname, req.role, groups),
    );
    Json(serde_json::json!({
        "ok": true,
        "username": uname,
        "role": req.role,
        "allowed_groups": groups,
    }))
    .into_response()
}

pub async fn api_update_user(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(target_user): Path<String>,
    Json(req): Json<UpdateUserReq>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_admin(&auth) {
        return resp;
    }
    let Some((current_role, current_groups)) = state.db.get_user_access(&target_user).ok().flatten() else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if current_role == UserRole::Admin
        && req.role != UserRole::Admin
        && state.db.count_admins().unwrap_or(1) <= 1
    {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Cannot demote the last remaining Admin account" })),
        )
            .into_response();
    }
    let new_pw = req.new_password.filter(|p| !p.is_empty());
    if let Some(ref pw) = new_pw {
        if pw.len() < 8 {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": "New password must be at least 8 characters" })),
            )
                .into_response();
        }
    }
    let new_hash = if let Some(pw) = new_pw {
        match hash_password_bounded(&state, pw).await {
            Ok(h) => Some(h),
            Err(_) => return StatusCode::INTERNAL_SERVER_ERROR.into_response(),
        }
    } else {
        None
    };
    let groups: Vec<String> = req
        .allowed_groups
        .into_iter()
        .map(|g| g.trim().to_string())
        .filter(|g| !g.is_empty())
        .take(32)
        .collect();
    if state
        .db
        .update_user_access(&target_user, req.role, &groups)
        .is_err()
    {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let access_changed = req.role != current_role || groups != current_groups;
    if let Some(hash) = new_hash {
        let _ = state.db.update_user_password(&target_user, &hash);
        state.auth.revoke_other_sessions(&target_user, None);
        let _ = state.db.delete_other_auth_sessions(&target_user, None);
        let _ = state.db.delete_trusted_2fa_for_user(&target_user);
    } else if access_changed {
        // Revoke active WS/HTTP sessions when role or group access changes so demoted sockets close immediately
        state.auth.revoke_other_sessions(&target_user, None);
        let _ = state.db.delete_other_auth_sessions(&target_user, None);
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "user_updated",
        None,
        Some(&ip),
        &format!("Updated '{}' (role={:?}, groups={:?})", target_user, req.role, groups),
    );
    Json(serde_json::json!({ "ok": true })).into_response()
}

pub async fn api_delete_user(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Path(target_user): Path<String>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_admin(&auth) {
        return resp;
    }
    if target_user == auth.username {
        return (
            StatusCode::BAD_REQUEST,
            Json(serde_json::json!({ "error": "Cannot delete your own active account" })),
        )
            .into_response();
    }
    if let Ok(Some((UserRole::Admin, _))) = state.db.get_user_access(&target_user) {
        if state.db.count_admins().unwrap_or(1) <= 1 {
            return (
                StatusCode::BAD_REQUEST,
                Json(serde_json::json!({ "error": "Cannot delete the last remaining Admin account" })),
            )
                .into_response();
        }
    }
    state.auth.revoke_other_sessions(&target_user, None);
    let deleted = state.db.delete_user(&target_user).unwrap_or(false);
    let ip = extract_client_ip(&state, &headers, addr);
    if deleted {
        let _ = state.db.append_audit(
            &auth.username,
            "user_deleted",
            None,
            Some(&ip),
            &format!("Deleted user '{}'", target_user),
        );
    }
    Json(serde_json::json!({ "ok": deleted })).into_response()
}

// ---------------------------------------------------------------------------
// 9. White-Label Branding API (Public Read + Admin Write with Strict XSS Guard)
// ---------------------------------------------------------------------------

pub fn validate_branding(cfg: &BrandingConfig) -> Result<BrandingConfig, String> {
    let brand_name = cfg.brand_name.trim().to_string();
    if brand_name.is_empty() || brand_name.len() > 60 {
        return Err("Brand name must be 1-60 characters".into());
    }
    let tagline = cfg.tagline.trim().chars().take(120).collect();
    let accent = cfg.accent_color.trim().to_string();
    let valid_hex = accent.len() == 7
        && accent.starts_with('#')
        && accent[1..].bytes().all(|b| b.is_ascii_hexdigit());
    if !valid_hex {
        return Err("Accent color must be a #RRGGBB hex color".into());
    }
    let logo_data_url = match cfg.logo_data_url.as_deref().map(str::trim) {
        None | Some("") => None,
        Some(raw) => {
            if raw.len() > 350_000 {
                return Err("Logo image exceeds 256 KB limit".into());
            }
            // Strictly allow raster PNG/JPEG/WebP base64 data URLs only (blocks SVG script XSS!)
            let ok_prefix = raw.starts_with("data:image/png;base64,")
                || raw.starts_with("data:image/jpeg;base64,")
                || raw.starts_with("data:image/webp;base64,");
            if !ok_prefix {
                return Err("Logo must be a base64 PNG, JPEG, or WebP data URL (SVG is disallowed)".into());
            }
            Some(raw.to_string())
        }
    };
    Ok(BrandingConfig {
        brand_name,
        tagline,
        accent_color: accent,
        logo_data_url,
    })
}

pub async fn api_public_branding(State(state): State<Arc<AppState>>) -> Response {
    let cfg = state
        .db
        .get_setting("branding_config")
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str::<BrandingConfig>(&raw).ok())
        .unwrap_or_default();
    Json(cfg).into_response()
}

pub async fn api_put_branding(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(req): Json<BrandingConfig>,
) -> Response {
    let Some(auth) = resolve_auth_req(&state, &headers, addr, None) else {
        return StatusCode::UNAUTHORIZED.into_response();
    };
    if let Err(resp) = require_admin(&auth) {
        return resp;
    }
    let clean = match validate_branding(&req) {
        Ok(c) => c,
        Err(msg) => {
            return (StatusCode::BAD_REQUEST, Json(serde_json::json!({ "error": msg })))
                .into_response()
        }
    };
    let Ok(json) = serde_json::to_string(&clean) else {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    };
    if state.db.set_setting("branding_config", &json).is_err() {
        return StatusCode::INTERNAL_SERVER_ERROR.into_response();
    }
    let ip = extract_client_ip(&state, &headers, addr);
    let _ = state.db.append_audit(
        &auth.username,
        "branding_updated",
        None,
        Some(&ip),
        &format!("Updated white-label branding to '{}'", clean.brand_name),
    );
    Json(clean).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn branding_validator_blocks_svg_xss_and_accepts_png() {
        let bad_svg = BrandingConfig {
            brand_name: "Acme IT".into(),
            tagline: "Fast help".into(),
            accent_color: "#f97316".into(),
            logo_data_url: Some("data:image/svg+xml;base64,PHN2Zy8+".into()),
        };
        assert!(validate_branding(&bad_svg).is_err());

        let bad_color = BrandingConfig {
            brand_name: "Acme IT".into(),
            tagline: "Fast help".into(),
            accent_color: "red;background:url(x)".into(),
            logo_data_url: None,
        };
        assert!(validate_branding(&bad_color).is_err());

        let good = BrandingConfig {
            brand_name: "Acme IT".into(),
            tagline: "Managed Support".into(),
            accent_color: "#10b981".into(),
            logo_data_url: Some("data:image/png;base64,iVBORw0KGgo=".into()),
        };
        assert!(validate_branding(&good).is_ok());
    }

    #[test]
    fn csv_escape_neutralizes_formula_injection() {
        assert_eq!(csv_escape_cell("=CMD|' /C calc'!A0"), "'=CMD|' /C calc'!A0");
        assert_eq!(csv_escape_cell("+1234"), "'+1234");
        assert_eq!(csv_escape_cell("@SUM(A1)"), "'@SUM(A1)");
        assert_eq!(csv_escape_cell("hello, \"world\""), "\"hello, \"\"world\"\"\"");
    }
}
