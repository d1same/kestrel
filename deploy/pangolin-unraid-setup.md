# Deploying Kestrel on Unraid + Pangolin (0 Open Home Ports)

Running `kestrel-server` directly on your **Unraid** server behind **Pangolin (Newt)** gives you:
- **0 open ports** on your home router
- **~15–20 MB RAM** footprint on Unraid
- **Zero cloud costs** and 100% private audit logs on your Unraid array
- **Double-layer security:** Pangolin TLS/SSO at the edge + Kestrel Relay-Blind E2EE (`X25519` + `Ed25519` + `AES-256-GCM`) end-to-end

---

## Step 1 — Run `kestrel-server` on Unraid

Option A (**Docker Compose Manager** plugin on Unraid):
1. Copy `deploy/docker-compose.yml` to your Unraid stack directory.
2. Set `KESTREL_PUBLIC_URL=https://remote.yourdomain.com`.
3. Run `docker compose up -d`.

Option B (**Unraid Docker Tab**):
- Import `deploy/unraid-kestrel-server.xml` (or create a container pointing to `ghcr.io/d1same/kestrel:latest`), mapping port `8443 -> 8443` and `/data -> /mnt/user/appdata/kestrel/data`.
- *Tip:* If you want Unraid itself to broadcast Wake-on-LAN magic packets to sleeping home PCs, switch the container to `Host` network mode (or let any always-on LAN agent relay WoL).

---

## Step 2 — Expose via Pangolin Newt (Zero Router Ports!)

In your **Pangolin Dashboard**:
1. Create a new **HTTP Resource**:
   - **Subdomain:** `remote.yourdomain.com`
   - **Site (Newt on Unraid):** Select your Unraid Newt site
   - **Target:** `http://<YOUR_UNRAID_LAN_IP>:8443` (or `http://kestrel-server:8443` if Newt & Kestrel share a Docker network)
2. **WebSocket Support:** Enabled automatically by Pangolin/Traefik — Kestrel multiplexes ALL desktop video, input, files, shell, and signaling over standard HTTPS/WSS (`:443`).
3. **Important for Agents & Friends' Quick-Support Links:**
   - If you turn on **Pangolin Badger SSO** for the dashboard (`/`), add **Path Bypass Rules** in Pangolin for:
     - `/ws/agent` (host agents authenticate cryptographically via Ed25519 + Enrollment/Invite token)
     - `/help/*` and `/api/public/*` and `/api/downloads/*` (so friends & family can open your temporary Quick-Support link without needing a Pangolin account!)
   - Everything else (`/`, `/api/*`, `/ws/client`) stays protected behind BOTH Pangolin Badger SSO AND Kestrel's own Argon2id/QR-Code vault auth!

---

## Step 3 — Connect Your Devices

1. Open `https://remote.yourdomain.com` and create your admin vault password.
2. Go to **Settings → Enroll Permanent Device** and copy the one-line `kestrel-agent` command for your Windows, macOS, and Linux computers.
3. On your **Android phone**, open `https://remote.yourdomain.com` in Chrome → tap **Add to Home Screen** to install the full-screen Kestrel PWA (with Virtual Trackpad & Public-PC QR Approver).
4. To help **friends or family**, click **+ Create Support Link**, send them the private URL, and they download one tiny helper with **Quick One-Time** or **Permanent** access!
