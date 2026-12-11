//! Hardened self-updater for `kestrel-agent`.
//! Security controls:
//! - Requires HTTPS by default (opt-in `KESTREL_ALLOW_HTTP_UPDATE=1` for local dev only)
//! - Enforces exact same-origin (`scheme + host + port`) on `download_url`
//! - Disables HTTP redirects (`redirect::Policy::none()`) to block cross-origin/scheme downgrade
//! - Prevents semver downgrade (`remote_version >= current_version`)
//! - Optional pinned Ed25519 signature verification (`KESTREL_UPDATE_PUBKEY`)
//! - Verifies exact SHA-256 + native executable magic bytes (`MZ`/ELF/Mach-O)
//! - Exclusive `create_new(true)` staging file + atomic swap (only while zero sessions active)

use crate::{ws_url_to_display_http, AgentControl};
use kestrel_crypto::verify_ed25519_b64;
use reqwest::Url;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tracing::{info, warn};

#[derive(Debug, Deserialize)]
struct DownloadManifest {
    #[serde(default)]
    artifacts: HashMap<String, ManifestEntry>,
}

#[derive(Debug, Deserialize)]
struct ManifestEntry {
    filename: String,
    #[serde(default)]
    version: Option<String>,
    sha256: Option<String>,
    size_bytes: Option<u64>,
    #[serde(default)]
    signature_b64: Option<String>,
    download_url: String,
}

const MAX_UPDATE_BYTES: usize = 128 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    UpToDate,
    AppliedAndRestarting { new_sha256: String },
    DeferredActiveSession,
    Failed { sha256: String, reason: String },
    Skipped(String),
}

pub fn platform_agent_filename() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "kestrel-agent.exe"
    }
    #[cfg(target_os = "macos")]
    {
        "kestrel-agent-macos"
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        "kestrel-agent-linux"
    }
}

pub fn has_valid_executable_magic(bytes: &[u8]) -> bool {
    if bytes.len() < 4 {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        bytes[0] == 0x4D && bytes[1] == 0x5A
    }
    #[cfg(target_os = "macos")]
    {
        let magic = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        matches!(
            magic,
            0xFEED_FACF | 0xCFFA_EDFE | 0xFEED_FACE | 0xCEFA_EDFE | 0xCAFE_BABE | 0xBEBA_FECA
        )
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        bytes[0] == 0x7F && bytes[1] == b'E' && bytes[2] == b'L' && bytes[3] == b'F'
    }
}

pub fn parse_semver_tuple(v: &str) -> Option<(u64, u64, u64)> {
    let clean = v.trim().trim_start_matches('v').split('-').next()?;
    let mut parts = clean.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next().unwrap_or("0").parse().ok()?;
    Some((major, minor, patch))
}

pub fn validate_same_origin_download_url(
    base_url: &str,
    download_url: &str,
    allow_http: bool,
) -> anyhow::Result<Url> {
    let base = Url::parse(base_url)?;
    if base.scheme() != "https" && !(allow_http && base.scheme() == "http") {
        anyhow::bail!("refusing non-HTTPS auto-update from {}", base.scheme());
    }
    let resolved = if download_url.starts_with("http://") || download_url.starts_with("https://") {
        Url::parse(download_url)?
    } else {
        base.join(download_url)?
    };
    if resolved.scheme() != base.scheme()
        || resolved.host_str() != base.host_str()
        || resolved.port_or_known_default() != base.port_or_known_default()
    {
        anyhow::bail!("refusing cross-origin update URL {}", resolved);
    }
    Ok(resolved)
}

pub fn sha256_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

pub fn old_backup_path(exe_path: &Path) -> PathBuf {
    let mut name = exe_path
        .file_name()
        .map(|s| s.to_os_string())
        .unwrap_or_default();
    name.push(".old");
    exe_path.with_file_name(name)
}

pub fn cleanup_old_binary() {
    if let Ok(exe) = std::env::current_exe() {
        let old = old_backup_path(&exe);
        if old.exists() {
            let _ = std::fs::remove_file(&old);
        }
    }
}

