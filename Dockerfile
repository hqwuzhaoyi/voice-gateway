# syntax=docker/dockerfile:1
FROM rust:1-slim AS build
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
COPY --from=build /src/target/release/voice-gateway /usr/local/bin/voice-gateway
ENV LISTEN_ADDR=0.0.0.0:8090
ENV GEMINI_QUOTA_FILE=/data/quota.json
EXPOSE 8090
RUN useradd --system --user-group --no-create-home --home-dir /nonexistent nonroot \
 && mkdir -p /data \
 && chown nonroot:nonroot /data
USER nonroot
ENTRYPOINT ["/usr/local/bin/voice-gateway"]
