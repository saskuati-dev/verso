//! O que a janela faz, igual em todos os sistemas: geometria, mouse e desenho.
//!
//! Quem chama informa o cursor em pixels lógicos a partir do canto superior
//! esquerdo da janela. Durante um arraste, esse canto é o de quando o botão foi
//! apertado, mesmo que a janela já tenha andado.

use super::draw::{Again, Area, Hit, Painter, View};
use crate::core::app::App;
use crate::core::menu::Kind;
use std::time::{Duration, Instant};
use tiny_skia::Pixmap;

/// Faixa das bordas que redimensiona.
const EDGE: f32 = 6.0;
const MIN: (i32, i32) = (160, 40);
/// Depois disso sem usar a roda, a letra volta a acompanhar a música.
const ROLL_BACK: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Button {
    Left,
    Right,
    Middle,
}

/// Um monitor na área de trabalho.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Screen {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Cursor {
    Default,
    Pointer,
    Horizontal,
    Vertical,
    /// Diagonal ↘ ou ↗.
    Down,
    Up,
}

/// Posição e tamanho na tela, com `y` contado de baixo.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Geometry {
    pub x: i32,
    pub y: i32,
    pub w: i32,
    pub h: i32,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    Move,
    /// Bordas puxadas: horizontal (-1 esquerda, 1 direita) e vertical (-1 de cima, 1 de baixo).
    Resize(i32, i32),
}

struct Press {
    button: Button,
    at: (f64, f64),
    hit: Option<Hit>,
    drag: Option<Drag>,
    /// Canto superior esquerdo da janela na área de trabalho, ao apertar.
    origin: (f64, f64),
    start: Geometry,
    font: f64,
}

/// Quanto o texto muda quando a janela muda de tamanho pela diagonal: só se largura
/// e altura forem para o mesmo lado, e na medida da que mudou menos.
fn text_growth(w: f64, h: f64) -> f64 {
    if w > 1.0 && h > 1.0 {
        w.min(h)
    } else if w < 1.0 && h < 1.0 {
        w.max(h)
    } else {
        1.0
    }
}

pub struct Panel {
    pub app: App,
    pub screens: Vec<Screen>,
    pub view: View,
    pub dirty: bool,
    pub wake: Option<Instant>,
    pub quit: bool,
    painter: Painter,
    hits: Vec<(Area, Hit)>,
    press: Option<Press>,
    rolled: Instant,
}

impl Panel {
    pub fn new(app: App) -> Result<Self, String> {
        Ok(Self {
            app,
            screens: vec![],
            view: View::default(),
            dirty: true,
            wake: None,
            quit: false,
            painter: Painter::new()?,
            hits: vec![],
            press: None,
            rolled: Instant::now(),
        })
    }

    pub fn geometry(&self) -> Geometry {
        let j = &self.app.settings.now.janela;
        Geometry { x: j.x, y: j.y, w: j.largura as i32, h: j.altura as i32 }
    }

    fn set_geometry(&mut self, g: Geometry) {
        let j = &mut self.app.settings.now.janela;
        (j.x, j.y, j.largura, j.altura) = (g.x, g.y, g.w as u32, g.h as u32);
        self.dirty = true;
    }

    fn save_geometry(&mut self) {
        if let Err(e) = self.app.settings.save_window() {
            self.app.say(e);
        }
    }

    /// O monitor escolhido ou, se ele não estiver ligado, o primeiro.
    pub fn chosen(&self) -> Option<usize> {
        let want = &self.app.settings.now.janela.tela;
        let named = self.screens.iter().position(|s| !want.is_empty() && s.name == *want);
        named.or((!self.screens.is_empty()).then_some(0))
    }

    /// Geometria que cabe no monitor.
    pub fn fitted(&self, s: &Screen) -> Geometry {
        let g = self.geometry();
        let (w, h) = (g.w.clamp(MIN.0, s.w.max(MIN.0)), g.h.clamp(MIN.1, s.h.max(MIN.1)));
        Geometry { x: g.x.clamp(0, (s.w - w).max(0)), y: g.y.clamp(0, (s.h - h).max(0)), w, h }
    }

    /// Canto superior esquerdo da janela na área de trabalho.
    pub fn corner(&self, s: &Screen) -> (f64, f64) {
        let g = self.fitted(s);
        (f64::from(s.x + g.x), f64::from(s.y + s.h - g.y - g.h))
    }

    #[cfg(unix)]
    pub fn dragging(&self) -> bool {
        self.press.as_ref().is_some_and(|p| p.drag.is_some())
    }

    /// Há um botão apertado: as posições contam a partir de onde a janela estava.
    #[cfg(windows)]
    pub fn pressed(&self) -> bool {
        self.press.is_some()
    }

    #[cfg(unix)]
    pub fn forget_press(&mut self) {
        self.press = None;
    }

