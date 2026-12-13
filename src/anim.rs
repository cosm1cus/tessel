//! Анімація тайлових вікон (як у Hyprland): вікно пливе зі старого місця в нове.
//!
//! Окремий потік, крок — один кадр композиції DWM (DwmFlush), тож частота збігається з
//! частотою монітора. Кадри йдуть асинхронно (SWP_ASYNCWINDOWPOS): завислий застосунок
//! не гальмує ні аніматор, ні ядро. Якщо застосунок не встигає за кадрами, проміжні кадри
//! для нього пропускаються — інакше черга повідомлень відтворювала б анімацію ще довго потому.
//!
//! Крім руху, завдання може плавно міняти прозорість вікна (поява вікна, перемикання
//! воркспейсу): SetLayeredWindowAttributes не потребує потоку застосунку, тож теж не блокує.
//! Криві — `decor::curve::Curve` (за замовчуванням — стара easeOutQuart).

use std::collections::HashMap;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::decor::curve::Curve;
use crate::geom::Rect;
use crate::win;

/// Тривалість і крива однієї анімації.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Spec {
    pub ms: u32,
    pub curve: Curve,
}

/// Плавна зміна прозорості: альфа `from` → `to` (0…255, множиться на власну прозорість вікна).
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
    /// Останній надісланий кадр і де було вікно перед ним (у координатах GetWindowRect).
    sent: Option<(Rect, Rect)>,
}

struct FadeRun {
    fade: Fade,
    start: Instant,
}

struct Job {
    mv: Option<Move>,
    fade: Option<FadeRun>,
    /// Поточна (намальована) позиція — звідси стартує нова анімація, якщо ціль змінилась.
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

/// Тривалість анімації переміщення; 0 — вимкнено.
pub fn set_duration(ms: u32) {
    DURATION_MS.store(ms.min(1000), Ordering::Relaxed);
    if ms == 0 {
        cancel_all();
    }
}

/// Крива анімації переміщення.
pub fn set_curve(c: Curve) {
    *MOVE_CURVE.lock().unwrap() = c;
}

pub fn enabled() -> bool {
    DURATION_MS.load(Ordering::Relaxed) > 0
}

/// Поточні тривалість і крива анімації переміщення.
pub fn move_spec() -> Spec {
    Spec { ms: DURATION_MS.load(Ordering::Relaxed), curve: *MOVE_CURVE.lock().unwrap() }
}

/// Повести вікно до `to` (видимі межі). false — анімація вимкнена або вікно не підходить,
/// тоді ставити треба одразу.
pub fn start(h: isize, to: Rect) -> bool {
    if !enabled() {
        return false;
    }
    animate(h, None, Some(to), move_spec(), None)
}

/// Загальна анімація: рух `from` (None — звідки є) → `to` (None — без руху) за `mv`
/// і/або зміна прозорості `fade`. Прозорість, що вже змінюється, не губиться, якщо нове
/// завдання її не задає. Повертає true, якщо вікно до `to` доведе аніматор
/// (інакше ставити треба самому; прозорість при цьому все одно анімується, якщо можна).
pub fn animate(h: isize, from: Option<Rect>, to: Option<Rect>, mv: Spec, fade: Option<Fade>) -> bool {
    if win::minimized(h) || win::maximized(h) || win::hung(h) {
        return false;
    }
    let (Some(frame), Some(insets)) = (win::frame_rect(h), win::insets(h)) else { return false };
    let sh = shared();
    let mut jobs = sh.jobs.lock().unwrap();
    let prev = jobs.remove(&h);
    // уже летить — продовжуємо з поточної точки, а не з того, що встиг показати застосунок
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
            // зовсім далеко (інший монітор) або з нуля — без анімації
            if mv.ms == 0 || from.near(&to, 1) || from.w <= 0 || from.h <= 0 {
                None
            } else {
                moving = true;
                Some(Move { from, to, start: now, spec: mv, insets, sent: None })
            }
        }
        // без нової цілі — рух, що вже йде, продовжується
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

/// Зупинити анімацію вікна (ядро ставить його саме). Прозорість одразу стає кінцевою.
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

/// Вікно ще рухається.
pub fn active(h: isize) -> bool {
    SHARED.get().map(|sh| sh.jobs.lock().unwrap().get(&h).is_some_and(|j| j.mv.is_some())).unwrap_or(false)
}

/// Прозорість вікна ще змінюється.
pub fn fading(h: isize) -> bool {
    SHARED.get().map(|sh| sh.jobs.lock().unwrap().get(&h).is_some_and(|j| j.fade.is_some())).unwrap_or(false)
}

fn lerp(a: Rect, b: Rect, k: f32) -> Rect {
    let f = |x: i32, y: i32| x + ((y - x) as f32 * k).round() as i32;
    // крива з перельотом (y > 1 або < 0) не повинна давати нульовий чи від'ємний розмір
    Rect::new(f(a.x, b.x), f(a.y, b.y), f(a.w, b.w).max(1), f(a.h, b.h).max(1))
}

fn raw(r: Rect, ins: (i32, i32, i32, i32)) -> Rect {
    Rect::new(r.x - ins.0, r.y - ins.1, r.w + ins.0 + ins.2, r.h + ins.1 + ins.3)
}

fn progress(start: Instant, ms: u32) -> f32 {
    (start.elapsed().as_secs_f32() * 1000.0 / ms.max(1) as f32).min(1.0)
}

/// Один кадр руху. false — рух закінчено.
fn step_move(h: isize, m: &mut Move, now: &mut Rect) -> bool {
    let t = progress(m.start, m.spec.ms);
    let last = t >= 1.0;
    let r = if last { m.to } else { lerp(m.from, m.to, m.spec.curve.at(t)) };
    *now = r;
    // застосунок ще не обробив попередній кадр (вікно стоїть, де стояло) — цей пропускаємо,
    // крім останнього. Вікно з мінімальним розміром теж «обробило», хоч і не туди.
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

/// Один кадр прозорості. false — закінчено.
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
        // чекаємо наступного кадру композиції; якщо DWM недоступний — ~120 Гц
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
    fn easing_and_lerp() {
        let ease = Curve::Default;
        assert_eq!(ease.at(0.0), 0.0);
        assert_eq!(ease.at(1.0), 1.0);
        assert!(ease.at(0.5) > 0.9); // більша частина шляху — на початку
        let (a, b) = (Rect::new(0, 0, 100, 100), Rect::new(100, 50, 300, 200));
        assert_eq!(lerp(a, b, 0.0), a);
        assert_eq!(lerp(a, b, 1.0), b);
        assert_eq!(lerp(a, b, 0.5), Rect::new(50, 25, 200, 150));
        assert_eq!(raw(Rect::new(10, 10, 100, 100), (7, 0, 7, 7)), Rect::new(3, 10, 114, 107));
        // перельот не дає нульового розміру
        assert_eq!(lerp(Rect::new(0, 0, 100, 100), Rect::new(0, 0, 10, 10), 1.5).w, 1);
        assert_eq!(move_spec().curve, Curve::Default);
    }
}
