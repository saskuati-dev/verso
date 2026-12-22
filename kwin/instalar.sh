#!/bin/sh
# Compila e instala o efeito do KWin que curva o fundo atrás do verso.
set -e
here=$(cd "$(dirname "$0")" && pwd)
build=$(mktemp -d)
trap 'rm -rf "$build"' EXIT
cmake -S "$here" -B "$build" -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr
cmake --build "$build"
sudo cmake --install "$build"
dbus-send --session --print-reply --dest=org.kde.KWin /Effects org.kde.kwin.Effects.unloadEffect string:verso_vidro >/dev/null
dbus-send --session --print-reply --dest=org.kde.KWin /Effects org.kde.kwin.Effects.loadEffect string:verso_vidro
echo "Pronto. Reabra o verso com o liquid glass ligado."
