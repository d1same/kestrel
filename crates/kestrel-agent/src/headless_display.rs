//! Automatic headless / no-monitor display recovery & remote resolution switching.
//!
//! When a Windows PC has no physical monitor plugged in, Windows falls back to
//! `Microsoft Basic Display Driver` locked at `640x480`. This module automatically:
//! 1. Detects headless / low-resolution fallback displays (`<= 1024x768` or Basic Display Driver).
//! 2. Hotplugs an installed Indirect Display Driver (e.g. Amyuni `usbmmIdd`) via its native
//!    Win32 device interface IOCTL so the remote desktop immediately jumps to `1920x1080`.
//! 3. Upgrades any low-res display mode via `ChangeDisplaySettingsExW` (or `xrandr` on Linux)
//!    when higher modes are supported (e.g. VMs, HDMI dummy plugs, monitors dropped to 640x480).
//! 4. Updates Windows' `SIMULATED_*` / `NOEDID_*` headless fallback registry entries (when
//!    running elevated as LocalSystem) from 640x480/1024x768 to 1920x1080.
//! 5. Exposes safe on-demand resolution switching for the Kestrel Console Display menu.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

const HEADLESS_MIN_W: u32 = 1280;
const HEADLESS_MIN_H: u32 = 720;
#[cfg(any(windows, target_os = "linux"))]
const DEFAULT_TARGET_W: u32 = 1920;
#[cfg(any(windows, target_os = "linux"))]
const DEFAULT_TARGET_H: u32 = 1080;

static LAST_RECOVERY_MS: AtomicU64 = AtomicU64::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayModeCandidate {
    pub width: u32,
    pub height: u32,
    pub bpp: u32,
    pub freq_hz: u32,
}

/// Pure, cross-platform mode selector used by both automatic headless recovery and manual
/// resolution changes. Prefers 32bpp, exact `(desired_w, desired_h)` match (preferring 60 Hz),
/// or when `allow_fallback` is true, the best usable 16:9 / wide desktop mode (`>= 1280x720`,
/// `<= 2560x1440`, preferring `1920x1080@60Hz`).
pub fn pick_best_display_mode(
    modes: &[DisplayModeCandidate],
    desired_w: u32,
    desired_h: u32,
    allow_fallback: bool,
) -> Option<DisplayModeCandidate> {
    let valid: Vec<DisplayModeCandidate> = modes
        .iter()
        .copied()
        .filter(|m| m.width >= 800 && m.height >= 600 && (m.bpp == 0 || m.bpp >= 24))
        .collect();
    if valid.is_empty() {
        return None;
    }

    let freq_score = |hz: u32| -> i64 {
        if hz == 60 {
            10_000
        } else if (50..=75).contains(&hz) {
            5_000 - (hz as i64 - 60).abs() * 20
        } else if hz > 75 && hz <= 144 {
            3_000 - (hz as i64 - 60).abs()
        } else {
            hz as i64
        }
    };

    // 1. Exact resolution match (highest bpp, closest to 60 Hz)
    if let Some(exact) = valid
        .iter()
        .copied()
        .filter(|m| m.width == desired_w && m.height == desired_h)
        .max_by_key(|m| (m.bpp, freq_score(m.freq_hz)))
    {
        return Some(exact);
    }

    if !allow_fallback {
        return None;
    }

    // 2. Preferred crisp desktop fallbacks in priority order
    for &(fw, fh) in &[
        (1920u32, 1080u32),
        (1920, 1200),
        (1680, 1050),
        (1600, 900),
        (1440, 900),
        (1366, 768),
        (1360, 768),
        (1280, 800),
        (1280, 720),
    ] {
        if let Some(m) = valid
            .iter()
            .copied()
            .filter(|m| m.width == fw && m.height == fh)
            .max_by_key(|m| (m.bpp, freq_score(m.freq_hz)))
        {
            return Some(m);
        }
    }

    // 3. Any high-res 32bpp mode <= 2560x1440 (largest area first)
    valid
        .into_iter()
        .filter(|m| m.width >= 1024 && m.height >= 768 && m.width <= 2560 && m.height <= 1600)
        .max_by_key(|m| ((m.width as u64) * (m.height as u64), m.bpp, freq_score(m.freq_hz)))
}

