//! Shell drawing: Direct2D into memory → UpdateLayeredWindow (per-pixel transparency,
//! real rounded corners and "glass" without artifacts). Text is DirectWrite; our own fonts
//! (Geist, Geist Mono, Michroma) are loaded from the exe without installing them system-wide.

use std::cell::RefCell;
use std::collections::HashMap;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::*;
use windows::Win32::System::Com::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{Interface, PCWSTR, w};
use windows_numerics::Vector2;

use crate::win::wide;

static FONT_GEIST: &[u8] = include_bytes!("../../assets/fonts/Geist.ttf");
static FONT_GEIST_MONO: &[u8] = include_bytes!("../../assets/fonts/GeistMono.ttf");
static FONT_MICHROMA: &[u8] = include_bytes!("../../assets/fonts/Michroma.ttf");
static FONT_CORMORANT: &[u8] = include_bytes!("../../assets/fonts/CormorantGaramond.ttf");
static FONT_CINZEL: &[u8] = include_bytes!("../../assets/fonts/Cinzel.ttf");

pub const SANS: &str = "Geist";
pub const MONO: &str = "Geist Mono";
pub const DISPLAY: &str = "Michroma";
pub const ICONS: &str = "Segoe Fluent Icons";
/// Built-in theme fonts (OFL): a classic serif with Cyrillic and Roman small caps (Latin only).
pub const SERIF: &str = "Cormorant Garamond";
pub const CAPS: &str = "Cinzel";
/// Fonts taken from our own collection rather than the system.
const EMBEDDED: [&str; 5] = [SANS, MONO, DISPLAY, SERIF, CAPS];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Color(pub f32, pub f32, pub f32, pub f32);

impl From<crate::theme::Rgba> for Color {
    fn from(c: crate::theme::Rgba) -> Color {
        Color(c.r, c.g, c.b, c.a)
    }
}

