use aes_gcm::{
    aead::{Aead, KeyInit, Payload},
    Aes256Gcm, Nonce,
};
use base64::{engine::general_purpose::STANDARD as B64, Engine};
use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use kestrel_proto::Capabilities;
use rand::rngs::OsRng;
use rand::Rng;
use sha2::Sha256;
use thiserror::Error;
use x25519_dalek::{PublicKey as X25519Public, StaticSecret as X25519Secret};
use zeroize::Zeroize;

#[derive(Debug, Error)]
pub enum CryptoError {
    #[error("invalid key material: {0}")]
    InvalidKey(String),
    #[error("invalid signature")]
    InvalidSignature,
    #[error("encryption failed")]
    EncryptFailed,
    #[error("decryption failed or tampered ciphertext")]
    DecryptFailed,
    #[error("replay detected: sequence {got} <= last {last}")]
    ReplayDetected { got: u64, last: u64 },
}

/// Persistent or ephemeral Ed25519 device identity.
#[derive(Clone)]
pub struct DeviceIdentity {
    signing_key: SigningKey,
}

impl DeviceIdentity {
    pub fn generate() -> Self {
        let signing_key = SigningKey::generate(&mut OsRng);
        Self { signing_key }
    }

    pub fn from_secret_b64(b64: &str) -> Result<Self, CryptoError> {
        let bytes = B64
            .decode(b64)
            .map_err(|e| CryptoError::InvalidKey(e.to_string()))?;
        let arr: [u8; 32] = bytes
            .try_into()
            .map_err(|_| CryptoError::InvalidKey("expected 32-byte Ed25519 secret".into()))?;
        Ok(Self {
            signing_key: SigningKey::from_bytes(&arr),
        })
    }

    pub fn secret_b64(&self) -> String {
        B64.encode(self.signing_key.to_bytes())
    }

    pub fn public_key_bytes(&self) -> [u8; 32] {
        self.signing_key.verifying_key().to_bytes()
    }

    pub fn public_key_b64(&self) -> String {
        B64.encode(self.public_key_bytes())
    }

    /// Derive a short, collision-resistant cryptographic device ID from the Ed25519 public key.
    pub fn device_id(&self) -> String {
        let hash = blake3::hash(&self.public_key_bytes());
        let hex = hash.to_hex();
        format!("ksl_{}", &hex[..16])
    }

    pub fn sign(&self, message: &[u8]) -> Vec<u8> {
        self.signing_key.sign(message).to_bytes().to_vec()
    }

    pub fn sign_b64(&self, message: &[u8]) -> String {
        B64.encode(self.sign(message))
    }
}

pub fn derive_device_id_from_pub_b64(pub_b64: &str) -> Result<String, CryptoError> {
    let pub_bytes = B64
        .decode(pub_b64)
        .map_err(|e| CryptoError::InvalidKey(e.to_string()))?;
    let pub_arr: [u8; 32] = pub_bytes
        .try_into()
        .map_err(|_| CryptoError::InvalidKey("expected 32-byte Ed25519 pubkey".into()))?;
    let hash = blake3::hash(&pub_arr);
    let hex = hash.to_hex();
    Ok(format!("ksl_{}", &hex[..16]))
}

/// Constant-time comparison of two secret strings via fixed-length BLAKE3 digests.
pub fn constant_time_str_eq(a: &str, b: &str) -> bool {
    let ha = blake3::hash(a.as_bytes());
    let hb = blake3::hash(b.as_bytes());
    let mut diff = 0u8;
    for (x, y) in ha.as_bytes().iter().zip(hb.as_bytes().iter()) {
        diff |= x ^ y;
    }
    diff == 0 && a.len() == b.len()
}

pub fn verify_ed25519_b64(
    pub_b64: &str,
    message: &[u8],
    sig_b64: &str,
) -> Result<(), CryptoError> {
    let pub_bytes = B64
        .decode(pub_b64)
        .map_err(|e| CryptoError::InvalidKey(e.to_string()))?;
    let pub_arr: [u8; 32] = pub_bytes
        .try_into()
        .map_err(|_| CryptoError::InvalidKey("expected 32-byte Ed25519 pubkey".into()))?;
    let vk = VerifyingKey::from_bytes(&pub_arr)
        .map_err(|e| CryptoError::InvalidKey(e.to_string()))?;

    let sig_bytes = B64
        .decode(sig_b64)
        .map_err(|_| CryptoError::InvalidSignature)?;
    let sig_arr: [u8; 64] = sig_bytes
        .try_into()
        .map_err(|_| CryptoError::InvalidSignature)?;
    let sig = Signature::from_bytes(&sig_arr);

    vk.verify_strict(message, &sig)
        .map_err(|_| CryptoError::InvalidSignature)
}