/// Atomically verifies and swaps `current_exe` with `new_bytes`.
pub fn apply_verified_binary_swap(
    current_exe: &Path,
    new_bytes: &[u8],
    expected_sha256: &str,
) -> anyhow::Result<()> {
    if new_bytes.len() < 1024 {
        anyhow::bail!("downloaded binary too small ({} bytes)", new_bytes.len());
    }
    if !has_valid_executable_magic(new_bytes) {
        anyhow::bail!("downloaded payload failed executable header magic validation");
    }
    let actual_sha = sha256_bytes(new_bytes);
    if !actual_sha.eq_ignore_ascii_case(expected_sha256.trim()) {
        anyhow::bail!(
            "SHA-256 mismatch: expected {}, got {}",
            expected_sha256,
            actual_sha
        );
    }

    let parent = current_exe
        .parent()
        .ok_or_else(|| anyhow::anyhow!("executable has no parent directory"))?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging = parent.join(format!(".kestrel-agent.{}.{}.new", std::process::id(), nonce));

    // Exclusive create prevents symlink overwrite attacks
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o700);
    }
    {
        let mut f = opts.open(&staging)?;
        f.write_all(new_bytes)?;
        f.sync_all()?;
    }

    #[cfg(unix)]
    {
        // POSIX atomic rename directly replaces destination without unlinking window
        if let Err(e) = std::fs::rename(&staging, current_exe) {
            let _ = std::fs::remove_file(&staging);
            return Err(anyhow::anyhow!("failed atomic binary rename: {}", e));
        }
    }

    #[cfg(windows)]
    {
        let backup = old_backup_path(current_exe);
        let _ = std::fs::remove_file(&backup);
        if let Err(e) = std::fs::rename(current_exe, &backup) {
            let _ = std::fs::remove_file(&staging);
            return Err(anyhow::anyhow!("failed moving running binary to backup: {}", e));
        }
        if let Err(e) = std::fs::rename(&staging, current_exe) {
            let _ = std::fs::rename(&backup, current_exe);
            let _ = std::fs::remove_file(&staging);
            return Err(anyhow::anyhow!("failed moving staged binary into place: {}", e));
        }
    }

    Ok(())
}

