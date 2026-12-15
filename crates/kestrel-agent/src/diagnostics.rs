use serde::{Deserialize, Serialize};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use sysinfo::{Disks, Networks, Pid, System};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StaticHardwareInfo {
    pub manufacturer: String,
    pub model: String,
    pub serial_number: String,
    pub bios_version: String,
    pub gpus: Vec<String>,
    pub hw_encoder: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DiskSnapshot {
    pub name: String,
    pub mount_point: String,
    pub file_system: String,
    pub used_gb: f64,
    pub total_gb: f64,
    pub is_removable: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NetworkSnapshot {
    pub name: String,
    pub mac: String,
    pub ips: Vec<String>,
    pub rx_mb: u64,
    pub tx_mb: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProcessSnapshot {
    pub pid: u32,
    pub name: String,
    pub memory_mb: u64,
    pub cpu_percent: f32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FullDiagnosticsReport {
    pub hardware: StaticHardwareInfo,
    pub hostname: String,
    pub os_name: String,
    pub os_version: String,
    pub kernel_version: String,
    pub arch: String,
    pub uptime_secs: u64,
    pub cpu_brand: String,
    pub physical_cores: usize,
    pub logical_cores: usize,
    pub cpu_freq_mhz: u64,
    pub cpu_usage_percent: f32,
    pub ram_used_mb: u64,
    pub ram_total_mb: u64,
    pub swap_used_mb: u64,
    pub swap_total_mb: u64,
    pub disks: Vec<DiskSnapshot>,
    pub networks: Vec<NetworkSnapshot>,
    pub processes: Vec<ProcessSnapshot>,
}

static STATIC_HW_CACHE: OnceLock<StaticHardwareInfo> = OnceLock::new();

pub fn probe_static_hardware() -> StaticHardwareInfo {
    STATIC_HW_CACHE
        .get_or_init(|| {
            let hw_encoder = crate::video_hw::detect_hw_encoder().map(|k| k.label().to_string());
            let mut info = StaticHardwareInfo {
                manufacturer: "Unknown".into(),
                model: "Unknown".into(),
                serial_number: "Unavailable".into(),
                bios_version: "Unknown".into(),
                gpus: Vec::new(),
                hw_encoder,
            };

            #[cfg(target_os = "windows")]
            {
                let ps = r#"
$cs = Get-CimInstance Win32_ComputerSystem -ErrorAction SilentlyContinue | Select-Object -First 1
$bios = Get-CimInstance Win32_BIOS -ErrorAction SilentlyContinue | Select-Object -First 1
$gpus = @(Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue | ForEach-Object { $_.Name })
[PSCustomObject]@{
  manufacturer = if ($cs.Manufacturer) { "$($cs.Manufacturer)".Trim() } else { "Unknown" }
  model = if ($cs.Model) { "$($cs.Model)".Trim() } else { "Unknown" }
  serial = if ($bios.SerialNumber) { "$($bios.SerialNumber)".Trim() } else { "Unavailable" }
  bios = if ($bios.SMBIOSBIOSVersion) { "$($bios.SMBIOSBIOSVersion)".Trim() } else { "Unknown" }
  gpus = $gpus
} | ConvertTo-Json -Compress
"#;
                #[cfg(windows)]
                let ps_out = {
                    use std::os::windows::process::CommandExt;
                    let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
                    let ps_exe = std::path::PathBuf::from(sys_root)
                        .join("System32")
                        .join("WindowsPowerShell")
                        .join("v1.0")
                        .join("powershell.exe");
                    Command::new(ps_exe)
                        .creation_flags(0x0800_0000)
                        .args(["-NoProfile", "-NonInteractive", "-Command", ps])
                        .stdin(Stdio::null())
                        .stderr(Stdio::null())
                        .output()
                };
                if let Ok(out) = ps_out {
                    if out.status.success() {
                        if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&out.stdout) {
                            if let Some(s) = v.get("manufacturer").and_then(|x| x.as_str()) {
                                info.manufacturer = s.to_string();
                            }
                            if let Some(s) = v.get("model").and_then(|x| x.as_str()) {
                                info.model = s.to_string();
                            }
                            if let Some(s) = v.get("serial").and_then(|x| x.as_str()) {
                                info.serial_number = s.to_string();
                            }
                            if let Some(s) = v.get("bios").and_then(|x| x.as_str()) {
                                info.bios_version = s.to_string();
                            }
                            if let Some(arr) = v.get("gpus").and_then(|x| x.as_array()) {
                                info.gpus = arr
                                    .iter()
                                    .filter_map(|g| g.as_str().map(|s| s.trim().to_string()))
                                    .filter(|s| !s.is_empty())
                                    .collect();
                            } else if let Some(single) = v.get("gpus").and_then(|x| x.as_str()) {
                                if !single.trim().is_empty() {
                                    info.gpus.push(single.trim().to_string());
                                }
                            }
                        }
                    }
                }
            }

            #[cfg(target_os = "macos")]
            {
                info.manufacturer = "Apple".into();
                if let Ok(out) = Command::new("system_profiler")
                    .args(["SPHardwareDataType", "SPDisplaysDataType"])
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                {
                    let text = String::from_utf8_lossy(&out.stdout);
                    for line in text.lines() {
                        let l = line.trim();
                        if let Some(v) = l.strip_prefix("Model Name:") {
                            info.model = v.trim().to_string();
                        } else if let Some(v) = l.strip_prefix("Serial Number (system):") {
                            info.serial_number = v.trim().to_string();
                        } else if let Some(v) = l.strip_prefix("System Firmware Version:") {
                            info.bios_version = v.trim().to_string();
                        } else if let Some(v) = l.strip_prefix("Chipset Model:") {
                            info.gpus.push(v.trim().to_string());
                        }
                    }
                }
            }

            #[cfg(target_os = "linux")]
            {
                let read_dmi = |file: &str| {
                    std::fs::read_to_string(format!("/sys/class/dmi/id/{}", file))
                        .ok()
                        .map(|s| s.trim().to_string())
                        .filter(|s| !s.is_empty())
                };
                if let Some(v) = read_dmi("sys_vendor") {
                    info.manufacturer = v;
                }
                if let Some(v) = read_dmi("product_name") {
                    info.model = v;
                }
                if let Some(v) = read_dmi("product_serial") {
                    info.serial_number = v;
                }
                if let Some(v) = read_dmi("bios_version") {
                    info.bios_version = v;
                }
                if let Ok(out) = Command::new("lspci")
                    .stdin(Stdio::null())
                    .stderr(Stdio::null())
                    .output()
                {
                    let text = String::from_utf8_lossy(&out.stdout);
                    for line in text.lines() {
                        if line.contains("VGA compatible controller:")
                            || line.contains("3D controller:")
                        {
                            if let Some((_, rhs)) = line.split_once(": ") {
                                info.gpus.push(rhs.trim().to_string());
                            }
                        }
                    }
                }
            }

            info
        })
        .clone()
}

pub fn collect_full_report() -> FullDiagnosticsReport {
    let mut sys = System::new_all();
    sys.refresh_all();
    // Brief delta sample so sysinfo reports real CPU & per-process CPU percentages instead of 0.0%
    std::thread::sleep(sysinfo::MINIMUM_CPU_UPDATE_INTERVAL);
    sys.refresh_cpu_usage();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::All, true);

    let cpus = sys.cpus();
    let cpu_brand = cpus
        .first()
        .map(|c| c.brand().trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Unknown CPU".into());
    let cpu_freq_mhz = cpus.first().map(|c| c.frequency()).unwrap_or(0);
    let physical_cores = sys.physical_core_count().unwrap_or(cpus.len());
    let logical_cores = cpus.len();

    let disks_list = Disks::new_with_refreshed_list();
    let disks: Vec<DiskSnapshot> = disks_list
        .list()
        .iter()
        .map(|d| {
            let total = d.total_space() as f64 / (1024.0 * 1024.0 * 1024.0);
            let avail = d.available_space() as f64 / (1024.0 * 1024.0 * 1024.0);
            let used = (total - avail).max(0.0);
            DiskSnapshot {
                name: d.name().to_string_lossy().to_string(),
                mount_point: d.mount_point().to_string_lossy().to_string(),
                file_system: d.file_system().to_string_lossy().to_string(),
                used_gb: (used * 10.0).round() / 10.0,
                total_gb: (total * 10.0).round() / 10.0,
                is_removable: d.is_removable(),
            }
        })
        .collect();

    let nets = Networks::new_with_refreshed_list();
    let networks: Vec<NetworkSnapshot> = nets
        .iter()
        .map(|(name, data)| NetworkSnapshot {
            name: name.clone(),
            mac: data.mac_address().to_string(),
            ips: data
                .ip_networks()
                .iter()
                .map(|ip| ip.addr.to_string())
                .collect(),
            rx_mb: data.total_received() / (1024 * 1024),
            tx_mb: data.total_transmitted() / (1024 * 1024),
        })
        .collect();

    let mut procs: Vec<ProcessSnapshot> = sys
        .processes()
        .values()
        .map(|p| ProcessSnapshot {
            pid: p.pid().as_u32(),
            name: p.name().to_string_lossy().to_string(),
            memory_mb: p.memory() / (1024 * 1024),
            cpu_percent: (p.cpu_usage() * 10.0).round() / 10.0,
        })
        .collect();
    procs.sort_by_key(|a| std::cmp::Reverse(a.memory_mb));
    procs.truncate(25);

    FullDiagnosticsReport {
        hardware: probe_static_hardware(),
        hostname: System::host_name().unwrap_or_else(|| "Unknown".into()),
        os_name: System::name().unwrap_or_else(|| "Unknown".into()),
        os_version: System::long_os_version().unwrap_or_else(|| "Unknown".into()),
        kernel_version: System::kernel_version().unwrap_or_else(|| "Unknown".into()),
        arch: std::env::consts::ARCH.to_string(),
        uptime_secs: System::uptime(),
        cpu_brand,
        physical_cores,
        logical_cores,
        cpu_freq_mhz,
        cpu_usage_percent: (sys.global_cpu_usage() * 10.0).round() / 10.0,
        ram_used_mb: sys.used_memory() / (1024 * 1024),
        ram_total_mb: sys.total_memory() / (1024 * 1024),
        swap_used_mb: sys.used_swap() / (1024 * 1024),
        swap_total_mb: sys.total_swap() / (1024 * 1024),
        disks,
        networks,
        processes: procs,
    }
}

pub fn kill_process_by_pid(pid: u32) -> (bool, String) {
    if pid <= 4 {
        return (false, "Refusing to terminate protected system PID".into());
    }
    if pid == std::process::id() {
        return (false, "Refusing to terminate Kestrel Host Agent itself".into());
    }
    let mut sys = System::new();
    sys.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[Pid::from_u32(pid)]), true);
    if let Some(proc) = sys.process(Pid::from_u32(pid)) {
        let name = proc.name().to_string_lossy().to_string();
        if proc.kill() {
            return (true, format!("Terminated {} (PID {})", name, pid));
        }
        return (false, format!("Permission denied terminating {} (PID {})", name, pid));
    }
    (false, format!("Process PID {} not found", pid))
}

pub fn run_maintenance_command(cmd_name: &str) -> (bool, String) {
    match cmd_name {
        "flush_dns" => {
            #[cfg(target_os = "windows")]
            let res = {
                use std::os::windows::process::CommandExt;
                let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
                Command::new(std::path::PathBuf::from(sys_root).join("System32").join("ipconfig.exe"))
                    .creation_flags(0x0800_0000)
                    .arg("/flushdns")
                    .output()
            };
            #[cfg(target_os = "macos")]
            let res = Command::new("dscacheutil").arg("-flushcache").output();
            #[cfg(target_os = "linux")]
            let res = Command::new("resolvectl").arg("flush-caches").output();

            match res {
                Ok(o) if o.status.success() => (true, "DNS cache flushed cleanly".into()),
                Ok(o) => (
                    false,
                    String::from_utf8_lossy(&o.stderr).trim().to_string(),
                ),
                Err(e) => (false, e.to_string()),
            }
        }
        "open_device_manager" => {
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
                let ok = Command::new(std::path::PathBuf::from(sys_root).join("System32").join("cmd.exe"))
                    .creation_flags(0x0800_0000)
                    .args(["/C", "start", "devmgmt.msc"])
                    .spawn()
                    .is_ok();
                (ok, if ok { "Opened Device Manager".into() } else { "Failed to launch devmgmt.msc".into() })
            }
            #[cfg(not(target_os = "windows"))]
            (false, "Device Manager is Windows-only".into())
        }
        "open_system_info" => {
            #[cfg(target_os = "windows")]
            {
                let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
                let ok = Command::new(std::path::PathBuf::from(sys_root).join("System32").join("msinfo32.exe"))
                    .spawn()
                    .is_ok();
                (ok, if ok { "Opened System Information (msinfo32)".into() } else { "Failed to launch msinfo32".into() })
            }
            #[cfg(not(target_os = "windows"))]
            (false, "msinfo32 is Windows-only".into())
        }
        "reboot" => {
            #[cfg(target_os = "windows")]
            {
                use std::os::windows::process::CommandExt;
                let sys_root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".to_string());
                // `/f` forces reboot even if an RDP session is connected or apps have unsaved dialogs;
                // works cleanly from LocalSystem even on Winlogon lock screen (outside logged-in Windows).
                let ok = Command::new(std::path::PathBuf::from(sys_root).join("System32").join("shutdown.exe"))
                    .creation_flags(0x0800_0000)
                    .args(["/r", "/f", "/t", "3"])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                (
                    ok,
                    if ok {
                        "Windows force-reboot scheduled in 3s".into()
                    } else {
                        "Windows reboot failed (insufficient privileges)".into()
                    },
                )
            }
            #[cfg(target_os = "macos")]
            {
                let ok = Command::new("/sbin/shutdown")
                    .args(["-r", "now"])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
                    || Command::new("/usr/bin/osascript")
                        .args(["-e", "tell application \"System Events\" to restart"])
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false)
                    || Command::new("sudo")
                        .args(["-n", "/sbin/shutdown", "-r", "now"])
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                (
                    ok,
                    if ok {
                        "macOS reboot initiated".into()
                    } else {
                        "macOS reboot failed (grant Automation or root privileges)".into()
                    },
                )
            }
            #[cfg(all(not(target_os = "windows"), not(target_os = "macos")))]
            {
                let ok = Command::new("systemctl")
                    .args(["reboot", "--no-wall"])
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false)
                    || Command::new("dbus-send")
                        .args([
                            "--system",
                            "--print-reply",
                            "--dest=org.freedesktop.login1",
                            "/org/freedesktop/login1",
                            "org.freedesktop.login1.Manager.Reboot",
                            "boolean:true",
                        ])
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false)
                    || Command::new("sudo")
                        .args(["-n", "shutdown", "-r", "now"])
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false)
                    || Command::new("shutdown")
                        .args(["-r", "now"])
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                (
                    ok,
                    if ok {
                        "Linux reboot initiated".into()
                    } else {
                        "Linux reboot failed (insufficient logind/root privileges)".into()
                    },
                )
            }
        }
        _ => (false, format!("Unknown maintenance action: {}", cmd_name)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_collect_full_diagnostics_report() {
        let rep = collect_full_report();
        assert!(!rep.hostname.is_empty());
        assert!(rep.ram_total_mb > 0);
        assert!(rep.logical_cores >= 1);
        assert!(!rep.processes.is_empty());
    }
}
