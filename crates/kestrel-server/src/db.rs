use anyhow::Result;
use chrono::Utc;
use kestrel_proto::{AccessMode, AuditLogEntry, Capabilities, DeviceOs};
use rusqlite::{params, Connection, OptionalExtension};
use std::path::Path;
use std::sync::Mutex;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ApiTokenRecord {
    pub id: String,
    pub name: String,
    pub role: kestrel_proto::UserRole,
    pub allowed_groups: Vec<String>,
    pub scopes: Vec<String>,
    pub created_by: String,
    pub created_at: String,
    pub expires_at: Option<String>,
    pub last_used_at: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ApprovalRequestRecord {
    pub id: String,
    pub requester: String,
    pub action: String,
    pub device_id: String,
    pub device_name: String,
    pub payload_json: String,
    pub reason: String,
    pub status: String,
    pub created_at: String,
    pub decided_by: Option<String>,
    pub decided_at: Option<String>,
    pub result_json: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct PasskeyRecord {
    pub credential_id: String,
    pub username: String,
    pub label: String,
    pub created_at: String,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct AuditChainReport {
    pub valid: bool,
    pub total_entries: usize,
    pub chained_entries: usize,
    pub first_broken_id: Option<i64>,
    pub head_hash: Option<String>,
}

pub struct Database {
    pub(crate) conn: Mutex<Connection>,
}

#[derive(Debug, Clone)]
pub struct StoredDevice {
    pub device_id: String,
    pub name: String,
    pub os: DeviceOs,
    pub os_version: String,
    pub arch: String,
    pub public_key_b64: String,
    pub access_mode: AccessMode,
    pub capabilities: Capabilities,
    pub last_seen: String,
    pub mac_addresses: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct SupportLinkRecord {
    pub token: String,
    pub label: String,
    pub allow_permanent: bool,
    pub created_at: String,
    pub expires_at: String,
    pub used_count: i64,
}

#[derive(Debug, Clone)]
pub struct StoredAuthSession {
    pub token_hash: String,
    pub session_id: String,
    pub username: String,
    pub ip: String,
    pub user_agent: String,
    pub created_at: String,
    pub expires_at: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SavedScriptRecord {
    pub id: String,
    pub name: String,
    pub description: String,
    pub shell: String,
    pub os_target: String,
    pub body: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct StoredPatchCache {
    pub device_id: String,
    pub checked_at: String,
    pub pending_count: i64,
    pub security_count: i64,
    pub reboot_required: bool,
    pub report_json: String,
}

impl Database {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = Connection::open(path)?;
        conn.execute_batch(
            "
            PRAGMA auto_vacuum = INCREMENTAL;
            PRAGMA journal_mode = WAL;
            PRAGMA synchronous = NORMAL;
            PRAGMA busy_timeout = 5000;
            PRAGMA foreign_keys = ON;

            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS users (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                username TEXT UNIQUE NOT NULL,
                password_hash TEXT NOT NULL,
                created_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS devices (
                device_id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                os TEXT NOT NULL,
                os_version TEXT NOT NULL,
                arch TEXT NOT NULL,
                public_key_b64 TEXT NOT NULL,
                access_mode TEXT NOT NULL,
                capabilities_json TEXT NOT NULL,
                mac_addresses_json TEXT NOT NULL DEFAULT '[]',
                last_seen TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS support_links (
                token TEXT PRIMARY KEY,
                label TEXT NOT NULL,
                allow_permanent INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL,
                used_count INTEGER NOT NULL DEFAULT 0
            );

            CREATE TABLE IF NOT EXISTS audit_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                timestamp TEXT NOT NULL,
                actor TEXT NOT NULL,
                event_type TEXT NOT NULL,
                device_id TEXT,
                remote_ip TEXT,
                details TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS auth_sessions (
                token_hash TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                username TEXT NOT NULL,
                ip TEXT NOT NULL,
                user_agent TEXT NOT NULL,
                created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS trusted_2fa_devices (
                token_hash TEXT PRIMARY KEY,
                username TEXT NOT NULL,
                label TEXT NOT NULL,
                created_at TEXT NOT NULL,
                expires_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS saved_scripts (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                description TEXT NOT NULL,
                shell TEXT NOT NULL,
                os_target TEXT NOT NULL,
                body TEXT NOT NULL,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS device_patch_cache (
                device_id TEXT PRIMARY KEY,
                checked_at TEXT NOT NULL,
                pending_count INTEGER NOT NULL DEFAULT 0,
                security_count INTEGER NOT NULL DEFAULT 0,
                reboot_required INTEGER NOT NULL DEFAULT 0,
                report_json TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS alert_rules (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                metric TEXT NOT NULL,
                operator TEXT NOT NULL DEFAULT 'gt',
                threshold REAL NOT NULL DEFAULT 90.0,
                duration_secs INTEGER NOT NULL DEFAULT 60,
                group_filter TEXT NOT NULL DEFAULT '',
                enabled INTEGER NOT NULL DEFAULT 1,
                cooldown_mins INTEGER NOT NULL DEFAULT 30,
                auto_remediate_action TEXT NOT NULL DEFAULT '',
                auto_remediate_target TEXT NOT NULL DEFAULT '',
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS alert_events (
                id TEXT PRIMARY KEY,
                rule_id TEXT NOT NULL,
                rule_name TEXT NOT NULL,
                device_id TEXT NOT NULL,
                device_name TEXT NOT NULL,
                severity TEXT NOT NULL DEFAULT 'warning',
                state TEXT NOT NULL DEFAULT 'firing',
                message TEXT NOT NULL,
                triggered_at TEXT NOT NULL,
                resolved_at TEXT,
                acknowledged INTEGER NOT NULL DEFAULT 0
            );
            CREATE INDEX IF NOT EXISTS idx_alert_events_state ON alert_events(state, triggered_at DESC);
            CREATE INDEX IF NOT EXISTS idx_alert_events_triggered ON alert_events(triggered_at DESC);

            CREATE TABLE IF NOT EXISTS scheduled_jobs (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                cron_expr TEXT NOT NULL,
                action TEXT NOT NULL,
                target_type TEXT NOT NULL DEFAULT 'all',
                target_value TEXT NOT NULL DEFAULT '',
                payload_json TEXT NOT NULL DEFAULT '{}',
                queue_if_offline INTEGER NOT NULL DEFAULT 1,
                enabled INTEGER NOT NULL DEFAULT 1,
                last_run_at TEXT,
                next_run_at TEXT,
                created_at TEXT NOT NULL,
                updated_at TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS job_runs (
                id TEXT PRIMARY KEY,
                job_id TEXT,
                job_name TEXT NOT NULL,
                device_id TEXT NOT NULL,
                device_name TEXT NOT NULL,
                action TEXT NOT NULL,
                payload_json TEXT NOT NULL DEFAULT '{}',
                status TEXT NOT NULL DEFAULT 'queued',
                exit_code INTEGER,
                summary TEXT NOT NULL DEFAULT '',
                output TEXT NOT NULL DEFAULT '',
                created_by TEXT NOT NULL DEFAULT 'scheduler',
                created_at TEXT NOT NULL,
                started_at TEXT,
                finished_at TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_job_runs_dev_status ON job_runs(device_id, status, created_at ASC);
            CREATE INDEX IF NOT EXISTS idx_job_runs_created ON job_runs(created_at DESC);

            CREATE TABLE IF NOT EXISTS telemetry_history (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                device_id TEXT NOT NULL,
                ts_unix INTEGER NOT NULL,
                cpu_percent REAL NOT NULL,
                ram_percent REAL NOT NULL,
                disk_percent REAL NOT NULL DEFAULT 0.0,
                online INTEGER NOT NULL DEFAULT 1
            );
            CREATE INDEX IF NOT EXISTS idx_telemetry_dev_ts ON telemetry_history(device_id, ts_unix DESC);
            CREATE INDEX IF NOT EXISTS idx_telemetry_ts ON telemetry_history(ts_unix);

            CREATE TABLE IF NOT EXISTS device_software_cache (
                device_id TEXT PRIMARY KEY,
                collected_at TEXT NOT NULL,
                package_manager TEXT NOT NULL,
                item_count INTEGER NOT NULL DEFAULT 0,
                report_json TEXT NOT NULL
            );

            CREATE TABLE IF NOT EXISTS api_tokens (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                token_hash TEXT UNIQUE NOT NULL,
                role TEXT NOT NULL,
                allowed_groups_json TEXT NOT NULL DEFAULT '[]',
                scopes_json TEXT NOT NULL DEFAULT '[]',
                created_by TEXT NOT NULL,
                created_at TEXT NOT NULL,
                expires_at TEXT,
                last_used_at TEXT
            );

            CREATE TABLE IF NOT EXISTS approval_requests (
                id TEXT PRIMARY KEY,
                requester TEXT NOT NULL,
                action TEXT NOT NULL,
                device_id TEXT NOT NULL,
                device_name TEXT NOT NULL,
                payload_json TEXT NOT NULL DEFAULT '{}',
                reason TEXT NOT NULL DEFAULT '',
                status TEXT NOT NULL DEFAULT 'pending',
                created_at TEXT NOT NULL,
                decided_by TEXT,
                decided_at TEXT,
                result_json TEXT
            );
            CREATE INDEX IF NOT EXISTS idx_approvals_status ON approval_requests(status, created_at DESC);

            CREATE TABLE IF NOT EXISTS passkeys (
                credential_id TEXT PRIMARY KEY,
                username TEXT NOT NULL,
                label TEXT NOT NULL,
                public_key_b64 TEXT NOT NULL,
                sign_count INTEGER NOT NULL DEFAULT 0,
                created_at TEXT NOT NULL
            );
            ",
        )?;
        // Idempotent RBAC columns on users (existing admin accounts default cleanly to 'admin')
        let _ = conn.execute("ALTER TABLE users ADD COLUMN role TEXT NOT NULL DEFAULT 'admin'", []);
        let _ = conn.execute(
            "ALTER TABLE users ADD COLUMN allowed_groups_json TEXT NOT NULL DEFAULT '[]'",
            [],
        );
        // Idempotent tamper-evident hash chain columns on audit_logs
        let _ = conn.execute("ALTER TABLE audit_logs ADD COLUMN prev_hash TEXT NOT NULL DEFAULT ''", []);
        let _ = conn.execute("ALTER TABLE audit_logs ADD COLUMN entry_hash TEXT NOT NULL DEFAULT ''", []);
        let db = Self {
            conn: Mutex::new(conn),
        };
        let _ = db.seed_default_scripts_once();
        Ok(db)
    }

    pub fn has_admin(&self) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let count: i64 = conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
        Ok(count > 0)
    }

    pub fn get_user_hash(&self, username: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let hash = conn
            .query_row(
                "SELECT password_hash FROM users WHERE username = ?1",
                params![username],
                |r| r.get(0),
            )
            .optional()?;
        Ok(hash)
    }

    pub fn update_user_password(&self, username: &str, new_hash: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let rows = conn.execute(
            "UPDATE users SET password_hash = ?1 WHERE username = ?2",
            params![new_hash, username],
        )?;
        Ok(rows > 0)
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>> {
        let conn = self.conn.lock().unwrap();
        let val = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        Ok(val)
    }

    pub fn list_settings_with_prefix(&self, prefix: &str) -> Result<Vec<(String, String)>> {
        let conn = self.conn.lock().unwrap();
        // Use a binary range scan (`>= prefix AND < upper`) so SQLite uses the PRIMARY KEY B-tree
        // index instead of full-scanning the settings table (including large branding blobs).
        let mut out = Vec::new();
        if let Some(last_char) = prefix.chars().last() {
            if let Some(next_char) = char::from_u32(last_char as u32 + 1) {
                let mut upper = prefix[..prefix.len() - last_char.len_utf8()].to_string();
                upper.push(next_char);
                let mut stmt =
                    conn.prepare("SELECT key, value FROM settings WHERE key >= ?1 AND key < ?2")?;
                let rows = stmt.query_map(params![prefix, upper], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?;
                for r in rows {
                    out.push(r?);
                }
                return Ok(out);
            }
        }
        let pattern = format!("{}%", prefix);
        let mut stmt = conn.prepare("SELECT key, value FROM settings WHERE key LIKE ?1")?;
        let rows = stmt.query_map(params![pattern], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        })?;
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Atomically verify `step > last_step` and persist `step` inside an IMMEDIATE SQLite transaction
    /// so two concurrent logins with the same 6-digit TOTP code cannot both succeed (RFC 6238 §5.2).
    pub fn try_advance_totp_step(&self, username: &str, step: u64) -> Result<bool> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let key = format!("totp_last_step:{}", username);
        let last_step: u64 = tx
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .and_then(|s| s.parse().ok())
            .unwrap_or(0);
        if step <= last_step {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, step.to_string()],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn delete_setting(&self, key: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(())
    }

    pub fn get_or_create_setting(&self, key: &str, default_val: &str) -> Result<String> {
        let conn = self.conn.lock().unwrap();
        if let Some(val) = conn
            .query_row(
                "SELECT value FROM settings WHERE key = ?1",
                params![key],
                |r| r.get::<_, String>(0),
            )
            .optional()?
        {
            return Ok(val);
        }
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)",
            params![key, default_val],
        )?;
        Ok(default_val.to_string())
    }

    pub fn set_setting(&self, key: &str, val: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, val],
        )?;
        Ok(())
    }

    pub fn upsert_device(&self, dev: &StoredDevice) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let os_str = serde_json::to_string(&dev.os)?;
        let mode_str = serde_json::to_string(&dev.access_mode)?;
        let caps_json = serde_json::to_string(&dev.capabilities)?;
        let macs_json = serde_json::to_string(&dev.mac_addresses)?;
        conn.execute(
            "INSERT INTO devices (device_id, name, os, os_version, arch, public_key_b64, access_mode, capabilities_json, mac_addresses_json, last_seen)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)
             ON CONFLICT(device_id) DO UPDATE SET
                name = excluded.name,
                os = excluded.os,
                os_version = excluded.os_version,
                arch = excluded.arch,
                public_key_b64 = excluded.public_key_b64,
                access_mode = excluded.access_mode,
                capabilities_json = excluded.capabilities_json,
                mac_addresses_json = CASE WHEN excluded.mac_addresses_json = '[]' THEN devices.mac_addresses_json ELSE excluded.mac_addresses_json END,
                last_seen = excluded.last_seen",
            params![
                dev.device_id,
                dev.name,
                os_str,
                dev.os_version,
                dev.arch,
                dev.public_key_b64,
                mode_str,
                caps_json,
                macs_json,
                dev.last_seen,
            ],
        )?;
        Ok(())
    }

    pub fn get_device(&self, device_id: &str) -> Result<Option<StoredDevice>> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT device_id, name, os, os_version, arch, public_key_b64, access_mode, capabilities_json, mac_addresses_json, last_seen
                 FROM devices WHERE device_id = ?1",
                params![device_id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, String>(8)?,
                        r.get::<_, String>(9)?,
                    ))
                },
            )
            .optional()?;

        if let Some((
            device_id,
            name,
            os_s,
            os_version,
            arch,
            public_key_b64,
            mode_s,
            caps_s,
            macs_s,
            last_seen,
        )) = row
        {
            Ok(Some(StoredDevice {
                device_id,
                name,
                os: serde_json::from_str(&os_s).unwrap_or(DeviceOs::Other),
                os_version,
                arch,
                public_key_b64,
                access_mode: serde_json::from_str(&mode_s).unwrap_or(AccessMode::Permanent),
                capabilities: serde_json::from_str(&caps_s)
                    .unwrap_or_else(|_| Capabilities::full()),
                mac_addresses: serde_json::from_str(&macs_s).unwrap_or_default(),
                last_seen,
            }))
        } else {
            Ok(None)
        }
    }

    pub fn list_devices(&self) -> Result<Vec<StoredDevice>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT device_id, name, os, os_version, arch, public_key_b64, access_mode, capabilities_json, mac_addresses_json, last_seen
             FROM devices ORDER BY last_seen DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7)?,
                r.get::<_, String>(8)?,
                r.get::<_, String>(9)?,
            ))
        })?;
        let mut out = Vec::new();
        for item in rows {
            let (
                device_id,
                name,
                os_s,
                os_version,
                arch,
                public_key_b64,
                mode_s,
                caps_s,
                macs_s,
                last_seen,
            ) = item?;
            out.push(StoredDevice {
                device_id,
                name,
                os: serde_json::from_str(&os_s).unwrap_or(DeviceOs::Other),
                os_version,
                arch,
                public_key_b64,
                access_mode: serde_json::from_str(&mode_s).unwrap_or(AccessMode::Permanent),
                capabilities: serde_json::from_str(&caps_s)
                    .unwrap_or_else(|_| Capabilities::full()),
                mac_addresses: serde_json::from_str(&macs_s).unwrap_or_default(),
                last_seen,
            });
        }
        Ok(out)
    }

    pub fn delete_device(&self, device_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute("DELETE FROM devices WHERE device_id = ?1", params![device_id])?;
        let _ = conn.execute(
            "DELETE FROM settings WHERE key = ?1",
            params![format!("device_meta:{}", device_id)],
        );
        let _ = conn.execute(
            "DELETE FROM device_patch_cache WHERE device_id = ?1",
            params![device_id],
        );
        let _ = conn.execute(
            "DELETE FROM device_software_cache WHERE device_id = ?1",
            params![device_id],
        );
        let _ = conn.execute(
            "DELETE FROM telemetry_history WHERE device_id = ?1",
            params![device_id],
        );
        let now = Utc::now().to_rfc3339();
        let _ = conn.execute(
            "UPDATE alert_events SET state = 'resolved', resolved_at = ?1 WHERE device_id = ?2 AND state = 'firing'",
            params![now, device_id],
        );
        Ok(changed > 0)
    }

    pub fn create_support_link(
        &self,
        token: &str,
        label: &str,
        allow_permanent: bool,
        expires_at: &str,
    ) -> Result<SupportLinkRecord> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO support_links (token, label, allow_permanent, created_at, expires_at, used_count)
             VALUES (?1, ?2, ?3, ?4, ?5, 0)",
            params![token, label, allow_permanent as i64, now, expires_at],
        )?;
        Ok(SupportLinkRecord {
            token: token.to_string(),
            label: label.to_string(),
            allow_permanent,
            created_at: now,
            expires_at: expires_at.to_string(),
            used_count: 0,
        })
    }

    pub fn get_support_link(&self, token: &str) -> Result<Option<SupportLinkRecord>> {
        let conn = self.conn.lock().unwrap();
        let row = conn
            .query_row(
                "SELECT token, label, allow_permanent, created_at, expires_at, used_count
                 FROM support_links WHERE token = ?1",
                params![token],
                |r| {
                    Ok(SupportLinkRecord {
                        token: r.get(0)?,
                        label: r.get(1)?,
                        allow_permanent: r.get::<_, i64>(2)? != 0,
                        created_at: r.get(3)?,
                        expires_at: r.get(4)?,
                        used_count: r.get(5)?,
                    })
                },
            )
            .optional()?;
        Ok(row)
    }

    pub fn list_support_links(&self) -> Result<Vec<SupportLinkRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT token, label, allow_permanent, created_at, expires_at, used_count
             FROM support_links ORDER BY created_at DESC LIMIT 50",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SupportLinkRecord {
                token: r.get(0)?,
                label: r.get(1)?,
                allow_permanent: r.get::<_, i64>(2)? != 0,
                created_at: r.get(3)?,
                expires_at: r.get(4)?,
                used_count: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn delete_support_link(&self, token: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let changed = conn.execute("DELETE FROM support_links WHERE token = ?1", params![token])?;
        Ok(changed > 0)
    }

    pub fn consume_support_link_use(&self, token: &str, one_time_only: bool) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let changed = if one_time_only {
            conn.execute(
                "UPDATE support_links SET used_count = used_count + 1 WHERE token = ?1 AND used_count = 0",
                params![token],
            )?
        } else {
            conn.execute(
                "UPDATE support_links SET used_count = used_count + 1 WHERE token = ?1",
                params![token],
            )?
        };
        Ok(changed == 1)
    }

    pub fn create_admin_if_empty(&self, username: &str, password_hash: &str) -> Result<bool> {
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let count: i64 = tx.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?;
        if count > 0 {
            return Ok(false);
        }
        tx.execute(
            "INSERT INTO users (username, password_hash, created_at) VALUES (?1, ?2, ?3)",
            params![username, password_hash, Utc::now().to_rfc3339()],
        )?;
        tx.commit()?;
        Ok(true)
    }

    fn compute_audit_hash(
        prev_hash: &str,
        timestamp: &str,
        actor: &str,
        event_type: &str,
        device_id: Option<&str>,
        remote_ip: Option<&str>,
        details: &str,
    ) -> String {
        use sha2::{Digest, Sha256};
        let mut h = Sha256::new();
        h.update(b"kestrel-audit-v1|");
        h.update(prev_hash.as_bytes());
        h.update(b"|");
        h.update(timestamp.as_bytes());
        h.update(b"|");
        h.update(actor.as_bytes());
        h.update(b"|");
        h.update(event_type.as_bytes());
        h.update(b"|");
        h.update(device_id.unwrap_or("").as_bytes());
        h.update(b"|");
        h.update(remote_ip.unwrap_or("").as_bytes());
        h.update(b"|");
        h.update(details.as_bytes());
        hex::encode(h.finalize())
    }

    pub fn append_audit(
        &self,
        actor: &str,
        event_type: &str,
        device_id: Option<&str>,
        remote_ip: Option<&str>,
        details: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let ts = Utc::now().to_rfc3339();
        let prev_hash: String = conn
            .query_row(
                "SELECT entry_hash FROM audit_logs ORDER BY id DESC LIMIT 1",
                [],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "GENESIS".into());
        let entry_hash =
            Self::compute_audit_hash(&prev_hash, &ts, actor, event_type, device_id, remote_ip, details);
        conn.execute(
            "INSERT INTO audit_logs (timestamp, actor, event_type, device_id, remote_ip, details, prev_hash, entry_hash)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                ts,
                actor,
                event_type,
                device_id,
                remote_ip,
                details,
                prev_hash,
                entry_hash,
            ],
        )?;
        // High-capacity configurable retention (default 100,000 rows instead of silently wiping at 10k)
        use std::sync::atomic::{AtomicU64, Ordering};
        static AUDIT_WRITES: AtomicU64 = AtomicU64::new(0);
        if AUDIT_WRITES.fetch_add(1, Ordering::Relaxed).is_multiple_of(500) {
            let retention: i64 = conn
                .query_row(
                    "SELECT value FROM settings WHERE key = 'audit_retention_limit'",
                    [],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .ok()
                .flatten()
                .and_then(|s| s.parse::<i64>().ok())
                .unwrap_or(100_000)
                .clamp(10_000, 5_000_000);
            let _ = conn.execute(
                "DELETE FROM audit_logs WHERE id NOT IN (SELECT id FROM audit_logs ORDER BY id DESC LIMIT ?1)",
                params![retention],
            );
        }
        Ok(())
    }

    pub fn list_audit_logs(&self, limit: usize) -> Result<Vec<AuditLogEntry>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, timestamp, actor, event_type, device_id, remote_ip, details, prev_hash, entry_hash
             FROM audit_logs ORDER BY id DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            let ph: String = r.get::<_, String>(7).unwrap_or_default();
            let eh: String = r.get::<_, String>(8).unwrap_or_default();
            Ok(AuditLogEntry {
                id: r.get(0)?,
                timestamp: r.get(1)?,
                actor: r.get(2)?,
                event_type: r.get(3)?,
                device_id: r.get(4)?,
                remote_ip: r.get(5)?,
                details: r.get(6)?,
                prev_hash: if ph.is_empty() { None } else { Some(ph) },
                entry_hash: if eh.is_empty() { None } else { Some(eh) },
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    /// Walk all hash-chained audit rows in ascending order and verify cryptographic integrity.
    pub fn verify_audit_chain(&self) -> Result<AuditChainReport> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, timestamp, actor, event_type, device_id, remote_ip, details, prev_hash, entry_hash
             FROM audit_logs ORDER BY id ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, Option<String>>(5)?,
                r.get::<_, String>(6)?,
                r.get::<_, String>(7).unwrap_or_default(),
                r.get::<_, String>(8).unwrap_or_default(),
            ))
        })?;

        let mut total = 0usize;
        let mut chained = 0usize;
        let mut expected_prev: Option<String> = None;
        let mut first_broken: Option<i64> = None;
        let mut head: Option<String> = None;

        for row in rows {
            let (id, ts, actor, ev, dev_id, ip, details, prev_h, entry_h) = row?;
            total += 1;
            if entry_h.is_empty() {
                // Legacy pre-chain row
                continue;
            }
            chained += 1;
            if let Some(ref exp_prev) = expected_prev {
                if &prev_h != exp_prev && first_broken.is_none() {
                    first_broken = Some(id);
                }
            }
            let recomputed = Self::compute_audit_hash(
                &prev_h,
                &ts,
                &actor,
                &ev,
                dev_id.as_deref(),
                ip.as_deref(),
                &details,
            );
            if recomputed != entry_h && first_broken.is_none() {
                first_broken = Some(id);
            }
            expected_prev = Some(entry_h.clone());
            head = Some(entry_h);
        }

        Ok(AuditChainReport {
            valid: first_broken.is_none(),
            total_entries: total,
            chained_entries: chained,
            first_broken_id: first_broken,
            head_hash: head,
        })
    }

    #[allow(clippy::too_many_arguments)]
    pub fn create_api_token(
        &self,
        id: &str,
        name: &str,
        token_hash: &str,
        role: kestrel_proto::UserRole,
        allowed_groups: &[String],
        scopes: &[String],
        created_by: &str,
        expires_at: Option<&str>,
    ) -> Result<ApiTokenRecord> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO api_tokens (id, name, token_hash, role, allowed_groups_json, scopes_json, created_by, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id,
                name,
                token_hash,
                role.as_str(),
                serde_json::to_string(allowed_groups).unwrap_or_else(|_| "[]".into()),
                serde_json::to_string(scopes).unwrap_or_else(|_| "[]".into()),
                created_by,
                now,
                expires_at,
            ],
        )?;
        Ok(ApiTokenRecord {
            id: id.to_string(),
            name: name.to_string(),
            role,
            allowed_groups: allowed_groups.to_vec(),
            scopes: scopes.to_vec(),
            created_by: created_by.to_string(),
            created_at: now,
            expires_at: expires_at.map(|s| s.to_string()),
            last_used_at: None,
        })
    }

    pub fn list_api_tokens(&self) -> Result<Vec<ApiTokenRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, role, allowed_groups_json, scopes_json, created_by, created_at, expires_at, last_used_at
             FROM api_tokens ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map([], |r| {
            let role_s: String = r.get(2)?;
            let groups_s: String = r.get(3)?;
            let scopes_s: String = r.get(4)?;
            Ok(ApiTokenRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                role: kestrel_proto::UserRole::parse(&role_s).unwrap_or(kestrel_proto::UserRole::Viewer),
                allowed_groups: serde_json::from_str(&groups_s).unwrap_or_default(),
                scopes: serde_json::from_str(&scopes_s).unwrap_or_default(),
                created_by: r.get(5)?,
                created_at: r.get(6)?,
                expires_at: r.get(7)?,
                last_used_at: r.get(8)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn lookup_api_token(&self, token_hash: &str) -> Result<Option<ApiTokenRecord>> {
        let conn = self.conn.lock().unwrap();
        let rec = conn
            .query_row(
                "SELECT id, name, role, allowed_groups_json, scopes_json, created_by, created_at, expires_at, last_used_at
                 FROM api_tokens WHERE token_hash = ?1",
                params![token_hash],
                |r| {
                    let role_s: String = r.get(2)?;
                    let groups_s: String = r.get(3)?;
                    let scopes_s: String = r.get(4)?;
                    Ok(ApiTokenRecord {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        role: kestrel_proto::UserRole::parse(&role_s)
                            .unwrap_or(kestrel_proto::UserRole::Viewer),
                        allowed_groups: serde_json::from_str(&groups_s).unwrap_or_default(),
                        scopes: serde_json::from_str(&scopes_s).unwrap_or_default(),
                        created_by: r.get(5)?,
                        created_at: r.get(6)?,
                        expires_at: r.get(7)?,
                        last_used_at: r.get(8)?,
                    })
                },
            )
            .optional()?;
        if let Some(ref r) = rec {
            if let Some(ref exp) = r.expires_at {
                if let Ok(dt) = chrono::DateTime::parse_from_rfc3339(exp) {
                    if dt.with_timezone(&Utc) <= Utc::now() {
                        return Ok(None);
                    }
                }
            }
            let _ = conn.execute(
                "UPDATE api_tokens SET last_used_at = ?1 WHERE id = ?2",
                params![Utc::now().to_rfc3339(), r.id],
            );
        }
        Ok(rec)
    }

    pub fn revoke_api_token(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute("DELETE FROM api_tokens WHERE id = ?1", params![id])?;
        Ok(n > 0)
    }

    pub fn create_approval_request(&self, rec: &ApprovalRequestRecord) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO approval_requests (id, requester, action, device_id, device_name, payload_json, reason, status, created_at, decided_by, decided_at, result_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                rec.id,
                rec.requester,
                rec.action,
                rec.device_id,
                rec.device_name,
                rec.payload_json,
                rec.reason,
                rec.status,
                rec.created_at,
                rec.decided_by,
                rec.decided_at,
                rec.result_json,
            ],
        )?;
        Ok(())
    }

    pub fn list_approval_requests(&self, limit: usize) -> Result<Vec<ApprovalRequestRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, requester, action, device_id, device_name, payload_json, reason, status, created_at, decided_by, decided_at, result_json
             FROM approval_requests ORDER BY created_at DESC LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok(ApprovalRequestRecord {
                id: r.get(0)?,
                requester: r.get(1)?,
                action: r.get(2)?,
                device_id: r.get(3)?,
                device_name: r.get(4)?,
                payload_json: r.get(5)?,
                reason: r.get(6)?,
                status: r.get(7)?,
                created_at: r.get(8)?,
                decided_by: r.get(9)?,
                decided_at: r.get(10)?,
                result_json: r.get(11)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_approval_request(&self, id: &str) -> Result<Option<ApprovalRequestRecord>> {
        let conn = self.conn.lock().unwrap();
        conn.query_row(
            "SELECT id, requester, action, device_id, device_name, payload_json, reason, status, created_at, decided_by, decided_at, result_json
             FROM approval_requests WHERE id = ?1",
            params![id],
            |r| {
                Ok(ApprovalRequestRecord {
                    id: r.get(0)?,
                    requester: r.get(1)?,
                    action: r.get(2)?,
                    device_id: r.get(3)?,
                    device_name: r.get(4)?,
                    payload_json: r.get(5)?,
                    reason: r.get(6)?,
                    status: r.get(7)?,
                    created_at: r.get(8)?,
                    decided_by: r.get(9)?,
                    decided_at: r.get(10)?,
                    result_json: r.get(11)?,
                })
            },
        )
        .optional()
        .map_err(Into::into)
    }

    pub fn update_approval_decision(
        &self,
        id: &str,
        status: &str,
        decided_by: &str,
        result_json: Option<&str>,
    ) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "UPDATE approval_requests SET status = ?1, decided_by = ?2, decided_at = ?3, result_json = ?4
             WHERE id = ?5",
            params![status, decided_by, Utc::now().to_rfc3339(), result_json, id],
        )?;
        Ok(n > 0)
    }

    pub fn save_passkey(
        &self,
        credential_id: &str,
        username: &str,
        label: &str,
        public_key_b64: &str,
    ) -> Result<PasskeyRecord> {
        let now = Utc::now().to_rfc3339();
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO passkeys (credential_id, username, label, public_key_b64, sign_count, created_at)
             VALUES (?1, ?2, ?3, ?4, 0, ?5)",
            params![credential_id, username, label, public_key_b64, now],
        )?;
        Ok(PasskeyRecord {
            credential_id: credential_id.to_string(),
            username: username.to_string(),
            label: label.to_string(),
            created_at: now,
        })
    }

    pub fn list_passkeys_for_user(&self, username: &str) -> Result<Vec<PasskeyRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT credential_id, username, label, created_at FROM passkeys WHERE username = ?1 ORDER BY created_at DESC",
        )?;
        let rows = stmt.query_map(params![username], |r| {
            Ok(PasskeyRecord {
                credential_id: r.get(0)?,
                username: r.get(1)?,
                label: r.get(2)?,
                created_at: r.get(3)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn delete_passkey(&self, username: &str, credential_id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let n = conn.execute(
            "DELETE FROM passkeys WHERE username = ?1 AND credential_id = ?2",
            params![username, credential_id],
        )?;
        Ok(n > 0)
    }

    pub fn save_auth_session(&self, s: &StoredAuthSession) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT OR REPLACE INTO auth_sessions
             (token_hash, session_id, username, ip, user_agent, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                s.token_hash,
                s.session_id,
                s.username,
                s.ip,
                s.user_agent,
                s.created_at,
                s.expires_at,
            ],
        )?;
        Ok(())
    }

    pub fn load_valid_auth_sessions(&self) -> Result<Vec<StoredAuthSession>> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        let _ = conn.execute("DELETE FROM auth_sessions WHERE expires_at <= ?1", params![now]);
        let mut stmt = conn.prepare(
            "SELECT token_hash, session_id, username, ip, user_agent, created_at, expires_at
             FROM auth_sessions",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(StoredAuthSession {
                token_hash: r.get(0)?,
                session_id: r.get(1)?,
                username: r.get(2)?,
                ip: r.get(3)?,
                user_agent: r.get(4)?,
                created_at: r.get(5)?,
                expires_at: r.get(6)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn delete_auth_session_by_hash(&self, token_hash: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM auth_sessions WHERE token_hash = ?1",
            params![token_hash],
        )?;
        Ok(())
    }

    pub fn delete_auth_session_by_id(&self, username: &str, session_id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "DELETE FROM auth_sessions WHERE username = ?1 AND session_id = ?2",
            params![username, session_id],
        )?;
        Ok(())
    }

    pub fn delete_other_auth_sessions(
        &self,
        username: &str,
        keep_token_hash: Option<&str>,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        match keep_token_hash {
            Some(kh) => {
                conn.execute(
                    "DELETE FROM auth_sessions WHERE username = ?1 AND token_hash != ?2",
                    params![username, kh],
                )?;
            }
            None => {
                conn.execute(
                    "DELETE FROM auth_sessions WHERE username = ?1",
                    params![username],
                )?;
            }
        }
        Ok(())
    }

    pub fn save_trusted_2fa(
        &self,
        token_hash: &str,
        username: &str,
        label: &str,
        expires_at: &str,
    ) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        let _ = conn.execute(
            "DELETE FROM trusted_2fa_devices WHERE expires_at <= ?1",
            params![now],
        );
        conn.execute(
            "INSERT OR REPLACE INTO trusted_2fa_devices
             (token_hash, username, label, created_at, expires_at)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![token_hash, username, label, now, expires_at],
        )?;
        Ok(())
    }

    pub fn has_valid_trusted_2fa(&self, token_hash: &str, username: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let now = Utc::now().to_rfc3339();
        let found: Option<String> = conn
            .query_row(
                "SELECT expires_at FROM trusted_2fa_devices WHERE token_hash = ?1 AND username = ?2",
                params![token_hash, username],
                |r| r.get(0),
            )
            .optional()?;
        match found {
            Some(exp) if exp > now => Ok(true),
            Some(_) => {
                let _ = conn.execute(
                    "DELETE FROM trusted_2fa_devices WHERE token_hash = ?1",
                    params![token_hash],
                );
                Ok(false)
            }
            None => Ok(false),
        }
    }

    pub fn delete_trusted_2fa_for_user(&self, username: &str) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        let count = conn.execute(
            "DELETE FROM trusted_2fa_devices WHERE username = ?1",
            params![username],
        )?;
        Ok(count)
    }

    fn seed_default_scripts_once(&self) -> Result<()> {
        if self.get_setting("rmm_scripts_seeded_v1")?.is_some() {
            return Ok(());
        }
        let existing = self.list_saved_scripts()?;
        if existing.is_empty() {
            let now = Utc::now().to_rfc3339();
            let defaults = [
                (
                    "preset_win_disk_usage",
                    "Windows Disk & Network Check",
                    "Shows free/used drive space, active IPv4 addresses, and internet reachability.",
                    "powershell",
                    "windows",
                    "Get-PSDrive -PSProvider FileSystem | Select-Object Name, @{N='UsedGB';E={[math]::Round($_.Used/1GB,1)}}, @{N='FreeGB';E={[math]::Round($_.Free/1GB,1)}} | Format-Table -AutoSize; Get-NetIPAddress -AddressFamily IPv4 | Where-Object {$_.IPAddress -notlike '127.*' -and $_.IPAddress -notlike '169.254.*'} | Select-Object InterfaceAlias, IPAddress | Format-Table -AutoSize",
                ),
                (
                    "preset_win_temp_clean",
                    "Windows Temp & DNS Cleanup",
                    "Clears stale temp files and flushes Windows DNS resolver cache.",
                    "powershell",
                    "windows",
                    "ipconfig /flushdns; $before = (Get-ChildItem $env:TEMP -Recurse -ErrorAction SilentlyContinue | Measure-Object -Property Length -Sum).Sum; Remove-Item \"$env:TEMP\\*\" -Recurse -Force -ErrorAction SilentlyContinue; Write-Host \"Cleaned TEMP (~$([math]::Round($before/1MB,1)) MB reclaimed) and flushed DNS.\"",
                ),
                (
                    "preset_unix_health",
                    "Linux / macOS Disk & Uptime",
                    "Prints uptime, mounted disk usage, and top 10 memory-consuming processes.",
                    "bash",
                    "unix",
                    "uptime; echo '--- Disks ---'; df -h; echo '--- Top Memory ---'; ps aux | sort -rk 4 | head -n 11",
                ),
                (
                    "preset_unix_network",
                    "Linux / macOS Network & DNS Check",
                    "Shows active network interfaces and verifies external connectivity.",
                    "bash",
                    "unix",
                    "(ip -brief addr 2>/dev/null || ifconfig | grep 'inet '); ping -c 2 cloudflare.com",
                ),
            ];
            for (id, name, desc, shell, os_target, body) in defaults {
                let _ = self.upsert_saved_script(&SavedScriptRecord {
                    id: id.into(),
                    name: name.into(),
                    description: desc.into(),
                    shell: shell.into(),
                    os_target: os_target.into(),
                    body: body.into(),
                    created_at: now.clone(),
                    updated_at: now.clone(),
                });
            }
        }
        let _ = self.set_setting("rmm_scripts_seeded_v1", "1");
        Ok(())
    }

    pub fn list_saved_scripts(&self) -> Result<Vec<SavedScriptRecord>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT id, name, description, shell, os_target, body, created_at, updated_at
             FROM saved_scripts ORDER BY name COLLATE NOCASE ASC",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(SavedScriptRecord {
                id: r.get(0)?,
                name: r.get(1)?,
                description: r.get(2)?,
                shell: r.get(3)?,
                os_target: r.get(4)?,
                body: r.get(5)?,
                created_at: r.get(6)?,
                updated_at: r.get(7)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }

    pub fn get_saved_script(&self, id: &str) -> Result<Option<SavedScriptRecord>> {
        let conn = self.conn.lock().unwrap();
        let rec = conn
            .query_row(
                "SELECT id, name, description, shell, os_target, body, created_at, updated_at
                 FROM saved_scripts WHERE id = ?1",
                params![id],
                |r| {
                    Ok(SavedScriptRecord {
                        id: r.get(0)?,
                        name: r.get(1)?,
                        description: r.get(2)?,
                        shell: r.get(3)?,
                        os_target: r.get(4)?,
                        body: r.get(5)?,
                        created_at: r.get(6)?,
                        updated_at: r.get(7)?,
                    })
                },
            )
            .optional()?;
        Ok(rec)
    }

    pub fn upsert_saved_script(&self, rec: &SavedScriptRecord) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO saved_scripts (id, name, description, shell, os_target, body, created_at, updated_at)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
             ON CONFLICT(id) DO UPDATE SET
                name = excluded.name,
                description = excluded.description,
                shell = excluded.shell,
                os_target = excluded.os_target,
                body = excluded.body,
                updated_at = excluded.updated_at",
            params![
                rec.id,
                rec.name,
                rec.description,
                rec.shell,
                rec.os_target,
                rec.body,
                rec.created_at,
                rec.updated_at,
            ],
        )?;
        Ok(())
    }

    pub fn delete_saved_script(&self, id: &str) -> Result<bool> {
        let conn = self.conn.lock().unwrap();
        let rows = conn.execute("DELETE FROM saved_scripts WHERE id = ?1", params![id])?;
        Ok(rows > 0)
    }

    pub fn upsert_patch_cache(&self, rec: &StoredPatchCache) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute(
            "INSERT INTO device_patch_cache (device_id, checked_at, pending_count, security_count, reboot_required, report_json)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(device_id) DO UPDATE SET
                checked_at = excluded.checked_at,
                pending_count = excluded.pending_count,
                security_count = excluded.security_count,
                reboot_required = excluded.reboot_required,
                report_json = excluded.report_json",
            params![
                rec.device_id,
                rec.checked_at,
                rec.pending_count,
                rec.security_count,
                if rec.reboot_required { 1 } else { 0 },
                rec.report_json,
            ],
        )?;
        Ok(())
    }

    pub fn list_patch_caches(&self) -> Result<Vec<StoredPatchCache>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT device_id, checked_at, pending_count, security_count, reboot_required, report_json
             FROM device_patch_cache",
        )?;
        let rows = stmt.query_map([], |r| {
            Ok(StoredPatchCache {
                device_id: r.get(0)?,
                checked_at: r.get(1)?,
                pending_count: r.get(2)?,
                security_count: r.get(3)?,
                reboot_required: r.get::<_, i64>(4)? != 0,
                report_json: r.get(5)?,
            })
        })?;
        let mut out = Vec::new();
        for r in rows {
            out.push(r?);
        }
        Ok(out)
    }
}
