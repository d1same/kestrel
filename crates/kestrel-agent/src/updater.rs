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
    UpToDate { current_sha256: String },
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
    #[cfg(all(not(any(target_os = "windows", target_os = "macos")), target_arch = "aarch64"))]
    {
        "kestrel-agent-linux-arm64"
    }
    #[cfg(all(not(any(target_os = "windows", target_os = "macos")), not(target_arch = "aarch64")))]
    {
        "kestrel-agent-linux"
    }
}

pub fn has_valid_executable_magic(bytes: &[u8]) -> bool {
    if bytes.len() < 64 {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        if bytes[0] != 0x4D || bytes[1] != 0x5A {
            return false;
        }
        let pe_off = u32::from_le_bytes([bytes[60], bytes[61], bytes[62], bytes[63]]) as usize;
        if pe_off + 6 > bytes.len() {
            return false;
        }
        if &bytes[pe_off..pe_off + 4] != b"PE\0\0" {
            return false;
        }
        let machine = u16::from_le_bytes([bytes[pe_off + 4], bytes[pe_off + 5]]);
        #[cfg(target_arch = "x86_64")]
        {
            machine == 0x8664
        }
        #[cfg(target_arch = "aarch64")]
        {
            machine == 0xAA64
        }
        #[cfg(target_arch = "x86")]
        {
            machine == 0x014C
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64", target_arch = "x86")))]
        {
            machine != 0
        }
    }
    #[cfg(target_os = "macos")]
    {
        let magic = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        #[cfg(target_arch = "aarch64")]
        const EXPECTED_CPU: u32 = 0x0100_000C; // CPU_TYPE_ARM64
        #[cfg(target_arch = "x86_64")]
        const EXPECTED_CPU: u32 = 0x0100_0007; // CPU_TYPE_X86_64
        match magic {
            // Little-endian 64-bit Mach-O (`0xCF 0xFA 0xED 0xFE` read as BE = 0xCFFA_EDFE)
            0xCFFA_EDFE => {
                let cpu = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
                cpu == EXPECTED_CPU
            }
            // Big-endian 64-bit Mach-O
            0xFEED_FACF => {
                let cpu = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
                cpu == EXPECTED_CPU
            }
            // Universal Fat Mach-O (`CAFEBABE`): check that at least one slice matches our CPU arch
            0xCAFE_BABE => {
                let nfat = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
                for i in 0..nfat.min(8) {
                    let off = 8 + i * 20;
                    if off + 4 > bytes.len() {
                        break;
                    }
                    let cpu = u32::from_be_bytes([bytes[off], bytes[off + 1], bytes[off + 2], bytes[off + 3]]);
                    if cpu == EXPECTED_CPU {
                        return true;
                    }
                }
                false
            }
            _ => false,
        }
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        if &bytes[0..4] != b"\x7FELF" {
            return false;
        }
        let is_le = bytes[5] == 1;
        let e_machine = if is_le {
            u16::from_le_bytes([bytes[18], bytes[19]])
        } else {
            u16::from_be_bytes([bytes[18], bytes[19]])
        };
        #[cfg(target_arch = "x86_64")]
        {
            e_machine == 62 // EM_X86_64
        }
        #[cfg(target_arch = "aarch64")]
        {
            e_machine == 183 // EM_AARCH64
        }
        #[cfg(target_arch = "arm")]
        {
            e_machine == 40 // EM_ARM
        }
        #[cfg(not(any(target_arch = "x86_64", target_arch = "aarch64", target_arch = "arm")))]
        {
            e_machine != 0
        }
    }
}

#[cfg(target_os = "macos")]
fn macos_applied_sha_paths(current_exe: &Path) -> Vec<PathBuf> {
    let mut out = vec![PathBuf::from("/Library/Application Support/Kestrel/agent-applied.sha256")];
    if let Some(parent) = current_exe.parent() {
        out.push(parent.join(".agent-applied.sha256"));
    }
    out
}

#[cfg(target_os = "macos")]
fn read_macos_applied_sha(current_exe: &Path) -> Option<String> {
    for p in macos_applied_sha_paths(current_exe) {
        if let Ok(s) = std::fs::read_to_string(&p) {
            let trimmed = s.trim();
            if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Some(trimmed.to_ascii_lowercase());
            }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn write_macos_applied_sha(current_exe: &Path, sha: &str) {
    for p in macos_applied_sha_paths(current_exe) {
        if let Some(parent) = p.parent() {
            if parent.is_dir() && std::fs::write(&p, format!("{}\n", sha)).is_ok() {
                break;
            }
        }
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
        let mut retry_paths = Vec::new();
        if old.exists() && std::fs::remove_file(&old).is_err() {
            retry_paths.push(old);
        }
        // Also sweep any timestamped fallback backups (e.g. `kestrel-agent.exe.<pid>.<nonce>.old`)
        // created when a Windows Session-0 SCM supervisor still held an older `.old` image open.
        if let (Some(parent), Some(fname)) = (exe.parent(), exe.file_name().and_then(|s| s.to_str()))
        {
            let prefix = format!("{}.", fname);
            if let Ok(entries) = std::fs::read_dir(parent) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                        if name.starts_with(&prefix)
                            && name.ends_with(".old")
                            && p != old_backup_path(&exe)
                            && std::fs::remove_file(&p).is_err()
                        {
                            retry_paths.push(p);
                        }
                    }
                }
            }
        }
        if !retry_paths.is_empty() {
            // On Windows the exiting previous process may hold the handle for ~500ms; retry once shortly.
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(1500));
                for p in retry_paths {
                    let _ = std::fs::remove_file(&p);
                }
            });
        }
    }
}

