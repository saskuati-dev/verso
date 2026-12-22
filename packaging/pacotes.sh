#!/bin/bash
# Gera .rpm, .deb e .tar.gz em dist/ a partir de target/release/verso já compilado.
# Precisa de: cargo install cargo-deb cargo-generate-rpm
set -euo pipefail
cd "$(dirname "$0")/.."
bin=${1:-target/release/verso}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
rm -rf dist && mkdir -p dist
[ "$bin" -ef target/release/verso ] || install -Dm755 "$bin" target/release/verso
cargo deb --no-build --no-strip -o dist/
cargo generate-rpm -o dist/
root="verso-$version-linux-x86_64"
mkdir "dist/$root"
cp target/release/verso README.md LICENSE packaging/verso.{desktop,svg} packaging/verso-qobuz.service "dist/$root/"
cp crates/lyricsmpris/LICENSE "dist/$root/LICENSE.lyricsmpris"
tar -C dist --owner=0 --group=0 -czf "dist/$root.tar.gz" "$root" && rm -r "dist/$root"
(cd dist && sha256sum -- * > SHA256SUMS && cat SHA256SUMS)
