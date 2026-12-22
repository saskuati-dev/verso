//! Desenha a janela inteira num `Pixmap`. Medidas em pixels lógicos.

use crate::core::app::App;
use crate::core::color::Rgb;
use crate::core::menu::Kind;
use crate::core::settings::Alinhamento;
use cosmic_text::{Align, Attrs, Buffer, Color, Family, FontSystem, LayoutGlyph, Metrics, Shaping, SwashCache, Weight};
use lyricsmpris::lyrics::LyricLine;
use std::collections::HashMap;
use std::time::{Duration, Instant};
use tiny_skia::{FillRule, Mask, Paint, Path, PathBuilder, Pixmap, PixmapPaint, Rect, Transform};

const TEXT: Rgb = [240, 240, 240];
const DIM: Rgb = [188, 188, 188];
const PAD: f32 = 8.0;
/// Velocidade do texto que corre, em pixels por segundo, e o espaço entre voltas.
const MARQUEE: f32 = 32.0;
const MARQUEE_GAP: f32 = 36.0;

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Hit {
    Previous,
    Toggle,
    Next,
    Progress,
    Line(usize),
    Source,
    Settings,
    /// Linha do menu e o sentido da mudança.
    Row(usize, i32),
    Back,
    CloseMenu,
    Quit,
}

/// Quando a tela precisa ser desenhada de novo sem que nada aconteça.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Again {
    Never,
    Now,
    In(Duration),
}

impl Again {
    fn sooner(self, o: Self) -> Self {
        match (self, o) {
            (Self::Now, _) | (_, Self::Now) => Self::Now,
            (Self::Never, x) | (x, Self::Never) => x,
            (Self::In(a), Self::In(b)) => Self::In(a.min(b)),
        }
    }
}

/// O que a interação com o mouse muda no desenho.
#[derive(Default)]
pub struct View {
    pub mouse: Option<(f32, f32)>,
    pub mouse_since: Option<Instant>,
    /// Deslocamento da letra pela roda do mouse.
    pub roll: f32,
    pub menu_scroll: f32,
    /// O sistema desfoca o que está atrás da janela.
    pub blur: bool,
    /// O que está atrás, quando é o verso que desenha o vidro, e onde a janela
    /// fica dentro dessa imagem.
    #[cfg(windows)]
    pub behind: Option<(super::backdrop::Shot, (i32, i32))>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    pub fn new(x: f32, y: f32, w: f32, h: f32) -> Self {
        Self { x, y, w: w.max(0.0), h: h.max(0.0) }
    }

    pub fn has(&self, (x, y): (f32, f32)) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    fn cut(&self, o: &Self) -> Self {
        let (x, y) = (self.x.max(o.x), self.y.max(o.y));
        Self::new(x, y, (self.x + self.w).min(o.x + o.w) - x, (self.y + self.h).min(o.y + o.h) - y)
    }
}

#[derive(Hash, PartialEq, Eq, Clone)]
struct Key {
    text: String,
    size: u32,
    width: Option<u32>,
    center: bool,
    bold: bool,
}

pub struct Painter {
    fonts: FontSystem,
    glyphs: SwashCache,
    shaped: HashMap<Key, Buffer>,
    family: String,
    cover: Option<((u64, u32, bool), Pixmap)>,
    scroll: f32,
    scroll_track: String,
    hover: f32,
    /// Reflexos do vidro, refeitos só quando o tamanho muda.
    glass: Option<((u32, u32, u32), Pixmap)>,
    #[cfg(windows)]
    bent: Option<((u64, (i32, i32), u32, u32), Pixmap)>,
    last: Instant,
}

/// Um desenho em andamento.
struct Scene<'a> {
    p: &'a mut Painter,
    pm: Pixmap,
    scale: f32,
    glass: bool,
    hits: Vec<(Area, Hit)>,
    again: Again,
}

impl Painter {
    pub fn new() -> Result<Self, String> {
        #[allow(unused_mut)]
        let mut fonts = FontSystem::new();
        #[cfg(windows)]
        fonts.db_mut().set_sans_serif_family("Segoe UI");
        if fonts.db().is_empty() {
            return Err("Nenhuma fonte de texto instalada no sistema.".into());
        }
        Ok(Self {
            fonts,
            glyphs: SwashCache::new(),
            shaped: HashMap::new(),
            family: String::new(),
            cover: None,
            scroll: 0.0,
            scroll_track: String::new(),
            hover: 0.0,
            glass: None,
            #[cfg(windows)]
            bent: None,
            last: Instant::now(),
        })
    }

