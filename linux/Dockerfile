# syntax=docker/dockerfile:1

# Build stage runs on the build machine and cross-compiles a static musl binary
# for the requested target platform (no target emulation).
FROM --platform=$BUILDPLATFORM rust:1.90.0-bookworm AS builder
ARG TARGETARCH
ARG BUILDARCH
ARG ZIG_VERSION=0.13.0
ARG CARGO_ZIGBUILD_VERSION=0.20.1

RUN apt-get update \
    && apt-get install -y --no-install-recommends ca-certificates curl xz-utils \
    && rm -rf /var/lib/apt/lists/*

RUN set -eux; \
    case "$BUILDARCH" in \
        amd64) zig_arch=x86_64 ;; \
        arm64) zig_arch=aarch64 ;; \
        *) echo "unsupported build arch: $BUILDARCH" >&2; exit 1 ;; \
    esac; \
    curl -fsSL "https://ziglang.org/download/${ZIG_VERSION}/zig-linux-${zig_arch}-${ZIG_VERSION}.tar.xz" -o /tmp/zig.tar.xz; \
    tar -xJf /tmp/zig.tar.xz -C /opt; \
    ln -s "/opt/zig-linux-${zig_arch}-${ZIG_VERSION}/zig" /usr/local/bin/zig; \
    rm /tmp/zig.tar.xz; \
    zig version

RUN cargo install --locked --version "${CARGO_ZIGBUILD_VERSION}" cargo-zigbuild
RUN rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl

RUN set -eux; \
    case "$TARGETARCH" in \
        amd64) target=x86_64-unknown-linux-musl ;; \
        arm64) target=aarch64-unknown-linux-musl ;; \
        *) echo "unsupported target arch: $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    printf '%s\n' "$target" > /target

WORKDIR /src

# Copy workspace manifests and stub sources so dependencies build in their own layer.
COPY Cargo.toml Cargo.lock ./
COPY shared/core/Cargo.toml shared/core/Cargo.toml
COPY shared/protocol/Cargo.toml shared/protocol/Cargo.toml
COPY shared/helper/Cargo.toml shared/helper/Cargo.toml
COPY shared/client/Cargo.toml shared/client/Cargo.toml
COPY linux/Cargo.toml linux/Cargo.toml
COPY android/Cargo.toml android/Cargo.toml
RUN mkdir -p shared/core/src shared/protocol/src shared/helper/src shared/client/src \
        linux/src android/src android/src/bin \
    && for crate in shared/core shared/protocol shared/helper shared/client; do \
        : > "$crate/src/lib.rs"; \
    done \
    && printf 'fn main() {}\n' > linux/src/main.rs \
    && : > android/src/lib.rs \
    && printf 'fn main() {}\n' > android/src/bin/glance-preview.rs \
    && : > android/build.rs

RUN cargo zigbuild --release --locked -p glance-helper --target "$(cat /target)"

# Copy the real sources and build the final static binary.
COPY shared shared
COPY linux linux
RUN set -eux; \
    target="$(cat /target)"; \
    cargo zigbuild --release --locked -p glance-helper --target "$target"; \
    mkdir -p /out/data; \
    cp "/src/target/$target/release/glance-helper" /out/glance-helper; \
    chmod 0700 /out/data; \
    chown 65532:65532 /out/data

FROM scratch

COPY --from=builder /out/glance-helper /usr/local/bin/glance-helper
# A new named volume copies its owner and mode from this folder in the image.
COPY --from=builder --chown=65532:65532 /out/data /data

ENV GLANCE_LOG=info

USER 65532:65532
EXPOSE 47800
VOLUME ["/data"]

HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
    CMD ["/usr/local/bin/glance-helper", "status"]
