//! Interface de terminal.

mod art;
mod view;
mod wrap;

use crate::core::app::App;
use crate::core::menu::Kind;
use crossterm::event::{
    DisableMouseCapture, EnableMouseCapture, Event as Input, EventStream, KeyCode, KeyEventKind, KeyModifiers,
    MouseButton, MouseEventKind,
};
use futures_util::StreamExt;
use std::io::Write;
use std::time::{Duration, Instant};
use view::{Hit, Layout, Options};

/// O verso rolado com a roda volta sozinho ao atual depois deste tempo.
const SCROLL_BACK: Duration = Duration::from_secs(4);

struct Ui {
    layout: Layout,
    scroll: isize,
    scrolled_at: Instant,
    hover_since: Option<Instant>,
    kitty: bool,
    shown: Option<(u64, ratatui::layout::Rect, (u32, u32))>,
}

/// Tamanho da célula em pixels, quando o terminal informa.
fn cell() -> (f64, f64) {
    match crossterm::terminal::window_size() {
        Ok(s) if s.width > 0 && s.height > 0 && s.columns > 0 && s.rows > 0 => {
            (f64::from(s.width) / f64::from(s.columns), f64::from(s.height) / f64::from(s.rows))
        }
        _ => (8.0, 16.0),
    }
}

impl Ui {
    fn draw(&mut self, term: &mut ratatui::DefaultTerminal, app: &App) -> std::io::Result<()> {
        if self.scroll != 0 && self.scrolled_at.elapsed() > SCROLL_BACK {
            self.scroll = 0;
        }
        let (cw, ch) = cell();
        let marquee = self.hover_since.map_or(0, |t| (t.elapsed().as_millis() / 160) as usize);
        let o = Options { cell_ratio: cw / ch, marquee, scroll: self.scroll };
        let kitty = self.kitty;
        let mut layout = Layout::default();
        term.draw(|f| {
            layout = view::draw(f, app, &o);
            if !kitty && let Some(img) = &app.cover {
                art::blocks(f.buffer_mut(), img, layout.cover);
            }
        })?;
        self.layout = layout;
        if kitty {
            let r = self.layout.cover;
            let px = ((f64::from(r.width) * cw) as u32, (f64::from(r.height) * ch) as u32);
            let want = (!r.is_empty()).then_some((app.cover_id, r, px));
            if want != self.shown {
                let mut out = std::io::stdout();
                match &app.cover {
                    Some(img) if want.is_some() => art::kitty(&mut out, img, r, px)?,
                    _ => art::clear(&mut out)?,
                }
                out.flush()?;
                self.shown = want;
            }
        }
        Ok(())
    }

