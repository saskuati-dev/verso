//! Desenho da tela. Devolve onde cada coisa ficou, para os cliques.

use super::wrap::{Token, plain, wrap};
use crate::core::app::App;
use lyricsmpris::lyrics::{LyricLine, WordTiming};
use ratatui::{
    Frame,
    layout::{Alignment, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::Paragraph,
};
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    Previous,
    Toggle,
    Next,
    Progress,
    Line(usize),
    Source,
    Settings,
    Row(usize),
    Back,
}

#[derive(Default)]
pub struct Layout {
    pub cover: Rect,
    pub details: Rect,
    pub hits: Vec<(Rect, Hit)>,
}

impl Layout {
    pub fn hit(&self, x: u16, y: u16) -> Option<(Rect, Hit)> {
        self.hits.iter().find(|(r, _)| r.contains((x, y).into())).copied()
    }
}

pub struct Options {
    /// Largura de célula / altura de célula.
    pub cell_ratio: f64,
    /// Deslocamento dos textos longos (só com o mouse em cima).
    pub marquee: usize,
    /// Linhas roladas pela roda do mouse, a partir do verso atual.
    pub scroll: isize,
}

const DIM: Color = Color::Rgb(140, 140, 140);
const TEXT: Color = Color::Rgb(221, 221, 221);

fn fit(s: &str, width: usize, marquee: usize) -> String {
    if s.width() <= width {
        return s.into();
    }
    let mut out = String::new();
    let mut used = 0;
    let looped: Vec<char> = if marquee > 0 { format!("{s}   •   ").chars().collect() } else { s.chars().collect() };
    let limit = if marquee > 0 { width } else { width.saturating_sub(1) };
    for c in looped.iter().cycle().skip(marquee % looped.len()) {
        let w = c.width().unwrap_or(0);
        if used + w > limit {
            break;
        }
        out.push(*c);
        used += w;
    }
    if marquee == 0 {
        out.push('…');
    }
    out
}

fn clock(s: f64) -> String {
    format!("{}:{:02}", s as u64 / 60, s as u64 % 60)
}

/// Pinta a palavra até o ponto em que ela está sendo cantada.
fn word(w: &WordTiming, t: f64, sung: Style, next: Style) -> Token {
    let text = w.text.trim_end();
    let parts = if t >= w.end {
        vec![(text.to_string(), sung)]
    } else if t < w.start || w.grapheme_boundaries.len() < 2 {
        vec![(text.to_string(), next)]
    } else {
        let done = 1 + w.grapheme_times.iter().take_while(|g| t >= **g).count();
        let cut = w.grapheme_boundaries.get(done).copied().unwrap_or(w.text.len()).min(text.len());
        vec![(text[..cut].to_string(), sung), (text[cut..].to_string(), next)]
    };
    Token { parts, space: w.ends_with_space || w.text.ends_with(' ') }
}

fn tokens(l: &LyricLine, active: bool, karaoke: bool, t: f64, accent: Color) -> Vec<Token> {
    let mut base = Style::new().fg(if active { accent } else { DIM });
    if l.is_bg {
        base = base.add_modifier(Modifier::ITALIC);
    }
    if !active {
        return plain(&l.text, base);
    }
    let sung = base.add_modifier(Modifier::BOLD);
    match &l.words {
        Some(ws) if karaoke && !ws.is_empty() => ws.iter().map(|w| word(w, t, sung, sung.fg(TEXT))).collect(),
        _ => plain(&l.text, sung),
    }
}

fn row(area: Rect, y: u16) -> Rect {
    Rect { y: area.y + y, height: 1, ..area }
}

