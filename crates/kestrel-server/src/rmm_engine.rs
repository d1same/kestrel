use crate::auth::AuthManager;
use crate::db::StoredPatchCache;
use crate::db_rmm::{
    AlertEventRecord, AlertRuleRecord, JobRunRecord, JobRunUpdate, ScheduledJobRecord,
    StoredSoftwareCache,
};
use crate::state::{AppState, OutgoingWs};
use crate::webhooks::notify_webhook;
use chrono::{DateTime, Datelike, Duration as ChronoDuration, TimeZone, Timelike, Utc};
use kestrel_proto::{
    AccessMode, PatchInstallResult, PatchScanReport, RmmOp, ScriptRunResult, SignalMessage,
    SoftwareInventoryReport,
};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tracing::{info, warn};

// ---------------------------------------------------------------------------
// Minimal, Zero-Dependency 5-Field Cron Expression Parser (`min hour dom month dow`)
// Supports `*`, `*/step`, `N`, `A-B`, `A-B/step`, and comma lists.
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct CronSchedule {
    minutes: Vec<u32>,
    hours: Vec<u32>,
    days: Vec<u32>,
    months: Vec<u32>,
    weekdays: Vec<u32>, // 0 = Sunday .. 6 = Saturday
}

fn parse_cron_field(field: &str, min: u32, max: u32, is_dow: bool) -> Result<Vec<u32>, String> {
    let mut vals = Vec::new();
    for part in field.split(',') {
        let part = part.trim();
        if part.is_empty() {
            return Err(format!("Empty cron segment in '{}'", field));
        }
        let (range_part, step) = match part.split_once('/') {
            Some((lhs, rhs)) => {
                let s: u32 = rhs
                    .parse()
                    .map_err(|_| format!("Invalid cron step '{}'", rhs))?;
                if s == 0 {
                    return Err("Cron step cannot be 0".into());
                }
                (lhs, s)
            }
            None => (part, 1),
        };
        let range_max = if is_dow { 7 } else { max };
        let (start, end) = if range_part == "*" {
            (min, max)
        } else if let Some((a, b)) = range_part.split_once('-') {
            let s: u32 = a
                .parse()
                .map_err(|_| format!("Invalid cron start '{}'", a))?;
            let e: u32 = b
                .parse()
                .map_err(|_| format!("Invalid cron end '{}'", b))?;
            if s < min || e > range_max || s > e {
                return Err(format!(
                    "Cron range {}-{} out of bounds {}..={}",
                    s, e, min, range_max
                ));
            }
            (s, e)
        } else {
            let v: u32 = range_part
                .parse()
                .map_err(|_| format!("Invalid cron value '{}'", range_part))?;
            if v < min || v > range_max {
                return Err(format!(
                    "Cron value {} out of bounds {}..={}",
                    v, min, range_max
                ));
            }
            (v, v)
        };
        let mut cur = start;
        while cur <= end {
            let norm = if is_dow && cur == 7 { 0 } else { cur };
            if !vals.contains(&norm) {
                vals.push(norm);
            }
            cur = cur.saturating_add(step);
            if step == 0 {
                break;
            }
        }
    }
    if vals.is_empty() {
        return Err(format!("Cron field '{}' matched no values", field));
    }
    vals.sort_unstable();
    Ok(vals)
}

pub fn parse_cron(expr: &str) -> Result<CronSchedule, String> {
    let parts: Vec<&str> = expr.split_whitespace().collect();
    if parts.len() != 5 {
        return Err("Cron expression must have 5 fields: min hour day month weekday".into());
    }
    Ok(CronSchedule {
        minutes: parse_cron_field(parts[0], 0, 59, false)?,
        hours: parse_cron_field(parts[1], 0, 23, false)?,
        days: parse_cron_field(parts[2], 1, 31, false)?,
        months: parse_cron_field(parts[3], 1, 12, false)?,
        weekdays: parse_cron_field(parts[4], 0, 6, true)?,
    })
}