/// Ensure a headless / no-monitor host isn't stuck in a tiny `640x480` fallback display.
/// Returns `true` if a virtual monitor was activated or display resolution was upgraded.
/// Throttled to once every 15 seconds unless `force` is `true`.
pub fn ensure_usable_display_resolution(force: bool) -> bool {
    let now_ms = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    if !force {
        let prev = LAST_RECOVERY_MS.load(Ordering::Relaxed);
        if now_ms.saturating_sub(prev) < 15_000 {
            return false;
        }
    }

    #[cfg(windows)]
    {
        let changed = win_imp::ensure_usable_display_resolution(force);
        if changed || !force {
            LAST_RECOVERY_MS.store(now_ms, Ordering::Relaxed);
        }
        changed
    }
    #[cfg(target_os = "linux")]
    {
        LAST_RECOVERY_MS.store(now_ms, Ordering::Relaxed);
        linux_imp::ensure_usable_display_resolution()
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        LAST_RECOVERY_MS.store(now_ms, Ordering::Relaxed);
        let _ = force;
        false
    }
}

/// Apply a user-requested resolution on the specified monitor (0-based, left-to-right sorted).
/// Passing `(0, 0)` triggers automatic headless/1080p recovery.
pub fn set_display_resolution(monitor_idx: u32, width: u32, height: u32) -> (bool, String) {
    if width == 0 && height == 0 {
        let changed = ensure_usable_display_resolution(true);
        crate::capture::invalidate_bounds_cache();
        crate::capture::release_gdi_scratch();
        if changed {
            return (true, "Headless display upgraded to 1920×1080".into());
        }
        let mons = crate::capture::list_monitors();
        if let Some(m) = mons.first() {
            if m.width >= HEADLESS_MIN_W && m.height >= HEADLESS_MIN_H {
                return (
                    true,
                    format!("Display is already {}×{}", m.width, m.height),
                );
            }
            return (
                false,
                format!(
                    "Host is headless ({}×{}) with no virtual display driver installed — plug in an HDMI dummy plug or install a Virtual Display Driver",
                    m.width, m.height
                ),
            );
        }
        return (
            false,
            "No active display found — install a virtual display driver or connect a dummy plug"
                .into(),
        );
    }

    if !(800..=7680).contains(&width) || !(600..=4320).contains(&height) {
        return (false, "Unsupported resolution requested".into());
    }

    #[cfg(windows)]
    {
        let res = win_imp::set_display_resolution(monitor_idx, width, height);
        if res.0 {
            crate::capture::invalidate_bounds_cache();
            crate::capture::release_gdi_scratch();
        }
        res
    }
    #[cfg(target_os = "linux")]
    {
        let res = linux_imp::set_display_resolution(monitor_idx, width, height);
        if res.0 {
            crate::capture::invalidate_bounds_cache();
        }
        res
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        let _ = (monitor_idx, width, height);
        (
            false,
            "Changing macOS headless resolution requires an HDMI dummy plug or BetterDisplay"
                .into(),
        )
    }
}

