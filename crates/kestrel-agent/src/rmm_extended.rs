use crate::rmm::{is_safe_package_id, run_command_bounded};
use chrono::Utc;
use kestrel_proto::{
    DiskHealthItem, DiskHealthReport, EventLogsReport, InstalledSoftwareItem, SoftwareActionResult,
    SoftwareInventoryReport, SystemEventEntry,
};
use std::process::Command;
use std::time::Duration;

const MAX_SOFTWARE_ITEMS: usize = 500;
const MAX_EVENT_ENTRIES: usize = 200;

#[cfg(windows)]
fn win_sys_exe(rel: &str) -> std::path::PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
    std::path::PathBuf::from(root).join("System32").join(rel)
}

#[cfg(windows)]
fn win_powershell_encoded(script: &str) -> Command {
    use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
    let wrapped = format!("$ProgressPreference = 'SilentlyContinue'\n{}", script);
    let utf16: Vec<u8> = wrapped
        .encode_utf16()
        .flat_map(|u| u.to_le_bytes())
        .collect();
    let encoded = B64.encode(utf16);
    let mut cmd = Command::new(win_sys_exe(r"WindowsPowerShell\v1.0\powershell.exe"));
    cmd.args(["-NoProfile", "-NonInteractive", "-EncodedCommand", &encoded]);
    cmd
}

// ---------------------------------------------------------------------------
// Software Inventory & Remote Install / Uninstall
// ---------------------------------------------------------------------------

