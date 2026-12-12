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

/// Attach the calling thread (capture or input) to the currently active Windows input desktop
/// (`Winlogon` login/lock/UAC desktop OR `Default` user desktop). Safe no-op on non-Windows or
/// when running as a standard non-elevated user.
pub fn sync_thread_to_input_desktop() {
    #[cfg(windows)]
    imp::sync_thread_to_input_desktop();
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

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};
    use std::time::Duration;
    use windows_sys::Win32::Foundation::{
        CloseHandle, GENERIC_ALL, HANDLE, WAIT_OBJECT_0,
    };
    use windows_sys::Win32::Security::{
        DuplicateTokenEx, SecurityImpersonation, SetTokenInformation, TokenPrimary,
        TokenSessionId, TOKEN_ALL_ACCESS,
    };
    use windows_sys::Win32::System::RemoteDesktop::WTSGetActiveConsoleSessionId;
    use windows_sys::Win32::System::Services::{
        RegisterServiceCtrlHandlerExW, SetServiceStatus, StartServiceCtrlDispatcherW,
        SERVICE_ACCEPT_SESSIONCHANGE, SERVICE_ACCEPT_SHUTDOWN, SERVICE_ACCEPT_STOP,
        SERVICE_CONTROL_INTERROGATE, SERVICE_CONTROL_SESSIONCHANGE, SERVICE_CONTROL_SHUTDOWN,
        SERVICE_CONTROL_STOP, SERVICE_RUNNING, SERVICE_START_PENDING, SERVICE_STATUS,
        SERVICE_STATUS_HANDLE, SERVICE_STOPPED, SERVICE_STOP_PENDING, SERVICE_TABLE_ENTRYW,
        SERVICE_WIN32_OWN_PROCESS,
    };
    use windows_sys::Win32::System::StationsAndDesktops::{
        CloseDesktop, OpenInputDesktop, SetThreadDesktop, DESKTOP_READOBJECTS,
        DESKTOP_WRITEOBJECTS,
    };
    use windows_sys::Win32::System::Threading::{
        CreateProcessAsUserW, GetCurrentProcess, OpenProcessToken, TerminateProcess,
        WaitForSingleObject, CREATE_NO_WINDOW, PROCESS_INFORMATION, STARTUPINFOW,
    };

    const SERVICE_NAME: &str = "KestrelHostAgent";
    const INVALID_SESSION_ID: u32 = 0xFFFF_FFFF;

    static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);
    static SESSION_CHANGED: AtomicBool = AtomicBool::new(false);
    static STATUS_HANDLE: AtomicPtr<c_void> = AtomicPtr::new(null_mut());

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub fn sync_thread_to_input_desktop() {
        unsafe {
            let mut hdesk = OpenInputDesktop(0, 0, GENERIC_ALL);
            if hdesk.is_null() {
                hdesk = OpenInputDesktop(0, 0, DESKTOP_READOBJECTS | DESKTOP_WRITEOBJECTS);
            }
            if !hdesk.is_null() {
                let _ = SetThreadDesktop(hdesk);
                CloseDesktop(hdesk);
            }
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
        _event_type: u32,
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
        report_status(SERVICE_RUNNING, 0, 0);

        let mut child: Option<ManagedChild> = None;

        while !STOP_REQUESTED.load(Ordering::SeqCst) {
            let _ = SESSION_CHANGED.swap(false, Ordering::SeqCst);
            let active_sid = WTSGetActiveConsoleSessionId();

            if active_sid == INVALID_SESSION_ID {
                if let Some(c) = child.take() {
                    c.stop();
                }
                std::thread::sleep(Duration::from_millis(500));
                continue;
            }

            let need_spawn = match child.as_ref() {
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
}
