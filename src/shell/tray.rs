//! Tray, ManagedShell/RetroBar style: our own hidden window of class `Shell_TrayWnd` comes
//! first in FindWindow, so apps send their icons (Shell_NotifyIcon → WM_COPYDATA) to us.
//! We read every message and forward it to Explorer's real tray, so that one
//! keeps working as usual (verified by testing: 13 icons, 10 Explorer restarts).
//! The window lives on the UI thread; state is thread_local, no locking.

use std::cell::RefCell;

use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::COPYDATASTRUCT;
use windows::Win32::System::Threading::GetCurrentProcessId;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::{log, win};

/// An icon is identified either by a GUID or by the (window, uID) pair.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Key {
    Guid(u128),
    Id(isize, u32),
}

#[derive(Clone, Debug)]
pub struct Icon {
    pub key: Key,
    pub owner: isize,
    pub uid: u32,
    pub callback: u32,
    pub version: u32,
    /// Our copy of the HICON (CopyIcon) or 0.
    pub hicon: isize,
    /// Incremented on every image change — for the bitmap cache.
    pub rev: u64,
    pub tip: String,
    pub hidden: bool,
    pub pid: u32,
}

#[derive(Default)]
struct Tray {
    hwnd: isize,
    /// Explorer's real Shell_TrayWnd: a restart = this window changed.
    explorer: isize,
    /// We are broadcasting TaskbarCreated ourselves right now (and receive it too).
    broadcasting: bool,
    icons: Vec<Icon>,
    rev: u64,
    /// Change counter (for repainting the bar).
    pub changed: u64,
}

/// Icon rectangles on screen, plus the "⌃" button.
type IconRects = (Vec<(Key, RECT)>, Option<RECT>);

thread_local! {
    static TRAY: RefCell<Tray> = RefCell::new(Tray::default());
    /// Where the bar drew the icons (screen pixels), and its "⌃" button for the folded ones.
    static RECTS: RefCell<IconRects> = const { RefCell::new((Vec::new(), None)) };
}

/// The bar drew the tray: remember where every icon is (apps ask for it, see `icon_rect_reply`).
pub fn set_rects(icons: Vec<(Key, RECT)>, more: Option<RECT>) {
    RECTS.with(|r| *r.borrow_mut() = (icons, more));
}

/// Shell_NotifyIconGetRect: an app asks the tray where its icon is (WM_COPYDATA, dwData = 3),
/// to place a flyout or a menu next to it (Teams, OneDrive, Windows Security…). Explorer's
/// own tray is hidden, so the answer must come from the bar. None: not ours to answer.
fn icon_rect_reply(d: &[u8]) -> Option<LRESULT> {
    if d.len() < 40 || u32_at(d, 0) != 0x3475_3423 {
        return None;
    }
    let corner = u32_at(d, 4);
    let owner = u32_at(d, 16) as i32 as isize;
    let uid = u32_at(d, 20);
    let guid = u128::from_le_bytes(d[24..40].try_into().ok()?);
    let key = if guid != 0 { Key::Guid(guid) } else { Key::Id(owner, uid) };
    let r = RECTS.with(|r| {
        let r = r.borrow();
        r.0.iter().find(|(k, _)| *k == key).map(|(_, r)| *r).or(r.1)
    })?;
    let pack = |x: i32, y: i32| LRESULT(((x as u16 as u32) | ((y as u16 as u32) << 16)) as i32 as isize);
    match corner {
        1 => Some(pack(r.left, r.top)),
        2 => Some(pack(r.right, r.bottom)),
        _ => None,
    }
}

/// Message to the shell's hidden window: the tray changed.
pub const WM_TRAY_CHANGED: u32 = WM_APP + 3;
const T_KEEP_FIRST: usize = 1;
const T_REBROADCAST: usize = 2;
const NIS_HIDDEN: u32 = 1;
const NIN_SELECT: u32 = WM_USER;

static NOTIFY: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

fn taskbar_created() -> u32 {
    unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) }
}