pub fn draw(f: &mut Frame, app: &App, o: &Options) -> Layout {
    let area = f.area();
    let mut out = Layout::default();
    if area.width < 4 || area.height == 0 {
        return out;
    }
    let accent = Color::Rgb(app.accent[0], app.accent[1], app.accent[2]);
    let Some(p) = &app.player else {
        let msg = Paragraph::new("Nada tocando.\nAbra uma música em qualquer player.")
            .alignment(Alignment::Center)
            .style(Style::new().fg(DIM));
        f.render_widget(
            msg,
            Rect { y: area.y + area.height.saturating_sub(2) / 2, height: area.height.min(2), ..area },
        );
        return out;
    };

    // Linha de progresso.
    let bar = row(area, 0);
    let part = app.length().map_or(0.0, |l| (app.position() / l).clamp(0.0, 1.0));
    let done = (part * f64::from(bar.width)).round() as usize;
    f.render_widget(
        Line::from(vec![
            Span::styled("━".repeat(done), Style::new().fg(accent)),
            Span::styled("─".repeat(usize::from(bar.width) - done), Style::new().fg(Color::Rgb(70, 70, 70))),
        ]),
        bar,
    );
    if app.length().is_some() {
        out.hits.push((bar, Hit::Progress));
    }

    // Capa e detalhes.
    let free = area.height - 1;
    let head = if free < 8 { free.min(3) } else { (free / 4).clamp(3, 8) };
    let mut left = 0;
    if head >= 3 && app.cover.is_some() {
        let w = (f64::from(head) / o.cell_ratio).round() as u16;
        if w + 14 <= area.width {
            out.cover = Rect { x: area.x, y: area.y + 1, width: w, height: head };
            left = w + 1;
        }
    }
    let d = Rect {
        x: area.x + left,
        y: area.y + 1 + (head.saturating_sub(3)) / 2,
        width: area.width - left,
        height: head.min(3),
    };
    out.details = d;
    if d.height > 0 {
        let buttons = if p.playing { "◂◂  ▮▮  ▸▸" } else { "◂◂  ▶   ▸▸" };
        let bw = 10u16;
        let show = d.width >= bw + 6;
        let w = usize::from(if show { d.width - bw - 1 } else { d.width });
        f.render_widget(
            Span::styled(fit(&p.title, w, o.marquee), Style::new().fg(TEXT).add_modifier(Modifier::BOLD)),
            row(d, 0),
        );
        if show {
            let b = Rect { x: d.right() - bw, width: bw, ..row(d, 0) };
            f.render_widget(Span::styled(buttons, Style::new().fg(TEXT)), b);
            for (dx, width, h) in [(0, 3, Hit::Previous), (3, 4, Hit::Toggle), (7, 3, Hit::Next)] {
                out.hits.push((Rect { x: b.x + dx, width, ..b }, h));
            }
        }
    }
    let w = usize::from(d.width);
    if d.height > 1 {
        // À direita: fonte da letra (clique troca) e ajustes.
        let mut room = w;
        if w >= 24 {
            let gear = Rect { x: d.right() - 2, width: 2, ..row(d, 1) };
            f.render_widget(Span::styled(" ⚙", Style::new().fg(DIM)), gear);
            out.hits.push((gear, Hit::Settings));
            room -= 3;
            if let Some((name, i, n)) = app.source_tag() {
                let tag = fit(&format!("⇄ {name} {i}/{n}"), w / 2, 0);
                let tw = tag.width() as u16;
                let r = Rect { x: gear.x - 1 - tw, width: tw, ..gear };
                f.render_widget(Span::styled(tag, Style::new().fg(DIM)), r);
                out.hits.push((r, Hit::Source));
                room -= usize::from(tw) + 1;
            }
        }
        f.render_widget(Span::styled(fit(&p.artist, room, o.marquee), Style::new().fg(accent)), row(d, 1));
    }
    if d.height > 2 {
        let info = match (p.album.is_empty(), app.length()) {
            (_, Some(l)) => {
                let time = format!("{} / {}", clock(app.position()), clock(l));
                let name = if p.album.is_empty() { &p.identity } else { &p.album };
                let room = w.saturating_sub(time.width() + 2);
                if room >= 8 {
                    let name = fit(name, room, o.marquee);
                    let pad = w - name.width() - time.width();
                    format!("{name}{}{time}", " ".repeat(pad))
                } else {
                    fit(name, w, o.marquee)
                }
            }
            (true, None) => p.identity.clone(),
            (false, None) => fit(&p.album, w, o.marquee),
        };
        f.render_widget(Span::styled(info, Style::new().fg(DIM)), row(d, 2));
    }

    // Letra.
    let gap = u16::from(free > head + 4);
    let top = 1 + head + gap;
    if area.height > top {
        let l = Rect { y: area.y + top, height: area.height - top, ..area };
        if app.menu.is_some() {
            menu(f, app, l, accent, &mut out);
        } else {
            lyrics(f, app, o, l, accent, &mut out);
        }
    } else if app.menu.is_some() {
        // Sem espaço para a letra: o menu ocupa tudo.
        f.render_widget(ratatui::widgets::Clear, area);
        out = Layout::default();
        menu(f, app, area, accent, &mut out);
    }
    if let Some(m) = app.message() {
        let r = row(area, area.height - 1);
        f.render_widget(ratatui::widgets::Clear, r);
        f.render_widget(Line::styled(fit(m, usize::from(r.width), 0), Style::new().fg(accent)).centered(), r);
        out.hits.retain(|(h, _)| h.y != r.y);
    }
    out
}

