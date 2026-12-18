//! Native Windows LocalSystem Boot Service (`--service`) + interactive console desktop broker.
//!
//! Why this exists:
//! - Windows isolates NT Services in Session 0, which cannot capture the desktop or inject input.
//! - Running `kestrel-agent.exe --service` registers with the Windows Service Control Manager (SCM)
//!   at boot (`SERVICE_AUTO_START`, before any user logs in), watches `WTSGetActiveConsoleSessionId()`,
//!   and launches a `SYSTEM` child (`--background --service-child`) inside the active console session.
//! - Inside that console-session child, `sync_thread_to_input_desktop()` attaches the capture & input
//!   threads to whichever input desktop is active (`Winlogon` login/lock/UAC screen OR `Default` user
//!   desktop), so remote access stays online seamlessly across reboots, login screens, and UAC prompts.

use std::path::PathBuf;

/// Shared machine-wide config & identity directory for the Windows System Service (`C:\ProgramData\Kestrel`).
pub fn service_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".to_string());
        PathBuf::from(base).join("Kestrel")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/etc/kestrel")
    }
}

/// Dedicated clipboard staging folder OUTSIDE `C:\ProgramData\Kestrel` (which locks down service secrets
/// to SYSTEM + Admins only). Keeping staging in a sibling directory lets medium-integrity `explorer.exe`
/// and standard/UAC-split users read and paste staged `CF_HDROP` files cleanly.
pub fn service_clipboard_staging_dir() -> PathBuf {
    #[cfg(windows)]
    {
        let base = std::env::var("ProgramData").unwrap_or_else(|_| r"C:\ProgramData".to_string());
        PathBuf::from(base).join("KestrelClipboard")
    }
    #[cfg(not(windows))]
    {
        PathBuf::from("/tmp/kestrel-clipboard")
    }
}

#[derive(Debug, Clone, Copy)]
pub enum UserKnownFolder {
    Home,
    Desktop,
    Downloads,
}

/// Resolve the real logged-in interactive user's Home / Desktop / Downloads folder even when
/// `kestrel-agent` runs as `NT AUTHORITY\SYSTEM` (`--service-child`) or Unix `root`.
/// On Windows, uses `WTSQueryUserToken` + `SHGetKnownFolderPath` (automatically respects
/// OneDrive-redirected Desktop/Documents!). Returns `None` if no interactive user is logged in.
pub fn active_user_folder(kind: UserKnownFolder) -> Option<PathBuf> {
    #[cfg(windows)]
    {
        imp::active_user_folder(kind)
    }
    #[cfg(unix)]
    {
        let euid = unsafe { libc::geteuid() };
        if euid != 0 {
            return None;
        }
        // Try SUDO_USER / macOS /dev/console owner to resolve the active desktop user's home
        let home: Option<PathBuf> = {
            #[cfg(target_os = "macos")]
            {
                use std::os::unix::fs::MetadataExt;
                std::fs::metadata("/dev/console")
                    .ok()
                    .and_then(|m| {
                        let uid = m.uid();
                        if uid == 0 {
                            return None;
                        }
                        let pw = unsafe { libc::getpwuid(uid) };
                        if pw.is_null() {
                            return None;
                        }
                        let dir = unsafe { std::ffi::CStr::from_ptr((*pw).pw_dir) }
                            .to_string_lossy()
                            .to_string();
                        if dir.is_empty() { None } else { Some(PathBuf::from(dir)) }
                    })
            }
            #[cfg(not(target_os = "macos"))]
            {
                std::env::var("SUDO_USER")
                    .ok()
                    .filter(|u| !u.is_empty() && u != "root")
                    .and_then(|user| {
                        let c_user = std::ffi::CString::new(user).ok()?;
                        let pw = unsafe { libc::getpwnam(c_user.as_ptr()) };
                        if pw.is_null() {
                            return None;
                        }
                        let dir = unsafe { std::ffi::CStr::from_ptr((*pw).pw_dir) }
                            .to_string_lossy()
                            .to_string();
                        if dir.is_empty() { None } else { Some(PathBuf::from(dir)) }
                    })
            }
        };
        let home = home?;
        match kind {
            UserKnownFolder::Home => Some(home),
            UserKnownFolder::Desktop => Some(home.join("Desktop")),
            UserKnownFolder::Downloads => Some(home.join("Downloads")),
        }
    }
}

