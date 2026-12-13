//! Підказка при перемиканні воркспейсу: рядок 1–9 по центру монітора на ~0,7 с.
//! Поточний — підсвічений, зайняті — світлі, порожні — тьмяні. Вікно живе в потоці подій
//! (там черга повідомлень), ніколи не бере фокус і пропускає мишу крізь себе.
//! Вигляд — секція `[osd]` теми (`OsdStyle`); типові значення — старий вигляд один в один.

use std::sync::Mutex;
use std::sync::atomic::{AtomicIsize, Ordering};

use serde::Deserialize;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::geom::Rect;
use crate::theme::{ColorRef, FontSpec, Rgba, Theme};
use crate::win::{hwnd, val};

static HWND_OSD: AtomicIsize = AtomicIsize::new(0);
static STATE: Mutex<Option<OsdState>> = Mutex::new(None);

const WM_OSD_SHOW: u32 = WM_APP + 10;
const TIMER_HIDE: usize = 1;
const TIMER_FADE: usize = 2;
const ALPHA: u8 = 235;
static FADE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// Крок згасання, мс.
const FADE_TICK: u32 = 16;

/// Стиль підказки воркспейсів: секція `[osd]` теми / `[style.osd]` конфігу.
/// Підказку малює ядро через GDI: шрифт має бути встановлений у систему, а прозорість
/// кольорів (крім `bg`) змішується з фоном.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct OsdStyle {
    /// false — підказку не показувати.
    pub enabled: bool,
    pub bg: ColorRef,
    /// Плитка поточного воркспейсу і її цифра.
    pub current_bg: ColorRef,
    pub current_fg: ColorRef,
    /// Цифри воркспейсів з вікнами і порожніх.
    pub busy_fg: ColorRef,
    pub empty_fg: ColorRef,
    /// Рамка навколо підказки (немає — без рамки).
    pub border: Option<ColorRef>,
    pub border_width: f32,
    pub font: FontSpec,
    /// Непрозорість усього вікна, 0…1.
    pub opacity: f32,
    /// Скільки показувати до згасання, мс.
    pub duration_ms: u32,
    /// Тривалість згасання, мс.
    pub fade_ms: u32,
    /// "center", "top" або "bottom".
    pub position: String,
    /// Відступ від краю монітора для top / bottom, px при 100%.
    pub margin: f32,
    /// Ширина клітинки одного воркспейсу, висота підказки і поля, px при 100%.
    pub cell: f32,
    pub height: f32,
    pub padding: f32,
    /// Заокруглення кутів вікна і плитки поточного воркспейсу, px при 100%.
    pub radius: f32,
    pub cell_radius: f32,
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
        }
    }
}

/// Стиль, перетворений для GDI (кольори COLORREF, розміри в px при 100%).
#[derive(Clone, Debug, PartialEq)]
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
    fade_steps: u32,
    position: String,
    margin: f32,
    cell: f32,
    height: f32,
    padding: f32,
    radius: f32,
    cell_radius: f32,
}

/// Колір поверх непрозорого фону (GDI не знає альфи).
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
            crate::log::warn(format!("тема: [osd] position = «{}» — є center, top, bottom", st.position));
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
            fade_steps: (st.fade_ms / FADE_TICK).max(1),
            position: pos,
            margin: fin(st.margin, d.margin, 0.0, 2000.0),
            cell: fin(st.cell, d.cell, 16.0, 400.0),
            height: fin(st.height, d.height, 16.0, 400.0),
            padding: fin(st.padding, d.padding, 0.0, 200.0),
            radius: fin(st.radius, d.radius, 0.0, 200.0),
            cell_radius: fin(st.cell_radius, d.cell_radius, 0.0, 200.0),
        }
    }
}

#[derive(Clone)]
struct OsdState {
    current: usize,
    busy: Vec<bool>,
    dpi: u32,
    look: Look,
}

/// px при 100% → фізичні px (як раніше: ціле, відкидаючи дробову частину).
fn scaled(v: f32, dpi: u32) -> i32 {
    (v * dpi as f32 / 96.0) as i32
}

/// Прямокутник підказки на моніторі.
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

/// Створює вікно підказки. Викликати в потоці з чергою повідомлень (потік подій).
pub fn init(hinst: HINSTANCE) {
    unsafe {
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
            let _ = SetLayeredWindowAttributes(h, COLORREF(0), ALPHA, LWA_ALPHA);
            HWND_OSD.store(val(h), Ordering::SeqCst);
        }
    }
}