    /// Texto diagramado; `width` quebra em linhas, sem ele fica numa só.
    fn shape(&mut self, k: &Key) -> &Buffer {
        if !self.shaped.contains_key(k) {
            if self.shaped.len() > 600 {
                self.shaped.clear();
            }
            let size = k.size as f32 / 64.0;
            let mut b = Buffer::new(&mut self.fonts, Metrics::new(size, (size * 1.32).round()));
            let family = if self.family.is_empty() { Family::SansSerif } else { Family::Name(&self.family) };
            let weight = if k.bold { Weight::BOLD } else { Weight::MEDIUM };
            let attrs = Attrs::new().family(family).weight(weight);
            b.set_size(k.width.map(|w| w as f32), None);
            b.set_text(&k.text, &attrs, Shaping::Advanced, (k.center && k.width.is_some()).then_some(Align::Center));
            b.shape_until_scroll(&mut self.fonts, false);
            self.shaped.insert(k.clone(), b);
        }
        &self.shaped[k]
    }

    /// Desenha tudo e devolve a imagem, as áreas clicáveis e quando redesenhar.
    pub fn draw(&mut self, app: &App, v: &View, w: u32, h: u32, scale: f32) -> (Pixmap, Vec<(Area, Hit)>, Again) {
        let set = &app.settings.now;
        if self.family != set.texto.fonte {
            self.family.clone_from(&set.texto.fonte);
            self.shaped.clear();
        }
        let dt = self.last.elapsed().as_secs_f32().min(0.1);
        self.last = Instant::now();
        let real = |v: u32| ((v as f32 * scale).round() as u32).max(1);
        let pm = Pixmap::new(real(w), real(h)).unwrap();
        let mut s = Scene { p: self, pm, scale, glass: set.janela.liquid_glass, hits: vec![], again: Again::Never };

        let goal = f32::from(u8::from(v.mouse.is_some()));
        s.p.hover = approach(s.p.hover, goal, dt * 14.0, 0.01);
        if s.p.hover != goal {
            s.again = Again::Now;
        }
        let j = &set.janela;
        let opacity = j.tinta(s.p.hover, v.blur);
        let all = Area::new(0.0, 0.0, w as f32, h as f32);
        #[cfg(windows)]
        s.behind(v, j.raio() as f32);
        s.rect(all, [0, 0, 0], opacity);
        s.window(app, v, all, dt);
        if j.liquid_glass {
            s.shine(j.raio() as f32);
        }
        if j.raio() > 0 {
            s.round(all, j.raio() as f32);
        }
        (s.pm, s.hits, s.again)
    }
}

/// Aproxima `from` de `to` numa fração por quadro, parando quando chega perto.
fn approach(from: f32, to: f32, rate: f32, near: f32) -> f32 {
    let new = from + (to - from) * (1.0 - (-rate).exp());
    if (to - new).abs() < near { to } else { new }
}

fn clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    format!("{}:{:02}", s / 60, s % 60)
}

/// Instante em que cada byte do verso começa e termina de ser cantado.
fn word_times(l: &LyricLine) -> Vec<(usize, f64, f64)> {
    let mut out = vec![];
    let mut at = 0;
    for w in l.words.iter().flatten() {
        let word = w.text.trim();
        if let Some(i) = l.text.get(at..).and_then(|t| t.find(word)) {
            at += i + word.len();
            out.push((at, w.start, w.end));
        }
    }
    out
}

fn mix(a: Rgb, b: Rgb, t: f64) -> Rgb {
    std::array::from_fn(|i| (f64::from(a[i]) + (f64::from(b[i]) - f64::from(a[i])) * t).round() as u8)
}

/// Luz sobre uma placa de vidro de cantos redondos, vinda do alto à esquerda:
/// um fio claro na borda, forte onde ela encara a luz e no lado oposto, por onde
/// a luz sai; por dentro, uma faixa que clareia ou escurece com a curvatura.
fn reflections(w: u32, h: u32, radius: f32, scale: f32) -> Option<Pixmap> {
    let mut pm = Pixmap::new(w, h)?;
    let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
    let r = radius.min(hw).min(hh);
    let bevel = (15.0 * scale).min(hw).min(hh);
    for (i, px) in pm.pixels_mut().iter_mut().enumerate() {
        let (x, y) = ((i as u32 % w) as f32 + 0.5 - hw, (i as u32 / w) as f32 + 0.5 - hh);
        let (qx, qy) = (x.abs() - (hw - r), y.abs() - (hh - r));
        let corner = qx.max(0.0).hypot(qy.max(0.0));
        let depth = r - corner - qx.max(qy).min(0.0);
        // Para onde a borda mais próxima aponta.
        let (nx, ny) = if corner > 0.0 {
            (qx.max(0.0) / corner * x.signum(), qy.max(0.0) / corner * y.signum())
        } else if qx > qy {
            (x.signum(), 0.0)
        } else {
            (0.0, y.signum())
        };
        let facing = -(nx * 0.5 + ny * 0.866);
        let line = (1.0 - (depth / scale - 0.8).abs() / 0.9).clamp(0.0, 1.0);
        let slope = (1.0 - depth / bevel).clamp(0.0, 1.0).powi(2);
        let sheen = (1.0 - (y + hh) / (h as f32 * 0.55)).clamp(0.0, 1.0).powi(2) * 0.07;
        let rim = if facing > 0.0 { facing * 0.85 } else { -facing * 0.6 };
        let white = line * (0.12 + rim) + slope * facing.max(0.0) * 0.30 + sheen;
        let dark = slope * (-facing).max(0.0) * 0.30 * (1.0 - line);
        let white = white.min(1.0);
        let (c, a) = ((white * 255.0).round() as u8, ((white + dark * (1.0 - white)) * 255.0).round() as u8);
        *px = tiny_skia::PremultipliedColorU8::from_rgba(c, c, c, a.max(c))?;
    }
    Some(pm)
}

