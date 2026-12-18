//! Animation of tiled windows (like in Hyprland): a window glides from its old place to the new one.
//!
//! A separate thread; one step is one DWM composition frame (DwmFlush), so the rate matches
//! the monitor refresh rate. Frames are sent asynchronously (SWP_ASYNCWINDOWPOS): a hung app
//! slows down neither the animator nor the core. If an app cannot keep up, intermediate frames
//! are skipped for it; otherwise its message queue would keep replaying the animation long afterwards.
//!
//! Besides movement, a job can smoothly change the window's opacity (window open, workspace
//! switch): SetLayeredWindowAttributes does not need the app's thread, so it does not block either.
//! Curves are `decor::curve::Curve` (the old easeOutQuart by default).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::decor::curve::Curve;
use crate::geom::Rect;
use crate::win;

/// Duration and curve of a single animation.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Spec {
    pub ms: u32,
    pub curve: Curve,
}

/// Smooth opacity change: alpha `from` → `to` (0…255, multiplied by the window's own opacity).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Fade {
    pub orig: win::Opacity,
    pub from: u8,
    pub to: u8,
    pub spec: Spec,
}

struct Move {
    from: Rect,
    to: Rect,
    start: Instant,
    spec: Spec,
    insets: (i32, i32, i32, i32),
    /// Last sent frame and where the window was before it (in GetWindowRect coordinates).
    sent: Option<(Rect, Rect)>,
    /// To another monitor: the window glides at its old size and takes the new one on the last frame.
    /// A size change every frame makes the app repaint every frame, which it cannot do that fast across
    /// a whole screen (the move stutters); a plain move is done by DWM without the app.
    slide: bool,
}

struct FadeRun {
    fade: Fade,
    start: Instant,
}

struct Job {
    mv: Option<Move>,
    fade: Option<FadeRun>,
    /// Current (drawn) position: a new animation starts here if the target changes.
    now: Rect,
}

struct Shared {
    jobs: Mutex<HashMap<isize, Job>>,
    wake: Condvar,
}

static SHARED: OnceLock<Shared> = OnceLock::new();
static DURATION_MS: AtomicU32 = AtomicU32::new(0);
static MOVE_CURVE: Mutex<Curve> = Mutex::new(Curve::Default);

fn shared() -> &'static Shared {
    SHARED.get_or_init(|| {
        std::thread::Builder::new().name("anim".into()).spawn(run).ok();
        Shared { jobs: Mutex::new(HashMap::new()), wake: Condvar::new() }
    })
}

/// Move animation duration; 0 means disabled.
pub fn set_duration(ms: u32) {
    DURATION_MS.store(ms.min(1000), Ordering::Relaxed);
    if ms == 0 {
        cancel_all();
    }
}

/// Move animation curve.
pub fn set_curve(c: Curve) {
    *MOVE_CURVE.lock().unwrap() = c;
}

pub fn enabled() -> bool {
    DURATION_MS.load(Ordering::Relaxed) > 0
}

/// Current move animation duration and curve.
pub fn move_spec() -> Spec {
    Spec { ms: DURATION_MS.load(Ordering::Relaxed), curve: *MOVE_CURVE.lock().unwrap() }
}

/// Glide the window to `to` (visible bounds). false if animation is disabled or the window is unsuitable;
/// then it must be placed right away.
pub fn start(h: isize, to: Rect) -> bool {
    if !enabled() {
        return false;
    }
    animate(h, None, Some(to), move_spec(), None)
}

