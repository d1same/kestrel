# Stage 1: Build Dark Obsidian Web & Android PWA
FROM node:24-alpine AS web-builder
WORKDIR /src/apps/web
COPY apps/web/package.json apps/web/package-lock.json* ./
RUN npm ci || npm install
COPY apps/web/ ./
RUN npm run build

# Stage 2: Build Ultra-Lightweight Rust kestrel-server
FROM rust:1.86-bookworm AS rust-builder
WORKDIR /src
COPY Cargo.toml Cargo.lock* ./
COPY crates/kestrel-proto ./crates/kestrel-proto
COPY crates/kestrel-crypto ./crates/kestrel-crypto
COPY crates/kestrel-server ./crates/kestrel-server
# Workspace manifest includes agent/quicksupport; build server binary directly
RUN cargo build --release --manifest-path crates/kestrel-server/Cargo.toml

# Stage 3: Minimal Runtime Image (~25MB, <20MB RAM idle)
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=rust-builder /src/target/release/kestrel-server /app/kestrel-server
COPY --from=web-builder /src/apps/web/dist /app/web
RUN mkdir -p /data /bins

ENV KESTREL_BIND=0.0.0.0:8443
ENV KESTREL_DATA_DIR=/data
ENV KESTREL_WEB_DIR=/app/web
ENV KESTREL_BIN_DIR=/bins

EXPOSE 8443
VOLUME ["/data", "/bins"]

ENTRYPOINT ["/app/kestrel-server"]
