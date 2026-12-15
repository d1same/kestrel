//! Hardened SHA-256 self-updater for `Kestrel Console` (`kestrel-desktop`).
//! - Runs on a lightweight background thread after startup (zero UI latency)
//! - Requires HTTPS by default (`KESTREL_ALLOW_HTTP_UPDATE=1` opt-in for dev)
//! - Enforces exact same-origin (`scheme + host + port`) and disables HTTP redirects
//! - Blocks semver downgrades, verifies native executable magic bytes + exact SHA-256
//! - Stages into exclusive `create_new(true)` temp file and atomically swaps on disk

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use reqwest::Url;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use serde::Deserialize;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use sha2::{Digest, Sha256};
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use std::collections::HashMap;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use std::fs::OpenOptions;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use std::io::Write;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use std::path::Path;
#[cfg(target_os = "windows")]
use std::path::PathBuf;
#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
use std::time::Duration;

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[derive(Debug, Deserialize)]
struct DownloadManifest {
    #[serde(default)]
    artifacts: HashMap<String, ManifestEntry>,
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
#[derive(Debug, Deserialize)]
struct ManifestEntry {
    #[serde(default)]
    filename: Option<String>,
    #[serde(default)]
    version: Option<String>,
    sha256: Option<String>,
    #[serde(default)]
    signature_b64: Option<String>,
    download_url: String,
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn sha256_bytes(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn parse_semver(v: &str) -> Option<(u64, u64, u64)> {
    let clean = v.trim().trim_start_matches('v').split('-').next()?;
    let mut parts = clean.split('.');
    Some((
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next().unwrap_or("0").parse().ok()?,
    ))
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn has_valid_magic(bytes: &[u8]) -> bool {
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
    #[cfg(target_os = "linux")]
    {
        bytes[0] == 0x7F && bytes[1] == b'E' && bytes[2] == b'L' && bytes[3] == b'F'
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn platform_desktop_filename() -> &'static str {
    #[cfg(target_os = "windows")]
    {
        "kestrel-desktop.exe"
    }
    #[cfg(target_os = "macos")]
    {
        "kestrel-desktop-macos"
    }
    #[cfg(target_os = "linux")]
    {
        "kestrel-desktop-linux"
    }
}

pub fn cleanup_old_binary() {
    #[cfg(target_os = "windows")]
    if let Ok(exe) = std::env::current_exe() {
        let old = PathBuf::from(format!("{}.old", exe.display()));
        if old.exists() && std::fs::remove_file(&old).is_err() {
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(1500));
                let _ = std::fs::remove_file(&old);
            });
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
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

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn resolve_same_origin_artifact(
    base_url: &str,
    target: &str,
    expected_filename: &str,
    allow_http: bool,
) -> anyhow::Result<Url> {
    if let Ok(u) = validate_same_origin(base_url, target, allow_http) {
        return Ok(u);
    }
    let expected_path = format!("/api/downloads/{}", expected_filename);
    if let Ok(parsed) = Url::parse(target) {
        if parsed.path() == expected_path {
            return validate_same_origin(base_url, &expected_path, allow_http);
        }
    }
    validate_same_origin(base_url, target, allow_http)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateStatus {
    UpToDate,
    StagedReady,
    NeedsManualInstall,
}

/// Checks `<server_base>/api/downloads/manifest.json` for a newer Windows (`kestrel-desktop.exe`),
/// macOS (`kestrel-desktop-macos`), or Linux (`kestrel-desktop-linux`) Console build.
pub fn check_and_stage_update(server_url: &str) -> anyhow::Result<UpdateStatus> {
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = server_url;
        Ok(UpdateStatus::UpToDate)
    }

    #[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
    {
        if std::env::var_os("KESTREL_NO_AUTO_UPDATE").is_some() {
            return Ok(UpdateStatus::UpToDate);
        }
        #[allow(deprecated)]
        let _ = rustls::crypto::ring::default_provider().install_default();

        let allow_http = std::env::var("KESTREL_ALLOW_HTTP_UPDATE")
            .map(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes"))
            .unwrap_or(false);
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
            return Ok(UpdateStatus::UpToDate);
        }
        let manifest: DownloadManifest = resp.json()?;
        let artifact_name = platform_desktop_filename();
        let Some(entry) = manifest.artifacts.get(artifact_name) else {
            return Ok(UpdateStatus::UpToDate);
        };
        let Some(expected_sha) = entry.sha256.as_deref() else {
            return Ok(UpdateStatus::UpToDate);
        };

        // Fail-closed semver anti-downgrade check: reject missing, unparseable, or older versions
        let Some(cur) = parse_semver(env!("CARGO_PKG_VERSION")) else {
            return Ok(UpdateStatus::UpToDate);
        };
        let Some(remote_ver) = entry.version.as_deref() else {
            return Ok(UpdateStatus::UpToDate);
        };
        let Some(rem) = parse_semver(remote_ver) else {
            return Ok(UpdateStatus::UpToDate);
        };
        if rem < cur {
            return Ok(UpdateStatus::UpToDate);
        }
        if let Some(ref entry_fn) = entry.filename {
            if entry_fn != artifact_name {
                return Ok(UpdateStatus::UpToDate);
            }
        }
        // Verify pinned Ed25519 release signature when KESTREL_UPDATE_PUBKEY is configured
        if let Ok(pinned_pub) = std::env::var("KESTREL_UPDATE_PUBKEY") {
            if !pinned_pub.trim().is_empty() {
                let sig = entry.signature_b64.as_deref().unwrap_or("");
                let msg = format!(
                    "kestrel-update-v1|{}|{}|{}",
                    remote_ver, artifact_name, expected_sha
                );
                if kestrel_crypto::verify_ed25519_b64(pinned_pub.trim(), msg.as_bytes(), sig)
                    .is_err()
                {
                    return Ok(UpdateStatus::UpToDate);
                }
            }
        }

        let current_exe = std::env::current_exe()?;
        let current_sha = {
            static SELF_SHA: std::sync::OnceLock<String> = std::sync::OnceLock::new();
            if let Some(s) = SELF_SHA.get() {
                s.clone()
            } else {
                use std::io::Read;
                let file = std::fs::File::open(&current_exe)?;
                let mut reader = std::io::BufReader::with_capacity(16 * 1024, file);
                let mut hasher = Sha256::new();
                let mut buf = [0u8; 16 * 1024];
                loop {
                    let n = reader.read(&mut buf)?;
                    if n == 0 {
                        break;
                    }
                    hasher.update(&buf[..n]);
                }
                let h = hex::encode(hasher.finalize());
                let _ = SELF_SHA.set(h.clone());
                h
            }
        };
        if current_sha.eq_ignore_ascii_case(expected_sha) {
            return Ok(UpdateStatus::UpToDate);
        }

        let dl_url = resolve_same_origin_artifact(
            &base_origin,
            &entry.download_url,
            artifact_name,
            allow_http,
        )?;
        let dl_resp = client.get(dl_url).send()?;
        if !dl_resp.status().is_success() {
            return Ok(UpdateStatus::UpToDate);
        }
        let new_bytes = dl_resp.bytes()?;
        if new_bytes.len() < 16 * 1024 || new_bytes.len() > 64 * 1024 * 1024 {
            return Ok(UpdateStatus::UpToDate);
        }
        if !has_valid_magic(&new_bytes) {
            return Ok(UpdateStatus::UpToDate);
        }
        if !sha256_bytes(&new_bytes).eq_ignore_ascii_case(expected_sha) {
            return Ok(UpdateStatus::UpToDate);
        }

        match stage_and_swap(&current_exe, &new_bytes) {
            Ok(()) => Ok(UpdateStatus::StagedReady),
            Err(e) => {
                let is_perm = e
                    .downcast_ref::<std::io::Error>()
                    .map(|io| io.kind() == std::io::ErrorKind::PermissionDenied)
                    .unwrap_or(false);
                if is_perm {
                    Ok(UpdateStatus::NeedsManualInstall)
                } else {
                    Err(e)
                }
            }
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos", target_os = "linux"))]
fn stage_and_swap(target: &Path, new_bytes: &[u8]) -> anyhow::Result<()> {
    let parent = target.parent().unwrap_or_else(|| Path::new("."));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let staging = parent.join(format!(".kestrel-console-upd-{}.tmp", nanos));
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o755);
    }
    let mut f = opts.open(&staging)?;
    f.write_all(new_bytes)?;
    f.sync_all()?;
    drop(f);

    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("xattr")
            .args(["-d", "com.apple.quarantine"])
            .arg(&staging)
            .status();
        let _ = std::process::Command::new("codesign")
            .args(["--force", "--sign", "-"])
            .arg(&staging)
            .status();
        if let Err(e) = std::fs::rename(&staging, target) {
            let _ = std::fs::remove_file(&staging);
            return Err(e.into());
        }
        // Re-apply ad-hoc signature to enclosing .app bundle if running inside Kestrel Console.app
        if let Some(app_bundle) = target
            .parent()
            .and_then(Path::parent)
            .and_then(Path::parent)
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("app"))
        {
            let _ = std::process::Command::new("codesign")
                .args(["--force", "--deep", "--sign", "-"])
                .arg(app_bundle)
                .status();
        }
    }

    #[cfg(target_os = "linux")]
    {
        if let Err(e) = std::fs::rename(&staging, target) {
            let _ = std::fs::remove_file(&staging);
            return Err(e.into());
        }
    }

    #[cfg(target_os = "windows")]
    {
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
    }

    Ok(())
}
