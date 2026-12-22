#!/bin/bash
# Uso: appimage.sh BINÁRIO SAÍDA.AppImage   (precisa de mksquashfs e curl)
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
bin=$(realpath "$1"); out=$(realpath -m "$2")
runtime=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
sum=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
dir=$(mktemp -d); trap 'rm -r "$dir"' EXIT
app=$dir/verso.AppDir
install -Dm755 "$bin" "$app/usr/bin/verso"
install -Dm644 "$here/../LICENSE" "$app/usr/share/doc/verso/LICENSE"
install -Dm644 "$here/../crates/lyricsmpris/LICENSE" "$app/usr/share/doc/verso/LICENSE.lyricsmpris"
cp "$here/verso.desktop" "$here/verso.svg" "$app/"
ln -s verso.svg "$app/.DirIcon"
ln -s usr/bin/verso "$app/AppRun"
curl -fsSL "$runtime" -o "$dir/runtime"
echo "$sum  $dir/runtime" | sha256sum -c --quiet
mksquashfs "$app" "$dir/fs" -root-owned -noappend -comp zstd -quiet -no-progress
cat "$dir/runtime" "$dir/fs" > "$out"
chmod +x "$out"
