//! Messages that all threads send to the state thread.

use std::sync::OnceLock;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::config::Command;

#[derive(Debug, Clone)]
pub enum Msg {
    /// Hotkey.
    Command(Command),
    /// A window appeared (SHOW / UNCLOAKED / timer check).
    Shown(isize),
    Destroyed(isize),
    /// A window was hidden (SW_HIDE). For managed windows this counts as closing.
    Hidden(isize),
    Foreground(isize),
    MinimizeStart(isize),
    MinimizeEnd(isize),
    MoveSizeEnd(isize),
    /// Monitors / wake-up / work area changed (debounced until things settle).
    DisplayChanged,
    /// Explorer restarted.
    TaskbarCreated,
    /// 200 ms after a layout pass: nudge windows that didn't land in place.
    VerifyLayout(u64),
    /// Check whether a fullscreen game is in the foreground.
    GameCheck,
    /// Every 5 s: hook state, taskbar watchdog.
    Tick,
    /// Request from the shell (bar, dock, launcher).
    Ipc(crate::ipc::Request),
    /// Shut down (Ctrl+C in the console / WM_ENDSESSION).
    Shutdown,
}

static TX: OnceLock<Sender<Msg>> = OnceLock::new();
static TIMER: OnceLock<Sender<(Instant, Msg)>> = OnceLock::new();

pub fn init(tx: Sender<Msg>) {
    let _ = TX.set(tx);
    let (ttx, trx) = std::sync::mpsc::channel::<(Instant, Msg)>();
    let _ = TIMER.set(ttx);
    std::thread::Builder::new().name("timer".into()).spawn(move || timer_loop(trx)).expect("timer thread");
}

pub fn send(m: Msg) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(m);
    }
}

/// Sends a message after `delay`.
pub fn send_later(delay: Duration, m: Msg) {
    if let Some(t) = TIMER.get() {
        let _ = t.send((Instant::now() + delay, m));
    }
}

fn timer_loop(rx: std::sync::mpsc::Receiver<(Instant, Msg)>) {
    let mut pending: Vec<(Instant, Msg)> = vec![];
    let mut next_tick = Instant::now() + Duration::from_secs(5);
    loop {
        let now = Instant::now();
        // deliver everything that is due
        let mut i = 0;
        while i < pending.len() {
            if pending[i].0 <= now {
                let (_, m) = pending.swap_remove(i);
                send(m);
            } else {
                i += 1;
            }
        }
        if now >= next_tick {
            send(Msg::Tick);
            next_tick = now + Duration::from_secs(5);
        }
        let wake = pending.iter().map(|p| p.0).min().unwrap_or(next_tick).min(next_tick);
        let wait = wake.saturating_duration_since(Instant::now());
        match rx.recv_timeout(wait) {
            Ok(p) => pending.push(p),
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(_) => return,
        }
    }
}