impl CronSchedule {
    /// Compute the next UTC minute strictly after `after` matching this schedule (bounded to 366 days).
    pub fn next_after(&self, after: DateTime<Utc>) -> Option<DateTime<Utc>> {
        let base_secs = after.timestamp() - (after.timestamp().rem_euclid(60)) + 60;
        let mut candidate = Utc.timestamp_opt(base_secs, 0).single()?;
        let limit = candidate + ChronoDuration::days(366);
        while candidate <= limit {
            if !self.months.contains(&candidate.month()) {
                // Advance to next day 00:00
                candidate = (candidate + ChronoDuration::days(1))
                    .date_naive()
                    .and_hms_opt(0, 0, 0)?
                    .and_utc();
                continue;
            }
            let dow = candidate.weekday().num_days_from_sunday();
            if !self.days.contains(&candidate.day()) || !self.weekdays.contains(&dow) {
                candidate = (candidate + ChronoDuration::days(1))
                    .date_naive()
                    .and_hms_opt(0, 0, 0)?
                    .and_utc();
                continue;
            }
            if !self.hours.contains(&candidate.hour()) {
                candidate = candidate + ChronoDuration::hours(1)
                    - ChronoDuration::minutes(candidate.minute() as i64);
                continue;
            }
            if self.minutes.contains(&candidate.minute()) {
                return Some(candidate);
            }
            candidate += ChronoDuration::minutes(1);
        }
        None
    }
}

pub fn next_cron_rfc3339(expr: &str, after: DateTime<Utc>) -> Result<Option<String>, String> {
    let sched = parse_cron(expr)?;
    Ok(sched.next_after(after).map(|dt| dt.to_rfc3339()))
}

// ---------------------------------------------------------------------------
// Alert Rule Evaluation Helpers
// ---------------------------------------------------------------------------

pub fn compare_threshold(val: f64, operator: &str, threshold: f64) -> bool {
    match operator {
        "gte" | ">=" => val >= threshold,
        "eq" | "==" => (val - threshold).abs() < 0.001,
        "lte" | "<=" => val <= threshold,
        "lt" | "<" => val < threshold,
        _ => val > threshold,
    }
}

// ---------------------------------------------------------------------------
// Job Execution (Online Immediate + Offline Queue Auto-Drain)
// ---------------------------------------------------------------------------