/// Run a brief filesystem operation while impersonating the active interactive Windows console
/// user when `kestrel-agent` runs as `NT AUTHORITY\SYSTEM` (`--service-child`).
/// This allows reading files copied from per-user mapped network drives (`Z:\`, `Y:\`),
/// OneDrive Files On-Demand placeholders, and user-private folders.
/// Always reverts to SYSTEM via a Drop guard (even on panic). Safe no-op on non-Windows.
pub fn with_active_user_impersonation<T>(f: impl FnOnce() -> T) -> T {
    #[cfg(windows)]
    {
        imp::with_active_user_impersonation(f)
    }
    #[cfg(not(windows))]
    {
        f()
    }
}

/// Attach the calling thread (capture or input) to the currently active Windows input desktop
/// (`Winlogon` login/lock/UAC desktop OR `Default` user desktop). Returns `true` when the active
/// desktop switched so callers can invalidate cached GDI surfaces & monitor bounds.
/// Safe no-op (`false`) on non-Windows or when running as a standard non-elevated user.
pub fn sync_thread_to_input_desktop() -> bool {
    #[cfg(windows)]
    {
        imp::sync_thread_to_input_desktop()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Gently wake a sleeping or post-RDP-blanked Windows console display (throttled to once every 3s).
pub fn wake_windows_display() {
    #[cfg(windows)]
    imp::wake_windows_display();
}

/// Reclaim an active or disconnected Windows RDP session back to the physical console (`tscon`)
/// when running as `LocalSystem` (boot service child), so a connecting Kestrel viewer cleanly
/// takes over live desktop pixels instead of seeing a black screen. Throttled to once every 5s.
pub fn reclaim_rdp_session_to_console() -> bool {
    #[cfg(windows)]
    {
        imp::reclaim_rdp_session_to_console()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Entry point for `kestrel-agent.exe --service` (invoked by Windows SCM).
pub fn run_windows_service() -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        imp::run_windows_service()
    }
    #[cfg(not(windows))]
    {
        anyhow::bail!("--service is only supported on Windows (use systemd on Linux or launchd on macOS)")
    }
}

/// Register (or update) and start the `KestrelHostAgent` LocalSystem boot service via native Win32 SCM APIs.
pub fn install_windows_service() -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        imp::install_windows_service()
    }
    #[cfg(not(windows))]
    {
        anyhow::bail!("--install-service is only supported on Windows")
    }
}

/// Stop the `KestrelHostAgent` service cleanly via native Win32 SCM APIs (no-op if not installed).
pub fn stop_windows_service() -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        imp::stop_windows_service()
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

/// Stop and remove the `KestrelHostAgent` service via native Win32 SCM APIs (no-op if not installed).
pub fn uninstall_windows_service() -> anyhow::Result<()> {
    #[cfg(windows)]
    {
        imp::uninstall_windows_service()
    }
    #[cfg(not(windows))]
    {
        Ok(())
    }
}

