//! notifications module: the notifications Windows keeps in its notification center, read with
//! UserNotificationListener (it works for an unpackaged app; the change event does not).
//!
//! **Reading the list is not free**: for every notification in the center, Windows' own service
//! (WpnUserService) writes 8-9 MB to its database on the system disk. A read every 30 s with 11
//! notifications was 280 GB a day. So nothing is read in the background: the bar shows the count,
//! which comes with a WNF state that Explorer updates, and the list is read when the popup opens
//! and something has changed.
//!
//! All WinRT calls run on this thread (MTA).

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{s, w};

use super::{Ctl, Note, Notes};
use crate::log;

/// The newest ones are kept.
const MAX: usize = 100;
/// Between two reads, however often things change while the popup is open.
const GAP: Duration = Duration::from_secs(5);
/// With the popup open: read again even without a signal (it may not fire for a replaced notification).
/// Without any signal this is also how often the list is read in the background.
const STALE: Duration = Duration::from_secs(3600);
/// Without the signal, with the popup open.
const STALE_NO_SIGNAL: Duration = Duration::from_secs(60);
/// After dismissing: how long the changes that Windows reports are taken for our own.
const SETTLE: Duration = Duration::from_secs(3);

#[derive(Clone, Debug)]
pub enum Cmd {
    Dismiss(Vec<u32>),
}

/// Open popups (a new one is made before the old one goes).
static OPEN: AtomicU32 = AtomicU32::new(0);
/// The last WNF signal: its number and the count of notifications it told.
static SIGNAL: Mutex<(u64, u32)> = Mutex::new((0, 0));

/// The popup opened or closed: only an open one needs the list itself.
pub fn set_open(open: bool) {
    if !open {
        OPEN.fetch_sub(1, Ordering::SeqCst);
    } else {
        OPEN.fetch_add(1, Ordering::SeqCst);
        super::kick_key("notify");
    }
}

static CMDS: Mutex<VecDeque<Cmd>> = Mutex::new(VecDeque::new());

/// Dismiss notifications (from the popup): they leave Windows' notification center too.
pub fn dismiss(ids: Vec<u32>) {
    if ids.is_empty() {
        return;
    }
    // shown at once; the thread confirms
    super::update(|s| {
        let before = s.notes.list.len();
        s.notes.list.retain(|n| !ids.contains(&n.id));
        let gone = before - s.notes.list.len();
        s.notes.count = s.notes.count.map(|c| c.saturating_sub(gone));
        s.notes.new = s.notes.new.min(s.notes.count.unwrap_or(0));
        gone > 0
    });
    CMDS.lock().unwrap().push_back(Cmd::Dismiss(ids));
    super::kick_key("notify");
}

/// The popup was opened: what is there now counts as seen.
pub fn mark_seen() {
    super::update(|s| {
        let newest = s.notes.list.iter().map(|n| n.time).max().unwrap_or(0);
        let changed = newest > s.notes.seen || s.notes.new > 0;
        s.notes.seen = s.notes.seen.max(newest);
        s.notes.new = 0;
        changed
    });
}

// ---------- WNF: "the notification count changed" ----------

/// WNF_SHEL_NOTIFICATION_TOTAL (Windows 11), then the Windows 10 one.
const WNF_STATES: [u64; 2] = [0x0D83_063E_A3B8_D035, 0x0D83_063E_A3BC_1035];

type WnfCallback = unsafe extern "system" fn(u64, u32, *const c_void, *const c_void, *const c_void, u32) -> i32;
type Subscribe =
    unsafe extern "system" fn(*mut *mut c_void, u64, u32, WnfCallback, *const c_void, *const c_void, u32, u32) -> i32;

unsafe extern "system" fn on_wnf(_: u64, _: u32, _: *const c_void, _: *const c_void, data: *const c_void, len: u32) -> i32 {
    // the state's data is the count
    if len == 4 && !data.is_null() {
        let count = unsafe { (data as *const u32).read_unaligned() };
        let mut g = SIGNAL.lock().unwrap();
        *g = (g.0 + 1, count);
        drop(g);
        super::kick_key("notify");
    }
    0
}