impl Color {
    pub const fn hex(rgb: u32, a: f32) -> Color {
        Color(((rgb >> 16) & 0xff) as f32 / 255.0, ((rgb >> 8) & 0xff) as f32 / 255.0, (rgb & 0xff) as f32 / 255.0, a)
    }
    pub fn alpha(self, a: f32) -> Color {
        Color(self.0, self.1, self.2, self.3 * a)
    }
    fn d2d(self) -> D2D1_COLOR_F {
        D2D1_COLOR_F { r: self.0, g: self.1, b: self.2, a: self.3 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct RectF {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl RectF {
    pub const fn new(x: f32, y: f32, w: f32, h: f32) -> RectF {
        RectF { x, y, w, h }
    }
    pub fn right(&self) -> f32 {
        self.x + self.w
    }
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }
    pub fn inset(&self, dx: f32, dy: f32) -> RectF {
        RectF::new(self.x + dx, self.y + dy, (self.w - 2.0 * dx).max(0.0), (self.h - 2.0 * dy).max(0.0))
    }
    fn d2d(&self) -> D2D_RECT_F {
        D2D_RECT_F { left: self.x, top: self.y, right: self.right(), bottom: self.bottom() }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum Align {
    Left,
    Center,
    Right,
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
struct FontKey {
    family: &'static str,
    size_x10: i32,
    weight: i32,
    italic: bool,
    align: Align,
}

/// Factories and caches. One per UI thread.
pub struct Gfx {
    pub d2d: ID2D1Factory,
    pub dw: IDWriteFactory5,
    pub wic: IWICImagingFactory,
    fonts: Option<IDWriteFontCollection1>,
    formats: RefCell<HashMap<FontKey, IDWriteTextFormat>>,
    ellipsis: RefCell<HashMap<FontKey, IDWriteInlineObject>>,
}

impl Gfx {
    pub fn new() -> windows::core::Result<Gfx> {
        unsafe {
            let d2d: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            let dw: IDWriteFactory5 = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let wic: IWICImagingFactory = CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER)?;
            let fonts = load_fonts(&dw)
                .map_err(|e| crate::log::warn(format!("shell fonts failed to load: {e}")))
                .ok();
            Ok(Gfx { d2d, dw, wic, fonts, formats: Default::default(), ellipsis: Default::default() })
        }
    }

    fn format(&self, key: &FontKey) -> Option<IDWriteTextFormat> {
        if let Some(f) = self.formats.borrow().get(key) {
            return Some(f.clone());
        }
        unsafe {
            let family = wide(key.family);
            // built-in fonts come from our own collection, the rest (from the theme) are system fonts
            let custom = EMBEDDED.contains(&key.family);
            let coll: Option<IDWriteFontCollection> =
                if custom { self.fonts.as_ref().and_then(|c| c.cast().ok()) } else { None };
            let f = self
                .dw
                .CreateTextFormat(
                    PCWSTR(family.as_ptr()),
                    coll.as_ref(),
                    DWRITE_FONT_WEIGHT(key.weight),
                    if key.italic { DWRITE_FONT_STYLE_ITALIC } else { DWRITE_FONT_STYLE_NORMAL },
                    DWRITE_FONT_STRETCH_NORMAL,
                    key.size_x10 as f32 / 10.0,
                    w!("uk-ua"),
                )
                .ok()?;
            let _ = f.SetWordWrapping(DWRITE_WORD_WRAPPING_NO_WRAP);
            let _ = f.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
            let _ = f.SetTextAlignment(match key.align {
                Align::Left => DWRITE_TEXT_ALIGNMENT_LEADING,
                Align::Center => DWRITE_TEXT_ALIGNMENT_CENTER,
                Align::Right => DWRITE_TEXT_ALIGNMENT_TRAILING,
            });
            if let Ok(sign) = self.dw.CreateEllipsisTrimmingSign(&f) {
                let t = DWRITE_TRIMMING { granularity: DWRITE_TRIMMING_GRANULARITY_CHARACTER, delimiter: 0, delimiterCount: 0 };
                let _ = f.SetTrimming(&t, &sign);
                self.ellipsis.borrow_mut().insert(key.clone(), sign);
            }
            self.formats.borrow_mut().insert(key.clone(), f.clone());
            Some(f)
        }
    }

    /// Text width and height in pixels.
    pub fn measure(&self, text: &str, font: &Font) -> (f32, f32) {
        let Some(f) = self.format(&font.key(Align::Left)) else { return (0.0, 0.0) };
        let t: Vec<u16> = text.encode_utf16().collect();
        unsafe {
            let Ok(l) = self.dw.CreateTextLayout(&t, &f, 10000.0, 1000.0) else { return (0.0, 0.0) };
            let mut m = DWRITE_TEXT_METRICS::default();
            let _ = l.GetMetrics(&mut m);
            (m.widthIncludingTrailingWhitespace, m.height)
        }
    }
}

fn load_fonts(dw: &IDWriteFactory5) -> windows::core::Result<IDWriteFontCollection1> {
    unsafe {
        let loader = dw.CreateInMemoryFontFileLoader()?;
        dw.RegisterFontFileLoader(&loader)?;
        let builder = dw.CreateFontSetBuilder()?;
        for data in [FONT_GEIST, FONT_GEIST_MONO, FONT_MICHROMA, FONT_CORMORANT, FONT_CINZEL] {
            let file = loader.CreateInMemoryFontFileReference(dw, data.as_ptr() as _, data.len() as u32, None)?;
            builder.AddFontFile(&file)?;
        }
        let set = builder.CreateFontSet()?;
        dw.CreateFontCollectionFromFontSet(&set)
    }
}

/// Font description (size in pixels).
#[derive(Clone, Copy, Debug)]
pub struct Font {
    pub family: &'static str,
    pub size: f32,
    pub weight: i32,
    pub italic: bool,
}

impl Font {
    pub const fn new(family: &'static str, size: f32, weight: i32) -> Font {
        Font { family, size, weight, italic: false }
    }
    pub const fn italic(mut self) -> Font {
        self.italic = true;
        self
    }
    /// Font from the theme style (already resolved by `Theme::font_or`); `scale` — monitor scale.
    pub fn from_spec(f: &crate::theme::FontSpec, scale: f32) -> Font {
        Font { family: intern(&f.family), size: f.size * scale, weight: f.weight as i32, italic: f.italic }
    }
    fn key(&self, align: Align) -> FontKey {
        FontKey {
            family: self.family,
            size_x10: (self.size * 10.0).round() as i32,
            weight: self.weight,
            italic: self.italic,
            align,
        }
    }
}

/// Font name as `&'static str` (format cache key). Each new name is allocated
/// once per process — there are as many as there are distinct fonts in themes.
pub fn intern(s: &str) -> &'static str {
    static NAMES: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    if let Some(k) = [SANS, MONO, DISPLAY, ICONS, SERIF, CAPS].into_iter().find(|k| *k == s) {
        return k;
    }
    let mut names = NAMES.lock().unwrap();
    if let Some(k) = names.iter().find(|k| **k == s) {
        return k;
    }
    let k: &'static str = Box::leak(s.to_string().into_boxed_str());
    names.push(k);
    k
}

/// Theme gradient (`Theme::fill`) to gfx colors.
pub fn stops(v: &[(f32, crate::theme::Rgba)]) -> Vec<(f32, Color)> {
    v.iter().map(|(p, c)| (*p, Color::from(*c))).collect()
}

/// Fill from a list of stops: one color — solid, more — vertical gradient.
pub fn paint_v(st: &[(f32, Color)]) -> Paint<'_> {
    match st {
        [(_, c)] => Paint::Solid(*c),
        _ => Paint::VGrad(st),
    }
}

/// Like `paint_v`, but the gradient is horizontal.
pub fn paint_h(st: &[(f32, Color)]) -> Paint<'_> {
    match st {
        [(_, c)] => Paint::Solid(*c),
        _ => Paint::HGrad(st),
    }
}

/// Window-sized canvas: draw into memory, show via UpdateLayeredWindow.
pub struct Surface {
    pub w: i32,
    pub h: i32,
    dc: HDC,
    bmp: HBITMAP,
    old: HGDIOBJ,
    rt: ID2D1DCRenderTarget,
}

impl Drop for Surface {
    fn drop(&mut self) {
        unsafe {
            SelectObject(self.dc, self.old);
            let _ = DeleteObject(self.bmp.into());
            let _ = DeleteDC(self.dc);
        }
    }
}

impl Surface {
    pub fn new(g: &Gfx, w: i32, h: i32) -> Option<Surface> {
        let (w, h) = (w.max(1), h.max(1));
        unsafe {
            let dc = CreateCompatibleDC(None);
            let bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = std::ptr::null_mut();
            let bmp = CreateDIBSection(Some(dc), &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
            let old = SelectObject(dc, bmp.into());
            let props = D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                usage: D2D1_RENDER_TARGET_USAGE_GDI_COMPATIBLE,
                minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
            };
            let rt = g.d2d.CreateDCRenderTarget(&props).ok()?;
            rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Some(Surface { w, h, dc, bmp, old, rt })
        }
    }

    /// Draw a frame and show it in window `hwnd` at screen point (x, y).
    pub fn present(&self, g: &Gfx, hwnd: HWND, x: i32, y: i32, draw: impl FnOnce(&mut Canvas)) {
        self.present_alpha(g, hwnd, x, y, 255, draw);
    }

    /// Draw without a window and return the pixels (premultiplied BGRA).
    #[cfg(test)]
    pub fn draw_offscreen(&self, g: &Gfx, draw: impl FnOnce(&mut Canvas)) -> Vec<u8> {
        unsafe {
            let rc = RECT { left: 0, top: 0, right: self.w, bottom: self.h };
            self.rt.BindDC(self.dc, &rc).unwrap();
            self.rt.BeginDraw();
            self.rt.Clear(Some(&Color(0.0, 0.0, 0.0, 0.0).d2d()));
            draw(&mut Canvas { g, rt: &self.rt });
            self.rt.EndDraw(None, None).unwrap();
            let _ = GdiFlush();
            let mut d = DIBSECTION::default();
            GetObjectW(self.bmp.into(), std::mem::size_of::<DIBSECTION>() as i32, Some(&mut d as *mut _ as _));
            std::slice::from_raw_parts(d.dsBm.bmBits as *const u8, (self.w * self.h * 4) as usize).to_vec()
        }
    }

    /// Same, with whole-window opacity (for fade-in).
    pub fn present_alpha(&self, g: &Gfx, hwnd: HWND, x: i32, y: i32, alpha: u8, draw: impl FnOnce(&mut Canvas)) {
        unsafe {
            let rc = RECT { left: 0, top: 0, right: self.w, bottom: self.h };
            if self.rt.BindDC(self.dc, &rc).is_err() {
                return;
            }
            self.rt.BeginDraw();
            self.rt.Clear(Some(&Color(0.0, 0.0, 0.0, 0.0).d2d()));
            let mut c = Canvas { g, rt: &self.rt };
            draw(&mut c);
            if let Err(e) = self.rt.EndDraw(None, None) {
                crate::log::warn(format!("D2D EndDraw: {e}"));
            }
            let dst = POINT { x, y };
            let size = SIZE { cx: self.w, cy: self.h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: alpha,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                hwnd,
                None,
                Some(&dst),
                Some(&size),
                Some(self.dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }
}

/// Change only the whole-window opacity of a layered window (the picture stays): fade-ins.
pub fn layered_alpha(hwnd: HWND, alpha: u8) {
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, BlendFlags: 0, SourceConstantAlpha: alpha, AlphaFormat: AC_SRC_ALPHA as u8 };
    unsafe {
        let _ = UpdateLayeredWindow(hwnd, None, None, None, None, None, COLORREF(0), Some(&blend), ULW_ALPHA);
    }
}

/// A fade-in with the launcher's `fade_from` / `fade_step`, one step per display frame
/// (`frames::WM_FRAME`), its opacity taken from the time elapsed.
#[derive(Default)]
pub struct Fade {
    pub alpha: u8,
    from: u8,
    step: u8,
    since: Option<std::time::Instant>,
}

impl Fade {
    /// Start at the theme's first opacity (255 when the theme turns fading off).
    pub fn start(&mut self, hwnd: HWND, from: u8, step: u8) {
        (self.from, self.step) = (from, step);
        self.alpha = crate::frames::fade_in(from, step, 0.0);
        self.since = (self.alpha < 255).then(std::time::Instant::now);
        if self.since.is_some() {
            crate::frames::start(crate::win::val(hwnd));
        }
    }

    /// A display frame came: brighter by the time since the start. True while it still runs.
    pub fn tick(&mut self, hwnd: HWND) -> bool {
        let h = crate::win::val(hwnd);
        crate::frames::handled(h);
        let Some(since) = self.since else {
            crate::frames::stop(h);
            return false;
        };
        self.alpha = crate::frames::fade_in(self.from, self.step, since.elapsed().as_secs_f32() * 1000.0);
        layered_alpha(hwnd, self.alpha);
        if self.alpha == 255 {
            self.stop(hwnd);
        }
        self.alpha < 255
    }

    pub fn stop(&mut self, hwnd: HWND) {
        self.since = None;
        crate::frames::stop(crate::win::val(hwnd));
    }
}

/// Drawing context of one frame.
pub struct Canvas<'a> {
    pub g: &'a Gfx,
    rt: &'a ID2D1RenderTarget,
}

impl<'a> Canvas<'a> {
    /// A canvas over any render target (e.g. the HWND target of a normal window, see tessel-files).
    pub fn new(g: &'a Gfx, rt: &'a ID2D1RenderTarget) -> Canvas<'a> {
        Canvas { g, rt }
    }
}

pub enum Paint<'a> {
    Solid(Color),
    /// Vertical gradient: (position 0..1, color)
    VGrad(&'a [(f32, Color)]),
    /// Horizontal gradient.
    HGrad(&'a [(f32, Color)]),
}

impl Canvas<'_> {
    fn brush(&self, p: &Paint, r: &RectF) -> Option<ID2D1Brush> {
        unsafe {
            match p {
                Paint::Solid(c) => self.rt.CreateSolidColorBrush(&c.d2d(), None).ok().map(|b| b.into()),
                Paint::VGrad(stops) | Paint::HGrad(stops) => {
                    let st: Vec<D2D1_GRADIENT_STOP> =
                        stops.iter().map(|(p, c)| D2D1_GRADIENT_STOP { position: *p, color: c.d2d() }).collect();
                    let coll = self.rt.CreateGradientStopCollection(&st, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP).ok()?;
                    let (s, e) = if matches!(p, Paint::VGrad(_)) {
                        (Vector2 { x: r.x, y: r.y }, Vector2 { x: r.x, y: r.bottom() })
                    } else {
                        (Vector2 { x: r.x, y: r.y }, Vector2 { x: r.right(), y: r.y })
                    };
                    let props = D2D1_LINEAR_GRADIENT_BRUSH_PROPERTIES { startPoint: s, endPoint: e };
                    self.rt.CreateLinearGradientBrush(&props, None, &coll).ok().map(|b| b.into())
                }
            }
        }
    }

    pub fn fill(&mut self, r: RectF, p: Paint) {
        if let Some(b) = self.brush(&p, &r) {
            unsafe { self.rt.FillRectangle(&r.d2d(), &b) };
        }
    }

    pub fn fill_round(&mut self, r: RectF, radius: f32, p: Paint) {
        if let Some(b) = self.brush(&p, &r) {
            let rr = D2D1_ROUNDED_RECT { rect: r.d2d(), radiusX: radius, radiusY: radius };
            unsafe { self.rt.FillRoundedRectangle(&rr, &b) };
        }
    }

    pub fn stroke_round(&mut self, r: RectF, radius: f32, width: f32, p: Paint) {
        if let Some(b) = self.brush(&p, &r) {
            let r2 = r.inset(width / 2.0, width / 2.0);
            let rr = D2D1_ROUNDED_RECT { rect: r2.d2d(), radiusX: radius, radiusY: radius };
            unsafe { self.rt.DrawRoundedRectangle(&rr, &b, width, None) };
        }
    }

    pub fn line(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, width: f32, c: Color) {
        if let Some(b) = self.brush(&Paint::Solid(c), &RectF::default()) {
            unsafe { self.rt.DrawLine(Vector2 { x: x0, y: y0 }, Vector2 { x: x1, y: y1 }, &b, width, None) };
        }
    }

    pub fn ellipse(&mut self, cx: f32, cy: f32, r: f32, c: Color) {
        if let Some(b) = self.brush(&Paint::Solid(c), &RectF::default()) {
            let e = D2D1_ELLIPSE { point: Vector2 { x: cx, y: cy }, radiusX: r, radiusY: r };
            unsafe { self.rt.FillEllipse(&e, &b) };
        }
    }

    /// Polygon (e.g. a panel with cut corners).
    pub fn polygon(&mut self, pts: &[(f32, f32)], fill: Option<Paint>, stroke: Option<(f32, Color)>) {
        if pts.len() < 3 {
            return;
        }
        unsafe {
            let Ok(geo) = self.g.d2d.CreatePathGeometry() else { return };
            let Ok(sink) = geo.Open() else { return };
            sink.BeginFigure(Vector2 { x: pts[0].0, y: pts[0].1 }, D2D1_FIGURE_BEGIN_FILLED);
            let rest: Vec<Vector2> = pts[1..].iter().map(|p| Vector2 { x: p.0, y: p.1 }).collect();
            sink.AddLines(&rest);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            let _ = sink.Close();
            let (mut x0, mut y0, mut x1, mut y1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for p in pts {
                x0 = x0.min(p.0);
                y0 = y0.min(p.1);
                x1 = x1.max(p.0);
                y1 = y1.max(p.1);
            }
            let bounds = RectF::new(x0, y0, x1 - x0, y1 - y0);
            if let Some(f) = fill
                && let Some(b) = self.brush(&f, &bounds)
            {
                self.rt.FillGeometry(&geo, &b, None);
            }
            if let Some((w, c)) = stroke
                && let Some(b) = self.brush(&Paint::Solid(c), &bounds)
            {
                self.rt.DrawGeometry(&geo, &b, w, None);
            }
        }
    }

    /// Soft glow: an ellipse inscribed in `r`, color `c` at the center, fading toward the edges.
    pub fn glow(&mut self, r: RectF, c: Color) {
        if r.w <= 0.0 || r.h <= 0.0 || c.3 <= 0.0 {
            return;
        }
        unsafe {
            let st = [
                D2D1_GRADIENT_STOP { position: 0.0, color: c.d2d() },
                D2D1_GRADIENT_STOP { position: 0.45, color: c.alpha(0.55).d2d() },
                D2D1_GRADIENT_STOP { position: 1.0, color: c.alpha(0.0).d2d() },
            ];
            let Ok(coll) = self.rt.CreateGradientStopCollection(&st, D2D1_GAMMA_2_2, D2D1_EXTEND_MODE_CLAMP) else { return };
            let center = Vector2 { x: r.x + r.w / 2.0, y: r.y + r.h / 2.0 };
            let props = D2D1_RADIAL_GRADIENT_BRUSH_PROPERTIES {
                center,
                gradientOriginOffset: Vector2 { x: 0.0, y: 0.0 },
                radiusX: r.w / 2.0,
                radiusY: r.h / 2.0,
            };
            let Ok(b) = self.rt.CreateRadialGradientBrush(&props, None, &coll) else { return };
            let e = D2D1_ELLIPSE { point: center, radiusX: r.w / 2.0, radiusY: r.h / 2.0 };
            self.rt.FillEllipse(&e, &b);
        }
    }

    /// Open polyline — for waves and ornaments.
    pub fn polyline(&mut self, pts: &[(f32, f32)], width: f32, p: Paint) {
        if pts.len() < 2 {
            return;
        }
        unsafe {
            let Ok(geo) = self.g.d2d.CreatePathGeometry() else { return };
            let Ok(sink) = geo.Open() else { return };
            sink.BeginFigure(Vector2 { x: pts[0].0, y: pts[0].1 }, D2D1_FIGURE_BEGIN_HOLLOW);
            let rest: Vec<Vector2> = pts[1..].iter().map(|p| Vector2 { x: p.0, y: p.1 }).collect();
            sink.AddLines(&rest);
            sink.EndFigure(D2D1_FIGURE_END_OPEN);
            let _ = sink.Close();
            let (x0, x1) = pts.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.0), b.max(p.0)));
            let (y0, y1) = pts.iter().fold((f32::MAX, f32::MIN), |(a, b), p| (a.min(p.1), b.max(p.1)));
            if let Some(b) = self.brush(&p, &RectF::new(x0, y0, (x1 - x0).max(1.0), (y1 - y0).max(1.0))) {
                self.rt.DrawGeometry(&geo, &b, width, None);
            }
        }
    }

