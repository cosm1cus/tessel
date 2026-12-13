//! Повідомлення, які всі потоки надсилають потоку стану.

use std::sync::OnceLock;
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::config::Command;

#[derive(Debug, Clone)]
pub enum Msg {
    /// Гаряча клавіша.
    Command(Command),
    /// Вікно з'явилось (SHOW / UNCLOAKED / перевірка через таймер).
    Shown(isize),
    Destroyed(isize),
    /// Вікно сховалось (SW_HIDE). Для керованих вікон — як закриття.
    Hidden(isize),
    Foreground(isize),
    MinimizeStart(isize),
    MinimizeEnd(isize),
    MoveSizeEnd(isize),
    /// Змінились монітори / пробудження / робоча область (з затримкою на «заспокоєння»).
    DisplayChanged,
    /// Explorer перезапустився.
    TaskbarCreated,
    /// Через 200 мс після розкладки: доставити вікна, що не стали на місце.
    VerifyLayout(u64),
    /// Перевірити, чи на передньому плані повноекранна гра.
    GameCheck,
    /// Раз на 5 с: стан хука, сторож таскбару.
    Tick,
    /// Запит від оболонки (бар, док, лаунчер).
    Ipc(crate::ipc::Request),
    /// Завершити роботу (Ctrl+C у консолі / WM_ENDSESSION).
    Shutdown,
}

static TX: OnceLock<Sender<Msg>> = OnceLock::new();
static TIMER: OnceLock<Sender<(Instant, Msg)>> = OnceLock::new();

pub fn init(tx: Sender<Msg>) {
    let _ = TX.set(tx);
    let (ttx, trx) = std::sync::mpsc::channel::<(Instant, Msg)>();
    let _ = TIMER.set(ttx);
    std::thread::Builder::new().name("timer".into()).spawn(move || timer_loop(trx)).expect("потік таймера");
}

pub fn send(m: Msg) {
    if let Some(tx) = TX.get() {
        let _ = tx.send(m);
    }
}

/// Надіслати повідомлення через `delay`.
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
        // віддати все, що настало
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