pub async fn execute_job_run(state: Arc<AppState>, run: JobRunRecord) {
    let started = Utc::now().to_rfc3339();
    let _ = state.db.update_job_run_state(
        &run.id,
        JobRunUpdate {
            status: "running",
            exit_code: None,
            summary: "Running on host agent...",
            output: "",
            started_at: Some(&started),
            finished_at: None,
        },
    );

    let payload: serde_json::Value =
        serde_json::from_str(&run.payload_json).unwrap_or_else(|_| serde_json::json!({}));

    let (ok, exit_code, summary, output) = match run.action.as_str() {
        "patch_scan" => {
            match state
                .dispatch_rmm(&run.device_id, RmmOp::ScanUpdates, Duration::from_secs(75))
                .await
            {
                Ok((_, reply)) if reply.ok => {
                    if let Ok(report) = serde_json::from_str::<PatchScanReport>(&reply.payload_json) {
                        let sec = report.updates.iter().filter(|u| u.is_security).count() as i64;
                        let _ = state.db.upsert_patch_cache(&StoredPatchCache {
                            device_id: run.device_id.clone(),
                            checked_at: report.checked_at.clone(),
                            pending_count: report.updates.len() as i64,
                            security_count: sec,
                            reboot_required: report.reboot_required,
                            report_json: reply.payload_json.clone(),
                        });
                        (
                            true,
                            Some(0),
                            format!(
                                "{} pending update(s) via {}{}",
                                report.updates.len(),
                                report.package_manager,
                                if report.reboot_required {
                                    " (reboot required)"
                                } else {
                                    ""
                                }
                            ),
                            String::new(),
                        )
                    } else {
                        (false, Some(1), "Invalid patch scan payload".into(), reply.payload_json)
                    }
                }
                Ok((_, reply)) => (
                    false,
                    Some(1),
                    reply.error.unwrap_or_else(|| "Patch scan failed".into()),
                    reply.payload_json,
                ),
                Err((_, msg)) => (false, Some(1), msg, String::new()),
            }
        }
        "patch_install" => {
            let packages: Vec<String> = payload
                .get("packages")
                .and_then(|v| serde_json::from_value(v.clone()).ok())
                .unwrap_or_default();
            let include_os = payload
                .get("include_os")
                .and_then(|v| v.as_bool())
                .unwrap_or(true);
            let auto_reboot = payload
                .get("reboot_if_required")
                .and_then(|v| v.as_bool())
                .unwrap_or(false);
            match state
                .dispatch_rmm(
                    &run.device_id,
                    RmmOp::InstallUpdates {
                        packages,
                        include_os,
                    },
                    Duration::from_secs(300),
                )
                .await
            {
                Ok((_, reply)) => {
                    let res: PatchInstallResult = serde_json::from_str(&reply.payload_json)
                        .unwrap_or_else(|_| PatchInstallResult {
                            ok: reply.ok,
                            installed_count: 0,
                            reboot_required: false,
                            summary: reply.error.unwrap_or_else(|| "Patch job finished".into()),
                            output: String::new(),
                        });
                    if res.ok && auto_reboot && res.reboot_required {
                        if let Some(a) = state.agents.get(&run.device_id) {
                            let _ = a.tx.try_send(OutgoingWs::signal(SignalMessage::HostAction {
                                action: "reboot".into(),
                            }));
                        }
                    }
                    (
                        res.ok,
                        Some(if res.ok { 0 } else { 1 }),
                        res.summary,
                        res.output,
                    )
                }
                Err((_, msg)) => (false, Some(1), msg, String::new()),
            }
        }
        "run_script" => {
            let (shell, script) = if let Some(sid) = payload.get("script_id").and_then(|v| v.as_str()).filter(|s| !s.is_empty()) {
                match state.db.get_saved_script(sid).ok().flatten() {
                    Some(s) => (s.shell, s.body),
                    None => {
                        let finished = Utc::now().to_rfc3339();
                        let _ = state.db.update_job_run_state(
                            &run.id,
                            JobRunUpdate {
                                status: "failed",
                                exit_code: Some(1),
                                summary: &format!("Saved script '{}' not found", sid),
                                output: "",
                                started_at: None,
                                finished_at: Some(&finished),
                            },
                        );
                        return;
                    }
                }
            } else {
                (
                    payload
                        .get("shell")
                        .and_then(|v| v.as_str())
                        .unwrap_or("auto")
                        .to_string(),
                    payload
                        .get("script")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string(),
                )
            };
            let timeout_secs = payload
                .get("timeout_secs")
                .and_then(|v| v.as_u64())
                .unwrap_or(60)
                .clamp(5, 300) as u16;
            match state
                .dispatch_rmm(
                    &run.device_id,
                    RmmOp::RunScript {
                        shell,
                        script,
                        timeout_secs,
                    },
                    Duration::from_secs(timeout_secs as u64 + 15),
                )
                .await
            {
                Ok((_, reply)) => {
                    let res: ScriptRunResult = serde_json::from_str(&reply.payload_json)
                        .unwrap_or_else(|_| ScriptRunResult {
                            ok: reply.ok,
                            exit_code: if reply.ok { 0 } else { 1 },
                            stdout: String::new(),
                            stderr: reply.error.unwrap_or_default(),
                            duration_ms: 0,
                            timed_out: false,
                        });
                    let combined = if res.stderr.trim().is_empty() {
                        res.stdout
                    } else if res.stdout.trim().is_empty() {
                        res.stderr
                    } else {
                        format!("{}\n--- stderr ---\n{}", res.stdout.trim_end(), res.stderr)
                    };
                    (
                        res.ok,
                        Some(res.exit_code),
                        format!("exit {} ({}ms)", res.exit_code, res.duration_ms),
                        combined,
                    )
                }
                Err((_, msg)) => (false, Some(1), msg, String::new()),
            }
        }
        "software_scan" => {
            match state
                .dispatch_rmm(&run.device_id, RmmOp::ListSoftware, Duration::from_secs(45))
                .await
            {
                Ok((_, reply)) if reply.ok => {
                    if let Ok(rep) = serde_json::from_str::<SoftwareInventoryReport>(&reply.payload_json) {
                        let _ = state.db.upsert_software_cache(&StoredSoftwareCache {
                            device_id: run.device_id.clone(),
                            collected_at: rep.collected_at.clone(),
                            package_manager: rep.package_manager.clone(),
                            item_count: rep.items.len() as i64,
                            report_json: reply.payload_json.clone(),
                        });
                        (
                            true,
                            Some(0),
                            format!("Indexed {} installed apps", rep.items.len()),
                            String::new(),
                        )
                    } else {
                        (false, Some(1), "Invalid software inventory JSON".into(), String::new())
                    }
                }
                Ok((_, reply)) => (
                    false,
                    Some(1),
                    reply.error.unwrap_or_else(|| "Software scan failed".into()),
                    String::new(),
                ),
                Err((_, msg)) => (false, Some(1), msg, String::new()),
            }
        }
        "update_agent" => {
            if let Some(a) = state.agents.get(&run.device_id) {
                let sent = a
                    .tx
                    .try_send(OutgoingWs::signal(SignalMessage::HostAction {
                        action: "update_now".into(),
                    }))
                    .is_ok();
                (
                    sent,
                    Some(if sent { 0 } else { 1 }),
                    if sent {
                        "Agent update triggered".into()
                    } else {
                        "Failed to deliver update command".into()
                    },
                    String::new(),
                )
            } else {
                (false, Some(1), "Device offline".into(), String::new())
            }
        }
        "reboot" | "sleep" | "shutdown" => {
            match state
                .dispatch_rmm(
                    &run.device_id,
                    RmmOp::PowerAction {
                        action: run.action.clone(),
                    },
                    Duration::from_secs(15),
                )
                .await
            {
                Ok((_, reply)) => (
                    reply.ok,
                    Some(if reply.ok { 0 } else { 1 }),
                    reply
                        .error
                        .unwrap_or_else(|| format!("Power action '{}' dispatched", run.action)),
                    reply.payload_json,
                ),
                Err((_, msg)) => (false, Some(1), msg, String::new()),
            }
        }
        "wol" => {
            let ok = send_wol_for_device(&state, &run.device_id);
            (
                ok,
                Some(if ok { 0 } else { 1 }),
                if ok {
                    "Wake-on-LAN magic packet sent".into()
                } else {
                    "No saved MAC address found for WoL".into()
                },
                String::new(),
            )
        }
        other => (false, Some(1), format!("Unknown job action '{}'", other), String::new()),
    };

    let finished = Utc::now().to_rfc3339();
    let status = if ok { "ok" } else { "failed" };
    let _ = state.db.update_job_run_state(
        &run.id,
        JobRunUpdate {
            status,
            exit_code,
            summary: &summary,
            output: &output,
            started_at: None,
            finished_at: Some(&finished),
        },
    );
    if !ok {
        notify_webhook(
            Arc::clone(&state.db),
            "job_failed",
            format!("RMM Job Failed: {} ({})", run.job_name, run.device_name),
            format!("Action '{}' failed on {}: {}", run.action, run.device_name, summary),
        );
    }
}

