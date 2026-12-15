# Changelog

All notable releases of **Kestrel Remote Desktop** are documented here.

## [0.4.0] - 2026-12-15

### Added — Complete Fleet RMM Suite, Multi-User RBAC & White-Label Branding
- **Alerting & Auto-Remediation Rules**: Configure threshold rules (`offline_mins`, `cpu_percent`, `ram_percent`, `disk_percent`, `reboot_required`, `pending_patches`) with sustain duration, cooldown, group scoping, webhook firing/auto-resolve, event acknowledgment, and automatic remediation (`restart_service`, `run_script`, `wol`).
- **Scheduled Maintenance, Power & WoL Jobs**: Zero-dependency 5-field UTC cron scheduler for recurring patch scans/installs (with optional auto-reboot), scripts, software scans, agent updates, Wake-on-LAN, reboot, and sleep policies across all hosts, a group, or a single machine.
- **Offline Job Queue ("Run When Back Online")**: Queue tasks for offline devices; `kestrel-server` atomically claims and drains queued jobs in FIFO order the moment the agent reconnects, capturing exit code and stdout/stderr.
- **Software Inventory, Fleet Search & Remote Package Control**: Cross-platform installed app indexing (Windows Registry/`winget`, macOS `/Applications` + Homebrew, Linux `dpkg`/`rpm`) with fleet-wide search and validated remote install/uninstall.
- **30-Day Telemetry History, Event Logs & Disk Health**: SQLite 30-day ring buffer for CPU, RAM, Disk %, and uptime % with 24h/7d/30d SVG sparklines; Backstage **Event Logs Viewer** (Windows Event Log / macOS Unified Log / `journalctl`) and **Disk SMART & Full-Disk Encryption** inspection (BitLocker / FileVault / LUKS).
- **Fleet Asset Export (CSV & JSON)**: Export fleet hardware/OS/patch/software/disk inventory with Excel/Sheets CSV formula-injection neutralization.
- **Multi-User RBAC (`Admin` / `Technician` / `Viewer`)**: Create team accounts scoped to specific device groups, enforce view-only session capability clamping for Viewers at the WebSocket relay, and protect Admin-only routes (users, branding, policies, binary uploads, enroll token rotation).
- **White-Label Branding**: Customize brand name, tagline, accent color, and raster PNG/JPG/WebP logo (strictly rejecting SVG/XSS) for Login, Dashboard, and `/help/<token>` Quick Support portals.
- **9-Step Pre-Ship E2E Verification Gate (`scripts/verify.ps1`)**: Expanded live server+agent integration verification covering RBAC enforcement, branding XSS checks, alert/cron creation, live software/logs/disk/metrics/export endpoints, and offline job queue reconnect auto-drain.

## [0.3.6] - 2026-12-15

### Fixed — macOS Post-Reboot LoginWindow Keyboard & Mouse Control
- **Unblocked Pre-Login Input (`LoginWindow`)**: Removed the hard-blocking `AXIsProcessTrusted()` / `CGPreflightPostEventAccess()` drop in `kestrel-agent` that discarded all mouse clicks and keystrokes at the macOS login screen (where the root `LoginWindow` LaunchAgent has no per-user AX trust), and eliminated per-event Full Disk Access file probes.
- **Native HID Keycodes & Pre-Login Mach-O Section**: Switched macOS input to `kCGEventSourceStateHIDSystemState` with zero local suppression, embedded Apple's `__CGPreLoginApp,__cgpreloginapp` Mach-O section in `kestrel-agent` (verified in macOS CI), stopped attaching `CGEventKeyboardSetUnicodeString` to standard US ANSI keys / keyups / `LoginWindow` / Secure Event Input password fields, synchronized synthetic modifier `FLAGS_CHANGED` transitions, and routed ASCII `TextInput` (e.g. mobile keyboards) through physical HID keycodes so typing a Mac login password works from both desktop and phone.
- **Immediate Canvas Focus & Root Safety**: Auto-focused the remote desktop canvas on desktop connect / post-reboot reconnect; skipped macOS `osascript` chat popups when running as root (`LoginWindow`); fixed root macOS clipboard staging directory path.

