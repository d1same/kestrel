#[cfg(windows)]
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use chrono::Utc;
use kestrel_proto::{
    PatchInstallResult, PatchScanReport, PendingPatch, RmmOp, ScriptRunResult, ServiceInfo,
};
use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_OUTPUT_BYTES: usize = 128 * 1024;
const MAX_SERVICES: usize = 400;

/// Entrypoint called by the Host Agent (on a blocking worker thread) for authenticated RMM operations.
pub fn execute_rmm_op(op: RmmOp) -> (bool, String, Option<String>) {
    match op {
        RmmOp::ScanUpdates => {
            let report = scan_updates();
            match serde_json::to_string(&report) {
                Ok(json) => (true, json, None),
                Err(e) => (false, "{}".into(), Some(e.to_string())),
            }
        }
        RmmOp::InstallUpdates {
            packages,
            include_os,
        } => {
            let res = install_updates(&packages, include_os);
            let ok = res.ok;
            let err = if ok { None } else { Some(res.summary.clone()) };
            match serde_json::to_string(&res) {
                Ok(json) => (ok, json, err),
                Err(e) => (false, "{}".into(), Some(e.to_string())),
            }
        }
        RmmOp::ListServices => {
            let services = list_services();
            match serde_json::to_string(&services) {
                Ok(json) => (true, json, None),
                Err(e) => (false, "[]".into(), Some(e.to_string())),
            }
        }
        RmmOp::ServiceAction { name, action } => {
            let (ok, message) = control_service(&name, &action);
            let json = serde_json::json!({
                "ok": ok,
                "name": name,
                "action": action,
                "message": message,
            })
            .to_string();
            (ok, json, if ok { None } else { Some(message) })
        }
        RmmOp::RunScript {
            shell,
            script,
            timeout_secs,
        } => {
            let res = run_script(&shell, &script, timeout_secs);
            let ok = res.ok;
            let err = if res.timed_out {
                Some(format!("Script timed out after {}s", timeout_secs.clamp(5, 300)))
            } else if !ok {
                Some(format!("Script exited with code {}", res.exit_code))
            } else {
                None
            };
            match serde_json::to_string(&res) {
                Ok(json) => (ok, json, err),
                Err(e) => (false, "{}".into(), Some(e.to_string())),
            }
        }
        RmmOp::ListSoftware => {
            let report = crate::rmm_extended::list_installed_software();
            match serde_json::to_string(&report) {
                Ok(json) => (true, json, None),
                Err(e) => (false, "{}".into(), Some(e.to_string())),
            }
        }
        RmmOp::SoftwareAction {
            action,
            package_id,
            manager,
        } => {
            let res = crate::rmm_extended::run_software_action(
                &action,
                &package_id,
                manager.as_deref(),
            );
            let ok = res.ok;
            let err = if ok { None } else { Some(res.summary.clone()) };
            match serde_json::to_string(&res) {
                Ok(json) => (ok, json, err),
                Err(e) => (false, "{}".into(), Some(e.to_string())),
            }
        }
        RmmOp::EventLogs { max_entries, level } => {
            let report = crate::rmm_extended::collect_event_logs(max_entries, &level);
            match serde_json::to_string(&report) {
                Ok(json) => (true, json, None),
                Err(e) => (false, "{}".into(), Some(e.to_string())),
            }
        }
        RmmOp::DiskHealth => {
            let report = crate::rmm_extended::collect_disk_health();
            match serde_json::to_string(&report) {
                Ok(json) => (true, json, None),
                Err(e) => (false, "{}".into(), Some(e.to_string())),
            }
        }
        RmmOp::PowerAction { action } => {
            let (ok, message) = crate::rmm_extended::execute_power_action(&action);
            let json = serde_json::json!({
                "ok": ok,
                "action": action,
                "message": message,
            })
            .to_string();
            (ok, json, if ok { None } else { Some(message) })
        }
    }
}

pub fn is_safe_package_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 160
        && !id.starts_with('-')
        && id.bytes().all(|b| {
            b.is_ascii_alphanumeric()
                || matches!(b, b'.' | b'_' | b'-' | b'+' | b':' | b'@' | b'/')
        })
}

pub fn is_safe_service_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('-')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-' | b'@' | b' '))
}

pub fn is_protected_kestrel_service(name: &str) -> bool {
    let lower = name.trim().to_ascii_lowercase();
    lower.contains("kestrelagent")
        || lower.contains("kestrel-agent")
        || lower.contains("io.kestrel.agent")
}

fn truncate_output(bytes: &[u8]) -> String {
    if bytes.len() <= MAX_OUTPUT_BYTES {
        String::from_utf8_lossy(bytes).into_owned()
    } else {
        let mut s = String::from_utf8_lossy(&bytes[..MAX_OUTPUT_BYTES]).into_owned();
        s.push_str("\n... [output truncated at 128 KB]");
        s
    }
}

