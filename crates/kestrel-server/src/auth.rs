use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use chrono::{DateTime, Duration, Utc};
use dashmap::DashMap;
use kestrel_crypto::constant_time_str_eq;
use rand::Rng;
use serde::Serialize;
use std::sync::Arc;
use tokio::sync::watch;

const MAX_QR_CHALLENGES: usize = 256;
const MAX_RATE_ENTRIES: usize = 4096;
const MAX_AUTH_SESSIONS: usize = 1024;

#[derive(Debug, Clone)]
pub struct AuthSession {
    pub session_id: String,
    pub token: String,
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
pub struct QrLoginChallenge {
    pub challenge_id: String,
    pub poll_secret: String,
    pub ip: String,
    pub user_agent: String,
    pub expires_at: DateTime<Utc>,
    pub approved_token: Option<String>,
    pub approved_by: Option<String>,
}

#[derive(Debug, Clone)]
struct RateBucket {
    count: u32,
    window_start: DateTime<Utc>,
    window_secs: i64,
}

pub struct AuthManager {
    sessions: DashMap<String, AuthSession>,
    qr_challenges: DashMap<String, QrLoginChallenge>,
    pending_totp: DashMap<String, (String, DateTime<Utc>)>,
    rate_limits: DashMap<String, RateBucket>,
    dummy_hash: String,
}

impl AuthManager {
    pub fn new() -> Self {
        let dummy_hash = Self::hash_password("kestrel_dummy_timing_guard_secret_v1")
            .unwrap_or_else(|_| "$argon2id$v=19$m=19456,t=2,p=1$AAAAAAAAAAAAAAAAAAAAAA$AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into());
        Self {
            sessions: DashMap::new(),
            qr_challenges: DashMap::new(),
            pending_totp: DashMap::new(),
            rate_limits: DashMap::new(),
            dummy_hash,
        }
    }

    pub fn dummy_hash(&self) -> &str {
        &self.dummy_hash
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

    /// Sliding-window rate limiter keyed by bucket (e.g. `login:<ip>` or `qr:<ip>`).
    /// Returns `true` if allowed, `false` if rate limit exceeded.
    pub fn check_rate_limit(&self, key: &str, max_hits: u32, window_secs: i64) -> bool {
        let now = Utc::now();
        let window = Duration::seconds(window_secs);
        if self.rate_limits.len() >= MAX_RATE_ENTRIES && !self.rate_limits.contains_key(key) {
            let stale: Vec<String> = self
                .rate_limits
                .iter()
                .filter(|e| now - e.value().window_start > Duration::seconds(e.value().window_secs))
                .map(|e| e.key().clone())
                .collect();
            for k in stale {
                self.rate_limits.remove(&k);
            }
            // Still at capacity under unique-key flood: evict oldest 10% to keep RAM strictly bounded
            if self.rate_limits.len() >= MAX_RATE_ENTRIES {
                let mut entries: Vec<(String, DateTime<Utc>)> = self
                    .rate_limits
                    .iter()
                    .map(|e| (e.key().clone(), e.value().window_start))
                    .collect();
                entries.sort_by_key(|(_, ts)| *ts);
                for (k, _) in entries.into_iter().take(MAX_RATE_ENTRIES / 10) {
                    self.rate_limits.remove(&k);
                }
            }
        }
        let mut entry = self.rate_limits.entry(key.to_string()).or_insert(RateBucket {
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
        self.pending_totp.insert(
            username.to_string(),
            (secret, Utc::now() + Duration::minutes(10)),
        );
    }

    pub fn take_pending_totp(&self, username: &str) -> Option<String> {
        let (_, (sec, exp)) = self.pending_totp.remove(username)?;
        if exp > Utc::now() {
            Some(sec)
        } else {
            None
        }
    }

    pub fn create_session(
        &self,
        username: &str,
        ephemeral: bool,
        ip: String,
        user_agent: String,
    ) -> AuthSession {
        let now = Utc::now();
        // Prune expired sessions and cap active sessions to prevent unbounded RAM growth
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
        let token = Self::random_token(32);
        let session_id = format!("sid_{}", Self::random_token(8));
        let ttl = if ephemeral {
            Duration::minutes(30)
        } else {
            Duration::hours(24)
        };
        let (revoked_tx, _) = watch::channel(false);
        let session = AuthSession {
            session_id,
            token: token.clone(),
            username: username.to_string(),
            ephemeral,
            ip,
            user_agent,
            created_at: now,
            expires_at: now + ttl,
            revoked_tx: Arc::new(revoked_tx),
        };
        self.sessions.insert(token, session.clone());
        session
    }

    pub fn validate_token(&self, token: &str) -> Option<AuthSession> {
        let entry = self.sessions.get(token)?;
        if entry.expires_at < Utc::now() {
            drop(entry);
            if let Some((_, sess)) = self.sessions.remove(token) {
                let _ = sess.revoked_tx.send(true);
            }
            return None;
        }
        Some(entry.clone())
    }

    pub fn revoke_token(&self, token: &str) {
        if let Some((_, sess)) = self.sessions.remove(token) {
            let _ = sess.revoked_tx.send(true);
        }
    }

    pub fn list_sessions(&self, username: &str, current_token: Option<&str>) -> Vec<AuthSessionView> {
        let now = Utc::now();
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
                    is_current: current_token.map(|t| t == s.token).unwrap_or(false),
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
        if let Some(tok) = target {
            if let Some((_, sess)) = self.sessions.remove(&tok) {
                let _ = sess.revoked_tx.send(true);
                return true;
            }
        }
        false
    }

    pub fn revoke_other_sessions(&self, username: &str, keep_token: Option<&str>) -> usize {
        let keys: Vec<String> = self
            .sessions
            .iter()
            .filter(|e| {
                e.value().username == username
                    && keep_token.map(|t| t != e.value().token).unwrap_or(true)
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

    /// Create a bounded QR-Code login challenge for a public/untrusted computer.
    pub fn create_qr_challenge(&self, ip: String, user_agent: String) -> Option<QrLoginChallenge> {
        let now = Utc::now();
        // Prune expired challenges first to prevent unbounded memory growth
        let expired: Vec<String> = self
            .qr_challenges
            .iter()
            .filter(|e| e.value().expires_at < now)
            .map(|e| e.key().clone())
            .collect();
        for k in expired {
            self.qr_challenges.remove(&k);
        }
        if self.qr_challenges.len() >= MAX_QR_CHALLENGES {
            return None;
        }
        let challenge_id = format!("qr_{}", Self::random_token(12));
        let poll_secret = Self::random_token(16);
        let ch = QrLoginChallenge {
            challenge_id: challenge_id.clone(),
            poll_secret,
            ip,
            user_agent,
            expires_at: now + Duration::minutes(3),
            approved_token: None,
            approved_by: None,
        };
        self.qr_challenges.insert(challenge_id, ch.clone());
        Some(ch)
    }

    /// Approve a QR challenge from an already-authenticated trusted device (e.g. Android phone).
    pub fn approve_qr_challenge(&self, challenge_id: &str, approver: &str) -> Result<(), String> {
        let mut entry = self
            .qr_challenges
            .get_mut(challenge_id)
            .ok_or_else(|| "QR challenge not found or expired".to_string())?;
        if entry.expires_at < Utc::now() {
            drop(entry);
            self.qr_challenges.remove(challenge_id);
            return Err("QR challenge expired".into());
        }
        if entry.approved_token.is_some() {
            return Err("QR challenge already approved".into());
        }
        let ip = entry.ip.clone();
        let ua = entry.user_agent.clone();
        let ephemeral_sess = self.create_session(approver, true, ip, ua);
        entry.approved_token = Some(ephemeral_sess.token);
        entry.approved_by = Some(approver.to_string());
        Ok(())
    }

    /// Poll a QR challenge from the public browser. Atomically consumes the token once delivered.
    pub fn poll_qr_challenge(
        &self,
        challenge_id: &str,
        poll_secret: &str,
    ) -> Result<Option<(String, String)>, String> {
        let mut entry = self
            .qr_challenges
            .get_mut(challenge_id)
            .ok_or_else(|| "expired".to_string())?;
        if !constant_time_str_eq(&entry.poll_secret, poll_secret) {
            return Err("forbidden".into());
        }
        if entry.expires_at < Utc::now() {
            drop(entry);
            self.qr_challenges.remove(challenge_id);
            return Err("expired".into());
        }
        if entry.approved_token.is_some() {
            let tok = entry.approved_token.take();
            let user = entry.approved_by.take();
            drop(entry);
            self.qr_challenges.remove(challenge_id);
            if let (Some(t), Some(u)) = (tok, user) {
                return Ok(Some((t, u)));
            }
            return Err("expired".into());
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_poll_consumes_token_atomically_once_and_revoke_signals_watchers() {
        let mgr = AuthManager::new();
        let ch = mgr
            .create_qr_challenge("192.0.2.10".into(), "TestBrowser".into())
            .expect("create qr");
        mgr.approve_qr_challenge(&ch.challenge_id, "admin").expect("approve");
        let first = mgr
            .poll_qr_challenge(&ch.challenge_id, &ch.poll_secret)
            .expect("first poll");
        assert!(first.is_some());
        let (tok, _) = first.unwrap();
        // Second poll must fail (never hand out token twice)
        assert!(mgr.poll_qr_challenge(&ch.challenge_id, &ch.poll_secret).is_err());

        // Active session watcher is signaled immediately on revoke
        let sess = mgr.validate_token(&tok).expect("valid token");
        let rx = sess.revoked_tx.subscribe();
        assert!(!*rx.borrow());
        assert!(mgr.revoke_session_by_id("admin", &sess.session_id));
        assert!(*rx.borrow());
        assert!(mgr.validate_token(&tok).is_none());
    }
}
