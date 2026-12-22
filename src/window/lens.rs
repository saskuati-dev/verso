//! Lente do liquid glass onde o sistema não a oferece: recebe o que está atrás da
//! janela e devolve isso desfocado e curvado perto da borda. O desenho é o mesmo
//! do efeito do KWin, em `kwin/vidro.cpp`.

use tiny_skia::Pixmap;

/// Largura da borda curva e o quanto ela puxa a imagem para dentro, em pixels lógicos.
const BEVEL: f32 = 24.0;
const PULL: f32 = 46.0;

/// Pedaço da tela em BGRA, sem espaço entre as linhas.
#[derive(Clone, Debug, PartialEq)]
pub struct Picture {
    pub w: usize,
    pub h: usize,
    pub bgra: Vec<u8>,
}

impl Picture {
    /// A mesma imagem em outro tamanho.
    #[cfg(windows)]
    pub fn resized(self, w: usize, h: usize) -> Self {
        if (w, h) == (self.w, self.h) {
            return self;
        }
        let (kx, ky) = (self.w as f32 / w as f32, self.h as f32 / h as f32);
        let mut bgra = Vec::with_capacity(w * h * 4);
        for i in 0..w * h {
            let (x, y) = (((i % w) as f32 + 0.5) * kx, ((i / w) as f32 + 0.5) * ky);
            bgra.extend((0..4).map(|c| sample(self.w, self.h, x, y, |i| f32::from(self.bgra[i * 4 + c])) as u8));
        }
        Self { w, h, bgra }
    }
}

/// Cópia reduzida e desfocada, em RGB.
struct Soft {
    w: usize,
    h: usize,
    step: f32,
    px: Vec<[f32; 3]>,
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Os quatro vizinhos de um ponto e o peso de cada um; fora da imagem repete a beirada.
#[inline(always)]
fn around(w: usize, h: usize, x: f32, y: f32) -> [(usize, f32); 4] {
    let (x, y) = ((x - 0.5).clamp(0.0, (w - 1) as f32), (y - 0.5).clamp(0.0, (h - 1) as f32));
    let (x0, y0) = (x as usize, y as usize);
    let (x1, y1) = ((x0 + 1).min(w - 1), (y0 + 1).min(h - 1));
    let (fx, fy) = (x - x0 as f32, y - y0 as f32);
    [
        (y0 * w + x0, (1.0 - fx) * (1.0 - fy)),
        (y0 * w + x1, fx * (1.0 - fy)),
        (y1 * w + x0, (1.0 - fx) * fy),
        (y1 * w + x1, fx * fy),
    ]
}

#[inline(always)]
fn sample(w: usize, h: usize, x: f32, y: f32, at: impl Fn(usize) -> f32) -> f32 {
    let [a, b, c, d] = around(w, h, x, y);
    at(a.0) * a.1 + at(b.0) * b.1 + at(c.0) * c.1 + at(d.0) * d.1
}

fn square(x: f32) -> f32 {
    x * x
}

fn long(x: f32, y: f32) -> f32 {
    (x * x + y * y).sqrt()
}

impl Soft {
    fn new(p: &Picture, scale: f32) -> Self {
        let n = ((2.0 * scale).round() as usize).max(1);
        let (w, h) = (p.w.div_ceil(n), p.h.div_ceil(n));
        let mut px = Vec::with_capacity(w * h);
        for y in 0..h {
            for x in 0..w {
                let (mut sum, mut count) = ([0u32; 3], 0u32);
                for sy in y * n..((y + 1) * n).min(p.h) {
                    let row = (sy * p.w + x * n) * 4..(sy * p.w + ((x + 1) * n).min(p.w)) * 4;
                    for c in p.bgra[row].chunks_exact(4) {
                        sum = [sum[0] + u32::from(c[2]), sum[1] + u32::from(c[1]), sum[2] + u32::from(c[0])];
                        count += 1;
                    }
                }
                px.push(sum.map(|v| v as f32 / count as f32));
            }
        }
        let mut s = Self { w, h, step: n as f32, px };
        for _ in 0..3 {
            s.spread(1, s.w, s.h);
            s.spread(s.w, s.h, s.w);
        }
        s
    }

    /// Mistura cada ponto com os vizinhos ao longo de linhas de `len` pontos.
    fn spread(&mut self, stride: usize, len: usize, lines: usize) {
        let across = if stride == 1 { self.w } else { 1 };
        let mut line = vec![[0.0; 3]; len];
        for l in 0..lines {
            for (i, v) in line.iter_mut().enumerate() {
                *v = self.px[l * across + i * stride];
            }
            for i in 0..len {
                let pick = |d: isize| line[(i as isize + d).clamp(0, len as isize - 1) as usize];
                let near = [pick(-2), pick(-1), pick(0), pick(1), pick(2)];
                self.px[l * across + i * stride] = std::array::from_fn(|c| {
                    (near[0][c] + near[4][c] + 4.0 * (near[1][c] + near[3][c]) + 6.0 * near[2][c]) / 16.0
                });
            }
        }
    }

    /// As três cores no mesmo ponto.
    #[inline(always)]
    fn all(&self, x: f32, y: f32) -> [f32; 3] {
        let n = around(self.w, self.h, x / self.step, y / self.step).map(|(i, k)| (self.px[i], k));
        std::array::from_fn(|c| n[0].0[c] * n[0].1 + n[1].0[c] * n[1].1 + n[2].0[c] * n[2].1 + n[3].0[c] * n[3].1)
    }