pub fn parse_json_software_items(raw: &str, default_source: &str) -> Vec<InstalledSoftwareItem> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let val: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let arr: Vec<&serde_json::Value> = match &val {
        serde_json::Value::Array(a) => a.iter().collect(),
        serde_json::Value::Object(_) => vec![&val],
        _ => return Vec::new(),
    };
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for item in arr {
        let name = item
            .get("name")
            .or_else(|| item.get("DisplayName"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        if name.is_empty() {
            continue;
        }
        let version = item
            .get("version")
            .or_else(|| item.get("DisplayVersion"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let publisher = item
            .get("publisher")
            .or_else(|| item.get("Publisher"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let package_id = item
            .get("package_id")
            .or_else(|| item.get("PackageId"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let install_date = item
            .get("install_date")
            .or_else(|| item.get("InstallDate"))
            .and_then(|v| v.as_str())
            .unwrap_or("")
            .trim()
            .to_string();
        let source = item
            .get("source")
            .and_then(|v| v.as_str())
            .unwrap_or(default_source)
            .to_string();
        let dedupe_key = format!("{}|{}", name.to_ascii_lowercase(), version);
        if seen.insert(dedupe_key) {
            out.push(InstalledSoftwareItem {
                name,
                version,
                publisher,
                package_id,
                source,
                install_date,
            });
            if out.len() >= MAX_SOFTWARE_ITEMS {
                break;
            }
        }
    }
    out.sort_by_key(|a| a.name.to_ascii_lowercase());
    out
}

pub fn parse_dpkg_software_lines(raw: &str) -> Vec<InstalledSoftwareItem> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 2 {
            let pkg = parts[0].trim();
            let ver = parts[1].trim();
            if !pkg.is_empty() {
                out.push(InstalledSoftwareItem {
                    name: pkg.to_string(),
                    version: ver.to_string(),
                    publisher: parts.get(2).map(|s| s.trim()).unwrap_or("").to_string(),
                    package_id: pkg.to_string(),
                    source: "apt".to_string(),
                    install_date: String::new(),
                });
                if out.len() >= MAX_SOFTWARE_ITEMS {
                    break;
                }
            }
        }
    }
    out.sort_by_key(|a| a.name.to_ascii_lowercase());
    out
}

pub fn parse_brew_software_lines(raw: &str) -> Vec<InstalledSoftwareItem> {
    let mut out = Vec::new();
    for line in raw.lines() {
        let mut parts = line.split_whitespace();
        let Some(pkg) = parts.next() else { continue };
        let ver = parts.next().unwrap_or("");
        out.push(InstalledSoftwareItem {
            name: pkg.to_string(),
            version: ver.to_string(),
            publisher: "Homebrew".to_string(),
            package_id: pkg.to_string(),
            source: "brew".to_string(),
            install_date: String::new(),
        });
        if out.len() >= MAX_SOFTWARE_ITEMS {
            break;
        }
    }
    out
}

pub fn list_installed_software() -> SoftwareInventoryReport {
    let checked = Utc::now().to_rfc3339();
    #[cfg(windows)]
    {
        let script = r#"
$paths = @(
  'HKLM:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*',
  'HKLM:\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall\*',
  'HKCU:\SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall\*'
)
$items = Get-ItemProperty $paths -ErrorAction SilentlyContinue |
  Where-Object { $_.DisplayName -and -not $_.SystemComponent } |
  Select-Object -First 500 @{n='name';e={[string]$_.DisplayName}},
    @{n='version';e={[string]$_.DisplayVersion}},
    @{n='publisher';e={[string]$_.Publisher}},
    @{n='package_id';e={[string]$_.PSChildName}},
    @{n='install_date';e={[string]$_.InstallDate}},
    @{n='source';e={'registry'}}
@($items) | ConvertTo-Json -Compress -Depth 3
"#;
        let (ok, _, stdout, stderr, _) =
            run_command_bounded(win_powershell_encoded(script), Duration::from_secs(30));
        let items = parse_json_software_items(&stdout, "registry");
        SoftwareInventoryReport {
            collected_at: checked,
            package_manager: "winget".into(),
            items,
            note: if ok { None } else { Some(stderr) },
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut items = Vec::new();
        if let Ok(entries) = std::fs::read_dir("/Applications") {
            for entry in entries.flatten() {
                let p = entry.path();
                if p.extension().and_then(|e| e.to_str()) != Some("app") {
                    continue;
                }
                let name = p
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .unwrap_or("")
                    .to_string();
                let plist = p.join("Contents/Info.plist");
                let mut cmd = Command::new("/usr/bin/defaults");
                cmd.args(["read", &plist.to_string_lossy(), "CFBundleShortVersionString"]);
                let (_, _, ver_out, _, _) = run_command_bounded(cmd, Duration::from_secs(3));
                items.push(InstalledSoftwareItem {
                    name: name.clone(),
                    version: ver_out.trim().to_string(),
                    publisher: "macOS Application".into(),
                    package_id: name,
                    source: "app".into(),
                    install_date: String::new(),
                });
                if items.len() >= MAX_SOFTWARE_ITEMS {
                    break;
                }
            }
        }
        for brew in ["/opt/homebrew/bin/brew", "/usr/local/bin/brew"] {
            if std::path::Path::new(brew).exists() {
                let mut cmd = Command::new(brew);
                cmd.args(["list", "--versions"]);
                let (ok, _, stdout, _, _) = run_command_bounded(cmd, Duration::from_secs(15));
                if ok {
                    for b in parse_brew_software_lines(&stdout) {
                        if items.len() < MAX_SOFTWARE_ITEMS {
                            items.push(b);
                        }
                    }
                }
                break;
            }
        }
        items.sort_by_key(|a| a.name.to_ascii_lowercase());
        SoftwareInventoryReport {
            collected_at: checked,
            package_manager: "brew".into(),
            items,
            note: None,
        }
    }

    #[cfg(target_os = "linux")]
    {
        let mut dpkg = Command::new("dpkg-query");
        dpkg.args(["-W", "-f=${Package}\t${Version}\t${Maintainer}\n"]);
        let (ok, _, stdout, _, _) = run_command_bounded(dpkg, Duration::from_secs(20));
        if ok && !stdout.trim().is_empty() {
            return SoftwareInventoryReport {
                collected_at: checked,
                package_manager: "apt".into(),
                items: parse_dpkg_software_lines(&stdout),
                note: None,
            };
        }
        let mut rpm = Command::new("rpm");
        rpm.args(["-qa", "--qf", "%{NAME}\t%{VERSION}-%{RELEASE}\t%{VENDOR}\n"]);
        let (ok2, _, stdout2, stderr2, _) = run_command_bounded(rpm, Duration::from_secs(20));
        SoftwareInventoryReport {
            collected_at: checked,
            package_manager: "dnf".into(),
            items: if ok2 {
                parse_dpkg_software_lines(&stdout2)
            } else {
                Vec::new()
            },
            note: if ok2 { None } else { Some(stderr2) },
        }
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    SoftwareInventoryReport {
        collected_at: checked,
        package_manager: "unknown".into(),
        items: Vec::new(),
        note: Some("Unsupported OS".into()),
    }
}

pub fn run_software_action(
    action: &str,
    package_id: &str,
    _manager: Option<&str>,
) -> SoftwareActionResult {
    let act = action.trim().to_ascii_lowercase();
    if act != "install" && act != "uninstall" {
        return SoftwareActionResult {
            ok: false,
            action: act,
            package_id: package_id.to_string(),
            summary: "Action must be 'install' or 'uninstall'".into(),
            output: String::new(),
        };
    }
    if !is_safe_package_id(package_id) {
        return SoftwareActionResult {
            ok: false,
            action: act,
            package_id: package_id.to_string(),
            summary: format!("Rejected invalid package ID '{}'", package_id),
            output: String::new(),
        };
    }

    #[cfg(windows)]
    {
        let winget_bin = crate::rmm::resolve_winget_exe();
        let mut cmd = Command::new(&winget_bin);
        if act == "install" {
            cmd.args([
                "install",
                "--id",
                package_id,
                "--exact",
                "--silent",
                "--accept-package-agreements",
                "--accept-source-agreements",
            ]);
        } else {
            cmd.args(["uninstall", "--id", package_id, "--exact", "--silent"]);
        }
        let (ok, code, stdout, stderr, timed_out) =
            run_command_bounded(cmd, Duration::from_secs(240));
        let combined = format!("{}\n{}", stdout.trim(), stderr.trim()).trim().to_string();
        SoftwareActionResult {
            ok,
            action: act.clone(),
            package_id: package_id.to_string(),
            summary: if timed_out {
                format!("winget {} timed out", act)
            } else if ok {
                format!("winget {} {} succeeded", act, package_id)
            } else {
                format!("winget {} {} exited with code {}", act, package_id, code)
            },
            output: combined,
        }
    }

    #[cfg(target_os = "macos")]
    {
        let brew = if std::path::Path::new("/opt/homebrew/bin/brew").exists() {
            "/opt/homebrew/bin/brew"
        } else {
            "/usr/local/bin/brew"
        };
        let mut cmd = Command::new(brew);
        cmd.args([act.as_str(), package_id]);
        let (ok, code, stdout, stderr, timed_out) =
            run_command_bounded(cmd, Duration::from_secs(240));
        let combined = format!("{}\n{}", stdout.trim(), stderr.trim()).trim().to_string();
        SoftwareActionResult {
            ok,
            action: act.clone(),
            package_id: package_id.to_string(),
            summary: if timed_out {
                format!("brew {} timed out", act)
            } else if ok {
                format!("brew {} {} succeeded", act, package_id)
            } else {
                format!("brew {} {} exited with code {}", act, package_id, code)
            },
            output: combined,
        }
    }

    #[cfg(target_os = "linux")]
    {
        let (mgr, cmd) = if std::path::Path::new("/usr/bin/apt-get").exists() {
            let mut c = Command::new("apt-get");
            c.env("DEBIAN_FRONTEND", "noninteractive");
            if act == "install" {
                c.args(["install", "-y", "--", package_id]);
            } else {
                c.args(["remove", "-y", "--", package_id]);
            }
            ("apt-get", c)
        } else {
            let mut c = Command::new("dnf");
            if act == "install" {
                c.args(["install", "-y", "--", package_id]);
            } else {
                c.args(["remove", "-y", "--", package_id]);
            }
            ("dnf", c)
        };
        let (ok, code, stdout, stderr, timed_out) =
            run_command_bounded(cmd, Duration::from_secs(240));
        let combined = format!("{}\n{}", stdout.trim(), stderr.trim()).trim().to_string();
        SoftwareActionResult {
            ok,
            action: act.clone(),
            package_id: package_id.to_string(),
            summary: if timed_out {
                format!("{} {} timed out", mgr, act)
            } else if ok {
                format!("{} {} {} succeeded", mgr, act, package_id)
            } else {
                format!("{} {} {} exited with code {}", mgr, act, package_id, code)
            },
            output: combined,
        }
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    SoftwareActionResult {
        ok: false,
        action: act,
        package_id: package_id.to_string(),
        summary: "Unsupported OS".into(),
        output: String::new(),
    }
}

// ---------------------------------------------------------------------------
// Event Logs Viewer (Windows Event Log / macOS Unified Log / Linux journalctl)
// ---------------------------------------------------------------------------

pub fn parse_json_event_entries(raw: &str) -> Vec<SystemEventEntry> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Vec::new();
    }
    let val: serde_json::Value = match serde_json::from_str(trimmed) {
        Ok(v) => v,
        Err(_) => return Vec::new(),
    };
    let arr: Vec<&serde_json::Value> = match &val {
        serde_json::Value::Array(a) => a.iter().collect(),
        serde_json::Value::Object(_) => vec![&val],
        _ => return Vec::new(),
    };
    arr.into_iter()
        .take(MAX_EVENT_ENTRIES)
        .map(|v| SystemEventEntry {
            timestamp: v
                .get("timestamp")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .to_string(),
            level: v
                .get("level")
                .and_then(|s| s.as_str())
                .unwrap_or("info")
                .to_ascii_lowercase(),
            source: v
                .get("source")
                .and_then(|s| s.as_str())
                .unwrap_or("system")
                .to_string(),
            event_id: v
                .get("event_id")
                .and_then(|x| {
                    x.as_str()
                        .map(|s| s.to_string())
                        .or_else(|| x.as_i64().map(|n| n.to_string()))
                })
                .filter(|s| !s.is_empty()),
            message: v
                .get("message")
                .and_then(|s| s.as_str())
                .unwrap_or("")
                .chars()
                .take(400)
                .collect(),
        })
        .collect()
}

pub fn parse_journalctl_lines(raw: &str, default_level: &str) -> Vec<SystemEventEntry> {
    let mut out = Vec::new();
    for line in raw.lines().rev() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with("-- ") {
            continue;
        }
        let mut parts = trimmed.splitn(4, ' ');
        let ts = parts.next().unwrap_or("").to_string();
        let _host = parts.next().unwrap_or("");
        let src = parts.next().unwrap_or("systemd").trim_end_matches(':').to_string();
        let msg = parts.next().unwrap_or(trimmed).chars().take(400).collect();
        out.push(SystemEventEntry {
            timestamp: ts,
            level: default_level.to_string(),
            source: src,
            event_id: None,
            message: msg,
        });
        if out.len() >= MAX_EVENT_ENTRIES {
            break;
        }
    }
    out
}

pub fn collect_event_logs(max_entries: u16, level: &str) -> EventLogsReport {
    let limit = (max_entries as usize).clamp(10, MAX_EVENT_ENTRIES);
    let level_norm = match level.trim().to_ascii_lowercase().as_str() {
        "warning" | "warn" => "warning",
        "all" | "info" => "all",
        _ => "error",
    };
    let collected_at = Utc::now().to_rfc3339();

    #[cfg(windows)]
    {
        let level_filter = match level_norm {
            "error" => "1,2",
            "warning" => "1,2,3",
            _ => "1,2,3,4",
        };
        let script = format!(
            r#"
$events = Get-WinEvent -FilterHashtable @{{ LogName=@('System','Application'); Level=@({levels}) }} -MaxEvents {limit} -ErrorAction SilentlyContinue |
  Select-Object @{{n='timestamp';e={{$_.TimeCreated.ToUniversalTime().ToString('o')}}}},
    @{{n='level';e={{switch($_.Level){{1{{'critical'}}2{{'error'}}3{{'warning'}}default{{'info'}}}}}}}},
    @{{n='source';e={{[string]$_.ProviderName}}}},
    @{{n='event_id';e={{[string]$_.Id}}}},
    @{{n='message';e={{(([string]$_.Message) -replace '\s+',' ').Trim()}}}}
@($events) | ConvertTo-Json -Compress -Depth 3
"#,
            levels = level_filter,
            limit = limit
        );
        let (ok, _, stdout, stderr, _) =
            run_command_bounded(win_powershell_encoded(&script), Duration::from_secs(20));
        EventLogsReport {
            collected_at,
            log_source: "Windows Event Log (System & Application)".into(),
            entries: parse_json_event_entries(&stdout),
            note: if ok { None } else { Some(stderr) },
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut cmd = Command::new("/usr/bin/log");
        cmd.args([
            "show",
            "--last",
            "15m",
            "--style",
            "compact",
            "--predicate",
            if level_norm == "error" {
                "messageType == 16 OR messageType == 17"
            } else {
                "messageType >= 2"
            },
        ]);
        let (ok, _, stdout, stderr, _) = run_command_bounded(cmd, Duration::from_secs(20));
        // Compact format: `YYYY-MM-DD HH:MM:SS.mmm Ty Proc[PID:TID] message`
        let mut entries = Vec::new();
        for line in stdout.lines().rev() {
            let trimmed = line.trim();
            if trimmed.is_empty() || trimmed.starts_with("Timestamp") || trimmed.starts_with("Filtering") {
                continue;
            }
            let parts: Vec<&str> = trimmed.splitn(5, char::is_whitespace).collect();
            if parts.len() >= 5 {
                let ts = format!("{} {}", parts[0], parts[1]);
                let lvl = match parts[2] {
                    "F" => "critical",
                    "E" => "error",
                    "W" => "warning",
                    _ => level_norm,
                };
                let src = parts[3].split('[').next().unwrap_or(parts[3]).to_string();
                let msg: String = parts[4].trim().chars().take(400).collect();
                entries.push(SystemEventEntry {
                    timestamp: ts,
                    level: lvl.to_string(),
                    source: src,
                    event_id: None,
                    message: msg,
                });
                if entries.len() >= limit {
                    break;
                }
            }
        }
        EventLogsReport {
            collected_at,
            log_source: "macOS Unified Log".into(),
            entries,
            note: if ok { None } else { Some(stderr) },
        }
    }

    #[cfg(target_os = "linux")]
    {
        let prio = match level_norm {
            "error" => "0..3",
            "warning" => "0..4",
            _ => "0..6",
        };
        let mut cmd = Command::new("journalctl");
        cmd.args([
            "-p",
            prio,
            "-n",
            &limit.to_string(),
            "--no-pager",
            "--output=short-iso",
        ]);
        let (ok, _, stdout, stderr, _) = run_command_bounded(cmd, Duration::from_secs(15));
        EventLogsReport {
            collected_at,
            log_source: "systemd journalctl".into(),
            entries: parse_journalctl_lines(&stdout, level_norm),
            note: if ok { None } else { Some(stderr) },
        }
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    EventLogsReport {
        collected_at,
        log_source: "Unknown".into(),
        entries: Vec::new(),
        note: Some("Unsupported OS".into()),
    }
}

// ---------------------------------------------------------------------------
// Disk SMART Health & Full-Disk Encryption (BitLocker / FileVault / LUKS)
// ---------------------------------------------------------------------------

pub fn parse_bitlocker_status(raw: &str) -> (String, String) {
    let lower = raw.to_ascii_lowercase();
    if lower.contains("protection on") || lower.contains("fullyencrypted") || lower.contains("fully encrypted") {
        ("Enabled".into(), "BitLocker protection active".into())
    } else if lower.contains("encryption in progress") || lower.contains("encryptioninprogress") {
        ("Encrypting".into(), "BitLocker encryption in progress".into())
    } else if lower.contains("protection off") || lower.contains("fullydecrypted") || lower.contains("fully decrypted") {
        ("Disabled".into(), "BitLocker not protecting OS volume".into())
    } else {
        ("Unknown".into(), raw.trim().chars().take(160).collect())
    }
}

pub fn collect_disk_health() -> DiskHealthReport {
    let collected_at = Utc::now().to_rfc3339();
    #[cfg(windows)]
    {
        let script = r#"
$encStatus = 'Unknown'
$encDetail = ''
try {
  $bl = Get-BitLockerVolume -MountPoint $env:SystemDrive -ErrorAction Stop
  if ($bl.ProtectionStatus -eq 'On' -or $bl.ProtectionStatus -eq 1) {
    $encStatus = 'Enabled'
    $encDetail = "BitLocker $($bl.VolumeStatus) ($($bl.EncryptionPercentage)%)"
  } else {
    $encStatus = 'Disabled'
    $encDetail = "BitLocker $($bl.VolumeStatus)"
  }
} catch {
  $out = & "$env:SystemRoot\System32\manage-bde.exe" -status $env:SystemDrive 2>&1 | Out-String
  $encDetail = $out
}
$disks = @()
try {
  $pds = Get-PhysicalDisk -ErrorAction Stop
  foreach ($d in $pds) {
    $temp = $null; $wear = $null; $poh = $null
    try {
      $rel = $d | Get-StorageReliabilityCounter -ErrorAction Stop
      if ($rel.Temperature -gt 0) { $temp = [int]$rel.Temperature }
      if ($null -ne $rel.Wear) { $wear = [int]$rel.Wear }
      if ($null -ne $rel.PowerOnHours) { $poh = [int64]$rel.PowerOnHours }
    } catch {}
    $disks += [pscustomobject]@{
      name = "Disk $($d.DeviceId)"
      model = [string]$d.FriendlyName
      media_type = [string]$d.MediaType
      health_status = [string]$d.HealthStatus
      size_gb = [math]::Round(($d.Size / 1GB), 1)
      temperature_c = $temp
      wear_percent = $wear
      power_on_hours = $poh
    }
  }
} catch {}
[pscustomobject]@{
  encryption_status = $encStatus
  encryption_details = $encDetail
  disks = $disks
} | ConvertTo-Json -Compress -Depth 4
"#;
        let (ok, _, stdout, stderr, _) =
            run_command_bounded(win_powershell_encoded(script), Duration::from_secs(20));
        if ok {
            if let Ok(v) = serde_json::from_str::<serde_json::Value>(stdout.trim()) {
                let raw_status = v
                    .get("encryption_status")
                    .and_then(|s| s.as_str())
                    .unwrap_or("Unknown")
                    .to_string();
                let raw_detail = v
                    .get("encryption_details")
                    .and_then(|s| s.as_str())
                    .unwrap_or("")
                    .to_string();
                let (encryption_status, encryption_details) = if raw_status == "Unknown" {
                    parse_bitlocker_status(&raw_detail)
                } else {
                    (raw_status, raw_detail)
                };
                let disks: Vec<DiskHealthItem> = v
                    .get("disks")
                    .and_then(|d| serde_json::from_value(d.clone()).ok())
                    .unwrap_or_default();
                return DiskHealthReport {
                    collected_at,
                    encryption_status,
                    encryption_details,
                    disks,
                    note: None,
                };
            }
        }
        DiskHealthReport {
            collected_at,
            encryption_status: "Unknown".into(),
            encryption_details: stderr.trim().chars().take(200).collect(),
            disks: Vec::new(),
            note: Some("Run as Administrator/Service for full BitLocker & SMART counters".into()),
        }
    }

    #[cfg(target_os = "macos")]
    {
        let mut fde = Command::new("/usr/bin/fdesetup");
        fde.arg("status");
        let (_, _, fde_out, _, _) = run_command_bounded(fde, Duration::from_secs(5));
        let lower = fde_out.to_ascii_lowercase();
        let encryption_status = if lower.contains("filevault is on") {
            "Enabled".into()
        } else if lower.contains("filevault is off") {
            "Disabled".into()
        } else {
            "Unknown".into()
        };
        let mut di = Command::new("/usr/sbin/diskutil");
        di.args(["info", "/"]);
        let (_, _, di_out, _, _) = run_command_bounded(di, Duration::from_secs(5));
        let mut model = String::new();
        let mut smart = "Unknown".to_string();
        for line in di_out.lines() {
            if let Some((k, v)) = line.split_once(':') {
                let k = k.trim();
                let v = v.trim();
                if k == "Device / Media Name" {
                    model = v.to_string();
                } else if k == "SMART Status" {
                    smart = v.to_string();
                }
            }
        }
        let disks = if !model.is_empty() || smart != "Unknown" {
            vec![DiskHealthItem {
                name: "disk0".into(),
                model,
                media_type: "SSD".into(),
                health_status: smart,
                size_gb: 0.0,
                temperature_c: None,
                wear_percent: None,
                power_on_hours: None,
            }]
        } else {
            Vec::new()
        };
        DiskHealthReport {
            collected_at,
            encryption_status,
            encryption_details: fde_out.trim().to_string(),
            disks,
            note: None,
        }
    }

    #[cfg(target_os = "linux")]
    {
        let mut lsblk = Command::new("lsblk");
        lsblk.args(["-dn", "-o", "NAME,MODEL,SIZE,ROTA"]);
        let (_, _, blk_out, _, _) = run_command_bounded(lsblk, Duration::from_secs(5));
        let mut crypt = Command::new("lsblk");
        crypt.args(["-no", "FSTYPE"]);
        let (_, _, crypt_out, _, _) = run_command_bounded(crypt, Duration::from_secs(5));
        let has_luks = crypt_out.to_ascii_lowercase().contains("crypto_luks");
        let mut disks = Vec::new();
        for line in blk_out.lines() {
            let parts: Vec<&str> = line.split_whitespace().collect();
            if parts.is_empty() {
                continue;
            }
            let dev_name = parts[0].to_string();
            let mut smart_cmd = Command::new("smartctl");
            smart_cmd.args(["-H", &format!("/dev/{}", dev_name)]);
            let (s_ok, _, s_out, _, _) = run_command_bounded(smart_cmd, Duration::from_secs(5));
            let health = if s_ok && s_out.contains("PASSED") {
                "Healthy".into()
            } else if s_out.contains("FAILED") {
                "Unhealthy".into()
            } else {
                "Unknown".into()
            };
            disks.push(DiskHealthItem {
                name: dev_name,
                model: parts.get(1).copied().unwrap_or("").to_string(),
                media_type: if parts.last().copied() == Some("0") {
                    "SSD".into()
                } else {
                    "HDD".into()
                },
                health_status: health,
                size_gb: 0.0,
                temperature_c: None,
                wear_percent: None,
                power_on_hours: None,
            });
        }
        DiskHealthReport {
            collected_at,
            encryption_status: if has_luks {
                "Enabled".into()
            } else {
                "Disabled".into()
            },
            encryption_details: if has_luks {
                "LUKS encrypted volume detected".into()
            } else {
                "No crypto_LUKS volume detected".into()
            },
            disks,
            note: None,
        }
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    DiskHealthReport {
        collected_at,
        encryption_status: "Unknown".into(),
        encryption_details: String::new(),
        disks: Vec::new(),
        note: Some("Unsupported OS".into()),
    }
}

// ---------------------------------------------------------------------------
// Power Actions (Reboot / Sleep / Shutdown)
// ---------------------------------------------------------------------------

pub fn execute_power_action(action: &str) -> (bool, String) {
    match action.trim().to_ascii_lowercase().as_str() {
        "reboot" | "restart" => {
            let (ok, msg) = crate::diagnostics::run_maintenance_command("reboot");
            (ok, msg)
        }
        "sleep" | "suspend" => {
            #[cfg(windows)]
            {
                let mut cmd = Command::new(win_sys_exe("rundll32.exe"));
                cmd.args(["powrprof.dll,SetSuspendState", "0,1,0"]);
                match cmd.spawn() {
                    Ok(_) => (true, "Sleep command sent to Windows".into()),
                    Err(e) => (false, format!("Sleep failed: {}", e)),
                }
            }
            #[cfg(target_os = "macos")]
            {
                match Command::new("/usr/bin/pmset").arg("sleepnow").spawn() {
                    Ok(mut child) => {
                        std::thread::spawn(move || {
                            let _ = child.wait();
                        });
                        (true, "Sleep command sent to macOS".into())
                    }
                    Err(e) => (false, format!("Sleep failed: {}", e)),
                }
            }
            #[cfg(target_os = "linux")]
            {
                match Command::new("systemctl").arg("suspend").spawn() {
                    Ok(mut child) => {
                        std::thread::spawn(move || {
                            let _ = child.wait();
                        });
                        (true, "Suspend command sent via systemctl".into())
                    }
                    Err(e) => (false, format!("Suspend failed: {}", e)),
                }
            }
            #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
            (false, "Sleep unsupported on this OS".into())
        }
        "shutdown" | "poweroff" => {
            #[cfg(windows)]
            {
                let mut cmd = Command::new(win_sys_exe("shutdown.exe"));
                cmd.args(["/s", "/f", "/t", "5"]);
                match cmd.spawn() {
                    Ok(_) => (true, "Windows shutdown scheduled in 5s".into()),
                    Err(e) => (false, format!("Shutdown failed: {}", e)),
                }
            }
            #[cfg(target_os = "macos")]
            {
                match Command::new("/sbin/shutdown").args(["-h", "+0"]).spawn() {
                    Ok(_) => (true, "macOS shutdown initiated".into()),
                    Err(e) => (false, format!("Shutdown failed: {}", e)),
                }
            }
            #[cfg(target_os = "linux")]
            {
                match Command::new("systemctl").arg("poweroff").spawn() {
                    Ok(_) => (true, "Linux poweroff initiated".into()),
                    Err(e) => (false, format!("Poweroff failed: {}", e)),
                }
            }
            #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
            (false, "Shutdown unsupported on this OS".into())
        }
        other => (false, format!("Unsupported power action '{}'", other)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn software_and_event_parsers_handle_json_dpkg_brew_and_bitlocker() {
        let win_json = r#"[
            {"name":"7-Zip","version":"24.08","publisher":"Igor Pavlov","package_id":"7zip.7zip","install_date":"20260101","source":"registry"},
            {"name":"7-Zip","version":"24.08","publisher":"Igor Pavlov","package_id":"7zip.7zip","install_date":"20260101","source":"registry"},
            {"name":"Git","version":"2.47","publisher":"Git","package_id":"Git.Git","install_date":"","source":"registry"}
        ]"#;
        let items = parse_json_software_items(win_json, "registry");
        assert_eq!(items.len(), 2, "duplicate name+version must be deduplicated");
        assert_eq!(items[0].name, "7-Zip");
        assert_eq!(items[1].name, "Git");

        let dpkg = parse_dpkg_software_lines("curl\t8.5.0-1\tUbuntu\nopenssl\t3.0.13\tUbuntu\n");
        assert_eq!(dpkg.len(), 2);
        assert_eq!(dpkg[0].package_id, "curl");

        let brew = parse_brew_software_lines("ripgrep 14.1.0\nffmpeg 7.1\n");
        assert_eq!(brew.len(), 2);
        assert_eq!(brew[1].version, "7.1");

        let evs = parse_json_event_entries(
            r#"{"timestamp":"2026-12-15T10:00:00Z","level":"Error","source":"Disk","event_id":7,"message":"Bad block"}"#,
        );
        assert_eq!(evs.len(), 1);
        assert_eq!(evs[0].level, "error");
        assert_eq!(evs[0].event_id.as_deref(), Some("7"));

        let j = parse_journalctl_lines(
            "2026-12-15T10:00:00+0000 host sshd[123]: Failed password\n",
            "error",
        );
        assert_eq!(j.len(), 1);
        assert_eq!(j[0].source, "sshd[123]");

        assert_eq!(parse_bitlocker_status("Protection Status: Protection On").0, "Enabled");
        assert_eq!(parse_bitlocker_status("Protection Status: Protection Off").0, "Disabled");

        let bad_act = run_software_action("install", "bad;pkg", None);
        assert!(!bad_act.ok);
        let bad_pow = execute_power_action("self_destruct");
        assert!(!bad_pow.0);
    }
}
