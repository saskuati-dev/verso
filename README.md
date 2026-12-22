# verso

Letra sincronizada, capa e controles numa **janela flutuante** ou no terminal,
para **qualquer player** no Linux e no Windows: Spotify, VLC, mpv, Firefox,
Chrome... e o Qobuz, até rodando no Wine.

*Synced lyrics, cover art and controls in an always-on-top overlay or in your
terminal, for any media player on Linux (MPRIS) or Windows. Interface in
Brazilian Portuguese. Written in Rust.*

- Segue sozinho a fonte que começou a tocar por último, ou só a que você fixar.
- Letra fora de sincronia? Um clique troca a fonte; a escolha fica salva por música.
- Clique num verso para pular até ele (se o player permitir).
- Karaokê palavra por palavra, quando a letra tem esses tempos.
- Cor de destaque tirada da capa, sempre com contraste verificado.
- Atraso da letra ajustável e salvo por música, útil em clipes.

## Instalar

Baixe em [Releases](https://github.com/saskuati-dev/verso/releases):

| Distro | Comando |
|---|---|
| Fedora, openSUSE | `sudo dnf install ./verso-*.rpm` (ou `zypper`) |
| Debian 12+, Ubuntu 22.04+ | `sudo apt install ./verso_*.deb` |
| Arch | `makepkg -si` com o `packaging/PKGBUILD` |
| Qualquer uma (glibc 2.35+) | `chmod +x verso-*.AppImage` e abra |
| Windows 10 (1809) ou 11 | baixe e abra o `verso-*-windows-x86_64.exe` |
| Outras (glibc 2.35+) | extraia o `.tar.gz` e copie `verso` para o seu `PATH` |

O `.exe` não tem assinatura paga, então o Windows pode avisar que não conhece o
autor: *Mais informações → Executar assim mesmo*.

### Atualizações

O `.exe`, o AppImage e o binário solto se atualizam sozinhos: ao abrir e uma vez
por dia, o verso consulta o GitHub, baixa a versão nova, confere e troca o
arquivo; ela vale na próxima vez que abrir. Instalado por `.deb`, `.rpm` ou
pacote do Arch, ele só avisa. Para mudar, use os ajustes (sozinho, só avisar ou
nunca). Para procurar na hora: ajustes → *Procurar
atualizações*, ou `verso --atualizar`.

Do código-fonte:

    rustup target add x86_64-pc-windows-msvc   # para o ajudante do Qobuz
    cargo build --release

## Usar

    verso --janela         janela flutuante, sobre as outras
    verso                  no terminal
    verso --fontes         lista as fontes abertas
    verso --fonte firefox  segue só uma fonte

### Janela

Precisa de Wayland com layer-shell: KDE Plasma, Sway, Hyprland, niri, COSMIC...
No GNOME e no X11, use o terminal.

| Mouse | Ação |
|---|---|
| arrastar | move, inclusive para outro monitor |
| bordas e cantos | redimensiona; o texto só muda se largura e altura mudarem juntas |
| arrastar com o botão direito | redimensiona pelo canto mais próximo |
| botão do meio | joga para o outro monitor |
| ⇄ | próxima fonte da letra (botão direito: lista) |
| clique num verso ou na linha do topo | vai para aquele ponto |
| roda | rola a letra |
| botão direito | ajustes |

### Terminal

| Tecla / mouse | Ação |
|---|---|
| clique num verso | vai para ele |
| clique na linha do topo | vai para aquele ponto |
| espaço, `n`, `p` | pausa, próxima, anterior |
| ← → | 5 s para trás / frente |
| roda, ↑ ↓ | rola a letra (volta sozinha em 4 s) |
| `+` `-` | atraso da letra |
| Tab | troca ou fixa a fonte |
| `r` / `R` | próxima fonte da letra / anterior |
| `l` | lista das versões da letra |
| `c` | ajustes |
| `?` / `q` | ajuda / sair |

A capa aparece como imagem no kitty, Ghostty e WezTerm, e em blocos coloridos
nos outros terminais.

## Configurar

Quase tudo está nos ajustes (botão ou tecla `c`) e no arquivo comentado
`~/.config/verso/config.toml`, que vale assim que é salvo: tela, posição,
liquid glass, opacidade, fundo fosco, cantos, letra, cor, atraso padrão, ordem das fontes de
letra e players a ignorar.

### Liquid glass

Nos ajustes, *Liquid glass* dá à janela aparência de vidro e assume opacidade,
fundo fosco e cantos. Em qualquer sistema vem a borda que pega luz.

No Windows (10 2004 ou mais novo) o fundo também é desfocado e se curva na borda,
como numa lente. Para isso o verso captura o monitor onde está, só na memória e só
enquanto o vidro está ligado; nada é gravado nem enviado. Nesse tempo a janela não
aparece em prints, gravações nem no compartilhamento de tela, e o Windows 10 pode
mostrar uma borda amarela no monitor.

No KDE Plasma vem o desfoque; para a curva, o KWin precisa de um efeito que
fica em [`kwin/`](kwin) e só age na janela do verso. Com os pacotes de
desenvolvimento do KWin (no Fedora, `sudo dnf install cmake gcc-c++
extra-cmake-modules kwin-devel`):

```sh
kwin/instalar.sh
```

Depois, reabra o verso. O KWin só aceita efeitos compilados para a versão exata
dele: quando ele for atualizado, rode o script de novo. Enquanto isso o verso usa
o desfoque comum. Esse efeito é GPL-2.0-or-later, por derivar do desfoque do KWin.

## Windows

Lê os programas que aparecem nos controles de mídia do sistema (Spotify,
navegadores, Qobuz...). Aberto por um clique, mostra a janela flutuante; chamado
de um terminal, usa o terminal. O arquivo de ajustes fica em
`%APPDATA%\verso\config.toml`. Não há fundo fosco.

## Qobuz no Wine

O Qobuz não aparece para o Linux quando roda no Wine. A ponte resolve isso:

    systemctl --user start verso-qobuz.service

Ela só lê os arquivos que o próprio Qobuz grava e envia teclas de mídia. Como
ele não tem um comando para pular, a ponte clica na barra de progresso dele;
uma atualização que mude o visual pode quebrar essa parte.

## Privacidade

Para achar a letra, título, artista, álbum e duração da música são enviados a
serviços de letras na internet. A busca por atualizações consulta o GitHub e
envia só a versão do programa. Para desligar algum, use os
ajustes. Contas e endereços próprios ficam em `~/.config/lyricsmpris/config.toml`
(veja `crates/lyricsmpris/README.md`).

## Créditos

O motor de letras é o [LyricsMPRIS-Rust](https://github.com/BEST8OY/LyricsMPRIS-Rust),
de BEST8OY (MIT), incluído em `crates/lyricsmpris`.

Licença MIT. Projeto independente, sem vínculo com o Qobuz ou outros serviços.