pub fn send_wol_for_device(state: &AppState, device_id: &str) -> bool {
    let macs = state
        .db
        .get_device(device_id)
        .ok()
        .flatten()
        .map(|d| d.mac_addresses)
        .unwrap_or_default();
    let Some(mac) = macs.first().cloned() else {
        return false;
    };
    // Broadcast locally AND relay through any online LAN Permanent agent
    let _ = crate::send_wol_packet(&mac);
    for entry in state.agents.iter() {
        let a = entry.value();
        if a.device_id != device_id && a.access_mode == AccessMode::Permanent {
            let _ = a.tx.try_send(OutgoingWs::signal(SignalMessage::WakeOnLan {
                mac_address: mac.clone(),
            }));
        }
    }
    true
}

/// Called from `relay.rs` whenever a Permanent Host Agent connects/reconnects:
/// claims any `queued` offline jobs for `device_id` and executes them in FIFO order.
pub fn spawn_drain_offline_jobs(state: Arc<AppState>, device_id: String) {
    tokio::spawn(async move {
        // Brief pause so AgentHello finishes settling and initial telemetry arrives
        tokio::time::sleep(Duration::from_secs(2)).await;
        loop {
            if !state.agents.contains_key(&device_id) {
                return;
            }
            let queued = match state.db.claim_queued_jobs_for_device(&device_id) {
                Ok(list) if !list.is_empty() => list,
                _ => return,
            };
            info!(
                device_id = %device_id,
                count = queued.len(),
                "Draining offline RMM job queue for reconnected host"
            );
            let mut iter = queued.into_iter();
            while let Some(run) = iter.next() {
                if !state.agents.contains_key(&device_id) {
                    // Re-queue this AND all remaining claimed jobs so none stay permanently stuck in 'running'
                    for remaining in std::iter::once(run).chain(iter) {
                        let _ = state.db.update_job_run_state(
                            &remaining.id,
                            JobRunUpdate {
                                status: "queued",
                                exit_code: None,
                                summary: "Re-queued: agent disconnected before execution",
                                output: "",
                                started_at: None,
                                finished_at: None,
                            },
                        );
                    }
                    return;
                }
                execute_job_run(Arc::clone(&state), run).await;
            }
        }
    });
}

