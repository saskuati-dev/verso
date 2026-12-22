//! Ajudante que roda dentro do Wine, ao lado do Qobuz. Comandos pela entrada padrão:
//! `toggle`, `next`, `prev` (teclas de mídia), `file CAMINHO` (player-0.json) e
//! `seek N` (clique na barra de progresso, em N/100000 da música).
#![no_std]
#![no_main]
#![no_builtins]
#![allow(suspicious_runtime_symbol_definitions)]

use core::ptr::{addr_of, addr_of_mut, null, null_mut};

type Handle = *mut u8;
#[repr(C)]
struct Rect {
    l: i32,
    t: i32,
    r: i32,
    b: i32,
}

#[link(name = "user32", kind = "raw-dylib")]
unsafe extern "system" {
    fn keybd_event(vk: u8, scan: u8, flags: u32, extra: usize);
    fn EnumWindows(f: extern "system" fn(Handle, isize) -> i32, l: isize) -> i32;
    fn IsWindowVisible(h: Handle) -> i32;
    fn IsIconic(h: Handle) -> i32;
    fn GetClientRect(h: Handle, r: *mut Rect) -> i32;
    fn PostMessageW(h: Handle, m: u32, w: usize, l: isize) -> i32;
    fn GetClassNameA(h: Handle, s: *mut u8, n: i32) -> i32;
    fn FindWindowA(class: *const u8, title: *const u8) -> Handle;
    fn ShowWindow(h: Handle, c: i32) -> i32;
    fn GetWindowLongW(h: Handle, i: i32) -> i32;
    fn SetWindowLongW(h: Handle, i: i32, v: i32) -> i32;
    fn SetLayeredWindowAttributes(h: Handle, key: u32, alpha: u8, flags: u32) -> i32;
}
#[link(name = "kernel32", kind = "raw-dylib")]
unsafe extern "system" {
    fn GetStdHandle(n: u32) -> Handle;
    fn ReadFile(h: Handle, b: *mut u8, n: u32, read: *mut u32, o: *mut u8) -> i32;
    fn WriteFile(h: Handle, b: *const u8, n: u32, wrote: *mut u32, o: *mut u8) -> i32;
    fn CreateFileW(p: *const u16, access: u32, share: u32, sec: *const u8, how: u32, flags: u32, t: Handle) -> Handle;
    fn CloseHandle(h: Handle) -> i32;
    fn MultiByteToWideChar(cp: u32, f: u32, s: *const u8, n: i32, w: *mut u16, wn: i32) -> i32;
    fn Sleep(ms: u32);
    fn ExitProcess(c: u32) -> !;
}

const EXSTYLE: i32 = -20;
const LAYERED: i32 = 0x80000;
const NO_ACTIVATE_NO_TASKBAR: i32 = 0x800_0080;

static mut PATH: [u16; 1024] = [0; 1024];
static mut JSON: [u8; 1 << 20] = [0; 1 << 20];
/// Janelas do Qobuz: aberta, minimizada, na bandeja.
static mut FOUND: [Handle; 3] = [null_mut(); 3];

unsafe fn say(s: &[u8]) {
    unsafe {
        let mut n = 0;
        WriteFile(GetStdHandle(-11i32 as u32), s.as_ptr(), s.len() as u32, &mut n, null_mut());
    }
}

unsafe fn size(h: Handle) -> Option<(i32, i32)> {
    let mut r = Rect { l: 0, t: 0, r: 0, b: 0 };
    (unsafe { GetClientRect(h, &mut r) } != 0 && r.r > 600).then_some((r.r, r.b))
}

extern "system" fn look(h: Handle, _: isize) -> i32 {
    let mut name = [0u8; 32];
    unsafe {
        let n = GetClassNameA(h, name.as_mut_ptr(), 32) as usize;
        if name.get(..n) == Some(b"Chrome_WidgetWin_1") {
            let (visible, icon) = (IsWindowVisible(h) != 0, IsIconic(h) != 0);
            let slot = match (visible, icon, size(h).is_some()) {
                (true, false, true) => 0,
                (true, true, _) => 1,
                (false, i, s) if i || s => 2,
                _ => return 1,
            };
            FOUND[slot] = h;
        }
    }
    1
}

/// Horário da última posição gravada pelo Qobuz (0 se não deu para ler).
unsafe fn stamp() -> u64 {
    unsafe {
        let h = CreateFileW(addr_of!(PATH).cast(), 0x8000_0000, 7, null(), 3, 0, null_mut());
        if h as isize == -1 {
            return 0;
        }
        let buf = &mut *addr_of_mut!(JSON);
        let mut len = 0usize;
        loop {
            let mut n = 0u32;
            let room = (buf.len() - len) as u32;
            if room == 0 || ReadFile(h, buf.as_mut_ptr().add(len), room, &mut n, null_mut()) == 0 || n == 0 {
                break;
            }
            len += n as usize;
        }
        CloseHandle(h);
        let text = &buf[..len];
        let after = |t: &'static [u8], from: usize| {
            text[from..].windows(t.len()).position(|w| w == t).map(|i| from + i + t.len())
        };
        let Some(i) = after(b"\"position\":{", 0).and_then(|i| after(b"\"timestamp\":", i)) else { return 0 };
        number(&text[i..])
    }
}

fn number(s: &[u8]) -> u64 {
    s.iter().take_while(|c| c.is_ascii_digit()).fold(0u64, |n, c| n.wrapping_mul(10).wrapping_add(u64::from(c - b'0')))
}