    /// Passagem do tempo. Chamar antes de olhar `dirty`.
    pub fn tick(&mut self) {
        if self.view.roll != 0.0 && self.rolled.elapsed() > ROLL_BACK {
            self.view.roll = 0.0;
            self.dirty = true;
        }
    }

    /// Desenha e anota as áreas clicáveis e a hora do próximo quadro.
    pub fn draw(&mut self, w: u32, h: u32, scale: f32) -> Pixmap {
        let (image, hits, again) = self.painter.draw(&self.app, &self.view, w, h, scale);
        self.hits = hits;
        self.dirty = again == Again::Now;
        self.wake = match again {
            Again::In(d) => Some(Instant::now() + d),
            _ => None,
        };
        if self.view.roll != 0.0 {
            let back = self.rolled + ROLL_BACK + Duration::from_millis(5);
            self.wake = Some(self.wake.map_or(back, |w| w.min(back)));
        }
        image
    }

    pub fn leave(&mut self) {
        self.view.mouse = None;
        self.view.mouse_since = None;
        // O arraste acabou sem o aviso de soltar.
        if self.press.take().is_some_and(|p| p.drag.is_some()) {
            self.save_geometry();
        }
        self.dirty = true;
    }

    /// Forma do cursor para este ponto.
    pub fn cursor(&self, at: (f64, f64)) -> Cursor {
        match self.edges(at) {
            Some(Drag::Resize(0, _)) => Cursor::Vertical,
            Some(Drag::Resize(_, 0)) => Cursor::Horizontal,
            Some(Drag::Resize(h, v)) if h == v => Cursor::Down,
            Some(Drag::Resize(..)) => Cursor::Up,
            _ if self.hit(at).is_some() => Cursor::Pointer,
            _ => Cursor::Default,
        }
    }

    fn hit(&self, at: (f64, f64)) -> Option<(Area, Hit)> {
        let at = (at.0 as f32, at.1 as f32);
        self.hits.iter().rev().find(|(a, _)| a.has(at)).copied()
    }

    /// Bordas sob o cursor.
    fn edges(&self, (x, y): (f64, f64)) -> Option<Drag> {
        let g = self.geometry();
        let side = |v: f64, len: i32| {
            if v < f64::from(EDGE) {
                -1
            } else if v >= f64::from(len) - f64::from(EDGE) {
                1
            } else {
                0
            }
        };
        let (h, v) = (side(x, g.w), side(y, g.h));
        // A borda de cima é da linha do tempo; por ela só se redimensiona nos cantos.
        (h != 0 || v == 1).then_some(Drag::Resize(h, v))
    }

    pub fn press(&mut self, at: (f64, f64), button: Button) {
        if self.press.is_some() {
            return;
        }
        let Some(s) = self.chosen().map(|i| &self.screens[i]) else { return };
        let g = self.fitted(s);
        self.press = Some(Press {
            button,
            at,
            hit: self.hit(at).map(|(_, h)| h),
            drag: None,
            origin: self.corner(s),
            start: g,
            font: self.app.settings.now.texto.tamanho,
        });
    }

    pub fn motion(&mut self, at: (f64, f64)) {
        // As bordas valem pelo ponto em que o botão foi apertado.
        let edges = self.edges(self.press.as_ref().map_or(at, |p| p.at));
        let Some(p) = &mut self.press else {
            self.view.mouse = Some((at.0 as f32, at.1 as f32));
            self.view.mouse_since.get_or_insert_with(Instant::now);
            self.dirty = true;
            return;
        };
        let (dx, dy) = (at.0 - p.at.0, at.1 - p.at.1);
        if p.drag.is_none() {
            if dx.hypot(dy) < 4.0 || p.button == Button::Middle {
                return;
            }
            let g = p.start;
            p.drag = Some(if p.button == Button::Right {
                // Botão direito: puxa o canto mais próximo.
                let side = |v: f64, len: i32| if v < f64::from(len) / 2.0 { -1 } else { 1 };
                Drag::Resize(side(p.at.0, g.w), side(p.at.1, g.h))
            } else {
                edges.unwrap_or(Drag::Move)
            });
        }
        let (drag, origin, start, font) = (p.drag.unwrap(), p.origin, p.start, p.font);
        match drag {
            Drag::Move => self.drag_to(origin, start, at, (dx, dy)),
            Drag::Resize(h, v) => {
                let (dx, dy) = (dx.round() as i32, dy.round() as i32);
                let w = (start.w + dx * h).max(MIN.0);
                let height = (start.h + dy * v).max(MIN.1);
                let x = if h < 0 { start.x + start.w - w } else { start.x };
                let y = if v > 0 { start.y + start.h - height } else { start.y };
                if h != 0 && v != 0 {
                    let by = text_growth(f64::from(w) / f64::from(start.w), f64::from(height) / f64::from(start.h));
                    self.app.settings.now.texto.tamanho = (font * by * 2.0).round().clamp(16.0, 80.0) / 2.0;
                }
                self.set_geometry(Geometry { x, y, w, h: height });
            }
        }
    }

