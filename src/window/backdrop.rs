//! O que está atrás da janela no Windows, para o liquid glass.
//!
//! O sistema não entrega isso a uma janela transparente, então o verso captura o
//! monitor onde está. Para não filmar a si mesmo ele sai das capturas de tela, e
//! por isso também não aparece em prints e gravações enquanto o vidro está ligado.

use super::lens::Picture;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use windows::Foundation::TypedEventHandler;
use windows::Graphics::Capture::{Direct3D11CaptureFramePool, GraphicsCaptureItem, GraphicsCaptureSession};
use windows::Graphics::DirectX::Direct3D11::IDirect3DDevice;
use windows::Graphics::DirectX::DirectXPixelFormat;
use windows::Win32::Foundation::{HMODULE, HWND, POINT, RECT};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_WARP};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::IDXGIDevice;
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, HMONITOR, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint,
};
use windows::Win32::System::WinRT::Direct3D11::{CreateDirect3D11DeviceFromDXGIDevice, IDirect3DDxgiInterfaceAccess};
use windows::Win32::System::WinRT::Graphics::Capture::IGraphicsCaptureItemInterop;
use windows::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE};
use windows::core::{Interface, Result, factory};

/// Intervalo mínimo entre leituras da tela.
const PACE: Duration = Duration::from_millis(33);
/// Sobra em volta da janela, para um arraste não mostrar a beirada da imagem.
const MARGIN: i32 = 48;

/// Imagem do fundo e onde o canto dela fica na área de trabalho.
#[derive(Clone, Debug)]
pub struct Shot {
    /// Diferente a cada imagem, mesmo entre capturas.
    pub id: u64,
    pub at: (i32, i32),
    pub picture: Arc<Picture>,
}

static SHOTS: AtomicU64 = AtomicU64::new(0);

enum Order {
    /// Onde a janela está: x, y, largura e altura em pixels.
    Place([i32; 4]),
    Frame,
    Stop,
}

pub struct Backdrop {
    hwnd: isize,
    orders: Sender<Order>,
    place: [i32; 4],
    latest: Arc<Mutex<Option<Shot>>>,
    ended: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Backdrop {
    /// Começa a capturar; `changed` é chamada quando há imagem nova ou a captura para.
    pub fn start(hwnd: HWND, place: [i32; 4], changed: impl Fn() + Send + 'static) -> Result<Self> {
        // Sem isto a janela filmaria a si mesma: se não der, não há vidro.
        // SAFETY: a janela é deste processo.
        unsafe { SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)? };
        let (orders, inbox) = channel();
        let latest = Arc::new(Mutex::new(None));
        let ended = Arc::new(AtomicBool::new(false));
        let (ready, made) = channel();
        let thread = std::thread::spawn({
            let (latest, orders, ended) = (latest.clone(), orders.clone(), ended.clone());
            move || {
                let mut place = place;
                let mut ready = Some(ready);
                // Cada volta é um monitor; `follow` termina quando a janela muda de um para outro.
                loop {
                    let monitor = match Monitor::open(place, orders.clone()) {
                        Ok(m) => m,
                        Err(e) => {
                            if let Some(r) = ready.take() {
                                let _ = r.send(Err(e));
                            }
                            break;
                        }
                    };
                    if let Some(r) = ready.take() {
                        let _ = r.send(Ok(()));
                    }
                    match monitor.follow(&inbox, &mut place, &latest, &changed) {
                        Ok(true) => {}
                        _ => break,
                    }
                }
                *latest.lock().unwrap() = None;
                ended.store(true, Relaxed);
                changed();
            }
        });
        let new = Self { hwnd: hwnd.0 as isize, orders, place, latest, ended, thread: Some(thread) };
        // Se falhar, `new` é solto aqui e devolve a janela às capturas.
        made.recv().unwrap_or_else(|_| Err(windows::core::Error::empty()))?;
        Ok(new)
    }

    pub fn place(&mut self, place: [i32; 4]) {
        if place != self.place {
            self.place = place;
            let _ = self.orders.send(Order::Place(place));
        }
    }

    pub fn shot(&self) -> Option<Shot> {
        self.latest.lock().unwrap().clone()
    }

    /// A captura terminou sozinha (o monitor saiu, a placa de vídeo reiniciou).
    pub fn ended(&self) -> bool {
        self.ended.load(Relaxed)
    }
}

impl Drop for Backdrop {
    fn drop(&mut self) {
        let _ = self.orders.send(Order::Stop);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        // SAFETY: a janela é deste processo e vive até ele sair.
        let _ = unsafe { SetWindowDisplayAffinity(HWND(self.hwnd as *mut _), WDA_NONE) };
    }
}