pub(crate) fn run_command_bounded(mut cmd: Command, timeout: Duration) -> (bool, i32, String, String, bool) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000);
    }
    cmd.stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (false, -1, String::new(), e.to_string(), false),
    };

    let mut stdout_pipe = child.stdout.take();
    let mut stderr_pipe = child.stderr.take();
    let (out_tx, out_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);
    let (err_tx, err_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(1);

    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut r) = stdout_pipe {
            let mut chunk = [0u8; 4096];
            while let Ok(n) = r.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                if buf.len() < MAX_OUTPUT_BYTES + 1024 {
                    let take = (MAX_OUTPUT_BYTES + 1024 - buf.len()).min(n);
                    buf.extend_from_slice(&chunk[..take]);
                }
            }
        }
        let _ = out_tx.send(buf);
    });

    std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(ref mut r) = stderr_pipe {
            let mut chunk = [0u8; 4096];
            while let Ok(n) = r.read(&mut chunk) {
                if n == 0 {
                    break;
                }
                if buf.len() < MAX_OUTPUT_BYTES + 1024 {
                    let take = (MAX_OUTPUT_BYTES + 1024 - buf.len()).min(n);
                    buf.extend_from_slice(&chunk[..take]);
                }
            }
        }
        let _ = err_tx.send(buf);
    });

    let start = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break Some(st),
            Ok(None) => {
                if start.elapsed() >= timeout {
                    timed_out = true;
                    let _ = child.kill();
                    let _ = child.wait();
                    break None;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };

    // Bounded pipe drain: if a grandchild process inherited stdout/stderr after timeout,
    // never hang forever waiting for EOF (which would permanently exhaust `rmm_sem` permits).
    let drain_wait = if timed_out {
        Duration::from_millis(200)
    } else {
        Duration::from_secs(2)
    };
    let stdout_bytes = out_rx.recv_timeout(drain_wait).unwrap_or_default();
    let stderr_bytes = err_rx.recv_timeout(drain_wait).unwrap_or_default();
    let exit_code = status.and_then(|s| s.code()).unwrap_or(if timed_out { -1 } else { 1 });
    let ok = !timed_out && status.map(|s| s.success()).unwrap_or(false);
    (
        ok,
        exit_code,
        truncate_output(&stdout_bytes),
        truncate_output(&stderr_bytes),
        timed_out,
    )
}

// ---------------------------------------------------------------------------
// Patch Management (Windows winget + WU, macOS softwareupdate + brew, Linux apt/dnf/pacman)
// ---------------------------------------------------------------------------

pub fn parse_winget_upgrade_table(raw: &str) -> Vec<PendingPatch> {
    let mut out = Vec::new();
    let mut in_table = false;
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !in_table {
            if trimmed.starts_with("-----") {
                in_table = true;
            }
            continue;
        }
        if trimmed.ends_with("upgrades available.")
            || trimmed.starts_with("The following packages")
            || trimmed.starts_with("explicit targeting")
        {
            break;
        }
        // Columns are separated by 2+ spaces: Name | Id | Version | Available | Source
        let cols: Vec<&str> = split_columns(trimmed);
        if cols.len() >= 4 {
            let name = cols[0].trim().to_string();
            let id = cols[1].trim().to_string();
            let current = cols[2].trim().to_string();
            let available = cols[3].trim().to_string();
            let source = cols.get(4).map(|s| s.trim()).unwrap_or("winget").to_string();
            if is_safe_package_id(&id) && !available.is_empty() && available != current {
                out.push(PendingPatch {
                    id,
                    name,
                    current_version: current,
                    available_version: available,
                    source,
                    is_security: false,
                });
            }
        }
    }
    out
}

fn split_columns(line: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let bytes = line.as_bytes();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b' ' && i + 1 < bytes.len() && bytes[i + 1] == b' ' {
            if i > start {
                parts.push(&line[start..i]);
            }
            while i < bytes.len() && bytes[i] == b' ' {
                i += 1;
            }
            start = i;
        } else {
            i += 1;
        }
    }
    if start < bytes.len() {
        parts.push(&line[start..]);
    }
    parts
}