/// Detect whether the host agent is managed by Windows SCM (`--service-child`), macOS `launchd`
/// (`KeepAlive=true`), or Linux `systemd` (`Restart=always`) so self-update exits cleanly and lets
/// the supervisor launch the new binary instead of spawning a duplicate conflicting process.
pub fn is_supervised_by_service_manager() -> bool {
    #[cfg(target_os = "windows")]
    {
        std::env::var_os("KESTREL_SERVICE_CHILD").is_some()
    }
    #[cfg(target_os = "macos")]
    {
        std::env::var("XPC_SERVICE_NAME")
            .map(|v| !v.is_empty() && v != "0" && v.to_ascii_lowercase().contains("kestrel"))
            .unwrap_or(false)
    }
    #[cfg(target_os = "linux")]
    {
        std::env::var_os("INVOCATION_ID").is_some()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        false
    }
}

/// Resolve the artifact download URL strictly on the same origin the agent is connected to.
/// Handles both modern relative `/api/downloads/<name>` manifests and older servers whose
/// `KESTREL_PUBLIC_URL` differs from the Tailscale/LAN/Pangolin URL the agent connected through.
pub fn resolve_same_origin_artifact_url(
    base_url: &str,
    manifest_download_url: &str,
    expected_filename: &str,
    allow_http: bool,
) -> anyhow::Result<Url> {
    if let Ok(u) = validate_same_origin_download_url(base_url, manifest_download_url, allow_http) {
        return Ok(u);
    }
    let expected_path = format!("/api/downloads/{}", expected_filename);
    if let Ok(parsed) = Url::parse(manifest_download_url) {
        if parsed.path() == expected_path {
            return validate_same_origin_download_url(base_url, &expected_path, allow_http);
        }
    }
    validate_same_origin_download_url(base_url, manifest_download_url, allow_http)
}

fn friendly_update_reason(reason: &str) -> String {
    let lower = reason.to_ascii_lowercase();
    if lower.starts_with("relaunch failed:") {
        format!(
            "Updated binary could not restart (locked or blocked by Windows/antivirus): {}",
            reason.trim_start_matches("relaunch failed:").trim()
        )
    } else if lower.contains("access is denied")
        || lower.contains("permission denied")
        || lower.contains("os error 5")
        || lower.contains("os error 13")
    {
        if cfg!(target_os = "macos") {
            "App bundle is root-owned for security. Re-run the macOS install command from Kestrel -> Installers to update.".into()
        } else if cfg!(target_os = "linux") {
            "Agent binary is root-owned for security. Re-run the Linux install command from Kestrel -> Installers to update.".into()
        } else {
            "Install folder is read-only (e.g. Program Files). Re-run Kestrel-HostAgent-Setup.exe as Administrator to update.".into()
        }
    } else if lower.contains("non-https") {
        "Server URL uses http:// — switch Settings to your https:// URL to allow verified updates.".into()
    } else if lower.contains("http 301") || lower.contains("http 302") || lower.contains("http 307") || lower.contains("http 401") || lower.contains("http 403") {
        format!("Blocked by proxy auth ({}). Bypass /api/downloads/* in Pangolin.", reason)
    } else {
        reason.to_string()
    }
}

