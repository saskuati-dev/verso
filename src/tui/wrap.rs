//! Quebra de linha que preserva o estilo de cada palavra.

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_width::UnicodeWidthStr;

/// Palavra (ou sílaba, se `space` for falso) com seus trechos coloridos.
#[derive(Clone)]
pub struct Token {
    pub parts: Vec<(String, Style)>,
    pub space: bool,
}

impl Token {
    fn width(&self) -> usize {
        self.parts.iter().map(|(s, _)| s.width()).sum()
    }
}

pub fn plain(text: &str, style: Style) -> Vec<Token> {
    text.split_whitespace().map(|w| Token { parts: vec![(w.into(), style)], space: true }).collect()
}

/// Corta uma palavra maior que a linha inteira.
fn split_long(t: Token, width: usize) -> Vec<Token> {
    if t.width() <= width {
        return vec![t];
    }
    let (mut out, mut cur, mut w) = (vec![], Token { parts: vec![], space: false }, 0);
    for (s, st) in t.parts {
        for c in s.chars() {
            let cw = UnicodeWidthStr::width(c.to_string().as_str());
            if w + cw > width && w > 0 {
                out.push(std::mem::replace(&mut cur, Token { parts: vec![], space: false }));
                w = 0;
            }
            cur.parts.push((c.to_string(), st));
            w += cw;
        }
    }
    cur.space = t.space;
    out.push(cur);
    out
}

pub fn wrap(tokens: Vec<Token>, width: usize) -> Vec<Line<'static>> {
    let width = width.max(1);
    let (mut rows, mut row, mut used, mut gap) = (vec![], vec![], 0, false);
    // Sílabas coladas andam juntas: agrupa até o próximo espaço.
    let mut words: Vec<Token> = vec![];
    let mut glue = false;
    for t in tokens {
        let space = t.space;
        match words.last_mut() {
            Some(last) if glue => {
                last.parts.extend(t.parts);
                last.space = space;
            }
            _ => words.push(t),
        }
        glue = !space;
    }
    for t in words.into_iter().flat_map(|t| split_long(t, width)) {
        let w = t.width();
        if used > 0 && used + usize::from(gap) + w > width {
            rows.push(Line::from(std::mem::take(&mut row)));
            used = 0;
        } else if used > 0 && gap {
            row.push(Span::raw(" "));
            used += 1;
        }
        used += w;
        gap = t.space;
        row.extend(t.parts.into_iter().map(|(s, st)| Span::styled(s, st)));
    }
    if !row.is_empty() || rows.is_empty() {
        rows.push(Line::from(row));
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: Vec<Token>, w: usize) -> Vec<String> {
        wrap(t, w).iter().map(ToString::to_string).collect()
    }

    #[test]
    fn wraps_words_and_cuts_only_when_needed() {
        let s = Style::default();
        assert_eq!(text(plain("I want to believe", s), 9), ["I want to", "believe"]);
        assert_eq!(text(plain("abcdefgh ij", s), 5), ["abcde", "fgh", "ij"]);
        assert_eq!(text(plain("", s), 5), [""]);
        let syl = |t: &str, space| Token { parts: vec![(t.into(), s)], space };
        assert_eq!(text(vec![syl("be", false), syl("lieve", true), syl("me", true)], 8), ["believe", "me"]);
    }
}
