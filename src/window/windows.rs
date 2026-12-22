//! Windows: janela em camadas, sem moldura, desenhada ponto a ponto com transparência.
//!
//! Uma thread só cuida das mensagens do sistema e as repassa; o resto fica no
//! laço assíncrono, junto com o player e a letra.

use super::Failure;
use super::backdrop::Backdrop;
use super::panel::{Button, Cursor, Panel, Screen};
use crate::core::app::App;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU8, Ordering::Relaxed};
use std::time::{Duration, Instant};
use tokio::sync::mpsc;
use windows::Win32::Foundation::{
    COLORREF, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM,
};
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR,
    MONITORINFO, MONITORINFOEXW, SelectObject,
};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForSystem;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    ReleaseCapture, SetCapture, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent,
};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, w};

/// Intervalo mínimo entre quadros.
const FRAME: Duration = Duration::from_millis(15);

enum Input {
    Move(i32, i32),
    Leave,
    /// O sistema tirou o mouse da janela no meio de um arraste.
    Lost,
    Down(Button, i32, i32),
    Up(Button, i32, i32),
    Wheel(f32),
    Screens,
    /// Há uma imagem nova do que está atrás, ou a captura parou.
    Behind,
    Close,
}

static INPUT: OnceLock<mpsc::UnboundedSender<Input>> = OnceLock::new();
static CURSOR: AtomicU8 = AtomicU8::new(Cursor::Default as u8);

/// Onde o mouse estava quando a mensagem atual foi criada.
fn mouse_position() -> (i32, i32) {
    // SAFETY: consulta sem efeitos.
    let p = unsafe { GetMessagePos() };
    (i32::from(p as u16 as i16), i32::from((p >> 16) as u16 as i16))
}

extern "system" fn on_message(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let send = |i: Input| {
        if let Some(tx) = INPUT.get() {
            let _ = tx.send(i);
        }
    };
    let (x, y) = mouse_position();
    let button = match msg {
        WM_LBUTTONDOWN | WM_LBUTTONUP => Button::Left,
        WM_RBUTTONDOWN | WM_RBUTTONUP => Button::Right,
        _ => Button::Middle,
    };
    // SAFETY: chamadas simples do sistema, na thread dona da janela.
    unsafe {
        match msg {
            WM_MOUSEMOVE => {
                let mut t = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut t);
                send(Input::Move(x, y));
            }
            WM_MOUSELEAVE => send(Input::Leave),
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                SetCapture(hwnd);
                send(Input::Down(button, x, y));
            }
            WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
                send(Input::Up(button, x, y));
                let _ = ReleaseCapture();
            }
            WM_MOUSEWHEEL => send(Input::Wheel(f32::from((wp.0 >> 16) as u16 as i16) / -120.0)),
            WM_DISPLAYCHANGE | WM_SETTINGCHANGE => send(Input::Screens),
            // Também chega depois de soltar; aí já não há nada apertado.
            WM_CAPTURECHANGED => send(Input::Lost),
            WM_CLOSE => send(Input::Close),
            WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
            WM_SETCURSOR => {
                let id = match CURSOR.load(Relaxed) {
                    c if c == Cursor::Pointer as u8 => IDC_HAND,
                    c if c == Cursor::Horizontal as u8 => IDC_SIZEWE,
                    c if c == Cursor::Vertical as u8 => IDC_SIZENS,
                    c if c == Cursor::Down as u8 => IDC_SIZENWSE,
                    c if c == Cursor::Up as u8 => IDC_SIZENESW,
                    _ => IDC_ARROW,
                };
                if let Ok(c) = LoadCursorW(None, id) {
                    SetCursor(Some(c));
                }
                return LRESULT(1);
            }
            _ => return DefWindowProcW(hwnd, msg, wp, lp),
        }
    }
    LRESULT(0)
}

