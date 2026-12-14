//! Ultra-lightweight native Windows System Tray icon & Settings dialog for `kestrel-agent`.
//! Uses pure Win32 APIs (`windows-sys`) with zero heavy GUI runtime (~0.2 MB RAM).
//! On non-Windows platforms, this module is a zero-cost no-op so headless servers stay clean.

use crate::AgentControl;
use std::path::PathBuf;

#[cfg(windows)]
pub fn start_tray_thread(control: AgentControl, config_path: PathBuf) {
    std::thread::Builder::new()
        .name("kestrel-tray".into())
        .spawn(move || {
            win32_tray::run(control, config_path);
        })
        .ok();
}

#[cfg(not(windows))]
pub fn start_tray_thread(_control: AgentControl, _config_path: PathBuf) {}

#[cfg(windows)]
pub fn show_balloon(title: &str, message: &str, is_warning: bool) {
    win32_tray::show_balloon(title, message, is_warning);
}

#[cfg(not(windows))]
pub fn show_balloon(_title: &str, _message: &str, _is_warning: bool) {}

#[cfg(windows)]
pub fn close_tray() {
    win32_tray::close_tray();
}

#[cfg(not(windows))]
pub fn close_tray() {}

#[cfg(windows)]
mod win32_tray {
    use crate::{normalize_ws_url, ws_url_to_display_http, AgentControl};
    use std::path::PathBuf;
    use std::ptr::{null, null_mut};
    use std::sync::atomic::{AtomicPtr, Ordering};
    use std::sync::OnceLock;
    use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, WPARAM};
    use windows_sys::Win32::Graphics::Gdi::{
        CreateFontW, DeleteObject, CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, COLOR_WINDOW,
        DEFAULT_CHARSET, DEFAULT_PITCH, FF_DONTCARE, FW_NORMAL, HFONT, OUT_DEFAULT_PRECIS,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::UI::Shell::{
        ShellExecuteW, Shell_NotifyIconW, NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_TIP, NIIF_INFO,
        NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY, NOTIFYICONDATAW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, GetCursorPos, GetMessageW, GetSystemMetrics, GetWindowTextLengthW,
        GetWindowTextW, LoadCursorW, LoadIconW, MessageBoxW, PostMessageW, PostQuitMessage,
        RegisterClassW, RegisterWindowMessageW, SendMessageW, SetForegroundWindow, SetTimer,
        ShowWindow, TrackPopupMenu, TranslateMessage, BS_DEFPUSHBUTTON, BS_PUSHBUTTON, CS_HREDRAW,
        CS_VREDRAW, ES_AUTOHSCROLL, IDC_ARROW, MB_ICONERROR, MB_OK, MF_DISABLED, MF_GRAYED,
        MF_SEPARATOR, MF_STRING, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, TPM_BOTTOMALIGN,
        TPM_LEFTALIGN, WM_APP, WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_LBUTTONDBLCLK, WM_RBUTTONUP,
        WM_SETFONT, WM_TIMER, WNDCLASSW, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE, WS_OVERLAPPED,
        WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
    };

    const WM_TRAY_ICON: u32 = WM_APP + 1;
    const TRAY_UID: u32 = 1001;
    const TIMER_TIP_UPDATE: usize = 1;

    const ID_MENU_STATUS: usize = 2001;
    const ID_MENU_SETTINGS: usize = 2002;
    const ID_MENU_PAUSE: usize = 2003;
    const ID_MENU_RECONNECT: usize = 2004;
    const ID_MENU_UPDATE: usize = 2007;
    const ID_MENU_OPEN_DIR: usize = 2005;
    const ID_MENU_QUIT: usize = 2006;

    const ID_EDIT_SERVER: isize = 3001;
    const ID_EDIT_TOKEN: isize = 3002;
    const ID_EDIT_NAME: isize = 3003;
    const ID_BTN_SAVE: isize = 3004;
    const ID_BTN_CANCEL: isize = 3005;

    struct TrayContext {
        control: AgentControl,
        config_path: PathBuf,
    }

    static TRAY_CTX: OnceLock<TrayContext> = OnceLock::new();
    static TRAY_HWND: AtomicPtr<std::ffi::c_void> = AtomicPtr::new(null_mut());
    static mut WM_TASKBAR_CREATED: u32 = 0;
    static mut TRAY_ICON_ADDED: bool = false;
    static mut SETTINGS_HWND: HWND = null_mut();
    static mut EDIT_SERVER_HWND: HWND = null_mut();
    static mut EDIT_TOKEN_HWND: HWND = null_mut();
    static mut EDIT_NAME_HWND: HWND = null_mut();
    static mut UI_FONT: HFONT = null_mut();
    static mut APP_ICON: windows_sys::Win32::UI::WindowsAndMessaging::HICON = null_mut();

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn copy_wide_buf<const N: usize>(buf: &mut [u16; N], text: &str) {
        buf.fill(0);
        for (i, ch) in text.encode_utf16().take(N.saturating_sub(1)).enumerate() {
            buf[i] = ch;
        }
    }

    fn copy_tip(buf: &mut [u16; 128], text: &str) {
        copy_wide_buf(buf, text);
    }

    pub fn show_balloon(title: &str, message: &str, is_warning: bool) {
        let hwnd = TRAY_HWND.load(Ordering::Acquire);
        if hwnd.is_null() {
            return;
        }
        unsafe {
            let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
            nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
            nid.hWnd = hwnd;
            nid.uID = TRAY_UID;
            nid.uFlags = NIF_INFO;
            copy_wide_buf(&mut nid.szInfoTitle, title);
            copy_wide_buf(&mut nid.szInfo, message);
            nid.dwInfoFlags = if is_warning { NIIF_WARNING } else { NIIF_INFO };
            Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn close_tray() {
        let hwnd = TRAY_HWND.load(Ordering::Acquire);
        if !hwnd.is_null() {
            unsafe {
                PostMessageW(hwnd, WM_CLOSE, 0, 0);
            }
        }
    }

    fn build_status_summary(control: &AgentControl) -> String {
        let cfg = control.live_config.lock().unwrap().clone();
        let st = control.status.lock().unwrap().clone();
        if control.is_paused() {
            format!("Kestrel Host Agent — Paused ({})", cfg.device_name)
        } else if st.status_text.starts_with("Checking for update")
            || st.status_text.starts_with("Up to date")
            || st.status_text.starts_with("Update ")
            || st.status_text.starts_with("Updating")
        {
            format!("Kestrel Host Agent — {}", st.status_text)
        } else if st.connected {
            format!(
                "Kestrel Host Agent v{} — Connected ({})",
                crate::agent_build_label(),
                cfg.device_name
            )
        } else {
            format!("Kestrel Host Agent — {}", st.status_text)
        }
    }

    unsafe fn get_edit_text(hwnd: HWND) -> String {
        let len = GetWindowTextLengthW(hwnd);
        if len <= 0 {
            return String::new();
        }
        let mut buf = vec![0u16; (len + 1) as usize];
        let copied = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
        String::from_utf16_lossy(&buf[..copied.max(0) as usize])
    }

    unsafe fn create_ui_font() -> HFONT {
        let face = wide("Segoe UI");
        CreateFontW(
            -14,
            0,
            0,
            0,
            FW_NORMAL as i32,
            0,
            0,
            0,
            DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32,
            CLIP_DEFAULT_PRECIS as u32,
            CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32,
            face.as_ptr(),
        )
    }

    unsafe fn set_font(hwnd: HWND) {
        if !UI_FONT.is_null() {
            SendMessageW(hwnd, WM_SETFONT, UI_FONT as WPARAM, 1);
        }
    }

    unsafe fn open_settings_window(hinstance: HINSTANCE) {
        if !SETTINGS_HWND.is_null() {
            ShowWindow(SETTINGS_HWND, SW_SHOW);
            SetForegroundWindow(SETTINGS_HWND);
            return;
        }
        let Some(ctx) = TRAY_CTX.get() else { return };
        let cfg = ctx.control.live_config.lock().unwrap().clone();

        let cls = wide("KestrelAgentSettingsWnd");
        let title = wide("Kestrel Host Agent — Settings");
        let width = 460;
        let height = 278;
        let x = (GetSystemMetrics(SM_CXSCREEN) - width) / 2;
        let y = (GetSystemMetrics(SM_CYSCREEN) - height) / 2;

        let hwnd = CreateWindowExW(
            0,
            cls.as_ptr(),
            title.as_ptr(),
            WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE,
            x,
            y,
            width,
            height,
            null_mut(),
            null_mut(),
            hinstance,
            null(),
        );
        if hwnd.is_null() {
            return;
        }
        SETTINGS_HWND = hwnd;

        let static_cls = wide("STATIC");
        let edit_cls = wide("EDIT");
        let btn_cls = wide("BUTTON");

        let make_label = |text: &str, ly: i32| {
            let t = wide(text);
            let h = CreateWindowExW(
                0,
                static_cls.as_ptr(),
                t.as_ptr(),
                WS_CHILD | WS_VISIBLE,
                20,
                ly,
                405,
                18,
                hwnd,
                null_mut(),
                hinstance,
                null(),
            );
            set_font(h);
        };

        let make_edit = |val: &str, ey: i32, id: isize| -> HWND {
            let t = wide(val);
            let h = CreateWindowExW(
                WS_EX_CLIENTEDGE,
                edit_cls.as_ptr(),
                t.as_ptr(),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | ES_AUTOHSCROLL as u32,
                20,
                ey,
                405,
                26,
                hwnd,
                id as _,
                hinstance,
                null(),
            );
            set_font(h);
            h
        };

        make_label("Server URL (e.g. https://remote.example.com):", 16);
        let disp_url = ws_url_to_display_http(&cfg.server_ws_url);
        EDIT_SERVER_HWND = make_edit(&disp_url, 36, ID_EDIT_SERVER);

        make_label("Enrollment Token (from Kestrel Console -> Apps & Installers):", 74);
        let cur_tok = cfg.enroll_token.unwrap_or_default();
        EDIT_TOKEN_HWND = make_edit(&cur_tok, 94, ID_EDIT_TOKEN);

        make_label("Friendly Computer Name:", 132);
        EDIT_NAME_HWND = make_edit(&cfg.device_name, 152, ID_EDIT_NAME);

        let save_txt = wide("Save && Reconnect");
        let save_btn = CreateWindowExW(
            0,
            btn_cls.as_ptr(),
            save_txt.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_DEFPUSHBUTTON as u32,
            195,
            196,
            135,
            30,
            hwnd,
            ID_BTN_SAVE as _,
            hinstance,
            null(),
        );
        set_font(save_btn);

        let cancel_txt = wide("Cancel");
        let cancel_btn = CreateWindowExW(
            0,
            btn_cls.as_ptr(),
            cancel_txt.as_ptr(),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_PUSHBUTTON as u32,
            340,
            196,
            85,
            30,
            hwnd,
            ID_BTN_CANCEL as _,
            hinstance,
            null(),
        );
        set_font(cancel_btn);

        ShowWindow(hwnd, SW_SHOW);
        SetForegroundWindow(hwnd);
    }

    unsafe extern "system" fn settings_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if WM_TASKBAR_CREATED != 0 && msg == WM_TASKBAR_CREATED {
            // Explorer just started (user signed in after boot) or restarted — re-add tray icon!
            ensure_tray_icon_added(hwnd);
            return 0;
        }
        match msg {
            WM_COMMAND => {
                let id = (wparam & 0xFFFF) as isize;
                if id == ID_BTN_CANCEL {
                    DestroyWindow(hwnd);
                    return 0;
                }
                if id == ID_BTN_SAVE {
                    let server_raw = get_edit_text(EDIT_SERVER_HWND).trim().to_string();
                    let token_raw = get_edit_text(EDIT_TOKEN_HWND).trim().to_string();
                    let name_raw = get_edit_text(EDIT_NAME_HWND).trim().to_string();

                    if server_raw.is_empty() {
                        let m = wide("Please enter your Kestrel Server URL.");
                        let t = wide("Kestrel Host Agent");
                        MessageBoxW(hwnd, m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONERROR);
                        return 0;
                    }
                    if let Some(ctx) = TRAY_CTX.get() {
                        let payload = serde_json::json!({
                            "server": server_raw,
                            "token": token_raw,
                            "name": name_raw,
                        });
                        if let Some(parent) = ctx.config_path.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        let serialized = serde_json::to_string_pretty(&payload).unwrap_or_default();
                        if let Err(e) = std::fs::write(&ctx.config_path, serialized) {
                            let m = wide(&format!(
                                "Failed to save settings to {}:\r\n{}",
                                ctx.config_path.display(),
                                e
                            ));
                            let t = wide("Kestrel Host Agent");
                            MessageBoxW(hwnd, m.as_ptr(), t.as_ptr(), MB_OK | MB_ICONERROR);
                            return 0;
                        }

                        let ws_url = normalize_ws_url(&server_raw);
                        let tok_opt = if token_raw.is_empty() {
                            None
                        } else {
                            Some(token_raw)
                        };
                        let final_name = if name_raw.is_empty() {
                            sysinfo::System::host_name().unwrap_or_else(|| "Kestrel-Host".into())
                        } else {
                            name_raw
                        };
                        ctx.control
                            .update_connection_settings(ws_url, tok_opt, final_name);
                    }
                    DestroyWindow(hwnd);
                    return 0;
                }
            }
            WM_CLOSE => {
                DestroyWindow(hwnd);
                return 0;
            }
            WM_DESTROY => {
                SETTINGS_HWND = null_mut();
                EDIT_SERVER_HWND = null_mut();
                EDIT_TOKEN_HWND = null_mut();
                EDIT_NAME_HWND = null_mut();
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    unsafe fn ensure_tray_icon_added(hwnd: HWND) {
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_UID;
        nid.uFlags = NIF_ICON | NIF_MESSAGE | NIF_TIP;
        nid.uCallbackMessage = WM_TRAY_ICON;
        nid.hIcon = APP_ICON;
        if let Some(ctx) = TRAY_CTX.get() {
            copy_tip(&mut nid.szTip, &build_status_summary(&ctx.control));
        }
        TRAY_ICON_ADDED = Shell_NotifyIconW(NIM_ADD, &nid) != 0;
    }

    unsafe fn update_tray_tooltip(hwnd: HWND) {
        if !TRAY_ICON_ADDED {
            ensure_tray_icon_added(hwnd);
            if !TRAY_ICON_ADDED {
                return;
            }
        }
        let Some(ctx) = TRAY_CTX.get() else { return };
        let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
        nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
        nid.hWnd = hwnd;
        nid.uID = TRAY_UID;
        nid.uFlags = NIF_TIP;
        copy_tip(&mut nid.szTip, &build_status_summary(&ctx.control));
        if Shell_NotifyIconW(NIM_MODIFY, &nid) == 0 {
            TRAY_ICON_ADDED = false;
        }
    }

    fn is_system_service_child() -> bool {
        std::env::args().any(|a| a == "--service-child")
    }

    unsafe fn show_context_menu(hwnd: HWND) {
        let Some(ctx) = TRAY_CTX.get() else { return };
        let is_system = is_system_service_child();
        let menu = CreatePopupMenu();
        if menu.is_null() {
            return;
        }
        let status_txt = wide(&build_status_summary(&ctx.control));
        AppendMenuW(
            menu,
            MF_STRING | MF_DISABLED | MF_GRAYED,
            ID_MENU_STATUS,
            status_txt.as_ptr(),
        );
        AppendMenuW(menu, MF_SEPARATOR, 0, null());

        // Security: when running as LocalSystem (`--service-child`), NEVER expose Settings (plaintext
        // enrollment token), Open Config Folder (ShellExecuteW as SYSTEM = LPE!), Pause, or Quit
        // to interactive non-admin desktop users.
        if !is_system {
            let settings_txt = wide("Settings (Server URL && Token)...");
            AppendMenuW(menu, MF_STRING, ID_MENU_SETTINGS, settings_txt.as_ptr());

            let pause_label = if ctx.control.is_paused() {
                "Resume Remote Access"
            } else {
                "Pause Remote Access"
            };
            let pause_txt = wide(pause_label);
            AppendMenuW(menu, MF_STRING, ID_MENU_PAUSE, pause_txt.as_ptr());
        }

        let reconn_txt = wide("Reconnect Now");
        AppendMenuW(menu, MF_STRING, ID_MENU_RECONNECT, reconn_txt.as_ptr());

        let update_txt = wide("Check for Update Now");
        AppendMenuW(menu, MF_STRING, ID_MENU_UPDATE, update_txt.as_ptr());

        if !is_system {
            let dir_txt = wide("Open Config Folder");
            AppendMenuW(menu, MF_STRING, ID_MENU_OPEN_DIR, dir_txt.as_ptr());

            AppendMenuW(menu, MF_SEPARATOR, 0, null());

            let quit_txt = wide("Quit Kestrel Host Agent");
            AppendMenuW(menu, MF_STRING, ID_MENU_QUIT, quit_txt.as_ptr());
        }

        let mut pt: POINT = std::mem::zeroed();
        GetCursorPos(&mut pt);
        SetForegroundWindow(hwnd);
        TrackPopupMenu(
            menu,
            TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            pt.x,
            pt.y,
            0,
            hwnd,
            null(),
        );
        DestroyMenu(menu);
    }

    unsafe extern "system" fn tray_wnd_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if WM_TASKBAR_CREATED != 0 && msg == WM_TASKBAR_CREATED {
            // Explorer just started (user signed in after boot) or restarted — re-add tray icon!
            ensure_tray_icon_added(hwnd);
            return 0;
        }
        match msg {
            WM_TRAY_ICON => {
                let ev = (lparam & 0xFFFF) as u32;
                if ev == WM_RBUTTONUP {
                    show_context_menu(hwnd);
                    return 0;
                } else if ev == WM_LBUTTONDBLCLK {
                    if !is_system_service_child() {
                        let hinst = GetModuleHandleW(null());
                        open_settings_window(hinst);
                    }
                    return 0;
                }
            }
            WM_TIMER => {
                if wparam == TIMER_TIP_UPDATE {
                    update_tray_tooltip(hwnd);
                    if let Some(ctx) = TRAY_CTX.get() {
                        if *ctx.control.disconnect_tx.borrow() {
                            DestroyWindow(hwnd);
                        }
                    }
                    return 0;
                }
            }
            WM_COMMAND => {
                let id = wparam & 0xFFFF;
                match id {
                    ID_MENU_SETTINGS => {
                        if !is_system_service_child() {
                            let hinst = GetModuleHandleW(null());
                            open_settings_window(hinst);
                        }
                        return 0;
                    }
                    ID_MENU_PAUSE => {
                        if !is_system_service_child() {
                            if let Some(ctx) = TRAY_CTX.get() {
                                let next = !ctx.control.is_paused();
                                ctx.control.set_paused(next);
                                update_tray_tooltip(hwnd);
                            }
                        }
                        return 0;
                    }
                    ID_MENU_RECONNECT => {
                        if let Some(ctx) = TRAY_CTX.get() {
                            ctx.control.set_paused(false);
                            update_tray_tooltip(hwnd);
                        }
                        return 0;
                    }
                    ID_MENU_UPDATE => {
                        if let Some(ctx) = TRAY_CTX.get() {
                            {
                                let mut st = ctx.control.status.lock().unwrap();
                                st.status_text = "Checking for updates...".into();
                            }
                            ctx.control.trigger_update_check();
                            update_tray_tooltip(hwnd);
                        }
                        return 0;
                    }
                    ID_MENU_OPEN_DIR => {
                        if !is_system_service_child() {
                            if let Some(ctx) = TRAY_CTX.get() {
                                if let Some(dir) = ctx.config_path.parent() {
                                    let op = wide("open");
                                    let p = wide(&dir.to_string_lossy());
                                    ShellExecuteW(
                                        null_mut(),
                                        op.as_ptr(),
                                        p.as_ptr(),
                                        null(),
                                        null(),
                                        SW_SHOW,
                                    );
                                }
                            }
                        }
                        return 0;
                    }
                    ID_MENU_QUIT => {
                        if !is_system_service_child() {
                            if let Some(ctx) = TRAY_CTX.get() {
                                ctx.control.trigger_panic_disconnect();
                            }
                            DestroyWindow(hwnd);
                        }
                        return 0;
                    }
                    _ => {}
                }
            }
            WM_CLOSE => {
                if let Some(ctx) = TRAY_CTX.get() {
                    ctx.control.trigger_panic_disconnect();
                }
                DestroyWindow(hwnd);
                return 0;
            }
            WM_DESTROY => {
                TRAY_HWND.store(null_mut(), Ordering::Release);
                let mut nid: NOTIFYICONDATAW = std::mem::zeroed();
                nid.cbSize = std::mem::size_of::<NOTIFYICONDATAW>() as u32;
                nid.hWnd = hwnd;
                nid.uID = TRAY_UID;
                Shell_NotifyIconW(NIM_DELETE, &nid);
                if !UI_FONT.is_null() {
                    DeleteObject(UI_FONT as _);
                    UI_FONT = null_mut();
                }
                PostQuitMessage(0);
                return 0;
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wparam, lparam)
    }

    pub fn run(control: AgentControl, config_path: PathBuf) {
        let _ = TRAY_CTX.set(TrayContext {
            control,
            config_path,
        });

        unsafe {
            let hinst = GetModuleHandleW(null());
            UI_FONT = create_ui_font();
            APP_ICON = LoadIconW(hinst, std::ptr::without_provenance::<u16>(1));

            let tray_cls_name = wide("KestrelAgentTrayWnd");
            let tray_wc = WNDCLASSW {
                style: 0,
                lpfnWndProc: Some(tray_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: APP_ICON,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: null_mut(),
                lpszMenuName: null(),
                lpszClassName: tray_cls_name.as_ptr(),
            };
            RegisterClassW(&tray_wc);

            let settings_cls_name = wide("KestrelAgentSettingsWnd");
            let settings_wc = WNDCLASSW {
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(settings_wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: hinst,
                hIcon: APP_ICON,
                hCursor: LoadCursorW(null_mut(), IDC_ARROW),
                hbrBackground: (COLOR_WINDOW + 1) as _,
                lpszMenuName: null(),
                lpszClassName: settings_cls_name.as_ptr(),
            };
            RegisterClassW(&settings_wc);

            let hwnd = CreateWindowExW(
                0,
                tray_cls_name.as_ptr(),
                wide("Kestrel Host Agent").as_ptr(),
                0,
                0,
                0,
                0,
                0,
                null_mut(),
                null_mut(),
                hinst,
                null(),
            );
            if hwnd.is_null() {
                return;
            }
            TRAY_HWND.store(hwnd, Ordering::Release);
            WM_TASKBAR_CREATED = RegisterWindowMessageW(wide("TaskbarCreated").as_ptr());
            ensure_tray_icon_added(hwnd);
            SetTimer(hwnd, TIMER_TIP_UPDATE, 600, None);

            let mut msg: MSG = std::mem::zeroed();
            while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }
}