/// The real tray: the first Shell_TrayWnd window that isn't ours.
fn real_tray() -> Option<HWND> {
    let me = unsafe { GetCurrentProcessId() };
    let mut h: Option<HWND> = None;
    unsafe {
        loop {
            match FindWindowExW(None, h, w!("Shell_TrayWnd"), PCWSTR::null()) {
                Ok(x) if !x.is_invalid() => {
                    let mut pid = 0;
                    GetWindowThreadProcessId(x, Some(&mut pid));
                    if pid != me {
                        return Some(x);
                    }
                    h = Some(x);
                }
                _ => return None,
            }
        }
    }
}

fn forward(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let Some(real) = real_tray() else {
        // Explorer is missing (restarting) — answer "yes" to NIM_ADD
        return if msg == WM_COPYDATA { LRESULT(1) } else { unsafe { DefWindowProcW(h, msg, wp, lp) } };
    };
    unsafe {
        let mut res: usize = 0;
        let r = SendMessageTimeoutW(real, msg, wp, lp, SMTO_ABORTIFHUNG, 3000, Some(&mut res));
        if r.0 == 0 {
            return LRESULT(if msg == WM_COPYDATA { 1 } else { 0 });
        }
        LRESULT(res as isize)
    }
}

fn notify_changed() {
    let h = NOTIFY.load(std::sync::atomic::Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(win::hwnd(h)), WM_TRAY_CHANGED, WPARAM(0), LPARAM(0));
        }
    }
}

fn u32_at(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes([d[o], d[o + 1], d[o + 2], d[o + 3]])
}

fn wstr_at(d: &[u8], o: usize, chars: usize) -> String {
    let v: Vec<u16> = (0..chars).map(|i| u16::from_le_bytes([d[o + i * 2], d[o + i * 2 + 1]])).collect();
    let n = v.iter().position(|c| *c == 0).unwrap_or(v.len());
    String::from_utf16_lossy(&v[..n])
}

/// Parse SHELLTRAYDATA: signature, NIM_*, NOTIFYICONDATAW (32-bit layout).
fn on_tray_data(d: &[u8]) {
    if d.len() < 288 || u32_at(d, 0) != 0x3475_3423 {
        return;
    }
    let nim = u32_at(d, 4);
    let owner = u32_at(d, 12) as i32 as isize;
    let uid = u32_at(d, 16);
    let flags = u32_at(d, 20);
    let callback = u32_at(d, 24);
    let hicon = u32_at(d, 28) as i32 as isize;
    let tip = wstr_at(d, 32, 128);
    let (state, mask) = if d.len() >= 296 { (u32_at(d, 288), u32_at(d, 292)) } else { (0, 0) };
    let version = if d.len() >= 812 { u32_at(d, 808) } else { 0 };
    let guid = if flags & 0x20 != 0 && d.len() >= 960 {
        Some(u128::from_le_bytes(d[944..960].try_into().unwrap()))
    } else {
        None
    };
    let key = guid.map(Key::Guid).unwrap_or(Key::Id(owner, uid));
    TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let pos = t.icons.iter().position(|i| i.key == key);
        match nim {
            0 | 1 => {
                // NIM_ADD / NIM_MODIFY
                if nim == 1 && pos.is_none() {
                    return;
                }
                let idx = match pos {
                    Some(i) => i,
                    None => {
                        let mut pid = 0;
                        unsafe { GetWindowThreadProcessId(win::hwnd(owner), Some(&mut pid)) };
                        t.icons.push(Icon {
                            key,
                            owner,
                            uid,
                            callback: 0,
                            version: 0,
                            hicon: 0,
                            rev: 0,
                            tip: String::new(),
                            hidden: false,
                            pid,
                        });
                        t.icons.len() - 1
                    }
                };
                t.rev += 1;
                let g = t.rev;
                let ic = &mut t.icons[idx];
                ic.owner = owner;
                ic.uid = uid;
                if flags & 0x1 != 0 {
                    ic.callback = callback;
                }
                if flags & 0x2 != 0 {
                    let copy = if hicon != 0 { unsafe { CopyIcon(HICON(hicon as _)).map(|h| h.0 as isize).unwrap_or(0) } } else { 0 };
                    if ic.hicon != 0 {
                        unsafe {
                            let _ = DestroyIcon(HICON(ic.hicon as _));
                        }
                    }
                    ic.hicon = copy;
                    ic.rev = g;
                }
                if flags & 0x4 != 0 {
                    ic.tip = tip;
                }
                if flags & 0x8 != 0 && mask & NIS_HIDDEN != 0 {
                    ic.hidden = state & NIS_HIDDEN != 0;
                }
                if nim == 0 {
                    log::debug(format!("tray: + {} \"{}\"", ic.pid, ic.tip.replace('\n', " ")));
                }
                t.changed += 1;
            }
            2 => {
                // NIM_DELETE
                if let Some(i) = pos {
                    let ic = t.icons.remove(i);
                    if ic.hicon != 0 {
                        unsafe {
                            let _ = DestroyIcon(HICON(ic.hicon as _));
                        }
                    }
                    t.changed += 1;
                }
            }
            4 => {
                // NIM_SETVERSION
                if let Some(i) = pos {
                    t.icons[i].version = version;
                }
            }
            _ => {}
        }
    });
    notify_changed();
}