    fn drag_to(&mut self, origin: (f64, f64), start: Geometry, at: (f64, f64), d: (f64, f64)) {
        let cursor = ((origin.0 + at.0) as i32, (origin.1 + at.1) as i32);
        let over = self
            .screens
            .iter()
            .position(|s| (s.x..s.x + s.w).contains(&cursor.0) && (s.y..s.y + s.h).contains(&cursor.1));
        let Some(s) = over.or_else(|| self.chosen()).map(|i| self.screens[i].clone()) else { return };
        let left = (origin.0 + d.0).round() as i32 - s.x;
        let top = (origin.1 + d.1).round() as i32 - s.y;
        self.app.settings.now.janela.tela = s.name;
        self.set_geometry(Geometry {
            x: left.clamp(0, (s.w - start.w).max(0)),
            y: (s.h - top - start.h).clamp(0, (s.h - start.h).max(0)),
            ..start
        });
    }

    pub fn release(&mut self, at: (f64, f64), button: Button) {
        if self.press.as_ref().is_none_or(|p| p.button != button) {
            return;
        }
        let p = self.press.take().unwrap();
        self.dirty = true;
        if p.drag.is_some() {
            return self.save_geometry();
        }
        if button == Button::Middle {
            return self.next_screen();
        }
        let Some((area, hit)) = self.hit(at).filter(|(_, h)| Some(*h) == p.hit) else {
            if button == Button::Right {
                self.toggle_menu(Kind::Settings);
            }
            return;
        };
        let right = button == Button::Right;
        match hit {
            Hit::Source => {
                if right {
                    self.toggle_menu(Kind::Sources);
                } else {
                    self.app.next_source(1);
                }
            }
            Hit::Row(i, dir) => {
                let kind = self.app.menu.map(|m| m.kind);
                self.app.menu_act(i, if right { -dir } else { dir });
                self.quit |= self.app.quit;
                if self.app.menu.map(|m| m.kind) != kind {
                    self.show_selected();
                }
            }
            _ if right => self.toggle_menu(Kind::Settings),
            Hit::Previous => self.app.command("Previous"),
            Hit::Toggle => self.app.command("PlayPause"),
            Hit::Next => self.app.command("Next"),
            Hit::Progress => {
                if let Some(len) = self.app.length() {
                    self.app.seek_to(len * (at.0 / f64::from(area.w)).clamp(0.0, 1.0));
                }
            }
            Hit::Line(i) => {
                self.app.seek_to_line(i);
                self.view.roll = 0.0;
            }
            Hit::Settings => self.toggle_menu(Kind::Settings),
            Hit::Back => {
                self.app.menu_back();
                self.show_selected();
            }
            Hit::CloseMenu => self.app.menu = None,
            Hit::Quit => self.quit = true,
        }
    }

    fn toggle_menu(&mut self, k: Kind) {
        self.app.toggle_menu(k);
        self.show_selected();
    }

    fn show_selected(&mut self) {
        // Abre já mostrando a linha atual.
        let row = (self.app.settings.now.texto.tamanho as f32 * 1.75).round();
        self.view.menu_scroll = self.app.menu.map_or(0.0, |m| m.selected.saturating_sub(1) as f32 * row);
    }

    /// Botão do meio: mesma posição relativa no próximo monitor.
    fn next_screen(&mut self) {
        let Some(at) = self.chosen() else { return };
        let (now, next) = (&self.screens[at], &self.screens[(at + 1) % self.screens.len()]);
        let ((aw, ah), (bw, bh)) = ((now.w, now.h), (next.w, next.h));
        let g = self.fitted(now);
        let along = |v: i32, len: i32, a: i32, b: i32| {
            (f64::from(v) / f64::from((a - len).max(1)) * f64::from((b - len).max(0))).round() as i32
        };
        self.app.settings.now.janela.tela = next.name.clone();
        self.set_geometry(Geometry { x: along(g.x, g.w, aw, bw), y: along(g.y, g.h, ah, bh), ..g });
        self.save_geometry();
    }

    pub fn wheel(&mut self, by: f32) {
        self.dirty = true;
        if self.app.menu.is_some() {
            let row = (self.app.settings.now.texto.tamanho as f32 * 1.75).round();
            let most = self.app.menu_rows().len() as f32 * row;
            self.view.menu_scroll = (self.view.menu_scroll + by).clamp(0.0, most);
        } else {
            self.view.roll += by;
            self.rolled = Instant::now();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::text_growth;

    #[test]
    fn text_follows_only_when_both_sides_change() {
        assert_eq!(text_growth(2.0, 1.0), 1.0);
        assert_eq!(text_growth(1.0, 0.5), 1.0);
        assert_eq!(text_growth(1.5, 0.8), 1.0);
        assert_eq!(text_growth(2.0, 1.1), 1.1);
        assert_eq!(text_growth(0.5, 0.9), 0.9);
        assert_eq!(text_growth(1.5, 1.5), 1.5);
    }
}
