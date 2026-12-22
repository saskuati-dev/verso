//! Janela flutuante (Wayland, layer-shell): fica sobre as outras e não rouba o teclado.
//!
//! São duas camadas do mesmo tamanho. A de baixo é a que se vê; a de cima é
//! invisível e só recebe o mouse. Ao arrastar, a invisível fica parada — é ela
//! que o sistema considera "agarrada" — e a visível segue o cursor, inclusive
//! para outro monitor.

mod draw;

use crate::core::app::App;
use crate::core::color::Rgb;
use crate::core::menu::Kind;
use draw::{Again, Area, Hit, Painter, View};
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState, FrameCallbackData, Region};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::protocols::wp::cursor_shape::v1::client::wp_cursor_shape_device_v1::{
    Shape, WpCursorShapeDeviceV1,
};
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::pointer::cursor_shape::CursorShapeManager;
use smithay_client_toolkit::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface, LayerSurfaceConfigure,
};
use smithay_client_toolkit::shm::{Shm, ShmHandler, slot::SlotPool};
use smithay_client_toolkit::{delegate_registry, registry_handlers};
use std::os::fd::AsFd;
use std::time::{Duration, Instant};
use tokio::io::{Interest, unix::AsyncFd};
use wayland_client::backend::WaylandError;
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{wl_output, wl_pointer, wl_seat, wl_shm, wl_surface::WlSurface};
use wayland_client::{Connection, Dispatch, QueueHandle};
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1::{
    self as effect_manager, ExtBackgroundEffectManagerV1,
};
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_surface_v1::{
    self as effect_surface, ExtBackgroundEffectSurfaceV1,
};

type Failure = Box<dyn std::error::Error>;

const RIGHT: u32 = 0x111;
const MIDDLE: u32 = 0x112;
/// Faixa das bordas que redimensiona.
const EDGE: f32 = 6.0;
const MIN: (i32, i32) = (160, 40);
/// Depois disso sem usar a roda, a letra volta a acompanhar a música.
const ROLL_BACK: Duration = Duration::from_secs(5);

/// Posição e tamanho na tela, com `y` contado de baixo.
#[derive(Clone, Copy, PartialEq, Debug)]
struct Geometry {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
}

struct Surface {
    layer: LayerSurface,
    effect: Option<ExtBackgroundEffectSurfaceV1>,
    output: wl_output::WlOutput,
    asked: (i32, i32),
    size: (u32, u32),
    scale: u32,
    configured: bool,
    /// Já mandou um quadro e espera o sistema pedir o próximo.
    waiting: bool,
    /// Tamanho do último quadro mandado.
    drawn: Option<(u32, u32)>,
}

impl Drop for Surface {
    fn drop(&mut self) {
        // O efeito tem que ir antes da superfície.
        if let Some(e) = self.effect.take() {
            e.destroy();
        }
    }
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Drag {
    Move,
    /// Bordas puxadas: horizontal (-1 esquerda, 1 direita) e vertical (-1 de cima, 1 de baixo).
    Resize(i32, i32),
}

struct Press {
    button: u32,
    at: (f64, f64),
    hit: Option<Hit>,
    drag: Option<Drag>,
    /// Canto superior esquerdo da janela na área de trabalho, ao apertar.
    origin: (f64, f64),
    start: Geometry,
    font: f64,
}

struct Window {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    layers: LayerShell,
    shm: Shm,
    pool: SlotPool,
    effects: Option<ExtBackgroundEffectManagerV1>,
    shapes: Option<CursorShapeManager>,
    shape: Option<WpCursorShapeDeviceV1>,
    pointer: Option<wl_pointer::WlPointer>,
    enter_serial: u32,
    cursor: Option<Shape>,

    seen: Option<Surface>,
    /// A visível da outra tela, mantida até a nova aparecer.
    old: Option<Surface>,
    input: Option<Surface>,

