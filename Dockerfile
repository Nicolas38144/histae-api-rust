# syntax=docker/dockerfile:1.7
FROM node:26.15.1-bookworm-slim@sha256:91800df00693b328158b9ed5ed77eb28d63afdba500fed37789eed57dc17e214 AS codec
ENV PNPM_HOME=/pnpm
ENV PATH=$PNPM_HOME:$PATH
WORKDIR /build/tools/photo-codec
COPY tools/photo-codec/package.json tools/photo-codec/pnpm-lock.yaml ./
RUN npm install --global --ignore-scripts "$(node -p "require('./package.json').packageManager")"
RUN --mount=type=cache,id=pnpm,target=/pnpm/store pnpm install --prod --frozen-lockfile

FROM rust:1.101-bookworm@sha256:2c873f08f668851095c2df73442a1a3097ba696d5a3ad46b05b52b69cf6b2e19 AS builder
RUN apt-get update \
    && apt-get install -y --no-install-recommends build-essential perl nasm pkg-config \
    && rm -rf /var/lib/apt/lists/*
WORKDIR /build
COPY Cargo.toml Cargo.lock LICENSE.md ./
# Export compiled dependencies as a layer. BuildKit cache mounts stay on the runner.
RUN mkdir src && touch src/lib.rs \
    && cargo build --locked --release --lib \
    && cargo clean --locked --release --package histae-api-rust

COPY src ./src
COPY db ./db
RUN cargo build --locked --release --bins \
    && mkdir -p /artifacts \
    && cp target/release/api target/release/outbox target/release/maintenance \
          target/release/admin-bootstrap target/release/db-migrate target/release/storage-init \
          target/release/contract-compare target/release/phone-blocklist-sync /artifacts/

FROM node:26.15.1-bookworm-slim@sha256:91800df00693b328158b9ed5ed77eb28d63afdba500fed37789eed57dc17e214 AS runtime
ENV HISTAE_RUNTIME_ROOT=/app
ENV PATH=/app/bin:$PATH
WORKDIR /app
COPY LICENSE.md THIRD_PARTY_NOTICES.md THIRD_PARTY_LICENSES.json ./
RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates \
    && rm -rf /var/lib/apt/lists/* \
    && groupmod --gid 1000 node \
    && usermod --uid 1000 --gid 1000 node
COPY --from=builder --chown=0:0 --chmod=0555 /artifacts/ /app/bin/
COPY --from=codec --chown=0:0 /build/tools/photo-codec/node_modules /app/tools/photo-codec/node_modules
COPY --chown=0:0 tools/photo-codec/package.json tools/photo-codec/processor.cjs tools/photo-codec/LICENSE.md /app/tools/photo-codec/
COPY --chown=0:0 tools/photo-codec-runner.cjs tools/photo-codec-server.cjs /app/tools/
RUN chmod -R go-w /app/tools && install -d -m 0700 -o 1000 -g 1000 /run/histae-photo-codec /var/lib/histae-exports
USER 1000:1000
EXPOSE 8080 9091
ENTRYPOINT ["/app/bin/api"]
