//! Self-contained, zero-third-party auto-updater for `kestrel-agent`.
//! Polls `{server_base}/api/downloads/manifest.json` on your own Kestrel Server,
//! verifies SHA-256 + native executable magic bytes, and atomically swaps + restarts
//! only when no remote session is active.

use crate::{ws_url_to_display_http, AgentControl};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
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
    sha256: Option<String>,
    size_bytes: Option<u64>,
    download_url: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum UpdateOutcome {
    UpToDate,
    AppliedAndRestarting { new_sha256: String },
    DeferredActiveSession,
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
        bytes[0] == 0x4D && bytes[1] == 0x5A // PE "MZ"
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

/// Atomically verifies and swaps `current_exe` with `new_bytes` (keeping `.old` backup for rollback).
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
    let staging = parent.join(format!(".kestrel-agent.{}.new", std::process::id()));
    let backup = old_backup_path(current_exe);

    std::fs::write(&staging, new_bytes)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&staging, std::fs::Permissions::from_mode(0o755));
    }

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
    let manifest_url = format!("{}/api/downloads/manifest.json", base_http.trim_end_matches('/'));

    let client = match reqwest::Client::builder()
        .timeout(Duration::from_secs(30))
        .user_agent(format!("kestrel-agent/{}", env!("CARGO_PKG_VERSION")))
        .build()
    {
        Ok(c) => c,
        Err(e) => return UpdateOutcome::Skipped(format!("http client init failed: {}", e)),
    };

    let resp = match client.get(&manifest_url).send().await {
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
    if skip_if_sha.map(|s| s.eq_ignore_ascii_case(remote_sha)).unwrap_or(false) {
        return UpdateOutcome::Skipped("previously failed update hash".into());
    }
    if let Some(sz) = entry.size_bytes {
        if sz < 100_000 {
            return UpdateOutcome::Skipped("manifest size too small".into());
        }
    }

    info!(
        file = %entry.filename,
        current = %&current_sha[..12.min(current_sha.len())],
        remote = %&remote_sha[..12.min(remote_sha.len())],
        "New Kestrel Host Agent build available on server; downloading..."
    );

    let bin_url = if entry.download_url.starts_with("http://")
        || entry.download_url.starts_with("https://")
    {
        entry.download_url.clone()
    } else {
        format!(
            "{}/{}",
            base_http.trim_end_matches('/'),
            entry.download_url.trim_start_matches('/')
        )
    };

    let bin_resp = match client.get(&bin_url).send().await {
        Ok(r) if r.status().is_success() => r,
        Ok(r) => return UpdateOutcome::Skipped(format!("binary download HTTP {}", r.status())),
        Err(e) => return UpdateOutcome::Skipped(format!("binary download failed: {}", e)),
    };
    let new_bytes = match bin_resp.bytes().await {
        Ok(b) => b,
        Err(e) => return UpdateOutcome::Skipped(format!("binary read failed: {}", e)),
    };

    // Re-verify no session started while downloading
    {
        let st = control.status.lock().unwrap();
        if st.active_controller.is_some() {
            return UpdateOutcome::DeferredActiveSession;
        }
    }

    if let Err(e) = apply_verified_binary_swap(&current_exe, &new_bytes, remote_sha) {
        warn!(error = %e, "self-update swap aborted cleanly");
        return UpdateOutcome::Skipped(e.to_string());
    }

    info!("Verified Kestrel Host Agent update applied; relaunching updated binary...");
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Err(e) = std::process::Command::new(&current_exe).args(&args).spawn() {
        warn!(error = %e, "failed to spawn updated agent; rolling back");
        let backup = old_backup_path(&current_exe);
        let _ = std::fs::remove_file(&current_exe);
        let _ = std::fs::rename(&backup, &current_exe);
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

        // Let initial startup and connection settle for 30s before first automatic check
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
                    // Graceful exit after spawning the updated binary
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

        // 1. Rejects HTML login page even if SHA matches
        let html = vec![b'<'; 2048];
        let html_sha = sha256_bytes(&html);
        assert!(apply_verified_binary_swap(&exe, &html, &html_sha).is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), v1);

        // 2. Rejects mismatched SHA-256
        assert!(apply_verified_binary_swap(&exe, &v2, "0000deadbeef").is_err());
        assert_eq!(std::fs::read(&exe).unwrap(), v1);

        // 3. Valid binary + exact SHA-256 swaps cleanly and preserves .old backup
        let v2_sha = sha256_bytes(&v2);
        apply_verified_binary_swap(&exe, &v2, &v2_sha).unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), v2);
        let backup = old_backup_path(&exe);
        assert_eq!(std::fs::read(&backup).unwrap(), v1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