pub async fn check_and_apply_update(
    control: &AgentControl,
    skip_if_sha: Option<&str>,
) -> UpdateOutcome {
    {
        let st = control.status.lock().unwrap();
        if st.active_controller.is_some() {
            return UpdateOutcome::DeferredActiveSession;
        }
    }

    let current_exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return UpdateOutcome::Skipped(format!("cannot resolve exe path: {}", e)),
    };
    let current_bytes = match std::fs::read(&current_exe) {
        Ok(b) => b,
        Err(e) => return UpdateOutcome::Skipped(format!("cannot read current exe: {}", e)),
    };
    let current_sha = sha256_bytes(&current_bytes);

    let base_http = {
        let cfg = control.live_config.lock().unwrap();
        ws_url_to_display_http(&cfg.server_ws_url)
    };
    let allow_http = std::env::var("KESTREL_ALLOW_HTTP_UPDATE")
        .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
        .unwrap_or(false);
    let manifest_url = match validate_same_origin_download_url(
        &base_http,
        "/api/downloads/manifest.json",
        allow_http,
    ) {
        Ok(u) => u,
        Err(e) => return UpdateOutcome::Skipped(e.to_string()),
    };

    // Disable redirects so an attacker/proxy cannot redirect HTTPS -> HTTP or to an external host
    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .redirect(reqwest::redirect::Policy::none())
        .user_agent(format!("kestrel-agent/{}", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(c) => c,
        Err(e) => return UpdateOutcome::Skipped(format!("http client init failed: {}", e)),
    };

    let resp = match client.get(manifest_url).send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => return UpdateOutcome::Skipped(format!("manifest HTTP {}", r.status())),
        Err(e) => return UpdateOutcome::Skipped(format!("manifest unreachable: {}", e)),
    };

    let manifest: DownloadManifest = match resp.json().await {
        Ok(m) => m,
        Err(e) => return UpdateOutcome::Skipped(format!("invalid manifest JSON: {}", e)),
    };

    let target_name = platform_agent_filename();
    let Some(entry) = manifest.artifacts.get(target_name) else {
        return UpdateOutcome::Skipped(format!("{} not in server manifest", target_name));
    };
    let Some(remote_sha) = entry.sha256.as_deref() else {
        return UpdateOutcome::Skipped("missing sha256 in manifest".into());
    };
    if remote_sha.eq_ignore_ascii_case(&current_sha) {
        return UpdateOutcome::UpToDate;
    }
    if skip_if_sha
        .map(|s| s.eq_ignore_ascii_case(remote_sha))
        .unwrap_or(false)
    {
        return UpdateOutcome::Skipped("previously failed update hash".into());
    }
    // Reject semver downgrades
    if let (Some(cur_v), Some(rem_v)) = (
        parse_semver_tuple(env!("CARGO_PKG_VERSION")),
        entry.version.as_deref().and_then(parse_semver_tuple),
    ) {
        if rem_v < cur_v {
            return UpdateOutcome::Skipped("refusing downgrade to older version".into());
        }
    }
    // Optional pinned Ed25519 release signature verification when KESTREL_UPDATE_PUBKEY is configured
    if let Ok(pinned_pub) = std::env::var("KESTREL_UPDATE_PUBKEY") {
        if !pinned_pub.trim().is_empty() {
            let sig = entry.signature_b64.as_deref().unwrap_or("");
            let msg = format!(
                "kestrel-update-v1|{}|{}|{}",
                entry.version.as_deref().unwrap_or("0.0.0"),
                entry.filename,
                remote_sha
            );
            if verify_ed25519_b64(pinned_pub.trim(), msg.as_bytes(), sig).is_err() {
                return UpdateOutcome::Skipped("Ed25519 update signature verification failed".into());
            }
        }
    }
    if let Some(sz) = entry.size_bytes {
        if sz < 100_000 || sz as usize > MAX_UPDATE_BYTES {
            return UpdateOutcome::Failed {
                sha256: remote_sha.to_string(),
                reason: format!("manifest size out of bounds ({} bytes)", sz),
            };
        }
    }

    let bin_url = match validate_same_origin_download_url(&base_http, &entry.download_url, allow_http)
    {
        Ok(u) => u,
        Err(e) => {
            return UpdateOutcome::Failed {
                sha256: remote_sha.to_string(),
                reason: e.to_string(),
            }
        }
    };

    info!(
        file = %entry.filename,
        current = %&current_sha[..12.min(current_sha.len())],
        remote = %&remote_sha[..12.min(remote_sha.len())],
        "New Kestrel Host Agent build available on server; downloading over verified same-origin HTTPS..."
    );

    let bin_resp = match client.get(bin_url).send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => return UpdateOutcome::Skipped(format!("binary download HTTP {}", r.status())),
        Err(e) => return UpdateOutcome::Skipped(format!("binary download failed: {}", e)),
    };
    if let Some(cl) = bin_resp.content_length() {
        if cl as usize > MAX_UPDATE_BYTES {
            return UpdateOutcome::Failed {
                sha256: remote_sha.to_string(),
                reason: format!("binary response too large ({} bytes)", cl),
            };
        }
    }
    let new_bytes = match bin_resp.bytes().await {
        Ok(b) if b.len() <= MAX_UPDATE_BYTES => b,
        Ok(b) => {
            return UpdateOutcome::Failed {
                sha256: remote_sha.to_string(),
                reason: format!("downloaded binary too large ({} bytes)", b.len()),
            }
        }
        Err(e) => return UpdateOutcome::Skipped(format!("binary read failed: {}", e)),
    };

    {
        let st = control.status.lock().unwrap();
        if st.active_controller.is_some() {
            return UpdateOutcome::DeferredActiveSession;
        }
    }

    if let Err(e) = apply_verified_binary_swap(&current_exe, &new_bytes, remote_sha) {
        warn!(error = %e, "self-update swap aborted cleanly");
        return UpdateOutcome::Failed {
            sha256: remote_sha.to_string(),
            reason: e.to_string(),
        };
    }

    info!("Verified Kestrel Host Agent update applied; relaunching updated binary...");
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Err(e) = std::process::Command::new(&current_exe).args(&args).spawn() {
        warn!(error = %e, "failed to spawn updated agent; rolling back");
        #[cfg(windows)]
        {
            let backup = old_backup_path(&current_exe);
            let _ = std::fs::remove_file(&current_exe);
            let _ = std::fs::rename(&backup, &current_exe);
        }
        return UpdateOutcome::Skipped(format!("relaunch failed: {}", e));
    }

    control.trigger_panic_disconnect();
    UpdateOutcome::AppliedAndRestarting {
        new_sha256: remote_sha.to_string(),
    }
}

