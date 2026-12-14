# Stage 1: Build Dark Obsidian Web & Android PWA
FROM node:24-alpine AS web-builder
WORKDIR /src/apps/web
COPY apps/web/package.json apps/web/package-lock.json* ./
RUN npm ci || npm install
COPY apps/web/ ./
RUN npm run build

# Stage 2: Build Ultra-Lightweight Rust kestrel-server (server-only workspace; zero GUI/X11 deps)
FROM rust:bookworm AS rust-builder
WORKDIR /src
COPY Cargo.toml ./Cargo.toml.orig
# Trim workspace members to server-only crates so Docker build skips desktop GUI/capture deps
RUN awk '!/kestrel-agent/ && !/kestrel-quicksupport/ && !/kestrel-desktop/ && !/^image =/' Cargo.toml.orig > Cargo.toml && rm Cargo.toml.orig
COPY crates/kestrel-proto ./crates/kestrel-proto
COPY crates/kestrel-crypto ./crates/kestrel-crypto
COPY crates/kestrel-server ./crates/kestrel-server
RUN cargo build --release -p kestrel-server

# Stage 3: Minimal Runtime Image (<20MB RAM idle, pre-bundled platform installers)
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=rust-builder /src/target/release/kestrel-server /app/kestrel-server
COPY --from=web-builder /src/apps/web/dist /app/web
COPY bundled-bins /opt/kestrel/bundled-bins
RUN mkdir -p /data /bins

ENV KESTREL_BIND=0.0.0.0:8443
ENV KESTREL_DATA_DIR=/data
ENV KESTREL_WEB_DIR=/app/web
ENV KESTREL_BIN_DIR=/bins
ENV KESTREL_BUNDLED_BIN_DIR=/opt/kestrel/bundled-bins

EXPOSE 8443
VOLUME ["/data", "/bins"]

HEALTHCHECK --interval=30s --timeout=5s --start-period=10s --retries=3 \
  CMD bash -c 'exec 3<>/dev/tcp/127.0.0.1/8443 && printf "GET /api/health HTTP/1.0\r\nHost: localhost\r\n\r\n" >&3 && grep -q "\"status\":\"ok\"" <&3'

ENTRYPOINT ["/app/kestrel-server"]
