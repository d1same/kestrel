# Stage 1: Build Dark Obsidian Web & Android PWA (always runs natively on $BUILDPLATFORM)
FROM --platform=$BUILDPLATFORM node:24-alpine AS web-builder
WORKDIR /src/apps/web
COPY apps/web/package.json apps/web/package-lock.json* ./
RUN npm ci || npm install
COPY apps/web/ ./
RUN npm run build

# Stage 2: Build Ultra-Lightweight Rust kestrel-server natively on $BUILDPLATFORM
# Cross-compiles linux/arm64 at native x86_64 speed (zero slow QEMU rustc emulation)
FROM --platform=$BUILDPLATFORM rust:bookworm AS rust-builder
ARG TARGETARCH
WORKDIR /src
RUN if [ "$TARGETARCH" = "arm64" ]; then \
      apt-get update \
      && apt-get install -y --no-install-recommends gcc-aarch64-linux-gnu libc6-dev-arm64-cross \
      && rm -rf /var/lib/apt/lists/* \
      && rustup target add aarch64-unknown-linux-gnu; \
    fi
COPY Cargo.toml ./Cargo.toml.orig
# Trim workspace members to server-only crates so Docker build skips desktop/CLI/capture deps
RUN awk '!/kestrel-agent/ && !/kestrel-quicksupport/ && !/kestrel-desktop/ && !/kestrel-mcp/ && !/^image =/' Cargo.toml.orig > Cargo.toml && rm Cargo.toml.orig
COPY crates/kestrel-proto ./crates/kestrel-proto
COPY crates/kestrel-crypto ./crates/kestrel-crypto
COPY crates/kestrel-server ./crates/kestrel-server
RUN if [ "$TARGETARCH" = "arm64" ]; then \
      CC_aarch64_unknown_linux_gnu=aarch64-linux-gnu-gcc \
      AR_aarch64_unknown_linux_gnu=aarch64-linux-gnu-ar \
      CARGO_TARGET_AARCH64_UNKNOWN_LINUX_GNU_LINKER=aarch64-linux-gnu-gcc \
      cargo build --release --target aarch64-unknown-linux-gnu -p kestrel-server \
      && cp /src/target/aarch64-unknown-linux-gnu/release/kestrel-server /src/kestrel-server; \
    else \
      cargo build --release -p kestrel-server \
      && cp /src/target/release/kestrel-server /src/kestrel-server; \
    fi

# Stage 3: Minimal Multi-Arch Runtime Image (<15MB RAM idle, pre-bundled platform installers)
FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY --from=rust-builder /src/kestrel-server /app/kestrel-server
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