/// Build the canonical handshake transcript bytes signed by the Host's Ed25519 identity key.
/// Both Rust and the TypeScript Web client build this exact byte string.
pub fn handshake_transcript(
    session_id: &str,
    client_eph_pub_b64: &str,
    host_eph_pub_b64: &str,
    granted_caps: Capabilities,
) -> Vec<u8> {
    format!(
        "kestrel-e2ee-v1|{}|{}|{}|{}",
        session_id,
        client_eph_pub_b64,
        host_eph_pub_b64,
        granted_caps.to_bitmask()
    )
    .into_bytes()
}

/// Ephemeral X25519 keypair for forward-secret session establishment.
pub struct EphemeralKeyPair {
    secret: X25519Secret,
    public: X25519Public,
}

impl EphemeralKeyPair {
    pub fn generate() -> Self {
        let secret = X25519Secret::random_from_rng(OsRng);
        let public = X25519Public::from(&secret);
        Self { secret, public }
    }

    pub fn public_b64(&self) -> String {
        B64.encode(self.public.as_bytes())
    }

    /// Derive directional AES-256-GCM session keys with peer's X25519 public key.
    /// `is_host = true` -> send uses `h2c`, recv uses `c2h`.
    /// `is_host = false` -> send uses `c2h`, recv uses `h2c`.
    pub fn derive_session(
        self,
        peer_pub_b64: &str,
        session_id: &str,
        is_host: bool,
    ) -> Result<SessionCipher, CryptoError> {
        let peer_bytes = B64
            .decode(peer_pub_b64)
            .map_err(|e| CryptoError::InvalidKey(e.to_string()))?;
        let peer_arr: [u8; 32] = peer_bytes
            .try_into()
            .map_err(|_| CryptoError::InvalidKey("expected 32-byte X25519 pubkey".into()))?;
        let peer_pub = X25519Public::from(peer_arr);

        let shared = self.secret.diffie_hellman(&peer_pub);
        if !shared.was_contributory() {
            return Err(CryptoError::InvalidKey(
                "low-order non-contributory X25519 public key rejected".into(),
            ));
        }
        let mut shared_bytes = *shared.as_bytes();

        let salt = format!("kestrel-session-v1:{}", session_id);
        let hk = Hkdf::<Sha256>::new(Some(salt.as_bytes()), &shared_bytes);

        let mut c2h_key = [0u8; 32];
        let mut h2c_key = [0u8; 32];
        let mut pairing_key = [0u8; 32];
        hk.expand(b"kestrel-c2h-aes256gcm", &mut c2h_key)
            .map_err(|_| CryptoError::EncryptFailed)?;
        hk.expand(b"kestrel-h2c-aes256gcm", &mut h2c_key)
            .map_err(|_| CryptoError::EncryptFailed)?;
        hk.expand(b"kestrel-pairing-v3-key", &mut pairing_key)
            .map_err(|_| CryptoError::EncryptFailed)?;

        shared_bytes.zeroize();

        let (send_key, recv_key, send_dir, recv_dir) = if is_host {
            (h2c_key, c2h_key, 0x02u8, 0x01u8)
        } else {
            (c2h_key, h2c_key, 0x01u8, 0x02u8)
        };

        let send_cipher = Aes256Gcm::new_from_slice(&send_key)
            .map_err(|_| CryptoError::EncryptFailed)?;
        let recv_cipher = Aes256Gcm::new_from_slice(&recv_key)
            .map_err(|_| CryptoError::DecryptFailed)?;

        c2h_key.zeroize();
        h2c_key.zeroize();

        Ok(SessionCipher {
            session_id: session_id.to_string(),
            send_cipher,
            recv_cipher,
            pairing_key,
            send_dir,
            recv_dir,
            send_seq: 0,
            last_recv_seq: 0,
            recv_window_bits: 0,
        })
    }
}

/// Authenticated, replay-protected E2EE session cipher with a 64-packet sliding replay window
/// (100% wire-compatible with TCP WebSockets while unlocking out-of-order P2P/WebRTC/QUIC frames).
/// Nonce format (12 bytes): [direction_byte, 0, 0, 0, seq_be_u64 (8 bytes)].
/// AAD format: `session_id_bytes || [channel_id]`.
pub struct SessionCipher {
    session_id: String,
    send_cipher: Aes256Gcm,
    recv_cipher: Aes256Gcm,
    pairing_key: [u8; 32],
    send_dir: u8,
    recv_dir: u8,
    send_seq: u64,
    last_recv_seq: u64,
    recv_window_bits: u64,
}

impl Drop for SessionCipher {
    fn drop(&mut self) {
        self.pairing_key.zeroize();
    }
}

