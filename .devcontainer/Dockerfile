FROM node:24-bookworm-slim AS node

FROM mcr.microsoft.com/devcontainers/rust:1-bookworm

# Keep the frontend runtime aligned with the production image without using a
# second package repository in the development container.
COPY --from=node /usr/local/ /usr/local/

RUN apt-get update \
    && apt-get install -y --no-install-recommends \
        ca-certificates \
        curl \
        libssl-dev \
        libxml2-utils \
        mold \
        pkg-config \
        shellcheck \
        sqlite3 \
    && npm install --global bun \
    && rustup toolchain install stable --component clippy \
    && rm -rf /var/lib/apt/lists/*