    /// Text in a rectangle (vertically centered, with "…" if it doesn't fit).
    pub fn text(&mut self, s: &str, font: &Font, r: RectF, p: Paint, align: Align) {
        self.draw_text(s, font, r, p, align, D2D1_DRAW_TEXT_OPTIONS_CLIP);
    }

    /// Same, with emoji in color.
    pub fn text_color(&mut self, s: &str, font: &Font, r: RectF, p: Paint, align: Align) {
        self.draw_text(s, font, r, p, align, D2D1_DRAW_TEXT_OPTIONS_CLIP | D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT);
    }

    fn draw_text(&mut self, s: &str, font: &Font, r: RectF, p: Paint, align: Align, options: D2D1_DRAW_TEXT_OPTIONS) {
        let Some(f) = self.g.format(&font.key(align)) else { return };
        let Some(b) = self.brush(&p, &r) else { return };
        let t: Vec<u16> = s.encode_utf16().collect();
        unsafe {
            self.rt.DrawText(&t, &f, &r.d2d(), &b, options, DWRITE_MEASURING_MODE_NATURAL);
        }
    }

    /// Image (icon) in a rectangle.
    pub fn image(&mut self, src: &IWICBitmapSource, r: RectF, opacity: f32) {
        unsafe {
            if let Ok(bmp) = self.rt.CreateBitmapFromWicBitmap(src, None) {
                self.rt.DrawBitmap(&bmp, Some(&r.d2d()), opacity, D2D1_BITMAP_INTERPOLATION_MODE_LINEAR, None);
            }
        }
    }