    app: App,
    painter: Painter,
    view: View,
    hits: Vec<(Area, Hit)>,
    press: Option<Press>,
    rolled: Instant,
    dirty: bool,
    wake: Option<Instant>,
    quit: bool,
}

pub async fn run(pinned: Option<String>) -> Result<(), Failure> {
    let bus = zbus::Connection::session().await?;
    let flags = zbus::fdo::RequestNameFlags::DO_NOT_QUEUE;
    if bus.request_name_with_flags("io.github.saskuati_dev.Verso", flags).await.is_err() {
        return Err("A janela do verso já está aberta.".into());
    }
    let conn = Connection::connect_to_env()
        .map_err(|_| "Não achei um ambiente Wayland. No terminal, use: verso --terminal")?;
    let (globals, mut queue) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let layers = LayerShell::bind(&globals, &qh).map_err(
        |_| "Este ambiente não permite janelas flutuantes de aplicativos (falta layer-shell). Use: verso --terminal",
    )?;
    let shm = Shm::bind(&globals, &qh)?;
    let (app, mut events) = App::new([89; 3], pinned)?;
    let mut win = Window {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        compositor: CompositorState::bind(&globals, &qh)?,
        pool: SlotPool::new(512 * 512 * 4, &shm)?,
        layers,
        shm,
        effects: globals.bind(&qh, 1..=1, ()).ok(),
        shapes: CursorShapeManager::bind(&globals, &qh).ok(),
        shape: None,
        pointer: None,
        enter_serial: 0,
        cursor: None,
        seen: None,
        old: None,
        input: None,
        app,
        painter: Painter::new(),
        view: View::default(),
        hits: vec![],
        press: None,
        rolled: Instant::now(),
        dirty: true,
        wake: None,
        quit: false,
    };
    // Descobre os monitores antes de abrir.
    queue.roundtrip(&mut win)?;
    queue.roundtrip(&mut win)?;

    // SAFETY: `conn` vive mais que `fd`, então o descritor continua aberto.
    let fd = unsafe { AsyncFd::register_with_interest(conn.as_fd(), Interest::READABLE) }.map_err(|e| e.to_string())?;
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    loop {
        queue.dispatch_pending(&mut win)?;
        win.update(&qh)?;
        if win.quit {
            return Ok(());
        }
        match queue.flush() {
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            r => r?,
        }
        let Some(guard) = queue.prepare_read() else { continue };
        let wake = win.wake.unwrap_or_else(|| Instant::now() + Duration::from_secs(60));
        tokio::select! {
            ready = fd.readable() => {
                let mut ready = ready?;
                match guard.read() {
                    Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => ready.clear_ready(),
                    r => drop(r?),
                }
            }
            Some(e) = events.recv() => {
                win.app.on_event(e);
                win.dirty = true;
            }
            u = win.app.next_lyrics() => {
                win.app.on_lyrics(u);
                win.dirty = true;
            }
            _ = tokio::time::sleep_until(wake.into()) => {
                win.wake = None;
                win.dirty = true;
            }
            _ = tokio::signal::ctrl_c() => return Ok(()),
            _ = term.recv() => return Ok(()),
        }
    }
}

impl Window {
    fn geometry(&self) -> Geometry {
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

    /// Posição e tamanho do monitor na área de trabalho.
    fn screen(&self, o: &wl_output::WlOutput) -> (i32, i32, i32, i32) {
        let i = self.outputs.info(o);
        let (x, y) = i.as_ref().and_then(|i| i.logical_position).unwrap_or((0, 0));
        let (w, h) = i.and_then(|i| i.logical_size).unwrap_or((1920, 1080));
        (x, y, w, h)
    }

    fn name(&self, o: &wl_output::WlOutput) -> String {
        self.outputs.info(o).and_then(|i| i.name).unwrap_or_default()
    }

    /// O monitor escolhido ou, se ele não estiver ligado, o primeiro.
    fn chosen(&self) -> Option<wl_output::WlOutput> {
        let want = &self.app.settings.now.janela.tela;
        self.outputs.outputs().find(|o| !want.is_empty() && self.name(o) == *want).or(self.outputs.outputs().next())
    }

    fn layer(&self) -> Layer {
        if self.app.settings.now.janela.sempre_visivel { Layer::Overlay } else { Layer::Bottom }
    }

    /// Geometria que cabe no monitor.
    fn fitted(&self, o: &wl_output::WlOutput) -> Geometry {
        let (_, _, sw, sh) = self.screen(o);
        let g = self.geometry();
        let (w, h) = (g.w.clamp(MIN.0, sw.max(MIN.0)), g.h.clamp(MIN.1, sh.max(MIN.1)));
        Geometry { x: g.x.clamp(0, (sw - w).max(0)), y: g.y.clamp(0, (sh - h).max(0)), w, h }
    }

    fn open(&self, qh: &QueueHandle<Self>, output: &wl_output::WlOutput, visible: bool) -> Result<Surface, Failure> {
        let surface = self.compositor.create_surface(qh);
        let effect = self.effects.as_ref().filter(|_| visible).map(|m| m.get_background_effect(&surface, qh, ()));
        if visible {
            // O mouse passa direto para a camada invisível.
            surface.set_input_region(Some(Region::new(&self.compositor)?.wl_region()));
        }
        let scale = self.outputs.info(output).map_or(1, |i| i.scale_factor.max(1)) as u32;
        let layer = self.layers.create_layer_surface(qh, surface, self.layer(), Some("verso"), Some(output));
        layer.set_anchor(Anchor::LEFT | Anchor::BOTTOM);
        layer.set_keyboard_interactivity(KeyboardInteractivity::None);
        let g = self.fitted(output);
        layer.set_size(g.w as u32, g.h as u32);
        layer.set_margin(0, 0, g.y, g.x);
        layer.commit();
        Ok(Surface {
            layer,
            effect,
            output: output.clone(),
            asked: (g.w, g.h),
            size: (g.w as u32, g.h as u32),
            scale,
            configured: false,
            waiting: false,
            drawn: None,
        })
    }

    /// Leva para as camadas o que mudou e desenha, no ritmo da tela.
    fn update(&mut self, qh: &QueueHandle<Self>) -> Result<(), Failure> {
        if self.view.roll != 0.0 && self.rolled.elapsed() > ROLL_BACK {
            self.view.roll = 0.0;
            self.dirty = true;
        }
        if !self.dirty {
            return Ok(());
        }
        let Some(output) = self.chosen() else { return Ok(()) };
        if self.seen.as_ref().is_none_or(|s| s.output != output) {
            let new = self.open(qh, &output, true)?;
            self.old = self.seen.take().filter(|s| s.drawn.is_some()).or(self.old.take());
            self.seen = Some(new);
        }
        let dragging = self.press.as_ref().is_some_and(|p| p.drag.is_some());
        if !dragging && self.input.as_ref().is_none_or(|s| s.output != output) {
            self.press = None;
            self.input = Some(self.open(qh, &output, false)?);
        }
        let g = self.fitted(&output);
        let layer = self.layer();
        if !dragging && let Some(s) = &mut self.input {
            s.place(g, layer);
            if s.configured && s.drawn != Some(s.size) {
                let (w, h) = (s.size.0 as i32, s.size.1 as i32);
                let (buffer, canvas) = self.pool.create_buffer(w, h, w * 4, wl_shm::Format::Argb8888)?;
                canvas.fill(0);
                buffer.attach_to(s.layer.wl_surface())?;
                s.layer.wl_surface().damage_buffer(0, 0, w, h);
                s.drawn = Some(s.size);
            }
            s.layer.commit();
        }
        let Some(s) = &mut self.seen else { return Ok(()) };
        if !s.configured || s.waiting {
            return Ok(());
        }
        s.place(g, layer);
        let set = &self.app.settings.now.janela;
        let (w, h) = s.size;
        if let Some(e) = &s.effect {
            let region = Region::new(&self.compositor)?;
            if set.desfoque {
                blur_area(&region, w as i32, h as i32, set.cantos as i32);
            }
            e.set_blur_region(Some(region.wl_region()));
        }
        // Contraste contra o pior caso: a janela sobre um fundo branco.
        let behind = (255.0 * (1.0 - set.opacidade)).round() as u8;
        let behind: Rgb = [behind; 3];
        self.app.set_background(behind);

        let (image, hits, again) = self.painter.draw(&self.app, &self.view, w, h, s.scale);
        let (bw, bh) = (image.width() as i32, image.height() as i32);
        let (buffer, canvas) = self.pool.create_buffer(bw, bh, bw * 4, wl_shm::Format::Argb8888)?;
        for (d, p) in canvas.chunks_exact_mut(4).zip(image.data().chunks_exact(4)) {
            d.copy_from_slice(&[p[2], p[1], p[0], p[3]]);
        }
        let surface = s.layer.wl_surface();
        surface.set_buffer_scale(s.scale as i32);
        surface.damage_buffer(0, 0, bw, bh);
        surface.frame(qh, FrameCallbackData(surface.clone()));
        buffer.attach_to(surface)?;
        s.layer.commit();
        (s.waiting, s.drawn) = (true, Some(s.size));
        self.old = None;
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
        Ok(())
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

    fn press(&mut self, at: (f64, f64), button: u32) {
        if self.press.is_some() {
            return;
        }
        let Some(output) = self.input.as_ref().map(|s| s.output.clone()) else { return };
        let g = self.fitted(&output);
        let (sx, sy, _, sh) = self.screen(&output);
        self.press = Some(Press {
            button,
            at,
            hit: self.hit(at).map(|(_, h)| h),
            drag: None,
            origin: (f64::from(sx + g.x), f64::from(sy + sh - g.y - g.h)),
            start: g,
            font: self.app.settings.now.texto.tamanho,
        });
    }

    fn motion(&mut self, at: (f64, f64)) {
        // As bordas valem pelo ponto em que o botão foi apertado.
        let edges = self.edges(self.press.as_ref().map_or(at, |p| p.at));
        let Some(p) = &mut self.press else {
            self.view.mouse = Some((at.0 as f32, at.1 as f32));
            self.dirty = true;
            return self.point_cursor(at);
        };
        let (dx, dy) = (at.0 - p.at.0, at.1 - p.at.1);
        if p.drag.is_none() {
            if dx.hypot(dy) < 4.0 || p.button == MIDDLE {
                return;
            }
            let g = p.start;
            p.drag = Some(if p.button == RIGHT {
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
                    // Na diagonal a letra cresce junto.
                    let by = (f64::from(w) / f64::from(start.w) * f64::from(height) / f64::from(start.h)).sqrt();
                    self.app.settings.now.texto.tamanho = (font * by * 2.0).round().clamp(16.0, 80.0) / 2.0;
                }
                self.set_geometry(Geometry { x, y, w, h: height });
            }
        }
    }

    fn drag_to(&mut self, origin: (f64, f64), start: Geometry, at: (f64, f64), d: (f64, f64)) {
        let cursor = ((origin.0 + at.0) as i32, (origin.1 + at.1) as i32);
        let over = self.outputs.outputs().find(|o| {
            let (x, y, w, h) = self.screen(o);
            (x..x + w).contains(&cursor.0) && (y..y + h).contains(&cursor.1)
        });
        let Some(output) = over.or_else(|| self.chosen()) else { return };
        let (sx, sy, sw, sh) = self.screen(&output);
        let left = (origin.0 + d.0).round() as i32 - sx;
        let top = (origin.1 + d.1).round() as i32 - sy;
        self.app.settings.now.janela.tela = self.name(&output);
        self.set_geometry(Geometry {
            x: left.clamp(0, (sw - start.w).max(0)),
            y: (sh - top - start.h).clamp(0, (sh - start.h).max(0)),
            ..start
        });
    }

    fn release(&mut self, at: (f64, f64), button: u32) {
        if self.press.as_ref().is_none_or(|p| p.button != button) {
            return;
        }
        let p = self.press.take().unwrap();
        self.dirty = true;
        if p.drag.is_some() {
            return self.save_geometry();
        }
        if button == MIDDLE {
            return self.next_screen();
        }
        let Some((area, hit)) = self.hit(at).filter(|(_, h)| Some(*h) == p.hit) else {
            if button == RIGHT {
                self.toggle_menu(Kind::Settings);
            }
            return;
        };
        let right = button == RIGHT;
        match hit {
            Hit::Source => {
                if right {
                    self.toggle_menu(Kind::Sources);
                } else {
                    self.app.next_source(1);
                }
            }
            Hit::Row(i, dir) => self.app.menu_act(i, if right { -dir } else { dir }),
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
            Hit::CloseMenu => self.app.menu = None,
            Hit::Quit => self.quit = true,
        }
    }

    fn toggle_menu(&mut self, k: Kind) {
        self.app.toggle_menu(k);
        // Abre já mostrando a linha atual.
        let row = (self.app.settings.now.texto.tamanho as f32 * 1.75).round();
        self.view.menu_scroll = self.app.menu.map_or(0.0, |m| m.selected.saturating_sub(1) as f32 * row);
    }

    /// Botão do meio: mesma posição relativa no próximo monitor.
    fn next_screen(&mut self) {
        let all: Vec<_> = self.outputs.outputs().collect();
        let Some(now) = self.chosen() else { return };
        let at = all.iter().position(|o| *o == now).unwrap_or(0);
        let next = &all[(at + 1) % all.len()];
        let ((.., aw, ah), (.., bw, bh)) = (self.screen(&now), self.screen(next));
        let g = self.fitted(&now);
        let along = |v: i32, len: i32, a: i32, b: i32| {
            (f64::from(v) / f64::from((a - len).max(1)) * f64::from((b - len).max(0))).round() as i32
        };
        self.app.settings.now.janela.tela = self.name(next);
        self.set_geometry(Geometry { x: along(g.x, g.w, aw, bw), y: along(g.y, g.h, ah, bh), ..g });
        self.save_geometry();
    }

    fn wheel(&mut self, by: f32) {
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

    fn point_cursor(&mut self, at: (f64, f64)) {
        let shape = match self.edges(at) {
            Some(Drag::Resize(0, _)) => Shape::NsResize,
            Some(Drag::Resize(_, 0)) => Shape::EwResize,
            Some(Drag::Resize(h, v)) if h == v => Shape::NwseResize,
            Some(Drag::Resize(..)) => Shape::NeswResize,
            _ if self.hit(at).is_some() => Shape::Pointer,
            _ => Shape::Default,
        };
        if self.cursor != Some(shape)
            && let Some(d) = &self.shape
        {
            d.set_shape(self.enter_serial, shape);
            self.cursor = Some(shape);
        }
    }

    fn surface(&mut self, s: &WlSurface) -> Option<&mut Surface> {
        [&mut self.seen, &mut self.input, &mut self.old].into_iter().flatten().find(|x| x.layer.wl_surface() == s)
    }
}

impl Surface {
    fn place(&mut self, g: Geometry, layer: Layer) {
        self.layer.set_layer(layer);
        self.layer.set_margin(0, 0, g.y, g.x);
        if self.asked != (g.w, g.h) {
            self.asked = (g.w, g.h);
            self.layer.set_size(g.w as u32, g.h as u32);
        }
    }
}

/// O desfoque só aceita retângulos: os cantos redondos vão linha a linha.
fn blur_area(region: &Region, w: i32, h: i32, r: i32) {
    let r = r.min(w / 2).min(h / 2);
    region.add(0, r, w, h - 2 * r);
    for i in 0..r {
        let d = f64::from(r - i) - 0.5;
        let cut = (f64::from(r) - (f64::from(r * r) - d * d).max(0.0).sqrt()).ceil() as i32;
        region.add(cut, i, w - 2 * cut, 1);
        region.add(cut, h - 1 - i, w - 2 * cut, 1);
    }
}

impl CompositorHandler for Window {
    fn scale_factor_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, s: &WlSurface, factor: i32) {
        if let Some(s) = self.surface(s) {
            s.scale = factor.max(1) as u32;
        }
        self.dirty = true;
    }
    fn transform_changed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: wl_output::Transform) {}
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, s: &WlSurface, _: u32) {
        if let Some(s) = self.surface(s) {
            s.waiting = false;
        }
    }
    fn surface_enter(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: &wl_output::WlOutput) {}
    fn surface_leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlSurface, _: &wl_output::WlOutput) {}
}