fn monitor_at([x, y, w, h]: [i32; 4]) -> HMONITOR {
    // SAFETY: consulta sem efeitos.
    unsafe { MonitorFromPoint(POINT { x: x + w / 2, y: y + h / 2 }, MONITOR_DEFAULTTONEAREST) }
}

/// Uma sessão de captura aberta.
struct Monitor {
    handle: HMONITOR,
    /// Área na mesma medida das janelas; a imagem pode ter outra, em telas com escalas diferentes.
    area: RECT,
    size: (i32, i32),
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    pool: Direct3D11CaptureFramePool,
    session: GraphicsCaptureSession,
    /// Última imagem do monitor: ela não chega de novo quando só a janela se move.
    screen: ID3D11Texture2D,
}

impl Drop for Monitor {
    fn drop(&mut self) {
        let _ = self.session.Close();
        let _ = self.pool.Close();
    }
}

fn device(kind: D3D_DRIVER_TYPE) -> Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    // SAFETY: as duas saídas vivem durante a chamada.
    unsafe {
        D3D11CreateDevice(
            None,
            kind,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    device.zip(context).ok_or_else(windows::core::Error::empty)
}

impl Monitor {
    fn open(place: [i32; 4], orders: Sender<Order>) -> Result<Self> {
        let handle = monitor_at(place);
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        // SAFETY: `info` vive durante a chamada; os objetos são todos desta thread.
        unsafe {
            GetMonitorInfoW(handle, &mut info).ok()?;
            let (device, context) = device(D3D_DRIVER_TYPE_HARDWARE).or_else(|_| device(D3D_DRIVER_TYPE_WARP))?;
            let item: GraphicsCaptureItem =
                factory::<GraphicsCaptureItem, IGraphicsCaptureItemInterop>()?.CreateForMonitor(handle)?;
            let size = item.Size()?;
            let winrt: IDirect3DDevice =
                CreateDirect3D11DeviceFromDXGIDevice(&device.cast::<IDXGIDevice>()?)?.cast()?;
            let pool = Direct3D11CaptureFramePool::CreateFreeThreaded(
                &winrt,
                DirectXPixelFormat::B8G8R8A8UIntNormalized,
                2,
                size,
            )?;
            let session = pool.CreateCaptureSession(&item)?;
            let screen = texture(&device, size.Width, size.Height, false)?;
            let stop = orders.clone();
            item.Closed(&TypedEventHandler::new(move |_, _| {
                let _ = stop.send(Order::Stop);
                Ok(())
            }))?;
            pool.FrameArrived(&TypedEventHandler::new(move |_, _| {
                let _ = orders.send(Order::Frame);
                Ok(())
            }))?;
            let _ = session.SetIsCursorCaptureEnabled(false);
            // Só o Windows 11 deixa tirar a borda amarela.
            let _ = session.SetIsBorderRequired(false);
            session.StartCapture()?;
            Ok(Self {
                handle,
                area: info.rcMonitor,
                size: (size.Width, size.Height),
                device,
                context,
                pool,
                session,
                screen,
            })
        }
    }

    /// Atende até a janela mudar de monitor (`true`) ou mandarem parar (`false`).
    fn follow(
        &self,
        inbox: &Receiver<Order>,
        place: &mut [i32; 4],
        latest: &Mutex<Option<Shot>>,
        changed: &impl Fn(),
    ) -> Result<bool> {
        let (mut frame, mut moved, mut filled) = (false, false, false);
        let mut last = Instant::now() - PACE;
        loop {
            let wait = if frame || moved { PACE.saturating_sub(last.elapsed()) } else { Duration::from_secs(3600) };
            match inbox.recv_timeout(wait) {
                Ok(Order::Place(p)) => {
                    *place = p;
                    if monitor_at(p) != self.handle {
                        return Ok(true);
                    }
                    moved = true;
                    continue;
                }
                Ok(Order::Frame) => {
                    frame = true;
                    continue;
                }
                Ok(Order::Stop) | Err(RecvTimeoutError::Disconnected) => return Ok(false),
                Err(RecvTimeoutError::Timeout) => {}
            }
            if frame {
                filled |= self.take()?;
            }
            (frame, moved) = (false, false);
            last = Instant::now();
            if !filled {
                continue;
            }
            let Some((at, picture)) = self.read(*place)? else { continue };
            let mut now = latest.lock().unwrap();
            // Mudou algo longe daqui: não há o que redesenhar.
            if now.as_ref().is_some_and(|s| s.at == at && *s.picture == picture) {
                continue;
            }
            *now = Some(Shot { id: SHOTS.fetch_add(1, Relaxed), at, picture: Arc::new(picture) });
            drop(now);
            changed();
        }
    }

    /// Guarda o quadro mais novo; os anteriores são descartados.
    fn take(&self) -> Result<bool> {
        let mut newest = None;
        while let Ok(f) = self.pool.TryGetNextFrame() {
            if let Some(old) = newest.replace(f) {
                old.Close()?;
            }
        }
        let Some(f) = newest else { return Ok(false) };
        let size = f.ContentSize()?;
        if (size.Width, size.Height) != self.size {
            // Trocou a resolução: quem criou a captura abre outra.
            return Err(windows::core::Error::empty());
        }
        // SAFETY: as duas texturas têm o mesmo tamanho e formato e são do mesmo dispositivo.
        unsafe {
            let from: ID3D11Texture2D = f.Surface()?.cast::<IDirect3DDxgiInterfaceAccess>()?.GetInterface()?;
            self.context.CopyResource(&self.screen, &from);
        }
        f.Close()?;
        Ok(true)
    }

    /// A imagem em volta da janela, na medida das janelas.
    fn read(&self, [x, y, w, h]: [i32; 4]) -> Result<Option<((i32, i32), Picture)>> {
        let a = self.area;
        let (left, top) = ((x - MARGIN).max(a.left), (y - MARGIN).max(a.top));
        let (right, bottom) = ((x + w + MARGIN).min(a.right), (y + h + MARGIN).min(a.bottom));
        if right <= left || bottom <= top || self.size.0 <= 0 || self.size.1 <= 0 {
            return Ok(None);
        }
        let ratio = f64::from(self.size.0) / f64::from(a.right - a.left);
        let real = |v: i32, max: i32| ((f64::from(v) * ratio).round() as i32).clamp(0, max);
        let (l, t) = (real(left - a.left, self.size.0 - 1), real(top - a.top, self.size.1 - 1));
        let (r, b) = (real(right - a.left, self.size.0).max(l + 1), real(bottom - a.top, self.size.1).max(t + 1));
        let (tw, th) = ((r - l) as usize, (b - t) as usize);
        let mut bgra = vec![0; tw * th * 4];
        // SAFETY: o pedaço cabe na textura; `pData` tem `RowPitch * th` bytes até o `Unmap`.
        unsafe {
            let copy = texture(&self.device, tw as i32, th as i32, true)?;
            let part =
                D3D11_BOX { left: l as u32, top: t as u32, front: 0, right: r as u32, bottom: b as u32, back: 1 };
            self.context.CopySubresourceRegion(&copy, 0, 0, 0, 0, &self.screen, 0, Some(&part));
            let mut map = D3D11_MAPPED_SUBRESOURCE::default();
            self.context.Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut map))?;
            for (i, line) in bgra.chunks_exact_mut(tw * 4).enumerate() {
                let from = map.pData.cast::<u8>().add(i * map.RowPitch as usize);
                line.copy_from_slice(std::slice::from_raw_parts(from, tw * 4));
            }
            self.context.Unmap(&copy, 0);
        }
        let picture = Picture { w: tw, h: th, bgra }.resized((right - left) as usize, (bottom - top) as usize);
        Ok(Some(((left, top), picture)))
    }
}