    pub fn push_clip(&mut self, r: RectF) {
        unsafe { self.rt.PushAxisAlignedClip(&r.d2d(), D2D1_ANTIALIAS_MODE_PER_PRIMITIVE) };
    }

    pub fn pop_clip(&mut self) {
        unsafe { self.rt.PopAxisAlignedClip() };
    }
}

/// Icon from an HICON → WIC (premultiplied BGRA), usable with `Canvas::image`.
pub fn wic_from_hicon(g: &Gfx, icon: HICON) -> Option<IWICBitmapSource> {
    unsafe {
        let bmp = g.wic.CreateBitmapFromHICON(icon).ok()?;
        convert(g, &bmp.cast().ok()?)
    }
}

/// HBITMAP with alpha (from IShellItemImageFactory) → WIC.
pub fn wic_from_hbitmap(g: &Gfx, hbmp: HBITMAP) -> Option<IWICBitmapSource> {
    unsafe {
        let bmp = g.wic.CreateBitmapFromHBITMAP(hbmp, HPALETTE::default(), WICBitmapUsePremultipliedAlpha).ok()?;
        convert(g, &bmp.cast().ok()?)
    }
}

/// Premultiplied BGRA pixels (top-down rows) → WIC.
pub fn wic_from_pixels(g: &Gfx, w: u32, h: u32, pixels: &[u8]) -> Option<IWICBitmapSource> {
    if w == 0 || h == 0 || pixels.len() < (w * h * 4) as usize {
        return None;
    }
    unsafe {
        let bmp = g.wic.CreateBitmapFromMemory(w, h, &GUID_WICPixelFormat32bppPBGRA, w * 4, pixels).ok()?;
        bmp.cast().ok()
    }
}

