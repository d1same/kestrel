use crate::db::StoredAuthSession;
use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use chrono::{DateTime, Duration, Utc};
use dashmap::DashMap;
use rand::Rng;
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::sync::Arc;
use tokio::sync::watch;

const MAX_RATE_ENTRIES: usize = 4096;
const MAX_AUTH_SESSIONS: usize = 1024;

#[derive(Debug, Clone)]
pub struct AuthSession {
    pub session_id: String,
    pub token_hash: String,
    pub username: String,
    pub ephemeral: bool,
    pub ip: String,
    pub user_agent: String,
    pub created_at: DateTime<Utc>,
    pub expires_at: DateTime<Utc>,
    pub revoked_tx: Arc<watch::Sender<bool>>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AuthSessionView {
    pub session_id: String,
    pub username: String,
    pub ephemeral: bool,
    pub ip: String,
    pub user_agent: String,
    pub created_at: String,
    pub expires_at: String,
    pub is_current: bool,
}

#[derive(Debug, Clone)]
struct RateBucket {
    count: u32,
    window_start: DateTime<Utc>,
    window_secs: i64,
}

pub struct AuthManager {
    sessions: DashMap<String, AuthSession>,
    pending_totp: DashMap<String, (String, DateTime<Utc>)>,
    /// Dedicated rate-limit map for sensitive authentication lockouts (login/TOTP/setup)
    /// so high-volume public IP buckets (e.g. manifest.json) can NEVER evict active account lockouts.
    auth_rate_limits: DashMap<String, RateBucket>,
    ip_rate_limits: DashMap<String, RateBucket>,
    dummy_hash: String,
}

impl AuthManager {
    pub fn new() -> Self {
        let dummy_hash = Self::hash_password("kestrel_dummy_timing_guard_secret_v1")
            .unwrap_or_else(|_| "$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into());
        Self {
            sessions: DashMap::new(),
            pending_totp: DashMap::new(),
            auth_rate_limits: DashMap::new(),
            ip_rate_limits: DashMap::new(),
            dummy_hash,
        }
    }

    pub fn dummy_hash(&self) -> &str {
        &self.dummy_hash
    }

    pub fn hash_token(token: &str) -> String {
        hex::encode(Sha256::digest(token.as_bytes()))
    }

    pub fn hash_password(password: &str) -> Result<String, String> {
        let salt = SaltString::generate(&mut OsRng);
        Argon2::default()
            .hash_password(password.as_bytes(), &salt)
            .map(|h| h.to_string())
            .map_err(|e| e.to_string())
    }

    pub fn verify_password(password: &str, hash: &str) -> bool {
        let Ok(parsed) = PasswordHash::new(hash) else {
            return false;
        };
        Argon2::default()
            .verify_password(password.as_bytes(), &parsed)
            .is_ok()
    }

    pub fn random_token(bytes_len: usize) -> String {
        let mut buf = vec![0u8; bytes_len];
        rand::thread_rng().fill(&mut buf[..]);
        hex::encode(buf)
    }

    /// Sliding-window rate limiter keyed by bucket (e.g. `login:<ip>`, `totp:<user>`).
    /// Returns `true` if allowed, `false` if rate limit exceeded.
    pub fn check_rate_limit(&self, key: &str, max_hits: u32, window_secs: i64) -> bool {
        let now = Utc::now();
        let window = Duration::seconds(window_secs);
        let is_auth_bucket = key.starts_with("login:")
            || key.starts_with("totp:")
            || key.starts_with("setup:")
            || key.starts_with("recovery:")
            || key.starts_with("pw_op:");
        let map = if is_auth_bucket {
            &self.auth_rate_limits
        } else {
            &self.ip_rate_limits
        };

        if map.len() >= MAX_RATE_ENTRIES && !map.contains_key(key) {
            let stale: Vec<String> = map
                .iter()
                .filter(|e| now - e.value().window_start > Duration::seconds(e.value().window_secs))
                .map(|e| e.key().clone())
                .collect();
            for k in stale {
                map.remove(&k);
            }
            if map.len() >= MAX_RATE_ENTRIES {
                if is_auth_bucket {
                    // Fail-closed for new auth buckets when all 4096 auth lockout slots are active,
                    // rather than evicting live account/TOTP lockouts.
                    return false;
                }
                let mut entries: Vec<(String, DateTime<Utc>)> = map
                    .iter()
                    .map(|e| (e.key().clone(), e.value().window_start))
                    .collect();
                entries.sort_by_key(|(_, ts)| *ts);
                for (k, _) in entries.into_iter().take(MAX_RATE_ENTRIES / 10) {
                    map.remove(&k);
                }
            }
        }
        let mut entry = map.entry(key.to_string()).or_insert(RateBucket {
            count: 0,
            window_start: now,
            window_secs,
        });
        entry.window_secs = window_secs;
        if now - entry.window_start > window {
            entry.count = 1;
            entry.window_start = now;
            true
        } else if entry.count >= max_hits {
            false
        } else {
            entry.count += 1;
            true
        }
    }

    pub fn store_pending_totp(&self, username: &str, secret: String) {
        let now = Utc::now();
        self.pending_totp.retain(|_, (_, exp)| *exp > now);
        self.pending_totp
            .insert(username.to_string(), (secret, now + Duration::minutes(10)));
    }

    pub fn take_pending_totp(&self, username: &str) -> Option<String> {
        let (_, (sec, exp)) = self.pending_totp.remove(username)?;
        if exp > Utc::now() {
            Some(sec)
        } else {
            None
        }
    }

    /// Restore persistent sessions loaded from SQLite on server startup so container updates/restarts
    /// never force remembered devices to re-authenticate.
    pub fn load_persisted_sessions(&self, stored: Vec<StoredAuthSession>) -> usize {
        let now = Utc::now();
        let mut loaded = 0usize;
        for s in stored {
            let Ok(created_at) = DateTime::parse_from_rfc3339(&s.created_at) else {
                continue;
            };
            let Ok(expires_at) = DateTime::parse_from_rfc3339(&s.expires_at) else {
                continue;
            };
            let expires_utc = expires_at.with_timezone(&Utc);
            if expires_utc <= now {
                continue;
            }
            let (revoked_tx, _) = watch::channel(false);
            let hash = s.token_hash.clone();
            self.sessions.insert(
                hash.clone(),
                AuthSession {
                    session_id: s.session_id,
                    token_hash: hash,
                    username: s.username,
                    ephemeral: false,
                    ip: s.ip,
                    user_agent: s.user_agent,
                    created_at: created_at.with_timezone(&Utc),
                    expires_at: expires_utc,
                    revoked_tx: Arc::new(revoked_tx),
                },
            );
            loaded += 1;
        }
        loaded
    }

    /// Create a new auth session and return `(raw_token, session)`.
    /// Remembered (`!ephemeral`) sessions live for 90 days (persisted by SHA-256 hash in SQLite);
    /// temporary (`ephemeral`) sessions live for 4 hours in RAM only.
    pub fn create_session(
        &self,
        username: &str,
        ephemeral: bool,
        ip: String,
        user_agent: String,
    ) -> (String, AuthSession) {
        let now = Utc::now();
        let expired: Vec<String> = self
            .sessions
            .iter()
            .filter(|e| e.value().expires_at < now)
            .map(|e| e.key().clone())
            .collect();
        for k in expired {
            if let Some((_, sess)) = self.sessions.remove(&k) {
                let _ = sess.revoked_tx.send(true);
            }
        }
        if self.sessions.len() >= MAX_AUTH_SESSIONS {
            let mut oldest: Vec<(String, DateTime<Utc>)> = self
                .sessions
                .iter()
                .map(|e| (e.key().clone(), e.value().created_at))
                .collect();
            oldest.sort_by_key(|(_, ts)| *ts);
            for (k, _) in oldest.into_iter().take(self.sessions.len() - MAX_AUTH_SESSIONS + 1) {
                if let Some((_, sess)) = self.sessions.remove(&k) {
                    let _ = sess.revoked_tx.send(true);
                }
            }
        }
        let raw_token = Self::random_token(32);
        let token_hash = Self::hash_token(&raw_token);
        let session_id = format!("sid_{}", Self::random_token(8));
        let ttl = if ephemeral {
            Duration::hours(4)
        } else {
            Duration::days(90)
        };
        let (revoked_tx, _) = watch::channel(false);
        let session = AuthSession {
            session_id,
            token_hash: token_hash.clone(),
            username: username.to_string(),
            ephemeral,
            ip,
            user_agent,
            created_at: now,
            expires_at: now + ttl,
            revoked_tx: Arc::new(revoked_tx),
        };
        self.sessions.insert(token_hash, session.clone());
        (raw_token, session)
    }

    pub fn validate_token(&self, raw_token: &str) -> Option<AuthSession> {
        let token_hash = Self::hash_token(raw_token);
        let entry = self.sessions.get(&token_hash)?;
        if entry.expires_at < Utc::now() {
            drop(entry);
            if let Some((_, sess)) = self.sessions.remove(&token_hash) {
                let _ = sess.revoked_tx.send(true);
            }
            return None;
        }
        Some(entry.clone())
    }

    pub fn revoke_token(&self, raw_token: &str) {
        let token_hash = Self::hash_token(raw_token);
        if let Some((_, sess)) = self.sessions.remove(&token_hash) {
            let _ = sess.revoked_tx.send(true);
        }
    }

    pub fn list_sessions(&self, username: &str, current_token: Option<&str>) -> Vec<AuthSessionView> {
        let now = Utc::now();
        let current_hash = current_token.map(Self::hash_token);
        let mut expired_keys = Vec::new();
        let mut views = Vec::new();

        for entry in self.sessions.iter() {
            let s = entry.value();
            if s.expires_at < now {
                expired_keys.push(entry.key().clone());
                continue;
            }
            if s.username == username {
                views.push(AuthSessionView {
                    session_id: s.session_id.clone(),
                    username: s.username.clone(),
                    ephemeral: s.ephemeral,
                    ip: s.ip.clone(),
                    user_agent: s.user_agent.clone(),
                    created_at: s.created_at.to_rfc3339(),
                    expires_at: s.expires_at.to_rfc3339(),
                    is_current: current_hash
                        .as_deref()
                        .map(|h| h == s.token_hash)
                        .unwrap_or(false),
                });
            }
        }
        for k in expired_keys {
            if let Some((_, sess)) = self.sessions.remove(&k) {
                let _ = sess.revoked_tx.send(true);
            }
        }
        views.sort_by(|a, b| {
            b.is_current
                .cmp(&a.is_current)
                .then_with(|| b.created_at.cmp(&a.created_at))
        });
        views
    }

    pub fn revoke_session_by_id(&self, username: &str, session_id: &str) -> bool {
        let target = self
            .sessions
            .iter()
            .find(|e| e.value().username == username && e.value().session_id == session_id)
            .map(|e| e.key().clone());
        if let Some(hash) = target {
            if let Some((_, sess)) = self.sessions.remove(&hash) {
                let _ = sess.revoked_tx.send(true);
                return true;
            }
        }
        false
    }

    pub fn revoke_other_sessions(&self, username: &str, keep_token: Option<&str>) -> usize {
        let keep_hash = keep_token.map(Self::hash_token);
        let keys: Vec<String> = self
            .sessions
            .iter()
            .filter(|e| {
                e.value().username == username
                    && keep_hash
                        .as_deref()
                        .map(|h| h != e.value().token_hash)
                        .unwrap_or(true)
            })
            .map(|e| e.key().clone())
            .collect();
        let mut count = 0;
        for k in keys {
            if let Some((_, sess)) = self.sessions.remove(&k) {
                let _ = sess.revoked_tx.send(true);
                count += 1;
            }
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::Database;

    #[test]
    fn persistent_sessions_reload_across_restart_and_revoke_signals_watchers() {
        let db_path = std::env::temp_dir().join(format!(
            "kestrel_auth_persist_test_{}_{}.db",
            std::process::id(),
            rand::random::<u32>()
        ));
        let db = Database::open(&db_path).unwrap();

        let mgr1 = AuthManager::new();
        let (raw_tok, sess1) =
            mgr1.create_session("admin", false, "192.0.2.10".into(), "TestBrowser".into());
        db.save_auth_session(&StoredAuthSession {
            token_hash: sess1.token_hash.clone(),
            session_id: sess1.session_id.clone(),
            username: sess1.username.clone(),
            ip: sess1.ip.clone(),
            user_agent: sess1.user_agent.clone(),
            created_at: sess1.created_at.to_rfc3339(),
            expires_at: sess1.expires_at.to_rfc3339(),
        })
        .unwrap();

        // Simulate server restart: brand-new AuthManager reloads hashed session from SQLite
        let mgr2 = AuthManager::new();
        let reloaded = mgr2.load_persisted_sessions(db.load_valid_auth_sessions().unwrap());
        assert_eq!(reloaded, 1);

        let sess2 = mgr2.validate_token(&raw_tok).expect("reloaded token must validate");
        let rx = sess2.revoked_tx.subscribe();
        assert!(!*rx.borrow());
        assert!(mgr2.revoke_session_by_id("admin", &sess2.session_id));
        assert!(*rx.borrow());
        assert!(mgr2.validate_token(&raw_tok).is_none());

        // Trusted 2FA device token roundtrip + revoke
        let trust_raw = AuthManager::random_token(32);
        let trust_hash = AuthManager::hash_token(&trust_raw);
        let exp = (Utc::now() + Duration::days(90)).to_rfc3339();
        db.save_trusted_2fa(&trust_hash, "admin", "Workstation", &exp).unwrap();
        assert!(db.has_valid_trusted_2fa(&trust_hash, "admin").unwrap());
        assert!(!db.has_valid_trusted_2fa(&trust_hash, "other").unwrap());
        assert_eq!(db.delete_trusted_2fa_for_user("admin").unwrap(), 1);
        assert!(!db.has_valid_trusted_2fa(&trust_hash, "admin").unwrap());

        let _ = std::fs::remove_file(&db_path);
    }
}