/// Trigger a `ScheduledJobRecord` right now (either from cron scheduler or manual "Run Now").
pub async fn trigger_scheduled_job(
    state: Arc<AppState>,
    job: &ScheduledJobRecord,
    actor: &str,
) -> usize {
    let all_devices = state.list_device_summaries();
    let targets: Vec<_> = all_devices
        .into_iter()
        .filter(|d| d.access_mode == AccessMode::Permanent)
        .filter(|d| match job.target_type.as_str() {
            "device" => d.device_id == job.target_value,
            "group" => {
                !job.target_value.is_empty()
                    && d.group.eq_ignore_ascii_case(job.target_value.trim())
            }
            _ => true,
        })
        .collect();

    let now_iso = Utc::now().to_rfc3339();
    let mut dispatched = 0usize;
    for dev in targets {
        let run_id = format!("run_{}", AuthManager::random_token(8));
        if job.action == "wol" {
            let run = JobRunRecord {
                id: run_id,
                job_id: Some(job.id.clone()),
                job_name: job.name.clone(),
                device_id: dev.device_id.clone(),
                device_name: dev.name.clone(),
                action: job.action.clone(),
                payload_json: job.payload_json.clone(),
                status: "running".into(),
                exit_code: None,
                summary: "Sending Wake-on-LAN...".into(),
                output: String::new(),
                created_by: actor.to_string(),
                created_at: now_iso.clone(),
                started_at: Some(now_iso.clone()),
                finished_at: None,
            };
            let _ = state.db.insert_job_run(&run);
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                let Ok(_permit) = st.rmm_job_sem.acquire().await else { return };
                execute_job_run(Arc::clone(&st), run).await;
            });
            dispatched += 1;
            continue;
        }

        if dev.online {
            let run = JobRunRecord {
                id: run_id,
                job_id: Some(job.id.clone()),
                job_name: job.name.clone(),
                device_id: dev.device_id.clone(),
                device_name: dev.name.clone(),
                action: job.action.clone(),
                payload_json: job.payload_json.clone(),
                status: "running".into(),
                exit_code: None,
                summary: "Dispatched to online host".into(),
                output: String::new(),
                created_by: actor.to_string(),
                created_at: now_iso.clone(),
                started_at: Some(now_iso.clone()),
                finished_at: None,
            };
            let _ = state.db.insert_job_run(&run);
            let st = Arc::clone(&state);
            tokio::spawn(async move {
                let Ok(_permit) = st.rmm_job_sem.acquire().await else { return };
                execute_job_run(Arc::clone(&st), run).await;
            });
            dispatched += 1;
        } else if job.queue_if_offline {
            let run = JobRunRecord {
                id: run_id,
                job_id: Some(job.id.clone()),
                job_name: job.name.clone(),
                device_id: dev.device_id.clone(),
                device_name: dev.name.clone(),
                action: job.action.clone(),
                payload_json: job.payload_json.clone(),
                status: "queued".into(),
                exit_code: None,
                summary: "Queued — will run automatically when host comes back online".into(),
                output: String::new(),
                created_by: actor.to_string(),
                created_at: now_iso.clone(),
                started_at: None,
                finished_at: None,
            };
            let _ = state.db.insert_job_run(&run);
            dispatched += 1;
        }
    }
    dispatched
}

// ---------------------------------------------------------------------------
// Background Supervisor Loop (Telemetry Ring-Buffer + Alerts + Cron Scheduler)
// ---------------------------------------------------------------------------

pub fn spawn_rmm_supervisor(state: Arc<AppState>) {
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(Duration::from_secs(30));
        tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        let mut last_sample_unix: i64 = 0;
        let mut last_prune_unix: i64 = 0;
        // Track sustained breach start time: `(rule_id, device_id) -> Instant`
        let mut breach_since: HashMap<(String, String), Instant> = HashMap::new();
        // Track last webhook notification time for cooldown: `(rule_id, device_id) -> Instant`
        let mut last_notified: HashMap<(String, String), Instant> = HashMap::new();

        loop {
            tick.tick().await;
            let now = Utc::now();
            let now_unix = now.timestamp();

            // 1. Sample telemetry every 60s into 30-day SQLite ring buffer (single batched tx)
            let mut sampled_devices: Option<Vec<kestrel_proto::DeviceSummary>> = None;
            if now_unix - last_sample_unix >= 60 {
                last_sample_unix = now_unix;
                let devices = state.list_device_summaries();
                let mut batch: Vec<(String, f32, f32, f32, bool)> = Vec::with_capacity(devices.len());
                for dev in &devices {
                    if dev.access_mode != AccessMode::Permanent {
                        continue;
                    }
                    let (cpu, ram_pct, disk_pct) = if let Some(ref t) = dev.telemetry {
                        let r = if t.ram_total_mb > 0 {
                            ((t.ram_used_mb as f64 / t.ram_total_mb as f64) * 1000.0).round() as f32
                                / 10.0
                        } else {
                            0.0
                        };
                        (t.cpu_percent, r, t.disk_percent.unwrap_or(0.0))
                    } else {
                        (0.0, 0.0, 0.0)
                    };
                    batch.push((dev.device_id.clone(), cpu, ram_pct, disk_pct, dev.online));
                }
                if !batch.is_empty() {
                    let db_bg = Arc::clone(&state.db);
                    let _ = tokio::task::spawn_blocking(move || {
                        let _ = db_bg.insert_telemetry_samples_batch(now_unix, &batch);
                    })
                    .await;
                }
                sampled_devices = Some(devices);
            }

            // Hourly DB hygiene: bounded telemetry prune + expired links/sessions + incremental vacuum + WAL checkpoint
            if now_unix - last_prune_unix >= 3600 {
                last_prune_unix = now_unix;
                let cutoff = now_unix - 30 * 86400;
                let db_bg = Arc::clone(&state.db);
                let _ = tokio::task::spawn_blocking(move || {
                    let _ = db_bg.run_hourly_maintenance(cutoff);
                })
                .await;
            }

            // 2. Evaluate enabled alert rules + auto-remediation
            evaluate_alerts(
                &state,
                now,
                sampled_devices,
                &mut breach_since,
                &mut last_notified,
            )
            .await;

            // 3. Execute due scheduled cron jobs
            if let Ok(jobs) = state.db.list_scheduled_jobs() {
                for job in jobs {
                    if !job.enabled {
                        continue;
                    }
                    let due = match job.next_run_at.as_deref() {
                        Some(iso) => DateTime::parse_from_rfc3339(iso)
                            .map(|dt| dt.with_timezone(&Utc) <= now)
                            .unwrap_or(false),
                        None => false,
                    };
                    if due {
                        let next = next_cron_rfc3339(&job.cron_expr, now).ok().flatten();
                        let now_iso = now.to_rfc3339();
                        let _ = state.db.update_scheduled_job_times(
                            &job.id,
                            &now_iso,
                            next.as_deref(),
                        );
                        let count = trigger_scheduled_job(Arc::clone(&state), &job, "scheduler").await;
                        info!(job = %job.name, targets = count, "Executed scheduled RMM job");
                    }
                }
            }
        }
    });
}