#[cfg(windows)]
mod imp {
    use std::cell::RefCell;
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};
    use windows_sys::Win32::Foundation::{
        CloseHandle, GetLastError, ERROR_SERVICE_ALREADY_RUNNING, ERROR_SERVICE_DOES_NOT_EXIST,
        ERROR_SERVICE_NOT_ACTIVE, GENERIC_ALL, HANDLE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::{
        DuplicateTokenEx, ImpersonateLoggedOnUser, RevertToSelf, SecurityImpersonation,
        SetTokenInformation, TokenPrimary, TokenSessionId, TOKEN_ALL_ACCESS,
    };
    use windows_sys::Win32::System::Power::{
        SetThreadExecutionState, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
    };
    use windows_sys::Win32::System::RemoteDesktop::{
        WTSActive, WTSDisconnected, WTSEnumerateSessionsW, WTSFreeMemory,
        WTSGetActiveConsoleSessionId, WTS_CURRENT_SERVER_HANDLE, WTS_SESSION_INFOW,
    };
    use windows_sys::Win32::System::Services::{
        ChangeServiceConfig2W, ChangeServiceConfigW, CloseServiceHandle, ControlService,
        CreateServiceW, DeleteService, OpenSCManagerW, OpenServiceW, QueryServiceStatus,
        RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW,
        StartServiceW, SC_ACTION, SC_ACTION_RESTART, SC_HANDLE, SC_MANAGER_ALL_ACCESS,
        SC_MANAGER_CONNECT, SERVICE_ACCEPT_SESSIONCHANGE, SERVICE_ACCEPT_SHUTDOWN,
        SERVICE_ACCEPT_STOP, SERVICE_ALL_ACCESS, SERVICE_AUTO_START, SERVICE_CONFIG_DESCRIPTION,
        SERVICE_CONFIG_FAILURE_ACTIONS, SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SESSIONCHANGE,
        SERVICE_CONTROL_SHUTDOWN, SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW, SERVICE_ERROR_NORMAL,
        SERVICE_FAILURE_ACTIONSW, SERVICE_QUERY_STATUS, SERVICE_RUNNING,
        SERVICE_START_PENDING, SERVICE_STATUS, SERVICE_STATUS_HANDLE, SERVICE_STOP,
        SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW, SERVICE_WIN32_OWN_PROCESS,
    };
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, GetUserObjectInformationW, OpenInputDesktop, SetThreadDesktop,
        DESKTOP_READOBJECTS, DESKTOP_WRITEOBJECTS, UOI_NAME,
    };
    use windows_sys::Win32::System::Threading::{
        CreateProcessAsUserW, GetCurrentProcess, OpenProcessToken, TerminateProcess,
        WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_INFORMATION, STARTUPINFOW,
    };
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        SendInput, INPUT, INPUT_0, INPUT_MOUSE, MOUSEEVENTF_MOVE, MOUSEINPUT,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        SendMessageTimeoutW, HWND_BROADCAST, SC_MONITORPOWER, SMTO_ABORTIFHUNG, WM_SYSCOMMAND,
    };

    const SERVICE_NAME: &str = "KestrelHostAgent";
    const INVALID_SESSION_ID: u32 = 0xFFFF_FFFF;
    const WTS_CONSOLE_CONNECT: u32 = 1;
    const WTS_CONSOLE_DISCONNECT: u32 = 2;
    const WTS_REMOTE_CONNECT: u32 = 3;
    const WTS_REMOTE_DISCONNECT: u32 = 4;

    static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
    static SESSION_CHANGED: AtomicBool = AtomicBool::new(false);
    static FORCE_RESPAWN: AtomicBool = AtomicBool::new(false);
    static LAST_WAKE_MS: AtomicU64 = AtomicU64::new(0);
    static LAST_RECLAIM_MS: AtomicU64 = AtomicU64::new(0);
    static STATUS_HANDLE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

    thread_local! {
        static LAST_DESKTOP_NAME: RefCell<String> = const { RefCell::new(String::new()) };
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn desktop_name(hdesk: *mut c_void) -> String {
        let mut buf = [0u16; 128];
        let mut needed: u32 = 0;
        let ok = unsafe {
            GetUserObjectInformationW(
                hdesk,
                UOI_NAME,
                buf.as_mut_ptr().cast(),
                (buf.len() * std::mem::size_of::<u16>()) as u32,
                &mut needed,
            )
        };
        if ok == 0 {
            return String::new();
        }
        let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
        String::from_utf16_lossy(&buf[..len])
    }

    pub fn sync_thread_to_input_desktop() -> bool {
        unsafe {
            let mut hdesk = OpenInputDesktop(0, 0, GENERIC_ALL);
            if hdesk.is_null() {
                hdesk = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS);
            }
            if hdesk.is_null() {
                return false;
            }
            let name = desktop_name(hdesk);
            let changed = LAST_DESKTOP_NAME.with(|slot| {
                let mut prev = slot.borrow_mut();
                if *prev != name || prev.is_empty() {
                    let was_non_empty = !prev.is_empty();
                    *prev = name;
                    was_non_empty
                } else {
                    false
                }
            });
            let _ = SetThreadDesktop(hdesk);
            CloseDesktop(hdesk);
            changed
        }
    }

    pub fn wake_windows_display() {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let prev = LAST_WAKE_MS.load(Ordering::Relaxed);
        if now_ms.saturating_sub(prev) < 3_000 {
            return;
        }
        LAST_WAKE_MS.store(now_ms, Ordering::Relaxed);

        unsafe {
            // Wake display from DPMS power-save / post-RDP blanking without moving cursor
            let _ = SetThreadExecutionState(ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
            let inp = INPUT {
                r#type: INPUT_MOUSE,
                Anonymous: INPUT_0 {
                    mi: MOUSEINPUT {
                        dx: 0,
                        dy: 0,
                        mouseData: 0,
                        dwFlags: MOUSEEVENTF_MOVE,
                        time: 0,
                        dwExtraInfo: 0,
                    },
                },
            };
            let _ = SendInput(1, &inp, std::mem::size_of::<INPUT>() as i32);
            let mut result: usize = 0;
            let _ = SendMessageTimeoutW(
                HWND_BROADCAST,
                WM_SYSCOMMAND,
                SC_MONITORPOWER as usize,
                -1isize,
                SMTO_ABORTIFHUNG,
                150,
                &mut result,
            );
        }
    }

    unsafe fn wide_ptr_to_string(ptr: *const u16) -> String {
        if ptr.is_null() {
            return String::new();
        }
        let mut len = 0usize;
        while len < 256 && *ptr.add(len) != 0 {
            len += 1;
        }
        let slice = std::slice::from_raw_parts(ptr, len);
        String::from_utf16_lossy(slice)
    }

    pub fn reclaim_rdp_session_to_console() -> bool {
        let now_ms = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        let prev = LAST_RECLAIM_MS.load(Ordering::Relaxed);
        if now_ms.saturating_sub(prev) < 5_000 {
            return false;
        }

        let target_sid: Option<u32> = unsafe {
            let mut ptr: *mut WTS_SESSION_INFOW = null_mut();
            let mut count: u32 = 0;
            if WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut ptr, &mut count) == 0
                || ptr.is_null()
            {
                return false;
            }
            let sessions = std::slice::from_raw_parts(ptr, count as usize);
            let mut active_console_exists = false;
            let mut active_rdp_sid: Option<u32> = None;
            let mut disconnected_user_sid: Option<u32> = None;

            for s in sessions {
                if s.SessionId == 0 {
                    continue;
                }
                let station = wide_ptr_to_string(s.pWinStationName);
                let station_upper = station.to_ascii_uppercase();
                if s.State == WTSActive && station_upper == "CONSOLE" {
                    active_console_exists = true;
                } else if s.State == WTSActive && station_upper.starts_with("RDP") {
                    active_rdp_sid = Some(s.SessionId);
                } else if s.State == WTSDisconnected && disconnected_user_sid.is_none() {
                    disconnected_user_sid = Some(s.SessionId);
                }
            }
            WTSFreeMemory(ptr.cast());

            // 1) Someone is currently connected via RDP -> take over back to physical Console GPU.
            // 2) Someone previously disconnected from RDP leaving no active Console user -> reclaim it.
            if let Some(sid) = active_rdp_sid {
                Some(sid)
            } else if !active_console_exists {
                disconnected_user_sid
            } else {
                None
            }
        };

        let Some(sid) = target_sid else {
            return false;
        };
        LAST_RECLAIM_MS.store(now_ms, Ordering::Relaxed);

        use std::os::windows::process::CommandExt;
        let tscon = std::env::var("SystemRoot")
            .map(|r| format!(r"{}\System32\tscon.exe", r))
            .unwrap_or_else(|_| r"C:\Windows\System32\tscon.exe".to_string());
        let ok = std::process::Command::new(&tscon)
            .creation_flags(0x0800_0000)
            .args([&sid.to_string(), "/dest:console"])
            .status()
            .map(|st| st.success())
            .unwrap_or(false);
        if ok {
            tracing::info!(session_id = sid, "reclaimed RDP/disconnected session to physical console via tscon");
            std::thread::sleep(Duration::from_millis(350));
            wake_windows_display();
            let _ = sync_thread_to_input_desktop();
        }
        ok
    }

    /// Choose the best interactive Windows session to host the capture/input child:
    /// 1. Prefer any non-zero `WTSActive` session (follows active Console OR active RDP sessions).
    /// 2. Otherwise fall back to `WTSGetActiveConsoleSessionId()` (physical Console / Winlogon
    ///    after an RDP session disconnects).
    fn pick_best_interactive_session() -> u32 {
        unsafe {
            let mut ptr: *mut WTS_SESSION_INFOW = null_mut();
            let mut count: u32 = 0;
            if WTSEnumerateSessionsW(WTS_CURRENT_SERVER_HANDLE, 0, 1, &mut ptr, &mut count) != 0
                && !ptr.is_null()
            {
                let sessions = std::slice::from_raw_parts(ptr, count as usize);
                let active_user_sid = sessions
                    .iter()
                    .find(|s| s.SessionId != 0 && s.State == WTSActive)
                    .map(|s| s.SessionId);
                WTSFreeMemory(ptr.cast());
                if let Some(sid) = active_user_sid {
                    return sid;
                }
            }
            WTSGetActiveConsoleSessionId()
        }
    }

    fn report_status(state: u32, wait_hint: u32, win32_exit: u32) {
        let handle: SERVICE_STATUS_HANDLE = STATUS_HANDLE.load(Ordering::Acquire);
        if handle.is_null() {
            return;
        }
        let controls_accepted = if state == SERVICE_RUNNING {
            SERVICE_ACCEPT_STOP | SERVICE_ACCEPT_SHUTDOWN | SERVICE_ACCEPT_SESSIONCHANGE
        } else {
            0
        };
        let status = SERVICE_STATUS {
            dwServiceType: SERVICE_WIN32_OWN_PROCESS,
            dwCurrentState: state,
            dwControlsAccepted: controls_accepted,
            dwWin32ExitCode: win32_exit,
            dwServiceSpecificExitCode: 0,
            dwCheckPoint: 0,
            dwWaitHint: wait_hint,
        };
        unsafe {
            let _ = SetServiceStatus(handle, &status);
        }
    }

    unsafe extern "system" fn service_ctrl_handler(
        control: u32,
        event_type: u32,
        _event_data: *mut c_void,
        _context: *mut c_void,
    ) -> u32 {
        match control {
            SERVICE_CONTROL_STOP | SERVICE_CONTROL_SHUTDOWN => {
                STOP_REQUESTED.store(true, Ordering::SeqCst);
                report_status(SERVICE_STOP_PENDING, 4000, 0);
                0
            }
            SERVICE_CONTROL_SESSIONCHANGE => {
                SESSION_CHANGED.store(true, Ordering::SeqCst);
                // Only respawn on actual console/RDP display-driver transitions — NEVER on
                // WTS_SESSION_LOGON / WTS_SESSION_UNLOCK, which would kill an active remote session
                // right when the operator unlocks the Windows lock screen!
                if matches!(
                    event_type,
                    WTS_CONSOLE_CONNECT
                        | WTS_CONSOLE_DISCONNECT
                        | WTS_REMOTE_CONNECT
                        | WTS_REMOTE_DISCONNECT
                ) {
                    FORCE_RESPAWN.store(true, Ordering::SeqCst);
                }
                0
            }
            SERVICE_CONTROL_INTERROGATE => 0,
            _ => 0,
        }
    }

    struct ManagedChild {
        process: HANDLE,
        session_id: u32,
    }

    impl ManagedChild {
        fn is_alive(&self) -> bool {
            unsafe { WaitForSingleObject(self.process, 0) != WAIT_OBJECT_0 }
        }

        fn stop(self) {
            unsafe {
                let _ = TerminateProcess(self.process, 0);
                let _ = WaitForSingleObject(self.process, 2500);
                CloseHandle(self.process);
            }
        }
    }

    fn spawn_console_child(session_id: u32) -> Option<ManagedChild> {
        let exe = std::env::current_exe().ok()?;
        let exe_str = exe.to_string_lossy();
        let mut cmd_str = format!("\"{}\" --background --service-child", exe_str);
        // Forward optional explicit CLI overrides (excluding --service / --service-child / --background)
        for arg in std::env::args().skip(1) {
            if matches!(arg.as_str(), "--service" | "--service-child" | "--background") {
                continue;
            }
            cmd_str.push(' ');
            if arg.contains(' ') || arg.contains('"') {
                cmd_str.push('"');
                cmd_str.push_str(&arg.replace('"', "\\\""));
                cmd_str.push('"');
            } else {
                cmd_str.push_str(&arg);
            }
        }

        let exe_w = wide(&exe_str);
        let mut cmd_w = wide(&cmd_str);
        let mut desktop_w = wide(r"winsta0\default");

        unsafe {
            let mut proc_token: HANDLE = null_mut();
            if OpenProcessToken(GetCurrentProcess(), TOKEN_ALL_ACCESS, &mut proc_token) == 0 {
                return None;
            }

            let mut dup_token: HANDLE = null_mut();
            let dup_ok = DuplicateTokenEx(
                proc_token,
                TOKEN_ALL_ACCESS,
                null(),
                SecurityImpersonation,
                TokenPrimary,
                &mut dup_token,
            );
            CloseHandle(proc_token);
            if dup_ok == 0 || dup_token.is_null() {
                return None;
            }

            let sid = session_id;
            let set_ok = SetTokenInformation(
                dup_token,
                TokenSessionId,
                (&sid as *const u32).cast(),
                std::mem::size_of::<u32>() as u32,
            );
            if set_ok == 0 {
                CloseHandle(dup_token);
                return None;
            }

            let mut si: STARTUPINFOW = std::mem::zeroed();
            si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
            si.lpDesktop = desktop_w.as_mut_ptr();
            let mut pi: PROCESS_INFORMATION = std::mem::zeroed();

            let created = CreateProcessAsUserW(
                dup_token,
                exe_w.as_ptr(),
                cmd_w.as_mut_ptr(),
                null(),
                null(),
                0,
                CREATE_NO_WINDOW,
                null(),
                null(),
                &si,
                &mut pi,
            );
            CloseHandle(dup_token);
            if created == 0 || pi.hProcess.is_null() {
                return None;
            }
            if !pi.hThread.is_null() {
                CloseHandle(pi.hThread);
            }
            Some(ManagedChild {
                process: pi.hProcess,
                session_id,
            })
        }
    }

    unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
        let name_w = wide(SERVICE_NAME);
        let handle = RegisterServiceCtrlHandlerExW(
            name_w.as_ptr(),
            Some(service_ctrl_handler),
            null(),
        );
        if handle.is_null() {
            return;
        }
        STATUS_HANDLE.store(handle, Ordering::Release);
        report_status(SERVICE_START_PENDING, 5000, 0);
        crate::updater::cleanup_old_binary();
        STOP_REQUESTED.store(false, Ordering::SeqCst);
        SESSION_CHANGED.store(false, Ordering::SeqCst);
        FORCE_RESPAWN.store(false, Ordering::SeqCst);
        report_status(SERVICE_RUNNING, 0, 0);

        let mut child: Option<ManagedChild> = None;

        while !STOP_REQUESTED.load(Ordering::SeqCst) {
            let _ = SESSION_CHANGED.swap(false, Ordering::SeqCst);
            let force_respawn = FORCE_RESPAWN.swap(false, Ordering::SeqCst);
            if force_respawn {
                // Allow Windows 450ms to finish transitioning RdpDD <-> physical GPU display driver
                std::thread::sleep(Duration::from_millis(450));
            }
            let active_sid = pick_best_interactive_session();

            if active_sid == INVALID_SESSION_ID {
                if let Some(c) = child.take() {
                    c.stop();
                }
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }

            let need_spawn = force_respawn
                || match child.as_ref() {
                    None => true,
                    Some(c) if c.session_id != active_sid => true,
                    Some(c) if !c.is_alive() => true,
                    Some(_) => false,
                };

            if need_spawn {
                if let Some(c) = child.take() {
                    c.stop();
                }
                child = spawn_console_child(active_sid);
                if child.is_none() {
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
            }

            std::thread::sleep(Duration::from_millis(500));
        }

        if let Some(c) = child.take() {
            c.stop();
        }
        report_status(SERVICE_STOPPED, 0, 0);
    }

    pub fn run_windows_service() -> anyhow::Result<()> {
        let mut name_w = wide(SERVICE_NAME);
        let table = [
            SERVICE_TABLE_ENTRYW {
                lpServiceName: name_w.as_mut_ptr(),
                lpServiceProc: Some(service_main),
            },
            SERVICE_TABLE_ENTRYW {
                lpServiceName: null_mut(),
                lpServiceProc: None,
            },
        ];
        let ok = unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) };
        if ok == 0 {
            anyhow::bail!(
                "StartServiceCtrlDispatcherW failed (run via Windows Service Manager, not interactively)"
            );
        }
        Ok(())
    }

    const DELETE_ACCESS: u32 = 0x0001_0000;

    unsafe fn stop_and_wait(svc: SC_HANDLE) {
        let mut status: SERVICE_STATUS = std::mem::zeroed();
        if ControlService(svc, SERVICE_CONTROL_STOP, &mut status) == 0 {
            let err = GetLastError();
            if err == ERROR_SERVICE_NOT_ACTIVE {
                return;
            }
        }
        for _ in 0..32 {
            if QueryServiceStatus(svc, &mut status) == 0 || status.dwCurrentState == SERVICE_STOPPED {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
    }

    pub fn stop_windows_service() -> anyhow::Result<()> {
        let name_w = wide(SERVICE_NAME);
        unsafe {
            let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
            if scm.is_null() {
                anyhow::bail!("OpenSCManagerW failed (error {})", GetLastError());
            }
            let svc = OpenServiceW(scm, name_w.as_ptr(), SERVICE_STOP | SERVICE_QUERY_STATUS);
            if svc.is_null() {
                let err = GetLastError();
                CloseServiceHandle(scm);
                if err == ERROR_SERVICE_DOES_NOT_EXIST {
                    return Ok(());
                }
                anyhow::bail!("OpenServiceW failed (error {})", err);
            }
            stop_and_wait(svc);
            CloseServiceHandle(svc);
            CloseServiceHandle(scm);
        }
        Ok(())
    }

    pub fn uninstall_windows_service() -> anyhow::Result<()> {
        let name_w = wide(SERVICE_NAME);
        unsafe {
            let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
            if scm.is_null() {
                anyhow::bail!("OpenSCManagerW failed (error {})", GetLastError());
            }
            let svc = OpenServiceW(
                scm,
                name_w.as_ptr(),
                SERVICE_STOP | SERVICE_QUERY_STATUS | DELETE_ACCESS,
            );
            if svc.is_null() {
                let err = GetLastError();
                CloseServiceHandle(scm);
                if err == ERROR_SERVICE_DOES_NOT_EXIST {
                    return Ok(());
                }
                anyhow::bail!("OpenServiceW failed (error {})", err);
            }
            stop_and_wait(svc);
            let del_ok = DeleteService(svc);
            let del_err = GetLastError();
            CloseServiceHandle(svc);
            CloseServiceHandle(scm);
            if del_ok == 0 && del_err != ERROR_SERVICE_DOES_NOT_EXIST {
                anyhow::bail!("DeleteService failed (error {})", del_err);
            }
        }
        Ok(())
    }

    pub fn install_windows_service() -> anyhow::Result<()> {
        let exe = std::env::current_exe()?;
        let bin_path = format!("\"{}\" --service", exe.display());
        let name_w = wide(SERVICE_NAME);
        let display_w = wide("Kestrel Host Agent");
        let bin_w = wide(&bin_path);
        let mut desc_w = wide("Zero-port E2EE Kestrel Remote Host Agent (starts at boot before login)");

        unsafe {
            let scm = OpenSCManagerW(null(), null(), SC_MANAGER_ALL_ACCESS);
            if scm.is_null() {
                anyhow::bail!(
                    "OpenSCManagerW failed (error {} — run as Administrator)",
                    GetLastError()
                );
            }

            let existing = OpenServiceW(scm, name_w.as_ptr(), SERVICE_ALL_ACCESS);
            let svc = if !existing.is_null() {
                stop_and_wait(existing);
                let cfg_ok = ChangeServiceConfigW(
                    existing,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    bin_w.as_ptr(),
                    null(),
                    null_mut(),
                    null(),
                    null(),
                    null(),
                    display_w.as_ptr(),
                );
                if cfg_ok == 0 {
                    let err = GetLastError();
                    CloseServiceHandle(existing);
                    CloseServiceHandle(scm);
                    anyhow::bail!("ChangeServiceConfigW failed (error {})", err);
                }
                existing
            } else {
                let created = CreateServiceW(
                    scm,
                    name_w.as_ptr(),
                    display_w.as_ptr(),
                    SERVICE_ALL_ACCESS,
                    SERVICE_WIN32_OWN_PROCESS,
                    SERVICE_AUTO_START,
                    SERVICE_ERROR_NORMAL,
                    bin_w.as_ptr(),
                    null(),
                    null_mut(),
                    null(),
                    null(),
                    null(),
                );
                if created.is_null() {
                    let err = GetLastError();
                    CloseServiceHandle(scm);
                    anyhow::bail!("CreateServiceW failed (error {})", err);
                }
                created
            };

            let desc = SERVICE_DESCRIPTIONW {
                lpDescription: desc_w.as_mut_ptr(),
            };
            let _ = ChangeServiceConfig2W(
                svc,
                SERVICE_CONFIG_DESCRIPTION,
                (&desc as *const SERVICE_DESCRIPTIONW).cast(),
            );

            let mut actions = [
                SC_ACTION {
                    Type: SC_ACTION_RESTART,
                    Delay: 3_000,
                },
                SC_ACTION {
                    Type: SC_ACTION_RESTART,
                    Delay: 5_000,
                },
                SC_ACTION {
                    Type: SC_ACTION_RESTART,
                    Delay: 10_000,
                },
            ];
            let fail = SERVICE_FAILURE_ACTIONSW {
                dwResetPeriod: 86_400,
                lpRebootMsg: null_mut(),
                lpCommand: null_mut(),
                cActions: actions.len() as u32,
                lpsaActions: actions.as_mut_ptr(),
            };
            let _ = ChangeServiceConfig2W(
                svc,
                SERVICE_CONFIG_FAILURE_ACTIONS,
                (&fail as *const SERVICE_FAILURE_ACTIONSW).cast(),
            );

            let start_ok = StartServiceW(svc, 0, null());
            let start_err = GetLastError();
            CloseServiceHandle(svc);
            CloseServiceHandle(scm);
            if start_ok == 0 && start_err != ERROR_SERVICE_ALREADY_RUNNING {
                anyhow::bail!("StartServiceW failed (error {})", start_err);
            }
        }
        Ok(())
    }

    pub fn active_user_folder(kind: super::UserKnownFolder) -> Option<std::path::PathBuf> {
        use windows_sys::Win32::System::Com::CoTaskMemFree;
        use windows_sys::Win32::System::RemoteDesktop::{
            ProcessIdToSessionId, WTSQueryUserToken,
        };
        use windows_sys::Win32::System::Threading::GetCurrentProcessId;
        use windows_sys::Win32::UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Downloads, FOLDERID_Profile, FOLDERID_Public,
            FOLDERID_PublicDesktop, SHGetKnownFolderPath,
        };

        // Only needed when running under LocalSystem service child (otherwise UserDirs is already the user)
        if std::env::var("KESTREL_SERVICE_CHILD").ok().as_deref() != Some("1") {
            return None;
        }

        let folder_id = match kind {
            super::UserKnownFolder::Home => &FOLDERID_Profile,
            super::UserKnownFolder::Desktop => &FOLDERID_Desktop,
            super::UserKnownFolder::Downloads => &FOLDERID_Downloads,
        };

        unsafe {
            let mut sid: u32 = 0;
            if ProcessIdToSessionId(GetCurrentProcessId(), &mut sid) == 0 || sid == 0 {
                sid = WTSGetActiveConsoleSessionId();
            }
            let mut token: HANDLE = null_mut();
            let has_user = sid != 0xFFFF_FFFF && sid != 0 && WTSQueryUserToken(sid, &mut token) != 0;

            let mut raw_ptr: *mut u16 = null_mut();
            let hr = if has_user && !token.is_null() {
                let r = SHGetKnownFolderPath(folder_id, 0, token, &mut raw_ptr);
                CloseHandle(token);
                r
            } else {
                // At Lock/Login screen with no logged-in session, fall back to C:\Users\Public
                let pub_id = match kind {
                    super::UserKnownFolder::Desktop => &FOLDERID_PublicDesktop,
                    _ => &FOLDERID_Public,
                };
                SHGetKnownFolderPath(pub_id, 0, null_mut(), &mut raw_ptr)
            };

            if hr != 0 || raw_ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while *raw_ptr.add(len) != 0 && len < 32768 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(raw_ptr, len);
            let path = std::path::PathBuf::from(String::from_utf16_lossy(slice));
            CoTaskMemFree(raw_ptr.cast());
            if path.as_os_str().is_empty() {
                None
            } else {
                Some(path)
            }
        }
    }

    pub fn with_active_user_impersonation<T>(f: impl FnOnce() -> T) -> T {
        use windows_sys::Win32::System::RemoteDesktop::{
            ProcessIdToSessionId, WTSQueryUserToken,
        };
        use windows_sys::Win32::System::Threading::GetCurrentProcessId;

        if std::env::var("KESTREL_SERVICE_CHILD").ok().as_deref() != Some("1") {
            return f();
        }

        struct RevertGuard {
            impersonated: bool,
            token: HANDLE,
        }
        impl Drop for RevertGuard {
            fn drop(&mut self) {
                unsafe {
                    if self.impersonated {
                        let _ = RevertToSelf();
                    }
                    if !self.token.is_null() {
                        CloseHandle(self.token);
                    }
                }
            }
        }

        let _guard = unsafe {
            let mut sid: u32 = 0;
            if ProcessIdToSessionId(GetCurrentProcessId(), &mut sid) == 0 || sid == 0 {
                sid = pick_best_interactive_session();
            }
            let mut token: HANDLE = null_mut();
            let impersonated = if sid != INVALID_SESSION_ID
                && sid != 0
                && WTSQueryUserToken(sid, &mut token) != 0
                && !token.is_null()
            {
                ImpersonateLoggedOnUser(token) != 0
            } else {
                false
            };
            RevertGuard {
                impersonated,
                token,
            }
        };

        f()
    }
}
