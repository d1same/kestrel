use crate::db::Database;
use anyhow::Result;
use chrono::Utc;
use kestrel_proto::UserRole;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserAccountRecord {
    pub username: String,
    pub role: UserRole,
    pub allowed_groups: Vec<String>,
    pub totp_enabled: bool,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertRuleRecord {
    pub id: String,
    pub name: String,
    /// One of: `offline_mins`, `cpu_percent`, `ram_percent`, `disk_percent`, `reboot_required`, `pending_patches`, `service_stopped`
    pub metric: String,
    /// `gt`, `gte`, `eq`
    pub operator: String,
    pub threshold: f64,
    pub duration_secs: i64,
    pub group_filter: String,
    pub enabled: bool,
    pub cooldown_mins: i64,
    /// Optional: `""` (none), `restart_service`, `run_script`, `wol`
    pub auto_remediate_action: String,
    pub auto_remediate_target: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AlertEventRecord {
    pub id: String,
    pub rule_id: String,
    pub rule_name: String,
    pub device_id: String,
    pub device_name: String,
    pub severity: String,
    pub state: String,
    pub message: String,
    pub triggered_at: String,
    pub resolved_at: Option<String>,
    pub acknowledged: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScheduledJobRecord {
    pub id: String,
    pub name: String,
    pub cron_expr: String,
    /// One of: `patch_scan`, `patch_install`, `run_script`, `update_agent`, `wol`, `reboot`, `sleep`, `software_scan`
    pub action: String,
    /// `all`, `group`, `device`
    pub target_type: String,
    pub target_value: String,
    pub payload_json: String,
    pub queue_if_offline: bool,
    pub enabled: bool,
    pub last_run_at: Option<String>,
    pub next_run_at: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobRunRecord {
    pub id: String,
    pub job_id: Option<String>,
    pub job_name: String,
    pub device_id: String,
    pub device_name: String,
    pub action: String,
    pub payload_json: String,
    /// `queued`, `running`, `ok`, `failed`
    pub status: String,
    pub exit_code: Option<i32>,
    pub summary: String,
    pub output: String,
    pub created_by: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

#[derive(Debug, Clone, Copy)]
pub struct JobRunUpdate<'a> {
    pub status: &'a str,
    pub exit_code: Option<i32>,
    pub summary: &'a str,
    pub output: &'a str,
    pub started_at: Option<&'a str>,
    pub finished_at: Option<&'a str>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TelemetryPoint {
    pub ts_unix: i64,
    pub cpu_percent: f32,
    pub ram_percent: f32,
    pub disk_percent: f32,
    pub online: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredSoftwareCache {
    pub device_id: String,
    pub collected_at: String,
    pub package_manager: String,
    pub item_count: i64,
    pub report_json: String,
}

impl Database {
    // -----------------------------------------------------------------------
    // Multi-User RBAC
    // -----------------------------------------------------------------------

    pub fn get_user_access(&self, username: &str) -> Result<Option<(UserRole, Vec<String>)>> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT role, allowed_groups_json FROM users WHERE username = ?1",
                params![username],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        Ok(row.map(|(role_s, groups_s)| {
            let role = UserRole::parse(&role_s).unwrap_or(UserRole::Viewer);
            let groups: Vec<String> = serde_json::from_str(&groups_s).unwrap_or_default();
            (role, groups)
        }))
    }

    pub fn list_users(&self) -> Result<Vec<UserAccountRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT u.username, u.role, u.allowed_groups_json, u.created_at,
                    EXISTS(SELECT 1 FROM settings s WHERE s.key = ('totp:' || u.username))
             FROM users u ORDER BY u.id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            let role_s: String = r.get(1)?;
            let groups_s: String = r.get(2)?;
            Ok(UserAccountRecord {
                username: r.get(0)?,
                role: UserRole::parse(&role_s).unwrap_or(UserRole::Viewer),
                allowed_groups: serde_json::from_str(&groups_s).unwrap_or_default(),
                created_at: r.get(3)?,
                totp_enabled: r.get::<_, i64>(4)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn create_user(
        &self,
        username: &str,
        password_hash: &str,
        role: UserRole,
        allowed_groups: &[String],
    ) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        let groups_json = serde_json::to_string(allowed_groups)?;
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO users (username, password_hash, role, allowed_groups_json, created_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![username, password_hash, role.as_str(), groups_json, now],
        )?;
        Ok(())
    }

    pub fn update_user_access(
        &self,
        username: &str,
        role: UserRole,
        allowed_groups: &[String],
    ) -> Result<bool> {
        let groups_json = serde_json::to_string(allowed_groups)?;
        let conn = self.conn.lock().unwrap();
        let rows = conn.execute(
            "UPDATE users SET role = ?1, allowed_groups_json = ?2 WHERE username = ?3",
            params![role.as_str(), groups_json, username],
        )?;
        Ok(rows > 0)
    }

    pub fn count_admins(&self) -> Result<i64> {
        let conn = self.conn.lock().unwrap();
        let n: i64 =
            conn.query_row("SELECT COUNT(*) FROM users WHERE role = 'admin'", [], |r| r.get(0))?;
        Ok(n)
    }

    pub fn delete_user(&self, username: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let rows = conn.execute("DELETE FROM users WHERE username = ?1", params![username])?;
        if rows > 0 {
            let _ = conn.execute("DELETE FROM auth_sessions WHERE username = ?1", params![username]);
            let _ = conn.execute(
                "DELETE FROM trusted_2fa_devices WHERE username = ?1",
                params![username],
            );
            let _ = conn.execute(
                "DELETE FROM settings WHERE key IN (?1, ?2)",
                params![
                    format!("totp:{}", username),
                    format!("totp_last_step:{}", username)
                ],
            );
        }
        Ok(rows > 0)
    }

    // -----------------------------------------------------------------------
    // Alert Rules & Events
    // -----------------------------------------------------------------------

    pub fn list_alert_rules(&self) -> Result<Vec<AlertRuleRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, metric, operator, threshold, duration_secs, group_filter,
                    enabled, cooldown_mins, auto_remediate_action, auto_remediate_target,
                    created_at, updated_at
             FROM alert_rules ORDER BY name COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AlertRuleRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                metric: r.get(2)?,
                operator: r.get(3)?,
                threshold: r.get(4)?,
                duration_secs: r.get(5)?,
                group_filter: r.get(6)?,
                enabled: r.get::<_, i64>(7)? != 0,
                cooldown_mins: r.get(8)?,
                auto_remediate_action: r.get(9)?,
                auto_remediate_target: r.get(10)?,
                created_at: r.get(11)?,
                updated_at: r.get(12)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn upsert_alert_rule(&self, rec: &AlertRuleRecord) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO alert_rules
                (id, name, metric, operator, threshold, duration_secs, group_filter,
                 enabled, cooldown_mins, auto_remediate_action, auto_remediate_target,
                 created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                metric = excluded.metric,
                operator = excluded.operator,
                threshold = excluded.threshold,
                duration_secs = excluded.duration_secs,
                group_filter = excluded.group_filter,
                enabled = excluded.enabled,
                cooldown_mins = excluded.cooldown_mins,
                auto_remediate_action = excluded.auto_remediate_action,
                auto_remediate_target = excluded.auto_remediate_target,
                updated_at = excluded.updated_at",
            params![
                rec.id,
                rec.name,
                rec.metric,
                rec.operator,
                rec.threshold,
                rec.duration_secs,
                rec.group_filter,
                if rec.enabled { 1 } else { 0 },
                rec.cooldown_mins,
                rec.auto_remediate_action,
                rec.auto_remediate_target,
                rec.created_at,
                rec.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn delete_alert_rule(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        let _ = conn.execute(
            "UPDATE alert_events SET state = 'resolved', resolved_at = ?1 WHERE rule_id = ?2 AND state = 'firing'",
            params![now, id],
        );
        let rows = conn.execute("DELETE FROM alert_rules WHERE id = ?1", params![id])?;
        Ok(rows > 0)
    }

    pub fn get_alert_rule(&self, id: &str) -> Result<Option<AlertRuleRecord>> {
        let conn = self.conn.lock().unwrap();
        let rec = conn
            .query_row(
                "SELECT id, name, metric, operator, threshold, duration_secs, group_filter,
                        enabled, cooldown_mins, auto_remediate_action, auto_remediate_target,
                        created_at, updated_at
                 FROM alert_rules WHERE id = ?1",
                params![id],
                |r| {
                    Ok(AlertRuleRecord {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        metric: r.get(2)?,
                        operator: r.get(3)?,
                        threshold: r.get(4)?,
                        duration_secs: r.get(5)?,
                        group_filter: r.get(6)?,
                        enabled: r.get::<_, i64>(7)? != 0,
                        cooldown_mins: r.get(8)?,
                        auto_remediate_action: r.get(9)?,
                        auto_remediate_target: r.get(10)?,
                        created_at: r.get(11)?,
                        updated_at: r.get(12)?,
                    })
                },
            )
            .optional()?;
        Ok(rec)
    }

    pub fn get_alert_event_device_id(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let res = conn
            .query_row(
                "SELECT device_id FROM alert_events WHERE id = ?1",
                params![id],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(res)
    }

    pub fn list_alert_events(&self, limit: usize) -> Result<Vec<AlertEventRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, rule_id, rule_name, device_id, device_name, severity, state,
                    message, triggered_at, resolved_at, acknowledged
             FROM alert_events ORDER BY triggered_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.min(500) as i64], |r| {
            Ok(AlertEventRecord {
                id: r.get(0)?,
                rule_id: r.get(1)?,
                rule_name: r.get(2)?,
                device_id: r.get(3)?,
                device_name: r.get(4)?,
                severity: r.get(5)?,
                state: r.get(6)?,
                message: r.get(7)?,
                triggered_at: r.get(8)?,
                resolved_at: r.get(9)?,
                acknowledged: r.get::<_, i64>(10)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    #[cfg(test)]
    pub fn find_firing_alert(
        &self,
        rule_id: &str,
        device_id: &str,
    ) -> Result<Option<AlertEventRecord>> {
        let conn = self.conn.lock().unwrap();
        let rec = conn
            .query_row(
                "SELECT id, rule_id, rule_name, device_id, device_name, severity, state,
                        message, triggered_at, resolved_at, acknowledged
                 FROM alert_events WHERE rule_id = ?1 AND device_id = ?2 AND state = 'firing'
                 ORDER BY triggered_at DESC LIMIT 1",
                params![rule_id, device_id],
                |r| {
                    Ok(AlertEventRecord {
                        id: r.get(0)?,
                        rule_id: r.get(1)?,
                        rule_name: r.get(2)?,
                        device_id: r.get(3)?,
                        device_name: r.get(4)?,
                        severity: r.get(5)?,
                        state: r.get(6)?,
                        message: r.get(7)?,
                        triggered_at: r.get(8)?,
                        resolved_at: r.get(9)?,
                        acknowledged: r.get::<_, i64>(10)? != 0,
                    })
                },
            )
            .optional()?;
        Ok(rec)
    }

    pub fn list_firing_alerts(&self) -> Result<Vec<AlertEventRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, rule_id, rule_name, device_id, device_name, severity, state,
                    message, triggered_at, resolved_at, acknowledged
             FROM alert_events WHERE state = 'firing'",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(AlertEventRecord {
                id: r.get(0)?,
                rule_id: r.get(1)?,
                rule_name: r.get(2)?,
                device_id: r.get(3)?,
                device_name: r.get(4)?,
                severity: r.get(5)?,
                state: r.get(6)?,
                message: r.get(7)?,
                triggered_at: r.get(8)?,
                resolved_at: r.get(9)?,
                acknowledged: r.get::<_, i64>(10)? != 0,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Lightweight patch metadata without loading heavy `report_json` blobs (for 30s alert evaluation).
    pub fn list_patch_summaries(&self) -> Result<Vec<(String, u32, bool)>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT device_id, pending_count, reboot_required FROM device_patch_cache",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, i64>(1)?.max(0) as u32,
                r.get::<_, i64>(2)? != 0,
            ))
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn insert_alert_event(&self, ev: &AlertEventRecord) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO alert_events
                (id, rule_id, rule_name, device_id, device_name, severity, state,
                 message, triggered_at, resolved_at, acknowledged)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11)",
            params![
                ev.id,
                ev.rule_id,
                ev.rule_name,
                ev.device_id,
                ev.device_name,
                ev.severity,
                ev.state,
                ev.message,
                ev.triggered_at,
                ev.resolved_at,
                if ev.acknowledged { 1 } else { 0 },
            ],
        )?;
        // Cap alert history at 1,000 rows
        let _ = conn.execute(
            "DELETE FROM alert_events WHERE id NOT IN (SELECT id FROM alert_events ORDER BY triggered_at DESC LIMIT 1000)",
            [],
        );
        Ok(())
    }

    pub fn resolve_alert_event(&self, event_id: &str, resolved_at: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let rows = conn.execute(
            "UPDATE alert_events SET state = 'resolved', resolved_at = ?1 WHERE id = ?2",
            params![resolved_at, event_id],
        )?;
        Ok(rows > 0)
    }

    pub fn acknowledge_alert_event(&self, event_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let rows = conn.execute(
            "UPDATE alert_events SET acknowledged = 1 WHERE id = ?1",
            params![event_id],
        )?;
        Ok(rows > 0)
    }

    // -----------------------------------------------------------------------
    // Scheduled Jobs & Offline Job Queue (`job_runs`)
    // -----------------------------------------------------------------------

    pub fn list_scheduled_jobs(&self) -> Result<Vec<ScheduledJobRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, cron_expr, action, target_type, target_value, payload_json,
                    queue_if_offline, enabled, last_run_at, next_run_at, created_at, updated_at
             FROM scheduled_jobs ORDER BY name COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(ScheduledJobRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                cron_expr: r.get(2)?,
                action: r.get(3)?,
                target_type: r.get(4)?,
                target_value: r.get(5)?,
                payload_json: r.get(6)?,
                queue_if_offline: r.get::<_, i64>(7)? != 0,
                enabled: r.get::<_, i64>(8)? != 0,
                last_run_at: r.get(9)?,
                next_run_at: r.get(10)?,
                created_at: r.get(11)?,
                updated_at: r.get(12)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_scheduled_job(&self, id: &str) -> Result<Option<ScheduledJobRecord>> {
        let conn = self.conn.lock().unwrap();
        let rec = conn
            .query_row(
                "SELECT id, name, cron_expr, action, target_type, target_value, payload_json,
                        queue_if_offline, enabled, last_run_at, next_run_at, created_at, updated_at
                 FROM scheduled_jobs WHERE id = ?1",
                params![id],
                |r| {
                    Ok(ScheduledJobRecord {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        cron_expr: r.get(2)?,
                        action: r.get(3)?,
                        target_type: r.get(4)?,
                        target_value: r.get(5)?,
                        payload_json: r.get(6)?,
                        queue_if_offline: r.get::<_, i64>(7)? != 0,
                        enabled: r.get::<_, i64>(8)? != 0,
                        last_run_at: r.get(9)?,
                        next_run_at: r.get(10)?,
                        created_at: r.get(11)?,
                        updated_at: r.get(12)?,
                    })
                },
            )
            .optional()?;
        Ok(rec)
    }

    pub fn upsert_scheduled_job(&self, rec: &ScheduledJobRecord) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO scheduled_jobs
                (id, name, cron_expr, action, target_type, target_value, payload_json,
                 queue_if_offline, enabled, last_run_at, next_run_at, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                cron_expr = excluded.cron_expr,
                action = excluded.action,
                target_type = excluded.target_type,
                target_value = excluded.target_value,
                payload_json = excluded.payload_json,
                queue_if_offline = excluded.queue_if_offline,
                enabled = excluded.enabled,
                last_run_at = excluded.last_run_at,
                next_run_at = excluded.next_run_at,
                updated_at = excluded.updated_at",
            params![
                rec.id,
                rec.name,
                rec.cron_expr,
                rec.action,
                rec.target_type,
                rec.target_value,
                rec.payload_json,
                if rec.queue_if_offline { 1 } else { 0 },
                if rec.enabled { 1 } else { 0 },
                rec.last_run_at,
                rec.next_run_at,
                rec.created_at,
                rec.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn update_scheduled_job_times(
        &self,
        id: &str,
        last_run_at: &str,
        next_run_at: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE scheduled_jobs SET last_run_at = ?1, next_run_at = ?2 WHERE id = ?3",
            params![last_run_at, next_run_at, id],
        )?;
        Ok(())
    }

    pub fn delete_scheduled_job(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let rows = conn.execute("DELETE FROM scheduled_jobs WHERE id = ?1", params![id])?;
        Ok(rows > 0)
    }

    pub fn insert_job_run(&self, run: &JobRunRecord) -> Result<()> {
        const MAX_JOB_OUTPUT: usize = 65_536;
        let truncated_out: &str = if run.output.len() > MAX_JOB_OUTPUT {
            let mut end = MAX_JOB_OUTPUT;
            while end > 0 && !run.output.is_char_boundary(end) {
                end -= 1;
            }
            &run.output[..end]
        } else {
            &run.output
        };
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO job_runs
                (id, job_id, job_name, device_id, device_name, action, payload_json,
                 status, exit_code, summary, output, created_by, created_at, started_at, finished_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15)",
            params![
                run.id,
                run.job_id,
                run.job_name,
                run.device_id,
                run.device_name,
                run.action,
                run.payload_json,
                run.status,
                run.exit_code,
                run.summary,
                truncated_out,
                run.created_by,
                run.created_at,
                run.started_at,
                run.finished_at,
            ],
        )?;
        // Cap finished history at 1,000 rows while never pruning active queued/running jobs
        let _ = conn.execute(
            "DELETE FROM job_runs WHERE status IN ('ok','failed') AND id NOT IN (SELECT id FROM job_runs ORDER BY created_at DESC LIMIT 1000)",
            [],
        );
        Ok(())
    }

    pub fn update_job_run_state(&self, id: &str, u: JobRunUpdate<'_>) -> Result<()> {
        const MAX_JOB_OUTPUT: usize = 65_536;
        let truncated_out: &str = if u.output.len() > MAX_JOB_OUTPUT {
            let mut end = MAX_JOB_OUTPUT;
            while end > 0 && !u.output.is_char_boundary(end) {
                end -= 1;
            }
            &u.output[..end]
        } else {
            u.output
        };
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "UPDATE job_runs
             SET status = ?1, exit_code = ?2, summary = ?3, output = ?4,
                 started_at = COALESCE(?5, started_at), finished_at = ?6
             WHERE id = ?7",
            params![u.status, u.exit_code, u.summary, truncated_out, u.started_at, u.finished_at, id],
        )?;
        Ok(())
    }

    /// On server startup, transition any interrupted `'running'` jobs from a prior crash/restart
    /// so they never stay permanently stuck in `'running'`.
    pub fn recover_stale_running_jobs(&self) -> Result<usize> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE job_runs
             SET status = 'failed', summary = 'Interrupted by server restart', finished_at = ?1
             WHERE status = 'running'",
            params![now],
        )?;
        Ok(n)
    }

    pub fn list_job_runs(&self, limit: usize) -> Result<Vec<JobRunRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, job_id, job_name, device_id, device_name, action, payload_json,
                    status, exit_code, summary, output, created_by, created_at, started_at, finished_at
             FROM job_runs ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit.min(500) as i64], |r| {
            Ok(JobRunRecord {
                id: r.get(0)?,
                job_id: r.get(1)?,
                job_name: r.get(2)?,
                device_id: r.get(3)?,
                device_name: r.get(4)?,
                action: r.get(5)?,
                payload_json: r.get(6)?,
                status: r.get(7)?,
                exit_code: r.get(8)?,
                summary: r.get(9)?,
                output: r.get(10)?,
                created_by: r.get(11)?,
                created_at: r.get(12)?,
                started_at: r.get(13)?,
                finished_at: r.get(14)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn claim_queued_jobs_for_device(&self, device_id: &str) -> Result<Vec<JobRunRecord>> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut out = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT id, job_id, job_name, device_id, device_name, action, payload_json,
                        status, exit_code, summary, output, created_by, created_at, started_at, finished_at
                 FROM job_runs WHERE device_id = ?1 AND status = 'queued' ORDER BY created_at ASC LIMIT 25",
            )?;
            let rows = stmt.query_map(params![device_id], |r| {
                Ok(JobRunRecord {
                    id: r.get(0)?,
                    job_id: r.get(1)?,
                    job_name: r.get(2)?,
                    device_id: r.get(3)?,
                    device_name: r.get(4)?,
                    action: r.get(5)?,
                    payload_json: r.get(6)?,
                    status: r.get(7)?,
                    exit_code: r.get(8)?,
                    summary: r.get(9)?,
                    output: r.get(10)?,
                    created_by: r.get(11)?,
                    created_at: r.get(12)?,
                    started_at: r.get(13)?,
                    finished_at: r.get(14)?,
                })
            })?;
            for r in rows {
                out.push(r?);
            }
        }
        let now = Utc::now().to_rfc3339();
        for j in &out {
            tx.execute(
                "UPDATE job_runs SET status = 'running', started_at = ?1 WHERE id = ?2",
                params![now, j.id],
            )?;
        }
        tx.commit()?;
        Ok(out)
    }

    pub fn get_job_run_device_id(&self, id: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let res = conn
            .query_row(
                "SELECT device_id FROM job_runs WHERE id = ?1",
                params![id],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(res)
    }

    pub fn delete_queued_job_run(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let rows = conn.execute(
            "DELETE FROM job_runs WHERE id = ?1 AND status = 'queued'",
            params![id],
        )?;
        Ok(rows > 0)
    }

    // -----------------------------------------------------------------------
    // Telemetry History (30-Day Ring Buffer)
    // -----------------------------------------------------------------------

    #[cfg(test)]
    pub fn insert_telemetry_sample(
        &self,
        device_id: &str,
        ts_unix: i64,
        cpu_percent: f32,
        ram_percent: f32,
        disk_percent: f32,
        online: bool,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO telemetry_history (device_id, ts_unix, cpu_percent, ram_percent, disk_percent, online)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![
                device_id,
                ts_unix,
                cpu_percent,
                ram_percent,
                disk_percent,
                if online { 1 } else { 0 }
            ],
        )?;
        Ok(())
    }

    /// Insert all device telemetry samples for a 60s tick inside one atomic SQLite transaction
    /// (avoids N separate fsync/autocommit transactions per minute).
    pub fn insert_telemetry_samples_batch(
        &self,
        ts_unix: i64,
        samples: &[(String, f32, f32, f32, bool)],
    ) -> Result<()> {
        if samples.is_empty() {
            return Ok(());
        }
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction()?;
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO telemetry_history (device_id, ts_unix, cpu_percent, ram_percent, disk_percent, online)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for (device_id, cpu, ram, disk, online) in samples {
                stmt.execute(params![
                    device_id,
                    ts_unix,
                    cpu,
                    ram,
                    disk,
                    if *online { 1 } else { 0 }
                ])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    #[cfg(test)]
    pub fn prune_telemetry_older_than(&self, cutoff_unix: i64) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let deleted = conn.execute(
            "DELETE FROM telemetry_history WHERE rowid IN (SELECT rowid FROM telemetry_history WHERE ts_unix < ?1 LIMIT 10000)",
            params![cutoff_unix],
        )?;
        Ok(deleted)
    }

    /// Hourly DB hygiene: prune expired support links & auth sessions, reclaim freed pages
    /// incrementally, and passively checkpoint WAL without stalling active readers.
    pub fn run_hourly_maintenance(&self, telemetry_cutoff_unix: i64) -> Result<()> {
        let now_iso = Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        let _ = conn.execute(
            "DELETE FROM telemetry_history WHERE rowid IN (SELECT rowid FROM telemetry_history WHERE ts_unix < ?1 LIMIT 10000)",
            params![telemetry_cutoff_unix],
        );
        let _ = conn.execute(
            "DELETE FROM support_links WHERE expires_at < ?1",
            params![now_iso],
        );
        let _ = conn.execute(
            "DELETE FROM auth_sessions WHERE expires_at < ?1",
            params![now_iso],
        );
        let _ = conn.execute_batch("PRAGMA incremental_vacuum(200); PRAGMA wal_checkpoint(PASSIVE);");
        Ok(())
    }

    pub fn query_telemetry_history(
        &self,
        device_id: &str,
        since_unix: i64,
        max_points: usize,
    ) -> Result<Vec<TelemetryPoint>> {
        let all = {
            let conn = self.conn.lock().unwrap();
            let mut stmt = conn.prepare(
                "SELECT ts_unix, cpu_percent, ram_percent, disk_percent, online
                 FROM telemetry_history
                 WHERE device_id = ?1 AND ts_unix >= ?2
                 ORDER BY ts_unix ASC",
            )?;
            let rows = stmt.query_map(params![device_id, since_unix], |r| {
                Ok(TelemetryPoint {
                    ts_unix: r.get(0)?,
                    cpu_percent: r.get::<_, f64>(1)? as f32,
                    ram_percent: r.get::<_, f64>(2)? as f32,
                    disk_percent: r.get::<_, f64>(3)? as f32,
                    online: r.get::<_, i64>(4)? != 0,
                })
            })?;
            let mut v = Vec::new();
            for r in rows {
                v.push(r?);
            }
            v
        }; // release SQLite Mutex before CPU downsampling
        let cap = max_points.clamp(12, 720);
        if all.len() <= cap {
            return Ok(all);
        }
        // Downsample evenly into `cap` buckets so 30d charts stay lightweight (<20 KB JSON).
        // Average CPU/RAM/Disk over ONLINE samples only so offline 0.0 rows never deflate averages.
        let chunk_size = all.len().div_ceil(cap);
        let mut sampled = Vec::with_capacity(cap);
        for chunk in all.chunks(chunk_size) {
            let online_cnt = chunk.iter().filter(|p| p.online).count();
            let (avg_cpu, avg_ram, avg_disk) = if online_cnt > 0 {
                let d = online_cnt as f32;
                (
                    chunk.iter().filter(|p| p.online).map(|p| p.cpu_percent).sum::<f32>() / d,
                    chunk.iter().filter(|p| p.online).map(|p| p.ram_percent).sum::<f32>() / d,
                    chunk.iter().filter(|p| p.online).map(|p| p.disk_percent).sum::<f32>() / d,
                )
            } else {
                (0.0, 0.0, 0.0)
            };
            let mostly_online = online_cnt * 2 >= chunk.len();
            let ts = chunk[chunk.len() / 2].ts_unix;
            sampled.push(TelemetryPoint {
                ts_unix: ts,
                cpu_percent: (avg_cpu * 10.0).round() / 10.0,
                ram_percent: (avg_ram * 10.0).round() / 10.0,
                disk_percent: (avg_disk * 10.0).round() / 10.0,
                online: mostly_online,
            });
        }
        Ok(sampled)
    }

    /// Exact un-downsampled aggregates over the requested window for accurate 7d/30d uptime & averages.
    pub fn query_telemetry_summary(
        &self,
        device_id: &str,
        since_unix: i64,
    ) -> Result<(usize, usize, f64, f64)> {
        let conn = self.conn.lock().unwrap();
        let row = conn.query_row(
            "SELECT COUNT(*),
                    COALESCE(SUM(CASE WHEN online != 0 THEN 1 ELSE 0 END), 0),
                    COALESCE(AVG(CASE WHEN online != 0 THEN cpu_percent END), 0.0),
                    COALESCE(AVG(CASE WHEN online != 0 THEN ram_percent END), 0.0)
             FROM telemetry_history
             WHERE device_id = ?1 AND ts_unix >= ?2",
            params![device_id, since_unix],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?.max(0) as usize,
                    r.get::<_, i64>(1)?.max(0) as usize,
                    r.get::<_, f64>(2)?,
                    r.get::<_, f64>(3)?,
                ))
            },
        )?;
        Ok(row)
    }

    // -----------------------------------------------------------------------
    // Software Inventory Cache
    // -----------------------------------------------------------------------

    pub fn upsert_software_cache(&self, rec: &StoredSoftwareCache) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO device_software_cache (device_id, collected_at, package_manager, item_count, report_json)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(device_id) DO UPDATE SET
                collected_at = excluded.collected_at,
                package_manager = excluded.package_manager,
                item_count = excluded.item_count,
                report_json = excluded.report_json",
            params![
                rec.device_id,
                rec.collected_at,
                rec.package_manager,
                rec.item_count,
                rec.report_json,
            ],
        )?;
        Ok(())
    }

    pub fn list_software_caches(&self) -> Result<Vec<StoredSoftwareCache>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT device_id, collected_at, package_manager, item_count, report_json
             FROM device_software_cache",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(StoredSoftwareCache {
                device_id: r.get(0)?,
                collected_at: r.get(1)?,
                package_manager: r.get(2)?,
                item_count: r.get(3)?,
                report_json: r.get(4)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    #[test]
    fn rbac_alerts_schedules_queue_and_telemetry_roundtrip() {
        let tmp = std::env::temp_dir().join(format!(
            "kestrel_db_rmm_test_{}.db",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let db = Database::open(&tmp).expect("open db");

        // 1. Multi-user RBAC
        db.create_user("alice", "hash_a", UserRole::Admin, &[])
            .expect("create admin");
        db.create_user(
            "bob",
            "hash_b",
            UserRole::Technician,
            &["Office".into(), "Servers".into()],
        )
        .expect("create tech");
        db.create_user("carol", "hash_c", UserRole::Viewer, &["Family".into()])
            .expect("create viewer");
        assert_eq!(db.count_admins().unwrap(), 1);
        assert_eq!(
            db.get_user_access("bob").unwrap(),
            Some((UserRole::Technician, vec!["Office".into(), "Servers".into()]))
        );
        assert_eq!(db.list_users().unwrap().len(), 3);
        assert!(db.delete_user("carol").unwrap());
        assert_eq!(db.list_users().unwrap().len(), 2);

        // 2. Alert rules & events firing -> resolve -> ack
        let now = Utc::now().to_rfc3339();
        db.upsert_alert_rule(&AlertRuleRecord {
            id: "ar_1".into(),
            name: "High Disk".into(),
            metric: "disk_percent".into(),
            operator: "gt".into(),
            threshold: 90.0,
            duration_secs: 60,
            group_filter: "".into(),
            enabled: true,
            cooldown_mins: 30,
            auto_remediate_action: "run_script".into(),
            auto_remediate_target: "preset_win_temp_clean".into(),
            created_at: now.clone(),
            updated_at: now.clone(),
        })
        .unwrap();
        assert_eq!(db.list_alert_rules().unwrap().len(), 1);
        db.insert_alert_event(&AlertEventRecord {
            id: "ev_1".into(),
            rule_id: "ar_1".into(),
            rule_name: "High Disk".into(),
            device_id: "dev_1".into(),
            device_name: "PC-1".into(),
            severity: "critical".into(),
            state: "firing".into(),
            message: "Disk at 94%".into(),
            triggered_at: now.clone(),
            resolved_at: None,
            acknowledged: false,
        })
        .unwrap();
        assert!(db.find_firing_alert("ar_1", "dev_1").unwrap().is_some());
        assert!(db.acknowledge_alert_event("ev_1").unwrap());
        assert!(db.resolve_alert_event("ev_1", &now).unwrap());
        assert!(db.find_firing_alert("ar_1", "dev_1").unwrap().is_none());

        // 3. Offline job queue atomic claim
        db.insert_job_run(&JobRunRecord {
            id: "run_q1".into(),
            job_id: None,
            job_name: "Queued Patch".into(),
            device_id: "dev_1".into(),
            device_name: "PC-1".into(),
            action: "patch_scan".into(),
            payload_json: "{}".into(),
            status: "queued".into(),
            exit_code: None,
            summary: "Waiting".into(),
            output: String::new(),
            created_by: "alice".into(),
            created_at: now.clone(),
            started_at: None,
            finished_at: None,
        })
        .unwrap();
        let claimed = db.claim_queued_jobs_for_device("dev_1").unwrap();
        assert_eq!(claimed.len(), 1);
        assert_eq!(claimed[0].id, "run_q1");
        // Second claim must return empty (atomic status transition to running)
        assert!(db.claim_queued_jobs_for_device("dev_1").unwrap().is_empty());

        // 4. Telemetry ring buffer + downsampling + pruning
        let base_ts = Utc::now().timestamp();
        for i in 0..40i64 {
            db.insert_telemetry_sample("dev_1", base_ts - (40 - i) * 60, 25.0, 50.0, 60.0, true)
                .unwrap();
        }
        let pts = db.query_telemetry_history("dev_1", base_ts - 3600, 20).unwrap();
        assert!(!pts.is_empty() && pts.len() <= 20);
        let pruned = db.prune_telemetry_older_than(base_ts + 100).unwrap();
        assert_eq!(pruned, 40);

        let _ = std::fs::remove_file(&tmp);
        let _ = std::fs::remove_file(format!("{}-wal", tmp.display()));
        let _ = std::fs::remove_file(format!("{}-shm", tmp.display()));
    }
}
