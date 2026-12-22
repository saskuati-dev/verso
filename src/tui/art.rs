//! Capa no terminal: imagem de verdade (protocolo do kitty) ou blocos coloridos.

use base64::Engine as _;
use crossterm::{cursor, queue, style::Print};
use image::{ImageEncoder, RgbImage, codecs::png::PngEncoder, imageops::FilterType};
use ratatui::{buffer::Buffer, layout::Rect, style::Color};
use std::io::Write;

/// Terminais que entendem o protocolo gráfico do kitty.
pub fn supports_kitty() -> bool {
    let var = |k: &str| std::env::var(k).unwrap_or_default().to_lowercase();
    if std::env::var_os("TMUX").is_some() {
        return false;
    }
    std::env::var_os("KITTY_WINDOW_ID").is_some()
        || var("TERM").contains("kitty")
        || matches!(var("TERM_PROGRAM").as_str(), "ghostty" | "wezterm")
}

pub fn clear(out: &mut impl Write) -> std::io::Result<()> {
    queue!(out, Print("\x1b_Ga=d,d=A,q=2\x1b\\"))
}

/// Mostra a capa em `r`; `px` é o tamanho dela em pixels.
pub fn kitty(out: &mut impl Write, img: &RgbImage, r: Rect, px: (u32, u32)) -> std::io::Result<()> {
    clear(out)?;
    let img = image::imageops::resize(img, px.0.max(1), px.1.max(1), FilterType::Triangle);
    let mut png = vec![];
    PngEncoder::new(&mut png)
        .write_image(&img, img.width(), img.height(), image::ExtendedColorType::Rgb8)
        .map_err(std::io::Error::other)?;
    let b64 = base64::engine::general_purpose::STANDARD.encode(png);
    let chunks: Vec<&[u8]> = b64.as_bytes().chunks(4096).collect();
    queue!(out, cursor::SavePosition, cursor::MoveTo(r.x, r.y))?;
    for (i, c) in chunks.iter().enumerate() {
        let more = u8::from(i + 1 < chunks.len());
        if i == 0 {
            write!(out, "\x1b_Ga=T,f=100,q=2,C=1,i=1,c={},r={},m={more};", r.width, r.height)?;
        } else {
            write!(out, "\x1b_Gm={more};")?;
        }
        out.write_all(c)?;
        out.write_all(b"\x1b\\")?;
    }
    queue!(out, cursor::RestorePosition)
}

/// Dois pixels por célula, com meio bloco.
pub fn blocks(buf: &mut Buffer, img: &RgbImage, r: Rect) {
    if r.is_empty() {
        return;
    }
    let small = image::imageops::resize(img, r.width.into(), u32::from(r.height) * 2, FilterType::Triangle);
    let color = |x: u16, y: u32| {
        let p = small.get_pixel(x.into(), y).0;
        Color::Rgb(p[0], p[1], p[2])
    };
    for y in 0..r.height {
        for x in 0..r.width {
            buf[(r.x + x, r.y + y)]
                .set_char('▀')
                .set_fg(color(x, u32::from(y) * 2))
                .set_bg(color(x, u32::from(y) * 2 + 1));
        }
    }
}