/// Sign a macOS binary or `.app` bundle using the persistent local signing certificate
/// (`Kestrel Local Signing` in `/Library/Application Support/Kestrel/signing.keychain-db`) when
/// installed, preserving macOS TCC (Screen Recording & Device Control / Accessibility) permissions
/// across every self-update. Falls back to ad-hoc signing (`-`) only on legacy installs that do
/// not yet have a dedicated local signing keychain.
#[cfg(target_os = "macos")]
fn codesign_macos_target(target: &Path, deep: bool) -> anyhow::Result<()> {
    let kc_dir = Path::new("/Library/Application Support/Kestrel");
    let kc_path = kc_dir.join("signing.keychain-db");
    let pass_path = kc_dir.join("signing.pass");

    if kc_path.exists() && pass_path.exists() {
        let pass = std::fs::read_to_string(&pass_path)?.trim().to_string();
        let _ = std::process::Command::new("security")
            .args(["unlock-keychain", "-p", &pass])
            .arg(&kc_path)
            .status();
        let mut cmd = std::process::Command::new("codesign");
        cmd.arg("--force");
        if deep {
            cmd.arg("--deep");
        }
        let status = cmd
            .arg("--keychain")
            .arg(&kc_path)
            .args(["--identifier", "io.kestrel.agent", "--sign", "Kestrel Local Signing"])
            .arg(target)
            .status()?;
        if !status.success() {
            anyhow::bail!(
                "codesign with persistent Kestrel Local Signing identity failed (exit {:?}); aborting update to preserve macOS permissions",
                status.code()
            );
        }
        return Ok(());
    }

    let mut cmd = std::process::Command::new("codesign");
    cmd.arg("--force");
    if deep {
        cmd.arg("--deep");
    }
    let _ = cmd
        .args(["--identifier", "io.kestrel.agent", "--sign", "-"])
        .arg(target)
        .status();
    Ok(())
}

/// Relaunch `exe` cleanly after an in-place swap.
/// - On Windows, detaches stdio (`Stdio::null()`) and sets `CREATE_NO_WINDOW` so processes that
///   called `FreeConsole()` (`--background`) never fail `CreateProcessW` with `ERROR_INVALID_HANDLE`
///   (os error 6), and retries across transient Defender/AV scan locks (`os error 5` / `os error 32`).
fn spawn_relaunched_agent(exe: &Path, args: &[std::ffi::OsString]) -> std::io::Result<std::process::Child> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::Stdio;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let backoffs_ms = [0u64, 200, 350, 500, 750, 1000, 1000, 1000];
        let mut last_err: Option<std::io::Error> = None;
        for delay in backoffs_ms {
            if delay > 0 {
                std::thread::sleep(Duration::from_millis(delay));
            }
            let mut cmd = std::process::Command::new(exe);
            cmd.args(args)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW);
            match cmd.spawn() {
                Ok(child) => return Ok(child),
                Err(e) => {
                    let retryable = matches!(
                        e.raw_os_error(),
                        Some(5) | Some(32) | Some(33) | Some(267)
                    ) || e.kind() == std::io::ErrorKind::PermissionDenied;
                    last_err = Some(e);
                    if !retryable {
                        break;
                    }
                }
            }
        }
        Err(last_err.unwrap_or_else(|| {
            std::io::Error::other("failed to spawn updated agent")
        }))
    }
    #[cfg(not(windows))]
    {
        std::process::Command::new(exe).args(args).spawn()
    }
}