impl SessionCipher {
    /// Compute a relay-blind E2EE Quick Support pairing proof bound to the X25519 session secret.
    /// Because the relay never sees `pairing_key`, offline brute-force of the 6-digit code is impossible.
    pub fn pairing_proof_v3(&self, device_id: &str, code: &str) -> String {
        let mut hasher = blake3::Hasher::new_keyed(&self.pairing_key);
        hasher.update(b"kestrel-pair-v3|");
        hasher.update(self.session_id.as_bytes());
        hasher.update(b"|");
        hasher.update(device_id.as_bytes());
        hasher.update(b"|");
        hasher.update(code.as_bytes());
        hasher.finalize().to_hex().to_string()
    }

    fn build_nonce(dir: u8, seq: u64) -> [u8; 12] {
        let mut nonce = [0u8; 12];
        nonce[0] = dir;
        nonce[4..12].copy_from_slice(&seq.to_be_bytes());
        nonce
    }

    fn build_aad(&self, channel: u8) -> Vec<u8> {
        let mut aad = Vec::with_capacity(self.session_id.len() + 1);
        aad.extend_from_slice(self.session_id.as_bytes());
        aad.push(channel);
        aad
    }

    pub fn encrypt(&mut self, channel: u8, plaintext: &[u8]) -> Result<(u64, Vec<u8>), CryptoError> {
        self.send_seq = self
            .send_seq
            .checked_add(1)
            .ok_or(CryptoError::EncryptFailed)?;
        let seq = self.send_seq;
        let nonce_bytes = Self::build_nonce(self.send_dir, seq);
        let aad = self.build_aad(channel);

        let ct = self
            .send_cipher
            .encrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_| CryptoError::EncryptFailed)?;
        Ok((seq, ct))
    }

    pub fn encrypt_b64(&mut self, channel: u8, plaintext: &[u8]) -> Result<(u64, String), CryptoError> {
        let (seq, ct) = self.encrypt(channel, plaintext)?;
        Ok((seq, B64.encode(ct)))
    }

    fn check_replay_window(&self, seq: u64) -> Result<(), CryptoError> {
        if seq == 0 {
            return Err(CryptoError::ReplayDetected {
                got: seq,
                last: self.last_recv_seq,
            });
        }
        if seq <= self.last_recv_seq {
            let delta = self.last_recv_seq - seq;
            if delta >= 64 || ((self.recv_window_bits >> delta) & 1) != 0 {
                return Err(CryptoError::ReplayDetected {
                    got: seq,
                    last: self.last_recv_seq,
                });
            }
        }
        Ok(())
    }

    fn mark_replay_window(&mut self, seq: u64) {
        if seq > self.last_recv_seq {
            let shift = seq - self.last_recv_seq;
            if shift >= 64 {
                self.recv_window_bits = 1;
            } else {
                self.recv_window_bits = (self.recv_window_bits << shift) | 1;
            }
            self.last_recv_seq = seq;
        } else {
            let delta = self.last_recv_seq - seq;
            if delta < 64 {
                self.recv_window_bits |= 1u64 << delta;
            }
        }
    }

    pub fn decrypt(&mut self, channel: u8, seq: u64, ciphertext: &[u8]) -> Result<Vec<u8>, CryptoError> {
        self.check_replay_window(seq)?;
        let nonce_bytes = Self::build_nonce(self.recv_dir, seq);
        let aad = self.build_aad(channel);

        let pt = self
            .recv_cipher
            .decrypt(
                Nonce::from_slice(&nonce_bytes),
                Payload {
                    msg: ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|_| CryptoError::DecryptFailed)?;

        self.mark_replay_window(seq);
        Ok(pt)
    }

    pub fn decrypt_b64(&mut self, channel: u8, seq: u64, ciphertext_b64: &str) -> Result<Vec<u8>, CryptoError> {
        let ct = B64
            .decode(ciphertext_b64)
            .map_err(|_| CryptoError::DecryptFailed)?;
        self.decrypt(channel, seq, &ct)
    }
}

/// Generate a cryptographically random 6-digit Quick Support pairing code (e.g. "849217").
pub fn generate_pairing_code() -> String {
    let n: u32 = OsRng.gen_range(100_000..1_000_000);
    format!("{:06}", n)
}