impl Scene<'_> {
    /// Pinta o fundo já curvado pela lente; só refaz a conta quando ele muda.
    #[cfg(windows)]
    fn behind(&mut self, v: &View, radius: f32) {
        let Some((shot, at)) = v.behind.as_ref().filter(|_| self.glass) else {
            self.p.bent = None;
            return;
        };
        let (w, h) = (self.pm.width(), self.pm.height());
        let key = (shot.id, *at, w, h);
        if self.p.bent.as_ref().is_none_or(|(k, _)| *k != key) {
            let from = (at.0 as f32, at.1 as f32);
            self.p.bent = super::lens::bend(&shot.picture, from, w, h, radius, self.scale).map(|b| (key, b));
        }
        if let Some((_, b)) = &self.p.bent {
            self.pm.data_mut().copy_from_slice(b.data());
        }
    }

    fn shine(&mut self, radius: f32) {
        let (w, h) = (self.pm.width(), self.pm.height());
        let key = (w, h, (radius * self.scale) as u32);
        if self.p.glass.as_ref().is_none_or(|(k, _)| *k != key) {
            self.p.glass = reflections(w, h, radius * self.scale, self.scale).map(|g| (key, g));
        }
        if let Some((_, g)) = &self.p.glass {
            self.pm.draw_pixmap(0, 0, g.as_ref(), &tiny_skia::PixmapPaint::default(), Transform::identity(), None);
        }
    }

    fn paint(c: Rgb, a: f32) -> Paint<'static> {
        let mut p = Paint::default();
        p.set_color_rgba8(c[0], c[1], c[2], (a.clamp(0.0, 1.0) * 255.0).round() as u8);
        p.anti_alias = true;
        p
    }

    fn rect(&mut self, a: Area, c: Rgb, alpha: f32) {
        if let Some(r) = Rect::from_xywh(a.x, a.y, a.w, a.h).filter(|r| r.width() > 0.0 && r.height() > 0.0) {
            self.pm.fill_rect(r, &Self::paint(c, alpha), Transform::from_scale(self.scale, self.scale), None);
        }
    }

    fn fill(&mut self, p: &Path, c: Rgb) {
        let t = Transform::from_scale(self.scale, self.scale);
        self.pm.fill_path(p, &Self::paint(c, 1.0), FillRule::EvenOdd, t, None);
    }

    fn round(&mut self, a: Area, radius: f32) {
        let Some(path) = rounded(a, radius) else { return };
        if let Some(mut m) = Mask::new(self.pm.width(), self.pm.height()) {
            m.fill_path(&path, FillRule::Winding, true, Transform::from_scale(self.scale, self.scale));
            self.pm.apply_mask(&m);
        }
    }

    fn key(text: &str, size: f32, bold: bool) -> Key {
        Key { text: text.into(), size: (size * 64.0).round() as u32, width: None, center: false, bold }
    }

    fn width(&mut self, k: &Key) -> f32 {
        self.p.shape(k).layout_runs().map(|r| r.line_w).fold(0.0, f32::max)
    }

    fn height(&mut self, k: &Key) -> f32 {
        self.p.shape(k).layout_runs().map(|r| r.line_height).sum()
    }

    /// Escreve em (x, y) só dentro de `clip`. `fade` esmaece as bordas (x, y).
    fn write(
        &mut self,
        k: &Key,
        (x, y): (f32, f32),
        clip: Area,
        fade: (f32, f32),
        color: impl Fn(&LayoutGlyph) -> Rgb,
    ) {
        self.p.shape(k);
        let s = self.scale;
        let Painter { fonts, glyphs, shaped, .. } = &mut *self.p;
        let (pw, ph) = (self.pm.width() as i32, self.pm.height() as i32);
        let edge = |v: f32, max: i32| ((v * s).round() as i32).clamp(0, max);
        let (x0, x1) = (edge(clip.x, pw), edge(clip.x + clip.w, pw));
        let (y0, y1) = (edge(clip.y, ph), edge(clip.y + clip.h, ph));
        let near = |v: i32, a: i32, b: i32, f: f32| {
            if f <= 0.0 { 1.0 } else { ((v - a).min(b - 1 - v) as f32 / (f * s)).clamp(0.0, 1.0) }
        };
        let data = self.pm.data_mut();
        // Uma sombra curta por baixo mantém o texto legível sobre qualquer fundo.
        let mut draw = |shift: (f32, f32), strength: f32, color: &dyn Fn(&LayoutGlyph) -> Rgb| {
            for run in shaped[k].layout_runs() {
                let base = y + run.line_y;
                if base < clip.y - 40.0 || base > clip.y + clip.h + 40.0 {
                    continue;
                }
                for g in run.glyphs {
                    let ph = g.physical(((x + shift.0) * s, (base + shift.1) * s), s);
                    let c = color(g);
                    glyphs.with_pixels(fonts, ph.cache_key, Color::rgb(c[0], c[1], c[2]), |dx, dy, c| {
                        let (px, py) = (ph.x + dx, ph.y + dy);
                        if px < x0 || px >= x1 || py < y0 || py >= y1 || c.a() == 0 {
                            return;
                        }
                        let a = f32::from(c.a()) / 255.0 * near(px, x0, x1, fade.0) * near(py, y0, y1, fade.1);
                        let a = a * strength;
                        let i = (py * pw + px) as usize * 4;
                        let c = [f32::from(c.r()), f32::from(c.g()), f32::from(c.b()), 255.0];
                        for (d, v) in data[i..i + 4].iter_mut().zip(c) {
                            *d = (v * a + f32::from(*d) * (1.0 - a)).round() as u8;
                        }
                    });
                }
            }
        };
        let shade = if self.glass { 0.36 } else { 0.28 };
        for shift in [(0.0, 1.0), (1.0, 0.0), (-1.0, 0.0), (0.0, -1.0)] {
            draw(shift, shade, &|_| [0; 3]);
        }
        // O vidro deixa passar fundos claros, onde o cinza sumiria.
        let glass = self.glass;
        draw((0.0, 0.0), 1.0, &|g| match color(g) {
            DIM if glass => [226; 3],
            c => c,
        });
    }

    /// Uma linha de texto que, se não couber, corre enquanto o mouse está na janela.
    fn label(&mut self, v: &View, text: &str, size: f32, bold: bool, a: Area, c: Rgb) {
        let k = Self::key(text, size, bold);
        let w = self.width(&k);
        if w <= a.w + 0.5 {
            return self.write(&k, (a.x, a.y), a, (0.0, 0.0), |_| c);
        }
        let run = v.mouse_since.map_or(0.0, |t| (t.elapsed().as_secs_f32() - 0.4).max(0.0) * MARQUEE);
        let x = a.x - run % (w + MARQUEE_GAP);
        if v.mouse_since.is_some() {
            self.again = Again::Now;
        }
        self.fading(&k, x, a, c);
        self.fading(&k, x + w + MARQUEE_GAP, a, c);
    }

    /// Esmaece só do lado em que o texto está cortado.
    fn fading(&mut self, k: &Key, x: f32, a: Area, c: Rgb) {
        let left = if x < a.x { 0.0 } else { 10.0 };
        let wide = Area { x: a.x - left, w: a.w + left, ..a };
        self.write(k, (x, a.y), wide, (10.0, 0.0), |_| c);
    }

    fn center(&mut self, text: &str, size: f32, a: Area, c: Rgb) {
        let k = Key { width: Some(a.w as u32), center: true, ..Self::key(text, size, false) };
        let h = self.height(&k);
        self.write(&k, (a.x, a.y + ((a.h - h) / 2.0).max(0.0)), a, (0.0, 0.0), |_| c);
    }

    /// Botão com desenho; clareia com o mouse em cima.
    fn button(&mut self, v: &View, a: Area, hit: Hit, icon: Icon) {
        let over = v.mouse.is_some_and(|m| a.has(m));
        let side = (a.h * 0.62).min(a.w * 0.8);
        let at = Area::new(a.x + (a.w - side) / 2.0, a.y + (a.h - side) / 2.0, side, side);
        if let Some(p) = icon.path(at) {
            if self.glass {
                // Contorno escuro: o vidro pode estar sobre algo claro.
                let t = Transform::from_scale(self.scale, self.scale);
                let line = tiny_skia::Stroke { width: 1.6, ..Default::default() };
                self.pm.stroke_path(&p, &Self::paint([0; 3], 0.35), &line, t, None);
            }
            self.fill(&p, if over || self.glass { [255; 3] } else { DIM });
        }
        self.hits.push((a, hit));
    }

    fn window(&mut self, app: &App, v: &View, all: Area, dt: f32) {
        let size = app.settings.now.texto.tamanho as f32;
        let small = (size * 0.84).max(6.0);
        let accent = app.accent;

        if app.player.is_none() && app.menu.is_none() {
            self.center("Nada tocando", size, all, DIM);
            let b = Area::new(all.w - PAD - size * 1.5, PAD, size * 1.5, size * 1.4);
            self.button(v, b, Hit::Settings, Icon::Sliders);
            return self.notice(app, all, small);
        }

        // Linha do tempo no topo.
        if let Some(len) = app.length() {
            let area = Area::new(0.0, 0.0, all.w, 7.0);
            let thick = if v.mouse.is_some_and(|m| area.has(m)) { 4.0 } else { 2.0 };
            let part = (app.position() / len).clamp(0.0, 1.0) as f32;
            // No vidro, a borda é do reflexo: a linha fica logo abaixo.
            let y = if app.settings.now.janela.liquid_glass { 2.5 } else { 0.0 };
            self.rect(Area::new(0.0, y, all.w, thick), [255; 3], 0.16);
            self.rect(Area::new(0.0, y, all.w * part, thick), accent, 1.0);
            self.hits.push((area, Hit::Progress));
        }
        if app.playing() {
            self.again = self.again.sooner(Again::In(Duration::from_millis(250)));
        }

        let head = self.header(app, v, all, size, small, accent);
        let body = Area::new(0.0, head, all.w, all.h - head);
        if app.menu.is_some() {
            // Janela baixa: o menu toma o lugar do cabeçalho também.
            let area = if body.h < size * 13.0 { Area::new(0.0, 6.0, all.w, all.h - 6.0) } else { body };
            if area.y < head {
                self.hits.retain(|(_, h)| *h == Hit::Progress);
                self.erase(app, v, area);
            }
            self.menu(app, v, area, size);
        } else if body.h > size {
            self.lyrics(app, v, body, size, dt);
        }
        self.notice(app, all, small);
    }

    fn notice(&mut self, app: &App, all: Area, small: f32) {
        if let Some(m) = app.message() {
            self.toast(m, all, small);
        }
    }

    /// Volta uma área ao fundo da janela.
    fn erase(&mut self, app: &App, v: &View, a: Area) {
        let j = &app.settings.now.janela;
        let o = j.tinta(self.p.hover, v.blur);
        let mut paint = Self::paint([0; 3], o);
        paint.blend_mode = tiny_skia::BlendMode::Source;
        // Quando o vidro é desenhado aqui, o fundo é ele, e não o vazio.
        #[cfg(windows)]
        if let Some((_, b)) = &self.p.bent {
            let from = ((a.y * self.scale).round() as usize * b.width() as usize * 4).min(b.data().len());
            self.pm.data_mut()[from..].copy_from_slice(&b.data()[from..]);
            paint.blend_mode = tiny_skia::BlendMode::SourceOver;
        }
        if let Some(r) = Rect::from_xywh(a.x, a.y, a.w, a.h) {
            self.pm.fill_rect(r, &paint, Transform::from_scale(self.scale, self.scale), None);
        }
    }

    /// Capa, título, artista, álbum e botões. Devolve onde termina.
    fn header(&mut self, app: &App, v: &View, all: Area, size: f32, small: f32, accent: Rgb) -> f32 {
        let Some(p) = &app.player else { return 6.0 };
        let (big_h, small_h) = ((size * 1.32).round(), (small * 1.32).round());
        let top = 8.0;
        let block = big_h + small_h * 2.0;
        let mut x = PAD;
        if self.cover(app, Area::new(x, top, block, block)) {
            x += block + PAD;
        }
        let right = all.w - PAD;

        let bw = (size * 1.5).round();
        let first = right - bw * 3.0 + bw * 0.15;
        let icon = if p.playing { Icon::Pause } else { Icon::Play };
        for (i, (hit, icon)) in
            [(Hit::Previous, Icon::Previous), (Hit::Toggle, icon), (Hit::Next, Icon::Next)].into_iter().enumerate()
        {
            self.button(v, Area::new(first + bw * i as f32, top, bw, big_h), hit, icon);
        }
        self.label(v, &p.title, size, true, Area::new(x, top, first - x - 4.0, big_h), TEXT);

        // Segunda linha: artista, fonte da letra e ajustes.
        let y = top + big_h;
        let gear = Area::new(right - bw + bw * 0.15, y, bw, small_h);
        self.button(v, gear, Hit::Settings, Icon::Sliders);
        let mut end = gear.x;
        if let Some((name, i, n)) = app.source_tag() {
            let full = Self::key(&format!("{name} {i}/{n}"), small, false);
            let short = Self::key(&format!("{i}/{n}"), small, false);
            let k = if self.width(&full) < (right - x) * 0.45 { full } else { short };
            let w = self.width(&k);
            let a = Area::new(end - w - small - 8.0, y, w + small + 8.0, small_h);
            let c = if v.mouse.is_some_and(|m| a.has(m)) { [255; 3] } else { DIM };
            let side = small * 0.85;
            if let Some(p) = Icon::Swap.path(Area::new(a.x + 2.0, y + (small_h - side) / 2.0, side, side)) {
                self.fill(&p, c);
            }
            self.write(&k, (a.x + small + 4.0, y), a, (0.0, 0.0), |_| c);
            self.hits.push((a, Hit::Source));
            end = a.x;
        }
        self.label(v, &p.artist, small, false, Area::new(x, y, end - x - 4.0, small_h), accent);

        // Terceira linha: álbum e tempo.
        let y = y + small_h;
        let mut end = right;
        if let Some(len) = app.length() {
            let k = Self::key(&format!("{} / {}", clock(app.position()), clock(len)), small, false);
            let w = self.width(&k);
            end -= w;
            self.write(&k, (end, y), all, (0.0, 0.0), |_| DIM);
        }
        let album = if p.album.is_empty() { &p.identity } else { &p.album };
        self.label(v, album, small, false, Area::new(x, y, end - x - 6.0, small_h), DIM);
        top + block + 4.0
    }

    fn cover(&mut self, app: &App, a: Area) -> bool {
        let Some(img) = &app.cover else { return false };
        let side = (a.w * self.scale).round() as u32;
        if self.p.cover.as_ref().is_none_or(|(k, _)| *k != (app.cover_id, side, self.glass)) {
            // Corta em quadrado pelo meio (as do YouTube são largas).
            let cut = img.width().min(img.height());
            let (x, y) = ((img.width() - cut) / 2, (img.height() - cut) / 2);
            let part = image::imageops::crop_imm(img, x, y, cut, cut).to_image();
            let small = image::imageops::resize(&part, side, side, image::imageops::FilterType::Triangle);
            let Some(mut pm) = Pixmap::new(side, side) else { return false };
            for (d, s) in pm.data_mut().chunks_exact_mut(4).zip(small.pixels()) {
                d.copy_from_slice(&[s[0], s[1], s[2], 255]);
            }
            // Cantos concêntricos com os do vidro.
            if self.glass
                && let Some(mut m) = Mask::new(side, side)
                && let Some(p) = rounded(Area::new(0.0, 0.0, side as f32, side as f32), 12.0 * self.scale)
            {
                m.fill_path(&p, FillRule::Winding, true, Transform::identity());
                pm.apply_mask(&m);
            }
            self.p.cover = Some(((app.cover_id, side, self.glass), pm));
        }
        let (_, pm) = self.p.cover.as_ref().unwrap();
        let (x, y) = ((a.x * self.scale).round() as i32, (a.y * self.scale).round() as i32);
        self.pm.draw_pixmap(x, y, pm.as_ref(), &PixmapPaint::default(), Transform::identity(), None);
        true
    }

    fn lyrics(&mut self, app: &App, v: &View, area: Area, size: f32, dt: f32) {
        let lines = app.lines();
        if lines.is_empty() {
            let m = if app.searching() { "Procurando a letra…" } else { "Sem letra para esta música" };
            return self.center(m, size, area, DIM);
        }
        let set = &app.settings.now;
        let gap = (size * 0.25).round();
        let keys: Vec<Key> = lines
            .iter()
            .map(|l| Key {
                width: Some((area.w - PAD * 2.0).max(20.0) as u32),
                center: set.texto.alinhamento == Alinhamento::Centro,
                ..Self::key(if l.text.trim().is_empty() { "♪" } else { &l.text }, size, false)
            })
            .collect();
        let mut tops = Vec::with_capacity(keys.len() + 1);
        let mut y = 0.0;
        for k in &keys {
            tops.push(y);
            y += self.height(k) + gap;
        }
        tops.push(y);

        let active = app.active_line();
        let i = active.unwrap_or(0);
        let goal = (tops[i] + tops[i + 1] - gap) / 2.0;
        let track = format!("{:?}{}", app.lyrics.source, app.lyrics.title);
        if self.p.scroll_track != track {
            self.p.scroll_track = track;
            self.p.scroll = goal;
        }
        self.p.scroll = approach(self.p.scroll, goal, dt * 9.0, 0.4);
        if self.p.scroll != goal {
            self.again = Again::Now;
        }
        let start = area.y + area.h / 2.0 - (self.p.scroll + v.roll).clamp(0.0, y);
        let t = app.lyric_time();
        let fade = if area.h > size * 4.0 { size } else { 3.0 };

        for (i, l) in lines.iter().enumerate() {
            let a = Area::new(PAD, start + tops[i], area.w - PAD * 2.0, tops[i + 1] - tops[i]);
            let seen = a.cut(&area);
            if seen.h <= 0.0 {
                continue;
            }
            let over = v.mouse.is_some_and(|m| seen.has(m));
            let words = if active == Some(i) && set.letra.karaoke { word_times(l) } else { vec![] };
            let accent = app.accent;
            let plain = match (active == Some(i), over) {
                (true, _) => accent,
                (_, true) => TEXT,
                _ => DIM,
            };
            self.write(&keys[i], (a.x, a.y), area, (0.0, fade), |g| {
                let Some((_, from, to)) = words.iter().find(|(end, ..)| g.start < *end) else { return plain };
                mix(TEXT, accent, ((t - from) / (to - from).max(0.05)).clamp(0.0, 1.0))
            });
            self.hits.push((seen, Hit::Line(i)));
            if app.playing() && words.last().is_some_and(|(.., end)| t < *end + 0.1) {
                self.again = self.again.sooner(Again::In(Duration::from_millis(33)));
            }
        }
        // Acorda na hora exata do próximo verso.
        let next = active.map_or(0, |i| i + 1);
        if let Some(wait) = lines.get(next).map(|l| l.time - t).filter(|w| app.playing() && *w > 0.0 && *w < 0.25) {
            self.again = self.again.sooner(Again::In(Duration::from_secs_f64(wait + 0.005)));
        }
    }

    fn menu(&mut self, app: &App, v: &View, area: Area, size: f32) {
        let rows = app.menu_rows();
        let rh = (size * 1.75).round();
        let title = Area::new(PAD, area.y + 1.0, area.w - PAD * 2.0, rh);
        let k = Self::key(app.menu_title(), size, true);
        let mut x = title.x;
        if app.menu.is_some_and(|m| m.kind == Kind::Providers) {
            self.button(v, Area::new(0.0, title.y, rh * 0.7 + PAD, rh), Hit::Back, Icon::Left);
            x += rh * 0.7;
        }
        self.write(&k, (x, title.y + rh * 0.12), title, (0.0, 0.0), |_| app.accent);
        self.button(v, Area::new(title.x + title.w - rh, title.y, rh, rh), Hit::CloseMenu, Icon::Close);
        if app.menu.is_some_and(|m| m.kind == Kind::Settings) {
            let k = Self::key("Sair", size * 0.84, false);
            let w = self.width(&k);
            let a = Area::new(title.x + title.w - rh - w - 8.0, title.y, w + 8.0, rh);
            let c = if v.mouse.is_some_and(|m| a.has(m)) { [255; 3] } else { DIM };
            self.write(&k, (a.x, a.y + rh * 0.2), a, (0.0, 0.0), |_| c);
            self.hits.push((a, Hit::Quit));
        }
        let list = Area::new(0.0, title.y + rh, area.w, area.y + area.h - title.y - rh - 2.0);
        if rows.is_empty() {
            return self.center("Nenhuma letra encontrada ainda", size, list, DIM);
        }
        let settings = app.menu.is_some_and(|m| m.kind != Kind::Sources);
        let most = (rows.len() as f32 * rh - list.h).max(0.0);
        let from = v.menu_scroll.clamp(0.0, most);
        for (i, r) in rows.iter().enumerate() {
            let a = Area::new(0.0, list.y + i as f32 * rh - from, list.w, rh);
            let seen = a.cut(&list);
            if seen.h < 1.0 {
                continue;
            }
            if v.mouse.is_some_and(|m| seen.has(m)) {
                self.rect(seen, [255; 3], 0.12);
            }
            let ty = a.y + rh * 0.12;
            let c = if r.current { app.accent } else { TEXT };
            let value = Self::key(&r.value, size * 0.92, false);
            let vw = self.width(&value);
            self.hits.push((seen, Hit::Row(i, 1)));
            let mut end = a.w - PAD;
            let arrows = settings && !r.action;
            if arrows {
                // ‹ valor ›
                let right = Area::new(end - rh * 0.7, a.y, rh * 0.7 + PAD, rh).cut(&list);
                let left = Area::new(end - rh * 1.4 - vw, a.y, rh * 0.7, rh).cut(&list);
                for (h, dir, icon) in [(left, -1, Icon::Left), (right, 1, Icon::Right)] {
                    if h.h >= rh {
                        self.button(v, Area { w: rh * 0.7, ..h }, Hit::Row(i, dir), icon);
                    }
                }
                end -= rh * 0.7;
            }
            self.write(&value, (end - vw, ty), list, (0.0, 0.0), |_| c);
            end -= vw + if arrows { rh * 0.7 } else { 0.0 } + 6.0;
            let label = Area::new(PAD, ty, end - PAD, rh).cut(&list);
            let k = Self::key(&r.label, size * 0.92, false);
            self.write(&k, (PAD, ty), label, (0.0, 0.0), |_| c);
        }
        if most > 0.0 {
            let h = list.h * list.h / (list.h + most);
            let y = list.y + (list.h - h) * from / most;
            self.rect(Area::new(list.w - 3.0, y, 2.0, h), [255; 3], 0.35);
        }
    }

    fn toast(&mut self, m: &str, all: Area, size: f32) {
        let k = Key { width: Some((all.w - 32.0).max(40.0) as u32), center: false, ..Self::key(m, size, false) };
        let (w, h) = (self.width(&k), self.height(&k));
        let a = Area::new((all.w - w) / 2.0 - 8.0, all.h - h - 14.0, w + 16.0, h + 8.0);
        if let Some(p) = rounded(a, 6.0) {
            self.fill(&p, [48, 48, 48]);
        }
        self.write(&k, (a.x + 8.0, a.y + 4.0), a, (0.0, 0.0), |_| TEXT);
        self.again = self.again.sooner(Again::In(Duration::from_millis(300)));
    }
}