## [0.3.5] - 2026-12-15

### Fixed — Install Regressions From v0.3.4 Hardening
- **macOS Host Agent**: The logged-in user's agent can read its identity and config again. Installer pre-creates the identity as root (`--init-identity`), keeps files `root:wheel 0600`, and grants read access only to the installing user via a macOS ACL. Signing-keychain setup now passes its passphrase to root over stdin, so the persistent signing cert is created again and macOS permissions survive updates.
- **Windows File Paste (Service Mode)**: Clipboard staging under `C:\ProgramData\Kestrel\clipboard-staging` is readable by the interactive user again, so copied remote files paste in Explorer. Only SYSTEM and Administrators can write to it.
- **Desktop Console Launcher**: Entering a server URL works on every WebView engine. The launcher check accepts any local document but still rejects remote http(s) origins.
- **Clear Update Messages**: When an update can't install because the app is root-owned, the message is now specific to macOS or Linux.

## [0.3.4] - 2026-12-15

### Fixed — Voice-to-Text (`Whisper`) Paste Key Ordering (`Ctrl+V` → `v`)
- **FIFO Paste Serialization**: Serialized all subsequent keydown/keyup events (`KeyV` up, `Control`/`Meta`/`Shift` up, trailing `Enter`) behind `pasteDispatchChainRef` while a clipboard sync + paste is in flight, preventing rapid synthetic dictation tools from releasing `Ctrl` before `V DOWN` reaches the remote PC.
- **Persistent Windows Synthetic Modifiers & Clipboard Lock Retry**: Updated `win_plan_key_event` to hold synthetic Windows modifiers across `keydown..keyup` (preventing `GetAsyncKeyState(VK_CONTROL)` races in Chromium/Electron/Win32 apps) and added brief `ClipboardOccupied` retry on explicit paste reads in `kestrel-desktop`.

### Security — Comprehensive Cross-Stack Audit Hardening (37 Audit Leads Resolved)
- **Server Auth, Proxy SSO, SSRF & DoS (`kestrel-server`)**: Authenticated `/api/downloads/upload/{filename}` before buffering the 64 MiB upload body; disabled proxy SSO header auth on all privileged `/api/downloads/*` routes; added same-origin `Origin`/`Sec-Fetch-Site` CSRF & CSWSH protection on state-changing `/api/*` and `/ws/client`; isolated auth lockout rate-limit buckets from public IP buckets and parsed all `X-Forwarded-For` header instances; added pre-auth `/ws/agent` concurrency cap (`64`), 10 s wall-clock `AgentHello` deadline, and 64 KiB pre-auth frame cap; blocked IPv6/IPv4-mapped/trailing-dot/DNS-resolved cloud metadata SSRF in webhooks.
- **Host Privilege Isolation (`Windows`, `macOS`, `Linux`)**: Enforced `SYSTEM`+`Administrators` NTFS ACLs on `C:\ProgramData\Kestrel`, `agent-config.json`, and migrated `agent-identity.json` in Inno Setup, PowerShell, and runtime startup; removed untrusted `{src}\kestrel-bootstrap.json` precedence and `Kestrel-Quick-Help.cmd` CWD execution (added SHA-256 verification); qualified all Windows `System32` subprocesses and trusted `ffmpeg` resolution; locked macOS `.app`, `$SYS_DATA` (`0700`), `agent-config.json` (`0600`), and `signing.keychain-db` (`0600`, no `-A`) to `root:wheel` and removed `--token` from `0644` plist; hardened Linux `.deb` (`--root-owner-group`, `PrivateTmp=yes`, `postinst` ownership) and bash installers (`install -o root -g root -m 755`, `0700` `/etc/kestrel`, `umask 077` `agent.env`); blocked root `ensure_linux_display_env` and root Linux GUI chat dialogs from attaching to unprivileged user sockets; moved clipboard staging out of shared temp dirs with ownership & symlink/junction checks.
- **Protocol, Quick-Support & Capabilities**: Stopped transmitting plaintext 6-digit Quick-Support pairing codes in `AgentHello` (switched to blind `"blind"` sentinel + transcript-bound `v2:` BLAKE3 pairing proofs in `SessionRequest`); persisted Quick-Support pairing state across WebSocket reconnects; defaulted Quick-Support `audio: false` with an explicit UI consent checkbox; enforced live mid-session capability revocation across in-flight file downloads, audio loopback, and PTY shell output; gated `__kestrel_clipboard__/` uploads on `caps.clipboard && caps.file_transfer`; hid `Reconnect Now` from `--service-child` tray.
- **Desktop Console, Android, Web SPA & Supply Chain**: Switched `origin_parts` to WHATWG URL parsing; expanded 2-label and 3-label public suffix lists (`*.up.railway.app`, `*.trycloudflare.com`, etc.); enforced exact pinned-origin checks on all `kestrel-desktop` IPC and `launcher_active` origin gating on `connect:`; capped popout windows (`4`), desktop clipboard staging disk quota (`100 MiB`), and bounded IPC worker channels; added pre-decode PNG header/allocation limits in both desktop and agent; enforced controller-initiated download allowlist + mandatory BLAKE3 verification + bounded tile/H.264/audio decoders in Web SPA; gated `?popout=` auto-connect to trusted popout contexts; fixed Android `NativeBridge.installUpdate()` origin validation, `shouldInterceptRequest` subframe enforcement, and `resetServer()`/`connect()` race; added fail-closed semver checks, `entry.filename` binding, and Ed25519 signature verification to desktop/agent updaters; disabled unsigned `__ksl_` filename bootstrap by default; moved `packages: write` out of workflow scope into the push-only `docker-unraid` job in `.github/workflows/ci.yml`.