/// Compute BLAKE3 hex digest for file integrity verification.
pub fn blake3_hex(data: &[u8]) -> String {
    blake3::hash(data).to_hex().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;
    use kestrel_proto::ChannelId;

    #[test]
    fn e2ee_handshake_encrypt_decrypt_and_replay_protection() {
        let host_id = DeviceIdentity::generate();
        let session_id = "sess-test-1234";
        let caps = Capabilities::full();

        let client_eph = EphemeralKeyPair::generate();
        let client_eph_pub = client_eph.public_b64();

        let host_eph = EphemeralKeyPair::generate();
        let host_eph_pub = host_eph.public_b64();

        let transcript = handshake_transcript(session_id, &client_eph_pub, &host_eph_pub, caps);
        let sig = host_id.sign_b64(&transcript);

        // Client verifies host identity signature
        verify_ed25519_b64(&host_id.public_key_b64(), &transcript, &sig)
            .expect("valid host signature");

        // Tampered capabilities must fail signature check
        let tampered = handshake_transcript(
            session_id,
            &client_eph_pub,
            &host_eph_pub,
            Capabilities::quick_support_default(),
        );
        assert!(verify_ed25519_b64(&host_id.public_key_b64(), &tampered, &sig).is_err());

        // Derive directional ciphers
        let mut host_cipher = host_eph
            .derive_session(&client_eph_pub, session_id, true)
            .unwrap();
        let mut client_cipher = client_eph
            .derive_session(&host_eph_pub, session_id, false)
            .unwrap();

        // Client -> Host
        let (seq, ct) = client_cipher
            .encrypt(ChannelId::Input as u8, b"secret keystroke")
            .unwrap();
        let pt = host_cipher
            .decrypt(ChannelId::Input as u8, seq, &ct)
            .unwrap();
        assert_eq!(pt, b"secret keystroke");

        // Replay of same sequence number must fail
        assert!(host_cipher
            .decrypt(ChannelId::Input as u8, seq, &ct)
            .is_err());

        // Wrong channel AAD must fail
        let (seq2, ct2) = client_cipher
            .encrypt(ChannelId::Files as u8, b"file bytes")
            .unwrap();
        assert!(host_cipher
            .decrypt(ChannelId::Shell as u8, seq2, &ct2)
            .is_err());

        // Host -> Client
        let (hseq, hct) = host_cipher
            .encrypt(ChannelId::Video as u8, b"frame-payload")
            .unwrap();
        let hpt = client_cipher
            .decrypt(ChannelId::Video as u8, hseq, &hct)
            .unwrap();
        assert_eq!(hpt, b"frame-payload");
    }

    #[test]
    fn rejects_low_order_x25519_and_binds_device_id() {
        let id = DeviceIdentity::generate();
        let derived = derive_device_id_from_pub_b64(&id.public_key_b64()).unwrap();
        assert_eq!(derived, id.device_id());

        let eph = EphemeralKeyPair::generate();
        let zero_pub = B64.encode([0u8; 32]);
        assert!(eph.derive_session(&zero_pub, "sess_low_order", true).is_err());

        assert!(constant_time_str_eq("ksl_abc123", "ksl_abc123"));
        assert!(!constant_time_str_eq("ksl_abc123", "ksl_abc124"));
        assert!(!constant_time_str_eq("short", "longer_string"));
    }

    #[test]
    fn sliding_replay_window_and_v3_pairing_proof() {
        let client_eph = EphemeralKeyPair::generate();
        let client_pub = client_eph.public_b64();
        let host_eph = EphemeralKeyPair::generate();
        let host_pub = host_eph.public_b64();

        let mut host = host_eph.derive_session(&client_pub, "sess_win", true).unwrap();
        let mut client = client_eph.derive_session(&host_pub, "sess_win", false).unwrap();

        // Both peers derive identical relay-blind v3 pairing proof
        assert_eq!(
            host.pairing_proof_v3("ksl_0123456789abcdef", "849217"),
            client.pairing_proof_v3("ksl_0123456789abcdef", "849217")
        );
        assert_ne!(
            host.pairing_proof_v3("ksl_0123456789abcdef", "849217"),
            client.pairing_proof_v3("ksl_0123456789abcdef", "849218")
        );

        // Out-of-order delivery within 64 packets succeeds, duplicate still fails
        let (s1, c1) = client.encrypt(ChannelId::Video as u8, b"p1").unwrap();
        let (s2, c2) = client.encrypt(ChannelId::Video as u8, b"p2").unwrap();
        let (s3, c3) = client.encrypt(ChannelId::Video as u8, b"p3").unwrap();

        assert_eq!(host.decrypt(ChannelId::Video as u8, s3, &c3).unwrap(), b"p3");
        assert_eq!(host.decrypt(ChannelId::Video as u8, s1, &c1).unwrap(), b"p1");
        assert_eq!(host.decrypt(ChannelId::Video as u8, s2, &c2).unwrap(), b"p2");
        assert!(host.decrypt(ChannelId::Video as u8, s1, &c1).is_err());
        assert!(host.decrypt(ChannelId::Video as u8, s2, &c2).is_err());
        assert!(host.decrypt(ChannelId::Video as u8, s3, &c3).is_err());
    }
}
