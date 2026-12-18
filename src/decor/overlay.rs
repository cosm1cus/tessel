//! Overlay border around the focused window (`[decor.border] mode = "overlay"`).
//!
//! A layered core window placed right above the target in Z order: lets the mouse through (WS_EX_TRANSPARENT),
//! never activates (WS_EX_NOACTIVATE), is hidden from Alt+Tab (WS_EX_TOOLWINDOW).
//! It lives on its own thread with its own message queue. The target is tracked with a WinEvent
//! EVENT_OBJECT_LOCATIONCHANGE hook for its process only (no polling), so it follows the window even during
//! animations and dragging. Drawn in software into a 32-bit DIB (UpdateLayeredWindow);
//! only the pixels of the border band are computed, the rest stays transparent. The DIB is kept only for
//! gradient rotation; otherwise it is freed right after the update.

use std::cell::RefCell;
use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::geom::Rect;
use crate::theme::Rgba;
use crate::win::{self, hwnd, val};

/// How to draw the border.
#[derive(Clone, Debug, PartialEq)]
pub struct Style {
    /// Width, px at 100% (multiplied by the window's DPI).
    pub width: f32,
    /// Radius of the inner edge (the window's corners), px at 100%.
    pub radius: f32,
    /// Gradient (position 0…1, color).
    pub stops: Vec<(f32, Rgba)>,
    /// Gradient direction, degrees (0 = left to right, 90 = top to bottom).
    pub angle: f32,
    /// One full gradient rotation takes this many ms; 0 means no rotation.
    pub rotate_ms: u32,
}

static WANT: Mutex<Option<(isize, Style)>> = Mutex::new(None);
static HWND_OV: AtomicIsize = AtomicIsize::new(0);
static STARTED: AtomicBool = AtomicBool::new(false);

const WM_OV_UPDATE: u32 = WM_APP + 21;
const TIMER_ROTATE: usize = 1;
/// A last look at the target once it stopped moving: a location event can be missed (one that came in while
/// the border was busy redrawing), and without it the border would stay where the window was.
const TIMER_SETTLE: usize = 2;
const SETTLE_MS: u32 = 120;
/// Rotation frame, ~30 Hz, not every display frame (`frames`): each frame redraws and uploads
/// a bitmap the size of the window, and a turn of several seconds looks no smoother at 180 Hz.
/// The angle follows the time, so the speed does not depend on this.
const ROTATE_FRAME_MS: u32 = 33;

/// Show the border around `target` (or hide it: `None`). Callable from any thread;
/// does nothing if nothing changed.
pub fn set(want: Option<(isize, Style)>) {
    {
        let mut w = WANT.lock().unwrap();
        if *w == want {
            return;
        }
        *w = want;
    }
    if !STARTED.load(Ordering::SeqCst) {
        if WANT.lock().unwrap().is_none() {
            return;
        }
        STARTED.store(true, Ordering::SeqCst);
        if std::thread::Builder::new().name("border".into()).spawn(run).is_err() {
            crate::log::error("border: failed to start the thread");
        }
        return;
    }
    poke();
}

/// Tell the border thread to re-read the target (the window may have changed state: minimized, cloaked).
pub fn poke() {
    let h = HWND_OV.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(hwnd(h)), WM_OV_UPDATE, WPARAM(0), LPARAM(0));
        }
    }
}

/// State of the border thread.
struct Ov {
    hwnd: HWND,
    target: isize,
    style: Option<Style>,
    hook: HWINEVENTHOOK,
    shown: bool,
    /// Where the border is now and how big (screen coordinates).
    rect: Rect,
    /// Cached DIB (only for rotation).
    dib: Option<Dib>,
    rotating: bool,
    t0: Instant,
}

thread_local! {
    static OV: RefCell<Option<Ov>> = const { RefCell::new(None) };
}