unsafe fn click(win: Handle, at: i64) -> bool {
    unsafe {
        let Some((w, h)) = size(win) else { return false };
        // A barra tem 3 px, no topo do rodapé de 75 px, com 7,5 px de margem de cada lado.
        let x = ((750_000 + at * i64::from(w - 15) + 50_000) / 100_000) as isize;
        let p = (((h - 74) as isize) << 16) | (x & 0xffff);
        let before = stamp();
        let mut done = false;
        // O Qobuz pula na hora, mas só grava uns 0,9 s depois; repete se não gravar.
        for _ in 0..3 {
            PostMessageW(win, 0x200, 0, p);
            Sleep(30);
            PostMessageW(win, 0x201, 1, p);
            Sleep(40);
            PostMessageW(win, 0x202, 0, p);
            for _ in 0..75 {
                Sleep(20);
                let now = stamp();
                if now != 0 && now != before {
                    done = true;
                    break;
                }
            }
            if done {
                break;
            }
        }
        PostMessageW(win, 0x200, 0, (((h / 2) as isize) << 16) | 2); // tira o "mouse" da barra
        done
    }
}

unsafe fn seek(at: i64) {
    unsafe {
        FOUND = [null_mut(); 3];
        EnumWindows(look, 0);
        let [open, icon, tray] = FOUND;
        if !open.is_null() {
            say(if click(open, at) { b"ok aberta\n" } else { b"falhou aberta\n" });
            return;
        }
        let in_tray = icon.is_null();
        let win = if in_tray { tray } else { icon };
        if win.is_null() {
            say(b"sem janela\n");
            return;
        }
        // Escondida: mostra transparente e sem foco, clica e esconde de novo.
        let style = GetWindowLongW(win, EXSTYLE);
        SetWindowLongW(win, EXSTYLE, style | LAYERED | if in_tray { NO_ACTIVATE_NO_TASKBAR } else { 0 });
        SetLayeredWindowAttributes(win, 0, 0, 2);
        if in_tray {
            // Só o próprio Qobuz religa a página, e é o que o clique no ícone da bandeja faz.
            let icon = FindWindowA(b"Electron_NotifyIconHostWindow\0".as_ptr(), null());
            for id in 2..5 {
                PostMessageW(icon, 0x8001, id, 0x201);
            }
            for _ in 0..100 {
                if IsWindowVisible(win) != 0 {
                    break;
                }
                Sleep(20);
            }
        }
        if IsWindowVisible(win) == 0 || IsIconic(win) != 0 {
            ShowWindow(win, 4);
        }
        for _ in 0..40 {
            if size(win).is_some() {
                break;
            }
            Sleep(20);
        }
        Sleep(500);
        say(match (click(win, at), in_tray) {
            (true, true) => b"ok bandeja\n",
            (true, false) => b"ok minimizada\n",
            (false, true) => b"falhou bandeja\n",
            (false, false) => b"falhou minimizada\n",
        });
        Sleep(150);
        ShowWindow(win, if in_tray { 0 } else { 7 });
        Sleep(300);
        SetLayeredWindowAttributes(win, 0, 255, 2);
        SetWindowLongW(win, EXSTYLE, style);
    }
}

unsafe fn run(line: &[u8]) {
    unsafe {
        if let Some(n) = line.strip_prefix(b"seek ") {
            seek(number(n).min(100_000) as i64);
        } else if let Some(p) = line.strip_prefix(b"file ") {
            let w = addr_of_mut!(PATH).cast::<u16>();
            let n = MultiByteToWideChar(65001, 0, p.as_ptr(), p.len() as i32, w, 1023);
            *w.add(n.clamp(0, 1023) as usize) = 0;
        } else {
            let vk = match line {
                b"next" => 0xB0,
                b"prev" => 0xB1,
                b"toggle" => 0xB3,
                _ => return,
            };
            keybd_event(vk, 0, 1, 0);
            keybd_event(vk, 0, 3, 0);
        }
    }
}

#[unsafe(no_mangle)]
extern "system" fn mainCRTStartup() -> ! {
    unsafe {
        let input = GetStdHandle(-10i32 as u32);
        let mut line = [0u8; 1024];
        let mut len = 0;
        loop {
            let (mut c, mut n) = (0u8, 0u32);
            if ReadFile(input, &mut c, 1, &mut n, null_mut()) == 0 || n == 0 {
                ExitProcess(0);
            }
            match c {
                b'\n' => {
                    run(&line[..len]);
                    len = 0;
                }
                b'\r' => {}
                _ if len < line.len() => {
                    line[len] = c;
                    len += 1;
                }
                _ => {}
            }
        }
    }
}

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    unsafe { ExitProcess(1) }
}

// Sem a biblioteca C do Windows, o compilador ainda espera estas funções.
#[unsafe(no_mangle)]
unsafe extern "C" fn memcpy(d: *mut u8, s: *const u8, n: usize) -> *mut u8 {
    for i in 0..n {
        unsafe { *d.add(i) = *s.add(i) };
    }
    d
}
#[unsafe(no_mangle)]
unsafe extern "C" fn memset(d: *mut u8, v: i32, n: usize) -> *mut u8 {
    for i in 0..n {
        unsafe { *d.add(i) = v as u8 };
    }
    d
}
#[unsafe(no_mangle)]
unsafe extern "C" fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    for i in 0..n {
        let (x, y) = unsafe { (*a.add(i), *b.add(i)) };
        if x != y {
            return i32::from(x) - i32::from(y);
        }
    }
    0
}
#[unsafe(no_mangle)]
static _fltused: i32 = 0;
/// Só seria chamada ao desenrolar um pânico, e aqui pânico encerra o programa.
#[unsafe(no_mangle)]
extern "C" fn __CxxFrameHandler3() -> ! {
    unsafe { ExitProcess(1) }
}
