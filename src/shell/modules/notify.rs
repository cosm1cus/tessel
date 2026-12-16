//! notifications module: the notifications Windows keeps in its notification center, read with
//! UserNotificationListener (it works for an unpackaged app; the change event does not, so a WNF
//! state that Explorer updates with the notification count wakes this thread instead of polling).
//! All WinRT calls run on this thread (MTA).

use std::collections::VecDeque;
use std::ffi::c_void;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
use windows::core::{s, w};

use super::{Ctl, Note, Notes};
use crate::log;

/// The newest ones are kept.
const MAX: usize = 100;
/// A check now and then even with the WNF signal (it may not fire for a replaced notification).
const SAFETY_POLL: Duration = Duration::from_secs(30);
/// Without the signal.
const POLL: Duration = Duration::from_secs(2);

#[derive(Clone, Debug)]
pub enum Cmd {
    Dismiss(Vec<u32>),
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
        before != s.notes.list.len()
    });
    CMDS.lock().unwrap().push_back(Cmd::Dismiss(ids));
    super::kick_key("notify");
}

/// The popup was opened: what is there now counts as seen.
pub fn mark_seen() {
    super::update(|s| {
        let newest = s.notes.list.iter().map(|n| n.time).max().unwrap_or(0);
        if newest > s.notes.seen {
            s.notes.seen = newest;
            return true;
        }
        false
    });
}

// ---------- WNF: "the notification count changed" ----------

/// WNF_SHEL_NOTIFICATION_TOTAL (Windows 11), then the Windows 10 one.
const WNF_STATES: [u64; 2] = [0x0D83_063E_A3B8_D035, 0x0D83_063E_A3BC_1035];

type WnfCallback = unsafe extern "system" fn(u64, u32, *const c_void, *const c_void, *const c_void, u32) -> i32;
type Subscribe =
    unsafe extern "system" fn(*mut *mut c_void, u64, u32, WnfCallback, *const c_void, *const c_void, u32, u32) -> i32;

unsafe extern "system" fn on_wnf(_: u64, _: u32, _: *const c_void, _: *const c_void, _: *const c_void, _: u32) -> i32 {
    super::kick_key("notify");
    0
}

/// Subscribe once per process (the subscription lives as long as the bar).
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
                    f(&mut sub, *st, 0, on_wnf, std::ptr::null(), std::ptr::null(), 0, 0) >= 0
                })
            }
            None => false,
        }
    };
    if !ok {
        log::warn("bar: notifications: no change signal, checking every 2 s");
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
    let signal = subscribe();
    let mut allowed = false;
    let mut warned = false;
    loop {
        if !allowed {
            allowed = access(&listener);
            if !allowed && !warned {
                log::warn("bar: notifications: Windows does not allow reading notifications (Settings → Privacy → Notifications)");
                warned = true;
            }
        }
        let cmds: Vec<Cmd> = CMDS.lock().unwrap().drain(..).collect();
        for c in cmds {
            match c {
                Cmd::Dismiss(ids) => {
                    for id in ids {
                        let _ = listener.RemoveNotification(id);
                    }
                }
            }
        }
        let list = if allowed {
            read(&listener).map_err(|e| log::warn(format!("bar: notifications: {e}"))).ok()
        } else {
            None
        };
        if ctl.stopped() {
            break;
        }
        super::update(move |s| {
            let mut changed = s.notes.allowed != Some(allowed);
            s.notes.allowed = Some(allowed);
            if let Some(l) = list
                && l != s.notes.list
            {
                // the first read counts as seen: only what arrives later is "new"
                if s.notes.seen == 0 {
                    s.notes.seen = l.iter().map(|n| n.time).max().unwrap_or(1).max(1);
                }
                s.notes.list = l;
                changed = true;
            }
            changed
        });
        let wait = if !allowed { Duration::from_secs(60) } else if signal { SAFETY_POLL } else { POLL };
        if !ctl.wait(wait) {
            break;
        }
    }
}

/// What a notification list shows in the bar: the count and whether some arrived since the popup was opened.
pub fn summary(n: &Notes) -> (usize, usize) {
    (n.list.len(), n.list.iter().filter(|x| x.time > n.seen).count())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_ones_are_those_after_the_last_look() {
        let mk = |id, time| Note { id, time, ..Default::default() };
        let n = Notes { list: vec![mk(1, 30), mk(2, 20), mk(3, 10)], seen: 20, allowed: Some(true) };
        assert_eq!(summary(&n), (3, 1));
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
