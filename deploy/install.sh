#!/usr/bin/env bash
# Kestrel One-Line Server Installer (Linux / Docker / VPS / Raspberry Pi / NAS)
# Usage:
#   curl -fsSL https://raw.githubusercontent.com/d1same/kestrel/main/deploy/install.sh | bash
set -euo pipefail

INSTALL_DIR="${KESTREL_INSTALL_DIR:-$HOME/kestrel}"
PORT="${KESTREL_PORT:-8443}"
PUBLIC_URL="${KESTREL_PUBLIC_URL:-}"
IMAGE="${KESTREL_IMAGE:-ghcr.io/d1same/kestrel:latest}"

echo "=== Kestrel Server One-Click Installer ==="

if ! command -v docker >/dev/null 2>&1; then
  echo "ERROR: Docker is not installed. Install Docker first: https://docs.docker.com/get-docker/"
  exit 1
fi

mkdir -p "$INSTALL_DIR/data" "$INSTALL_DIR/bins"

cat > "$INSTALL_DIR/docker-compose.yml" <<EOF
services:
  kestrel-server:
    image: ${IMAGE}
    container_name: kestrel-server
    restart: unless-stopped
    ports:
      - "${PORT}:8443"
    environment:
      - KESTREL_BIND=0.0.0.0:8443
      - KESTREL_DATA_DIR=/data
      - KESTREL_WEB_DIR=/app/web
      - KESTREL_BIN_DIR=/bins
      - KESTREL_PUBLIC_URL=${PUBLIC_URL}
    volumes:
      - ./data:/data
      - ./bins:/bins
EOF

cd "$INSTALL_DIR"
echo "Pulling ${IMAGE}..."
docker compose pull
echo "Starting Kestrel Server..."
docker compose up -d

LAN_IP="$(hostname -I 2>/dev/null | awk '{print $1}' || true)"
[ -z "$LAN_IP" ] && LAN_IP="127.0.0.1"

echo ""
echo "Kestrel Server is running!"
echo "  Open: http://${LAN_IP}:${PORT}"
echo "  Data: ${INSTALL_DIR}/data"
echo "  Update anytime: cd \"${INSTALL_DIR}\" && docker compose pull && docker compose up -d"