/// Показати підказку на моніторі `mon` (викликається з будь-якого потоку).
pub fn show(current: usize, busy: Vec<bool>, mon: Rect, dpi: u32) {
    let h = HWND_OSD.load(Ordering::SeqCst);
    if h == 0 {
        return;
    }
    let look = Look::from_theme(&crate::theme::current());
    if !look.enabled {
        return;
    }
    let (x, y, w, ht) = place(&look, mon, dpi);
    *STATE.lock().unwrap() = Some(OsdState { current, busy, dpi, look });
    unsafe {
        let _ = SetWindowPos(hwnd(h), Some(HWND_TOPMOST), x, y, w, ht, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = InvalidateRect(Some(hwnd(h)), None, true);
        let _ = PostMessageW(Some(hwnd(h)), WM_OSD_SHOW, WPARAM(0), LPARAM(0));
    }
}

/// Заокруглені кути вікна (регіон); 0 — прибрати регіон, якщо він був.
static ROUNDED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

unsafe fn set_corners(h: HWND, st: &OsdState) {
    unsafe {
        let r = scaled(st.look.radius, st.dpi);
        if r > 0 {
            let mut rc = RECT::default();
            let _ = GetClientRect(h, &mut rc);
            let rgn = CreateRoundRectRgn(0, 0, rc.right + 1, rc.bottom + 1, 2 * r, 2 * r);
            // регіоном тепер володіє система
            SetWindowRgn(h, Some(rgn), true);
            ROUNDED.store(true, Ordering::Relaxed);
        } else if ROUNDED.swap(false, Ordering::Relaxed) {
            SetWindowRgn(h, None, true);
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_OSD_SHOW => {
                let Some(st) = STATE.lock().unwrap().clone() else { return LRESULT(0) };
                set_corners(h, &st);
                // повторний показ під час згасання — знову повна яскравість
                let _ = KillTimer(Some(h), TIMER_FADE);
                FADE.store(0, std::sync::atomic::Ordering::Relaxed);
                let _ = SetLayeredWindowAttributes(h, COLORREF(0), st.look.alpha, LWA_ALPHA);
                SetTimer(Some(h), TIMER_HIDE, st.look.duration_ms, None);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_HIDE => {
                let _ = KillTimer(Some(h), TIMER_HIDE);
                SetTimer(Some(h), TIMER_FADE, FADE_TICK, None);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_FADE => {
                let (alpha, steps) =
                    STATE.lock().unwrap().as_ref().map(|s| (s.look.alpha, s.look.fade_steps)).unwrap_or((ALPHA, 9));
                // згасання (типово за ~150 мс)
                let step = FADE.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                if step >= steps {
                    let _ = KillTimer(Some(h), TIMER_FADE);
                    let _ = ShowWindow(h, SW_HIDE);
                    let _ = SetLayeredWindowAttributes(h, COLORREF(0), alpha, LWA_ALPHA);
                } else {
                    let a = (alpha as u32 * (steps - step) / steps) as u8;
                    let _ = SetLayeredWindowAttributes(h, COLORREF(0), a, LWA_ALPHA);
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                paint(h, dc);
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_NCHITTEST => LRESULT(-1), // HTTRANSPARENT
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

unsafe fn paint(h: HWND, dc: HDC) {
    let Some(st) = STATE.lock().unwrap().clone() else { return };
    let lk = &st.look;
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(h, &mut rc);
        let s = |px: f32| scaled(px, st.dpi);
        let bg = CreateSolidBrush(COLORREF(lk.bg));
        FillRect(dc, &rc, bg);
        let _ = DeleteObject(bg.into());

        let family: Vec<u16> = lk.font.family.encode_utf16().chain(std::iter::once(0)).collect();
        let font = CreateFontW(
            s(lk.font.size),
            0,
            0,
            0,
            lk.font.weight as i32,
            lk.font.italic as u32,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            PCWSTR(family.as_ptr()),
        );
        let old = SelectObject(dc, font.into());
        SetBkMode(dc, TRANSPARENT);
        let cell = s(lk.cell);
        let pad = s(lk.padding);
        for i in 0..9usize {
            let x = rc.left + pad + i as i32 * cell;
            let mut r = RECT { left: x + s(4.0), top: rc.top + s(10.0), right: x + cell - s(4.0), bottom: rc.bottom - s(10.0) };
            if i == st.current {
                let accent = CreateSolidBrush(COLORREF(lk.current_bg));
                let cr = s(lk.cell_radius);
                if cr > 0 {
                    let oldb = SelectObject(dc, accent.into());
                    let oldp = SelectObject(dc, GetStockObject(NULL_PEN));
                    let _ = RoundRect(dc, r.left, r.top, r.right + 1, r.bottom + 1, 2 * cr, 2 * cr);
                    SelectObject(dc, oldp);
                    SelectObject(dc, oldb);
                } else {
                    FillRect(dc, &r, accent);
                }
                let _ = DeleteObject(accent.into());
                SetTextColor(dc, COLORREF(lk.current_fg));
            } else if st.busy.get(i).copied().unwrap_or(false) {
                SetTextColor(dc, COLORREF(lk.busy_fg));
            } else {
                SetTextColor(dc, COLORREF(lk.empty_fg));
            }
            let mut text: Vec<u16> = format!("{}", i + 1).encode_utf16().collect();
            DrawTextW(dc, &mut text, &mut r, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        SelectObject(dc, old);
        let _ = DeleteObject(font.into());

        if let Some(bc) = lk.border {
            let bw = s(lk.border_width).max(1);
            let pen = CreatePen(PS_INSIDEFRAME, bw, COLORREF(bc));
            let oldp = SelectObject(dc, pen.into());
            let oldb = SelectObject(dc, GetStockObject(NULL_BRUSH));
            let r = s(lk.radius);
            if r > 0 {
                let _ = RoundRect(dc, rc.left, rc.top, rc.right, rc.bottom, 2 * r, 2 * r);
            } else {
                let _ = Rectangle(dc, rc.left, rc.top, rc.right, rc.bottom);
            }
            SelectObject(dc, oldb);
            SelectObject(dc, oldp);
            let _ = DeleteObject(pen.into());
        }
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
        assert_eq!((lk.alpha, lk.duration_ms, lk.fade_steps), (ALPHA, 700, 9));
        // старі формули: s(30) і s(9 * 48 + 24) з цілочисельним діленням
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
        // половина білого поверх чорного
        assert_eq!(lk.busy_fg, 0x808080);
        assert!(lk.border.is_some());
        assert_eq!((lk.alpha, lk.fade_steps), (255, 1));
        assert_eq!(lk.font.family, "Geist Mono");
        let (_, y, _, _) = place(&lk, Rect::new(0, 100, 1000, 800), 96);
        assert_eq!(y, 110);
    }
}
