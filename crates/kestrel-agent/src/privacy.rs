use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
#[cfg(target_os = "windows")]
use std::sync::Mutex;
#[cfg(target_os = "windows")]
use tracing::info;

/// Fail-safe per-session controller for physical privacy curtain (screen blanking)
/// and physical mouse/keyboard input blocking.
/// Automatically restores the physical screen and unlocks local input on `Drop`
/// so a disconnect or error can never leave a host PC blacked out or locked.
pub struct PrivacyController {
    curtain_enabled: Arc<AtomicBool>,
    block_input_enabled: Arc<AtomicBool>,
    #[cfg(target_os = "windows")]
    curtain_thread: Mutex<Option<win_impl::CurtainHandle>>,
    #[cfg(target_os = "windows")]
    input_hook_thread: Mutex<Option<win_impl::InputBlockHandle>>,
}

impl Default for PrivacyController {
    fn default() -> Self {
        Self::new()
    }
}

impl PrivacyController {
    pub fn new() -> Self {
        Self {
            curtain_enabled: Arc::new(AtomicBool::new(false)),
            block_input_enabled: Arc::new(AtomicBool::new(false)),
            #[cfg(target_os = "windows")]
            curtain_thread: Mutex::new(None),
            #[cfg(target_os = "windows")]
            input_hook_thread: Mutex::new(None),
        }
    }

    pub fn set_curtain(&self, enabled: bool) -> String {
        let prev = self.curtain_enabled.swap(enabled, Ordering::SeqCst);
        if prev == enabled {
            return if enabled {
                "Screen blanking already active".into()
            } else {
                "Screen blanking already off".into()
            };
        }

        #[cfg(target_os = "windows")]
        {
            let mut slot = self.curtain_thread.lock().unwrap();
            if enabled {
                match win_impl::start_curtain() {
                    Ok(handle) => {
                        *slot = Some(handle);
                        info!("privacy screen blanking enabled (WDA_EXCLUDEFROMCAPTURE)");
                        return "Remote screen blanked (visible only to you)".into();
                    }
                    Err(e) => {
                        self.curtain_enabled.store(false, Ordering::SeqCst);
                        return format!("Unable to blank screen: {e}");
                    }
                }
            } else if let Some(handle) = slot.take() {
                handle.stop();
                info!("privacy screen blanking disabled");
            }
            "Remote screen restored".into()
        }

        #[cfg(target_os = "linux")]
        {
            let arg = if enabled { "off" } else { "on" };
            let _ = std::process::Command::new("xset")
                .args(["dpms", "force", arg])
                .status();
            if enabled {
                "Sent DPMS display blank to Linux host".into()
            } else {
                "Restored Linux display output".into()
            }
        }

        #[cfg(not(any(target_os = "windows", target_os = "linux")))]
        {
            if enabled {
                self.curtain_enabled.store(false, Ordering::SeqCst);
                "Screen blanking is currently supported on Windows and Linux hosts".into()
            } else {
                "Screen blanking off".into()
            }
        }
    }

    pub fn set_block_input(&self, enabled: bool) -> String {
        let prev = self.block_input_enabled.swap(enabled, Ordering::SeqCst);
        if prev == enabled {
            return if enabled {
                "Remote mouse & keyboard already blocked".into()
            } else {
                "Remote mouse & keyboard already unlocked".into()
            };
        }

        #[cfg(target_os = "windows")]
        {
            let mut slot = self.input_hook_thread.lock().unwrap();
            if enabled {
                match win_impl::start_input_block() {
                    Ok(handle) => {
                        *slot = Some(handle);
                        info!("remote physical mouse & keyboard input blocked");
                        return "Remote mouse & keyboard blocked (Ctrl+Alt+Del still unlocks)".into();
                    }
                    Err(e) => {
                        self.block_input_enabled.store(false, Ordering::SeqCst);
                        return format!("Unable to block remote input: {e}");
                    }
                }
            } else if let Some(handle) = slot.take() {
                handle.stop();
                info!("remote physical mouse & keyboard input restored");
            }
            "Remote mouse & keyboard restored".into()
        }

        #[cfg(not(target_os = "windows"))]
        {
            if enabled {
                self.block_input_enabled.store(false, Ordering::SeqCst);
                "Local mouse & keyboard blocking is currently supported on Windows hosts".into()
            } else {
                "Local input unlocked".into()
            }
        }
    }

