//! Janela flutuante (Wayland, layer-shell): fica sobre as outras e não rouba o teclado.
//!
//! São duas camadas do mesmo tamanho. A de baixo é a que se vê; a de cima é
//! invisível e só recebe o mouse. Ao arrastar, a invisível fica parada — é ela
//! que o sistema considera "agarrada" — e a visível segue o cursor, inclusive
//! para outro monitor.

use super::panel::{Button, Cursor, Geometry, Panel, Screen};
use super::{Failure, only_one};
use crate::core::app::App;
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
use wayland_client::{Connection, Dispatch, QueueHandle, WEnum};
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_manager_v1::{
    self as effect_manager, ExtBackgroundEffectManagerV1,
};
use wayland_protocols::ext::background_effect::v1::client::ext_background_effect_surface_v1::{
    self as effect_surface, ExtBackgroundEffectSurfaceV1,
};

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

struct Window {
    registry: RegistryState,
    seats: SeatState,
    outputs: OutputState,
    compositor: CompositorState,
    layers: LayerShell,
    shm: Shm,
    pool: SlotPool,
    effects: Option<ExtBackgroundEffectManagerV1>,
    /// O KWin tem o efeito que entorta o fundo (pasta `kwin`).
    lens: bool,
    shapes: Option<CursorShapeManager>,
    shape: Option<WpCursorShapeDeviceV1>,
    pointer: Option<wl_pointer::WlPointer>,
    enter_serial: u32,
    cursor: Option<Cursor>,

    seen: Option<Surface>,
    /// A visível da outra tela, mantida até a nova aparecer.
    old: Option<Surface>,
    input: Option<Surface>,

    panel: Panel,
}

/// O efeito `verso_vidro` está ligado no KWin?
async fn has_lens(bus: &zbus::Connection) -> bool {
    let ask = bus.call_method(
        Some("org.kde.KWin"),
        "/Effects",
        Some("org.kde.kwin.Effects"),
        "isEffectLoaded",
        &"verso_vidro",
    );
    match tokio::time::timeout(Duration::from_secs(1), ask).await {
        Ok(Ok(m)) => m.body().deserialize().unwrap_or(false),
        _ => false,
    }
}

