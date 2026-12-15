<p align="center">
  <img src="apps/web/public/icon-192.png" alt="Kestrel Logo" width="128" height="128" />
</p>

<h1 align="center">Kestrel</h1>

<p align="center">
  <strong>Lightweight, self-hosted, zero-open-port remote desktop &amp; RMM built in Rust.</strong>
</p>

<p align="center">
  <a href="https://github.com/d1same/kestrel/actions/workflows/ci.yml"><img src="https://github.com/d1same/kestrel/actions/workflows/ci.yml/badge.svg" alt="CI" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue.svg" alt="MIT License" /></a>
  <img src="https://img.shields.io/badge/built%20with-Rust-orange.svg" alt="Built with Rust" />
  <img src="https://img.shields.io/badge/platforms-Windows%20%7C%20macOS%20%7C%20Linux%20%7C%20Android-informational.svg" alt="Platforms" />
</p>

<p align="center">
  Control your Windows, macOS, and Linux computers from anywhere — with <strong>no router port forwarding</strong>, <strong>relay-blind end-to-end encryption</strong>, and a <strong>~10 MB RAM</strong> multi-arch server (`amd64` + `arm64`) for Docker, Unraid, ZimaOS / CasaOS, and Umbrel.
</p>

---

## Why Kestrel?

- **Zero Open Router Ports:** Works behind **Pangolin / Traefik**, **Tailscale / WireGuard / ZeroTier VPN**, or on your local LAN over standard outbound HTTPS/WSS.
- **Relay-Blind End-to-End Encryption:** Every session uses pinned `Ed25519` host identities, ephemeral `X25519` key exchange, `HKDF-SHA256`, and directional `AES-256-GCM`. Even the relay server cannot see your screen, keystrokes, files, or clipboard.
- **Fast & Crisp Streaming:** Hardware-accelerated **60 FPS H.264** (`NVENC` / `VideoToolbox` / `QSV` / `AMF` / `VAAPI`) via WebCodecs, 64×64 dirty-tile delta encoding, **Auto 4:4:4 Lossless PNG sharpen** on idle, native 4K/ultrawide scaling, multi-monitor pop-out / spread, and playback-only 48 kHz stereo audio.
- **True Bidirectional Clipboard (Text, Images & Files):** Copy and paste **text**, **screenshots/images**, and **files** (`Ctrl+C` ↔ `Ctrl+V` up to 100 MB) seamlessly between your local PC and remote machines using the native Desktop Console.
- **Pre-Login 24/7 Boot Agents:** Runs as a native boot service on **Windows** (LocalSystem SCM + Login Screen / UAC / RDP takeover), **macOS** (pre-login `LoginWindow` + `Aqua` LaunchAgent with persistent local signing), and **Linux** (`systemd` + X11/Wayland).
- **Privacy & Security Built In:** Argon2id vault auth, RFC 6238 **TOTP 2FA**, 90-day remembered sessions + trusted-device 2FA, **Always-Private Curtain Mode** (blanks physical remote monitors + blocks local input + locks on exit), and **Wake-on-LAN & Auto-Connect**.
- **Built-In Fleet RMM & Automation:** Cross-platform patch management (`winget` / Windows Update / `softwareupdate` / Homebrew / `apt` / `dnf`), live OS services, saved script library, **Alerting & Auto-Remediation Rules**, **Cron Maintenance / Power / WoL Schedules**, **Offline Job Queue ("Run When Online")**, **Software Inventory & Fleet Search**, **30-Day Telemetry & Uptime History**, **Event Logs & Disk SMART / BitLocker / FileVault / LUKS Health**, **CSV/JSON Asset Export**, **Multi-User RBAC** (`Admin` / `Technician` / `Viewer`), and **White-Label Portal Branding**.
- **Friends & Family Quick Support + 2-Way Chat:** Generate time-limited private `/help/<token>` invite links with a zero-install helper, 6-digit pairing code, live permission toggles, 2-way encrypted host chat, and a one-click red Panic Disconnect button.
- **Desktop & Mobile Apps:** Lightweight native Desktop Console (Windows, macOS, Linux) and Android APK with foldable-phone continuity, resizable trackpad deck, and Cards/List fleet views.

---

## Quick Start (One-Click & Lazy Install Options)

Pick whichever fits your home server or NAS (`ghcr.io/d1same/kestrel:latest` supports both **`linux/amd64`** and **`linux/arm64`** / Raspberry Pi):

### Option A: One-Line Install (Any Linux, VPS, Raspberry Pi, or Docker Host)