## [0.3.3] - 2026-12-15

### Fixed — Remote Keyboard Input (`?` / Shifted Symbols) & Modifier Sync
- **End-to-End Modifier Sync**: Propagated `ctrl`, `alt`, `shift`, and `meta` state from `E2eePayload::KeyEvent` to `InputController`, tracking Left/Right modifiers independently so overlapping Shifts or focus changes never drop Shift.
- **Cross-Platform Shifted Punctuation (`?`, `!`, `@`, `:`, `"`, etc.)**: Replaced Windows `enigo::Key::Unicode` (which dropped Shift on `VkKeyScanExW`) with native Win32 `SendInput(KEYEVENTF_UNICODE)` for non-shortcut printable symbols and side-specific `VK_LSHIFT`/`VK_RSHIFT` + hardware scan codes for shortcuts; synced `CGEvent` flags + `CGEventKeyboardSetUnicodeString` on macOS; routed non-shortcut mobile typing through direct `TextInput`.

### Changed — Uniform Fleet Cards, Labeled List View & Calm Polling
- **Zero Idle Thumbnail Capture**: Disabled background thumbnail screen captures in `kestrel-agent` and stripped legacy `preview_jpeg_b64` in `kestrel-server`, eliminating uneven card heights and idle CPU/bandwidth overhead.
- **Cards / List View & Calm Updates**: Added a clearly labeled **`Cards` / `List`** toggle, deduplicated device state updates at an 8s poll interval, trimmed commit hashes from List View version labels, and added Reboot parity.

### Added — 2-Way Native Host Support Chat
- **Cross-Platform Host Chat UI**: Added a native Win32 **Kestrel Support Chat** window (topmost, Enter-to-send, tray balloon & menu action), macOS `osascript` reply dialog, and Linux `zenity`/`kdialog`/`notify-send` support.
- **Console Chat UX**: Added unread message count badges on the HUD drawer button and Chat tab, incoming message toasts, auto-scroll, timestamps, connection send guard, and Obsidian Graphite + Vermilion styling.