unsafe extern "system" fn tray_proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match msg {
            WM_COPYDATA if lp.0 != 0 => {
                let cds = &*(lp.0 as *const COPYDATASTRUCT);
                if cds.dwData == 1 && !cds.lpData.is_null() {
                    let bytes = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    on_tray_data(bytes);
                }
                if cds.dwData == 3 && !cds.lpData.is_null() {
                    let bytes = std::slice::from_raw_parts(cds.lpData as *const u8, cds.cbData as usize);
                    if let Some(r) = icon_rect_reply(bytes) {
                        return r;
                    }
                }
                forward(h, msg, wp, lp)
            }
            WM_WINDOWPOSCHANGED => {
                // someone showed us — stay invisible
                let p = &*(lp.0 as *const WINDOWPOS);
                if p.flags.contains(SWP_SHOWWINDOW) {
                    let st = GetWindowLongPtrW(h, GWL_STYLE);
                    SetWindowLongPtrW(h, GWL_STYLE, st & !(WS_VISIBLE.0 as isize));
                }
                DefWindowProcW(h, msg, wp, lp)
            }
            WM_TIMER if wp.0 == T_KEEP_FIRST => {
                keep_first(h);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == T_REBROADCAST => {
                let _ = KillTimer(Some(h), T_REBROADCAST);
                keep_first(h);
                log::info("tray: Explorer restarted — asking apps to re-add their icons");
                broadcast();
                LRESULT(0)
            }
            m if m == taskbar_created() => {
                // Both our own broadcast and other apps' broadcasts arrive here — react only
                // to a real Explorer restart, otherwise we'd get an infinite loop.
                let explorer = crate::taskbar::explorer_tray().map(win::val).unwrap_or(0);
                let restarted = TRAY.with(|t| {
                    let mut t = t.borrow_mut();
                    if t.broadcasting || explorer == 0 || explorer == t.explorer {
                        return false;
                    }
                    t.explorer = explorer;
                    true
                });
                if restarted {
                    // new taskbar: become first again and ask for the icons once more
                    keep_first(h);
                    SetTimer(Some(h), T_REBROADCAST, 1500, None);
                }
                LRESULT(0)
            }
            WM_ACTIVATEAPP | WM_COMMAND => forward(h, msg, wp, lp),
            _ if (WM_USER..0xC000).contains(&msg) => forward(h, msg, wp, lp),
            _ => DefWindowProcW(h, msg, wp, lp),
        }
    }
}

fn keep_first(h: HWND) {
    unsafe {
        if let Ok(first) = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null())
            && first != h
        {
            let _ = SetWindowPos(h, Some(HWND_TOPMOST), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE);
        }
    }
}

