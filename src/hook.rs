//! WH_KEYBOARD_LL keyboard hook (tests 5, 6, 6b).
//!
//! Rules confirmed by experiments:
//! - Alt means the LEFT Alt (AltGr = LCtrl+RAlt is left alone); Ctrl and Win combinations work too;
//! - keys are matched by scan code, so the keyboard layout does not matter;
//! - on a match we immediately send the vkE8 mask (down+up): this suppresses app menus
//!   and the Alt+Shift language switch; the real Alt release is NEVER swallowed;
//! - the callback never waits: the command goes into a channel, the decision takes microseconds;
//! - modifier state is read from GetAsyncKeyState instead of being tracked by us,
//!   so a "stuck" Alt after Win+L/UAC cannot turn ordinary letters into commands.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, RwLock};
use std::time::Duration;

use windows::Win32::Foundation::*;
use windows::Win32::System::SystemInformation::GetTickCount64;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::{RAWINPUTDEVICE, RIDEV_INPUTSINK, RegisterRawInputDevices};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::{Command, Key, Mods};
use crate::msg::{Msg, send};
use crate::win::INPUT_TAG;

pub type Bindings = HashMap<(Mods, Key), Command>;

static BINDINGS: RwLock<Option<Arc<Bindings>>> = RwLock::new(None);
/// All submaps from the config (`[keys.submap.<name>]`).
static SUBMAPS: RwLock<Option<HashMap<String, Arc<Bindings>>>> = RwLock::new(None);
/// Submaps whose keys work once: any of them leaves the mode (`once = true`).
static ONCE: RwLock<Vec<String>> = RwLock::new(Vec::new());
/// Active submap: while it is set, only its keys fire.
static SUBMAP: RwLock<Option<(String, Arc<Bindings>)>> = RwLock::new(None);
/// GetTickCount64 of the last key of the active submap (or of entering it).
static SUBMAP_USED: AtomicU64 = AtomicU64::new(0);
/// Pause: only the pause and quit commands work.
pub static PAUSED: AtomicBool = AtomicBool::new(false);
/// GetTickCount64 of the last `Msg::PausedKey`: one is enough for a while.
static PAUSED_KEY: AtomicU64 = AtomicU64::new(0);
const PAUSED_KEY_EVERY_MS: u64 = 10_000;
/// Fullscreen game in the foreground: let everything through.
pub static GAME: AtomicBool = AtomicBool::new(false);
/// GetTickCount64 of the last callback invocation (to check whether the hook is alive).
pub static LAST_CALL: AtomicU64 = AtomicU64::new(0);
/// GetTickCount64 of the last real key press seen through Raw Input (independent of the hook).
static LAST_RAW: AtomicU64 = AtomicU64::new(0);
/// Raw Input is registered: the hook check can rely on LAST_RAW.
static RAW_OK: AtomicBool = AtomicBool::new(false);
static THREAD: AtomicU32 = AtomicU32::new(0);

const WM_REHOOK: u32 = WM_APP + 1;
const LLKHF_EXTENDED: u32 = 0x01;
const VK_MASK: u16 = 0xE8;

thread_local! {
    /// Keys whose press we swallowed: their release is swallowed too.
    static SWALLOWED: RefCell<HashSet<Key>> = RefCell::new(HashSet::new());
}

pub fn set_bindings(b: Bindings) {
    *BINDINGS.write().unwrap() = Some(Arc::new(b));
}

/// Names of the submaps with `once = true`.
pub fn set_once(names: impl IntoIterator<Item = String>) {
    *ONCE.write().unwrap() = names.into_iter().collect();
}

/// The active submap is left after any of its keys.
fn in_once_submap() -> bool {
    active_submap().is_some_and(|n| ONCE.read().is_ok_and(|o| o.contains(&n)))
}

/// New submaps from the config. If the active submap is gone, exit it.
pub fn set_submaps(m: HashMap<String, Bindings>) {
    let m: HashMap<String, Arc<Bindings>> = m.into_iter().map(|(k, v)| (k, Arc::new(v))).collect();
    if let Ok(mut cur) = SUBMAP.write()
        && let Some((name, _)) = cur.take()
    {
        match m.get(&name) {
            Some(b) => *cur = Some((name, b.clone())),
            None => crate::log::info(format!("submap \"{name}\" is gone from the config, exiting")),
        }
    }
    *SUBMAPS.write().unwrap() = Some(m);
}