impl LayerShellHandler for Window {
    /// O monitor sumiu, por exemplo: reabre onde der.
    fn closed(&mut self, _: &Connection, _: &QueueHandle<Self>, l: &LayerSurface) {
        for slot in [&mut self.seen, &mut self.input, &mut self.old] {
            if slot.as_ref().is_some_and(|s| s.layer == *l) {
                *slot = None;
            }
        }
        self.press = None;
        self.dirty = true;
    }

    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, l: &LayerSurface, c: LayerSurfaceConfigure, _: u32) {
        if let Some(s) = self.surface(l.wl_surface()) {
            let (w, h) = c.new_size;
            s.size = (if w > 0 { w } else { s.asked.0 as u32 }, if h > 0 { h } else { s.asked.1 as u32 });
            s.configured = true;
        }
        self.dirty = true;
    }
}

impl OutputHandler for Window {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.dirty = true;
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.dirty = true;
    }
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.dirty = true;
    }
}

impl SeatHandler for Window {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seats
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(&mut self, _: &Connection, qh: &QueueHandle<Self>, seat: wl_seat::WlSeat, c: Capability) {
        if c == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seats.get_pointer(qh, &seat).ok();
            self.shape = self.pointer.as_ref().and_then(|p| Some(self.shapes.as_ref()?.get_shape_device(p, qh)));
        }
    }
    fn remove_capability(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat, c: Capability) {
        if c == Capability::Pointer {
            if let Some(s) = self.shape.take() {
                s.destroy();
            }
            if let Some(p) = self.pointer.take() {
                p.release();
            }
            self.press = None;
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl PointerHandler for Window {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for e in events {
            if self.input.as_ref().is_none_or(|s| *s.layer.wl_surface() != e.surface) {
                continue;
            }
            match e.kind {
                PointerEventKind::Enter { serial } => {
                    self.enter_serial = serial;
                    self.cursor = None;
                    self.view.mouse_since.get_or_insert_with(Instant::now);
                    self.motion(e.position);
                }
                PointerEventKind::Leave { .. } => {
                    self.view.mouse = None;
                    self.view.mouse_since = None;
                    // O arraste acabou sem o aviso de soltar.
                    if self.press.take().is_some_and(|p| p.drag.is_some()) {
                        self.save_geometry();
                    }
                    self.dirty = true;
                }
                PointerEventKind::Motion { .. } => self.motion(e.position),
                PointerEventKind::Press { button, .. } => self.press(e.position, button),
                PointerEventKind::Release { button, .. } => self.release(e.position, button),
                PointerEventKind::Axis { vertical, .. } => self.wheel(vertical.absolute as f32 * 1.6),
            }
        }
    }
}

impl ShmHandler for Window {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Window {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry
    }
    registry_handlers![OutputState, SeatState];
}

impl Dispatch<ExtBackgroundEffectManagerV1, ()> for Window {
    fn event(
        _: &mut Self,
        _: &ExtBackgroundEffectManagerV1,
        _: effect_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<ExtBackgroundEffectSurfaceV1, ()> for Window {
    fn event(
        _: &mut Self,
        _: &ExtBackgroundEffectSurfaceV1,
        _: effect_surface::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

delegate_registry!(Window);
smithay_client_toolkit::delegate_dispatch2!(Window);