pub fn spawn_auto_updater(control: AgentControl) {
    tokio::spawn(async move {
        let mut trigger_rx = control.update_check_tx.subscribe();
        let mut disconnect_rx = control.disconnect_tx.subscribe();
        let mut last_failed_sha: Option<String> = None;

        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(30)) => {}
            _ = trigger_rx.changed() => {}
            _ = disconnect_rx.changed() => {
                if *disconnect_rx.borrow() { return; }
            }
        }

        let mut interval = tokio::time::interval(Duration::from_secs(6 * 60 * 60));
        loop {
            if *disconnect_rx.borrow() {
                break;
            }
            let manual_check = trigger_rx.has_changed().unwrap_or(false);
            if manual_check {
                let _ = trigger_rx.borrow_and_update();
                last_failed_sha = None;
            }

            let outcome = check_and_apply_update(&control, last_failed_sha.as_deref()).await;
            match outcome {
                UpdateOutcome::AppliedAndRestarting { .. } => {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    std::process::exit(0);
                }
                UpdateOutcome::UpToDate => {
                    if manual_check {
                        let mut st = control.status.lock().unwrap();
                        if st.connected {
                            st.status_text = "Up to date (latest server build)".into();
                        }
                    }
                }
                UpdateOutcome::DeferredActiveSession => {
                    info!("Update available; deferring until active remote session ends");
                }
                UpdateOutcome::Failed { sha256, reason } => {
                    last_failed_sha = Some(sha256);
                    warn!(reason = %reason, "Auto-update rejected/failed; skipping this hash until manual check or new build");
                }
                UpdateOutcome::Skipped(reason) => {
                    if manual_check {
                        warn!(reason = %reason, "Manual update check skipped");
                    }
                }
            }

            tokio::select! {
                _ = interval.tick() => {}
                _ = trigger_rx.changed() => {}
                _ = disconnect_rx.changed() => {
                    if *disconnect_rx.borrow() { break; }
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fake_valid_binary(fill: u8) -> Vec<u8> {
        let mut v = vec![fill; 4096];
        #[cfg(target_os = "windows")]
        {
            v[0] = 0x4D;
            v[1] = 0x5A;
        }
        #[cfg(target_os = "macos")]
        {
            v[0..4].copy_from_slice(&0xFEED_FACFu32.to_be_bytes());
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            v[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
        }
        v
    }

    #[test]
    fn enforces_https_and_same_origin_download_urls() {
        // Plaintext HTTP rejected by default
        assert!(validate_same_origin_download_url(
            "http://192.0.2.10:8443",
            "/api/downloads/kestrel-agent.exe",
            false
        )
        .is_err());
        // Cross-origin external URL rejected even over HTTPS
        assert!(validate_same_origin_download_url(
            "https://remote.example.com",
            "https://evil.example.net/agent.exe",
            false
        )
        .is_err());
        // Scheme downgrade rejected
        assert!(validate_same_origin_download_url(
            "https://remote.example.com",
            "http://remote.example.com/api/downloads/kestrel-agent.exe",
            true
        )
        .is_err());
        // Exact same-origin HTTPS allowed
        assert!(validate_same_origin_download_url(
            "https://remote.example.com",
            "/api/downloads/kestrel-agent.exe",
            false
        )
        .is_ok());
    }

    #[test]
    fn rejects_html_and_mismatched_sha256_and_swaps_atomically() {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        let dir = std::env::temp_dir().join(format!(
            "kestrel_upd_test_{}_{}",
            std::process::id(),
            nonce
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join(platform_agent_filename());

        let v1 = fake_valid_binary(0x11);
        let v2 = fake_valid_binary(0x22);
        std::fs::write(&exe, &v1).unwrap();

        let html = vec![b'<'; 2048];
        let html_sha = sha256_bytes(&html);
        assert!(apply_verified_binary_swap(&exe, &html, &html_sha).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), v1);

        assert!(apply_verified_binary_swap(&exe, &v2, "0000deadbeef").is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), v1);

        let v2_sha = sha256_bytes(&v2);
        apply_verified_binary_swap(&exe, &v2, &v2_sha).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), v2);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