    pub fn reset_all(&self) {
        if self.curtain_enabled.load(Ordering::SeqCst) {
            let _ = self.set_curtain(false);
        }
        if self.block_input_enabled.load(Ordering::SeqCst) {
            let _ = self.set_block_input(false);
        }
    }
}

impl Drop for PrivacyController {
    fn drop(&mut self) {
        self.reset_all();
    }
}

#[cfg(target_os = "windows")]
mod win_impl {
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::thread::JoinHandle;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        BeginPaint, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect, SetBkMode,
        SetTextColor, DT_CALCRECT, DT_CENTER, PAINTSTRUCT, TRANSPARENT,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CallNextHookEx, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
        GetMessageW, GetSystemMetrics, PeekMessageW, PostMessageW, PostQuitMessage,
        PostThreadMessageW, RegisterClassW, SetWindowDisplayAffinity, SetWindowsHookExW,
        ShowWindow, TranslateMessage, UnhookWindowsHookEx, CS_HREDRAW, CS_VREDRAW, HHOOK,
        KBDLLHOOKSTRUCT, MSG, MSLLHOOKSTRUCT, PM_NOREMOVE, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN,
        SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SW_SHOWNOACTIVATE, WDA_EXCLUDEFROMCAPTURE,
        WH_KEYBOARD_LL, WH_MOUSE_LL, WM_CLOSE, WM_DESTROY, WM_ERASEBKGND, WM_PAINT, WM_QUIT,
        WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
        WS_EX_TRANSPARENT, WS_POPUP,
    };

    const LLKHF_INJECTED: u32 = 0x0000_0010;
    const LLMHF_INJECTED: u32 = 0x0000_0001;

    static BLOCK_REFCOUNT: AtomicUsize = AtomicUsize::new(0);

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub struct CurtainHandle {
        hwnd: usize,
        join: Option<JoinHandle<()>>,
    }

    impl CurtainHandle {
        pub fn stop(mut self) {
            unsafe {
                PostMessageW(self.hwnd as HWND, WM_CLOSE, 0, 0);
            }
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
        }
    }

    unsafe extern "system" fn curtain_wndproc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match msg {
            WM_ERASEBKGND => 1,
            WM_PAINT => {
                let mut ps: PAINTSTRUCT = std::mem::zeroed();
                let hdc = BeginPaint(hwnd, &mut ps);
                let brush = CreateSolidBrush(0x0008_080A);
                FillRect(hdc, &ps.rcPaint, brush);
                DeleteObject(brush);

                SetBkMode(hdc, TRANSPARENT as i32);
                SetTextColor(hdc, 0x00A1_A1AA);
                let mut text = to_wide(
                    "Kestrel Privacy Screen Active\r\nDisplay blanked during remote session — press Ctrl+Alt+Del to unlock",
                );
                let mut rc = RECT {
                    left: ps.rcPaint.left,
                    top: ps.rcPaint.top,
                    right: ps.rcPaint.right,
                    bottom: ps.rcPaint.bottom,
                };
                let mut calc = rc;
                let text_h = DrawTextW(
                    hdc,
                    text.as_mut_ptr(),
                    -1,
                    &mut calc,
                    DT_CENTER | DT_CALCRECT,
                );
                let avail_h = rc.bottom - rc.top;
                if text_h > 0 && text_h < avail_h {
                    rc.top += (avail_h - text_h) / 2;
                }
                DrawTextW(hdc, text.as_mut_ptr(), -1, &mut rc, DT_CENTER);
                EndPaint(hwnd, &ps);
                0
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                0
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                0
            }
            _ => DefWindowProcW(hwnd, msg, wparam, lparam),
        }
    }

    pub fn start_curtain() -> Result<CurtainHandle, String> {
        let (tx, rx) = mpsc::channel::<Result<usize, String>>();
        let join = std::thread::spawn(move || unsafe {
            let hinst = GetModuleHandleW(null());
            let class_name = to_wide("KestrelPrivacyCurtainWindow");
            let wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(curtain_wndproc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: null_mut(),
                hCursor: null_mut(),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: class_name.as_ptr(),
            };
            let _ = RegisterClassW(&wc);

            let vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
            let vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
            let vw = GetSystemMetrics(SM_CXVIRTUALSCREEN).max(1920);
            let vh = GetSystemMetrics(SM_CYVIRTUALSCREEN).max(1080);

            let title = to_wide("Kestrel Privacy Curtain");
            let ex_style =
                WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_LAYERED;
            let hwnd = CreateWindowExW(
                ex_style,
                class_name.as_ptr(),
                title.as_ptr(),
                WS_POPUP,
                vx,
                vy,
                vw,
                vh,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            if hwnd.is_null() {
                let _ = tx.send(Err("CreateWindowExW failed".into()));
                return;
            }
            // Exclude curtain from screen capture so the remote operator still sees the real desktop!
            let ok = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE);
            if ok == 0 {
                DestroyWindow(hwnd);
                let _ = tx.send(Err(
                    "Windows Display Affinity unsupported on this OS version".into(),
                ));
                return;
            }
            // Set full opacity (255) on layered window so physical screen is solid black
            let _ = windows_sys::Win32::UI::WindowsAndMessaging::SetLayeredWindowAttributes(
                hwnd,
                0,
                255,
                windows_sys::Win32::UI::WindowsAndMessaging::LWA_ALPHA,
            );
            ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            let _ = tx.send(Ok(hwnd as usize));

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        });

        let hwnd = rx
            .recv()
            .map_err(|_| "curtain thread terminated early".to_string())??;
        Ok(CurtainHandle {
            hwnd,
            join: Some(join),
        })
    }

    pub struct InputBlockHandle {
        thread_id: u32,
        join: Option<JoinHandle<()>>,
    }

    impl InputBlockHandle {
        pub fn stop(mut self) {
            unsafe {
                PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
            }
            if let Some(j) = self.join.take() {
                let _ = j.join();
            }
        }
    }

    unsafe extern "system" fn ll_keyboard_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code >= 0 && BLOCK_REFCOUNT.load(Ordering::Relaxed) > 0 {
            let kb = &*(lparam as *const KBDLLHOOKSTRUCT);
            // Allow synthetic keystrokes injected by Kestrel's remote input controller!
            if (kb.flags & LLKHF_INJECTED) == 0 {
                return 1;
            }
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }

    unsafe extern "system" fn ll_mouse_proc(
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if code >= 0 && BLOCK_REFCOUNT.load(Ordering::Relaxed) > 0 {
            let ms = &*(lparam as *const MSLLHOOKSTRUCT);
            // Allow synthetic mouse input injected by Kestrel's remote input controller!
            if (ms.flags & LLMHF_INJECTED) == 0 {
                return 1;
            }
        }
        CallNextHookEx(null_mut(), code, wparam, lparam)
    }

    pub fn start_input_block() -> Result<InputBlockHandle, String> {
        let (tx, rx) = mpsc::channel::<Result<u32, String>>();
        let join = std::thread::spawn(move || unsafe {
            let tid = windows_sys::Win32::System::Threading::GetCurrentThreadId();
            // Force Win32 message queue creation BEFORE sending tid so PostThreadMessageW(WM_QUIT) can never race
            let mut msg: MSG = std::mem::zeroed();
            PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);

            let hmod = GetModuleHandleW(null());
            let kb_hook: HHOOK = SetWindowsHookExW(WH_KEYBOARD_LL, Some(ll_keyboard_proc), hmod, 0);
            let ms_hook: HHOOK = SetWindowsHookExW(WH_MOUSE_LL, Some(ll_mouse_proc), hmod, 0);
            if kb_hook.is_null() && ms_hook.is_null() {
                let _ = tx.send(Err("SetWindowsHookExW failed".into()));
                return;
            }
            BLOCK_REFCOUNT.fetch_add(1, Ordering::SeqCst);
            let _ = tx.send(Ok(tid));
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            BLOCK_REFCOUNT.fetch_sub(1, Ordering::SeqCst);
            if !kb_hook.is_null() {
                UnhookWindowsHookEx(kb_hook);
            }
            if !ms_hook.is_null() {
                UnhookWindowsHookEx(ms_hook);
            }
        });

        let thread_id = rx
            .recv()
            .map_err(|_| "input hook thread terminated early".to_string())??;
        Ok(InputBlockHandle {
            thread_id,
            join: Some(join),
        })
    }
}
