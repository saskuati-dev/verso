#!/bin/bash
# Compila o verso.exe a partir do Linux, num container com o mingw.
# Uso: packaging/windows/compilar.sh [opções do cargo]
set -euo pipefail
cd "$(dirname "$0")/../.."
rustup target add x86_64-pc-windows-gnu >/dev/null 2>&1
podman image exists verso-mingw || podman build -t verso-mingw - <<'F'
FROM registry.fedoraproject.org/fedora:latest
RUN dnf -y -q install mingw64-gcc mingw64-winpthreads-static cmake nasm gcc && dnf clean all
F
podman run --rm --security-opt label=disable -v "$HOME/.cargo:$HOME/.cargo" -v "$HOME/.rustup:$HOME/.rustup:ro" \
  -v "$PWD:$PWD" -w "$PWD" -e HOME="$HOME" -e PATH="$HOME/.cargo/bin:/usr/bin" \
  verso-mingw nice cargo build --release --locked --target x86_64-pc-windows-gnu "$@"
