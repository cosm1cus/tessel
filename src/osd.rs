//! Workspace OSD shown on workspace switch: a 1–9 row centered on the monitor for ~0.7 s.
//! The current one is highlighted, occupied ones are light, empty ones are dim. The window lives
//! on the event thread (it has the message queue), never takes focus and lets the mouse pass through.
//! Its look is the theme's `[osd]` section (`OsdStyle`); the defaults reproduce the old look exactly.

use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};

use serde::Deserialize;
use windows::Win32::Foundation::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use crate::geom::Rect;
use crate::shell::gfx::{Align, Canvas, Color, Font, Gfx, Paint, RectF, Surface};
use crate::shell::ornament;
use crate::theme::{ColorRef, FontSpec, Rgba, Theme};
use crate::win::{hwnd, val};

static HWND_OSD: AtomicIsize = AtomicIsize::new(0);
static STATE: Mutex<Option<OsdState>> = Mutex::new(None);

const WM_OSD_SHOW: u32 = WM_APP + 10;
const TIMER_HIDE: usize = 1;
const ALPHA: u8 = 235;
thread_local! {
    /// When the fade-out started (the OSD window lives on one thread).
    static FADE_SINCE: std::cell::Cell<Option<std::time::Instant>> = const { std::cell::Cell::new(None) };
}

/// Workspace OSD style: the theme's `[osd]` section / the config's `[style.osd]`.
/// The OSD is drawn by the core with GDI: the font must be installed system-wide, and the alpha
/// of colors (except `bg`) is blended with the background.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct OsdStyle {
    /// false: don't show the OSD.
    pub enabled: bool,
    pub bg: ColorRef,
    /// Tile of the current workspace and its digit.
    pub current_bg: ColorRef,
    pub current_fg: ColorRef,
    /// Digits of workspaces with windows and of empty ones.
    pub busy_fg: ColorRef,
    pub empty_fg: ColorRef,
    /// Border around the OSD (none means no border).
    pub border: Option<ColorRef>,
    pub border_width: f32,
    pub font: FontSpec,
    /// Opacity of the whole window, 0…1.
    pub opacity: f32,
    /// How long to show it before fading, ms.
    pub duration_ms: u32,
    /// Fade duration, ms.
    pub fade_ms: u32,
    /// "center", "top" or "bottom".
    pub position: String,
    /// Offset from the monitor edge for top / bottom, px at 100%.
    pub margin: f32,
    /// Width of one workspace cell, OSD height and padding, px at 100%.
    pub cell: f32,
    pub height: f32,
    pub padding: f32,
    /// Corner radius of the window and the current workspace tile, px at 100%.
    pub radius: f32,
    pub cell_radius: f32,
    /// Cut corners (top-left and bottom-right, as the bar's `cut`), px at 100%; used when `radius` is 0.
    pub cut: f32,
    /// A dot under workspaces with windows, and a short line under the current one (as on the bar).
    pub dot: Option<ColorRef>,
    pub underline: Option<ColorRef>,
    /// "arabic" (1…9) or "roman" (I…IX).
    pub numerals: String,
    /// Glow behind the current workspace.
    pub current_glow: Option<ColorRef>,
    /// XMB wave in the background and a border with diamonds (as in `[bar]`).
    pub wave: Option<ornament::Wave>,
    pub frame: Option<ornament::Frame>,
}

impl Default for OsdStyle {
    fn default() -> Self {
        OsdStyle {
            enabled: true,
            bg: "#18181c".into(),
            current_bg: "#409cff".into(),
            current_fg: "#ffffff".into(),
            busy_fg: "#dcdce1".into(),
            empty_fg: "#5a5a64".into(),
            border: None,
            border_width: 1.0,
            font: FontSpec { family: "Segoe UI".into(), size: 30.0, weight: 600, italic: false },
            opacity: ALPHA as f32 / 255.0,
            duration_ms: 700,
            fade_ms: 150,
            position: "center".into(),
            margin: 64.0,
            cell: 48.0,
            height: 72.0,
            padding: 12.0,
            radius: 0.0,
            cell_radius: 0.0,
            cut: 0.0,
            dot: None,
            underline: None,
            numerals: "arabic".into(),
            current_glow: None,
            wave: None,
            frame: None,
        }
    }
}

/// Style converted for GDI (COLORREF colors, sizes in px at 100%).
#[derive(Clone, Debug)]
struct Look {
    enabled: bool,
    bg: u32,
    current_bg: u32,
    current_fg: u32,
    busy_fg: u32,
    empty_fg: u32,
    border: Option<u32>,
    border_width: f32,
    font: FontSpec,
    alpha: u8,
    duration_ms: u32,
    fade_ms: u32,
    position: String,
    margin: f32,
    cell: f32,
    height: f32,
    padding: f32,
    radius: f32,
    cell_radius: f32,
    cut: f32,
    dot: Option<u32>,
    underline: Option<u32>,
    roman: bool,
    glow: Option<Color>,
    wave: Option<ornament::WaveR>,
    frame: Option<ornament::FrameR>,
}