fn broadcast() {
    TRAY.with(|t| t.borrow_mut().broadcasting = true);
    unsafe {
        let _ = SendNotifyMessageW(HWND_BROADCAST, taskbar_created(), WPARAM(0), LPARAM(0));
    }
    // our own window receives the message synchronously, so the flag can be cleared here;
    // and if it arrives later, the Explorer window check filters it out
    TRAY.with(|t| t.borrow_mut().broadcasting = false);
}

/// Create the tray window. `notify` — where to send WM_TRAY_CHANGED.
pub fn start(notify: HWND) {
    NOTIFY.store(win::val(notify), std::sync::atomic::Ordering::SeqCst);
    unsafe {
        let hinst = windows::Win32::System::LibraryLoader::GetModuleHandleW(PCWSTR::null()).unwrap_or_default();
        for class in [w!("Shell_TrayWnd"), w!("TrayNotifyWnd")] {
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(tray_proc),
                hInstance: hinst.into(),
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
        }
        let Ok(h) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_TOOLWINDOW,
            w!("Shell_TrayWnd"),
            w!(""),
            WS_POPUP | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            log::warn("tray: failed to create the window");
            return;
        };
        let _ = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("TrayNotifyWnd"),
            PCWSTR::null(),
            WS_CHILD,
            0,
            0,
            0,
            0,
            Some(h),
            None,
            Some(hinst.into()),
            None,
        );
        // apps running as administrator must be able to reach us too
        let _ = ChangeWindowMessageFilterEx(h, WM_COPYDATA, MSGFLT_ALLOW, None);
        let _ = ChangeWindowMessageFilterEx(h, taskbar_created(), MSGFLT_ALLOW, None);
        TRAY.with(|t| {
            let mut t = t.borrow_mut();
            t.hwnd = win::val(h);
            t.explorer = crate::taskbar::explorer_tray().map(win::val).unwrap_or(0);
        });
        keep_first(h);
        SetTimer(Some(h), T_KEEP_FIRST, 200, None);
    }
    broadcast();
    log::info("tray: intercepting icons");
}

/// Remove our window and hand the icons back to Explorer.
pub fn stop() {
    let h = TRAY.with(|t| {
        let mut t = t.borrow_mut();
        for ic in t.icons.drain(..) {
            if ic.hicon != 0 {
                unsafe {
                    let _ = DestroyIcon(HICON(ic.hicon as _));
                }
            }
        }
        std::mem::take(&mut t.hwnd)
    });
    if h != 0 {
        unsafe {
            let _ = DestroyWindow(win::hwnd(h));
        }
        broadcast();
    }
}

/// Visible icons, in order of appearance; icons whose owner window is gone are removed.
pub fn icons() -> Vec<Icon> {
    TRAY.with(|t| {
        let mut t = t.borrow_mut();
        let before = t.icons.len();
        t.icons.retain(|i| {
            let alive = win::exists(i.owner);
            if !alive && i.hicon != 0 {
                unsafe {
                    let _ = DestroyIcon(HICON(i.hicon as _));
                }
            }
            alive
        });
        if t.icons.len() != before {
            t.changed += 1;
        }
        t.icons.iter().filter(|i| !i.hidden && i.hicon != 0).cloned().collect()
    })
}