pub fn parse_apt_upgradable(raw: &str) -> Vec<PendingPatch> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("Listing") {
            continue;
        }
        // Format: "openssl/noble-security 3.0.13-0ubuntu3.5 amd64 [upgradable from: 3.0.13-0ubuntu3.4]"
        let Some((pkg_part, rest)) = trimmed.split_once(' ') else {
            continue;
        };
        let (pkg_name, pocket) = pkg_part.split_once('/').unwrap_or((pkg_part, "apt"));
        if !is_safe_package_id(pkg_name) {
            continue;
        }
        let mut words = rest.split_whitespace();
        let avail = words.next().unwrap_or("latest").to_string();
        let current = trimmed
            .split("upgradable from: ")
            .nth(1)
            .map(|s| s.trim_end_matches(']').trim().to_string())
            .unwrap_or_else(|| "installed".into());
        let is_security = pocket.to_ascii_lowercase().contains("security");
        out.push(PendingPatch {
            id: pkg_name.to_string(),
            name: pkg_name.to_string(),
            current_version: current,
            available_version: avail,
            source: format!("apt ({})", pocket),
            is_security,
        });
    }
    out
}

/// Resolve `winget.exe` even when running under Windows LocalSystem (`NT AUTHORITY\SYSTEM`),
/// where `%LOCALAPPDATA%\Microsoft\WindowsApps` is absent from Machine `PATH`.
#[cfg(target_os = "windows")]
pub(crate) fn resolve_winget_exe() -> String {
    if let Ok(path_var) = std::env::var("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let cand = dir.join("winget.exe");
            if cand.is_file() {
                return cand.to_string_lossy().to_string();
            }
        }
    }
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    let winapps = std::path::PathBuf::from(pf).join("WindowsApps");
    if let Ok(rd) = std::fs::read_dir(&winapps) {
        let mut candidates: Vec<std::path::PathBuf> = rd
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .map(|n| {
                        n.starts_with("Microsoft.DesktopAppInstaller_")
                            && n.ends_with("__8wekyb3d8bbwe")
                    })
                    .unwrap_or(false)
            })
            .map(|p| p.join("winget.exe"))
            .filter(|p| p.is_file())
            .collect();
        candidates.sort();
        if let Some(latest) = candidates.pop() {
            return latest.to_string_lossy().to_string();
        }
    }
    "winget".to_string()
}