/// Generic animation: move `from` (None: from where it is) → `to` (None: no movement) using `mv`
/// and/or the opacity change `fade`. An opacity change already in progress is kept if the new
/// job does not set one. Returns true if the animator will bring the window to `to`
/// (otherwise the caller places it; opacity is still animated if possible).
pub fn animate(h: isize, from: Option<Rect>, to: Option<Rect>, mv: Spec, fade: Option<Fade>) -> bool {
    if win::minimized(h) || win::maximized(h) || win::hung(h) {
        return false;
    }
    let (Some(frame), Some(insets)) = (win::frame_rect(h), win::insets(h)) else { return false };
    let sh = shared();
    let mut jobs = sh.jobs.lock().unwrap();
    let prev = jobs.remove(&h);
    // already moving: continue from the current point, not from what the app managed to show
    let cur = prev.as_ref().map(|j| j.now).unwrap_or(frame);
    let (prev_mv, prev_fade) = match prev {
        Some(j) => (j.mv, j.fade),
        None => (None, None),
    };
    let now = Instant::now();
    let fade = match fade {
        Some(f) if f.spec.ms > 0 => {
            win::set_alpha(h, &f.orig, f.from);
            Some(FadeRun { fade: f, start: now })
        }
        Some(f) => {
            win::set_alpha(h, &f.orig, f.to);
            None
        }
        None => prev_fade,
    };
    let mut moving = false;
    let mv = match to {
        Some(to) => {
            let from = from.unwrap_or(cur);
            // no duration, already there or no size to start from: no animation
            if mv.ms == 0 || from.near(&to, 1) || from.w <= 0 || from.h <= 0 {
                None
            } else {
                moving = true;
                let slide = (from.w, from.h) != (to.w, to.h) && win::monitor_of(from) != win::monitor_of(to);
                Some(Move { from, to, start: now, spec: mv, insets, sent: None, slide })
            }
        }
        // no new target: the movement already in progress continues
        None => prev_mv,
    };
    if mv.is_none() && fade.is_none() {
        return false;
    }
    let now_rect = mv.as_ref().map(|m| m.from).unwrap_or(cur);
    jobs.insert(h, Job { mv, fade, now: now_rect });
    sh.wake.notify_one();
    moving
}

/// Stop the window's animation (the core places it itself). Opacity jumps to its final value.
pub fn cancel(h: isize) {
    if let Some(sh) = SHARED.get()
        && let Some(j) = sh.jobs.lock().unwrap().remove(&h)
    {
        finish_fade(h, &j);
    }
}

pub fn cancel_all() {
    if let Some(sh) = SHARED.get() {
        let jobs: Vec<(isize, Job)> = sh.jobs.lock().unwrap().drain().collect();
        for (h, j) in &jobs {
            finish_fade(*h, j);
        }
    }
}

fn finish_fade(h: isize, j: &Job) {
    if let Some(f) = &j.fade
        && win::exists(h)
    {
        win::set_alpha(h, &f.fade.orig, f.fade.to);
    }
}

/// The window is still moving.
pub fn active(h: isize) -> bool {
    SHARED.get().map(|sh| sh.jobs.lock().unwrap().get(&h).is_some_and(|j| j.mv.is_some())).unwrap_or(false)
}

/// The window's opacity is still changing.
pub fn fading(h: isize) -> bool {
    SHARED.get().map(|sh| sh.jobs.lock().unwrap().get(&h).is_some_and(|j| j.fade.is_some())).unwrap_or(false)
}

fn lerp(a: Rect, b: Rect, k: f32) -> Rect {
    let f = |x: i32, y: i32| x + ((y - x) as f32 * k).round() as i32;
    // a curve with overshoot (y > 1 or < 0) must not produce a zero or negative size
    Rect::new(f(a.x, b.x), f(a.y, b.y), f(a.w, b.w).max(1), f(a.h, b.h).max(1))
}

/// `from`'s size, its center going from `from`'s center to `to`'s.
fn slide(from: Rect, to: Rect, k: f32) -> Rect {
    let ((ax, ay), (bx, by)) = (from.center(), to.center());
    let f = |a: i32, b: i32| a + ((b - a) as f32 * k).round() as i32;
    Rect::new(f(ax, bx) - from.w / 2, f(ay, by) - from.h / 2, from.w, from.h)
}

fn raw(r: Rect, ins: (i32, i32, i32, i32)) -> Rect {
    Rect::new(r.x - ins.0, r.y - ins.1, r.w + ins.0 + ins.2, r.h + ins.1 + ins.3)
}

