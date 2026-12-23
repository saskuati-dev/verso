# verso

Synced lyrics, cover art and controls in a **floating window** or in your
terminal, for **any media player** on Linux and Windows: Spotify, VLC, mpv,
Firefox, Chrome... Written in Rust.

[Português](README.pt-BR.md) · The app's interface is in Brazilian Portuguese;
this page gives the labels you will see.

- Follows whatever started playing last, or only the source you pin.
- Lyrics out of sync? One click switches the lyrics source, and the choice is
  remembered per song.
- Click a line to jump to it (if the player allows seeking).
- Word-by-word karaoke, when the lyrics carry those timings.
- Accent color taken from the cover, always checked for contrast.
- Adjustable lyrics delay, saved per song. Handy for music videos.
- Optional *liquid glass* look, with the background bending at the window's edge.

## Install

Get it from [Releases](https://github.com/saskuati-dev/verso/releases):

| System | How |
|---|---|
| Fedora, openSUSE | `sudo dnf install ./verso-*.rpm` (or `zypper`) |
| Debian 12+, Ubuntu 22.04+ | `sudo apt install ./verso_*.deb` |
| Arch | `makepkg -si` with `packaging/PKGBUILD` |
| Any distro (glibc 2.35+) | `chmod +x verso-*.AppImage` and open it |
| Windows 10 (1809) or 11 | download and open `verso-*-windows-x86_64.exe` |
| Other (glibc 2.35+) | extract the `.tar.gz` and copy `verso` to your `PATH` |

The `.exe` is not signed, so Windows may warn that it does not know the author:
*More info → Run anyway*.

### Updates

The `.exe`, the AppImage and the standalone binary update themselves: on start
and once a day, verso asks GitHub for a newer version, downloads it, verifies it
and replaces the file. The new version is used the next time you open it. When
installed from a `.deb`, `.rpm` or Arch package, it only tells you. You can
change this in the settings (*Atualizar o verso*: automatic, notify only or
never). To check right away, use *Procurar atualizações* in the settings or run
`verso --atualizar`.

### From source

    rustup target add x86_64-pc-windows-msvc   # Linux only
    cargo build --release

## Usage

    verso --janela         floating window, above the others
    verso                  in the terminal
    verso --fontes         list the open sources
    verso --fonte firefox  follow a single source

### Window

On Linux it needs Wayland with layer-shell: KDE Plasma, Sway, Hyprland, niri,
COSMIC... On GNOME and X11, use the terminal.

| Mouse | Action |
|---|---|
| drag | move, including to another monitor |
| edges and corners | resize; the text only changes when width and height change together |
| drag with the right button | resize from the nearest corner |
| middle button | send to the other monitor |
| ⇄ | next lyrics source (right button: list) |
| click a line or the bar at the top | jump to that point |
| wheel | scroll the lyrics |
| right button | settings |

### Terminal

| Key / mouse | Action |
|---|---|
| click a line | jump to it |
| click the bar at the top | jump to that point |
| space, `n`, `p` | pause, next, previous |
| ← → | 5 s back / forward |
| wheel, ↑ ↓ | scroll the lyrics (returns on its own after 4 s) |
| `+` `-` | lyrics delay |
| Tab | switch or pin the source |
| `r` / `R` | next / previous lyrics source |
| `l` | list of lyrics versions |
| `c` | settings |
| `?` / `q` | help / quit |

The cover shows as an image in kitty, Ghostty and WezTerm, and as colored blocks
in other terminals.

## Settings

Almost everything is in the settings (button or `c` key) and in the commented
file `~/.config/verso/config.toml`, applied as soon as you save it: monitor,
position, liquid glass, opacity, blur, corners, text, color, default delay, order
of the lyrics sources and players to ignore.

### Liquid glass

*Liquid glass* in the settings gives the window a glass look and takes over
opacity, blur and corners. Every system gets the edge that catches the light.

On Windows (10 2004 or newer) the background is also blurred and bends at the
edge, like a lens. To do that, verso captures the monitor it is on, in memory
only and only while the glass is on; nothing is saved or sent. Meanwhile the
window does not show up in screenshots, recordings or screen sharing, and Windows
10 may draw a yellow border around the monitor.

On KDE Plasma you get the blur; for the bending, KWin needs an effect that lives
in [`kwin/`](kwin) and only acts on verso's window. With KWin's development
packages installed, run this:

```sh
# Arch
sudo pacman -S --needed git base-devel cmake extra-cmake-modules kwin vulkan-headers
# Fedora
sudo dnf install git cmake gcc-c++ extra-cmake-modules kwin-devel

git clone https://github.com/saskuati-dev/verso
cd verso
kwin/instalar.sh
```

Then reopen verso. KWin only accepts effects built for its exact version, so run
the script again after KWin is updated; until then verso falls back to the
regular blur.

## Windows

Reads the programs that appear in the system's media controls (Spotify,
browsers...). Opened with a click, it shows the floating window; started from a
terminal, it uses the terminal. The settings file is
`%APPDATA%\verso\config.toml`. The background is only blurred with liquid glass.

## Privacy

To find the lyrics, the song's title, artist, album and duration are sent to
online lyrics services. The update check contacts GitHub and sends only the
program's version. Both can be turned off in the settings. Your own accounts and
servers go in `~/.config/lyricsmpris/config.toml` (see
`crates/lyricsmpris/README.md`).

## Credits

The lyrics engine is [LyricsMPRIS-Rust](https://github.com/BEST8OY/LyricsMPRIS-Rust)
by BEST8OY (MIT), included in `crates/lyricsmpris`.

MIT license; the effect in `kwin/` is GPL-2.0-or-later. Independent project, not
affiliated with any player or lyrics service.
