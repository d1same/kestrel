use argon2::{
    password_hash::{rand_core::OsRng, PasswordHash, PasswordHasher, PasswordVerifier, SaltString},
    Argon2,
};
use chrono::{DateTime, Duration, Utc};
use dashmap::DashMap;
use rand::Rng;

#[derive(Debug, Clone)]
pub struct AuthSession {
    pub token: String,
    pub username: String,
    pub ephemeral: bool,
    pub expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct QrLoginChallenge {
    pub challenge_id: String,
    pub poll_secret: String,
    pub expires_at: DateTime<Utc>,
    pub approved_token: Option<String>,
    pub approved_by: Option<String>,
}

pub struct AuthManager {
    sessions: DashMap<String, AuthSession>,
    qr_challenges: DashMap<String, QrLoginChallenge>,
}

impl AuthManager {
    pub fn new() -> Self {
        Self {
            sessions: DashMap::new(),
            qr_challenges: DashMap::new(),
        }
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

    pub fn create_session(&self, username: &str, ephemeral: bool) -> AuthSession {
        let token = Self::random_token(32);
        let ttl = if ephemeral {
            Duration::minutes(30)
        } else {
            Duration::hours(24)
        };
        let session = AuthSession {
            token: token.clone(),
            username: username.to_string(),
            ephemeral,
            expires_at: Utc::now() + ttl,
        };
        self.sessions.insert(token, session.clone());
        session
    }

    pub fn validate_token(&self, token: &str) -> Option<AuthSession> {
        let entry = self.sessions.get(token)?;
        if entry.expires_at < Utc::now() {
            drop(entry);
            self.sessions.remove(token);
            return None;
        }
        Some(entry.clone())
    }

    pub fn revoke_token(&self, token: &str) {
        self.sessions.remove(token);
    }

    /// Create a QR-Code login challenge for a public/untrusted computer.
    pub fn create_qr_challenge(&self) -> QrLoginChallenge {
        let challenge_id = format!("qr_{}", Self::random_token(12));
        let poll_secret = Self::random_token(16);
        let now = Utc::now();
        let ch = QrLoginChallenge {
            challenge_id: challenge_id.clone(),
            poll_secret,
            expires_at: now + Duration::minutes(3),
            approved_token: None,
            approved_by: None,
        };
        self.qr_challenges.insert(challenge_id, ch.clone());
        ch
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
        let ephemeral_sess = self.create_session(approver, true);
        entry.approved_token = Some(ephemeral_sess.token);
        entry.approved_by = Some(approver.to_string());
        Ok(())
    }

    /// Poll a QR challenge from the public browser. Consumes the token once delivered.
    pub fn poll_qr_challenge(
        &self,
        challenge_id: &str,
        poll_secret: &str,
    ) -> Result<Option<(String, String)>, String> {
        let entry = self
            .qr_challenges
            .get(challenge_id)
            .ok_or_else(|| "expired".to_string())?;
        if entry.poll_secret != poll_secret {
            return Err("forbidden".into());
        }
        if entry.expires_at < Utc::now() {
            drop(entry);
            self.qr_challenges.remove(challenge_id);
            return Err("expired".into());
        }
        if let (Some(tok), Some(user)) = (entry.approved_token.clone(), entry.approved_by.clone()) {
            drop(entry);
            self.qr_challenges.remove(challenge_id);
            return Ok(Some((tok, user)));
        }
        Ok(None)
    }
}
