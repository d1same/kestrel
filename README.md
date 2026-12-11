# Kestrel — Zero-Port, E2EE Private Remote Desktop

Ultra-lightweight, self-hosted remote desktop platform built in **Rust + React/TypeScript PWA** designed to run on your **Unraid** server (or VPS) behind **Pangolin** with **0 open home router ports**.

## Highlights
- **0 Open Home Ports:** 100% outbound WebSocket over TLS `:443` via Pangolin/Traefik.
- **Relay-Blind End-to-End Encryption:** `Ed25519` pinned device identities + ephemeral `X25519` ECDH + `HKDF-SHA256` + `AES-256-GCM` with directional nonces, replay protection, and channel AAD. Even a compromised relay server sees only ciphertext.
- **Public-Computer Safe:** QR-Code phone-approved **RAM-only ephemeral browser login** (never type your password on a shared/public PC; zero `localStorage` footprint).
- **Friends & Family Quick Support:** 1-click private invite link (`/help/:token`) serving a tiny native Rust Quick-Support helper with **Quick One-Time Access** (6-digit code, zero install, live consent toggles, red Panic Disconnect) or opt-in **Permanent Access**.
- **Full Power-User Toolkit:** Live screen streaming (zero-bandwidth static-frame dedup + multi-monitor), mouse/keyboard control, BLAKE3-verified drag-and-drop encrypted File Browser, headless interactive PTY Shell (`xterm.js`), Privacy Curtain, Clipboard Sync, Support Chat, Wake-on-LAN relay, Session Recording (WebM), Android PWA Virtual Trackpad, and extensible Plugin channels (`0x80+`).

## Quick Start (Local Dev)

```powershell
# 1. Build web UI
cd apps/web
npm install
npm run build
cd ../..

# 2. Start relay server (binds 0.0.0.0:8443 by default)
cargo run --release -p kestrel-server

# 3. Connect a host agent (copy your enrollment token from server startup log or Settings)
cargo run --release -p kestrel-agent -- --server ws://127.0.0.1:8443/ws/agent --token <ENROLL_TOKEN>

# 4. Launch Friends & Family Quick-Support GUI
cargo run --release -p kestrel-quicksupport -- --server ws://127.0.0.1:8443/ws/agent --token <SUPPORT_TOKEN>
```

See [deploy/pangolin-unraid-setup.md](deploy/pangolin-unraid-setup.md) for 2-minute **Unraid + Pangolin** zero-port deployment.
