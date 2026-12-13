//! Wallpapers for the "nocturne" theme: graphite, an XMB wave (like the PSP menu) of silver and steel
//! threads with one thin blood-red thread, a vignette and light grain (which also removes banding on
//! dark gradients).
//!
//!     cargo run --release --example wallpaper -- [dir] [WxH ...]
//!
//! Defaults: assets\wallpapers, sizes 2560x1440 and 1080x1920.

use std::f32::consts::TAU;
use std::path::PathBuf;

#[derive(Clone, Copy)]
struct Rgb(f32, f32, f32);

impl Rgb {
    fn hex(v: u32) -> Rgb {
        Rgb(((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0)
    }
    fn lerp(self, o: Rgb, t: f32) -> Rgb {
        Rgb(self.0 + (o.0 - self.0) * t, self.1 + (o.1 - self.1) * t, self.2 + (o.2 - self.2) * t)
    }
    /// "Screen" blend: light adds up but never blows out.
    fn screen(self, o: Rgb, a: f32) -> Rgb {
        let f = |b: f32, c: f32| 1.0 - (1.0 - b) * (1.0 - c * a);
        Rgb(f(self.0, o.0), f(self.1, o.1), f(self.2, o.2))
    }
}

/// A wave ribbon: centre line, thickness and colors.
struct Ribbon {
    y: f32,
    amp: f32,
    len: f32,
    phase: f32,
    thick: f32,
    lines: usize,
    color: Rgb,
    edge: Rgb,
    alpha: f32,
}

fn hash(x: u32, y: u32) -> f32 {
    let mut h = x.wrapping_mul(0x8da6_b343) ^ y.wrapping_mul(0xd816_3841) ^ 0x5bd1_e995;
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0xffff) as f32 / 65535.0
}

fn render(w: usize, h: usize) -> Vec<u8> {
    let (wf, hf) = (w as f32, h as f32);
    let unit = hf.min(wf * 0.5625).max(1.0) / 1440.0; // scale relative to 1440p
    let top = Rgb::hex(0x0a0b0d);
    let bottom = Rgb::hex(0x121419);
    let haze = Rgb::hex(0x2a3140); // cold steel haze behind the wave
    let silver = Rgb::hex(0xd8dee6);
    let steel = Rgb::hex(0x8ea4c4);
    let white = Rgb::hex(0xffffff);
    let blood = Rgb::hex(0xb3202f);
    let portrait = h > w;
    let base = if portrait { 0.58 } else { 0.62 };
    let ribbons = [
        Ribbon { y: base, amp: 0.07, len: 1.25, phase: 0.3, thick: 0.10, lines: 22, color: silver, edge: white, alpha: 0.07 },
        Ribbon { y: base + 0.03, amp: 0.05, len: 0.9, phase: 2.2, thick: 0.07, lines: 16, color: steel, edge: silver, alpha: 0.08 },
        Ribbon { y: base - 0.04, amp: 0.06, len: 1.6, phase: 4.1, thick: 0.012, lines: 2, color: blood, edge: blood, alpha: 0.10 },
    ];
    // per-column ribbon parameters: (top, bottom) of each
    let cols: Vec<Vec<(f32, f32)>> = (0..w)
        .map(|x| {
            let u = x as f32 / wf;
            ribbons
                .iter()
                .enumerate()
                .map(|(k, r)| {
                    let a = u / r.len * TAU;
                    let mid = hf * (r.y + r.amp * (0.62 * (a + r.phase).sin() + 0.38 * (0.53 * a + 1.7 * r.phase + k as f32).sin()));
                    let th = hf * r.thick * (0.25 + 0.75 * (0.5 + 0.5 * (0.37 * a + 1.1 * r.phase).sin()));
                    (mid - th / 2.0, mid + th / 2.0)
                })
                .collect()
        })
        .collect();
    let mut out = vec![0u8; w * h * 3];
    for y in 0..h {
        let v = y as f32 / hf;
        for (x, col) in cols.iter().enumerate() {
            let u = x as f32 / wf;
            // background: vertical gradient + a wine glow slightly left of centre
            let mut c = top.lerp(bottom, v.powf(1.3));
            let (gx, gy) = ((u - 0.38) * wf / hf, v - 0.55);
            let g = (-(gx * gx * 2.2 + gy * gy * 5.0)).exp();
            c = c.screen(haze, 0.6 * g);
            // wave: threads between the top and bottom of each ribbon, bright edges, a soft glow
            let fade = (u * 5.0).min((1.0 - u) * 5.0).clamp(0.0, 1.0);
            let fade = fade * fade * (3.0 - 2.0 * fade);
            let yf = y as f32;
            for (k, r) in ribbons.iter().enumerate() {
                let (t, b) = col[k];
                let th = (b - t).max(1.0);
                // ribbon fill
                if yf > t && yf < b {
                    let q = (yf - t) / th;
                    let body = (q * std::f32::consts::PI).sin();
                    c = c.screen(r.color, r.alpha * 0.55 * body * fade);
                }
                // threads
                let lw = 0.9 * unit.max(0.6);
                for i in 0..=r.lines {
                    let q = i as f32 / r.lines as f32;
                    let ly = t + th * q + (q * 9.0 + x as f32 * 0.004 + k as f32).sin() * 3.0 * unit;
                    let d = (yf - ly).abs();
                    if d < 4.0 * lw {
                        let e = (-(d * d) / (2.0 * lw * lw)).exp();
                        let edge = i == 0 || i == r.lines;
                        let (col, a) = if edge { (r.edge, 0.55) } else { (r.color.lerp(r.edge, 0.25), 0.16) };
                        c = c.screen(col, a * e * fade);
                    }
                }
                // glow of the top edge
                let d = yf - t;
                if d.abs() < 60.0 * unit {
                    let s = 18.0 * unit;
                    c = c.screen(r.edge, 0.10 * (-(d * d) / (2.0 * s * s)).exp() * fade);
                }
            }
            // vignette
            let (vx, vy) = (u - 0.5, v - 0.5);
            let vig = 1.0 - 0.75 * ((vx * vx + vy * vy) * 1.6).min(1.0).powf(1.4);
            c = Rgb(c.0 * vig, c.1 * vig, c.2 * vig);
            // grain / dithering
            let n = (hash(x as u32, y as u32) - 0.5) * (2.2 / 255.0);
            let i = (y * w + x) * 3;
            out[i] = ((c.0 + n).clamp(0.0, 1.0) * 255.0).round() as u8;
            out[i + 1] = ((c.1 + n).clamp(0.0, 1.0) * 255.0).round() as u8;
            out[i + 2] = ((c.2 + n).clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
    out
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let dir = args
        .first()
        .filter(|a| !a.contains('x') || a.contains(['\\', '/']))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("assets").join("wallpapers"));
    let mut sizes: Vec<(usize, usize)> = args
        .iter()
        .filter_map(|a| a.split_once('x'))
        .filter_map(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
        .collect();
    if sizes.is_empty() {
        sizes = vec![(2560, 1440), (1080, 1920)];
    }
    std::fs::create_dir_all(&dir).expect("wallpaper directory");
    for (w, h) in sizes {
        let t = std::time::Instant::now();
        let px = render(w, h);
        let path = dir.join(format!("nocturne-{w}x{h}.png"));
        let f = std::io::BufWriter::new(std::fs::File::create(&path).expect("file"));
        let mut enc = png::Encoder::new(f, w as u32, h as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Best);
        enc.write_header().and_then(|mut wr| wr.write_image_data(&px)).expect("png");
        println!("{} ({:.1} s)", path.display(), t.elapsed().as_secs_f32());
    }
}