fn run() {
    unsafe {
        let hinst = GetModuleHandleW(PCWSTR::null()).map(|m| HINSTANCE(m.0)).unwrap_or_default();
        let class = w!("TesselBorder");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let h = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
            class,
            w!("tessel border"),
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
        let Ok(h) = h else {
            // STARTED stays true: don't retry on every batch
            crate::log::error("border: failed to create the window, no overlay border");
            return;
        };
        OV.with(|o| {
            *o.borrow_mut() = Some(Ov {
                hwnd: h,
                target: 0,
                style: None,
                hook: HWINEVENTHOOK::default(),
                shown: false,
                rect: Rect::default(),
                dib: None,
                rotating: false,
                t0: Instant::now(),
            })
        });
        HWND_OV.store(val(h), Ordering::SeqCst);
        sync(true);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_OV_UPDATE => {
            sync(true);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_ROTATE => {
            sync(true);
            LRESULT(0)
        }
        WM_TIMER if wp.0 == TIMER_SETTLE => {
            unsafe {
                let _ = KillTimer(Some(h), TIMER_SETTLE);
            }
            sync(true);
            LRESULT(0)
        }
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        _ => unsafe { DefWindowProcW(h, m, wp, lp) },
    }
}

unsafe extern "system" fn on_location(_: HWINEVENTHOOK, _: u32, h: HWND, id_obj: i32, id_child: i32, _: u32, _: u32) {
    // OBJID_WINDOW = 0, CHILDID_SELF = 0
    if id_obj != 0 || id_child != 0 {
        return;
    }
    let Some((target, ov)) = OV.with(|o| o.try_borrow().ok().and_then(|o| o.as_ref().map(|o| (o.target, o.hwnd)))) else {
        // the border is in the middle of an update: look again right after it instead of losing the move
        poke();
        return;
    };
    if target != 0 && val(h) == target {
        sync(false);
        unsafe {
            SetTimer(Some(ov), TIMER_SETTLE, SETTLE_MS, None);
        }
    }
}

/// Bring the border in line with the desired state. `full`: re-read the target and the style.
fn sync(full: bool) {
    OV.with(|cell| {
        let Ok(mut guard) = cell.try_borrow_mut() else {
            poke(); // busy: run again once the current update is done
            return;
        };
        let Some(ov) = guard.as_mut() else { return };
        if full {
            let want = WANT.lock().unwrap().clone();
            match want {
                None => {
                    ov.set_target(0);
                    ov.style = None;
                }
                Some((t, style)) => {
                    ov.set_target(t);
                    if ov.style.as_ref() != Some(&style) {
                        ov.style = Some(style);
                        ov.rect = Rect::default(); // redraw
                    }
                }
            }
        }
        ov.update(full);
    });
}

impl Ov {
    fn set_target(&mut self, t: isize) {
        if t == self.target {
            return;
        }
        unsafe {
            if !self.hook.is_invalid() {
                let _ = UnhookWinEvent(self.hook);
                self.hook = HWINEVENTHOOK::default();
            }
            self.target = t;
            self.rect = Rect::default();
            if t != 0 {
                let pid = win::pid(t);
                self.hook = SetWinEventHook(
                    EVENT_OBJECT_LOCATIONCHANGE,
                    EVENT_OBJECT_LOCATIONCHANGE,
                    None,
                    Some(on_location),
                    pid,
                    0,
                    WINEVENT_OUTOFCONTEXT,
                );
                if self.hook.is_invalid() {
                    crate::log::debug(format!("border: failed to track window {t:#x}"));
                }
            }
        }
    }

    fn hide(&mut self) {
        if self.shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
            self.shown = false;
        }
        self.rect = Rect::default();
        self.dib = None;
        self.set_rotating(false);
    }

    fn set_rotating(&mut self, on: bool) {
        if on == self.rotating {
            return;
        }
        self.rotating = on;
        unsafe {
            if on {
                SetTimer(Some(self.hwnd), TIMER_ROTATE, ROTATE_FRAME_MS, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_ROTATE);
            }
        }
    }

    fn update(&mut self, full: bool) {
        let t = self.target;
        let Some(style) = self.style.clone() else {
            self.hide();
            return;
        };
        if t == 0 || !win::exists(t) || win::minimized(t) || !win::visible(t) || win::cloaked(t) != 0 {
            self.hide();
            return;
        }
        let Some(fr) = win::frame_rect(t) else {
            self.hide();
            return;
        };
        // the monitor's DPI, not the window's: for a DPI-unaware app GetDpiForWindow returns 96
        let dpi = unsafe {
            let (mut x, mut y) = (96u32, 96u32);
            let m = MonitorFromWindow(hwnd(t), MONITOR_DEFAULTTONEAREST);
            let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut x, &mut y);
            x
        };
        let k = if dpi == 0 { 1.0 } else { dpi as f32 / 96.0 };
        let bw = (style.width * k).round().max(1.0) as i32;
        let radius = (style.radius * k).max(0.0);
        let r = Rect::new(fr.x - bw, fr.y - bw, fr.w + 2 * bw, fr.h + 2 * bw);
        if r.w <= 2 * bw || r.h <= 2 * bw {
            self.hide();
            return;
        }
        let rotate = style.rotate_ms > 0;
        let resized = r.w != self.rect.w || r.h != self.rect.h;
        let redraw = resized || (rotate && full);
        unsafe {
            if redraw {
                let angle = if rotate {
                    let ms = self.t0.elapsed().as_millis() as u64 % style.rotate_ms as u64;
                    style.angle + 360.0 * ms as f32 / style.rotate_ms as f32
                } else {
                    style.angle
                };
                if resized || self.dib.is_none() {
                    self.dib = Dib::new(r.w, r.h);
                }
                let Some(dib) = self.dib.as_mut() else {
                    self.hide();
                    return;
                };
                render_ring(dib.pixels(), r.w, r.h, bw as f32, radius, &style.stops, angle);
                dib.present(self.hwnd, r);
                if !rotate {
                    self.dib = None; // DWM keeps its own copy, we no longer need the DIB
                }
            }
            // Z order: right above the target
            let after = z_after(self.hwnd, hwnd(t));
            let mut flags = SWP_NOACTIVATE | SWP_NOSIZE | SWP_NOOWNERZORDER;
            if !self.shown {
                flags |= SWP_SHOWWINDOW;
            }
            if r.x == self.rect.x && r.y == self.rect.y && !redraw {
                flags |= SWP_NOMOVE;
            }
            if after.is_none() {
                flags |= SWP_NOZORDER;
            }
            if flags.contains(SWP_NOMOVE) && flags.contains(SWP_NOZORDER) && self.shown {
                // nothing changed
            } else {
                let _ = SetWindowPos(self.hwnd, after, r.x, r.y, 0, 0, flags);
            }
        }
        self.shown = true;
        self.rect = r;
        self.set_rotating(rotate);
    }
}