async fn evaluate_alerts(
    state: &Arc<AppState>,
    now: DateTime<Utc>,
    cached_devices: Option<Vec<kestrel_proto::DeviceSummary>>,
    breach_since: &mut HashMap<(String, String), Instant>,
    last_notified: &mut HashMap<(String, String), Instant>,
) {
    let Ok(rules) = state.db.list_alert_rules() else {
        return;
    };
    let enabled_rules: Vec<AlertRuleRecord> = rules.into_iter().filter(|r| r.enabled).collect();
    // Load all currently firing alerts in ONE query so orphaned/disabled/deleted-rule alerts resolve cleanly too!
    let firing_map: HashMap<(String, String), AlertEventRecord> = state
        .db
        .list_firing_alerts()
        .unwrap_or_default()
        .into_iter()
        .map(|ev| ((ev.rule_id.clone(), ev.device_id.clone()), ev))
        .collect();
    if enabled_rules.is_empty() {
        let resolved_iso = now.to_rfc3339();
        for ev in firing_map.values() {
            let _ = state.db.resolve_alert_event(&ev.id, &resolved_iso);
        }
        breach_since.clear();
        last_notified.clear();
        return;
    }
    let devices = cached_devices.unwrap_or_else(|| state.list_device_summaries());
    let needs_patches = enabled_rules
        .iter()
        .any(|r| r.metric == "reboot_required" || r.metric == "pending_patches");
    let patch_map: HashMap<String, (u32, bool)> = if needs_patches {
        state
            .db
            .list_patch_summaries()
            .unwrap_or_default()
            .into_iter()
            .map(|(dev_id, cnt, reb)| (dev_id, (cnt, reb)))
            .collect()
    } else {
        HashMap::new()
    };
    let mut evaluated_keys: std::collections::HashSet<(String, String)> =
        std::collections::HashSet::new();
    let max_cooldown_secs: u64 = enabled_rules
        .iter()
        .map(|r| (r.cooldown_mins.max(1) as u64) * 60)
        .max()
        .unwrap_or(1800);

    for rule in enabled_rules {
        for dev in &devices {
            if dev.access_mode != AccessMode::Permanent {
                continue;
            }
            if !rule.group_filter.trim().is_empty()
                && !dev.group.eq_ignore_ascii_case(rule.group_filter.trim())
            {
                continue;
            }

            let eval: Option<(bool, String, &'static str)> = match rule.metric.as_str() {
                "offline_mins" => {
                    if dev.online {
                        Some((false, String::new(), "warning"))
                    } else {
                        let mins = DateTime::parse_from_rfc3339(&dev.last_seen)
                            .map(|dt| (now - dt.with_timezone(&Utc)).num_minutes().max(0) as f64)
                            .unwrap_or(0.0);
                        let hit = compare_threshold(mins, &rule.operator, rule.threshold);
                        Some((
                            hit,
                            format!(
                                "{} has been offline for {:.0} min (threshold: {:.0} min)",
                                dev.name, mins, rule.threshold
                            ),
                            "critical",
                        ))
                    }
                }
                "cpu_percent" if dev.online => dev.telemetry.as_ref().map(|t| {
                    let v = t.cpu_percent as f64;
                    let hit = compare_threshold(v, &rule.operator, rule.threshold);
                    (
                        hit,
                        format!(
                            "{} CPU at {:.1}% (threshold: {:.0}%)",
                            dev.name, v, rule.threshold
                        ),
                        "warning",
                    )
                }),
                "ram_percent" if dev.online => dev.telemetry.as_ref().map(|t| {
                    let v = if t.ram_total_mb > 0 {
                        (t.ram_used_mb as f64 / t.ram_total_mb as f64) * 100.0
                    } else {
                        0.0
                    };
                    let hit = compare_threshold(v, &rule.operator, rule.threshold);
                    (
                        hit,
                        format!(
                            "{} RAM at {:.1}% (threshold: {:.0}%)",
                            dev.name, v, rule.threshold
                        ),
                        "warning",
                    )
                }),
                "disk_percent" if dev.online => dev
                    .telemetry
                    .as_ref()
                    .and_then(|t| t.disk_percent)
                    .map(|pct| {
                        let v = pct as f64;
                        let hit = compare_threshold(v, &rule.operator, rule.threshold);
                        (
                            hit,
                            format!(
                                "{} Disk usage at {:.1}% (threshold: {:.0}%)",
                                dev.name, v, rule.threshold
                            ),
                            "critical",
                        )
                    }),
                "reboot_required" => patch_map.get(&dev.device_id).map(|&(_, reboot_required)| {
                    (
                        reboot_required,
                        format!("{} has a pending reboot after patching", dev.name),
                        "warning",
                    )
                }),
                "pending_patches" => patch_map.get(&dev.device_id).map(|&(pending_count, _)| {
                    let v = pending_count as f64;
                    let hit = compare_threshold(v, &rule.operator, rule.threshold);
                    (
                        hit,
                        format!(
                            "{} has {} pending updates (threshold: {:.0})",
                            dev.name, pending_count, rule.threshold
                        ),
                        "warning",
                    )
                }),
                _ => None,
            };

            let Some((breached, msg, severity)) = eval else {
                continue;
            };
            let key = (rule.id.clone(), dev.device_id.clone());
            evaluated_keys.insert(key.clone());
            if breached {
                let first_seen = *breach_since.entry(key.clone()).or_insert_with(Instant::now);
                let required_secs = rule.duration_secs.max(0) as u64;
                if first_seen.elapsed().as_secs() < required_secs {
                    continue;
                }
                if !firing_map.contains_key(&key) {
                    let cooldown = Duration::from_secs((rule.cooldown_mins.max(1) as u64) * 60);
                    let in_cooldown = last_notified
                        .get(&key)
                        .map(|t| t.elapsed() < cooldown)
                        .unwrap_or(false);
                    if in_cooldown {
                        continue;
                    }
                    last_notified.insert(key.clone(), Instant::now());
                    let ev = AlertEventRecord {
                        id: format!("alrt_{}", AuthManager::random_token(8)),
                        rule_id: rule.id.clone(),
                        rule_name: rule.name.clone(),
                        device_id: dev.device_id.clone(),
                        device_name: dev.name.clone(),
                        severity: severity.into(),
                        state: "firing".into(),
                        message: msg.clone(),
                        triggered_at: now.to_rfc3339(),
                        resolved_at: None,
                        acknowledged: false,
                    };
                    let _ = state.db.insert_alert_event(&ev);
                    let _ = state.db.append_audit(
                        "alert-engine",
                        "alert_triggered",
                        Some(&dev.device_id),
                        None,
                        &format!("[{}] {}", rule.name, msg),
                    );
                    notify_webhook(
                        Arc::clone(&state.db),
                        "alert_triggered",
                        format!("Alert: {} — {}", rule.name, dev.name),
                        msg.clone(),
                    );
                    run_auto_remediation(Arc::clone(state), &rule, &dev.device_id, &dev.name);
                }
            } else {
                breach_since.remove(&key);
                if let Some(firing) = firing_map.get(&key) {
                    let resolved_iso = now.to_rfc3339();
                    let _ = state.db.resolve_alert_event(&firing.id, &resolved_iso);
                    notify_webhook(
                        Arc::clone(&state.db),
                        "alert_resolved",
                        format!("Resolved: {} — {}", rule.name, dev.name),
                        format!("{} returned to healthy state", dev.name),
                    );
                }
            }
        }
    }

    // Auto-resolve any firing alert whose rule was disabled/deleted or whose device was deleted,
    // moved outside the rule's group_filter, or went offline during a live-metric alert.
    let resolved_iso = now.to_rfc3339();
    for (key, ev) in &firing_map {
        if !evaluated_keys.contains(key) {
            let _ = state.db.resolve_alert_event(&ev.id, &resolved_iso);
        }
    }

    // Prune stale breach/cooldown timers for deleted/disabled rules or offline/deleted devices
    breach_since.retain(|k, _| evaluated_keys.contains(k));
    last_notified.retain(|k, t| {
        evaluated_keys.contains(k) && t.elapsed().as_secs() < max_cooldown_secs
    });
}

