# Deploying Kestrel on Unraid + Pangolin (0 Open Home Ports)

Running `kestrel-server` on **Unraid** behind **Pangolin (Newt)** gives you:
- **0 open ports** on your home router
- **~20 MB RAM** server footprint on Unraid
- **100% self-hosted** audit logs, patch cache, and installers on your Unraid array
- **Double-layer security:** Pangolin TLS/SSO at the edge + Kestrel relay-blind E2EE (`X25519` + `Ed25519` + `AES-256-GCM`) end-to-end

---

## Step 1 — Start `kestrel-server` on Unraid

### Option A: Unraid Docker Tab (Recommended)
1. Import [`deploy/unraid-kestrel-server.xml`](unraid-kestrel-server.xml) or add a new container:
   - **Repository:** `ghcr.io/d1same/kestrel:latest`
   - **Port:** `8443` → `8443` (TCP)
   - **Volume `/data`:** `/mnt/user/appdata/kestrel/data`
   - **Volume `/bins`:** `/mnt/user/appdata/kestrel/bins`
   - **Variable `KESTREL_PUBLIC_URL`:** `https://remote.example.com` *(your Pangolin HTTPS URL)*
   - **Variable `KESTREL_TRUSTED_PROXIES`:** `<your-pangolin-newt-or-traefik-ip>` *(so audit logs & rate limits record real client IPs)*
2. *(Optional)* Use `Host` network mode if you want Unraid itself to broadcast Wake-on-LAN magic packets (otherwise any always-on LAN agent relays WoL automatically).

### Option B: Docker Compose Manager Plugin
1. Copy `deploy/docker-compose.yml` and `.env.example` (as `.env`) to your Unraid stack directory.
2. Set `KESTREL_PUBLIC_URL=https://remote.example.com` in `.env`.
3. Run `docker compose up -d`.

---

## Step 2 — Expose via Pangolin Newt (Zero Router Ports)

In your **Pangolin Dashboard**:
1. Create a new **HTTP Resource**:
   - **Subdomain:** `remote.example.com`
   - **Site:** Select your Unraid Newt site
   - **Target:** `http://<YOUR_UNRAID_LAN_IP>:8443` *(or `http://kestrel-server:8443` on a shared Docker network)*
2. **WebSockets:** Supported automatically — Kestrel multiplexes video, input, clipboard, files, shell, and RMM over standard HTTPS/WSS (`:443`).
3. **If using Pangolin SSO / Badger**, add **Path Bypass Rules** for:
   - `/ws/agent` *(agents authenticate cryptographically via Ed25519 + Enrollment/Support token)*
   - `/help/*`, `/api/public/*`, and `/api/downloads/*` *(so Quick-Support guests and auto-updaters can fetch binaries without a Pangolin account)*
   - Everything else (`/`, `/api/*`, `/ws/client`) stays protected behind both Pangolin SSO and Kestrel's Argon2id + TOTP 2FA vault auth.

---

## Step 3 — Install on Your Computers & Phone

1. Open `https://remote.example.com` and create your admin vault account.
2. Enable **TOTP 2FA** under **Settings**.
3. Open the **Installers** tab and download the pre-configured installer for each device:
   - **Kestrel Full** for your own daily PCs / Macs / Linux desktops (Console + 24/7 Host Agent)
   - **Host Agent Only** for unattended machines and servers
   - **Android APK** (under **Advanced**) or install the web dashboard as a Chrome PWA
4. To help friends or family, click **+ Support Link** in the top bar and share the private one-time URL.
