//! Frame clock for the animations drawn by our own windows (launcher, popups, dock, OSD).
//! One thread waits for every composition frame (DwmFlush: the display's refresh rate, so
//! 180 times a second on a 180 Hz monitor) and posts `WM_FRAME` to each window that is
//! animating. A window gets the next frame only after it has handled the previous one, so a
//! busy thread is never flooded. Window timers could not do this: they fire at most every
//! ~15.6 ms (64 fps), whatever the monitor. Animations take their progress from the time
//! elapsed, not from the number of frames, so they last as long on any monitor.

use std::collections::HashMap;
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::win;

/// Posted to a window once per display frame while it animates.
pub const WM_FRAME: u32 = WM_APP + 0x3F0;

struct Clock {
    /// Animating windows: whether a frame is posted and not yet handled.
    subs: Mutex<HashMap<isize, bool>>,
    wake: Condvar,
}

fn clock() -> &'static Clock {
    static C: OnceLock<Clock> = OnceLock::new();
    C.get_or_init(|| {
        std::thread::Builder::new().name("frames".into()).spawn(run).ok();
        Clock { subs: Mutex::new(HashMap::new()), wake: Condvar::new() }
    })
}

/// Send `hwnd` a `WM_FRAME` every display frame until `stop`.
pub fn start(hwnd: isize) {
    let c = clock();
    c.subs.lock().unwrap().entry(hwnd).or_insert(false);
    c.wake.notify_one();
}

pub fn stop(hwnd: isize) {
    clock().subs.lock().unwrap().remove(&hwnd);
}

/// Call when handling `WM_FRAME`: the window is ready for the next one.
pub fn handled(hwnd: isize) {
    if let Some(posted) = clock().subs.lock().unwrap().get_mut(&hwnd) {
        *posted = false;
    }
}

fn run() {
    let c = clock();
    loop {
        {
            let mut subs = c.subs.lock().unwrap();
            while subs.is_empty() {
                subs = c.wake.wait(subs).unwrap();
            }
        }
        let t = Instant::now();
        // the next composition frame; ~120 Hz if DWM is unavailable or returns at once
        let flushed = unsafe { windows::Win32::Graphics::Dwm::DwmFlush() }.is_ok();
        if !flushed || t.elapsed() < Duration::from_micros(500) {
            std::thread::sleep(Duration::from_millis(8));
        }
        c.subs.lock().unwrap().retain(|&h, posted| {
            if *posted {
                return true;
            }
            // a destroyed window cannot take messages: forget it
            let ok = unsafe { PostMessageW(Some(win::hwnd(h)), WM_FRAME, WPARAM(0), LPARAM(0)) }.is_ok();
            *posted = ok;
            ok
        });
    }
}

/// Opacity of a fade-in `ms` after it started: `from`, plus `step` every 12 ms (the units of
/// the launcher theme's `fade_from` / `fade_step`), up to 255. `step` 0: no fade.
pub fn fade_in(from: u8, step: u8, ms: f32) -> u8 {
    if step == 0 {
        return 255;
    }
    (from as f32 + step as f32 * ms / 12.0).clamp(0.0, 255.0) as u8
}

/// Exponential smoothing that does not depend on the frame rate: `per_16ms` of the remaining
/// distance is covered every 16 ms, in as many frames as the display gives.
pub fn smooth(per_16ms: f32, dt_ms: f32) -> f32 {
    1.0 - (1.0 - per_16ms.clamp(0.0, 1.0)).powf(dt_ms.max(0.0) / 16.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fade_in_follows_time_not_frames() {
        // the launcher's defaults: 60, +65 every 12 ms → full after ~36 ms
        assert_eq!(fade_in(60, 65, 0.0), 60);
        assert_eq!(fade_in(60, 65, 12.0), 125);
        assert_eq!(fade_in(60, 65, 36.0), 255);
        assert_eq!(fade_in(60, 65, 500.0), 255);
        assert_eq!(fade_in(60, 0, 0.0), 255);
    }

    #[test]
    fn smoothing_is_the_same_at_any_frame_rate() {
        // 16 ms in one 60 Hz frame or in three 180 Hz frames ends at the same place
        let one = smooth(0.45, 16.0);
        let mut left = 1.0f32;
        for _ in 0..3 {
            left -= left * smooth(0.45, 16.0 / 3.0);
        }
        assert!((one - 0.45).abs() < 1e-6);
        assert!(((1.0 - left) - one).abs() < 1e-5);
    }
}
