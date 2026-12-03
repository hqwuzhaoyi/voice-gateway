# syntax=docker/dockerfile:1

FROM node:22-slim AS web-build
WORKDIR /web
RUN npm install -g pnpm@10.10.0
COPY web/package.json web/pnpm-lock.yaml ./
RUN pnpm install --frozen-lockfile
COPY web ./
RUN pnpm build

FROM rust:1-slim AS rust-build
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY src ./src
RUN cargo build --release

# Runtime: debian(trixie)-slim, matching the rust:1-slim (trixie) build-stage glibc;
# ffmpeg is needed for opus response_format transcoding (MiniMax cannot emit opus).
FROM debian:trixie-slim
ARG DEBIAN_MIRROR=deb.debian.org
RUN sed -i "s|deb.debian.org|${DEBIAN_MIRROR}|g" /etc/apt/sources.list.d/debian.sources \
 && apt-get update \
 && apt-get install -y --no-install-recommends ffmpeg ca-certificates \
 && rm -rf /var/lib/apt/lists/*
COPY --from=rust-build /src/target/release/voice-gateway /usr/local/bin/voice-gateway
COPY --from=web-build /web/out /usr/local/share/voice-gateway/web
ENV LISTEN_ADDR=0.0.0.0:8090
ENV ADMIN_LISTEN_ADDR=0.0.0.0:8092
ENV GATEWAY_DB_PATH=/data/gateway.db
ENV GEMINI_QUOTA_FILE=/data/quota.json
ENV ADMIN_STATIC_DIR=/usr/local/share/voice-gateway/web
EXPOSE 8090 8092
RUN useradd --system --user-group --no-create-home --home-dir /nonexistent nonroot \
 && mkdir -p /data \
 && chown nonroot:nonroot /data
USER nonroot
ENTRYPOINT ["/usr/local/bin/voice-gateway"]