```bash
curl -fsSL https://raw.githubusercontent.com/d1same/kestrel/main/deploy/install.sh | bash
```

Or run a single `docker run` command directly:

```bash
docker run -d \
  --name kestrel-server \
  --restart unless-stopped \
  -p 8443:8443 \
  -e KESTREL_PUBLIC_URL=https://remote.example.com \
  -v ./kestrel-data:/data \
  -v ./kestrel-bins:/bins \
  ghcr.io/d1same/kestrel:latest
```

### Option B: ZimaOS & CasaOS (1-Click Custom App Import)

1. Open **App Store → `+ Custom Install` → `Import`**.
2. Paste [`deploy/zimaos-compose.yml`](deploy/zimaos-compose.yml) (pre-configured with Kestrel icon, port `8443`, and `/DATA/AppData/kestrel` volumes) and click **Install**.

### Option C: Unraid

- Import [`deploy/unraid-kestrel-server.xml`](deploy/unraid-kestrel-server.xml), or follow the step-by-step **[Unraid + Pangolin Guide](deploy/pangolin-unraid-setup.md)** or **[Tailscale / WireGuard VPN Guide](deploy/vpn-setup.md)**.

### Option D: Umbrel (x86_64 & Raspberry Pi ARM64)

- Ready-to-use Umbrel app template included in [`deploy/umbrel/`](deploy/umbrel/d1same-kestrel/umbrel-app.yml) (with `app_proxy` sidecar and multi-arch `amd64`/`arm64` support).

### Option E: Docker Compose

```bash
cp .env.example .env
# Edit KESTREL_PUBLIC_URL in .env, then start:
docker compose -f deploy/docker-compose.yml up -d
```

### 2. Create Your Admin Vault

1. Open `http://<your-server-ip>:8443` (or your HTTPS domain).
2. Create your admin username and password.
3. *(Recommended)* Enable **Two-Factor Authentication (TOTP)** under **Settings**.

### 3. Install on Your Computers

Open the **Installers** tab inside your Kestrel dashboard — every installer is pre-configured for your server automatically:

| Edition | Best For | Platforms |
|---|---|---|
| **1. Kestrel Full** | Your own daily PCs (Viewer Console + 24/7 Host Agent) | Windows `.exe`, macOS `.sh`, Linux `.sh` |
| **2. Host Agent Only** | Computers & servers you want to connect **to** 24/7 | Windows `.exe`, macOS `.sh`, Linux `.sh` / `.deb` |
| **3. Quick Support** | Friends & family one-time help (no install needed) | Private `/help/<token>` invite link |

Android users can install **`kestrel-android.apk`** from **Installers → Advanced** or add the web dashboard to their home screen as a PWA.

---

## Configuration (Environment Variables)

| Variable | Default | Description |
|---|---|---|
| `KESTREL_BIND` | `0.0.0.0:8443` | Address and port the server listens on |
| `KESTREL_PUBLIC_URL` | *(auto from Host)* | Public URL used in installers & invite links (e.g. `https://remote.example.com`) |
| `KESTREL_DATA_DIR` | `/data` | Persistent directory for SQLite database & audit logs |
| `KESTREL_BIN_DIR` | `/bins` | Directory storing platform installers & auto-update binaries |
| `KESTREL_ENROLL_TOKEN` | *(auto-generated)* | Optional fixed agent enrollment token (can also be rotated in **Settings**) |
| `KESTREL_TRUSTED_PROXIES` | *(empty)* | Comma-separated reverse-proxy IPs (e.g. Pangolin/Traefik bridge IP) so audit logs & rate limits record real client IPs |
| `KESTREL_TRUST_PROXY_USER_HEADER` | *(empty)* | Optional trusted SSO username header (only honored from `KESTREL_TRUSTED_PROXIES`) |

---

## Documentation

- **[Unraid + Pangolin Setup (0 Open Ports)](deploy/pangolin-unraid-setup.md)**
- **[Tailscale / WireGuard / LAN Setup](deploy/vpn-setup.md)**
- **[Feature Map](FEATURES.md)**
- **[Changelog](CHANGELOG.md)**
- **[Security Architecture & Policy](SECURITY.md)**

---

## Building & Verifying from Source

Requires **Rust (stable)** and **Node.js 20+**:

```bash
# Build web UI
cd apps/web && npm ci && npm run build && cd ../..

# Run all Rust tests & Clippy checks
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

On Windows, run the full 9-step pre-ship verification suite:

```powershell
powershell -ExecutionPolicy Bypass -File scripts\verify.ps1
```

---

## License

Licensed under the [MIT License](LICENSE).