### Fixed — Playback-Only Audio & Meeting Recorder (Granola) Isolation
- **No Unwanted Local Mic Activation**: Moved browser Speech-to-Text (`SpeechRecognition`) out of the top HUD bar into **Controls → `Voice Dictation (Type)`** so the top audio bar stays strictly playback-only and never triggers local meeting recorders like Granola.
- **macOS Loopback-Only Audio Capture**: Updated `kestrel-agent` audio capture on macOS to discover real virtual loopback devices (`BlackHole`, `Soundflower`, `Loopback`, `VB-Cable`, `Background Music`) instead of opening the remote Mac's physical microphone (`:0`).

## [0.3.2] - 2026-12-14

### Changed — Complete Console UI Overhaul (Obsidian Graphite & Kestrel Vermilion)
- **Cohesive Brand & Offline Precision Typography**: Replaced the generic monochrome dark template with warm Obsidian Graphite surfaces (`#0d0f13` / `#11141a` / `#151921`), hairline dividers, a restrained Kestrel Vermilion (`#e85d2a`) accent matching the Kestrel icon, and bundled self-hosted **IBM Plex Sans + JetBrains Mono** fonts (100% offline/LAN-ready, both Dark and Light modes).
- **Zero-Void Fleet Devices Grid & New List View**: Removed empty dark placeholder boxes when no thumbnail exists; added live **CPU & RAM load bars**, crisp single-line status/version metadata, a single primary `Connect` button with ghost `Info`/`Shell`/`Files` tools, a persisted **Grid / List table toggle**, and a grouped viewport-sticky sidebar.
- **Streamlined RMM, Installers, Permissions & Settings**: Replaced oversized KPI cards with a unified 4-cell horizontal metric bar and flush underline tabs in **Patches & RMM**; rebuilt **Installers** with clean 3-column hairline OS strips; converted **Permissions** & **Settings** into clean hairline lists with tactile sliding toggle switches; unified **AuthGate**, **Quick Support Portal**, **Modals**, **Reconnect Overlay**, and the native **Desktop Launcher**.

### Added — Self-Connection Loop Safeguard ("This PC")
- **Automatic Local-Host Detection (`kestrel-agent` + `kestrel-desktop`)**: Host Agent writes a non-secret `device-id.txt` hint alongside its private identity; `kestrel-desktop` injects `window.__KESTREL_LOCAL_HOST__` (local `deviceIds` + OS hostnames) into all WebViews automatically.
- **Mirror-Loop & Self-Lockout Prevention**: Marks the local machine with a **`This PC`** badge and disables remote desktop screen connections to itself across Grid, List, Search `Enter`, `?popout=`, session resume, background `"Open Remote Desktop"`, and the live in-session device switcher — while keeping **Info, Shell, Files, and Patches & RMM** available. Includes a 1-click **"Mark as this computer"** browser fallback toggle in device settings.

## [0.3.1] - 2026-12-14

### Added — Seamless Bidirectional Text, Image & File Clipboard (Desktop Console & Web)
- **Native OS Text, Image & File Clipboard Bridge in Desktop Console (`kestrel-desktop`)**: Added native `arboard` + PNG + OS file clipboard (`CF_HDROP` on Windows, `NSPasteboard` `NSURL` on macOS, `xclip`/`wl-copy` `text/uri-list` on Linux) IPC across all platforms — zero WebView clipboard permission prompts, works on both HTTPS and plain HTTP LAN/VPN URLs, and supports pop-out monitor windows.
- **Bidirectional OS File Copy & Paste (`Ctrl+C` ↔ `Ctrl+V` in Explorer / Finder / Linux Files)**: Added `ClipboardFilesOffer` & `ClipboardFilesStage` over chunked E2EE `ChannelId::Files` (up to 20 files / 100 MB per clipboard batch, streaming 160 KB chunks with constant RAM, strict OS-clipboard path allowlist in `kestrel-desktop`, and auto-pruned temp staging directories). Copy files on either PC and press `Ctrl+V` directly inside any folder or app on the other PC!
- **Full Image Copy & Paste (`E2eePayload::ClipboardImage`)**: Copy screenshots, Snipping Tool captures, browser images, or editor bitmaps in **both directions** (Local ↔ Remote) over AES-256-GCM E2EE with automatic PNG sizing (auto-downscales oversized 4K/5K Retina bitmaps smoothly under the relay cap) and BLAKE3 OS-roundtrip echo-loop prevention.
- **Race-Free `Ctrl+V` / `Cmd+V` Ordering**: Synchronizes newly copied local text, images, or files to the remote host *before* dispatching the `V` keystroke (sequencing `keydown`/`keyup` cleanly) so pasting works on the very first press, plus browser `ClipboardItem` & `paste`-event support for standard web browsers.

