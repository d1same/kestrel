#!/usr/bin/env bash
set -euo pipefail

VERSION="${KESTREL_VERSION:-0.5.1}"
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
Depends: libc6, libxcb1, libxcb-randr0, libxcb-shm0, libxcb-xfixes0, libx11-6, libxrandr2, libxtst6, libxdo3
Recommends: libpipewire-0.3-0, x11-xserver-utils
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
Description=Kestrel Zero-Port E2EE Remote Host Agent (Boot Service)
After=network-online.target display-manager.service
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

cat > "$PKG/DEBIAN/postinst" <<'EOF'
#!/usr/bin/env bash
set -e
chown root:root /usr/bin/kestrel-agent /etc/systemd/system/kestrel-agent.service
chmod 755 /usr/bin/kestrel-agent
chmod 644 /etc/systemd/system/kestrel-agent.service
chown -R root:root /etc/kestrel
chmod 700 /etc/kestrel
[ -f /etc/kestrel/agent.env ] && chmod 600 /etc/kestrel/agent.env || true
if command -v systemctl >/dev/null 2>&1; then
  systemctl daemon-reload || true
  if [ -f /etc/kestrel/agent.env ]; then
    systemctl enable kestrel-agent || true
    systemctl restart kestrel-agent || true
  fi
fi
EOF
chmod 755 "$PKG/DEBIAN/postinst"

cat > "$PKG/DEBIAN/prerm" <<'EOF'
#!/usr/bin/env bash
set -e
if [ "$1" = "remove" ] && command -v systemctl >/dev/null 2>&1; then
  systemctl disable --now kestrel-agent || true
fi
EOF
chmod 755 "$PKG/DEBIAN/prerm"

dpkg-deb --root-owner-group --build "$PKG" "$OUT_DIR/kestrel-agent_${VERSION}_${ARCH}.deb"
echo "Created $OUT_DIR/kestrel-agent_${VERSION}_${ARCH}.deb"
