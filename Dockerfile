FROM --platform=$BUILDPLATFORM node:22-bookworm-slim AS frontend
WORKDIR /app
COPY package.json package-lock.json tsconfig.json vite.config.ts ./
COPY resources/ ./resources/
RUN npm ci && npm run build

FROM rust:1-bookworm AS builder
ARG TARGETARCH
ENV RUSTUP_TOOLCHAIN=stable
RUN apt-get update && apt-get install -y --no-install-recommends cmake pkg-config && rm -rf /var/lib/apt/lists/*
WORKDIR /app
COPY Cargo.toml Cargo.lock build.rs ./
COPY database/ ./database/
COPY resources/ ./resources/
COPY src/ ./src/
COPY --from=frontend /app/public ./public
RUN --mount=type=cache,id=cargo-reg-${TARGETARCH},target=/usr/local/cargo/registry \
    --mount=type=cache,id=cargo-git-${TARGETARCH},target=/usr/local/cargo/git \
    --mount=type=cache,id=cargo-target-${TARGETARCH},target=/app/target \
    cargo build --release --locked --bin analitics-dashbord && \
    cp /app/target/release/analitics-dashbord /usr/local/bin/analitics-dashbord

FROM debian:bookworm-slim AS runtime
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates tzdata && rm -rf /var/lib/apt/lists/* \
    && groupadd --system app && useradd --system --gid app --home /app app

WORKDIR /app
COPY --from=builder /usr/local/bin/analitics-dashbord /app/analitics-dashbord
COPY --from=frontend /app/public /app/public
COPY resources/views /app/resources/views
COPY .env.example /app/.env.example
COPY docker-entrypoint.sh /app/docker-entrypoint.sh

RUN sed -i 's/\r$//' /app/docker-entrypoint.sh \
    && chmod +x /app/docker-entrypoint.sh \
    && mkdir -p /app/storage/database /app/storage/certs /app/storage/logs \
    && chown -R app:app /app

ENV APP_HOST=0.0.0.0 \
    APP_PORT=8000 \
    MALLOC_ARENA_MAX=2 \
    RUST_LOG=info

EXPOSE 8000
USER app
ENTRYPOINT ["/app/docker-entrypoint.sh"]