/// Cria a janela na thread atual e atende as mensagens dela até o programa sair.
fn serve(ready: std::sync::mpsc::Sender<windows::core::Result<isize>>) {
    // SAFETY: a classe e a janela são criadas e usadas nesta mesma thread.
    unsafe {
        let create = || {
            let module = GetModuleHandleW(None)?;
            let class = WNDCLASSW {
                lpfnWndProc: Some(on_message),
                hInstance: module.into(),
                lpszClassName: w!("verso"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let style = WS_EX_LAYERED | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST;
            CreateWindowExW(
                style,
                w!("verso"),
                w!("Verso"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(module.into()),
                None,
            )
        };
        let made = create();
        let ok = made.is_ok();
        let _ = ready.send(made.map(|h| h.0 as isize));
        let mut m = MSG::default();
        while ok && GetMessageW(&mut m, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&m);
            DispatchMessageW(&m);
        }
    }
}

extern "system" fn add_monitor(m: HMONITOR, _: HDC, _: *mut RECT, out: LPARAM) -> BOOL {
    let mut i = MONITORINFOEXW::default();
    i.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
    // SAFETY: `out` é o vetor passado por `screens`, vivo durante a enumeração.
    unsafe {
        if GetMonitorInfoW(m, (&raw mut i).cast::<MONITORINFO>()).as_bool() {
            let name = String::from_utf16_lossy(&i.szDevice);
            let name = name.trim_end_matches('\0').trim_start_matches(r"\\.\").to_string();
            (*(out.0 as *mut Vec<(String, RECT)>)).push((name, i.monitorInfo.rcWork));
        }
    }
    true.into()
}

/// Área útil (sem a barra de tarefas) de cada monitor, em pixels lógicos.
fn screens(scale: f64) -> Vec<Screen> {
    let mut list: Vec<(String, RECT)> = vec![];
    // SAFETY: `list` vive mais que a chamada, que é síncrona.
    let _ = unsafe { EnumDisplayMonitors(None, None, Some(add_monitor), LPARAM(&raw mut list as isize)) };
    let v = |p: i32| (f64::from(p) / scale).round() as i32;
    list.into_iter()
        .map(|(name, r)| Screen { name, x: v(r.left), y: v(r.top), w: v(r.right - r.left), h: v(r.bottom - r.top) })
        .collect()
}

struct Window {
    hwnd: HWND,
    scale: f64,
    /// Canto superior esquerdo, lógico: o atual e o de quando o botão foi apertado.
    at: (f64, f64),
    held: (f64, f64),
    top: Option<bool>,
    shown: bool,
    behind: Behind,
    /// Já avisou que a janela sai dos prints.
    told: bool,
}

/// Captura do fundo para o liquid glass.
enum Behind {
    Off,
    On(Backdrop),
    /// O sistema não deixou: fica o vidro sem lente, até religarem a opção ou mudarem as telas.
    Refused,
}

impl Window {
    /// Liga, move ou desliga a captura conforme os ajustes, e entrega a imagem ao desenho.
    fn look_behind(&mut self, p: &mut Panel, pos: POINT, (w, h): (i32, i32)) {
        let place = [pos.x, pos.y, w, h];
        if !p.app.settings.now.janela.liquid_glass {
            self.behind = Behind::Off;
        } else if matches!(self.behind, Behind::Off) {
            let changed = || {
                if let Some(tx) = INPUT.get() {
                    let _ = tx.send(Input::Behind);
                }
            };
            self.behind = Backdrop::start(self.hwnd, place, changed).map_or(Behind::Refused, Behind::On);
            // Ao abrir já ligado, quem ligou já sabe.
            if self.shown && !self.told && matches!(self.behind, Behind::On(_)) {
                self.told = true;
                p.app.say("Com o vidro, o verso não aparece em prints e gravações");
            }
        }
        if let Behind::On(b) = &mut self.behind {
            b.place(place);
        }
        let shot = match &self.behind {
            Behind::On(b) => b.shot(),
            _ => None,
        };
        p.view.blur = shot.is_some();
        p.view.behind = shot.map(|s| {
            let at = (pos.x - s.at.0, pos.y - s.at.1);
            (s, at)
        });
    }

    fn local(&self, p: &Panel, (x, y): (i32, i32)) -> (f64, f64) {
        let from = if p.pressed() { self.held } else { self.at };
        (f64::from(x) / self.scale - from.0, f64::from(y) / self.scale - from.1)
    }

    /// Cursor em relação à janela como ela está agora.
    fn now(&self, p: &Panel, (x, y): (i32, i32)) -> (f64, f64) {
        let at = p.chosen().map_or(self.at, |i| p.corner(&p.screens[i]));
        (f64::from(x) / self.scale - at.0, f64::from(y) / self.scale - at.1)
    }

    fn draw(&mut self, p: &mut Panel) -> windows::core::Result<()> {
        let Some(s) = p.chosen().map(|i| p.screens[i].clone()) else { return Ok(()) };
        let g = p.fitted(&s);
        self.at = p.corner(&s);
        let pos = POINT { x: (self.at.0 * self.scale).round() as i32, y: (self.at.1 * self.scale).round() as i32 };
        let real = |v: i32| (f64::from(v) * self.scale).round() as i32;
        self.look_behind(p, pos, (real(g.w), real(g.h)));
        let image = p.draw(g.w as u32, g.h as u32, self.scale as f32);
        let (w, h) = (image.width() as i32, image.height() as i32);

        // SAFETY: `bits` aponta para w*h pixels de 4 bytes enquanto `bitmap` existir.
        unsafe {
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h, // de cima para baixo
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None::<HANDLE>, 0)?;
            let canvas = std::slice::from_raw_parts_mut(bits.cast::<u8>(), (w * h * 4) as usize);
            for (d, s) in canvas.chunks_exact_mut(4).zip(image.data().chunks_exact(4)) {
                d.copy_from_slice(&[s[2], s[1], s[0], s[3]]);
            }
            let dc = CreateCompatibleDC(None);
            let old = SelectObject(dc, bitmap.into());
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let size = SIZE { cx: w, cy: h };
            let from = POINT::default();
            let r = UpdateLayeredWindow(
                self.hwnd,
                None,
                Some(&pos),
                Some(&size),
                Some(dc),
                Some(&from),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(dc, old);
            let _ = DeleteDC(dc);
            let _ = DeleteObject(bitmap.into());
            r?;

            let top = p.app.settings.now.janela.sempre_visivel;
            if self.top != Some(top) {
                let after = if top { HWND_TOPMOST } else { HWND_BOTTOM };
                if !top {
                    let _ = SetWindowPos(self.hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, KEEP);
                }
                let _ = SetWindowPos(self.hwnd, Some(after), 0, 0, 0, 0, KEEP);
                self.top = Some(top);
            }
            if !self.shown {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
                self.shown = true;
            }
        }
        Ok(())
    }
}

const KEEP: SET_WINDOW_POS_FLAGS = SET_WINDOW_POS_FLAGS(SWP_NOMOVE.0 | SWP_NOSIZE.0 | SWP_NOACTIVATE.0);

/// Pede ao sistema relógios mais finos só enquanto há animação.
fn smooth(on: bool, now: &mut bool) {
    if on != *now {
        // SAFETY: cada `Begin` tem o seu `End` com o mesmo valor.
        unsafe { if on { timeBeginPeriod(1) } else { timeEndPeriod(1) } };
        *now = on;
    }
}

pub async fn run(pinned: Option<String>) -> Result<(), Failure> {
    // SAFETY: o nome é constante; o mutex fica aberto até o programa sair.
    let _one = unsafe {
        let m = CreateMutexW(None, false, w!("verso-janela"))?;
        if GetLastError() == ERROR_ALREADY_EXISTS {
            return Err("A janela do verso já está aberta.".into());
        }
        m
    };
    let (tx, mut input) = mpsc::unbounded_channel();
    let _ = INPUT.set(tx);
    let (ready, made) = std::sync::mpsc::channel();
    std::thread::spawn(move || serve(ready));
    let hwnd = HWND(made.recv()?? as *mut _);
    // SAFETY: consulta sem efeitos.
    let scale = f64::from(unsafe { GetDpiForSystem() }.max(96)) / 96.0;

    let (app, mut events) = App::new(super::BEHIND, pinned)?;
    let mut p = Panel::new(app)?;
    p.screens = screens(scale);
    let mut win = Window {
        hwnd,
        scale,
        at: (0.0, 0.0),
        held: (0.0, 0.0),
        top: None,
        shown: false,
        behind: Behind::Off,
        told: false,
    };
    let mut last = Instant::now() - FRAME;
    let mut fine = false;
    loop {
        p.tick();
        if p.dirty && last.elapsed() >= FRAME {
            last = Instant::now();
            win.draw(&mut p)?;
        }
        if p.quit {
            smooth(false, &mut fine);
            return Ok(());
        }
        smooth(p.dirty, &mut fine);
        let wake = if p.dirty { Some(last + FRAME) } else { p.wake };
        let wake = wake.unwrap_or_else(|| Instant::now() + Duration::from_secs(60));
        tokio::select! {
            Some(i) = input.recv() => match i {
                Input::Move(x, y) => {
                    let at = win.local(&p, (x, y));
                    p.motion(at);
                    if !p.pressed() {
                        CURSOR.store(p.cursor(at) as u8, Relaxed);
                    }
                }
                // Com um botão apertado o mouse continua sendo da janela.
                Input::Leave if p.pressed() => {}
                Input::Leave => p.leave(),
                Input::Lost if p.pressed() => p.leave(),
                Input::Lost => {}
                Input::Down(b, x, y) => {
                    let at = win.local(&p, (x, y));
                    if !p.pressed() {
                        win.held = win.at;
                    }
                    p.press(at, b);
                }
                Input::Up(b, x, y) => {
                    let at = win.local(&p, (x, y));
                    p.release(at, b);
                    // Soltou fora da janela: o aviso de saída já passou.
                    let g = p.geometry();
                    let (x, y) = win.now(&p, (x, y));
                    if x < 0.0 || y < 0.0 || x >= f64::from(g.w) || y >= f64::from(g.h) {
                        p.leave();
                    }
                }
                Input::Wheel(steps) => p.wheel(steps * 28.0),
                Input::Screens => {
                    p.screens = screens(scale);
                    // As telas mudaram: a captura recomeça.
                    win.behind = Behind::Off;
                    p.dirty = true;
                }
                Input::Behind => {
                    if matches!(&win.behind, Behind::On(b) if b.ended()) {
                        win.behind = Behind::Refused;
                    }
                    p.dirty = true;
                }
                Input::Close => p.quit = true,
            },
            Some(e) = events.recv() => {
                p.app.on_event(e);
                p.dirty = true;
            }
            u = p.app.next_lyrics() => {
                p.app.on_lyrics(u);
                p.dirty = true;
            }
            _ = tokio::time::sleep_until(wake.into()) => {
                p.wake = None;
                p.dirty = true;
            }
            _ = tokio::signal::ctrl_c() => p.quit = true,
        }
    }
}

/// Mostra um erro a quem não tem um terminal aberto.
pub fn complain(m: &str) {
    // SAFETY: os textos vivem até a caixa fechar.
    unsafe { MessageBoxW(None, &windows::core::HSTRING::from(m), w!("Verso"), MB_ICONERROR) };
}
