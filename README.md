# Kestrel — Zero-Port, E2EE Private Remote Desktop

Ultra-lightweight, self-hosted remote desktop platform built in **Rust + React/TypeScript PWA + Native Windows & Android Apps**, designed to run on **Unraid**, Docker, or any home server behind **Pangolin**, **Tailscale / WireGuard VPN**, or local LAN with **0 open home router ports**.

## Highlights
- **0 Open Home Ports (Pangolin OR VPN):** Outbound-only WebSockets over `:443` via Pangolin/Traefik, OR 100% private over Tailscale / Headscale / WireGuard / ZeroTier VPN with no VPS needed.
- **Relay-Blind End-to-End Encryption:** Pinned `Ed25519` host identities + ephemeral `X25519` ECDH + `HKDF-SHA256` + directional `AES-256-GCM` with replay protection & channel AAD.
- **Built for Remote Photo & Video Editing:** Raw binary E2EE framing (~35% less overhead), hardware-accelerated **60 FPS H.264** (`NVENC` / `VideoToolbox` / `QSV` / `AMF` / `VAAPI`) decoded directly in browser GPU **WebCodecs**, **Auto 4:4:4 Lossless PNG Sharpen Pass** when motion stops, uncapped native 4K/5K/ultrawide `1:1` pixel inspection, **Pop-Out Second Monitor** windows, and synced **48kHz stereo audio**.
- **Public-Computer Hardened Auth:** Argon2id vault auth + RFC 6238 **TOTP 2FA** + **QR-Code Phone-Approved RAM-Only Ephemeral Login** (with camera QR scanner) + Active Session revocation.
- **Native Apps for Every Platform:**
  - **Windows Desktop Controller (`kestrel-desktop.exe`)** — ~4 MB Rust/WebView2 app with OS shortcut capture (no browser stealing `Ctrl+W`/`Ctrl+N`) + Microsoft Store MSIX packaging (`packaging/msix/`).
  - **Android App (`apps/android/`)** — ~1.5 MB native Kotlin shell (`kestrel-android.apk`) + installable full-screen Chrome PWA with Virtual Trackpad & Quick-Key Bar.
  - **Friends & Family Quick Support (`kestrel-quicksupport.exe`)** — zero-install single-file helper with 6-digit code, Quick One-Time vs opt-in Permanent Access, live consent toggles, encrypted chat, and instant red Panic Revoke.
- **Complete Toolkit:** BLAKE3-verified File Vault, headless interactive PTY Shell (`xterm.js`), Privacy Curtain, Clipboard Sync, Wake-on-LAN relay, WebM Session Recording, CSV Audit Logs, Dark/Light themes, and extensible Plugin channels (`0x80+`).

## Deployment Guides
- **Unraid + Pangolin (0 open router ports):** [deploy/pangolin-unraid-setup.md](deploy/pangolin-unraid-setup.md)
- **Tailscale / WireGuard / LAN (No Pangolin needed):** [deploy/vpn-setup.md](deploy/vpn-setup.md)
- **Microsoft Store MSIX Packaging:** [packaging/msix/build-msix.ps1](packaging/msix/build-msix.ps1)

## Quick Start (Local Dev)

```powershell
# Run full automated verification (Rust tests + strict TS/Vite build + live E2EE smoke test)
powershell -ExecutionPolicy Bypass -File scripts\verify.ps1
```
