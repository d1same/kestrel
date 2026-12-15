//! Native macOS TCC permission checks & system prompt triggers for `kestrel-agent`.
//!
//! Calls Apple's official CoreGraphics / ApplicationServices APIs so macOS:
//! 1. Pops the native **Screen Recording** dialog (`CGRequestScreenCaptureAccess`) and adds
//!    `Kestrel Host Agent` to System Settings -> Privacy & Security -> Screen & System Audio Recording.
//! 2. Pops the native **Accessibility** dialog (`AXIsProcessTrustedWithOptions(prompt=true)`) and adds
//!    `Kestrel Host Agent` to System Settings -> Privacy & Security -> Accessibility.
//! 3. Probes **Full Disk Access** (optional, needed only for browsing protected macOS folders remotely)
//!    and can open the exact System Settings pane (`Privacy_AllFiles`) during setup since Apple provides
//!    no programmatic prompt API for Full Disk Access.

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MacPermissions {
    pub screen_recording: bool,
    pub accessibility: bool,
    pub full_disk_access: bool,
}

#[cfg(target_os = "macos")]
mod imp {
    use super::MacPermissions;
    use std::ffi::c_void;
    use std::path::PathBuf;
    use std::ptr::{addr_of, null};

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
        fn CGPreflightPostEventAccess() -> bool;
        fn CGRequestPostEventAccess() -> bool;
    }

    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        static kAXTrustedCheckOptionPrompt: *const c_void;
        fn AXIsProcessTrusted() -> u8;
        fn AXIsProcessTrustedWithOptions(options: *const c_void) -> u8;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        static kCFBooleanTrue: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn CFRelease(cf: *const c_void);
    }

    fn has_screen_recording() -> bool {
        unsafe { CGPreflightScreenCaptureAccess() }
    }

    fn request_screen_recording() -> bool {
        unsafe { CGRequestScreenCaptureAccess() }
    }

    fn has_accessibility() -> bool {
        unsafe { AXIsProcessTrusted() != 0 || CGPreflightPostEventAccess() }
    }

    fn request_accessibility_prompt() -> bool {
        unsafe {
            let _ = CGRequestPostEventAccess();
            let keys = [kAXTrustedCheckOptionPrompt];
            let values = [kCFBooleanTrue];
            let dict = CFDictionaryCreate(
                null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                addr_of!(kCFTypeDictionaryKeyCallBacks).cast(),
                addr_of!(kCFTypeDictionaryValueCallBacks).cast(),
            );
            if dict.is_null() {
                return has_accessibility();
            }
            let trusted = AXIsProcessTrustedWithOptions(dict) != 0;
            CFRelease(dict);
            trusted || CGPreflightPostEventAccess()
        }
    }

    /// Non-destructive check for macOS Full Disk Access: `TCC.db` is readable only when FDA is granted.
    fn has_full_disk_access() -> bool {
        let Some(home) = std::env::var_os("HOME") else {
            return false;
        };
        let probes = [
            PathBuf::from(&home).join("Library/Application Support/com.apple.TCC/TCC.db"),
            PathBuf::from(&home).join("Library/Safari/Bookmarks.plist"),
            PathBuf::from("/Library/Application Support/com.apple.TCC/TCC.db"),
        ];
        for path in probes {
            match std::fs::File::open(&path) {
                Ok(_) => return true,
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => return false,
                Err(_) => continue,
            }
        }
        false
    }

    fn open_privacy_pane(pane: &str) {
        let url = format!(
            "x-apple.systempreferences:com.apple.preference.security?{}",
            pane
        );
        let _ = std::process::Command::new("open").arg(url).status();
    }

    pub fn has_post_event_access() -> bool {
        has_accessibility()
    }

    pub fn check_permissions() -> MacPermissions {
        MacPermissions {
            screen_recording: has_screen_recording(),
            accessibility: has_accessibility(),
            full_disk_access: has_full_disk_access(),
        }
    }

    pub fn request_missing_permissions(open_settings_panes: bool) -> MacPermissions {
        let mut screen = has_screen_recording();
        if !screen {
            screen = request_screen_recording();
        }
        let mut access = has_accessibility();
        if !access {
            access = request_accessibility_prompt();
        }
        let fda = has_full_disk_access();

        if open_settings_panes {
            if !screen {
                open_privacy_pane("Privacy_ScreenCapture");
            } else if !access {
                open_privacy_pane("Privacy_Accessibility");
            } else if !fda {
                open_privacy_pane("Privacy_AllFiles");
            }
        }

        MacPermissions {
            screen_recording: screen,
            accessibility: access,
            full_disk_access: fda,
        }
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use super::MacPermissions;

    pub fn has_post_event_access() -> bool {
        true
    }

    pub fn check_permissions() -> MacPermissions {
        MacPermissions {
            screen_recording: true,
            accessibility: true,
            full_disk_access: true,
        }
    }

    pub fn request_missing_permissions(_open_settings_panes: bool) -> MacPermissions {
        check_permissions()
    }
}

pub fn has_post_event_access() -> bool {
    imp::has_post_event_access()
}

pub fn check_permissions() -> MacPermissions {
    imp::check_permissions()
}

pub fn request_missing_permissions(open_settings_panes: bool) -> MacPermissions {
    imp::request_missing_permissions(open_settings_panes)
}
