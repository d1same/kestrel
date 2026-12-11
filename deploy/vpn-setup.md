# Running Kestrel Without Pangolin (Tailscale / WireGuard / ZeroTier VPN)

You do **not** need Pangolin or a VPS to run Kestrel with **0 open home router ports**. Any mesh VPN works out of the box while keeping full relay-blind End-to-End Encryption (`X25519 + Ed25519 + AES-256-GCM`).

---

## Option 1 — Tailscale / Headscale (Easiest Private Mesh)

1. Run `kestrel-server` on your Unraid / home server (`port 8443` or `8449`).
2. Enable Tailscale on your home server and set:
   ```env
   KESTREL_PUBLIC_URL=https://<your-unraid-host>.<your-tailnet>.ts.net:8449
   ```
   *(Or use plain Tailscale IP `http://100.64.x.y:8449` — Kestrel's E2EE cryptography works even without HTTPS because it encrypts end-to-end inside the application layer!)*
3. Connect from your Windows Desktop app (`kestrel-desktop.exe`), Android app (`kestrel-android.apk`), or browser whenever Tailscale is connected.
4. *(Optional for Friends & Family)*: Use **Tailscale Funnel** on port `8449` temporarily when you want to send a Quick-Support `/help/:token` link to a friend outside your Tailnet!

## Option 2 — Self-Hosted WireGuard / NetBird / ZeroTier

1. Bind `kestrel-server` to your WireGuard server IP (or `0.0.0.0:8449`).
2. Set `KESTREL_PUBLIC_URL=http://<wireguard-server-ip>:8449`.
3. Enroll your Windows, macOS, and Linux agents using the generated `ws://<wireguard-server-ip>:8449/ws/agent` command from **Settings**.

## Option 3 — Local Studio LAN Only (Fastest 60 FPS Photo/Video Editing)

- Leave `KESTREL_PUBLIC_URL` unset (or set to your LAN IP, e.g. `http://192.0.2.10:8449`).
- Sub-5ms latency over Gigabit/10GbE LAN with **Studio 4:4:4 Lossless** & **60 FPS Video Edit** presets!