    /// Devolve `true` para sair.
    fn input(&mut self, app: &mut App, e: Input) -> bool {
        match e {
            Input::Key(k) if k.kind != KeyEventKind::Release && app.menu.is_some() => {
                let row = app.menu.map_or(0, |m| m.selected);
                match k.code {
                    KeyCode::Esc | KeyCode::Char('q') | KeyCode::Backspace => app.menu_back(),
                    KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => return true,
                    KeyCode::Char('c') => app.toggle_menu(Kind::Settings),
                    KeyCode::Char('l') => app.toggle_menu(Kind::Sources),
                    KeyCode::Up => app.menu_move(-1),
                    KeyCode::Down => app.menu_move(1),
                    KeyCode::PageUp => app.menu_move(-8),
                    KeyCode::PageDown => app.menu_move(8),
                    KeyCode::Left => app.menu_act(row, -1),
                    KeyCode::Right | KeyCode::Enter | KeyCode::Char(' ') => app.menu_act(row, 1),
                    _ => {}
                }
            }
            Input::Key(k) if k.kind != KeyEventKind::Release => match k.code {
                KeyCode::Char('q') | KeyCode::Esc => return true,
                KeyCode::Char('c') if k.modifiers.contains(KeyModifiers::CONTROL) => return true,
                KeyCode::Char(' ') => app.command("PlayPause"),
                KeyCode::Char('n') => app.command("Next"),
                KeyCode::Char('p') => app.command("Previous"),
                KeyCode::Left => app.seek_to(app.position() - 5.0),
                KeyCode::Right => app.seek_to(app.position() + 5.0),
                KeyCode::Up => self.roll(-1),
                KeyCode::Down => self.roll(1),
                KeyCode::Char('+' | '=') => app.change_offset(0.5),
                KeyCode::Char('-') => app.change_offset(-0.5),
                KeyCode::Char('r') => app.next_source(1),
                KeyCode::Char('R') => app.next_source(-1),
                KeyCode::Char('l') => app.toggle_menu(Kind::Sources),
                KeyCode::Char('c') => app.toggle_menu(Kind::Settings),
                KeyCode::Tab => app.cycle_source(),
                KeyCode::Char('?' | 'h') => app.say(
                    "r troca a letra · l fontes · c ajustes · +/- atraso · espaço pausa · n/p · tab player · q sai",
                ),
                _ => {}
            },
            Input::Mouse(m) => {
                let over = self.layout.details.contains((m.column, m.row).into());
                match (over, self.hover_since) {
                    (true, None) => self.hover_since = Some(Instant::now()),
                    (false, Some(_)) => self.hover_since = None,
                    _ => {}
                }
                match m.kind {
                    MouseEventKind::ScrollUp if app.menu.is_some() => app.menu_move(-1),
                    MouseEventKind::ScrollDown if app.menu.is_some() => app.menu_move(1),
                    MouseEventKind::ScrollUp => self.roll(-1),
                    MouseEventKind::ScrollDown => self.roll(1),
                    MouseEventKind::Down(MouseButton::Left) => match self.layout.hit(m.column, m.row) {
                        Some((_, Hit::Previous)) => app.command("Previous"),
                        Some((_, Hit::Toggle)) => app.command("PlayPause"),
                        Some((_, Hit::Next)) => app.command("Next"),
                        Some((r, Hit::Progress)) => {
                            let part = (f64::from(m.column - r.x) + 0.5) / f64::from(r.width);
                            app.seek_to(part * app.length().unwrap_or(0.0));
                        }
                        Some((_, Hit::Line(i))) => {
                            app.seek_to_line(i);
                            self.scroll = 0;
                        }
                        Some((_, Hit::Source)) => app.next_source(1),
                        Some((_, Hit::Settings)) => app.toggle_menu(Kind::Settings),
                        Some((_, Hit::Back)) => app.menu_back(),
                        Some((_, Hit::Row(i))) => app.menu_act(i, 1),
                        None => {}
                    },
                    MouseEventKind::Down(MouseButton::Right) => match self.layout.hit(m.column, m.row) {
                        Some((_, Hit::Source)) => app.toggle_menu(Kind::Sources),
                        Some((_, Hit::Row(i))) => app.menu_act(i, -1),
                        _ => {}
                    },
                    _ => {}
                }
            }
            Input::Resize(..) => self.shown = None,
            _ => {}
        }
        false
    }

    fn roll(&mut self, by: isize) {
        self.scroll += by;
        self.scrolled_at = Instant::now();
    }
}

pub async fn run(pinned: Option<String>) -> Result<(), Box<dyn std::error::Error>> {
    let (mut app, mut events) = App::new([51, 51, 51], pinned)?;
    let mut term = ratatui::try_init()?;
    crossterm::execute!(std::io::stdout(), EnableMouseCapture)?;
    let mut ui = Ui {
        layout: Layout::default(),
        scroll: 0,
        scrolled_at: Instant::now(),
        hover_since: None,
        kitty: art::supports_kitty(),
        shown: None,
    };
    let mut input = EventStream::new();
    let mut result = Ok(());
    loop {
        if let Err(e) = ui.draw(&mut term, &app) {
            result = Err(e.into());
            break;
        }
        // Karaokê e texto correndo pedem mais quadros; parado, quase nada.
        let words = app.active_line().is_some_and(|i| app.lines()[i].words.is_some());
        let wait = match (app.playing(), words, ui.hover_since.is_some()) {
            (true, true, _) => 40,
            (_, _, true) => 80,
            (true, false, _) => 100,
            _ => 500,
        };
        tokio::select! {
            i = input.next() => match i {
                Some(Ok(i)) => if ui.input(&mut app, i) || app.quit { break },
                _ => break,
            },
            Some(e) = events.recv() => app.on_event(e),
            u = app.next_lyrics() => app.on_lyrics(u),
            _ = tokio::time::sleep(Duration::from_millis(wait)) => {}
        }
    }
    let mut out = std::io::stdout();
    let _ = art::clear(&mut out);
    let _ = crossterm::execute!(out, DisableMouseCapture);
    ratatui::restore();
    result
}
