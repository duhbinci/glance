#!/usr/bin/env bash
# Builds the static Linux helper in Docker and packs dist/glance-helper-linux-<arch>.tar.gz.
# Usage: linux/package.sh [amd64|arm64]...   (both by default)
set -euo pipefail
cd "$(dirname "$0")/.."

mkdir -p dist
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
for arch in "${@:-amd64 arm64}"; do
    for one in $arch; do
        case "$one" in
            amd64) name=glance-helper-linux-x86_64 ;;
            arm64) name=glance-helper-linux-aarch64 ;;
            *) echo "unknown architecture: $one" >&2; exit 1 ;;
        esac
        DOCKER_BUILDKIT=1 docker build --platform "linux/$one" -f linux/Dockerfile -t "glance-helper-pkg:$one" .
        container=$(docker create --platform "linux/$one" "glance-helper-pkg:$one")
        mkdir "$work/$name"
        docker cp "$container:/usr/local/bin/glance-helper" "$work/$name/glance-helper"
        docker rm "$container" >/dev/null
        cp linux/glance-helper.service linux/config.example.toml linux/compose.example.yaml LICENSE "$work/$name/"
        tar -C "$work" -czf "dist/$name.tar.gz" "$name"
    done
done
