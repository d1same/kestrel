use hmac::{Hmac, Mac};
use kestrel_crypto::constant_time_str_eq;
use rand::Rng;
use sha1::Sha1;

type HmacSha1 = Hmac<Sha1>;

const BASE32_ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZ234567";

pub fn generate_secret_base32() -> String {
    let mut raw = [0u8; 20]; // 160-bit RFC 6238 secret
    rand::thread_rng().fill(&mut raw);
    base32_encode(&raw)
}

pub fn base32_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() * 8).div_ceil(5));
    let mut bits = 0u32;
    let mut value = 0u32;
    for &b in data {
        value = (value << 8) | (b as u32);
        bits += 8;
        while bits >= 5 {
            bits -= 5;
            out.push(BASE32_ALPHABET[((value >> bits) & 0x1F) as usize] as char);
        }
    }
    if bits > 0 {
        out.push(BASE32_ALPHABET[((value << (5 - bits)) & 0x1F) as usize] as char);
    }
    out
}

pub fn base32_decode(input: &str) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    let mut bits = 0u32;
    let mut value = 0u32;
    for ch in input.trim().to_ascii_uppercase().bytes() {
        if ch == b'=' || ch == b' ' || ch == b'-' {
            continue;
        }
        let idx = BASE32_ALPHABET.iter().position(|&c| c == ch)? as u32;
        value = (value << 5) | idx;
        bits += 5;
        if bits >= 8 {
            bits -= 8;
            out.push(((value >> bits) & 0xFF) as u8);
        }
    }
    if out.len() < 16 {
        return None;
    }
    Some(out)
}

/// Compute 6-digit RFC 6238 TOTP code for a given Unix timestamp (30s step).
pub fn totp_code_at(secret_b32: &str, unix_secs: u64) -> Option<String> {
    let key = base32_decode(secret_b32)?;
    let counter = unix_secs / 30;
    let mut mac = HmacSha1::new_from_slice(&key).ok()?;
    mac.update(&counter.to_be_bytes());
    let digest = mac.finalize().into_bytes();
    let offset = (digest[19] & 0x0F) as usize;
    let bin_code = (((digest[offset] & 0x7F) as u32) << 24)
        | ((digest[offset + 1] as u32) << 16)
        | ((digest[offset + 2] as u32) << 8)
        | (digest[offset + 3] as u32);
    Some(format!("{:06}", bin_code % 1_000_000))
}

/// Verify a 6-digit TOTP code with +/- 1 step (30s) clock drift tolerance.
/// Returns `Some(matched_step)` on success so callers can reject replayed steps (RFC 6238 §5.2).
pub fn verify_totp_step(secret_b32: &str, code: &str, unix_secs: u64) -> Option<u64> {
    let clean: String = code.chars().filter(|c| c.is_ascii_digit()).collect();
    if clean.len() != 6 {
        return None;
    }
    for delta in [-30i64, 0, 30] {
        let ts = (unix_secs as i64 + delta).max(0) as u64;
        if let Some(expected) = totp_code_at(secret_b32, ts) {
            if constant_time_str_eq(&expected, &clean) {
                return Some(ts / 30);
            }
        }
    }
    None
}

fn percent_encode_uri_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{:02X}", b));
        }
    }
    out
}

pub fn build_otpauth_uri(username: &str, secret_b32: &str) -> String {
    let safe_user = percent_encode_uri_component(username);
    format!(
        "otpauth://totp/Kestrel:{}?secret={}&issuer=Kestrel&algorithm=SHA1&digits=6&period=30",
        safe_user, secret_b32
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc6238_totp_roundtrip_and_skew() {
        let rfc_secret = base32_encode(b"12345678901234567890");
        assert_eq!(totp_code_at(&rfc_secret, 59).as_deref(), Some("287082"));
        assert_eq!(verify_totp_step(&rfc_secret, "287082", 59), Some(1));
        assert_eq!(verify_totp_step(&rfc_secret, "287082", 80), Some(1));
        assert_eq!(verify_totp_step(&rfc_secret, "000000", 59), None);
        // Empty and short secrets must be rejected
        assert!(base32_decode("").is_none());
        assert!(base32_decode("AAAA").is_none());
        assert_eq!(verify_totp_step("", "000000", 59), None);
        // Special characters in usernames must be percent-encoded
        let uri = build_otpauth_uri("admin&issuer=Evil?x", &rfc_secret);
        assert!(uri.contains("Kestrel:admin%26issuer%3DEvil%3Fx?secret="));
    }
}
