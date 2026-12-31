# syntax=docker/dockerfile:1

# Build stage runs on the build machine and cross-compiles a static musl binary
# for the requested target platform (no target emulation).
FROM --platform=$BUILDPLATFORM rust:1.90.0-bookworm AS builder
ARG TARGETARCH
ARG BUILDARCH
ARG ZIG_VERSION=0.13.0

RUN set -eux; \
    case "$BUILDARCH" in \
        amd64) zig_arch=x86_64 ;; \
        arm64) zig_arch=aarch64 ;; \
        *) echo "unsupported build arch: $BUILDARCH" >&2; exit 1 ;; \
    esac; \
    curl -fsSL --retry 5 "https://ziglang.org/download/${ZIG_VERSION}/zig-linux-${zig_arch}-${ZIG_VERSION}.tar.xz" -o /tmp/zig.tar.xz; \
    tar -xJf /tmp/zig.tar.xz -C /opt; \
    ln -s "/opt/zig-linux-${zig_arch}-${ZIG_VERSION}/zig" /usr/local/bin/zig; \
    rm /tmp/zig.tar.xz; \
    zig version

RUN set -eux; \
    case "$TARGETARCH" in \
        amd64) target=x86_64-unknown-linux-musl; zig_target=x86_64-linux-musl ;; \
        arm64) target=aarch64-unknown-linux-musl; zig_target=aarch64-linux-musl ;; \
        *) echo "unsupported target arch: $TARGETARCH" >&2; exit 1 ;; \
    esac; \
    printf '%s\n' "$target" > /target; \
    rustup target add "$target"; \
    printf '%s\n' \
        '#!/bin/bash' \
        'args=()' \
        'while [[ $# -gt 0 ]]; do' \
        '  case "$1" in' \
        '    --target=*unknown-linux-musl) shift ;;' \
        '    --target) shift 2 ;;' \
        '    *) args+=("$1"); shift ;;' \
        '  esac' \
        'done' > /usr/local/bin/musl-cc; \
    printf 'exec zig cc -target %s "${args[@]}"\n' "$zig_target" >> /usr/local/bin/musl-cc; \
    printf '%s\n' \
        '#!/bin/bash' \
        'args=()' \
        'while [[ $# -gt 0 ]]; do' \
        '  case "$1" in' \
        '    --target=*unknown-linux-musl) shift ;;' \
        '    --target) shift 2 ;;' \
        '    -lgcc_s) args+=("-lunwind"); shift ;;' \
        '    *.o)' \
        '      if [[ "$1" == *self-contained*crt* ]]; then shift; else args+=("$1"); shift; fi ;;' \
        '    -lc) shift ;;' \
        '    *) args+=("$1"); shift ;;' \
        '  esac' \
        'done' > /usr/local/bin/musl-link; \
    printf 'exec zig cc -target %s "${args[@]}"\n' "$zig_target" >> /usr/local/bin/musl-link; \
    printf '#!/bin/sh\nexec zig ar "$@"\n' > /usr/local/bin/musl-ar; \
    printf '%s\n' '#!/bin/sh' 'set -eu' \
        'target="$(cat /target)"' \
        'snake="$(printf %s "$target" | tr - _)"' \
        'upper="$(printf %s "$snake" | tr "[:lower:]" "[:upper:]")"' \
        'export "CARGO_TARGET_${upper}_LINKER=/usr/local/bin/musl-link"' \
        'export "CC_${snake}=/usr/local/bin/musl-cc"' \
        'export "CXX_${snake}=/usr/local/bin/musl-cc"' \
        'export "AR_${snake}=/usr/local/bin/musl-ar"' \
        'exec cargo build --release --locked -p glance-helper --target "$target" "$@"' \
        > /usr/local/bin/build-helper; \
    chmod 0755 /usr/local/bin/musl-cc /usr/local/bin/musl-link /usr/local/bin/musl-ar /usr/local/bin/build-helper

WORKDIR /src

# Copy workspace manifests and stub sources so dependencies build in their own layer.
COPY Cargo.toml Cargo.lock ./
COPY third_party third_party
COPY --parents shared/*/Cargo.toml ./
COPY --parents linux/Cargo.toml windows/Cargo.toml desktop/Cargo.toml android/Cargo.toml ./
RUN mkdir -p linux/src windows/src desktop/src android/src android/src/bin \
    && for manifest in shared/*/Cargo.toml; do \
        dir="$(dirname "$manifest")"; \
        mkdir -p "$dir/src"; \
        : > "$dir/src/lib.rs"; \
    done \
    && printf 'fn main() {}\n' > linux/src/main.rs \
    && printf 'fn main() {}\n' > windows/src/main.rs \
    && printf 'fn main() {}\n' > desktop/src/main.rs \
    && : > android/src/lib.rs \
    && printf 'fn main() {}\n' > android/src/bin/glance-preview.rs \
    && : > android/build.rs

RUN /usr/local/bin/build-helper

# Copy the real sources and build the final static binary.
COPY shared shared
COPY linux linux
RUN set -eux; \
    find shared linux -name '*.rs' -type f -exec touch {} +; \
    target="$(cat /target)"; \
    /usr/local/bin/build-helper; \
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

CMD ["/usr/local/bin/glance-helper", "run"]

HEALTHCHECK --interval=30s --timeout=5s --start-period=5s --retries=3 \
    CMD ["/usr/local/bin/glance-helper", "status"]