fn convert(g: &Gfx, src: &IWICBitmapSource) -> Option<IWICBitmapSource> {
    unsafe {
        let conv = g.wic.CreateFormatConverter().ok()?;
        conv.Initialize(src, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom)
            .ok()?;
        // keep it in memory so we don't hold on to the HICON/HBITMAP
        let mem = g.wic.CreateBitmapFromSource(&conv, WICBitmapCacheOnLoad).ok()?;
        mem.cast().ok()
    }
}

/// Create a shell window: transparent (layered), no focus, no Alt+Tab button.
pub fn create_layered(class: PCWSTR, title: &str, wndproc: WNDPROC, topmost: bool, no_activate: bool) -> Option<HWND> {
    unsafe {
        let hinst = windows::Win32::System::LibraryLoader::GetModuleHandleW(PCWSTR::null()).ok()?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: wndproc,
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let mut ex = WS_EX_LAYERED | WS_EX_TOOLWINDOW;
        if topmost {
            ex |= WS_EX_TOPMOST;
        }
        if no_activate {
            ex |= WS_EX_NOACTIVATE;
        }
        let t = wide(title);
        CreateWindowExW(ex, class, PCWSTR(t.as_ptr()), WS_POPUP, 0, 0, 1, 1, None, None, Some(hinst.into()), None).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pixel(s: &Surface, x: i32, y: i32) -> [u8; 4] {
        unsafe {
            let mut bi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: s.w,
                    biHeight: -s.h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut buf = vec![0u8; (s.w * s.h * 4) as usize];
            GetDIBits(s.dc, s.bmp, 0, s.h as u32, Some(buf.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
            let i = ((y * s.w + x) * 4) as usize;
            [buf[i], buf[i + 1], buf[i + 2], buf[i + 3]]
        }
    }

    #[test]
    fn opaque_fill_stays_opaque() {
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        let g = Gfx::new().unwrap();
        let s = Surface::new(&g, 100, 100).unwrap();
        let stops = [(0.0, Color::hex(0x0c101c, 0.97)), (1.0, Color::hex(0x05070d, 0.97))];
        s.present(&g, HWND::default(), 0, 0, |c| {
            c.polygon(&[(0.0, 0.0), (100.0, 0.0), (100.0, 100.0), (0.0, 100.0)], Some(Paint::VGrad(&stops)), None);
        });
        let p = pixel(&s, 50, 50);
        println!("pixel BGRA = {p:?}");
        assert!(p[3] >= 240, "alpha {p:?}");
    }
}