fn topmost(h: HWND) -> bool {
    win::ex_style(val(h)).contains(WS_EX_TOPMOST)
}

/// Where to insert the border so it sits right above the target. `None`: already there.
fn z_after(ov: HWND, target: HWND) -> Option<HWND> {
    let prev = unsafe { GetWindow(target, GW_HWNDPREV) }.ok().filter(|p| !p.is_invalid());
    if prev == Some(ov) {
        return None;
    }
    if topmost(target) {
        return Some(prev.unwrap_or(HWND_TOPMOST));
    }
    if topmost(ov) {
        // the target is no longer topmost: first remove topmost from the border
        unsafe {
            let _ = SetWindowPos(ov, Some(HWND_NOTOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
    Some(match prev {
        Some(p) if !topmost(p) => p,
        _ => HWND_TOP,
    })
}

/// 32-bit DIB (BGRA, premultiplied), top-down.
struct Dib {
    bmp: HBITMAP,
    bits: *mut u32,
    w: i32,
    h: i32,
}

impl Dib {
    fn new(w: i32, h: i32) -> Option<Dib> {
        let bmi = BITMAPINFO {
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
        let mut bits: *mut c_void = std::ptr::null_mut();
        let bmp = unsafe { CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }.ok()?;
        if bits.is_null() {
            unsafe {
                let _ = DeleteObject(bmp.into());
            }
            return None;
        }
        Some(Dib { bmp, bits: bits as *mut u32, w, h })
    }

    fn pixels(&mut self) -> &mut [u32] {
        // SAFETY: CreateDIBSection allocated w*h 32-bit pixels; they live as long as bmp
        unsafe { std::slice::from_raw_parts_mut(self.bits, (self.w * self.h) as usize) }
    }

    /// Show the contents in the layered window at `r`.
    unsafe fn present(&self, ov: HWND, r: Rect) {
        unsafe {
            let screen = GetDC(None);
            let mem = CreateCompatibleDC(Some(screen));
            let old = SelectObject(mem, self.bmp.into());
            let pt = POINT { x: r.x, y: r.y };
            let size = SIZE { cx: r.w, cy: r.h };
            let src = POINT { x: 0, y: 0 };
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                BlendFlags: 0,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
            };
            let _ = UpdateLayeredWindow(
                ov,
                Some(screen),
                Some(&pt),
                Some(&size),
                Some(mem),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
            SelectObject(mem, old);
            let _ = DeleteDC(mem);
            ReleaseDC(None, screen);
        }
    }
}

impl Drop for Dib {
    fn drop(&mut self) {
        unsafe {
            let _ = DeleteObject(self.bmp.into());
        }
    }
}

/// Signed distance to a rounded rectangle (center, half sizes, radius).
fn sd_round_rect(px: f32, py: f32, cx: f32, cy: f32, hw: f32, hh: f32, r: f32) -> f32 {
    let r = r.min(hw).min(hh).max(0.0);
    let qx = (px - cx).abs() - (hw - r);
    let qy = (py - cy).abs() - (hh - r);
    let (ox, oy) = (qx.max(0.0), qy.max(0.0));
    (ox * ox + oy * oy).sqrt() + qx.max(qy).min(0.0) - r
}

/// Gradient color at `t` (0…1); colors between stops are interpolated linearly.
fn sample(stops: &[(f32, Rgba)], t: f32) -> Rgba {
    match stops {
        [] => Rgba::default(),
        [(_, c)] => *c,
        _ => {
            if t <= stops[0].0 {
                return stops[0].1;
            }
            for w in stops.windows(2) {
                let ((p0, c0), (p1, c1)) = (w[0], w[1]);
                if t <= p1 {
                    let k = if p1 > p0 { (t - p0) / (p1 - p0) } else { 1.0 };
                    let m = |a: f32, b: f32| a + (b - a) * k;
                    return Rgba { r: m(c0.r, c1.r), g: m(c0.g, c1.g), b: m(c0.b, c1.b), a: m(c0.a, c1.a) };
                }
            }
            stops[stops.len() - 1].1
        }
    }
}

/// Draws the border ring into a `w`×`h` buffer (BGRA premultiplied). The inner edge is the window
/// (inset by `bw` from the buffer edge, radius `radius`), the outer edge is the buffer edge.
/// Pixels inside the window are left untouched (as they are; in a new DIB they are zeros).
pub fn render_ring(buf: &mut [u32], w: i32, h: i32, bw: f32, radius: f32, stops: &[(f32, Rgba)], angle: f32) {
    if w <= 0 || h <= 0 || buf.len() < (w * h) as usize {
        return;
    }
    let mut sorted: Vec<(f32, Rgba)> = stops.to_vec();
    sorted.sort_by(|a, b| a.0.total_cmp(&b.0));
    // color table along the gradient
    let lut: Vec<Rgba> = (0..256).map(|i| sample(&sorted, i as f32 / 255.0)).collect();
    let (cx, cy) = (w as f32 / 2.0, h as f32 / 2.0);
    let (sin, cos) = angle.to_radians().sin_cos();
    let reach = (cx * cos).abs() + (cy * sin).abs();
    let r_out = if radius > 0.0 { radius + bw } else { 0.0 };
    let band = ((bw + radius).ceil() as i32 + 1).min(w.max(h));
    let mut px = |x: i32, y: i32| {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let d_out = sd_round_rect(fx, fy, cx, cy, cx, cy, r_out);
        let d_in = sd_round_rect(fx, fy, cx, cy, cx - bw, cy - bw, radius);
        let cov = (0.5 - d_out).clamp(0.0, 1.0) * (0.5 + d_in).clamp(0.0, 1.0);
        let v = if cov <= 0.0 {
            0
        } else {
            let proj = (fx - cx) * cos + (fy - cy) * sin;
            let t = if reach > 0.0 { 0.5 + proj / (2.0 * reach) } else { 0.5 };
            let c = lut[(t.clamp(0.0, 1.0) * 255.0).round() as usize];
            let a = (c.a * cov).clamp(0.0, 1.0);
            let ch = |v: f32| (v.clamp(0.0, 1.0) * a * 255.0).round() as u32;
            ((a * 255.0).round() as u32) << 24 | ch(c.r) << 16 | ch(c.g) << 8 | ch(c.b)
        };
        buf[(y * w + x) as usize] = v;
    };
    for y in 0..h {
        if y < band || y >= h - band {
            for x in 0..w {
                px(x, y);
            }
        } else {
            for x in 0..band.min(w) {
                px(x, y);
            }
            for x in (w - band).max(band)..w {
                px(x, y);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn alpha(v: u32) -> u32 {
        v >> 24
    }

    #[test]
    fn ring_covers_edges_only() {
        let (w, h) = (100, 60);
        let mut buf = vec![0u32; (w * h) as usize];
        let red = vec![(0.0, Rgba::hex(0xff0000, 1.0))];
        render_ring(&mut buf, w, h, 3.0, 8.0, &red, 0.0);
        let at = |x: i32, y: i32| buf[(y * w + x) as usize];
        // middle of the top band: fully opaque, red (premultiplied BGRA)
        assert_eq!(at(50, 1), 0xffff0000);
        assert_eq!(alpha(at(1, 30)), 255);
        // inside the window: empty
        assert_eq!(at(50, 30), 0);
        assert_eq!(at(50, 4), 0);
        // beyond a rounded corner: empty
        assert_eq!(at(0, 0), 0);
    }

    #[test]
    fn square_ring_and_gradient() {
        let (w, h) = (40, 40);
        let mut buf = vec![0u32; (w * h) as usize];
        let st = vec![(0.0, Rgba::hex(0x0000ff, 1.0)), (1.0, Rgba::hex(0xff0000, 1.0))];
        render_ring(&mut buf, w, h, 2.0, 0.0, &st, 0.0);
        let at = |x: i32, y: i32| buf[(y * w + x) as usize];
        // square corners: the corner is filled
        assert_eq!(alpha(at(0, 0)), 255);
        // blue on the left, red on the right
        assert!(at(0, 20) & 0xff > 0xf0 && (at(0, 20) >> 16) & 0xff < 0x10);
        assert!((at(39, 20) >> 16) & 0xff > 0xf0 && at(39, 20) & 0xff < 0x10);
        assert_eq!(at(20, 20), 0);
    }

    #[test]
    fn gradient_sampling() {
        let st = vec![(0.0, Rgba::hex(0x000000, 1.0)), (1.0, Rgba::hex(0xffffff, 0.0))];
        let m = sample(&st, 0.5);
        assert!((m.r - 0.5).abs() < 1e-6 && (m.a - 0.5).abs() < 1e-6);
        assert_eq!(sample(&st, -1.0), st[0].1);
        assert_eq!(sample(&st, 2.0), st[1].1);
        assert_eq!(sample(&[], 0.5), Rgba::default());
    }
}