fn rounded(a: Area, r: f32) -> Option<Path> {
    let r = r.min(a.w / 2.0).min(a.h / 2.0);
    let (l, t, e, b) = (a.x, a.y, a.x + a.w, a.y + a.h);
    let k = r * 0.4477;
    let mut p = PathBuilder::new();
    p.move_to(l + r, t);
    p.line_to(e - r, t);
    p.cubic_to(e - k, t, e, t + k, e, t + r);
    p.line_to(e, b - r);
    p.cubic_to(e, b - k, e - k, b, e - r, b);
    p.line_to(l + r, b);
    p.cubic_to(l + k, b, l, b - k, l, b - r);
    p.line_to(l, t + r);
    p.cubic_to(l, t + k, l + k, t, l + r, t);
    p.close();
    p.finish()
}

#[derive(Clone, Copy)]
enum Icon {
    Previous,
    Play,
    Pause,
    Next,
    Swap,
    Sliders,
    Close,
    Left,
    Right,
}

impl Icon {
    /// Polígonos num quadrado de lado 1.
    fn shapes(self) -> Vec<Vec<(f32, f32)>> {
        let bar = |x: f32, y: f32, w: f32, h: f32| vec![(x, y), (x + w, y), (x + w, y + h), (x, y + h)];
        match self {
            Self::Play => vec![vec![(0.15, 0.04), (0.95, 0.5), (0.15, 0.96)]],
            Self::Pause => vec![bar(0.14, 0.06, 0.26, 0.88), bar(0.6, 0.06, 0.26, 0.88)],
            Self::Next => vec![vec![(0.05, 0.1), (0.7, 0.5), (0.05, 0.9)], bar(0.74, 0.1, 0.17, 0.8)],
            Self::Previous => vec![vec![(0.95, 0.1), (0.3, 0.5), (0.95, 0.9)], bar(0.09, 0.1, 0.17, 0.8)],
            Self::Swap => vec![
                bar(0.0, 0.22, 0.65, 0.12),
                vec![(0.62, 0.04), (1.0, 0.28), (0.62, 0.52)],
                bar(0.35, 0.66, 0.65, 0.12),
                vec![(0.38, 0.48), (0.0, 0.72), (0.38, 0.96)],
            ],
            Self::Sliders => vec![
                bar(0.0, 0.14, 0.5, 0.1),
                bar(0.56, 0.02, 0.18, 0.34),
                bar(0.8, 0.14, 0.2, 0.1),
                bar(0.0, 0.76, 0.2, 0.1),
                bar(0.26, 0.64, 0.18, 0.34),
                bar(0.5, 0.76, 0.5, 0.1),
            ],
            Self::Close => vec![
                vec![(0.1, 0.2), (0.2, 0.1), (0.5, 0.4), (0.8, 0.1), (0.9, 0.2), (0.6, 0.5), (0.9, 0.8), (0.8, 0.9)]
                    .into_iter()
                    .chain([(0.5, 0.6), (0.2, 0.9), (0.1, 0.8), (0.4, 0.5)])
                    .collect(),
            ],
            Self::Left => vec![vec![(0.65, 0.12), (0.75, 0.22), (0.46, 0.5), (0.75, 0.78), (0.65, 0.88), (0.26, 0.5)]],
            Self::Right => vec![vec![(0.35, 0.12), (0.25, 0.22), (0.54, 0.5), (0.25, 0.78), (0.35, 0.88), (0.74, 0.5)]],
        }
    }

    fn path(self, a: Area) -> Option<Path> {
        let mut p = PathBuilder::new();
        for s in self.shapes() {
            for (i, (x, y)) in s.into_iter().enumerate() {
                let (x, y) = (a.x + x * a.w, a.y + y * a.h);
                if i == 0 { p.move_to(x, y) } else { p.line_to(x, y) }
            }
            p.close();
        }
        p.finish()
    }
}