/// Enter a submap (`Some(name)`) or exit it (`None`).
/// Returns Ok(true) if the active submap changed.
pub fn enter_submap(name: Option<&str>) -> Result<bool, String> {
    let next = match name {
        None => None,
        Some(n) => {
            let all = SUBMAPS.read().unwrap();
            let b =
                all.as_ref().and_then(|m| m.get(n)).ok_or_else(|| format!("no submap \"{n}\" in [keys.submap]"))?;
            Some((n.to_string(), b.clone()))
        }
    };
    SUBMAP_USED.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
    let mut cur = SUBMAP.write().unwrap();
    let old = cur.as_ref().map(|(n, _)| n.clone());
    let new = next.as_ref().map(|(n, _)| n.clone());
    *cur = next;
    if old == new {
        return Ok(false);
    }
    match &new {
        Some(n) => crate::log::info(format!("submap \"{n}\": entered (Esc to exit)")),
        None => crate::log::info(format!("submap \"{}\": exited", old.unwrap_or_default())),
    }
    Ok(true)
}

/// How long no key of the active submap has been pressed.
pub fn submap_idle() -> Duration {
    Duration::from_millis(unsafe { GetTickCount64() }.saturating_sub(SUBMAP_USED.load(Ordering::Relaxed)))
}

/// Esc leaves the active submap (it is not bound to something else in it).
pub fn esc_leaves_submap() -> bool {
    let esc = Key { scan: SCAN_ESC, extended: false };
    SUBMAP.read().is_ok_and(|s| {
        s.as_ref().is_some_and(|(_, b)| matches!(decide_submap(b, esc, Mods::default()), Some(Command::Submap(None))))
    })
}

/// Name of the active submap.
pub fn active_submap() -> Option<String> {
    SUBMAP.read().ok().and_then(|s| s.as_ref().map(|(n, _)| n.clone()))
}

fn down(vk: VIRTUAL_KEY) -> bool {
    unsafe { (GetAsyncKeyState(vk.0 as i32) as u16 & 0x8000) != 0 }
}

fn current_mods() -> Mods {
    Mods {
        alt: down(VK_LMENU),
        shift: down(VK_LSHIFT) || down(VK_RSHIFT),
        ctrl: down(VK_LCONTROL) || down(VK_RCONTROL),
        win: down(VK_LWIN) || down(VK_RWIN),
    }
}

fn is_modifier(vk: u32) -> bool {
    matches!(
        VIRTUAL_KEY(vk as u16),
        VK_LMENU
            | VK_RMENU
            | VK_MENU
            | VK_LSHIFT
            | VK_RSHIFT
            | VK_SHIFT
            | VK_LCONTROL
            | VK_RCONTROL
            | VK_CONTROL
            | VK_LWIN
            | VK_RWIN
    )
}

fn send_mask() {
    let mk = |flags: KEYBD_EVENT_FLAGS| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(VK_MASK), wScan: 0, dwFlags: flags, time: 0, dwExtraInfo: INPUT_TAG },
        },
    };
    let inputs = [mk(KEYBD_EVENT_FLAGS(0)), mk(KEYEVENTF_KEYUP)];
    unsafe { SendInput(&inputs, std::mem::size_of::<INPUT>() as i32) };
}

const SCAN_ESC: u32 = 0x01;

/// Decision inside an active submap: only its keys; Esc without modifiers exits unless rebound.
/// Everything else is None (the key goes to the app as usual).
fn decide_submap(sub: &Bindings, key: Key, mods: Mods) -> Option<Command> {
    match sub.get(&(mods, key)) {
        Some(c) => Some(c.clone()),
        None if key == (Key { scan: SCAN_ESC, extended: false }) && mods == Mods::default() => {
            Some(Command::Submap(None))
        }
        None => None,
    }
}

/// Decision for a single event: Some(command) means swallow it and run the command.
fn decide(key: Key, mods: Mods) -> Option<Command> {
    let blocked = PAUSED.load(Ordering::Relaxed) || GAME.load(Ordering::Relaxed);
    if let Some(sub) = SUBMAP.read().ok()?.as_ref().map(|(_, b)| b.clone()) {
        let cmd = decide_submap(&sub, key, mods)?;
        // in game mode and on pause, submap keys (and Esc) go to the app
        return (!blocked || matches!(cmd, Command::Pause | Command::Quit)).then_some(cmd);
    }
    // AltGr arrives as LCtrl + RAlt: it types characters, it is not Ctrl
    if !(mods.alt || mods.ctrl || mods.win) || (mods.ctrl && !mods.alt && down(VK_RMENU)) {
        return None;
    }
    let guard = BINDINGS.read().ok()?;
    let b = guard.as_ref()?;
    let cmd = b.get(&(mods, key))?.clone();
    if blocked && !matches!(cmd, Command::Pause | Command::Quit) {
        // the key does nothing here: say why (a pause is easy to turn on by accident)
        if !GAME.load(Ordering::Relaxed) && paused_key_due(unsafe { GetTickCount64() }) {
            send(Msg::PausedKey);
        }
        return None;
    }
    Some(cmd)
}