/// Atomically verifies and swaps `current_exe` with `new_bytes`.
/// On Windows, returns `Some(backup_path)` pointing to the moved-aside previous binary so the caller
/// can roll back accurately even if a unique fallback `.old` filename was used.
pub fn apply_verified_binary_swap(
    current_exe: &Path,
    new_bytes: &[u8],
    expected_sha256: &str,
) -> anyhow::Result<Option<PathBuf>> {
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
        opts.mode(0o755);
    }
    {
        let mut f = opts.open(&staging)?;
        f.write_all(new_bytes)?;
        f.sync_all()?;
    }

    // On Apple Silicon macOS, clear any quarantine attribute and sign the brand-new vnode with our
    // persistent local signing identity (or ad-hoc fallback) BEFORE atomic rename so AMFI never
    // kills the relaunched binary and macOS TCC permissions survive updates.
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("xattr")
            .args(["-d", "com.apple.quarantine"])
            .arg(&staging)
            .status();
        if let Err(e) = codesign_macos_target(&staging, false) {
            let _ = std::fs::remove_file(&staging);
            return Err(e);
        }
    }

    #[cfg(unix)]
    {
        // POSIX atomic rename directly replaces destination without unlinking window
        if let Err(e) = std::fs::rename(&staging, current_exe) {
            let _ = std::fs::remove_file(&staging);
            return Err(anyhow::anyhow!("failed atomic binary rename: {}", e));
        }
        // If running inside `Kestrel Host Agent.app/Contents/MacOS/kestrel-agent`, re-sign the
        // enclosing bundle with our persistent certificate so macOS TCC keeps the exact identity.
        #[cfg(target_os = "macos")]
        {
            if let Some(app_bundle) = current_exe
                .parent()
                .and_then(Path::parent)
                .and_then(Path::parent)
                .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("app"))
            {
                let _ = codesign_macos_target(app_bundle, true);
            }
            // Record pre-signing manifest SHA-256 so the next 30s update check sees we already
            // applied this exact build (codesign mutates the on-disk Mach-O SHA-256).
            write_macos_applied_sha(current_exe, expected_sha256);
        }
        Ok(None)
    }

    #[cfg(windows)]
    {
        let mut backup = old_backup_path(current_exe);
        if backup.exists() && std::fs::remove_file(&backup).is_err() {
            // When running under the Windows Session-0 SCM supervisor, the previous `.old` file
            // may still be locked by the supervisor until reboot; pick a unique `.old` name so
            // consecutive self-updates never collide.
            let mut unique_name = current_exe
                .file_name()
                .map(|s| s.to_os_string())
                .unwrap_or_default();
            unique_name.push(format!(".{}.{}.old", std::process::id(), nonce));
            backup = current_exe.with_file_name(unique_name);
        }
        if let Err(e) = std::fs::rename(current_exe, &backup) {
            let _ = std::fs::remove_file(&staging);
            return Err(anyhow::anyhow!("failed moving running binary to backup: {}", e));
        }
        if let Err(e) = std::fs::rename(&staging, current_exe) {
            let _ = std::fs::rename(&backup, current_exe);
            let _ = std::fs::remove_file(&staging);
            return Err(anyhow::anyhow!("failed moving staged binary into place: {}", e));
        }
        Ok(Some(backup))
    }
}

static SELF_EXE_SHA256: std::sync::OnceLock<String> = std::sync::OnceLock::new();

fn sha256_file_streaming(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::Read;
    let file = std::fs::File::open(path)?;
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
    Ok(hex::encode(hasher.finalize()))
}

