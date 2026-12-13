//! Прикраси панелей для тем: XMB-хвиля (стрічки, як у меню PSP), рамка з «коштовностями»
//! (подвійна лінія з ромбами в кутах — готичні меню старих JRPG) і римські цифри.
//!
//! Стилі задаються в секціях тем: `wave = { … }`, `frame = { … }` у `[bar]` і `[launcher]`.

use serde::Deserialize;

use super::gfx::{Canvas, Color, Paint, RectF};
use crate::theme::{ColorRef, Theme};

/// Стрічки XMB-хвилі всередині панелі.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Wave {
    /// Заливка стрічки (найщільніша посередині панелі, до країв згасає).
    pub color: ColorRef,
    /// Світла кромка стрічки.
    pub edge: ColorRef,
    pub edge_width: f32,
    /// Скільки стрічок.
    pub count: u32,
    /// Розмах коливань, частка висоти панелі.
    pub amplitude: f32,
    /// Довжина хвилі, px при 100%.
    pub length: f32,
    /// Найбільша товщина стрічки, частка висоти.
    pub thickness: f32,
    /// Де середня лінія, частка висоти (0 — верх, 1 — низ).
    pub y: f32,
    /// Зсув фази (щоб різні панелі мали різний малюнок).
    pub phase: f32,
}

impl Default for Wave {
    fn default() -> Wave {
        Wave {
            color: ColorRef::new("accent@0.10"),
            edge: ColorRef::new("accent@0.35"),
            edge_width: 1.0,
            count: 3,
            amplitude: 0.22,
            length: 900.0,
            thickness: 0.3,
            y: 0.55,
            phase: 0.0,
        }
    }
}

/// Рамка всередині панелі: тонка лінія з відступом, ромби в кутах і «коштовність» посередині.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default)]
pub struct Frame {
    /// Колір ліній і обведення ромбів.
    pub color: ColorRef,
    /// Заливка ромбів.
    pub jewel: ColorRef,
    /// Відступ рамки від краю панелі, px при 100%.
    pub inset: f32,
    pub width: f32,
    /// Пів-діагональ кутового ромба; 0 — без ромбів.
    pub corner: f32,
    /// Пів-діагональ ромба посередині верхнього й нижнього краю; 0 — без нього.
    pub center: f32,
    /// Довжина «вусів» обабіч центрального ромба.
    pub flourish: f32,
    /// Малювати саму лінію рамки (false — лише ромби).
    pub line: bool,
    /// Лише верхній центральний ромб (для низьких панелей, як бар).
    pub center_top_only: bool,
}

impl Default for Frame {
    fn default() -> Frame {
        Frame {
            color: ColorRef::new("accent2@0.55"),
            jewel: ColorRef::new("accent"),
            inset: 4.0,
            width: 1.0,
            corner: 3.5,
            center: 4.5,
            flourish: 26.0,
            line: true,
            center_top_only: false,
        }
    }
}

/// Хвиля з розв'язаними кольорами теми.
#[derive(Debug, Clone, Copy)]
pub struct WaveR {
    pub w: WaveNums,
    pub fill: Color,
    pub edge: Color,
}

/// Числові параметри хвилі (без кольорів).
#[derive(Debug, Clone, Copy)]
pub struct WaveNums {
    edge_width: f32,
    count: u32,
    amplitude: f32,
    length: f32,
    thickness: f32,
    y: f32,
    phase: f32,
}

impl Wave {
    pub fn resolve(&self, t: &Theme) -> WaveR {
        WaveR {
            w: WaveNums {
                edge_width: self.edge_width,
                count: self.count.min(12),
                amplitude: self.amplitude,
                length: self.length,
                thickness: self.thickness,
                y: self.y,
                phase: self.phase,
            },
            fill: t.resolve(&self.color).into(),
            edge: t.resolve(&self.edge).into(),
        }
    }
}

/// Рамка з розв'язаними кольорами теми.
#[derive(Debug, Clone, Copy)]
pub struct FrameR {
    pub color: Color,
    pub jewel: Color,
    inset: f32,
    width: f32,
    corner: f32,
    center: f32,
    flourish: f32,
    line: bool,
    center_top_only: bool,
}

impl Frame {
    pub fn resolve(&self, t: &Theme) -> FrameR {
        FrameR {
            color: t.resolve(&self.color).into(),
            jewel: t.resolve(&self.jewel).into(),
            inset: self.inset,
            width: self.width,
            corner: self.corner,
            center: self.center,
            flourish: self.flourish,
            line: self.line,
            center_top_only: self.center_top_only,
        }
    }
}