pub async fn run(pinned: Option<String>) -> Result<(), Failure> {
    let bus = only_one().await?;
    let lens = has_lens(&bus).await;
    let conn = Connection::connect_to_env()
        .map_err(|_| "Não achei um ambiente Wayland. No terminal, use: verso --terminal")?;
    let (globals, mut queue) = registry_queue_init(&conn)?;
    let qh = queue.handle();
    let layers = LayerShell::bind(&globals, &qh).map_err(
        |_| "Este ambiente não permite janelas flutuantes de aplicativos (falta layer-shell). Use: verso --terminal",
    )?;
    let shm = Shm::bind(&globals, &qh)?;
    let (app, mut events) = App::new(super::BEHIND, pinned)?;
    let mut win = Window {
        registry: RegistryState::new(&globals),
        seats: SeatState::new(&globals, &qh),
        outputs: OutputState::new(&globals, &qh),
        compositor: CompositorState::bind(&globals, &qh)?,
        pool: SlotPool::new(512 * 512 * 4, &shm)?,
        layers,
        shm,
        effects: globals.bind(&qh, 1..=1, ()).ok(),
        lens,
        shapes: CursorShapeManager::bind(&globals, &qh).ok(),
        shape: None,
        pointer: None,
        enter_serial: 0,
        cursor: None,
        seen: None,
        old: None,
        input: None,
        panel: Panel::new(app)?,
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
        if win.panel.quit {
            return Ok(());
        }
        match queue.flush() {
            Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            r => r?,
        }
        let Some(guard) = queue.prepare_read() else { continue };
        let wake = win.panel.wake.unwrap_or_else(|| Instant::now() + Duration::from_secs(60));
        tokio::select! {
            ready = fd.readable() => {
                let mut ready = ready?;
                match guard.read() {
                    Err(WaylandError::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => ready.clear_ready(),
                    r => drop(r?),
                }
            }
            Some(e) = events.recv() => {
                win.panel.app.on_event(e);
                win.panel.dirty = true;
            }
            u = win.panel.app.next_lyrics() => {
                win.panel.app.on_lyrics(u);
                win.panel.dirty = true;
            }
            _ = tokio::time::sleep_until(wake.into()) => {
                win.panel.wake = None;
                win.panel.dirty = true;
            }
            _ = tokio::signal::ctrl_c() => return Ok(()),
            _ = term.recv() => return Ok(()),
        }
    }
}

impl Window {
    /// Atualiza a lista de monitores e devolve o escolhido.
    fn screens(&mut self) -> Option<(wl_output::WlOutput, Screen)> {
        let screen = |o: &wl_output::WlOutput| {
            let i = self.outputs.info(o);
            let (x, y) = i.as_ref().and_then(|i| i.logical_position).unwrap_or((0, 0));
            let (w, h) = i.as_ref().and_then(|i| i.logical_size).unwrap_or((1920, 1080));
            Screen { name: i.and_then(|i| i.name).unwrap_or_default(), x, y, w, h }
        };
        self.panel.screens = self.outputs.outputs().map(|o| screen(&o)).collect();
        let at = self.panel.chosen()?;
        Some((self.outputs.outputs().nth(at)?, self.panel.screens[at].clone()))
    }

    fn layer(&self) -> Layer {
        if self.panel.app.settings.now.janela.sempre_visivel { Layer::Overlay } else { Layer::Bottom }
    }

    fn open(
        &self,
        qh: &QueueHandle<Self>,
        output: &wl_output::WlOutput,
        g: Geometry,
        visible: bool,
    ) -> Result<Surface, Failure> {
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
        self.panel.tick();
        if !self.panel.dirty {
            return Ok(());
        }
        let Some((output, screen)) = self.screens() else { return Ok(()) };
        let g = self.panel.fitted(&screen);
        if self.seen.as_ref().is_none_or(|s| s.output != output) {
            let new = self.open(qh, &output, g, true)?;
            self.old = self.seen.take().filter(|s| s.drawn.is_some()).or(self.old.take());
            self.seen = Some(new);
        }
        let dragging = self.panel.dragging();
        if !dragging && self.input.as_ref().is_none_or(|s| s.output != output) {
            self.panel.forget_press();
            self.input = Some(self.open(qh, &output, g, false)?);
        }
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
        let set = &self.panel.app.settings.now.janela;
        let (w, h) = s.size;
        if let Some(e) = &s.effect {
            let region = Region::new(&self.compositor)?;
            if set.liquid_glass && self.lens {
                // Fora da janela o desfoque comum não faz nada; para o efeito
                // `verso_vidro` é o sinal de agir, com o raio dos cantos.
                let r = set.raio() as i32;
                region.add(-r, -r, r, r);
            } else if set.fosco() {
                blur_area(&region, w as i32, h as i32, set.raio() as i32);
            }
            e.set_blur_region(Some(region.wl_region()));
        }
        let image = self.panel.draw(w, h, s.scale as f32);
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
        Ok(())
    }

    fn point_cursor(&mut self, at: (f64, f64)) {
        let cursor = self.panel.cursor(at);
        if self.panel.dragging() || self.cursor == Some(cursor) {
            return;
        }
        if let Some(d) = &self.shape {
            let shape = match cursor {
                Cursor::Default => Shape::Default,
                Cursor::Pointer => Shape::Pointer,
                Cursor::Horizontal => Shape::EwResize,
                Cursor::Vertical => Shape::NsResize,
                Cursor::Down => Shape::NwseResize,
                Cursor::Up => Shape::NeswResize,
            };
            d.set_shape(self.enter_serial, shape);
            self.cursor = Some(cursor);
        }
    }

    fn surface(&mut self, s: &WlSurface) -> Option<&mut Surface> {
        [&mut self.seen, &mut self.input, &mut self.old].into_iter().flatten().find(|x| x.layer.wl_surface() == s)
    }
}

/// Códigos do Linux para os botões do mouse.
fn button(code: u32) -> Option<Button> {
    match code {
        0x110 => Some(Button::Left),
        0x111 => Some(Button::Right),
        0x112 => Some(Button::Middle),
        _ => None,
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
        self.panel.dirty = true;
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
        self.panel.forget_press();
        self.panel.dirty = true;
    }

    fn configure(&mut self, _: &Connection, _: &QueueHandle<Self>, l: &LayerSurface, c: LayerSurfaceConfigure, _: u32) {
        if let Some(s) = self.surface(l.wl_surface()) {
            let (w, h) = c.new_size;
            s.size = (if w > 0 { w } else { s.asked.0 as u32 }, if h > 0 { h } else { s.asked.1 as u32 });
            s.configured = true;
        }
        self.panel.dirty = true;
    }
}

impl OutputHandler for Window {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.outputs
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.panel.dirty = true;
    }
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.panel.dirty = true;
    }
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {
        self.panel.dirty = true;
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
            self.panel.forget_press();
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
                    self.panel.motion(e.position);
                    self.point_cursor(e.position);
                }
                PointerEventKind::Leave { .. } => self.panel.leave(),
                PointerEventKind::Motion { .. } => {
                    self.panel.motion(e.position);
                    self.point_cursor(e.position);
                }
                PointerEventKind::Press { button: b, .. } => {
                    if let Some(b) = button(b) {
                        self.panel.press(e.position, b);
                    }
                }
                PointerEventKind::Release { button: b, .. } => {
                    if let Some(b) = button(b) {
                        self.panel.release(e.position, b);
                    }
                }
                PointerEventKind::Axis { vertical, .. } => self.panel.wheel(vertical.absolute as f32 * 1.6),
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
        window: &mut Self,
        _: &ExtBackgroundEffectManagerV1,
        event: effect_manager::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        // Chega ao abrir e quando o desfoque é ligado ou desligado no sistema.
        if let effect_manager::Event::Capabilities { flags: WEnum::Value(c) } = event {
            window.panel.view.blur = c.contains(effect_manager::Capability::Blur);
            window.panel.dirty = true;
        }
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
