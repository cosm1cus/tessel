//! Responsiveness watch for the core's main loop.
//!
//! The main loop marks the start and end of every batch of messages. A batch that takes
//! longer than [`SLOW_MS`] is logged when it ends; a batch that is still running after
//! [`STUCK_MS`] is logged by a separate thread while it is stuck (a hung window can block
//! a Win32 call for a long time, and then the batch would never end to report itself).
//! Every [`STATS_EVERY`] the thread also logs the process memory and handle count, so a
//! slow leak or a swapped-out core shows up in the log.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::{GetCurrentProcess, GetProcessHandleCount};

/// A batch slower than this is logged when it ends.
pub const SLOW_MS: u64 = 250;
/// A batch running longer than this is logged while it is still running.
pub const STUCK_MS: u64 = 2000;
/// How often the memory line is written.
pub const STATS_EVERY: Duration = Duration::from_secs(30 * 60);

/// GetTickCount64 when the current batch started; 0 when the loop is idle.
static BUSY_SINCE: AtomicU64 = AtomicU64::new(0);
/// What the current batch contains (for the log).
static WHAT: Mutex<String> = Mutex::new(String::new());
/// The step of the batch running now ("layout", "border"…), so a stuck line says where it is stuck.
static STEP: Mutex<&'static str> = Mutex::new("");

/// The batch goes on to `step` (shown in slow/stuck lines).
pub fn step(step: &'static str) {
    if let Ok(mut s) = STEP.lock() {
        *s = step;
    }
}

/// "Tick" or "Tick (in border)".
fn what_now() -> String {
    let what = WHAT.lock().map(|w| w.clone()).unwrap_or_default();
    match STEP.lock().map(|s| *s).unwrap_or("") {
        "" => what,
        s => format!("{what} (in {s})"),
    }
}

fn now() -> u64 {
    unsafe { GetTickCount64() }
}

/// The main loop starts a batch.
pub fn begin(what: String) {
    if let Ok(mut w) = WHAT.lock() {
        *w = what;
    }
    step("");
    BUSY_SINCE.store(now(), Ordering::SeqCst);
}

/// The batch is done. Logs it if it was slow.
pub fn end() {
    let since = BUSY_SINCE.swap(0, Ordering::SeqCst);
    if since == 0 {
        return;
    }
    let ms = now().saturating_sub(since);
    if ms >= SLOW_MS {
        crate::log::warn(format!("slow: {ms} ms handling {}", what_now()));
    }
}

/// Short description of a batch: message kinds with counts, in order of first appearance.
pub fn describe<'a>(kinds: impl IntoIterator<Item = &'a str>) -> String {
    let mut seen: Vec<(&str, usize)> = vec![];
    for k in kinds {
        match seen.iter_mut().find(|(n, _)| *n == k) {
            Some((_, c)) => *c += 1,
            None => seen.push((k, 1)),
        }
    }
    seen.iter().map(|(n, c)| if *c > 1 { format!("{n}×{c}") } else { n.to_string() }).collect::<Vec<_>>().join(", ")
}

/// Memory and handles of this process, for the log.
pub fn usage() -> String {
    unsafe {
        let p = GetCurrentProcess();
        let mut m = PROCESS_MEMORY_COUNTERS { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32, ..Default::default() };
        let mut handles = 0u32;
        let _ = GetProcessHandleCount(p, &mut handles);
        if GetProcessMemoryInfo(p, &mut m, m.cb).is_ok() {
            format!(
                "memory {} MB (peak {} MB), committed {} MB, handles {handles}",
                m.WorkingSetSize / (1024 * 1024),
                m.PeakWorkingSetSize / (1024 * 1024),
                m.PagefileUsage / (1024 * 1024)
            )
        } else {
            format!("handles {handles}")
        }
    }
}

/// Starts the watching thread (once).
pub fn start() {
    let _ = std::thread::Builder::new().name("stall".into()).spawn(|| {
        // next report for the current stall: STUCK_MS, then each time twice as long
        let mut report_at = STUCK_MS;
        let mut reported_since = 0u64;
        let mut next_stats = now() + STATS_EVERY.as_millis() as u64;
        loop {
            std::thread::sleep(Duration::from_millis(500));
            let since = BUSY_SINCE.load(Ordering::SeqCst);
            if since == 0 {
                report_at = STUCK_MS;
            } else {
                if since != reported_since {
                    reported_since = since;
                    report_at = STUCK_MS;
                }
                let ms = now().saturating_sub(since);
                if ms >= report_at {
                    crate::log::warn(format!("stuck: the core has been busy for {:.1} s handling {}", ms as f64 / 1000.0, what_now()));
                    report_at = report_at.saturating_mul(2);
                }
            }
            if now() >= next_stats {
                next_stats = now() + STATS_EVERY.as_millis() as u64;
                crate::log::info(format!("stats: {}", usage()));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn describe_counts_kinds() {
        assert_eq!(describe(["Shown", "Foreground", "Shown", "Tick"]), "Shown×2, Foreground, Tick");
        assert_eq!(describe([]), "");
        assert!(usage().contains("handles"));
    }
}