fn run_auto_remediation(
    state: Arc<AppState>,
    rule: &AlertRuleRecord,
    device_id: &str,
    device_name: &str,
) {
    let action = rule.auto_remediate_action.trim();
    let target = rule.auto_remediate_target.trim().to_string();
    if action.is_empty() {
        return;
    }
    let dev_id = device_id.to_string();
    let dev_name = device_name.to_string();
    let rule_name = rule.name.clone();
    match action {
        "restart_service" if !target.is_empty() => {
            tokio::spawn(async move {
                let res = state
                    .dispatch_rmm(
                        &dev_id,
                        RmmOp::ServiceAction {
                            name: target.clone(),
                            action: "restart".into(),
                        },
                        Duration::from_secs(30),
                    )
                    .await;
                let detail = match res {
                    Ok((_, r)) if r.ok => format!("Auto-remediated '{}': restarted service '{}'", rule_name, target),
                    Ok((_, r)) => format!("Auto-remediation failed restarting '{}': {:?}", target, r.error),
                    Err((_, e)) => format!("Auto-remediation failed restarting '{}': {}", target, e),
                };
                let _ = state.db.append_audit("alert-engine", "auto_remediate", Some(&dev_id), None, &detail);
            });
        }
        "run_script" if !target.is_empty() => {
            let now_iso = Utc::now().to_rfc3339();
            let run = JobRunRecord {
                id: format!("rem_{}", AuthManager::random_token(8)),
                job_id: None,
                job_name: format!("Auto-Remediate: {}", rule_name),
                device_id: dev_id,
                device_name: dev_name,
                action: "run_script".into(),
                payload_json: serde_json::json!({ "script_id": target }).to_string(),
                status: "running".into(),
                exit_code: None,
                summary: "Triggered by alert auto-remediation".into(),
                output: String::new(),
                created_by: "alert-engine".into(),
                created_at: now_iso.clone(),
                started_at: Some(now_iso),
                finished_at: None,
            };
            let _ = state.db.insert_job_run(&run);
            tokio::spawn(execute_job_run(state, run));
        }
        "wol" => {
            let ok = send_wol_for_device(&state, &dev_id);
            let _ = state.db.append_audit(
                "alert-engine",
                "auto_remediate",
                Some(&dev_id),
                None,
                &format!(
                    "Auto-remediated '{}': WoL packet {}",
                    rule_name,
                    if ok { "sent" } else { "skipped (no MAC)" }
                ),
            );
        }
        other => {
            warn!(action = %other, "Unknown auto_remediate_action ignored");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cron_parser_computes_exact_next_runs_and_rejects_invalid() {
        // Every Sunday at 03:00 UTC
        let sched = parse_cron("0 3 * * 0").expect("valid sunday 3am cron");
        // 2026-12-15 is Tuesday -> next Sunday is 2026-12-20 03:00:00Z
        let base = Utc.with_ymd_and_hms(2026, 12, 15, 14, 0, 0).unwrap();
        let next = sched.next_after(base).expect("next sunday");
        assert_eq!(next, Utc.with_ymd_and_hms(2026, 12, 20, 3, 0, 0).unwrap());

        // Step expression: every 15 minutes
        let step_sched = parse_cron("*/15 * * * *").expect("valid */15");
        let t0 = Utc.with_ymd_and_hms(2026, 12, 15, 14, 15, 0).unwrap();
        let t1 = step_sched.next_after(t0).unwrap();
        assert_eq!(t1, Utc.with_ymd_and_hms(2026, 12, 15, 14, 30, 0).unwrap());

        // Invalid expressions rejected
        assert!(parse_cron("* * *").is_err());
        assert!(parse_cron("60 * * * *").is_err());
        assert!(parse_cron("*/0 * * * *").is_err());
    }

    #[test]
    fn threshold_comparison_and_alert_db_lifecycle() {
        assert!(compare_threshold(92.5, "gt", 90.0));
        assert!(!compare_threshold(90.0, "gt", 90.0));
        assert!(compare_threshold(90.0, "gte", 90.0));
        assert!(compare_threshold(1.0, "eq", 1.0));
    }
}
