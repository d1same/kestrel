//! Hardened SHA-256 self-updater for `Kestrel Console` (`kestrel-desktop`).
//! - Runs on a lightweight background thread after startup (zero UI latency)
//! - Requires HTTPS by default (`KESTREL_ALLOW_HTTP_UPDATE=1` opt-in for dev)
//! - Enforces exact same-origin (`scheme + host + port`) and disables HTTP redirects
//! - Blocks semver downgrades, verifies native executable magic bytes + exact SHA-256
//! - Stages into exclusive `create_new(true)` temp file and atomically swaps on disk

use reqwest::Url;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Deserialize)]
struct DownloadManifest {
    #[serde(default)]
    artifacts: HashMap<String, ManifestEntry>,
}

#[derive(Debug, Deserialize)]
struct ManifestEntry {
    #[serde(default)]
    version: Option<String>,
    sha256: Option<String>,
    download_url: String,
}

fn sha256_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let clean = v.trim().trim_start_matches('v').split('-').next()?;
    let mut parts = clean.split('.');
    Some((
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next().unwrap_or("0").parse().ok()?,
    ))
}

fn has_valid_magic(bytes: &[u8]) -> bool {
    if bytes.len() < 4 {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        bytes[0] == 0x4D && bytes[1] == 0x5A
    }
    #[cfg(not(target_os = "windows"))]
    {
        false
    }
}

pub fn cleanup_old_binary() {
    if let Ok(exe) = std::env::current_exe() {
        let old = PathBuf::from(format!("{}.old", exe.display()));
        let _ = std::fs::remove_file(old);
    }
}

fn validate_same_origin(base_url: &str, target: &str, allow_http: bool) -> anyhow::Result<Url> {
    let base = Url::parse(base_url)?;
    if base.scheme() != "https" && !(allow_http && base.scheme() == "http") {
        anyhow::bail!("non-HTTPS update origin rejected");
    }
    let resolved = if target.starts_with("http://") || target.starts_with("https://") {
        Url::parse(target)?
    } else {
        base.join(target)?
    };
    if resolved.scheme() != base.scheme()
        || resolved.host_str() != base.host_str()
        || resolved.port_or_known_default() != base.port_or_known_default()
    {
        anyhow::bail!("cross-origin download URL rejected");
    }
    Ok(resolved)
}

/// Checks `<server_base>/api/downloads/manifest.json` for a newer Windows `kestrel-desktop.exe`.
/// Returns `Ok(true)` if an update was downloaded, SHA-256 verified, and swapped on disk.
pub fn check_and_stage_update(server_url: &str) -> anyhow::Result<bool> {
    #[cfg(not(target_os = "windows"))]
    {
        let _ = server_url;
        return Ok(false);
    }

    #[cfg(target_os = "windows")]
    {
        if std::env::var_os("KESTREL_NO_AUTO_UPDATE").is_some() {
            return Ok(false);
        }
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();

        let allow_http = std::env::var("KESTREL_ALLOW_HTTP_UPDATE").as_deref() == Ok("1");
        let parsed = Url::parse(server_url)?;
        let base_origin = format!(
            "{}://{}{}",
            parsed.scheme(),
            parsed.host_str().unwrap_or_default(),
            parsed.port().map(|p| format!(":{}", p)).unwrap_or_default()
        );
        let manifest_url =
            validate_same_origin(&base_origin, "/api/downloads/manifest.json", allow_http)?;

        let client = reqwest::blocking::Client::builder()
            .timeout(Duration::from_secs(20))
            .redirect(reqwest::redirect::Policy::none())
            .build()?;

        let resp = client.get(manifest_url).send()?;
        if !resp.status().is_success() {
            return Ok(false);
        }
        let manifest: DownloadManifest = resp.json()?;
        let Some(entry) = manifest.artifacts.get("kestrel-desktop.exe") else {
            return Ok(false);
        };
        let Some(expected_sha) = entry.sha256.as_deref() else {
            return Ok(false);
        };

        if let Some(ref remote_ver) = entry.version {
            if let (Some(rem), Some(cur)) =
                (parse_semver(remote_ver), parse_semver(env!("CARGO_PKG_VERSION")))
            {
                if rem < cur {
                    return Ok(false);
                }
            }
        }

        let current_exe = std::env::current_exe()?;
        let current_bytes = std::fs::read(&current_exe)?;
        if sha256_bytes(&current_bytes).eq_ignore_ascii_case(expected_sha) {
            return Ok(false);
        }

        let dl_url = validate_same_origin(&base_origin, &entry.download_url, allow_http)?;
        let dl_resp = client.get(dl_url).send()?;
        if !dl_resp.status().is_success() {
            return Ok(false);
        }
        let new_bytes = dl_resp.bytes()?;
        if new_bytes.len() < 16 * 1024 || new_bytes.len() > 64 * 1024 * 1024 {
            return Ok(false);
        }
        if !has_valid_magic(&new_bytes) {
            return Ok(false);
        }
        if !sha256_bytes(&new_bytes).eq_ignore_ascii_case(expected_sha) {
            return Ok(false);
        }

        stage_and_swap(&current_exe, &new_bytes)?;
        Ok(true)
    }
}

#[cfg(target_os = "windows")]
fn stage_and_swap(target: &Path, new_bytes: &[u8]) -> anyhow::Result<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging = parent.join(format!("kestrel-console-upd-{}.tmp", nanos));
    let mut f = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&staging)?;
    f.write_all(new_bytes)?;
    f.sync_all()?;
    drop(f);

    let old_path = PathBuf::from(format!("{}.old", target.display()));
    let _ = std::fs::remove_file(&old_path);
    if let Err(e) = std::fs::rename(target, &old_path) {
        let _ = std::fs::remove_file(&staging);
        return Err(e.into());
    }
    if let Err(e) = std::fs::rename(&staging, target) {
        let _ = std::fs::rename(&old_path, target);
        let _ = std::fs::remove_file(&staging);
        return Err(e.into());
    }
    Ok(())
}