/// Color over an opaque background (GDI has no alpha).
fn over(c: Rgba, bg: Rgba) -> u32 {
    let mix = |a: f32, b: f32| a * c.a + b * (1.0 - c.a);
    Rgba { r: mix(c.r, bg.r), g: mix(c.g, bg.g), b: mix(c.b, bg.b), a: 1.0 }.colorref()
}

impl Look {
    fn from_theme(t: &Theme) -> Look {
        let st: OsdStyle = t.section("osd");
        let bg = t.resolve(&st.bg);
        let col = |c: &ColorRef| over(t.resolve(c), bg);
        let pos = st.position.trim().to_lowercase();
        if !["center", "top", "bottom"].contains(&pos.as_str()) {
            crate::log::warn(format!("theme: [osd] position = \"{}\": expected center, top or bottom", st.position));
        }
        let fin = |v: f32, d: f32, lo: f32, hi: f32| if v.is_finite() { v.clamp(lo, hi) } else { d };
        let d = OsdStyle::default();
        Look {
            enabled: st.enabled,
            bg: Rgba { a: 1.0, ..bg }.colorref(),
            current_bg: col(&st.current_bg),
            current_fg: col(&st.current_fg),
            busy_fg: col(&st.busy_fg),
            empty_fg: col(&st.empty_fg),
            border: st.border.as_ref().map(col),
            border_width: fin(st.border_width, d.border_width, 0.0, 20.0),
            font: t.font_or(&st.font, "sans"),
            alpha: (fin(st.opacity, d.opacity, 0.05, 1.0) * 255.0).round() as u8,
            duration_ms: st.duration_ms.clamp(50, 60_000),
            fade_ms: st.fade_ms.min(10_000),
            position: pos,
            margin: fin(st.margin, d.margin, 0.0, 2000.0),
            cell: fin(st.cell, d.cell, 16.0, 400.0),
            height: fin(st.height, d.height, 16.0, 400.0),
            padding: fin(st.padding, d.padding, 0.0, 200.0),
            radius: fin(st.radius, d.radius, 0.0, 200.0),
            cell_radius: fin(st.cell_radius, d.cell_radius, 0.0, 200.0),
            cut: fin(st.cut, d.cut, 0.0, 200.0),
            dot: st.dot.as_ref().map(col),
            underline: st.underline.as_ref().map(col),
            roman: st.numerals.trim().eq_ignore_ascii_case("roman"),
            glow: st.current_glow.as_ref().map(|c| t.resolve(c).into()),
            wave: st.wave.as_ref().map(|w| w.resolve(t)),
            frame: st.frame.as_ref().map(|f| f.resolve(t)),
        }
    }
}

#[derive(Clone)]
struct OsdState {
    current: usize,
    busy: Vec<bool>,
    dpi: u32,
    mon: Rect,
    look: Look,
}

/// px at 100% → physical px (as before: integer, fractional part dropped).
fn scaled(v: f32, dpi: u32) -> i32 {
    (v * dpi as f32 / 96.0) as i32
}

/// OSD rectangle on the monitor.
fn place(look: &Look, mon: Rect, dpi: u32) -> (i32, i32, i32, i32) {
    let s = |v: f32| scaled(v, dpi);
    let (w, ht) = (s(9.0 * look.cell + 2.0 * look.padding), s(look.height));
    let (cx, cy) = mon.center();
    let x = cx - w / 2;
    let y = match look.position.as_str() {
        "top" => mon.y + s(look.margin),
        "bottom" => mon.bottom() - ht - s(look.margin),
        _ => cy - ht / 2,
    };
    (x, y, w, ht)
}

/// Creates the OSD window. Call on a thread with a message queue (the event thread).
pub fn init(hinst: HINSTANCE) {
    unsafe {
        // WIC in Gfx needs COM on this thread
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        let class = w!("TesselOsd");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let h = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class,
            w!("tessel osd"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst),
            None,
        );
        if let Ok(h) = h {
            HWND_OSD.store(val(h), Ordering::SeqCst);
        }
    }
}

/// Show the OSD on monitor `mon` (callable from any thread).
pub fn show(current: usize, busy: Vec<bool>, mon: Rect, dpi: u32) {
    let h = HWND_OSD.load(Ordering::SeqCst);
    if h == 0 {
        return;
    }
    let look = Look::from_theme(&crate::theme::current());
    if !look.enabled {
        return;
    }
    *STATE.lock().unwrap() = Some(OsdState { current, busy, dpi, mon, look });
    unsafe {
        let _ = PostMessageW(Some(hwnd(h)), WM_OSD_SHOW, WPARAM(0), LPARAM(0));
    }
}