pub fn changed() -> u64 {
    TRAY.with(|t| t.borrow().changed)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Button {
    Left,
    Right,
    Double,
}

/// Forward a click to the icon's owner. `anchor` — a point on screen (for the menu).
pub fn click(key: Key, b: Button, anchor: (i32, i32)) {
    let Some(ic) = TRAY.with(|t| t.borrow().icons.iter().find(|i| i.key == key).cloned()) else { return };
    if ic.callback == 0 {
        return;
    }
    unsafe {
        let _ = windows::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(ic.pid);
    }
    let v4 = ic.version >= 4;
    let post = |m: u32| unsafe {
        let (wp, lp) = if v4 {
            let wp = ((anchor.0 as u16 as u32) | ((anchor.1 as u16 as u32) << 16)) as usize;
            let lp = ((m & 0xffff) | (ic.uid << 16)) as isize;
            (WPARAM(wp), LPARAM(lp))
        } else {
            (WPARAM(ic.uid as usize), LPARAM(m as isize))
        };
        if PostMessageW(Some(win::hwnd(ic.owner)), ic.callback, wp, lp).is_err() {
            log::warn(format!("tray: failed to forward the click (pid {}) — app running as administrator?", ic.pid));
        }
    };
    match b {
        Button::Left => {
            post(WM_MOUSEMOVE);
            post(WM_LBUTTONDOWN);
            post(WM_LBUTTONUP);
            if v4 {
                post(NIN_SELECT);
            }
        }
        Button::Double => {
            post(WM_LBUTTONDBLCLK);
            post(WM_LBUTTONUP);
        }
        Button::Right => {
            post(WM_MOUSEMOVE);
            post(WM_RBUTTONDOWN);
            post(WM_RBUTTONUP);
            if v4 {
                post(WM_CONTEXTMENU);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_where_an_icon_is() {
        let r = RECT { left: 2000, top: 4, right: 2032, bottom: 36 };
        set_rects(vec![(Key::Id(0x1234, 7), r)], Some(RECT { left: 1900, top: 4, right: 1930, bottom: 36 }));
        let ask = |corner: u32, owner: u32, uid: u32| {
            let mut d = vec![0u8; 40];
            d[0..4].copy_from_slice(&0x3475_3423u32.to_le_bytes());
            d[4..8].copy_from_slice(&corner.to_le_bytes());
            d[16..20].copy_from_slice(&owner.to_le_bytes());
            d[20..24].copy_from_slice(&uid.to_le_bytes());
            icon_rect_reply(&d).map(|l| (l.0 as u32 & 0xffff, (l.0 as u32 >> 16) & 0xffff))
        };
        assert_eq!(ask(1, 0x1234, 7), Some((2000, 4)), "top-left");
        assert_eq!(ask(2, 0x1234, 7), Some((2032, 36)), "bottom-right");
        assert_eq!(ask(1, 0x9999, 1), Some((1900, 4)), "a folded icon: the ⌃ button");
        set_rects(vec![], None);
        assert_eq!(ask(1, 0x1234, 7), None, "nothing drawn: Explorer answers");
    }

    fn data(nim: u32, owner: u32, uid: u32, flags: u32, tip: &str) -> Vec<u8> {
        let mut d = vec![0u8; 964];
        d[0..4].copy_from_slice(&0x3475_3423u32.to_le_bytes());
        d[4..8].copy_from_slice(&nim.to_le_bytes());
        d[8..12].copy_from_slice(&956u32.to_le_bytes());
        d[12..16].copy_from_slice(&owner.to_le_bytes());
        d[16..20].copy_from_slice(&uid.to_le_bytes());
        d[20..24].copy_from_slice(&flags.to_le_bytes());
        d[24..28].copy_from_slice(&(WM_APP + 9).to_le_bytes());
        for (i, c) in tip.encode_utf16().enumerate() {
            d[32 + i * 2..34 + i * 2].copy_from_slice(&c.to_le_bytes());
        }
        d
    }

    #[test]
    fn parses_add_modify_delete() {
        on_tray_data(&data(0, 0x1234, 7, 0x1 | 0x4, "Привіт"));
        let k = Key::Id(0x1234, 7);
        let get = || TRAY.with(|t| t.borrow().icons.iter().find(|i| i.key == k).cloned());
        let ic = get().unwrap();
        assert_eq!(ic.tip, "Привіт");
        assert_eq!(ic.callback, WM_APP + 9);
        on_tray_data(&data(1, 0x1234, 7, 0x4, "Нове"));
        assert_eq!(get().unwrap().tip, "Нове");
        let mut v = data(4, 0x1234, 7, 0, "");
        v[808..812].copy_from_slice(&4u32.to_le_bytes());
        on_tray_data(&v);
        assert_eq!(get().unwrap().version, 4);
        on_tray_data(&data(2, 0x1234, 7, 0, ""));
        assert!(get().is_none());
        // MODIFY of an unknown icon adds nothing
        on_tray_data(&data(1, 0x9999, 1, 0x4, "x"));
        assert!(TRAY.with(|t| t.borrow().icons.is_empty()));
    }
}