pub fn scan_updates() -> PatchScanReport {
    let checked_at = Utc::now().to_rfc3339();

    #[cfg(target_os = "windows")]
    {
        let mut updates = Vec::new();
        let mut notes = Vec::new();

        // 1. Check winget app upgrades
        let winget_bin = resolve_winget_exe();
        let mut wg_cmd = Command::new(&winget_bin);
        wg_cmd.args([
            "upgrade",
            "--accept-source-agreements",
            "--disable-interactivity",
        ]);
        let (wg_ok, _, wg_out, wg_err, _) = run_command_bounded(wg_cmd, Duration::from_secs(45));
        if wg_ok || !wg_out.is_empty() {
            updates.extend(parse_winget_upgrade_table(&wg_out));
        } else if !wg_err.trim().is_empty() {
            notes.push(format!("winget: {}", wg_err.lines().next().unwrap_or("unavailable")));
        }

        // 2. Check Windows Update pending reboot flag (fast registry check, never stalls)
        let reboot_ps = r#"
$r = (Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\RebootPending') -or
     (Test-Path 'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\WindowsUpdate\Auto Update\RebootRequired')
if ($r) { 'REBOOT_REQUIRED' } else { 'CLEAN' }
"#;
        let mut ps_cmd = Command::new("powershell");
        ps_cmd.args(["-NoProfile", "-NonInteractive", "-Command", reboot_ps]);
        let (_, _, rb_out, _, _) = run_command_bounded(ps_cmd, Duration::from_secs(10));
        let reboot_required = rb_out.contains("REBOOT_REQUIRED");

        // 3. Fast offline-cached Windows Update software search (non-blocking, skips if WUA busy)
        let wu_ps = r#"
try {
  $s = New-Object -ComObject Microsoft.Update.Session
  $searcher = $s.CreateUpdateSearcher()
  $searcher.Online = $false
  $res = $searcher.Search("IsInstalled=0 and IsHidden=0 and Type='Software'")
  $items = @()
  foreach ($u in $res.Updates) {
    $kb = if ($u.KBArticleIDs.Count -gt 0) { "KB" + $u.KBArticleIDs.Item(0) } else { $u.Identity.UpdateID }
    $items += [PSCustomObject]@{
      id = "$kb"
      name = "$($u.Title)"
      is_security = ($u.MsrcSeverity -in @('Critical','Important')) -or ($u.Title -match 'Security|Defender')
    }
  }
  $items | ConvertTo-Json -Compress
} catch { '[]' }
"#;
        let mut wu_cmd = Command::new("powershell");
        wu_cmd.args(["-NoProfile", "-NonInteractive", "-Command", wu_ps]);
        let (wu_ok, _, wu_out, _, _) = run_command_bounded(wu_cmd, Duration::from_secs(20));
        if wu_ok {
            let trimmed = wu_out.trim();
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(trimmed) {
                let arr: Vec<&serde_json::Value> = match &val {
                    serde_json::Value::Array(a) => a.iter().collect(),
                    serde_json::Value::Object(_) => vec![&val],
                    _ => Vec::new(),
                };
                for item in arr {
                    let id = item.get("id").and_then(|v| v.as_str()).unwrap_or("").trim();
                    let name = item.get("name").and_then(|v| v.as_str()).unwrap_or("").trim();
                    let is_sec = item
                        .get("is_security")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(false);
                    if !id.is_empty() && !name.is_empty() {
                        updates.push(PendingPatch {
                            id: id.to_string(),
                            name: name.to_string(),
                            current_version: "installed".into(),
                            available_version: "pending".into(),
                            source: "windows-update".into(),
                            is_security: is_sec,
                        });
                    }
                }
            }
        }

        PatchScanReport {
            checked_at,
            package_manager: "winget + Windows Update".into(),
            updates,
            reboot_required,
            note: if notes.is_empty() {
                None
            } else {
                Some(notes.join("; "))
            },
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut updates = Vec::new();
        let mut notes: Vec<String> = Vec::new();

        // 1. macOS softwareupdate
        let mut su = Command::new("softwareupdate");
        su.args(["-l", "--no-scan"]);
        let (_, _, su_out, _, _) = run_command_bounded(su, Duration::from_secs(30));
        for line in su_out.lines() {
            let t = line.trim();
            if let Some(label) = t.strip_prefix("* Label:") {
                let id = label.trim().to_string();
                let is_sec = id.to_ascii_lowercase().contains("security")
                    || id.to_ascii_lowercase().contains("macos");
                updates.push(PendingPatch {
                    id: id.clone(),
                    name: id,
                    current_version: "installed".into(),
                    available_version: "available".into(),
                    source: "macos-softwareupdate".into(),
                    is_security: is_sec,
                });
            }
        }

        // 2. Homebrew outdated (if installed)
        let brew_path = if std::path::Path::new("/opt/homebrew/bin/brew").exists() {
            Some("/opt/homebrew/bin/brew")
        } else if std::path::Path::new("/usr/local/bin/brew").exists() {
            Some("/usr/local/bin/brew")
        } else {
            None
        };
        if let Some(brew) = brew_path {
            let mut bcmd = Command::new(brew);
            bcmd.args(["outdated", "--json=v2"]);
            let (ok, _, bout, _, _) = run_command_bounded(bcmd, Duration::from_secs(30));
            if ok {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&bout) {
                    if let Some(formulae) = v.get("formulae").and_then(|x| x.as_array()) {
                        for f in formulae {
                            let name = f.get("name").and_then(|x| x.as_str()).unwrap_or("");
                            let cur = f
                                .get("installed_versions")
                                .and_then(|x| x.as_array())
                                .and_then(|a| a.first())
                                .and_then(|x| x.as_str())
                                .unwrap_or("installed");
                            let avail = f
                                .get("current_version")
                                .and_then(|x| x.as_str())
                                .unwrap_or("latest");
                            if !name.is_empty() {
                                updates.push(PendingPatch {
                                    id: name.to_string(),
                                    name: name.to_string(),
                                    current_version: cur.to_string(),
                                    available_version: avail.to_string(),
                                    source: "homebrew".into(),
                                    is_security: false,
                                });
                            }
                        }
                    }
                }
            }
        } else {
            notes.push("Homebrew not installed (checked macOS softwareupdate only)".into());
        }

        PatchScanReport {
            checked_at,
            package_manager: "softwareupdate + brew".into(),
            updates,
            reboot_required: false,
            note: if notes.is_empty() {
                None
            } else {
                Some(notes.join("; "))
            },
        }
    }

    #[cfg(target_os = "linux")]
    {
        let reboot_required = std::path::Path::new("/var/run/reboot-required").exists();
        if std::path::Path::new("/usr/bin/apt").exists() {
            let mut cmd = Command::new("apt");
            cmd.args(["list", "--upgradable"]);
            let (_, _, out, err, _) = run_command_bounded(cmd, Duration::from_secs(30));
            let updates = parse_apt_upgradable(&out);
            PatchScanReport {
                checked_at,
                package_manager: "apt".into(),
                updates,
                reboot_required,
                note: if out.is_empty() && !err.trim().is_empty() {
                    Some(err.lines().next().unwrap_or("").to_string())
                } else {
                    None
                },
            }
        } else if std::path::Path::new("/usr/bin/dnf").exists() {
            let mut cmd = Command::new("dnf");
            cmd.args(["check-update", "-q"]);
            let (_, _, out, _, _) = run_command_bounded(cmd, Duration::from_secs(40));
            let mut updates = Vec::new();
            for line in out.lines() {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 3 && !cols[0].starts_with("Last") && is_safe_package_id(cols[0]) {
                    updates.push(PendingPatch {
                        id: cols[0].to_string(),
                        name: cols[0].to_string(),
                        current_version: "installed".into(),
                        available_version: cols[1].to_string(),
                        source: cols[2].to_string(),
                        is_security: cols[2].to_ascii_lowercase().contains("sec"),
                    });
                }
            }
            PatchScanReport {
                checked_at,
                package_manager: "dnf".into(),
                updates,
                reboot_required,
                note: None,
            }
        } else {
            PatchScanReport {
                checked_at,
                package_manager: "unknown".into(),
                updates: Vec::new(),
                reboot_required,
                note: Some("No supported package manager (apt/dnf) found".into()),
            }
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        PatchScanReport {
            checked_at,
            package_manager: "unsupported".into(),
            updates: Vec::new(),
            reboot_required: false,
            note: Some("Unsupported platform".into()),
        }
    }
}

pub fn install_updates(packages: &[String], include_os: bool) -> PatchInstallResult {
    let valid_pkgs: Vec<&String> = packages
        .iter()
        .filter(|p| is_safe_package_id(p))
        .take(50)
        .collect();
    if !packages.is_empty() && valid_pkgs.is_empty() {
        return PatchInstallResult {
            ok: false,
            installed_count: 0,
            reboot_required: false,
            summary: "Rejected invalid package identifiers".into(),
            output: String::new(),
        };
    }

    #[cfg(target_os = "windows")]
    {
        let mut combined_out = String::new();
        let mut installed_count = 0usize;
        let mut all_ok = true;

        let winget_bin = resolve_winget_exe();
        if valid_pkgs.is_empty() {
            let mut cmd = Command::new(&winget_bin);
            cmd.args([
                "upgrade",
                "--all",
                "--silent",
                "--accept-package-agreements",
                "--accept-source-agreements",
                "--disable-interactivity",
            ]);
            let (ok, _, out, err, timed_out) = run_command_bounded(cmd, Duration::from_secs(240));
            combined_out.push_str(&out);
            if !err.trim().is_empty() {
                combined_out.push('\n');
                combined_out.push_str(&err);
            }
            if ok {
                installed_count = 1;
            } else if timed_out {
                all_ok = false;
            }
        } else {
            for pkg in &valid_pkgs {
                if pkg.starts_with("KB") {
                    continue;
                }
                let mut cmd = Command::new(&winget_bin);
                cmd.args([
                    "upgrade",
                    "--id",
                    pkg.as_str(),
                    "--exact",
                    "--silent",
                    "--accept-package-agreements",
                    "--accept-source-agreements",
                    "--disable-interactivity",
                ]);
                let (ok, _, out, err, _) = run_command_bounded(cmd, Duration::from_secs(120));
                combined_out.push_str(&format!("=== {} ===\n{}\n", pkg, out.trim()));
                if !err.trim().is_empty() {
                    combined_out.push_str(&format!("{}\n", err.trim()));
                }
                if ok {
                    installed_count += 1;
                } else {
                    all_ok = false;
                }
            }
        }

        if include_os {
            let mut uso = Command::new("UsoClient.exe");
            uso.arg("StartInteractiveScan");
            let _ = run_command_bounded(uso, Duration::from_secs(15));
            combined_out.push_str("\nTriggered Windows Update background scan & install.\n");
        }

        let reboot_required = scan_updates().reboot_required;
        PatchInstallResult {
            ok: all_ok,
            installed_count,
            reboot_required,
            summary: if all_ok {
                format!(
                    "Patch operation completed ({} updated{})",
                    installed_count,
                    if reboot_required { ", reboot required" } else { "" }
                )
            } else {
                "One or more package upgrades reported warnings/errors — review output".into()
            },
            output: truncate_output(combined_out.as_bytes()),
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut combined_out = String::new();
        let mut ok_all = true;
        let mut count = 0usize;
        let brew_path = if std::path::Path::new("/opt/homebrew/bin/brew").exists() {
            Some("/opt/homebrew/bin/brew")
        } else if std::path::Path::new("/usr/local/bin/brew").exists() {
            Some("/usr/local/bin/brew")
        } else {
            None
        };
        if let Some(brew) = brew_path {
            let mut cmd = Command::new(brew);
            cmd.arg("upgrade");
            for p in &valid_pkgs {
                cmd.arg(p.as_str());
            }
            let (ok, _, out, err, _) = run_command_bounded(cmd, Duration::from_secs(240));
            combined_out.push_str(&out);
            combined_out.push_str(&err);
            if ok {
                count = valid_pkgs.len().max(1);
            } else {
                ok_all = false;
            }
        }
        if include_os {
            let mut cmd = Command::new("softwareupdate");
            cmd.args(["-i", "-a"]);
            let (ok, _, out, err, _) = run_command_bounded(cmd, Duration::from_secs(240));
            combined_out.push_str(&out);
            combined_out.push_str(&err);
            if !ok {
                ok_all = false;
            }
        }
        PatchInstallResult {
            ok: ok_all,
            installed_count: count,
            reboot_required: combined_out.to_ascii_lowercase().contains("restart"),
            summary: if ok_all {
                "macOS patch operation completed".into()
            } else {
                "macOS patch operation finished with warnings".into()
            },
            output: truncate_output(combined_out.as_bytes()),
        }
    }

    #[cfg(target_os = "linux")]
    {
        let (ok, _, out, err, _) = if std::path::Path::new("/usr/bin/apt-get").exists() {
            let mut cmd = Command::new("apt-get");
            cmd.env("DEBIAN_FRONTEND", "noninteractive");
            if valid_pkgs.is_empty() {
                cmd.args(["upgrade", "-y"]);
            } else {
                cmd.args(["install", "--only-upgrade", "-y"]);
                for p in &valid_pkgs {
                    cmd.arg(p.as_str());
                }
            }
            run_command_bounded(cmd, Duration::from_secs(240))
        } else if std::path::Path::new("/usr/bin/dnf").exists() {
            let mut cmd = Command::new("dnf");
            cmd.args(["upgrade", "-y"]);
            for p in &valid_pkgs {
                cmd.arg(p.as_str());
            }
            run_command_bounded(cmd, Duration::from_secs(240))
        } else {
            (false, 1, String::new(), "No supported package manager found".into(), false)
        };
        let _ = include_os;
        let reboot_required = std::path::Path::new("/var/run/reboot-required").exists();
        let combined = format!("{}\n{}", out, err);
        PatchInstallResult {
            ok,
            installed_count: if ok { valid_pkgs.len().max(1) } else { 0 },
            reboot_required,
            summary: if ok {
                "Linux packages updated cleanly".into()
            } else {
                "Linux package update failed (requires root/sudo privileges)".into()
            },
            output: truncate_output(combined.as_bytes()),
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    {
        let _ = (valid_pkgs, include_os);
        PatchInstallResult {
            ok: false,
            installed_count: 0,
            reboot_required: false,
            summary: "Unsupported platform".into(),
            output: String::new(),
        }
    }
}

// ---------------------------------------------------------------------------
// Remote Services Manager (Windows, macOS, Linux)
// ---------------------------------------------------------------------------

pub fn list_services() -> Vec<ServiceInfo> {
    let mut out = Vec::new();

    #[cfg(target_os = "windows")]
    {
        let ps = r#"
Get-Service | Sort-Object Status, Name | Select-Object -First 400 Name, DisplayName, @{N='Status';E={$_.Status.ToString()}}, @{N='StartType';E={$_.StartType.ToString()}} | ConvertTo-Json -Compress
"#;
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", ps]);
        let (ok, _, stdout, _, _) = run_command_bounded(cmd, Duration::from_secs(15));
        if ok {
            if let Ok(val) = serde_json::from_str::<serde_json::Value>(stdout.trim()) {
                let arr: Vec<&serde_json::Value> = match &val {
                    serde_json::Value::Array(a) => a.iter().collect(),
                    serde_json::Value::Object(_) => vec![&val],
                    _ => Vec::new(),
                };
                for item in arr {
                    out.push(ServiceInfo {
                        name: item.get("Name").and_then(|v| v.as_str()).unwrap_or("").to_string(),
                        display_name: item
                            .get("DisplayName")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        status: item
                            .get("Status")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Unknown")
                            .to_string(),
                        start_type: item
                            .get("StartType")
                            .and_then(|v| v.as_str())
                            .unwrap_or("Unknown")
                            .to_string(),
                    });
                }
            }
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("launchctl");
        cmd.arg("list");
        let (ok, _, stdout, _, _) = run_command_bounded(cmd, Duration::from_secs(10));
        if ok {
            for line in stdout.lines().skip(1) {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 3 {
                    let running = cols[0] != "-";
                    out.push(ServiceInfo {
                        name: cols[2].to_string(),
                        display_name: cols[2].to_string(),
                        status: if running {
                            format!("Running (PID {})", cols[0])
                        } else {
                            "Stopped".into()
                        },
                        start_type: "launchd".into(),
                    });
                }
            }
        }
    }

    #[cfg(target_os = "linux")]
    {
        let mut cmd = Command::new("systemctl");
        cmd.args([
            "list-units",
            "--type=service",
            "--all",
            "--no-pager",
            "--no-legend",
            "--plain",
        ]);
        let (ok, _, stdout, _, _) = run_command_bounded(cmd, Duration::from_secs(10));
        if ok {
            for line in stdout.lines() {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 4 {
                    let name = cols[0].trim_end_matches(".service").to_string();
                    let active = cols[2];
                    let desc = if cols.len() > 4 {
                        cols[4..].join(" ")
                    } else {
                        name.clone()
                    };
                    out.push(ServiceInfo {
                        name,
                        display_name: desc,
                        status: if active == "active" {
                            "Running".into()
                        } else {
                            active.to_string()
                        },
                        start_type: cols[1].to_string(),
                    });
                }
            }
        }
    }

    out.sort_by(|a, b| {
        let a_run = a.status.starts_with("Running");
        let b_run = b.status.starts_with("Running");
        b_run.cmp(&a_run).then_with(|| a.name.to_ascii_lowercase().cmp(&b.name.to_ascii_lowercase()))
    });
    out.truncate(MAX_SERVICES);
    out
}

pub fn control_service(name: &str, action: &str) -> (bool, String) {
    let trimmed = name.trim();
    if !is_safe_service_name(trimmed) {
        return (false, "Invalid service name".into());
    }
    if !matches!(action, "start" | "stop" | "restart") {
        return (false, "Action must be start, stop, or restart".into());
    }
    if is_protected_kestrel_service(trimmed) && action != "start" {
        return (
            false,
            "Refusing to stop or restart Kestrel Host Agent itself (prevents remote lockout)"
                .into(),
        );
    }

    #[cfg(target_os = "windows")]
    {
        let safe_lit = trimmed.replace('\'', "''");
        // PowerShell's `Start-Service` does NOT accept `-Force` (throws ParameterBindingException).
        let ps = match action {
            "start" => format!("Start-Service -Name '{}' -ErrorAction Stop", safe_lit),
            "stop" => format!("Stop-Service -Name '{}' -Force -ErrorAction Stop", safe_lit),
            "restart" => format!("Restart-Service -Name '{}' -Force -ErrorAction Stop", safe_lit),
            _ => unreachable!(),
        };
        let mut cmd = Command::new("powershell");
        cmd.args(["-NoProfile", "-NonInteractive", "-Command", &ps]);
        let (ok, _, _, err, _) = run_command_bounded(cmd, Duration::from_secs(30));
        if ok {
            (true, format!("Service '{}' {} succeeded", trimmed, action))
        } else {
            (
                false,
                err.lines()
                    .find(|l| !l.trim().is_empty())
                    .unwrap_or("Service operation failed (Administrator privileges required)")
                    .to_string(),
            )
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("launchctl");
        match action {
            "start" => {
                cmd.args(["start", trimmed]);
            }
            "stop" => {
                cmd.args(["stop", trimmed]);
            }
            "restart" => {
                let _ = run_command_bounded(
                    {
                        let mut c = Command::new("launchctl");
                        c.args(["stop", trimmed]);
                        c
                    },
                    Duration::from_secs(10),
                );
                cmd.args(["start", trimmed]);
            }
            _ => unreachable!(),
        }
        let (ok, _, _, err, _) = run_command_bounded(cmd, Duration::from_secs(15));
        if ok {
            (true, format!("launchd service '{}' {} succeeded", trimmed, action))
        } else {
            (false, if err.trim().is_empty() { "launchctl command failed".into() } else { err })
        }
    }

    #[cfg(target_os = "linux")]
    {
        let mut cmd = Command::new("systemctl");
        cmd.args([action, trimmed]);
        let (ok, _, _, err, _) = run_command_bounded(cmd, Duration::from_secs(20));
        if ok {
            (true, format!("systemd service '{}' {} succeeded", trimmed, action))
        } else {
            (false, if err.trim().is_empty() { "systemctl command failed".into() } else { err })
        }
    }

    #[cfg(not(any(target_os = "windows", target_os = "macos", target_os = "linux")))]
    (false, "Service control unsupported on this OS".into())
}

// ---------------------------------------------------------------------------
// Saved Script Runner (PowerShell UTF-16LE EncodedCommand, cmd, bash, sh)
// ---------------------------------------------------------------------------

pub fn run_script(shell: &str, script: &str, timeout_secs: u16) -> ScriptRunResult {
    let t0 = Instant::now();
    if script.trim().is_empty() {
        return ScriptRunResult {
            ok: false,
            exit_code: 1,
            stdout: String::new(),
            stderr: "Script body is empty".into(),
            duration_ms: 0,
            timed_out: false,
        };
    }
    if script.len() > 64 * 1024 {
        return ScriptRunResult {
            ok: false,
            exit_code: 1,
            stdout: String::new(),
            stderr: "Script exceeds 64 KB limit".into(),
            duration_ms: 0,
            timed_out: false,
        };
    }

    let timeout = Duration::from_secs(timeout_secs.clamp(5, 300) as u64);
    let shell_norm = shell.trim().to_ascii_lowercase();

    let cmd_res: Result<Command, String> = match shell_norm.as_str() {
        "powershell" | "pwsh" => {
            #[cfg(windows)]
            {
                let wrapped = format!("$ProgressPreference = 'SilentlyContinue'\n{}", script);
                let utf16: Vec<u8> = wrapped
                    .encode_utf16()
                    .flat_map(|u| u.to_le_bytes())
                    .collect();
                let encoded = B64.encode(utf16);
                let mut c = Command::new("powershell");
                c.args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded]);
                Ok(c)
            }
            #[cfg(not(windows))]
            {
                let mut c = Command::new("pwsh");
                c.args(["-NoProfile", "-NonInteractive", "-Command", script]);
                Ok(c)
            }
        }
        "cmd" => {
            #[cfg(windows)]
            {
                let mut c = Command::new("cmd");
                c.args(["/C", script]);
                Ok(c)
            }
            #[cfg(not(windows))]
            Err("cmd.exe is Windows-only; use bash or sh on macOS/Linux".into())
        }
        "bash" => {
            let mut c = Command::new("bash");
            c.args(["-c", script]);
            Ok(c)
        }
        "sh" => {
            let mut c = Command::new("sh");
            c.args(["-c", script]);
            Ok(c)
        }
        "auto" | "" => {
            #[cfg(windows)]
            {
                let wrapped = format!("$ProgressPreference = 'SilentlyContinue'\n{}", script);
                let utf16: Vec<u8> = wrapped
                    .encode_utf16()
                    .flat_map(|u| u.to_le_bytes())
                    .collect();
                let encoded = B64.encode(utf16);
                let mut c = Command::new("powershell");
                c.args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded]);
                Ok(c)
            }
            #[cfg(not(windows))]
            {
                let mut c = Command::new("bash");
                c.args(["-c", script]);
                Ok(c)
            }
        }
        _ => Err(format!("Unsupported shell '{}'", shell)),
    };

    match cmd_res {
        Ok(cmd) => {
            let (ok, exit_code, stdout, mut stderr, timed_out) = run_command_bounded(cmd, timeout);
            if ok && stderr.trim_start().starts_with("#< CLIXML") && !stderr.contains("S=\"Error\"")
            {
                stderr.clear();
            }
            ScriptRunResult {
                ok,
                exit_code,
                stdout,
                stderr,
                duration_ms: t0.elapsed().as_millis() as u64,
                timed_out,
            }
        }
        Err(msg) => ScriptRunResult {
            ok: false,
            exit_code: 1,
            stdout: String::new(),
            stderr: msg,
            duration_ms: t0.elapsed().as_millis() as u64,
            timed_out: false,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn winget_and_apt_parsers_extract_patches_cleanly() {
        let winget_sample = r#"
Name                                    Id                            Version    Available  Source
--------------------------------------------------------------------------------------------------
7-Zip 24.08 (x64)                       7zip.7zip                     24.08      24.09      winget
Git                                     Git.Git                       2.46.0     2.47.1     winget
2 upgrades available.
"#;
        let wg = parse_winget_upgrade_table(winget_sample);
        assert_eq!(wg.len(), 2);
        assert_eq!(wg[0].id, "7zip.7zip");
        assert_eq!(wg[0].available_version, "24.09");
        assert_eq!(wg[1].id, "Git.Git");

        let apt_sample = r#"Listing...
openssl/noble-security 3.0.13-0ubuntu3.5 amd64 [upgradable from: 3.0.13-0ubuntu3.4]
curl/noble-updates 8.5.0-2ubuntu10.6 amd64 [upgradable from: 8.5.0-2ubuntu10.5]
"#;
        let apt = parse_apt_upgradable(apt_sample);
        assert_eq!(apt.len(), 2);
        assert!(apt[0].is_security);
        assert!(!apt[1].is_security);
        assert_eq!(apt[0].current_version, "3.0.13-0ubuntu3.4");
    }

    #[test]
    fn service_and_package_validators_block_injection_and_self_lockout() {
        assert!(is_safe_package_id("Microsoft.PowerToys"));
        assert!(!is_safe_package_id("foo; rm -rf /"));
        assert!(!is_safe_package_id("--all"));

        assert!(is_safe_service_name("Spooler"));
        assert!(!is_safe_service_name("Spooler; calc.exe"));

        let (ok, msg) = control_service("KestrelAgent", "stop");
        assert!(!ok);
        assert!(msg.contains("Refusing"));
    }

    #[test]
    fn script_runner_executes_cross_platform_auto_shell() {
        let res = run_script("auto", "echo kestrel_rmm_ok", 60);
        assert!(
            res.ok,
            "exit_code={} timed_out={} stderr={}",
            res.exit_code, res.timed_out, res.stderr
        );
        assert!(res.stdout.contains("kestrel_rmm_ok"));
        assert!(!res.timed_out);
    }
}