fn paused_key_due(now: u64) -> bool {
    let last = PAUSED_KEY.load(Ordering::Relaxed);
    let due = last == 0 || now.saturating_sub(last) >= PAUSED_KEY_EVERY_MS;
    if due {
        PAUSED_KEY.store(now, Ordering::Relaxed);
    }
    due
}

unsafe extern "system" fn hook_proc(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if code < 0 {
            return CallNextHookEx(None, code, wp, lp);
        }
        LAST_CALL.store(GetTickCount64(), Ordering::Relaxed);
        let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
        if k.dwExtraInfo == INPUT_TAG || is_modifier(k.vkCode) {
            return CallNextHookEx(None, code, wp, lp);
        }
        let scan = if k.scanCode != 0 { k.scanCode } else { MapVirtualKeyW(k.vkCode, MAPVK_VK_TO_VSC) };
        let key = Key { scan, extended: k.flags.0 & LLKHF_EXTENDED != 0 };
        let msg = wp.0 as u32;
        let is_down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;

        if !is_down {
            let was = SWALLOWED.with(|s| s.borrow_mut().remove(&key));
            return if was { LRESULT(1) } else { CallNextHookEx(None, code, wp, lp) };
        }

        let mods = current_mods();
        if let Some(cmd) = decide(key, mods) {
            send_mask();
            SUBMAP_USED.store(GetTickCount64(), Ordering::Relaxed);
            // autorepeat (the key is held): repeat only focus and resize,
            // otherwise holding Alt+2 would switch the workspace several times
            let repeat = SWALLOWED.with(|s| !s.borrow_mut().insert(key));
            if !repeat || matches!(cmd, Command::Focus(_) | Command::Resize(_)) {
                let leave = !matches!(cmd, Command::Submap(_)) && in_once_submap();
                send(Msg::Command(cmd));
                if leave {
                    send(Msg::Command(Command::Submap(None)));
                }
            }
            return LRESULT(1);
        }
        CallNextHookEx(None, code, wp, lp)
    }
}

/// Window procedure of the Raw Input sink: notes the time of every keyboard event.
unsafe extern "system" fn raw_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if m == WM_INPUT {
        LAST_RAW.store(unsafe { GetTickCount64() }, Ordering::Relaxed);
    }
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

/// A message-only window that receives keyboard Raw Input even in the background.
/// This tells "the user typed but the hook was not called" apart from "nobody typed"
/// (mouse and gamepad input do not count).
fn register_raw() {
    unsafe {
        let class = windows::core::w!("TesselRawKeys");
        let wc = WNDCLASSW { lpfnWndProc: Some(raw_proc), lpszClassName: class, ..Default::default() };
        RegisterClassW(&wc);
        let Ok(h) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            windows::core::w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        ) else {
            crate::log::warn("raw input: no window, the keyboard hook check falls back to idle time");
            return;
        };
        let dev = RAWINPUTDEVICE { usUsagePage: 0x01, usUsage: 0x06, dwFlags: RIDEV_INPUTSINK, hwndTarget: h };
        match RegisterRawInputDevices(&[dev], std::mem::size_of::<RAWINPUTDEVICE>() as u32) {
            Ok(()) => RAW_OK.store(true, Ordering::Relaxed),
            Err(e) => crate::log::warn(format!("raw input: {e}; the keyboard hook check falls back to idle time")),
        }
    }
}

/// Whether Windows seems to have removed the hook: a key was pressed (Raw Input saw it)
/// but the hook callback has not run since. Without Raw Input: no callback for a minute
/// while the user was active (mouse included, so this guess is rougher).
pub fn looks_dead(idle_ms: u64) -> bool {
    let call = LAST_CALL.load(Ordering::Relaxed);
    if RAW_OK.load(Ordering::Relaxed) {
        let raw = LAST_RAW.load(Ordering::Relaxed);
        // the hook runs before Raw Input is delivered, so a live hook always has call >= raw - ε
        return raw > call + 1000 && unsafe { GetTickCount64() }.saturating_sub(raw) > 200;
    }
    since_last_call_ms() > 60_000 && idle_ms < 5_000
}