pub async fn check_and_apply_update(
    control: &AgentControl,
    skip_if_sha: Option<&str>,
) -> UpdateOutcome {
    let current_exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return UpdateOutcome::Skipped(format!("cannot resolve exe path: {}", e)),
    };
    let current_sha = if let Some(cached) = SELF_EXE_SHA256.get() {
        cached.clone()
    } else {
        match sha256_file_streaming(&current_exe) {
            Ok(h) => {
                let _ = SELF_EXE_SHA256.set(h.clone());
                h
            }
            Err(e) => return UpdateOutcome::Skipped(format!("cannot read current exe: {}", e)),
        }
    };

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
    if remote_sha.len() != 64 || !remote_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        return UpdateOutcome::Skipped("invalid sha256 format in manifest".into());
    }
    if remote_sha.eq_ignore_ascii_case(&current_sha) {
        return UpdateOutcome::UpToDate {
            current_sha256: current_sha,
        };
    }
    #[cfg(target_os = "macos")]
    if let Some(applied_sha) = read_macos_applied_sha(&current_exe) {
        if remote_sha.eq_ignore_ascii_case(&applied_sha) {
            return UpdateOutcome::UpToDate {
                current_sha256: applied_sha,
            };
        }
    }
    if skip_if_sha
        .map(|s| s.eq_ignore_ascii_case(remote_sha))
        .unwrap_or(false)
    {
        return UpdateOutcome::Skipped("previously failed update hash".into());
    }
    // Check active remote session AFTER verifying a newer build actually exists on the server,
    // so manual checks during a remote session accurately report UpToDate vs DeferredActiveSession!
    {
        let st = control.status.lock().unwrap();
        if st.active_controller.is_some() {
            return UpdateOutcome::DeferredActiveSession;
        }
    }
    // Fail-closed semver check: reject missing, unparseable, or older remote versions
    let Some(cur_v) = parse_semver_tuple(env!("CARGO_PKG_VERSION")) else {
        return UpdateOutcome::Skipped("invalid local package version".into());
    };
    let Some(rem_v) = entry.version.as_deref().and_then(parse_semver_tuple) else {
        return UpdateOutcome::Skipped("missing or invalid remote version in manifest".into());
    };
    if rem_v < cur_v {
        return UpdateOutcome::Skipped("refusing downgrade to older version".into());
    }
    // Bind manifest entry.filename strictly to the expected platform target_name so a compromised
    // relay cannot cross-substitute a different signed binary under this map key.
    if entry.filename != target_name {
        return UpdateOutcome::Skipped(format!(
            "manifest entry filename '{}' does not match expected '{}'",
            entry.filename, target_name
        ));
    }
    // Compile-time pinned Ed25519 release public key (takes precedence & cannot be disabled via env),
    // falling back to runtime KESTREL_UPDATE_PUBKEY for self-hosted custom build keys.
    let compiled_pub = option_env!("KESTREL_RELEASE_UPDATE_PUBKEY").unwrap_or("").trim();
    let runtime_pub = std::env::var("KESTREL_UPDATE_PUBKEY").unwrap_or_default();
    let effective_pub = if !compiled_pub.is_empty() {
        compiled_pub
    } else {
        runtime_pub.trim()
    };
    if !effective_pub.is_empty() {
        let sig = entry.signature_b64.as_deref().unwrap_or("");
        let msg = format!(
            "kestrel-update-v1|{}|{}|{}",
            entry.version.as_deref().unwrap_or("0.0.0"),
            target_name,
            remote_sha
        );
        if verify_ed25519_b64(effective_pub, msg.as_bytes(), sig).is_err() {
            return UpdateOutcome::Skipped("Ed25519 update signature verification failed".into());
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

    let bin_url = match resolve_same_origin_artifact_url(
        &base_http,
        &entry.download_url,
        target_name,
        allow_http,
    ) {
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

    let backup_path = match apply_verified_binary_swap(&current_exe, &new_bytes, remote_sha) {
        Ok(bp) => bp,
        Err(e) => {
            warn!(error = %e, "self-update swap aborted cleanly");
            return UpdateOutcome::Failed {
                sha256: remote_sha.to_string(),
                reason: e.to_string(),
            };
        }
    };

    info!("Verified Kestrel Host Agent update applied; restarting into updated binary...");
    if is_supervised_by_service_manager() {
        info!("Running under SCM/launchd/systemd supervisor; exiting cleanly so supervisor launches updated binary");
    } else {
        let args: Vec<_> = std::env::args_os().skip(1).collect();
        if let Err(e) = spawn_relaunched_agent(&current_exe, &args) {
            warn!(error = %e, "failed to spawn updated agent; rolling back");
            #[cfg(windows)]
            {
                let backup = backup_path.unwrap_or_else(|| old_backup_path(&current_exe));
                let _ = std::fs::remove_file(&current_exe);
                let _ = std::fs::rename(&backup, &current_exe);
            }
            #[cfg(not(windows))]
            let _ = backup_path;
            return UpdateOutcome::Skipped(format!("relaunch failed: {}", e));
        }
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

        // Track manual triggers explicitly: `watch::Receiver::changed()` marks the value as seen,
        // so calling `has_changed()` afterward would always return false!
        let mut manual_check = false;
        tokio::select! {
            _ = tokio::time::sleep(Duration::from_secs(30)) => {}
            res = trigger_rx.changed() => {
                if res.is_ok() {
                    manual_check = true;
                }
            }
            _ = disconnect_rx.changed() => {
                if *disconnect_rx.borrow() { return; }
            }
        }

        let period = Duration::from_secs(6 * 60 * 60);
        let mut interval = tokio::time::interval_at(tokio::time::Instant::now() + period, period);
        loop {
            if *disconnect_rx.borrow() {
                break;
            }
            if manual_check {
                last_failed_sha = None;
            }

            let mut deferred = false;
            let outcome = check_and_apply_update(&control, last_failed_sha.as_deref()).await;
            match outcome {
                UpdateOutcome::AppliedAndRestarting { new_sha256 } => {
                    let short = &new_sha256[..8.min(new_sha256.len())];
                    {
                        let mut st = control.status.lock().unwrap();
                        st.status_text = format!("Updated to build {} — restarting...", short);
                    }
                    crate::tray::show_balloon(
                        "Kestrel Host Agent Updated",
                        &format!("Installed verified build {}. Restarting agent...", short),
                        false,
                    );
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    crate::tray::close_tray();
                    tokio::time::sleep(Duration::from_millis(250)).await;
                    std::process::exit(0);
                }
                UpdateOutcome::UpToDate { current_sha256 } => {
                    if manual_check {
                        let short = &current_sha256[..8.min(current_sha256.len())];
                        let msg = format!(
                            "Already up to date (v{}, build {}).",
                            env!("CARGO_PKG_VERSION"),
                            short
                        );
                        {
                            let mut st = control.status.lock().unwrap();
                            st.status_text = format!("Up to date ({})", short);
                        }
                        crate::tray::show_balloon("Kestrel Host Agent", &msg, false);
                    }
                }
                UpdateOutcome::DeferredActiveSession => {
                    deferred = true;
                    info!("Update available; deferring until active remote session ends (re-checking in 30s)");
                    if manual_check {
                        {
                            let mut st = control.status.lock().unwrap();
                            st.status_text = "Update ready (waiting for session end)".into();
                        }
                        crate::tray::show_balloon(
                            "Kestrel Update Ready",
                            "A newer agent build is available and will apply automatically once the active remote session disconnects.",
                            false,
                        );
                    }
                }
                UpdateOutcome::Failed { sha256, reason } => {
                    last_failed_sha = Some(sha256);
                    warn!(reason = %reason, "Auto-update rejected/failed; skipping this hash until manual check or new build");
                    if manual_check {
                        let friendly = friendly_update_reason(&reason);
                        {
                            let mut st = control.status.lock().unwrap();
                            st.status_text = "Update failed (hover/check alert)".into();
                        }
                        crate::tray::show_balloon("Kestrel Update Failed", &friendly, true);
                    }
                }
                UpdateOutcome::Skipped(reason) => {
                    if manual_check {
                        warn!(reason = %reason, "Manual update check skipped");
                        let friendly = friendly_update_reason(&reason);
                        {
                            let mut st = control.status.lock().unwrap();
                            st.status_text = "Update skipped (see notification)".into();
                        }
                        crate::tray::show_balloon("Kestrel Update Notice", &friendly, true);
                    }
                }
            }

            manual_check = false;
            if deferred {
                tokio::select! {
                    _ = tokio::time::sleep(Duration::from_secs(30)) => {}
                    res = trigger_rx.changed() => {
                        if res.is_ok() {
                            manual_check = true;
                        }
                    }
                    _ = disconnect_rx.changed() => {
                        if *disconnect_rx.borrow() { break; }
                    }
                }
            } else {
                tokio::select! {
                    _ = interval.tick() => {}
                    res = trigger_rx.changed() => {
                        if res.is_ok() {
                            manual_check = true;
                        }
                    }
                    _ = disconnect_rx.changed() => {
                        if *disconnect_rx.borrow() { break; }
                    }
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
            v[60..64].copy_from_slice(&0x80u32.to_le_bytes());
            v[0x80..0x84].copy_from_slice(b"PE\0\0");
            #[cfg(target_arch = "x86_64")]
            v[0x84..0x86].copy_from_slice(&0x8664u16.to_le_bytes());
            #[cfg(target_arch = "aarch64")]
            v[0x84..0x86].copy_from_slice(&0xAA64u16.to_le_bytes());
            #[cfg(target_arch = "x86")]
            v[0x84..0x86].copy_from_slice(&0x014Cu16.to_le_bytes());
        }
        #[cfg(target_os = "macos")]
        {
            v[0..4].copy_from_slice(&0xCFFA_EDFEu32.to_be_bytes());
            #[cfg(target_arch = "aarch64")]
            v[4..8].copy_from_slice(&0x0100_000Cu32.to_le_bytes());
            #[cfg(target_arch = "x86_64")]
            v[4..8].copy_from_slice(&0x0100_0007u32.to_le_bytes());
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            v[0..4].copy_from_slice(&[0x7F, b'E', b'L', b'F']);
            v[5] = 1; // little-endian
            #[cfg(target_arch = "x86_64")]
            v[18..20].copy_from_slice(&62u16.to_le_bytes());
            #[cfg(target_arch = "aarch64")]
            v[18..20].copy_from_slice(&183u16.to_le_bytes());
            #[cfg(target_arch = "arm")]
            v[18..20].copy_from_slice(&40u16.to_le_bytes());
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

        // Mismatched KESTREL_PUBLIC_URL with valid /api/downloads/<expected> path resolves safely onto same origin
        let resolved = resolve_same_origin_artifact_url(
            "https://kestrel.tailnet.example.com",
            "http://192.0.2.10:8443/api/downloads/kestrel-agent.exe",
            "kestrel-agent.exe",
            false,
        )
        .expect("same-origin fallback for mismatched KESTREL_PUBLIC_URL");
        assert_eq!(
            resolved.as_str(),
            "https://kestrel.tailnet.example.com/api/downloads/kestrel-agent.exe"
        );

        // Arbitrary external path still strictly rejected
        assert!(resolve_same_origin_artifact_url(
            "https://remote.example.com",
            "https://evil.example.net/malware.exe",
            "kestrel-agent.exe",
            false,
        )
        .is_err());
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

        // Consecutive swap must still succeed even if `.old` is held open (e.g. Windows SCM supervisor)
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            let locked_old = std::fs::OpenOptions::new()
                .read(true)
                .share_mode(1) // FILE_SHARE_READ only (no delete), mimicking running .exe image lock
                .open(old_backup_path(&exe))
                .expect("backup .old should exist after first swap");
            let v3 = fake_valid_binary(0x33);
            let v3_sha = sha256_bytes(&v3);
            apply_verified_binary_swap(&exe, &v3, &v3_sha)
                .expect("second swap must succeed via unique fallback .old when .old is locked");
            assert_eq!(std::fs::read(&exe).unwrap(), v3);
            drop(locked_old);
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn friendly_update_reason_distinguishes_relaunch_from_readonly_dir() {
        let relaunch = friendly_update_reason("relaunch failed: Access is denied. (os error 5)");
        assert!(
            !relaunch.to_ascii_lowercase().contains("read-only")
                && !relaunch.to_ascii_lowercase().contains("program files"),
            "relaunch error must not falsely blame read-only Program Files: {}",
            relaunch
        );
        assert!(relaunch.contains("Access is denied"));

        let readonly = friendly_update_reason("failed moving staged binary into place: Access is denied. (os error 5)");
        if cfg!(target_os = "macos") {
            assert!(readonly.contains("macOS install command"), "{}", readonly);
        } else if cfg!(target_os = "linux") {
            assert!(readonly.contains("Linux install command"), "{}", readonly);
        } else {
            assert!(readonly.contains("Program Files"), "{}", readonly);
        }
    }

    #[test]
    fn spawn_relaunched_agent_works_with_detached_stdio() {
        #[cfg(windows)]
        {
            let mut child = spawn_relaunched_agent(
                Path::new("cmd.exe"),
                &[
                    std::ffi::OsString::from("/C"),
                    std::ffi::OsString::from("exit 0"),
                ],
            )
            .expect("spawn_relaunched_agent must succeed cleanly with null stdio");
            let st = child.wait().unwrap();
            assert!(st.success());
        }
        #[cfg(not(windows))]
        {
            let mut child = spawn_relaunched_agent(
                Path::new("/bin/sh"),
                &[
                    std::ffi::OsString::from("-c"),
                    std::ffi::OsString::from("exit 0"),
                ],
            )
            .expect("spawn_relaunched_agent must succeed cleanly");
            let st = child.wait().unwrap();
            assert!(st.success());
        }
    }
}
