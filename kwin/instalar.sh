#!/bin/sh
# Compila e instala o efeito do KWin que curva o fundo atrás do verso.
set -e
here=$(cd "$(dirname "$0")" && pwd)
build=$(mktemp -d)
trap 'rm -rf "$build"' EXIT
if ! { cmake -S "$here" -B "$build" -DCMAKE_BUILD_TYPE=Release -DCMAKE_INSTALL_PREFIX=/usr &&
    cmake --build "$build"; } >"$build/log" 2>&1; then
    tail -n 20 "$build/log"
    echo
    echo "Não compilou. Costuma ser pacote faltando; instale e rode de novo:"
    echo "  Arch:   sudo pacman -S --needed base-devel cmake extra-cmake-modules kwin vulkan-headers"
    echo "  Fedora: sudo dnf install cmake gcc-c++ extra-cmake-modules kwin-devel"
    exit 1
fi
sudo cmake --install "$build"
kwin() {
    dbus-send --session --print-reply=literal --dest=org.kde.KWin /Effects "org.kde.kwin.Effects.$1" string:verso_vidro
}
kwin unloadEffect >/dev/null
kwin loadEffect >/dev/null
case $(kwin isEffectLoaded) in
*true*) echo "Pronto. Reabra o verso com o liquid glass ligado." ;;
*) echo "Instalado, mas o KWin não carregou. Saia da sessão e entre de novo." ;;
esac