/// Хвиля в межах `r` (викликати з кліпом на панель). `s` — масштаб монітора.
pub fn wave(c: &mut Canvas, wr: &WaveR, r: RectF, s: f32) {
    let w = &wr.w;
    if w.count == 0 || r.w < 4.0 || r.h < 4.0 {
        return;
    }
    let (fill, edge) = (wr.fill, wr.edge);
    let fade = |col: Color| [(0.0, col.alpha(0.0)), (0.22, col), (0.78, col), (1.0, col.alpha(0.0))];
    let step = (3.0 * s).max(2.0);
    let n = (r.w / step).ceil() as usize + 1;
    for k in 0..w.count {
        let kf = k as f32;
        let ph = w.phase + kf * 1.9;
        let wl = (w.length * s * (1.0 + 0.27 * kf)).max(40.0);
        let mut top = Vec::with_capacity(n);
        let mut bot = Vec::with_capacity(n);
        for i in 0..n {
            let x = (r.x + i as f32 * step).min(r.right());
            let a = (x - r.x) / wl * std::f32::consts::TAU;
            let mid = r.y + r.h * (w.y + w.amplitude * (0.65 * (a + ph).sin() + 0.35 * (0.47 * a + 2.1 * ph + kf).sin()));
            let th = r.h * w.thickness * (0.12 + 0.88 * (0.5 + 0.5 * (0.31 * a + 1.3 * ph + 0.9 * kf).sin()));
            top.push((x, mid - th / 2.0));
            bot.push((x, mid + th / 2.0));
        }
        let mut band = top.clone();
        band.extend(bot.iter().rev());
        let f = fade(fill.alpha(1.0 - 0.25 * kf / w.count as f32));
        c.polygon(&band, Some(Paint::HGrad(&f)), None);
        if w.edge_width > 0.0 && edge.3 > 0.0 {
            let e = fade(edge);
            c.polyline(&top, w.edge_width * s, Paint::HGrad(&e));
            let e2 = fade(edge.alpha(0.45));
            c.polyline(&bot, w.edge_width * s * 0.7, Paint::HGrad(&e2));
        }
    }
}

/// Ромб з центром (x, y) і пів-діагоналлю d.
fn diamond(c: &mut Canvas, x: f32, y: f32, d: f32, fill: Color, stroke: Color, sw: f32) {
    c.polygon(&[(x, y - d), (x + d, y), (x, y + d), (x - d, y)], Some(Paint::Solid(fill)), Some((sw, stroke)));
}

/// Рамка з ромбами всередині прямокутника панелі `r`.
pub fn frame(c: &mut Canvas, f: &FrameR, r: RectF, s: f32) {
    let (col, jewel) = (f.color, f.jewel);
    let ins = f.inset * s;
    let lw = (f.width * s).max(0.75);
    let (x0, y0, x1, y1) = (r.x + ins, r.y + ins, r.right() - ins, r.bottom() - ins);
    if x1 - x0 < 8.0 || y1 - y0 < 4.0 {
        return;
    }
    let cd = f.corner * s;
    if f.line {
        // лінії з розривами біля кутових ромбів
        let g = if cd > 0.0 { cd + 2.0 * s } else { 0.0 };
        c.line(x0 + g, y0, x1 - g, y0, lw, col);
        c.line(x0 + g, y1, x1 - g, y1, lw, col);
        if y1 - y0 > 2.0 * g + 4.0 {
            c.line(x0, y0 + g, x0, y1 - g, lw, col);
            c.line(x1, y0 + g, x1, y1 - g, lw, col);
        }
    }
    if cd > 0.0 {
        for (x, y) in [(x0, y0), (x1, y0), (x0, y1), (x1, y1)] {
            diamond(c, x, y, cd, jewel.alpha(0.85), col, lw);
        }
    }
    let jd = f.center * s;
    if jd > 0.0 {
        let cx = (x0 + x1) / 2.0;
        let fl = f.flourish * s;
        let ys: &[f32] = if f.center_top_only { &[y0] } else { &[y0, y1] };
        for &y in ys {
            if fl > 0.0 {
                // «вуса»: товстіші біля ромба, тоншають назовні
                let st = [(0.0, col.alpha(0.0)), (1.0, col)];
                let st2 = [(0.0, col), (1.0, col.alpha(0.0))];
                c.fill(RectF::new(cx - jd - fl, y - lw, fl, 2.0 * lw), Paint::HGrad(&st));
                c.fill(RectF::new(cx + jd, y - lw, fl, 2.0 * lw), Paint::HGrad(&st2));
                diamond(c, cx - jd - fl * 0.55, y, jd * 0.38, col, col, lw * 0.5);
                diamond(c, cx + jd + fl * 0.55, y, jd * 0.38, col, col, lw * 0.5);
            }
            c.glow(RectF::new(cx - jd * 3.0, y - jd * 2.2, jd * 6.0, jd * 4.4), jewel.alpha(0.35));
            diamond(c, cx, y, jd, jewel, col, lw);
            diamond(c, cx, y, jd * 0.4, Color(1.0, 1.0, 1.0, 0.75), Color(1.0, 1.0, 1.0, 0.0), 0.0);
        }
    }
}

/// Римське число (1…3999); 0 і більші — арабськими цифрами.
pub fn roman(n: usize) -> String {
    if n == 0 || n > 3999 {
        return n.to_string();
    }
    const T: [(usize, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    let mut n = n;
    let mut s = String::new();
    for (v, r) in T {
        while n >= v {
            s.push_str(r);
            n -= v;
        }
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roman_numerals() {
        let v: Vec<String> = (1..=10).map(roman).collect();
        assert_eq!(v, ["I", "II", "III", "IV", "V", "VI", "VII", "VIII", "IX", "X"]);
        assert_eq!(roman(1994), "MCMXCIV");
        assert_eq!(roman(0), "0");
    }

    #[test]
    fn styles_parse_partially() {
        let w: Wave = toml::from_str("count = 2\ncolor = \"accent@0.2\"").unwrap();
        assert_eq!((w.count, w.color.0.as_str(), w.length), (2, "accent@0.2", 900.0));
        let f: Frame = toml::from_str("corner = 0\nline = false").unwrap();
        assert_eq!((f.corner, f.line, f.center), (0.0, false, 4.5));
    }
}