fn menu(f: &mut Frame, app: &App, area: Rect, accent: Color, out: &mut Layout) {
    let rows = app.menu_rows();
    let selected = app.menu.map_or(0, |m| m.selected);
    let body = if area.height > 2 {
        f.render_widget(Line::styled(app.menu_title(), Style::new().fg(accent).bold()).centered(), row(area, 0));
        let back = Rect { width: 3.min(area.width), ..row(area, 0) };
        f.render_widget(Span::styled(" ‹", Style::new().fg(DIM)), back);
        out.hits.push((back, Hit::Back));
        Rect { y: area.y + 1, height: area.height - 1, ..area }
    } else {
        area
    };
    if rows.is_empty() {
        f.render_widget(Line::styled("Nenhuma letra encontrada ainda", Style::new().fg(DIM)).centered(), row(body, 0));
        return;
    }
    let height = usize::from(body.height);
    let first = selected.saturating_sub(height / 2).min(rows.len().saturating_sub(height));
    for (y, (i, r)) in rows.iter().enumerate().skip(first).take(height).enumerate() {
        let line = row(body, y as u16);
        let w = usize::from(line.width).saturating_sub(2);
        let value = fit(&r.value, w / 2, 0);
        let label = format!("{}{}", if r.current { "● " } else { "" }, r.label);
        let label = fit(&label, w.saturating_sub(value.width() + 1), 0);
        let text = format!(" {label}{}{value} ", " ".repeat(w.saturating_sub(label.width() + value.width())));
        let mut style = Style::new().fg(if r.current { accent } else { TEXT });
        if i == selected {
            style = style.bg(Color::Rgb(60, 60, 60)).bold();
        }
        f.render_widget(Line::styled(text, style), line);
        out.hits.push((line, Hit::Row(i)));
    }
}

fn lyrics(f: &mut Frame, app: &App, o: &Options, area: Rect, accent: Color, out: &mut Layout) {
    let lines = app.lines();
    if lines.is_empty() {
        let msg = match (&app.lyrics.err, app.searching()) {
            (Some(_), _) => "Não consegui buscar a letra agora",
            (_, true) => "Buscando a letra…",
            _ => "Sem letra para esta música",
        };
        f.render_widget(Line::styled(msg, Style::new().fg(DIM)).centered(), row(area, (area.height - 1) / 2));
        return;
    }
    let active = app.active_line();
    let t = app.lyric_time();
    let last = lines.len() as isize - 1;
    let center = (active.map_or(0, |i| i as isize) + o.scroll).clamp(0, last) as usize;
    let height = usize::from(area.height);
    let width = usize::from(area.width.saturating_sub(2));
    let shape = |i: usize| wrap(tokens(&lines[i], active == Some(i), app.settings.now.letra.karaoke, t, accent), width);

    // O verso central no meio; os outros preenchem para cima e para baixo.
    let mid = shape(center);
    let start = height.saturating_sub(mid.len()) / 2;
    let mut rows: Vec<(usize, Line)> = vec![];
    let mut above = center;
    while above > 0 && rows.len() < start {
        above -= 1;
        let mut r: Vec<_> = shape(above).into_iter().map(|l| (above, l)).collect();
        r.append(&mut rows);
        rows = r;
    }
    let skip = rows.len().saturating_sub(start);
    let pad = start.saturating_sub(rows.len());
    rows.drain(..skip);
    rows.extend(mid.into_iter().map(|l| (center, l)));
    for i in center + 1..lines.len() {
        if pad + rows.len() >= height {
            break;
        }
        rows.extend(shape(i).into_iter().map(|l| (i, l)));
    }
    for (y, (i, l)) in rows.into_iter().enumerate().take(height - pad) {
        let r = row(area, (pad + y) as u16);
        out.hits.push((r, Hit::Line(i)));
        f.render_widget(l.centered(), r);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_cut_or_scrolls() {
        assert_eq!(fit("Uprising", 8, 0), "Uprising");
        assert_eq!(fit("Exogenesis: Symphony", 8, 0), "Exogene…");
        assert_eq!(fit("Exogenesis: Symphony", 8, 3), "genesis:");
        assert_eq!(fit("abcdefgh", 4, 9), "  • ");
    }

    #[test]
    fn karaoke_paints_only_what_was_sung() {
        let w = lyricsmpris::lyrics::types::create_word_timing(1.0, 2.0, "love");
        let (a, b) = (Style::new().fg(Color::Red), Style::new());
        let painted = |t: f64| {
            word(&w, t, a, b).parts.iter().filter(|(_, s)| *s == a).map(|(s, _)| s.clone()).collect::<String>()
        };
        assert_eq!(painted(0.5), "");
        assert_eq!(painted(1.6), "lov");
        assert_eq!(painted(2.0), "love");
    }
}