### Improved — Patches & RMM UX + Persistent Background Tasks
- **Zero-Interruption Tab & Window Switching**: Kept `RmmPanel` persistently mounted with live background-task status pills in the sidebar and header — switching tabs, navigating to Settings/Devices, or opening a remote desktop session never cancels or resets running patch scans, installs, or scripts.
- **Redesigned RMM Command Center**: Added 4 clickable Fleet Health KPI cards (`Computers Online`, `Pending Updates`, `Up to Date`, `Reboot Pending`), clickable expandable rows with auto-expand on scan, package search + `Select All` / `Security Only`, confirmation before `Install All`, per-computer `RMM` wrench button & pending-update badge on Fleet cards, Services quick-computer pills + `All / Running / Stopped` filters + `Protected` badge on KestrelAgent, and a one-off **Quick Run** command runner with smart `Matching OS Online` targeting and 1-click Copy Output.

## [0.3.0] - 2026-12-14

### Added — Production RMM, Patch Management & Fleet Operations
- **Cross-Platform Patch Management (`Patches & RMM` tab)**: Out-of-band Fleet patch scanning and silent installation for **Windows** (`winget` + cached Windows Update + pending-reboot registry check), **macOS** (`softwareupdate` + Homebrew), and **Linux** (`apt` / `dnf` + `/var/run/reboot-required`). Cached per-device patch summaries persist in SQLite (`device_patch_cache`), with 1-click **Scan All Online**, per-package selection, **Install All**, and live install output console.
- **1-Click Fleet Agent Updates**: Added `POST /api/devices/{id}/update` and `POST /api/devices/update-all` + an automatic outdated-agent banner on the Fleet Dashboard with **Update All Outdated (N)** and per-card quick-update button.
- **Remote OS Services Manager**: Live searchable listing and 1-click **Start / Stop / Restart** for Windows (`Get-Service`), macOS (`launchctl`), and Linux (`systemctl`) services with strict service-name validation and self-lockout protection (refuses stopping `KestrelAgent` / `kestrel-agent`).
- **Saved Script Library & Fleet Runner**: SQLite-backed script vault pre-seeded with 4 OS-targeted maintenance scripts (Windows Disk & Network, Windows Temp & DNS Cleanup, Linux/macOS Disk & Uptime, Linux/macOS Network Check). Supports PowerShell (`-EncodedCommand` UTF-16LE), CMD, Bash, and POSIX sh with bounded timeouts (`5–300s`), 128 KB output caps, and concurrent execution against single devices, Device Groups, or All Online hosts.
- **Device Groups & Multi-Select Bulk Actions**: Assign devices to named Groups (`Home PCs`, `Work`, `Servers`, etc.), filter Fleet cards by Group chip, and enter **Select** mode to run bulk **Scan Patches**, **Update Agents**, or **Reboot Selected** across up to 64 machines concurrently.
- **Webhook Alerts (Discord / Slack / ntfy / Generic JSON)**: Configurable alert delivery in **Settings → Webhook Alerts** with event toggles (`Device Offline`, `Device Online`, `Session Started`, `Failed Login / 2FA`, `Patching Completed`), SSRF cloud-metadata blocking (link-local metadata IPs), and 1-click **Send Test Alert**.
- **Enforced Fleet Policies**: Wired `idle_lock_minutes` (live inactivity auto-lock in Dashboard), `require_6digit_for_quick_support` (enforced on relay `SessionRequest`), and `system_inspector_enabled` (gates Hardware Inspector UI) with interactive controls under **Permissions**.
- **Unified Semantic Version Bump**: Synced all 13 versioned workspace/installer/workflow files to `v0.3.0` (`versionCode = 300`).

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
