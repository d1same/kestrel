# Security Policy

## Cryptographic & Trust Model

Kestrel is designed around a **relay-blind, zero-open-port** architecture:

- **Host Identity:** Every Host Agent generates a local `Ed25519` keypair (`device_id = ksl_<blake3(pubkey)[..16]>`). Keys are stored with restricted permissions (`0600` on Unix, `SYSTEM` + `Administrators` ACL on Windows `ProgramData`).
- **End-to-End Encryption:** Every remote session performs an ephemeral `X25519` ECDH handshake signed by the host's `Ed25519` identity over the session transcript (including negotiated capabilities), derives directional `AES-256-GCM` keys via `HKDF-SHA256`, and enforces monotonic sequence numbers against replay.
- **Vault Auth:** Administrator passwords are hashed with **Argon2id**, sessions are stored as SHA-256 hashes in SQLite, and RFC 6238 **TOTP 2FA** uses atomic single-use step tracking.
- **Native Clipboard & RMM Guardrails:**
  - Desktop Console file clipboard streaming strictly enforces an OS-clipboard path allowlist (blocking arbitrary local file reads).
  - RMM operations (`ScanUpdates`, `InstallUpdates`, `ListServices`, `ServiceAction`, `RunScript`) are disabled on temporary Quick Support guests, require admin vault auth + host `shell` capability, validate service/package identifiers, and block stopping the Kestrel agent service itself.
  - Webhook URLs block link-local cloud metadata endpoints.

## Recommended Hardening for Self-Hosters

1. Run Kestrel behind **HTTPS** (Pangolin/Traefik reverse proxy) or a private mesh VPN (**Tailscale / WireGuard**). Never port-forward `:8443` directly to the public internet without TLS.
2. Enable **TOTP 2FA** under **Settings** right after initial vault setup.
3. Set `KESTREL_TRUSTED_PROXIES` to your reverse proxy's internal IP so login rate-limiting and audit logs use real client IPs.
4. Rotate your enrollment token in **Settings** if you ever suspect it leaked.

## Reporting a Vulnerability

Please report security issues privately via **GitHub Security Advisories** ("Report a vulnerability" under the **Security** tab) rather than opening a public issue. Include reproduction steps and affected version.
