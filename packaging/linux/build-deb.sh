#!/usr/bin/env bash
set -euo pipefail

VERSION="${KESTREL_VERSION:-0.1.0}"
ARCH="${DEB_ARCH:-amd64}"
OUT_DIR="${1:-dist-installers}"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

mkdir -p "$OUT_DIR"
PKG="$STAGE/kestrel-agent_${VERSION}_${ARCH}"
mkdir -p "$PKG/DEBIAN" "$PKG/usr/bin" "$PKG/etc/systemd/system" "$PKG/etc/kestrel"

cp target/release/kestrel-agent "$PKG/usr/bin/kestrel-agent"
chmod 755 "$PKG/usr/bin/kestrel-agent"

cat > "$PKG/DEBIAN/control" <<EOF
Package: kestrel-agent
Version: ${VERSION}
Section: net
Priority: optional
Architecture: ${ARCH}
Maintainer: Kestrel Open Source <https://github.com/d1same/kestrel>
Description: Ultra-lightweight zero-port E2EE Kestrel remote host agent
 Connects outbound over HTTPS/WSS through Pangolin or VPN with zero open router ports.
EOF

cat > "$PKG/etc/kestrel/agent.env.example" <<EOF
# Copy to /etc/kestrel/agent.env, lock permissions (`sudo chmod 600 /etc/kestrel/agent.env`),
# and run: sudo systemctl enable --now kestrel-agent
KESTREL_SERVER=wss://remote.example.com/ws/agent
KESTREL_TOKEN=replace_with_enroll_token
EOF

cat > "$PKG/etc/systemd/system/kestrel-agent.service" <<EOF
[Unit]
Description=Kestrel Zero-Port E2EE Remote Host Agent
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
EnvironmentFile=-/etc/kestrel/agent.env
ExecStart=/usr/bin/kestrel-agent
Restart=always
RestartSec=3

[Install]
WantedBy=multi-user.target
EOF

dpkg-deb --build "$PKG" "$OUT_DIR/kestrel-agent_${VERSION}_${ARCH}.deb"
echo "Created $OUT_DIR/kestrel-agent_${VERSION}_${ARCH}.deb"
