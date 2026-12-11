# Kestrel Feature Map

| Area | Implemented Flow / Route | Implementation Files |
|---|---|---|
| E2EE Handshake & Cipher | X25519 + Ed25519 transcript signature + HKDF-SHA256 + AES-256-GCM directional replay-safe cipher | `crates/kestrel-crypto/src/lib.rs`, `apps/web/src/lib/crypto.ts` |
| Blind Relay & Signaling | `/ws/agent`, `/ws/client` opaque `RelayCiphertext` forwarding | `crates/kestrel-server/src/relay.rs`, `apps/web/src/lib/session.ts` |
| Auth & Public-PC QR Login | `/api/auth/setup`, `/api/auth/login`, `/api/auth/qr/*`, optional Pangolin Badger header | `crates/kestrel-server/src/auth.rs`, `apps/web/src/components/AuthGate.tsx` |
| Fleet Dashboard & WoL | `/api/devices`, `/api/devices/{id}/wol`, live CPU/RAM/thumbnails, Cmd+K search | `crates/kestrel-server/src/main.rs`, `apps/web/src/components/Dashboard.tsx` |
| Remote Screen & Input | Multi-monitor xcap + Win32 GDI fallback, Raw Binary E2EE frames, HW H.264 (`NVENC`/`VideoToolbox`/`QSV`/`AMF`/`VAAPI`) + Browser WebCodecs `VideoDecoder`, Auto 4:4:4 Lossless PNG sharpen pass, Fit vs 1:1 native 4K zoom, Pop-Out Monitor (`/?popout=`), Stereo 48kHz Audio (`0x06`), Enigo mouse/keyboard, Android Virtual Trackpad | `crates/kestrel-agent/src/capture.rs`, `crates/kestrel-agent/src/video_hw.rs`, `crates/kestrel-agent/src/audio.rs`, `apps/web/src/lib/media.ts`, `apps/web/src/components/RemoteSessionView.tsx` |
| Encrypted File Vault | Directory browser, chunked upload/download with BLAKE3 integrity check | `crates/kestrel-agent/src/files.rs`, `apps/web/src/components/RemoteSessionView.tsx` |
| Headless PTY Shell | Interactive PowerShell/Bash/Zsh via `portable-pty` + `xterm.js` | `crates/kestrel-agent/src/shell.rs`, `apps/web/src/components/RemoteSessionView.tsx` |
| Friends & Family Quick Support | `/help/:token`, `/api/support-links`, native Rust GUI with 6-digit code, Quick vs Permanent tabs, live consent toggles, Panic Kill Switch | `crates/kestrel-quicksupport/src/main.rs`, `apps/web/src/components/PublicHelpPortal.tsx`, `apps/web/src/components/SupportLinkModal.tsx` |
| Extensible Plugin Channel | Channel `0x80` (`system-inspector` live process viewer built-in) | `crates/kestrel-proto/src/lib.rs`, `crates/kestrel-agent/src/lib.rs` |
| Unraid + Pangolin Deployment | Multi-stage Dockerfile, compose, Unraid XML template, Pangolin Newt guide | `deploy/Dockerfile`, `deploy/docker-compose.yml`, `deploy/unraid-kestrel-server.xml`, `deploy/pangolin-unraid-setup.md` |