fn install() -> Option<HHOOK> {
    unsafe {
        match SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook_proc), None, 0) {
            Ok(h) => Some(h),
            Err(e) => {
                crate::log::error(format!("SetWindowsHookExW: {e}"));
                None
            }
        }
    }
}

/// Starts the hook thread. Returns immediately.
pub fn start() {
    std::thread::Builder::new()
        .name("keyboard".into())
        .spawn(|| unsafe {
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
            THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            let mut hook = install();
            LAST_CALL.store(GetTickCount64(), Ordering::Relaxed);
            register_raw();
            crate::log::info("keyboard hook installed");
            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                if msg.hwnd.is_invalid() && msg.message == WM_REHOOK {
                    // install the new one first, then remove the old one: no gap
                    let new = install();
                    if let Some(old) = hook {
                        let _ = UnhookWindowsHookEx(old);
                    }
                    hook = new;
                    LAST_CALL.store(GetTickCount64(), Ordering::Relaxed);
                    crate::log::warn("keyboard hook reinstalled (a key press did not reach it)");
                    continue;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            if let Some(h) = hook {
                let _ = UnhookWindowsHookEx(h);
            }
        })
        .expect("keyboard thread");
}

/// Reinstall the hook (if Windows silently removed it after a timeout).
pub fn reinstall() {
    let tid = THREAD.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_REHOOK, WPARAM(0), LPARAM(0));
        }
    }
}

pub fn stop() {
    let tid = THREAD.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}

/// Milliseconds since the last callback invocation.
pub fn since_last_call_ms() -> u64 {
    unsafe { GetTickCount64() }.saturating_sub(LAST_CALL.load(Ordering::Relaxed))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{parse_combo, parse_command};
    use crate::layout::Dir;

    fn sub(pairs: &[(&str, &str)]) -> Bindings {
        pairs.iter().map(|(k, v)| (parse_combo(k).unwrap(), parse_command(v).unwrap())).collect()
    }

    #[test]
    fn submap_decisions() {
        let b = sub(&[("h", "resize left"), ("shift+h", "move left")]);
        let (none, h) = parse_combo("h").unwrap();
        assert_eq!(decide_submap(&b, h, none), Some(Command::Resize(Dir::Left)));
        let (sh, _) = parse_combo("shift+h").unwrap();
        assert_eq!(decide_submap(&b, h, sh), Some(Command::Move(Dir::Left)));
        // Esc without modifiers exits; with Alt it is passed through
        let (_, esc) = parse_combo("esc").unwrap();
        assert_eq!(decide_submap(&b, esc, none), Some(Command::Submap(None)));
        let (alt, _) = parse_combo("alt+esc").unwrap();
        assert_eq!(decide_submap(&b, esc, alt), None);
        // unbound keys and global Alt combos pass through
        let (_, j) = parse_combo("j").unwrap();
        assert_eq!(decide_submap(&b, j, none), None);
        assert_eq!(decide_submap(&b, h, alt), None);
        // Esc can be rebound
        let b = sub(&[("esc", "workspace 1")]);
        assert_eq!(decide_submap(&b, esc, none), Some(Command::Workspace(1)));
    }

    #[test]
    fn a_hint_on_pause_once_in_a_while() {
        PAUSED_KEY.store(0, Ordering::Relaxed);
        assert!(paused_key_due(50_000));
        assert!(!paused_key_due(50_100), "not for every key");
        assert!(!paused_key_due(50_000 + PAUSED_KEY_EVERY_MS - 1));
        assert!(paused_key_due(50_000 + PAUSED_KEY_EVERY_MS));
    }

    #[test]
    fn enter_and_leave_submap() {
        let mut m = HashMap::new();
        m.insert("resize".to_string(), sub(&[("h", "resize left")]));
        set_submaps(m.clone());
        assert!(enter_submap(Some("nope")).is_err());
        assert_eq!(enter_submap(Some("resize")), Ok(true));
        assert_eq!(enter_submap(Some("resize")), Ok(false));
        assert!(!in_once_submap());
        set_once(["resize".to_string()]);
        assert!(in_once_submap());
        set_once([]);
        assert_eq!(active_submap().as_deref(), Some("resize"));
        // a reloaded config without this submap: exit
        set_submaps(HashMap::new());
        assert_eq!(active_submap(), None);
        set_submaps(m);
        assert_eq!(enter_submap(Some("resize")), Ok(true));
        assert_eq!(enter_submap(None), Ok(true));
        assert_eq!(active_submap(), None);
    }
}