fn progress(start: Instant, ms: u32) -> f32 {
    (start.elapsed().as_secs_f32() * 1000.0 / ms.max(1) as f32).min(1.0)
}

/// One movement frame. false when the movement is finished.
fn step_move(h: isize, m: &mut Move, now: &mut Rect) -> bool {
    let t = progress(m.start, m.spec.ms);
    let last = t >= 1.0;
    let r = if last {
        m.to
    } else if m.slide {
        slide(m.from, m.to, m.spec.curve.at(t))
    } else {
        lerp(m.from, m.to, m.spec.curve.at(t))
    };
    *now = r;
    // the app has not processed the previous frame yet (the window is where it was): skip this one,
    // unless it is the last. A window at its minimum size also counts as "processed", even if off target.
    let cur = win::window_rect(h);
    if !last
        && let (Some((sent, before)), Some(cur)) = (m.sent, cur)
        && cur == before
        && sent != before
    {
        return true;
    }
    win::set_frame(h, r, m.insets);
    m.sent = cur.map(|c| (raw(r, m.insets), c));
    !last
}

/// One opacity frame. false when finished.
fn step_fade(h: isize, f: &FadeRun) -> bool {
    let t = progress(f.start, f.fade.spec.ms);
    let k = f.fade.spec.curve.at(t).clamp(0.0, 1.0);
    let (a, b) = (f.fade.from as f32, f.fade.to as f32);
    let alpha = if t >= 1.0 { f.fade.to } else { (a + (b - a) * k).round().clamp(0.0, 255.0) as u8 };
    win::set_alpha(h, &f.fade.orig, alpha);
    t < 1.0
}

fn run() {
    let sh = shared();
    loop {
        {
            let mut jobs = sh.jobs.lock().unwrap();
            while jobs.is_empty() {
                jobs = sh.wake.wait(jobs).unwrap();
            }
        }
        // wait for the next composition frame; ~120 Hz if DWM is unavailable
        if unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }.is_err() {
            std::thread::sleep(Duration::from_millis(8));
        }
        let mut jobs = sh.jobs.lock().unwrap();
        jobs.retain(|&h, j| {
            if !win::exists(h) {
                return false;
            }
            if let Some(m) = j.mv.as_mut()
                && !step_move(h, m, &mut j.now)
            {
                j.mv = None;
            }
            if let Some(f) = j.fade.as_ref()
                && !step_fade(h, f)
            {
                j.fade = None;
            }
            j.mv.is_some() || j.fade.is_some()
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slide_keeps_the_size_and_moves_the_center() {
        let (from, to) = (Rect::new(0, 0, 1000, 600), Rect::new(-1080, 200, 1000, 1800));
        assert_eq!(slide(from, to, 0.0), from);
        let mid = slide(from, to, 0.5);
        assert_eq!((mid.w, mid.h), (1000, 600));
        assert_eq!(mid.center(), ((500 - 580) / 2, (300 + 1100) / 2));
        assert_eq!(slide(from, to, 1.0).center(), to.center());
    }

    #[test]
    fn easing_and_lerp() {
        let ease = Curve::Default;
        assert_eq!(ease.at(0.0), 0.0);
        assert_eq!(ease.at(1.0), 1.0);
        assert!(ease.at(0.5) > 0.9); // most of the way is covered at the start
        let (a, b) = (Rect::new(0, 0, 100, 100), Rect::new(100, 50, 300, 200));
        assert_eq!(lerp(a, b, 0.0), a);
        assert_eq!(lerp(a, b, 1.0), b);
        assert_eq!(lerp(a, b, 0.5), Rect::new(50, 25, 200, 150));
        assert_eq!(raw(Rect::new(10, 10, 100, 100), (7, 0, 7, 7)), Rect::new(3, 10, 114, 107));
        // overshoot does not produce a zero size
        assert_eq!(lerp(Rect::new(0, 0, 100, 100), Rect::new(0, 0, 10, 10), 1.5).w, 1);
        assert_eq!(move_spec().curve, Curve::Default);
    }
}
