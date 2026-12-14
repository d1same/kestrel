# Running Kestrel Without Pangolin (Tailscale / WireGuard / LAN)

You do **not** need Pangolin or a VPS to run Kestrel with **0 open home router ports**. Any mesh VPN works out of the box while keeping full relay-blind End-to-End Encryption (`X25519 + Ed25519 + AES-256-GCM`).

---

## Option 1 — Tailscale / Headscale (Easiest Private Mesh)

1. Run `kestrel-server` on your Unraid or home server on port `8443`.
2. Enable Tailscale on your server and set:
   ```env
   KESTREL_PUBLIC_URL=https://<your-server>.<your-tailnet>.ts.net:8443
   ```
   *(Or use plain HTTP over your Tailscale IP — Kestrel's application-layer E2EE encrypts every session end-to-end even over plain HTTP, and the native Desktop Console supports full text/image/file clipboard over both HTTP and HTTPS.)*
3. Open the **Installers** tab in your Kestrel dashboard to download pre-configured installers for Windows, macOS, Linux, and Android.
4. *(Optional for Friends & Family)*: Enable **Tailscale Funnel** on port `8443` when you want to send a temporary Quick-Support `/help/<token>` invite link outside your Tailnet.

## Option 2 — Self-Hosted WireGuard / NetBird / ZeroTier

1. Bind `kestrel-server` to your VPN interface or `0.0.0.0:8443`.
2. Set `KESTREL_PUBLIC_URL=http://<vpn-server-ip>:8443`.
3. Download installers from the **Installers** tab or copy the enrollment command from **Settings**.

## Option 3 — Local LAN Only (Ultra-Low-Latency Studio Mode)

- Set `KESTREL_PUBLIC_URL=http://192.0.2.10:8443` *(replace with your server's LAN IP)*.
- Sub-5ms latency over Gigabit/10GbE LAN with **60 FPS HW H.264** and **Auto 4:4:4 Lossless** sharpen.