/// Subscribe once per process (the subscription lives as long as the bar). true: the count came,
/// which it does right after subscribing.
fn subscribe() -> bool {
    static DONE: Mutex<Option<bool>> = Mutex::new(None);
    let mut g = DONE.lock().unwrap();
    if let Some(ok) = *g {
        return ok;
    }
    let ok = unsafe {
        let Ok(ntdll) = GetModuleHandleW(w!("ntdll.dll")) else { return false };
        match GetProcAddress(ntdll, s!("RtlSubscribeWnfStateChangeNotification")) {
            Some(f) => {
                let f: Subscribe = std::mem::transmute(f);
                WNF_STATES.iter().any(|st| {
                    let mut sub: *mut c_void = std::ptr::null_mut();
                    let done = f(&mut sub, *st, 0, on_wnf, std::ptr::null(), std::ptr::null(), 0, 0) >= 0;
                    done && (0..40).any(|_| {
                        std::thread::sleep(Duration::from_millis(25));
                        SIGNAL.lock().unwrap().0 > 0
                    })
                })
            }
            None => false,
        }
    };
    if !ok {
        log::warn("bar: notifications: no count from Windows, reading the list once an hour and when the popup opens");
    }
    *g = Some(ok);
    ok
}

// ---------- reading ----------

fn note(n: &UserNotification) -> Option<Note> {
    let id = n.Id().ok()?;
    let (app, aumid) = match n.AppInfo() {
        Ok(a) => (
            a.DisplayInfo().and_then(|d| d.DisplayName()).map(|h| h.to_string_lossy()).unwrap_or_default(),
            a.AppUserModelId().map(|h| h.to_string_lossy()).unwrap_or_default(),
        ),
        Err(_) => (String::new(), String::new()),
    };
    let time = n.CreationTime().map(|t| t.universal_time).unwrap_or(0);
    let texts: Vec<String> = n
        .Notification()
        .and_then(|x| x.Visual())
        .and_then(|v| v.GetBinding(&KnownNotificationBindings::ToastGeneric()?))
        .and_then(|b| b.GetTextElements())
        .map(|els| {
            (0..els.Size().unwrap_or(0))
                .filter_map(|i| els.GetAt(i).ok()?.Text().ok().map(|h| h.to_string_lossy()))
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let mut it = texts.into_iter();
    let title = it.next().unwrap_or_default();
    let body = it.collect::<Vec<_>>().join("\n");
    Some(Note { id, app: if app.is_empty() { aumid.clone() } else { app }, aumid, time, title, body })
}

fn read(l: &UserNotificationListener) -> windows::core::Result<Vec<Note>> {
    let v = l.GetNotificationsAsync(NotificationKinds::Toast)?.join()?;
    let mut out: Vec<Note> = (0..v.Size()?).filter_map(|i| v.GetAt(i).ok()).filter_map(|n| note(&n)).collect();
    out.sort_by_key(|n| std::cmp::Reverse(n.time));
    out.truncate(MAX);
    Ok(out)
}

fn access(l: &UserNotificationListener) -> bool {
    let st = l.GetAccessStatus().unwrap_or(UserNotificationListenerAccessStatus::Unspecified);
    if st == UserNotificationListenerAccessStatus::Allowed {
        return true;
    }
    if st == UserNotificationListenerAccessStatus::Unspecified {
        return l.RequestAccessAsync().and_then(|op| op.join()).is_ok_and(|s| s == UserNotificationListenerAccessStatus::Allowed);
    }
    false
}

/// When the list has to be read. Pure, so that the tests can hold it to "never in the background".
struct Plan {
    /// Windows tells the count by itself.
    signal: bool,
    /// Something changed since the last read.
    dirty: bool,
    read_at: Option<Instant>,
    /// After dismissing: the signals until then are our own.
    settle: Option<Instant>,
}

impl Plan {
    fn new(signal: bool) -> Plan {
        Plan { signal, dirty: true, read_at: None, settle: None }
    }

    /// The time after a dismissal is over: `same` if what is left is what we expect.
    fn settled(&mut self, now: Instant, same: bool) {
        if self.settle.is_some_and(|t| now >= t) {
            self.settle = None;
            self.dirty = self.signal && !same;
        }
    }

    /// How long until the list is read (zero: now). None: not before something happens.
    fn due_in(&self, open: bool, now: Instant) -> Option<Duration> {
        if let Some(t) = self.settle {
            return Some(t.saturating_duration_since(now).max(Duration::from_millis(1)));
        }
        let after = match (open, self.signal) {
            (true, _) if self.dirty => GAP,
            (true, true) => STALE,
            (true, false) => STALE_NO_SIGNAL,
            (false, false) => STALE,
            (false, true) => return None,
        };
        Some(self.read_at.map_or(Duration::ZERO, |t| (t + after).saturating_duration_since(now)))
    }

    fn reading(&mut self, now: Instant) {
        self.read_at = Some(now);
        self.dirty = false;
    }
}

/// Windows says there are `c` notifications now.
fn counted(n: &mut Notes, c: usize) -> bool {
    let before = (n.count, n.new);
    n.new = match n.count {
        Some(was) if c > was => n.new + (c - was),
        Some(_) => n.new.min(c),
        // the first count: what is there already is not new
        None => 0,
    };
    n.count = Some(c);
    before != (n.count, n.new)
}

pub fn worker(ctl: Arc<Ctl>) {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    let listener = match UserNotificationListener::Current() {
        Ok(l) => l,
        Err(e) => {
            log::warn(format!("bar: notifications: unavailable: {e}"));
            super::update(|s| {
                s.notes.allowed = Some(false);
                true
            });
            return;
        }
    };
    super::update(|s| {
        // what is there already counts as seen: only what arrives later is "new"
        if s.notes.seen == 0 {
            s.notes.seen = now_ticks();
        }
        false
    });
    let mut plan = Plan::new(subscribe());
    let mut last_signal = 0;
    let mut allowed = false;
    let mut warned = false;
    loop {
        if !allowed {
            allowed = access(&listener);
            if !allowed && !warned {
                log::warn("bar: notifications: Windows does not allow reading notifications (Settings → Privacy → Notifications)");
                warned = true;
            }
            super::update(move |s| {
                let changed = s.notes.allowed != Some(allowed);
                s.notes.allowed = Some(allowed);
                changed
            });
        }
        let cmds: Vec<Cmd> = CMDS.lock().unwrap().drain(..).collect();
        for c in cmds {
            match c {
                Cmd::Dismiss(ids) => {
                    for id in ids {
                        let _ = listener.RemoveNotification(id);
                    }
                    plan.settle = Some(Instant::now() + SETTLE);
                }
            }
        }
        let now = Instant::now();
        let (seq, count) = *SIGNAL.lock().unwrap();
        let count = count as usize;
        if allowed && plan.signal {
            let own = plan.settle.is_some();
            plan.settled(now, super::store().notes.list.len() == count);
            if plan.settle.is_none() && seq != last_signal {
                last_signal = seq;
                if !own {
                    plan.dirty = true;
                }
                plan.dirty &= count > 0;
                let current = !plan.dirty;
                super::update(move |s| {
                    let mut changed = std::mem::replace(&mut s.notes.current, current) != current;
                    if count == 0 && !s.notes.list.is_empty() {
                        s.notes.list.clear();
                        changed = true;
                    }
                    counted(&mut s.notes, count) || changed
                });
            }
        } else {
            plan.settled(now, true);
        }
        let open = OPEN.load(Ordering::SeqCst) > 0;
        if allowed && plan.due_in(open, now) == Some(Duration::ZERO) {
            plan.reading(now);
            match read(&listener) {
                Ok(l) => {
                    let signal = plan.signal;
                    super::update(move |s| {
                        let mut changed = l != s.notes.list;
                        if !signal {
                            let fresh = l.iter().filter(|n| n.time > s.notes.seen).count();
                            changed |= s.notes.count != Some(l.len()) || s.notes.new != fresh;
                            (s.notes.count, s.notes.new) = (Some(l.len()), fresh);
                        }
                        changed |= !std::mem::replace(&mut s.notes.current, true);
                        s.notes.list = l;
                        changed
                    });
                }
                Err(e) => {
                    log::warn(format!("bar: notifications: {e}"));
                    plan.dirty = true;
                }
            }
        }
        if ctl.stopped() {
            break;
        }
        let wait = if allowed { plan.due_in(open, Instant::now()).unwrap_or(STALE) } else { Duration::from_secs(60) };
        if !ctl.wait(wait) {
            break;
        }
    }
}

/// FILETIME ticks now.
pub fn now_ticks() -> i64 {
    let ft = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
    ((ft.dwHighDateTime as i64) << 32) | ft.dwLowDateTime as i64
}

/// What a notification list shows in the bar: the count and how many arrived since the popup was opened.
pub fn summary(n: &Notes) -> (usize, usize) {
    if n.allowed == Some(false) { (0, 0) } else { (n.count.unwrap_or(0), n.new) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_ones_are_those_after_the_last_look() {
        let mut n = Notes { allowed: Some(true), ..Default::default() };
        assert!(counted(&mut n, 11));
        assert_eq!(summary(&n), (11, 0), "what is there at the start is not new");
        assert!(!counted(&mut n, 11));
        counted(&mut n, 13);
        counted(&mut n, 14);
        assert_eq!(summary(&n), (14, 3));
        counted(&mut n, 2);
        assert_eq!(summary(&n), (2, 2));
        counted(&mut n, 0);
        assert_eq!(summary(&n), (0, 0));
    }

    /// One read makes Windows write megabytes per notification: a closed popup must not cause any.
    #[test]
    fn nothing_is_read_in_the_background() {
        let t = Instant::now();
        let at = |s: u64| t + Duration::from_secs(s);
        let mut p = Plan::new(true);
        assert_eq!(p.due_in(false, at(0)), None);
        p.dirty = true;
        assert_eq!(p.due_in(false, at(1_000_000)), None);
        // opened: at once; then only after a change, and not more often than GAP
        assert_eq!(p.due_in(true, at(10)), Some(Duration::ZERO));
        p.reading(at(10));
        assert!(p.due_in(true, at(20)).unwrap() > Duration::from_secs(3000));
        p.dirty = true;
        assert_eq!(p.due_in(true, at(12)), Some(Duration::from_secs(3)));
        assert_eq!(p.due_in(true, at(15)), Some(Duration::ZERO));
        // our own dismissal is not a change
        p.settle = Some(at(18));
        p.settled(at(17), true);
        assert!(p.settle.is_some());
        p.settled(at(18), true);
        assert!(!p.dirty && p.settle.is_none());
        p.settle = Some(at(21));
        p.settled(at(21), false);
        assert!(p.dirty);
    }

    #[test]
    fn without_a_signal_once_an_hour() {
        let t = Instant::now();
        let mut p = Plan::new(false);
        assert_eq!(p.due_in(false, t), Some(Duration::ZERO));
        p.reading(t);
        assert_eq!(p.due_in(false, t), Some(STALE));
        assert_eq!(p.due_in(true, t), Some(STALE_NO_SIGNAL));
    }

    /// The worker with the real notification center (counts only are printed). Watch what
    /// WpnUserService writes meanwhile: nothing for 20 s, one burst when "open" is printed.
    /// `cargo test --profile fast --lib the_real_worker -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn the_real_worker() {
        let show = |what: &str| {
            let n = super::super::store().notes;
            println!("{what}: allowed {:?}, count {:?}, new {}, list {}, current {}", n.allowed, n.count, n.new, n.list.len(), n.current);
        };
        let ctl = Ctl::new();
        let c2 = ctl.clone();
        let h = std::thread::spawn(move || worker(c2));
        std::thread::sleep(Duration::from_secs(20));
        show("closed");
        println!("open");
        set_open(true);
        ctl.kick();
        std::thread::sleep(Duration::from_secs(4));
        show("open");
        set_open(false);
        std::thread::sleep(Duration::from_secs(12));
        show("closed again");
        ctl.stop();
        h.join().unwrap();
    }

    /// Talks to the real notification center: prints only whether access is allowed and the count.
    #[test]
    #[ignore]
    fn reads_the_real_center() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        }
        let l = UserNotificationListener::Current().unwrap();
        let ok = access(&l);
        let n = if ok { read(&l).unwrap().len() } else { 0 };
        println!("allowed: {ok}, notifications: {n}, change signal: {}", subscribe());
    }
}