#[cfg(windows)]
mod win_imp {
    use super::{
        pick_best_display_mode, DisplayModeCandidate, DEFAULT_TARGET_H, DEFAULT_TARGET_W,
        HEADLESS_MIN_H, HEADLESS_MIN_W,
    };
    use std::ptr::{null, null_mut};
    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Graphics::Gdi::{
        ChangeDisplaySettingsExW, EnumDisplayDevicesW, EnumDisplaySettingsW, CDS_UPDATEREGISTRY,
        DEVMODEW, DISPLAY_DEVICEW, DISPLAY_DEVICE_ACTIVE, DISP_CHANGE_SUCCESSFUL,
        DM_BITSPERPEL, DM_DISPLAYFREQUENCY, DM_PELSWIDTH, DM_PELSHEIGHT, ENUM_CURRENT_SETTINGS,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Registry::{
        RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, RegSetValueExW, HKEY,
        HKEY_LOCAL_MACHINE, KEY_READ, KEY_WRITE, REG_DWORD,
    };

    const GENERIC_READ_ACCESS: u32 = 0x8000_0000;
    const GENERIC_WRITE_ACCESS: u32 = 0x4000_0000;
    const AMYUNI_IFACE_GUID: &str = "{b5ffd75f-da40-4353-8ff8-b6daf6f1d8ca}";
    const AMYUNI_IOCTL_ENABLE_IDD: u32 = 2_307_084;

    struct ActiveDisplayInfo {
        device_name: String,
        device_string: String,
        x: i32,
        y: i32,
        width: u32,
        height: u32,
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn from_wide_fixed(buf: &[u16]) -> String {
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    fn enumerate_active_displays() -> Vec<ActiveDisplayInfo> {
        let mut out = Vec::new();
        unsafe {
            for idx in 0..32u32 {
                let mut dd: DISPLAY_DEVICEW = std::mem::zeroed();
                dd.cb = std::mem::size_of::<DISPLAY_DEVICEW>() as u32;
                if EnumDisplayDevicesW(null(), idx, &mut dd, 0) == 0 {
                    break;
                }
                if (dd.StateFlags & DISPLAY_DEVICE_ACTIVE) == 0 {
                    continue;
                }
                let dev_name = from_wide_fixed(&dd.DeviceName);
                let dev_str = from_wide_fixed(&dd.DeviceString);
                let dev_w = wide(&dev_name);
                let mut dm: DEVMODEW = std::mem::zeroed();
                dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
                if EnumDisplaySettingsW(dev_w.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dm) != 0 {
                    let pos = dm.Anonymous1.Anonymous2.dmPosition;
                    out.push(ActiveDisplayInfo {
                        device_name: dev_name,
                        device_string: dev_str,
                        x: pos.x,
                        y: pos.y,
                        width: dm.dmPelsWidth,
                        height: dm.dmPelsHeight,
                    });
                }
            }
        }
        out.sort_by_key(|d| (d.x, d.y));
        out
    }

    fn enumerate_display_modes(device_name: &str) -> Vec<DisplayModeCandidate> {
        let dev_w = wide(device_name);
        let mut modes = Vec::new();
        unsafe {
            for mode_idx in 0..1024u32 {
                let mut dm: DEVMODEW = std::mem::zeroed();
                dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
                if EnumDisplaySettingsW(dev_w.as_ptr(), mode_idx, &mut dm) == 0 {
                    break;
                }
                modes.push(DisplayModeCandidate {
                    width: dm.dmPelsWidth,
                    height: dm.dmPelsHeight,
                    bpp: dm.dmBitsPerPel,
                    freq_hz: dm.dmDisplayFrequency,
                });
            }
        }
        modes
    }

    fn apply_mode_to_device(device_name: &str, mode: DisplayModeCandidate) -> bool {
        let dev_w = wide(device_name);
        unsafe {
            let mut dm: DEVMODEW = std::mem::zeroed();
            dm.dmSize = std::mem::size_of::<DEVMODEW>() as u16;
            if EnumDisplaySettingsW(dev_w.as_ptr(), ENUM_CURRENT_SETTINGS, &mut dm) == 0 {
                return false;
            }
            dm.dmPelsWidth = mode.width;
            dm.dmPelsHeight = mode.height;
            dm.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT;
            if mode.bpp > 0 {
                dm.dmBitsPerPel = mode.bpp;
                dm.dmFields |= DM_BITSPERPEL;
            }
            if mode.freq_hz > 0 {
                dm.dmDisplayFrequency = mode.freq_hz;
                dm.dmFields |= DM_DISPLAYFREQUENCY;
            }
            ChangeDisplaySettingsExW(dev_w.as_ptr(), &dm, null_mut(), CDS_UPDATEREGISTRY, null())
                == DISP_CHANGE_SUCCESSFUL
        }
    }

    fn is_headless_fallback(displays: &[ActiveDisplayInfo]) -> bool {
        if displays.is_empty() {
            return true;
        }
        // Only intervene automatically if EVERY active display is either Microsoft Basic Display
        // Driver OR stuck below 1280x720 (e.g. 640x480 / 800x600 / 1024x768 headless fallback).
        displays.iter().all(|d| {
            d.width < HEADLESS_MIN_W
                || d.height < HEADLESS_MIN_H
                || d.device_string
                    .to_ascii_lowercase()
                    .contains("basic display")
        })
    }

    fn find_amyuni_device_paths() -> Vec<String> {
        let mut paths = Vec::new();
        let subkey = format!(
            r"SYSTEM\CurrentControlSet\Control\DeviceClasses\{}",
            AMYUNI_IFACE_GUID
        );
        let subkey_w = wide(&subkey);
        unsafe {
            let mut hkey: HKEY = null_mut();
            if RegOpenKeyExW(HKEY_LOCAL_MACHINE, subkey_w.as_ptr(), 0, KEY_READ, &mut hkey) == 0 {
                for idx in 0..16u32 {
                    let mut name_buf = [0u16; 260];
                    let mut name_len = name_buf.len() as u32;
                    let rc = RegEnumKeyExW(
                        hkey,
                        idx,
                        name_buf.as_mut_ptr(),
                        &mut name_len,
                        null_mut(),
                        null_mut(),
                        null_mut(),
                        null_mut(),
                    );
                    if rc != 0 {
                        break;
                    }
                    let raw = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                    // Registry stores `##?#ROOT#DISPLAY#0000#{guid}` -> Win32 path `\\?\ROOT#DISPLAY#0000#{guid}`
                    if let Some(rest) = raw.strip_prefix("##?#") {
                        paths.push(format!(r"\\?\{}", rest));
                    }
                }
                RegCloseKey(hkey);
            }
        }
        if paths.is_empty() {
            paths.push(format!(r"\\?\ROOT#DISPLAY#0000#{}", AMYUNI_IFACE_GUID));
        }
        paths
    }

    fn try_hotplug_amyuni_virtual_display() -> bool {
        let paths = find_amyuni_device_paths();
        let in_buf: [u8; 4] = [0x10, 0x00, 0x00, 0x00];
        let mut out_buf = [0u8; 64];
        for path in paths {
            let path_w = wide(&path);
            unsafe {
                let mut h = CreateFileW(
                    path_w.as_ptr(),
                    GENERIC_READ_ACCESS | GENERIC_WRITE_ACCESS,
                    FILE_SHARE_READ | FILE_SHARE_WRITE,
                    null(),
                    OPEN_EXISTING,
                    0,
                    null_mut(),
                );
                if h == INVALID_HANDLE_VALUE {
                    h = CreateFileW(
                        path_w.as_ptr(),
                        GENERIC_WRITE_ACCESS,
                        FILE_SHARE_READ | FILE_SHARE_WRITE,
                        null(),
                        OPEN_EXISTING,
                        0,
                        null_mut(),
                    );
                }
                if h == INVALID_HANDLE_VALUE {
                    continue;
                }
                let mut returned: u32 = 0;
                let ok = DeviceIoControl(
                    h,
                    AMYUNI_IOCTL_ENABLE_IDD,
                    in_buf.as_ptr().cast(),
                    in_buf.len() as u32,
                    out_buf.as_mut_ptr().cast(),
                    out_buf.len() as u32,
                    &mut returned,
                    null_mut(),
                );
                CloseHandle(h);
                if ok != 0 {
                    tracing::info!(device = %path, "hotplugged Amyuni virtual display for headless Windows host");
                    return true;
                }
            }
        }
        false
    }

    fn read_reg_dword(hkey: HKEY, name: &str) -> Option<u32> {
        let name_w = wide(name);
        let mut val: u32 = 0;
        let mut val_size = std::mem::size_of::<u32>() as u32;
        let mut kind: u32 = 0;
        let rc = unsafe {
            RegQueryValueExW(
                hkey,
                name_w.as_ptr(),
                null_mut(),
                &mut kind,
                (&mut val as *mut u32).cast(),
                &mut val_size,
            )
        };
        if rc == 0 && kind == REG_DWORD {
            Some(val)
        } else {
            None
        }
    }

    fn write_reg_dword(hkey: HKEY, name: &str, val: u32) -> bool {
        let name_w = wide(name);
        let rc = unsafe {
            RegSetValueExW(
                hkey,
                name_w.as_ptr(),
                0,
                REG_DWORD,
                (&val as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            )
        };
        rc == 0
    }

    /// Raise Windows' built-in `SIMULATED_*` / `NOEDID_*` headless monitor defaults from
    /// 640x480 / 1024x768 to 1920x1080 when running elevated (LocalSystem service).
    fn upgrade_simulated_headless_registry() -> bool {
        let root_path = r"SYSTEM\CurrentControlSet\Control\GraphicsDrivers\Configuration";
        let root_w = wide(root_path);
        let mut updated = false;
        unsafe {
            let mut root_key: HKEY = null_mut();
            if RegOpenKeyExW(
                HKEY_LOCAL_MACHINE,
                root_w.as_ptr(),
                0,
                KEY_READ,
                &mut root_key,
            ) != 0
            {
                return false;
            }
            for idx in 0..64u32 {
                let mut name_buf = [0u16; 260];
                let mut name_len = name_buf.len() as u32;
                let rc = RegEnumKeyExW(
                    root_key,
                    idx,
                    name_buf.as_mut_ptr(),
                    &mut name_len,
                    null_mut(),
                    null_mut(),
                    null_mut(),
                    null_mut(),
                );
                if rc != 0 {
                    break;
                }
                let name = String::from_utf16_lossy(&name_buf[..name_len as usize]);
                let upper = name.to_ascii_uppercase();
                if !upper.starts_with("SIMULATED") && !upper.starts_with("NOEDID") {
                    continue;
                }
                for rel in ["00", r"00\00"] {
                    let sub_path = format!(r"{}\{}\{}", root_path, name, rel);
                    let sub_w = wide(&sub_path);
                    let mut sk: HKEY = null_mut();
                    if RegOpenKeyExW(
                        HKEY_LOCAL_MACHINE,
                        sub_w.as_ptr(),
                        0,
                        KEY_READ | KEY_WRITE,
                        &mut sk,
                    ) == 0
                    {
                        if let Some(cx) = read_reg_dword(sk, "PrimSurfSize.cx") {
                            if cx < HEADLESS_MIN_W
                                && write_reg_dword(sk, "PrimSurfSize.cx", DEFAULT_TARGET_W)
                                && write_reg_dword(sk, "PrimSurfSize.cy", DEFAULT_TARGET_H)
                            {
                                updated = true;
                            }
                        }
                        if let Some(acx) = read_reg_dword(sk, "ActiveSize.cx") {
                            if acx < HEADLESS_MIN_W {
                                let _ = write_reg_dword(sk, "ActiveSize.cx", DEFAULT_TARGET_W);
                                let _ = write_reg_dword(sk, "ActiveSize.cy", DEFAULT_TARGET_H);
                                updated = true;
                            }
                        }
                        RegCloseKey(sk);
                    }
                }
            }
            RegCloseKey(root_key);
        }
        if updated {
            tracing::info!("upgraded Windows SIMULATED/NOEDID headless display registry defaults to 1920x1080");
        }
        updated
    }

    pub fn ensure_usable_display_resolution(_force: bool) -> bool {
        let displays = enumerate_active_displays();
        if !is_headless_fallback(&displays) {
            return false;
        }

        // Tier 1: If an existing active display already advertises >= 1280x720 modes (e.g. VMware/
        // Proxmox/HDMI dummy plug/real monitor knocked down to 640x480), upgrade it directly first.
        for d in &displays {
            let modes = enumerate_display_modes(&d.device_name);
            if let Some(best) =
                pick_best_display_mode(&modes, DEFAULT_TARGET_W, DEFAULT_TARGET_H, true)
            {
                if best.width >= HEADLESS_MIN_W
                    && best.height >= HEADLESS_MIN_H
                    && apply_mode_to_device(&d.device_name, best)
                {
                    tracing::info!(
                        device = %d.device_name,
                        width = best.width,
                        height = best.height,
                        "upgraded low-resolution Windows display automatically"
                    );
                    return true;
                }
            }
        }

        // Tier 2: Hotplug Amyuni `usbmmIdd` virtual display if installed (instant 1920x1080!)
        if try_hotplug_amyuni_virtual_display() {
            let deadline = Instant::now() + Duration::from_millis(2400);
            while Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(160));
                let now_displays = enumerate_active_displays();
                if !is_headless_fallback(&now_displays) {
                    return true;
                }
                for d in &now_displays {
                    let modes = enumerate_display_modes(&d.device_name);
                    if let Some(best) =
                        pick_best_display_mode(&modes, DEFAULT_TARGET_W, DEFAULT_TARGET_H, true)
                    {
                        if best.width >= HEADLESS_MIN_W
                            && best.height >= HEADLESS_MIN_H
                            && apply_mode_to_device(&d.device_name, best)
                        {
                            return true;
                        }
                    }
                }
            }
            return true;
        }

        // Tier 3: Upgrade Windows' SIMULATED/NOEDID headless registry defaults (LocalSystem)
        upgrade_simulated_headless_registry()
    }

    pub fn set_display_resolution(monitor_idx: u32, width: u32, height: u32) -> (bool, String) {
        let mut displays = enumerate_active_displays();
        if is_headless_fallback(&displays) {
            let _ = ensure_usable_display_resolution(true);
            displays = enumerate_active_displays();
        }
        let Some(target) = displays
            .get(monitor_idx as usize)
            .or_else(|| displays.first())
        else {
            return (false, "No active display found on host".into());
        };
        if target.width == width && target.height == height {
            return (true, format!("Display is already {}×{}", width, height));
        }
        let modes = enumerate_display_modes(&target.device_name);
        let Some(picked) = pick_best_display_mode(&modes, width, height, false) else {
            return (
                false,
                format!(
                    "{} does not advertise {}×{} (supported modes: {})",
                    target.device_string,
                    width,
                    height,
                    modes.len()
                ),
            );
        };
        if apply_mode_to_device(&target.device_name, picked) {
            (
                true,
                format!(
                    "Resolution set to {}×{} @{}Hz",
                    picked.width, picked.height, picked.freq_hz
                ),
            )
        } else {
            (
                false,
                format!(
                    "Windows rejected resolution change to {}×{}",
                    picked.width, picked.height
                ),
            )
        }
    }
}

#[cfg(target_os = "linux")]
mod linux_imp {
    use super::{
        pick_best_display_mode, DisplayModeCandidate, DEFAULT_TARGET_H, DEFAULT_TARGET_W,
        HEADLESS_MIN_H, HEADLESS_MIN_W,
    };

    struct XrandrOutput {
        name: String,
        cur_w: u32,
        cur_h: u32,
        modes: Vec<DisplayModeCandidate>,
    }

    fn parse_xrandr() -> Vec<XrandrOutput> {
        let Ok(out) = std::process::Command::new("xrandr").arg("--query").output() else {
            return Vec::new();
        };
        if !out.status.success() {
            return Vec::new();
        }
        let stdout = String::from_utf8_lossy(&out.stdout);
        let mut outputs: Vec<XrandrOutput> = Vec::new();
        let mut current: Option<XrandrOutput> = None;

        for line in stdout.lines() {
            if !line.starts_with(' ') && !line.starts_with('\t') {
                if let Some(done) = current.take() {
                    outputs.push(done);
                }
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 && parts[1] == "connected" {
                    current = Some(XrandrOutput {
                        name: parts[0].to_string(),
                        cur_w: 0,
                        cur_h: 0,
                        modes: Vec::new(),
                    });
                }
            } else if let Some(ref mut cur) = current {
                let mut toks = line.split_whitespace();
                if let Some(res_tok) = toks.next() {
                    if let Some((ws, hs)) = res_tok.split_once('x') {
                        if let (Ok(w), Ok(h)) = (ws.parse::<u32>(), hs.parse::<u32>()) {
                            let rest: Vec<&str> = toks.collect();
                            let is_cur = rest.iter().any(|t| t.contains('*'));
                            let freq = rest
                                .first()
                                .and_then(|t| {
                                    t.trim_end_matches(['*', '+'])
                                        .parse::<f32>()
                                        .ok()
                                        .map(|f| f.round() as u32)
                                })
                                .unwrap_or(60);
                            if is_cur {
                                cur.cur_w = w;
                                cur.cur_h = h;
                            }
                            cur.modes.push(DisplayModeCandidate {
                                width: w,
                                height: h,
                                bpp: 32,
                                freq_hz: freq,
                            });
                        }
                    }
                }
            }
        }
        if let Some(done) = current.take() {
            outputs.push(done);
        }
        outputs
    }

    pub fn ensure_usable_display_resolution() -> bool {
        let outputs = parse_xrandr();
        if outputs.is_empty()
            || outputs
                .iter()
                .any(|o| o.cur_w >= HEADLESS_MIN_W && o.cur_h >= HEADLESS_MIN_H)
        {
            return false;
        }
        for o in &outputs {
            if let Some(best) =
                pick_best_display_mode(&o.modes, DEFAULT_TARGET_W, DEFAULT_TARGET_H, true)
            {
                if best.width >= HEADLESS_MIN_W && best.height >= HEADLESS_MIN_H {
                    let mode_arg = format!("{}x{}", best.width, best.height);
                    let ok = std::process::Command::new("xrandr")
                        .args(["--output", &o.name, "--mode", &mode_arg])
                        .status()
                        .map(|s| s.success())
                        .unwrap_or(false);
                    if ok {
                        return true;
                    }
                }
            }
        }
        false
    }

    pub fn set_display_resolution(monitor_idx: u32, width: u32, height: u32) -> (bool, String) {
        let outputs = parse_xrandr();
        let Some(target) = outputs
            .get(monitor_idx as usize)
            .or_else(|| outputs.first())
        else {
            return (false, "No X11/xrandr display output found".into());
        };
        let mode_arg = format!("{}x{}", width, height);
        let ok = std::process::Command::new("xrandr")
            .args(["--output", &target.name, "--mode", &mode_arg])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok {
            (true, format!("Resolution set to {}", mode_arg))
        } else {
            (
                false,
                format!("xrandr could not set {} to {}", target.name, mode_arg),
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picks_exact_1080p_60hz_and_falls_back_cleanly() {
        let modes = vec![
            DisplayModeCandidate {
                width: 640,
                height: 480,
                bpp: 32,
                freq_hz: 60,
            },
            DisplayModeCandidate {
                width: 1920,
                height: 1080,
                bpp: 32,
                freq_hz: 30,
            },
            DisplayModeCandidate {
                width: 1920,
                height: 1080,
                bpp: 32,
                freq_hz: 60,
            },
            DisplayModeCandidate {
                width: 2560,
                height: 1440,
                bpp: 32,
                freq_hz: 60,
            },
        ];

        let exact = pick_best_display_mode(&modes, 1920, 1080, true).unwrap();
        assert_eq!((exact.width, exact.height, exact.freq_hz), (1920, 1080, 60));

        let qhd = pick_best_display_mode(&modes, 2560, 1440, false).unwrap();
        assert_eq!((qhd.width, qhd.height), (2560, 1440));

        assert!(pick_best_display_mode(&modes, 3840, 2160, false).is_none());

        // Headless fallback when 1080p is missing picks 1600x900 over 640x480
        let limited = vec![
            DisplayModeCandidate {
                width: 640,
                height: 480,
                bpp: 32,
                freq_hz: 64,
            },
            DisplayModeCandidate {
                width: 1600,
                height: 900,
                bpp: 32,
                freq_hz: 60,
            },
        ];
        let fb = pick_best_display_mode(&limited, 1920, 1080, true).unwrap();
        assert_eq!((fb.width, fb.height), (1600, 900));
    }
}