thread_local! {
    /// Direct2D for the OSD lives on its window's thread.
    static GFX: std::cell::RefCell<Option<(Gfx, Option<Surface>)>> = const { std::cell::RefCell::new(None) };
}

/// Draw the OSD and show it with opacity `alpha`.
fn render(h: HWND, st: &OsdState, alpha: u8) {
    let (x, y, w, ht) = place(&st.look, st.mon, st.dpi);
    GFX.with(|cell| {
        let mut cell = cell.borrow_mut();
        if cell.is_none() {
            match Gfx::new() {
                Ok(g) => *cell = Some((g, None)),
                Err(e) => {
                    crate::log::warn(format!("workspace OSD: Direct2D unavailable: {e}"));
                    return;
                }
            }
        }
        let Some((g, surf)) = cell.as_mut() else { return };
        if surf.as_ref().is_none_or(|s| s.w != w || s.h != ht) {
            *surf = Surface::new(g, w, ht);
        }
        let Some(sf) = surf.as_ref() else { return };
        sf.present_alpha(g, h, x, y, alpha, |c| paint(c, st, w as f32, ht as f32));
    });
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_OSD_SHOW => {
                let Some(st) = STATE.lock().unwrap().clone() else { return LRESULT(0) };
                // shown again while fading: back to full brightness
                crate::frames::stop(val(h));
                FADE_SINCE.set(None);
                render(h, &st, st.look.alpha);
                let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_SHOWWINDOW);
                SetTimer(Some(h), TIMER_HIDE, st.look.duration_ms, None);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_HIDE => {
                let _ = KillTimer(Some(h), TIMER_HIDE);
                // fade out (150 ms by default), one step per display frame
                FADE_SINCE.set(Some(std::time::Instant::now()));
                crate::frames::start(val(h));
                LRESULT(0)
            }
            crate::frames::WM_FRAME => {
                crate::frames::handled(val(h));
                let (Some(st), Some(since)) = (STATE.lock().unwrap().clone(), FADE_SINCE.get()) else {
                    crate::frames::stop(val(h));
                    return LRESULT(0);
                };
                let t = since.elapsed().as_secs_f32() * 1000.0 / st.look.fade_ms.max(1) as f32;
                if t >= 1.0 || st.look.fade_ms == 0 {
                    crate::frames::stop(val(h));
                    FADE_SINCE.set(None);
                    let _ = ShowWindow(h, SW_HIDE);
                } else {
                    render(h, &st, (st.look.alpha as f32 * (1.0 - t)).round() as u8);
                }
                LRESULT(0)
            }
            WM_NCHITTEST => LRESULT(-1), // HTTRANSPARENT
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

/// COLORREF (already blended with the background) → opaque Direct2D color.
fn cref(c: u32) -> Color {
    Color((c & 0xff) as f32 / 255.0, ((c >> 8) & 0xff) as f32 / 255.0, ((c >> 16) & 0xff) as f32 / 255.0, 1.0)
}

fn paint(c: &mut Canvas, st: &OsdState, w: f32, h: f32) {
    let lk = &st.look;
    let k = st.dpi as f32 / 96.0;
    let s = |v: f32| scaled(v, st.dpi) as f32;
    let full = RectF::new(0.0, 0.0, w, h);
    let r = s(lk.radius);
    let cut = s(lk.cut);
    // the cut-corner outline (top-left and bottom-right), half a pixel in so the border stays sharp
    let cut_shape = |i: f32| {
        let (x0, y0, x1, y1) = (i, i, w - i, h - i);
        vec![(x0 + cut, y0), (x1, y0), (x1, y1 - cut), (x1 - cut, y1), (x0, y1), (x0, y0 + cut)]
    };
    if r > 0.0 {
        c.fill_round(full, r, Paint::Solid(cref(lk.bg)));
    } else if cut > 0.0 {
        c.polygon(&cut_shape(0.0), Some(Paint::Solid(cref(lk.bg))), None);
    } else {
        c.fill(full, Paint::Solid(cref(lk.bg)));
    }
    if let Some(wv) = &lk.wave {
        c.push_clip(full.inset(s(1.0), s(1.0)));
        ornament::wave(c, wv, full, k);
        c.pop_clip();
    }
    // the style's font size is the line height, as in GDI; DirectWrite wants the em size
    let font = Font::from_spec(&FontSpec { size: lk.font.size * 0.75, ..lk.font.clone() }, k);
    let cell = s(lk.cell);
    let pad = s(lk.padding);
    for i in 0..9usize {
        let x = pad + i as f32 * cell;
        let r = RectF::new(x + s(4.0), s(10.0), cell - s(8.0), h - s(20.0));
        let fg = if i == st.current {
            if let Some(g) = lk.glow {
                let (gw, gh) = (r.w * 2.2, r.h * 1.5);
                c.glow(RectF::new(r.x + (r.w - gw) / 2.0, r.y + (r.h - gh) / 2.0, gw, gh), g);
            }
            if lk.current_bg != lk.bg {
                let cr = s(lk.cell_radius);
                if cr > 0.0 {
                    c.fill_round(r, cr, Paint::Solid(cref(lk.current_bg)));
                } else {
                    c.fill(r, Paint::Solid(cref(lk.current_bg)));
                }
            }
            lk.current_fg
        } else if st.busy.get(i).copied().unwrap_or(false) {
            lk.busy_fg
        } else {
            lk.empty_fg
        };
        let text = if lk.roman { ornament::roman(i + 1) } else { (i + 1).to_string() };
        c.text(&text, &font, r, Paint::Solid(cref(fg)), Align::Center);
        let cx = r.x + r.w / 2.0;
        match (i == st.current, lk.underline, lk.dot) {
            (true, Some(u), _) => {
                let uw = r.w * 0.5;
                c.fill_round(RectF::new(cx - uw / 2.0, r.bottom() - s(2.0), uw, s(2.0)), s(1.0), Paint::Solid(cref(u)));
            }
            (_, _, Some(d)) if st.busy.get(i).copied().unwrap_or(false) => c.ellipse(cx, r.bottom() - s(1.0), s(2.5), cref(d)),
            _ => {}
        }
    }
    if let Some(bc) = lk.border {
        let bw = s(lk.border_width).max(1.0);
        if r <= 0.0 && cut > 0.0 {
            c.polygon(&cut_shape(bw / 2.0), None, Some((bw, cref(bc))));
        } else {
            c.stroke_round(full, r, bw, Paint::Solid(cref(bc)));
        }
    }
    if let Some(f) = &lk.frame {
        ornament::frame(c, f, full, k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_look_is_the_old_one() {
        let lk = Look::from_theme(&Theme::builtin());
        let rgb = |r: u32, g: u32, b: u32| r | (g << 8) | (b << 16);
        assert_eq!(lk.bg, rgb(24, 24, 28));
        assert_eq!(lk.current_bg, rgb(64, 156, 255));
        assert_eq!(lk.current_fg, rgb(255, 255, 255));
        assert_eq!(lk.busy_fg, rgb(220, 220, 225));
        assert_eq!(lk.empty_fg, rgb(90, 90, 100));
        assert_eq!(lk.border, None);
        assert_eq!((lk.font.family.as_str(), lk.font.size, lk.font.weight, lk.font.italic), ("Segoe UI", 30.0, 600, false));
        assert_eq!((lk.alpha, lk.duration_ms, lk.fade_ms), (ALPHA, 700, 150));
        // old formulas: s(30) and s(9 * 48 + 24) with integer division
        for dpi in [96, 120, 144, 168, 192] {
            assert_eq!(scaled(lk.font.size, dpi), 30 * dpi as i32 / 96);
            let mon = Rect::new(-1920, 0, 1920, 1080);
            let (x, y, w, h) = place(&lk, mon, dpi);
            let (ow, oh) = ((9 * 48 + 24) * dpi as i32 / 96, 72 * dpi as i32 / 96);
            assert_eq!((w, h), (ow, oh));
            assert_eq!((x, y), (mon.center().0 - ow / 2, mon.center().1 - oh / 2));
        }
    }

    #[test]
    fn themed_look() {
        let mut t = Theme::builtin();
        t.sections = toml::from_str(
            "[osd]\nbg = \"#000000\"\ncurrent_bg = \"accent\"\nbusy_fg = \"#ffffff@0.5\"\nborder = \"line2\"\n\
             position = \"top\"\nmargin = 10\nopacity = 2.0\nfade_ms = 0\nfont = { family = \"mono\" }",
        )
        .unwrap();
        let lk = Look::from_theme(&t);
        assert_eq!(lk.current_bg, 0xffe97f);
        // half white over black
        assert_eq!(lk.busy_fg, 0x808080);
        assert!(lk.border.is_some());
        assert_eq!((lk.alpha, lk.fade_ms), (255, 0));
        assert_eq!(lk.font.family, "Geist Mono");
        let (_, y, _, _) = place(&lk, Rect::new(0, 100, 1000, 800), 96);
        assert_eq!(y, 110);
    }
}