fn texture(device: &ID3D11Device, w: i32, h: i32, readable: bool) -> Result<ID3D11Texture2D> {
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_SAMPLE_DESC};
    let desc = D3D11_TEXTURE2D_DESC {
        Width: w as u32,
        Height: h as u32,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Usage: if readable { D3D11_USAGE_STAGING } else { D3D11_USAGE_DEFAULT },
        BindFlags: if readable { 0 } else { D3D11_BIND_SHADER_RESOURCE.0 as u32 },
        CPUAccessFlags: if readable { D3D11_CPU_ACCESS_READ.0 as u32 } else { 0 },
        MiscFlags: 0,
    };
    let mut out = None;
    // SAFETY: `desc` e `out` vivem durante a chamada.
    unsafe { device.CreateTexture2D(&desc, None, Some(&mut out))? };
    out.ok_or_else(windows::core::Error::empty)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::{COLORREF, HANDLE, LPARAM, LRESULT, SIZE, WPARAM};
    use windows::Win32::Graphics::Gdi::*;
    use windows::Win32::UI::WindowsAndMessaging::*;
    use windows::core::w;

    extern "system" fn plain(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
        // SAFETY: repasse ao sistema.
        unsafe { DefWindowProcW(h, m, w, l) }
    }

    /// Precisa de um Windows de verdade: uma janela rosa com faixas atrás, uma verde
    /// em camadas (como a do verso) na frente. A captura só pode ver a de trás.
    #[test]
    #[ignore = "precisa de uma área de trabalho do Windows"]
    fn vidro_real() {
        let [x, y, w, h] = [120, 120, 300, 180];
        let pump = |time: Duration| {
            let until = Instant::now() + time;
            let mut m = MSG::default();
            while Instant::now() < until {
                // SAFETY: mensagens das janelas desta thread.
                while unsafe { PeekMessageW(&mut m, None, 0, 0, PM_REMOVE) }.as_bool() {
                    unsafe { DispatchMessageW(&m) };
                }
                std::thread::sleep(Duration::from_millis(5));
            }
        };
        // SAFETY: tudo é criado e usado nesta thread.
        let front = unsafe {
            let brush = CreateSolidBrush(COLORREF(0x00_96_1e_dc)); // 0x00BBGGRR
            let class = WNDCLASSW {
                lpfnWndProc: Some(plain),
                hbrBackground: brush,
                lpszClassName: w!("verso-teste"),
                ..Default::default()
            };
            RegisterClassW(&class);
            let make = |style, x, y, w, h| {
                let name = w!("verso-teste");
                CreateWindowExW(style, name, name, WS_POPUP, x, y, w, h, None, None, None, None).unwrap()
            };
            let back = make(WS_EX_TOPMOST | WS_EX_NOACTIVATE, x - 80, y - 80, w + 160, h + 160);
            let _ = ShowWindow(back, SW_SHOWNOACTIVATE);
            pump(Duration::from_millis(300));
            let dc = GetDC(Some(back));
            let dark = CreateSolidBrush(COLORREF(0x00_30_10_10));
            for i in 0..12 {
                FillRect(dc, &RECT { left: i * 40, top: 0, right: i * 40 + 8, bottom: 400 }, dark);
            }
            ReleaseDC(Some(back), dc);

            let front = make(WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_NOACTIVATE, x, y, w, h);
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bitmap = CreateDIBSection(None, &info, DIB_RGB_COLORS, &mut bits, None::<HANDLE>, 0).unwrap();
            std::slice::from_raw_parts_mut(bits.cast::<u32>(), (w * h) as usize).fill(0xff00_ff00);
            let dc = CreateCompatibleDC(None);
            SelectObject(dc, bitmap.into());
            let blend =
                BLENDFUNCTION { SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
            UpdateLayeredWindow(
                front,
                None,
                Some(&POINT { x, y }),
                Some(&SIZE { cx: w, cy: h }),
                Some(dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .unwrap();
            let _ = ShowWindow(front, SW_SHOWNOACTIVATE);
            front
        };
        pump(Duration::from_millis(300));

        let mut b = Backdrop::start(front, [x, y, w, h], || {}).expect("a captura abre");
        let wait = |b: &Backdrop, ok: &dyn Fn(&Shot) -> bool| {
            for _ in 0..100 {
                pump(Duration::from_millis(50));
                if let Some(s) = b.shot().filter(|s| ok(s)) {
                    return s;
                }
            }
            panic!("sem imagem; terminou: {}; última: {:?}", b.ended(), b.shot().map(|s| (s.at, s.picture.w)));
        };
        let s = wait(&b, &|_| true);
        let pixel = |s: &Shot, px: i32, py: i32| {
            let i = ((py - s.at.1) as usize * s.picture.w + (px - s.at.0) as usize) * 4;
            [s.picture.bgra[i + 2], s.picture.bgra[i + 1], s.picture.bgra[i]]
        };
        assert_eq!(s.at, (x - MARGIN, y - MARGIN));
        let seen: Vec<_> = (x + 5..x + w - 5).map(|px| pixel(&s, px, y + h / 2)).collect();
        assert!(!seen.contains(&[0, 255, 0]), "filmou a própria janela");
        assert!(seen.contains(&[0xdc, 0x1e, 0x96]), "não viu a janela de trás: {:?}", &seen[..50]);

        let from = ((x - s.at.0) as f32, (y - s.at.1) as f32);
        let t = Instant::now();
        let out = super::super::lens::bend(&s.picture, from, w as u32, h as u32, 22.0, 1.0).unwrap();
        println!("lente: {:?}", t.elapsed());
        out.save_png("vidro.png").unwrap();

        b.place([x + 30, y + 10, w, h]);
        let moved = wait(&b, &|s| s.at == (x + 30 - MARGIN, y + 10 - MARGIN));
        assert!(moved.id > s.id);
    }
}
