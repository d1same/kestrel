# Changelog

All notable releases of **Kestrel Remote Desktop** are documented here.

## [0.2.0] - 2026-12-14

### Fixed — Desktop Console & Cross-Platform UX
- **Deterministic cross-platform fullscreen minimize (`−`, `Ctrl+Alt+M`)**: Replaced racy timer-based fullscreen minimize in `kestrel-desktop` with a 4-phase state machine (`Idle → ExitingFullscreenToMinimize → WaitingForMinimized → MinimizedFromFullscreen`) using Win32 `WM_SYSCOMMAND`/`SC_MINIMIZE` + `ShowWindow(SW_MINIMIZE)` on Windows and AppKit/GTK settle polling on macOS & Linux. Restoring from Taskbar/Dock reliably snaps back to Fullscreen without bouncing early.
- **No leaked Console hotkeys or stuck modifiers**: `F11`, `Ctrl+Alt+M`, and `Ctrl+Shift+L` call `stopImmediatePropagation()`, are filtered from remote canvas forwarding, and release `Control`/`Alt` before minimizing.
- **Read-only install update notice**: `KestrelConsole.exe` installed in `C:\Program Files\Kestrel` now displays an update banner when in-place self-update hits `PermissionDenied`.
- **Terminal auto-reconnect & PTY slot cleanup**: Reset `shellOpenedRef` on E2EE auto-reconnect so xterm.js re-opens automatically, and prune exited shells from `ShellManager` so `MAX_SHELLS` never exhausts.
- **Android APK file transfer support**: Added `WebChromeClient.onShowFileChooser` for File Vault uploads and allowed `blob:` URLs for downloads.

### Fixed — Host Agent Reliability & Security
- **Eliminated Windows `SYSTEM` tray Local Privilege Escalation**: Disabled `Open Config Folder` (`ShellExecuteW` as `SYSTEM`), plaintext Settings/Token dialog, Pause, and Quit in `--service-child` mode.
- **Restricted Windows key/config ACLs**: Locked `C:\ProgramData\Kestrel\agent-identity.json` permissions to `SYSTEM` + `Administrators` only via SID-based `icacls`.
- **Windows lock-screen unlock no longer disconnects remote sessions**: Removed `WTS_SESSION_LOGON` / `WTS_SESSION_UNLOCK` from service child `FORCE_RESPAWN`.
- **Real `Ctrl+Alt+Del` on Windows Login/Lock Screen**: Dynamically invokes `sas.dll` `SendSAS(FALSE)` when running as `LocalSystem`, falling back to `Ctrl+Shift+Esc` only if unavailable.
- **Eliminated macOS & Linux zombie processes**: Reaped all `caffeinate` and `xset` helper child processes and guarded Linux display env discovery with `Once`.
- **Eliminated false-positive dark-screen `tscon` triggers**: Require 12 consecutive all-black GDI frames before triggering post-RDP recovery.
- **File Vault directory listing**: Sort entries before truncating (up to 1,000 items) instead of truncating 300 arbitrary unsorted entries.
- **Deferred self-updates**: Re-check every 30s when an update is deferred for an active session instead of waiting 6 hours.

### Fixed — Relay Server, Packaging & Ops Hardening
- **Server-side WS keepalive & dead-agent eviction**: Added 30s WebSocket pings with 90s idle timeout so crashed/powered-off hosts go offline promptly.
- **Offline Wake & Connect saved MACs**: Preserved stored `mac_addresses` on offline `DeviceSummary` records so 1-click Wake & Connect works without prompting.
- **Streaming binary downloads & atomic temp files**: Stream installer/binary downloads in 64KB chunks (zero 64MB RAM spikes) and use unique monotonic temp filenames in `atomic_write_bin`.
- **Security headers & rate limits**: Added `Content-Security-Policy` to SPA routes, rate-limited `/api/auth/setup` and `/api/public/support/{token}`, cleaned up leaked `SessionRequest` entries on send timeout, and capped SQLite `audit_logs` at 10,000 rows.
- **Docker, Unraid & Linux `.deb` hardening**: Added Docker `HEALTHCHECK`, exposed `KESTREL_TRUSTED_PROXIES` in Unraid XML and `docker-compose.yml`, and added runtime `Depends:`/`Recommends:` to Linux `.deb`.
- **Unified semantic versioning**: Added `scripts/bump-version.ps1` syncing all 13 versioned files cleanly to `v0.2.0` (`versionCode = 200`).

## [0.1.0] - 2026-12-12
- Initial E2EE zero-port remote desktop platform (Windows/macOS/Linux host agents, native Desktop Console, Android APK with Auto-Adaptive Fold Layout, Unraid/Pangolin relay server, Always-Private Curtain Mode, Wake & Connect, Quick Support, and Fleet Dashboard Reboot).
