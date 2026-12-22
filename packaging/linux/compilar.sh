#!/bin/bash
# Compila no Ubuntu 22.04 (container): o binário abre em qualquer distro com glibc 2.35+.
set -euo pipefail
cd "$(dirname "$0")/../.."
podman image exists verso-ubuntu || podman build -t verso-ubuntu - <<'F'
FROM docker.io/library/ubuntu:22.04
RUN apt-get update -qq && apt-get install -yqq gcc g++ cmake make squashfs-tools && rm -rf /var/lib/apt/lists/*
F
podman run --rm --security-opt label=disable -v "$HOME/.cargo:$HOME/.cargo" -v "$HOME/.rustup:$HOME/.rustup:ro" \
  -v "$PWD:$PWD" -w "$PWD" -e HOME="$HOME" -e PATH="$HOME/.cargo/bin:/usr/bin:/bin" \
  verso-ubuntu nice cargo build --release --locked --target-dir target/ubuntu "$@"
