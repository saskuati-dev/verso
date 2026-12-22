//! Cor de destaque tirada da capa, com verificação de contraste (WCAG AA).

use image::RgbImage;

pub type Rgb = [u8; 3];
pub const DEFAULT: Rgb = [156, 197, 161];
const MIN_CONTRAST: f64 = 4.5;

/// `#rrggbb`
pub fn parse(s: &str) -> Option<Rgb> {
    let h = s.strip_prefix('#').filter(|h| h.len() == 6 && h.is_ascii())?;
    let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).ok();
    Some([b(0)?, b(2)?, b(4)?])
}

fn luminance(c: Rgb) -> f64 {
    let f = |v: u8| {
        let v = f64::from(v) / 255.0;
        if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) }
    };
    0.2126 * f(c[0]) + 0.7152 * f(c[1]) + 0.0722 * f(c[2])
}

pub fn contrast(a: Rgb, b: Rgb) -> f64 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

fn to_hsl(c: [f64; 3]) -> (f64, f64, f64) {
    let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
    let (l, d) = ((max + min) / 2.0, max - min);
    if d < 1e-9 {
        return (0.0, 0.0, l);
    }
    let s = if l > 0.5 { d / (2.0 - max - min) } else { d / (max + min) };
    let h = if max == c[0] {
        ((c[1] - c[2]) / d).rem_euclid(6.0)
    } else if max == c[1] {
        (c[2] - c[0]) / d + 2.0
    } else {
        (c[0] - c[1]) / d + 4.0
    };
    (h / 6.0, s, l)
}

fn from_hsl(h: f64, s: f64, l: f64) -> Rgb {
    let a = s * l.min(1.0 - l);
    [0.0, 8.0, 4.0].map(|n| {
        let k = (n + h * 12.0) % 12.0;
        ((l - a * (k - 3.0).min(9.0 - k).clamp(-1.0, 1.0)) * 255.0).round() as u8
    })
}

/// Cor mais marcante, suavizada e clareada até ficar legível sobre `bg` (escuro).
pub fn accent(img: &RgbImage, bg: Rgb) -> Rgb {
    let mut bins = [[0.0f64; 4]; 24];
    let mut colored = 0u32;
    for p in img.pixels() {
        let c = p.0.map(|v| f64::from(v) / 255.0);
        let (max, min) = (c[0].max(c[1]).max(c[2]), c[0].min(c[1]).min(c[2]));
        let s = if max > 0.0 { (max - min) / max } else { 0.0 };
        if s > 0.22 && max > 0.18 {
            let b = &mut bins[(to_hsl(c).0 * 24.0) as usize % 24];
            let w = s * max;
            colored += 1;
            b[0] += w;
            for i in 0..3 {
                b[i + 1] += w * c[i];
            }
        }
    }
    let (h, s, l) = if f64::from(colored) < f64::from(img.width() * img.height()) * 0.03 {
        to_hsl(DEFAULT.map(|v| f64::from(v) / 255.0))
    } else {
        let b = bins.iter().max_by(|a, b| a[0].total_cmp(&b[0])).unwrap();
        let (h, s, l) = to_hsl([b[1] / b[0], b[2] / b[0], b[3] / b[0]]);
        (h, s.clamp(0.40, 0.62), l.max(0.55))
    };
    let mut l = l;
    while l < 0.95 && contrast(from_hsl(h, s, l), bg) < MIN_CONTRAST {
        l += 0.01;
    }
    from_hsl(h, s, l)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn always_readable() {
        for c in [
            [8, 14, 60],
            [200, 10, 20],
            [50, 10, 70],
            [250, 220, 20],
            [60, 35, 15],
            [128, 128, 128],
            [0, 0, 0],
            [255, 255, 255],
            [0, 255, 40],
        ] {
            let img = RgbImage::from_pixel(16, 16, image::Rgb(c));
            for bg in [[0, 0, 0], [51, 51, 51], [89, 89, 89]] {
                let a = accent(&img, bg);
                assert!(contrast(a, bg) >= 4.5, "{c:?} sobre {bg:?}: {a:?}");
            }
        }
    }

    #[test]
    fn keeps_the_hue() {
        let red = accent(&RgbImage::from_pixel(16, 16, image::Rgb([200, 10, 20])), [0, 0, 0]);
        assert!(red[0] > red[1] && red[0] > red[2]);
        assert_eq!(accent(&RgbImage::from_pixel(16, 16, image::Rgb([90, 90, 90])), [0, 0, 0]), DEFAULT);
    }
}