    #[inline(always)]
    fn at(&self, x: f32, y: f32, c: usize) -> f32 {
        sample(self.w, self.h, x / self.step, y / self.step, |i| self.px[i][c])
    }
}

/// A placa de vidro de `w` x `h`, cujo canto fica em `from` dentro da imagem.
pub fn bend(p: &Picture, from: (f32, f32), w: u32, h: u32, radius: f32, scale: f32) -> Option<Pixmap> {
    if p.w == 0 || p.h == 0 || p.bgra.len() != p.w * p.h * 4 {
        return None;
    }
    let mut out = Pixmap::new(w, h)?;
    let soft = Soft::new(p, scale);
    let crisp = |x: f32, y: f32, c: usize| sample(p.w, p.h, x, y, |i| f32::from(p.bgra[i * 4 + 2 - c]));
    let (hw, hh) = (w as f32 / 2.0, h as f32 / 2.0);
    let r = (radius * scale).min(hw).min(hh);
    let (bevel, pull) = (BEVEL * scale, PULL * scale);
    let paint = |cx: f32, cy: f32| {
        let (x, y) = (cx - hw, cy - hh);
        let (qx, qy) = (x.abs() - hw + r, y.abs() - hh + r);
        let edge = long(qx.max(0.0), qy.max(0.0)) + qx.max(qy).min(0.0) - r;
        let t = (1.0 + edge / bevel).clamp(0.0, 1.0);
        let (gx, gy) = (from.0 + cx, from.1 + cy);
        let blurred: [f32; 3];
        let c: [f32; 3];
        if t > 0.0 {
            let (wx, wy) = (square((qx + bevel).max(0.0)), square((qy + bevel).max(0.0)));
            let size = long(wx, wy).max(0.001);
            let slope = (1.0 - (1.0 - t * t * 0.98).sqrt()) * pull;
            let (dx, dy) = (-x.signum() * wx / size * slope, -y.signum() * wy / size * slope);
            // O vermelho e o azul desviam diferente: a franja de cor do vidro.
            let place = |c: usize| {
                let k = [0.92, 1.0, 1.08][c];
                (gx + dx * k, gy + dy * k)
            };
            blurred = std::array::from_fn(|c| soft.at(place(c).0, place(c).1, c));
            let sharp = smoothstep(0.15, 0.75, t) * 0.75;
            c = std::array::from_fn(|c| {
                let (px, py) = place(c);
                blurred[c] + (crisp(px, py, c) - blurred[c]) * sharp
            });
        } else {
            blurred = soft.all(gx, gy);
            c = blurred;
        }
        let luma = |c: [f32; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
        let l = luma(c);
        // Fundo claro escurece um pouco, para a letra branca continuar legível.
        let dim = 1.0 - 0.38 * smoothstep(0.35, 0.95, luma(blurred) / 255.0);
        let [r, g, b] = c.map(|v| ((l + (v - l) * 1.25).clamp(0.0, 255.0) * dim + 0.5) as u8);
        [r, g, b, 255]
    };
    // As linhas são independentes: divide entre alguns núcleos.
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get().min(4));
    let rows = (h as usize).div_ceil(cores);
    std::thread::scope(|s| {
        for (n, part) in out.data_mut().chunks_mut(rows * w as usize * 4).enumerate() {
            let paint = &paint;
            s.spawn(move || {
                for (i, px) in part.chunks_exact_mut(4).enumerate() {
                    let (x, y) = (i % w as usize, n * rows + i / w as usize);
                    px.copy_from_slice(&paint(x as f32 + 0.5, y as f32 + 0.5));
                }
            });
        }
    });
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn picture(w: usize, h: usize, f: impl Fn(usize, usize) -> [u8; 3]) -> Picture {
        let bgra = (0..w * h).flat_map(|i| {
            let [r, g, b] = f(i % w, i / w);
            [b, g, r, 255]
        });
        Picture { w, h, bgra: bgra.collect() }
    }

    #[test]
    fn flat_background_stays_flat() {
        let p = picture(200, 120, |_, _| [40, 60, 80]);
        let out = bend(&p, (0.0, 0.0), 200, 120, 22.0, 1.0).unwrap();
        let first = out.pixels()[0];
        assert!(out.pixels().iter().all(|c| *c == first));
        assert!(first.blue() > first.green() && first.green() > first.red());
    }

    #[test]
    fn the_edge_shows_what_is_further_inside() {
        // Vermelho só entre 20 e 50 pixels da esquerda.
        let p = picture(300, 200, |x, _| if (20..50).contains(&x) { [200, 0, 0] } else { [0, 0, 60] });
        let out = bend(&p, (0.0, 0.0), 300, 200, 22.0, 1.0).unwrap();
        let red = |x: u32| out.pixel(x, 100).unwrap().red();
        assert!(red(1) > 100, "{}", red(1));
        assert!(red(100) < 10 && red(298) < 10);
    }

    #[test]
    fn bright_backgrounds_get_darker() {
        let p = picture(100, 80, |_, _| [255; 3]);
        let c = bend(&p, (0.0, 0.0), 100, 80, 22.0, 1.0).unwrap().pixel(50, 40).unwrap();
        assert!((150..170).contains(&c.red()), "{}", c.red());
    }

    #[test]
    fn survives_odd_sizes() {
        let p = picture(3, 2, |_, _| [9; 3]);
        assert!(bend(&p, (-40.0, 90.0), 120, 1, 22.0, 1.5).is_some());
        assert!(bend(&Picture { w: 4, h: 4, bgra: vec![] }, (0.0, 0.0), 10, 10, 22.0, 1.0).is_none());
    }
}
