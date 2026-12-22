//! Win32 wrappers for windows: properties, the "should we manage it" filter, positioning, focus.

use std::ffi::c_void;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{BOOL, PCWSTR, PWSTR};

use crate::geom::Rect;

pub fn hwnd(v: isize) -> HWND {
    HWND(v as *mut c_void)
}

pub fn val(h: HWND) -> isize {
    h.0 as isize
}

pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

pub fn rect_of(r: &RECT) -> Rect {
    Rect::from_ltrb(r.left, r.top, r.right, r.bottom)
}

pub fn exists(h: isize) -> bool {
    unsafe { IsWindow(Some(hwnd(h))).as_bool() }
}

pub fn visible(h: isize) -> bool {
    unsafe { IsWindowVisible(hwnd(h)).as_bool() }
}

pub fn minimized(h: isize) -> bool {
    unsafe { IsIconic(hwnd(h)).as_bool() }
}

pub fn maximized(h: isize) -> bool {
    unsafe { IsZoomed(hwnd(h)).as_bool() }
}

pub fn class(h: isize) -> String {
    let mut buf = [0u16; 256];
    let n = unsafe { GetClassNameW(hwnd(h), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// Window title. InternalGetWindowText reads it without sending WM_GETTEXT, so a busy or
/// hung app cannot block the caller (GetWindowText would wait for the app's thread).
pub fn title(h: isize) -> String {
    let mut buf = [0u16; 512];
    let n = unsafe { InternalGetWindowText(hwnd(h), &mut buf) };
    String::from_utf16_lossy(&buf[..n.max(0) as usize])
}

/// The monitor (HMONITOR) that has most of `r`.
pub fn monitor_of(r: Rect) -> isize {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromRect};
    let rc = RECT { left: r.x, top: r.y, right: r.right(), bottom: r.bottom() };
    unsafe { MonitorFromRect(&rc, MONITOR_DEFAULTTONEAREST) }.0 as isize
}

pub fn pid(h: isize) -> u32 {
    let mut pid = 0u32;
    unsafe { GetWindowThreadProcessId(hwnd(h), Some(&mut pid)) };
    pid
}

/// The process that started `pid` (0 when unknown). Takes a process snapshot: not for every event.
pub fn parent_pid(pid: u32) -> u32 {
    use windows::Win32::System::Diagnostics::ToolHelp::*;
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return 0 };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        let mut parent = 0;
        while ok {
            if e.th32ProcessID == pid {
                parent = e.th32ParentProcessID;
                break;
            }
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = windows::Win32::Foundation::CloseHandle(snap);
        parent
    }
}

/// The process exe name (e.g. "chrome.exe"). Empty if access is denied.
pub fn exe_of_pid(pid: u32) -> String {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return String::new() };
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let res = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        if res.is_ok() {
            let full = String::from_utf16_lossy(&buf[..len as usize]);
            full.rsplit('\\').next().unwrap_or(&full).to_string()
        } else {
            String::new()
        }
    }
}

pub fn style(h: isize) -> WINDOW_STYLE {
    WINDOW_STYLE(unsafe { GetWindowLongPtrW(hwnd(h), GWL_STYLE) } as u32)
}

pub fn ex_style(h: isize) -> WINDOW_EX_STYLE {
    WINDOW_EX_STYLE(unsafe { GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE) } as u32)
}

pub fn owner(h: isize) -> isize {
    unsafe { GetWindow(hwnd(h), GW_OWNER).map(val).unwrap_or(0) }
}

pub fn root(h: isize) -> isize {
    unsafe { val(GetAncestor(hwnd(h), GA_ROOT)) }
}

/// DWMWA_CLOAKED flags: 1 = APP, 2 = SHELL, 4 = INHERITED.
pub fn cloaked(h: isize) -> u32 {
    let mut v: u32 = 0;
    unsafe {
        let _ = DwmGetWindowAttribute(hwnd(h), DWMWA_CLOAKED, &mut v as *mut u32 as *mut c_void, 4);
    }
    v
}

pub fn window_rect(h: isize) -> Option<Rect> {
    let mut r = RECT::default();
    unsafe { GetWindowRect(hwnd(h), &mut r).ok()? };
    Some(rect_of(&r))
}

/// Visible window bounds without the invisible frame (DWMWA_EXTENDED_FRAME_BOUNDS).
pub fn frame_rect(h: isize) -> Option<Rect> {
    let mut r = RECT::default();
    let ok = unsafe {
        DwmGetWindowAttribute(
            hwnd(h),
            DWMWA_EXTENDED_FRAME_BOUNDS,
            &mut r as *mut RECT as *mut c_void,
            std::mem::size_of::<RECT>() as u32,
        )
    };
    if ok.is_ok() { Some(rect_of(&r)) } else { window_rect(h) }
}

/// Classes we never manage (the Windows shell, utility windows).
const IGNORED_CLASSES: &[&str] = &[
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Progman",
    "WorkerW",
    "Windows.UI.Core.CoreWindow",
    "XamlExplorerHostIslandWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "NotifyIconOverflowWindow",
    "ForegroundStaging",
    "MultitaskingViewFrame",
    "Xaml_WindowedPopupClass",
    "PseudoConsoleWindow",
    "tooltips_class32",
    "#32768", // menu
    "IME",
    "MSCTFIME UI",
    "SysShadow",
];

const IGNORED_EXES: &[&str] = &[
    "shellexperiencehost.exe",
    "startmenuexperiencehost.exe",
    "searchhost.exe",
    "searchapp.exe",
    "lockapp.exe",
    "textinputhost.exe",
    "tessel.exe",
    "tessel-guard.exe",
];

/// What is known about a window when deciding whether to manage it.
#[derive(Debug, Clone)]
pub struct Info {
    pub hwnd: isize,
    pub class: String,
    pub title: String,
    pub exe: String,
    pub style: WINDOW_STYLE,
    pub ex_style: WINDOW_EX_STYLE,
}

pub fn info(h: isize) -> Info {
    Info { hwnd: h, class: class(h), title: title(h), exe: exe_of_pid(pid(h)), style: style(h), ex_style: ex_style(h) }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// A regular app window: tile it.
    Tile,
    /// An app window that is better floating (topmost, not resizable).
    Float,
    /// Not ours: leave it alone.
    Ignore,
    /// Not ready yet (invisible/cloaked/untitled): check again later.
    NotYet,
}

/// Base filter without user rules.
pub fn classify(i: &Info, our_pid: u32) -> Verdict {
    let h = i.hwnd;
    if !exists(h) || root(h) != h {
        return Verdict::Ignore;
    }
    if pid(h) == our_pid {
        return Verdict::Ignore;
    }
    if i.style.contains(WS_CHILD) {
        return Verdict::Ignore;
    }
    if i.ex_style.contains(WS_EX_TOOLWINDOW) || i.ex_style.contains(WS_EX_NOACTIVATE) {
        return Verdict::Ignore;
    }
    if IGNORED_CLASSES.iter().any(|c| i.class.eq_ignore_ascii_case(c)) {
        return Verdict::Ignore;
    }
    let exe = i.exe.to_lowercase();
    if IGNORED_EXES.contains(&exe.as_str()) {
        return Verdict::Ignore;
    }
    // Dialogs and other owned windows keep themselves above their owner.
    if owner(h) != 0 {
        return Verdict::Ignore;
    }
    // Borderless games (WS_POPUP without a title bar) and splash screens are not tiled.
    let has_frame = i.style.contains(WS_CAPTION) || i.style.contains(WS_THICKFRAME);
    if !has_frame {
        return Verdict::Ignore;
    }
    if !visible(h) || cloaked(h) != 0 {
        return Verdict::NotYet;
    }
    if i.title.is_empty() {
        return Verdict::NotYet;
    }
    if let Some(r) = window_rect(h)
        && (r.w <= 1 || r.h <= 1)
    {
        return Verdict::NotYet;
    }
    if i.ex_style.contains(WS_EX_TOPMOST) || !i.style.contains(WS_THICKFRAME) {
        return Verdict::Float;
    }
    Verdict::Tile
}

/// Top-level windows in Z order (top to bottom).
pub fn top_level_windows() -> Vec<isize> {
    unsafe extern "system" fn cb(h: HWND, lp: LPARAM) -> BOOL {
        unsafe {
            let v = &mut *(lp.0 as *mut Vec<isize>);
            v.push(val(h));
        }
        true.into()
    }
    let mut v: Vec<isize> = vec![];
    unsafe {
        let _ = EnumWindows(Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v
}

/// Sets the window's visible bounds to `target`, compensating for the invisible frame.
/// Returns false if the window is already in place (nothing was done).
pub fn place(h: isize, target: Rect) -> bool {
    place_ex(h, target, false)
}

/// Like `place`, but moves first and resizes separately afterwards.
/// The classic console (conhost), when given a size above its maximum, clamps it
/// and ignores the new position too: the window stays where it was and sticks out off screen.
pub fn place_split(h: isize, target: Rect) -> bool {
    place_ex(h, target, true)
}

fn place_ex(h: isize, target: Rect, split: bool) -> bool {
    if minimized(h) {
        return false;
    }
    if maximized(h) {
        // async: ShowWindow on another app's window waits for that app's thread
        unsafe {
            let _ = ShowWindowAsync(hwnd(h), SW_SHOWNOACTIVATE);
        }
    }
    let (Some(win), Some(frame)) = (window_rect(h), frame_rect(h)) else { return false };
    if frame.near(&target, 1) {
        return false;
    }
    // invisible frame = difference between GetWindowRect and the visible bounds
    let l = frame.x - win.x;
    let t = frame.y - win.y;
    let r = win.right() - frame.right();
    let b = win.bottom() - frame.bottom();
    let x = target.x - l;
    let y = target.y - t;
    let w = target.w + l + r;
    let hgt = target.h + t + b;
    let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
    unsafe {
        if split {
            // async calls are processed in order on the window's thread: position first, then size
            let _ = SetWindowPos(hwnd(h), None, x, y, 0, 0, flags | SWP_NOSIZE);
            let _ = SetWindowPos(hwnd(h), None, 0, 0, w, hgt, flags | SWP_NOMOVE);
        } else {
            let _ = SetWindowPos(hwnd(h), None, x, y, w, hgt, flags);
        }
    }
    true
}

/// Raises a window above the others without activating it (for fullscreen).
pub fn raise(h: isize) {
    unsafe {
        let _ = SetWindowPos(
            hwnd(h),
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_ASYNCWINDOWPOS,
        );
    }
}

pub fn foreground() -> isize {
    unsafe { val(GetForegroundWindow()) }
}

/// Marker for our own SendInput events: the hook lets them through.
pub const INPUT_TAG: usize = 0x5445_5353; // "TESS"

/// Makes a window active. Windows only allows SetForegroundWindow for the process
/// that received the last input, so we first send an "empty" mouse move (like komorebi).
pub fn focus(h: isize) -> bool {
    if foreground() == h {
        return true;
    }
    unsafe {
        let input = INPUT {
            r#type: INPUT_MOUSE,
            Anonymous: INPUT_0 {
                mi: MOUSEINPUT {
                    dx: 0,
                    dy: 0,
                    mouseData: 0,
                    dwFlags: MOUSEEVENTF_MOVE,
                    time: 0,
                    dwExtraInfo: INPUT_TAG,
                },
            },
        };
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
        if minimized(h) {
            let _ = ShowWindowAsync(hwnd(h), SW_RESTORE);
        }
        SetForegroundWindow(hwnd(h)).as_bool()
    }
}

/// Takes focus away from windows (to the desktop) so input does not go to a hidden window.
/// Restore a minimized window.
pub fn restore(h: isize) {
    unsafe {
        let _ = ShowWindowAsync(hwnd(h), SW_RESTORE);
    }
}

/// The window's thread answers within `ms` (a style change sends it messages and waits for
/// them, so a busy app would block the core; such a window is simply left for later).
pub fn responsive(h: isize, ms: u32) -> bool {
    let mut res = 0usize;
    let r = unsafe {
        SendMessageTimeoutW(hwnd(h), WM_NULL, WPARAM(0), LPARAM(0), SMTO_ABORTIFHUNG | SMTO_BLOCK, ms, Some(&mut res))
    };
    r.0 != 0
}

/// The smallest visible frame the window accepts, in physical pixels: the minimum it gives Windows
/// itself (WM_GETMINMAXINFO), less its invisible borders. None when it does not answer within
/// `ms` (a busy app is not waited for) or keeps the system's default minimum.
pub fn min_frame(h: isize, ms: u32) -> Option<(i32, i32)> {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetDpiForWindow, MDT_EFFECTIVE_DPI};
    let mut mmi = MINMAXINFO::default();
    let mut res = 0usize;
    let ok = unsafe {
        SendMessageTimeoutW(
            hwnd(h),
            WM_GETMINMAXINFO,
            WPARAM(0),
            LPARAM(&mut mmi as *mut MINMAXINFO as isize),
            SMTO_ABORTIFHUNG | SMTO_BLOCK,
            ms,
            Some(&mut res),
        )
    };
    if ok.0 == 0 {
        return None;
    }
    let (w, h_) = (mmi.ptMinTrackSize.x, mmi.ptMinTrackSize.y);
    // the system default (SM_CXMINTRACK…) says nothing about the app
    let (dw, dh) = unsafe { (GetSystemMetrics(SM_CXMINTRACK), GetSystemMetrics(SM_CYMINTRACK)) };
    if w <= dw && h_ <= dh {
        return None;
    }
    // an app that is not per-monitor aware answers in its own (smaller) pixels
    let scale = unsafe {
        let own = GetDpiForWindow(hwnd(h));
        let (mut x, mut y) = (96u32, 96u32);
        let _ = GetDpiForMonitor(MonitorFromWindow(hwnd(h), MONITOR_DEFAULTTONEAREST), MDT_EFFECTIVE_DPI, &mut x, &mut y);
        if own == 0 || x == 0 { 1.0 } else { x as f32 / own as f32 }
    };
    let (w, h_) = ((w as f32 * scale).round() as i32, (h_ as f32 * scale).round() as i32);
    // the answer is for the whole window rect; the layout places the visible frame
    let (bw, bh) = match (window_rect(h), frame_rect(h)) {
        (Some(wr), Some(fr)) => ((wr.w - fr.w).max(0), (wr.h - fr.h).max(0)),
        _ => (0, 0),
    };
    Some(((w - bw).max(0), (h_ - bh).max(0)))
}

/// How long `fade` / `unfade` wait for a window before leaving it alone.
const STYLE_WAIT_MS: u32 = 100;

pub fn focus_desktop() {
    unsafe {
        let shell = GetShellWindow();
        if !shell.is_invalid() {
            focus(val(shell));
        }
    }
}

/// Windows shell windows (desktop, Alt+Tab, Start, taskbar): never a "game".
pub fn is_shell_window(h: isize) -> bool {
    if is_desktop(h) {
        return true;
    }
    let c = class(h);
    if IGNORED_CLASSES.iter().any(|x| c.eq_ignore_ascii_case(x)) {
        return true;
    }
    let exe = exe_of_pid(pid(h)).to_lowercase();
    exe == "explorer.exe" || IGNORED_EXES.contains(&exe.as_str())
}

/// The desktop (Progman/WorkerW): spans all monitors.
pub fn is_desktop(h: isize) -> bool {
    let shell = unsafe { val(GetShellWindow()) };
    h == shell || matches!(class(h).as_str(), "Progman" | "WorkerW")
}

pub fn close(h: isize) {
    unsafe {
        let _ = PostMessageW(Some(hwnd(h)), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

pub fn cursor_pos() -> (i32, i32) {
    let mut p = POINT::default();
    unsafe {
        let _ = GetCursorPos(&mut p);
    }
    (p.x, p.y)
}

pub fn set_cursor(x: i32, y: i32) {
    unsafe {
        let _ = SetCursorPos(x, y);
    }
}

/// Whether the window maximized itself over the whole monitor (a game, F11): then we leave it alone.
pub fn self_fullscreen(h: isize, monitor: &Rect) -> bool {
    let s = style(h);
    match window_rect(h) {
        Some(r) => {
            !s.contains(WS_CAPTION)
                && r.x <= monitor.x
                && r.y <= monitor.y
                && r.right() >= monitor.right()
                && r.bottom() >= monitor.bottom()
        }
        None => false,
    }
}

/// User state according to Windows: 2 = fullscreen app, 3 = D3D fullscreen, 4 = presentation.
pub fn notification_state() -> i32 {
    unsafe { windows::Win32::UI::Shell::SHQueryUserNotificationState().map(|s| s.0).unwrap_or(1) }
}

pub fn pcwstr(v: &[u16]) -> PCWSTR {
    PCWSTR(v.as_ptr())
}

/// Process-wide hardening, first thing in every program:
/// - DLLs load only from the program's folder and System32, never from the current folder;
/// - an elevated process ignores junctions and symlinks made by non-admins (Windows 11+), so a
///   user-writable folder it writes to (%LOCALAPPDATA%\tessel) cannot redirect a write or delete
///   to a system file.
pub fn harden_process() {
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_DEFAULT_DIRS, SetDefaultDllDirectories};
    use windows::Win32::System::Threading::{ProcessRedirectionTrustPolicy, SetProcessMitigationPolicy};
    unsafe {
        let _ = SetDefaultDllDirectories(LOAD_LIBRARY_SEARCH_DEFAULT_DIRS);
        if self_elevated() {
            // PROCESS_MITIGATION_REDIRECTION_TRUST_POLICY: bit 0 is EnforceRedirectionTrust
            let flags: u32 = 1;
            let _ = SetProcessMitigationPolicy(ProcessRedirectionTrustPolicy, &flags as *const u32 as *const c_void, 4);
        }
    }
}

pub fn self_elevated() -> bool {
    unsafe { token_elevated(GetCurrentProcess()) }.unwrap_or(false)
}

/// Whether the process runs as administrator. One that does not let us look at it (we have fewer
/// rights than it does) counts as elevated.
pub fn pid_elevated(pid: u32) -> bool {
    unsafe {
        let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) else { return true };
        let r = token_elevated(h);
        let _ = CloseHandle(h);
        r.unwrap_or(true)
    }
}

unsafe fn token_elevated(process: HANDLE) -> Option<bool> {
    use windows::Win32::Security::*;
    unsafe {
        let mut tok = HANDLE::default();
        if OpenProcessToken(process, TOKEN_QUERY, &mut tok).is_err() {
            return None;
        }
        let mut elev = TOKEN_ELEVATION::default();
        let mut ret = 0u32;
        let r = GetTokenInformation(
            tok,
            TokenElevation,
            Some(&mut elev as *mut _ as *mut c_void),
            std::mem::size_of::<TOKEN_ELEVATION>() as u32,
            &mut ret,
        );
        let _ = CloseHandle(tok);
        r.is_ok().then_some(elev.TokenIsElevated != 0)
    }
}

/// Window border color (DWMWA_BORDER_COLOR, Windows 11). None means the system color.
pub fn set_border(h: isize, color: Option<u32>) {
    use windows::Win32::Graphics::Dwm::{DWMWA_BORDER_COLOR, DwmSetWindowAttribute};
    let v: u32 = color.unwrap_or(0xFFFF_FFFF); // DWMWA_COLOR_DEFAULT
    unsafe {
        let _ = DwmSetWindowAttribute(hwnd(h), DWMWA_BORDER_COLOR, &v as *const u32 as *const std::ffi::c_void, 4);
    }
}

/// The window's invisible frame (left, top, right, bottom): GetWindowRect minus the visible bounds.
pub fn insets(h: isize) -> Option<(i32, i32, i32, i32)> {
    let (win, frame) = (window_rect(h)?, frame_rect(h)?);
    Some((frame.x - win.x, frame.y - win.y, win.right() - frame.right(), win.bottom() - frame.bottom()))
}

/// Set the window's visible bounds to `target` using a known invisible frame (for animation frames:
/// no extra DWM queries). Asynchronous, so a hung app does not block the caller.
pub fn set_frame(h: isize, target: Rect, ins: (i32, i32, i32, i32)) {
    let (l, t, r, b) = ins;
    let flags = SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOOWNERZORDER | SWP_ASYNCWINDOWPOS;
    unsafe {
        let _ = SetWindowPos(hwnd(h), None, target.x - l, target.y - t, target.w + l + r, target.h + t + b, flags);
    }
}

/// The app does not respond to messages (no point animating it).
pub fn hung(h: isize) -> bool {
    unsafe { IsHungAppWindow(hwnd(h)).as_bool() }
}

/// The window's transparency before we touched it, so it can be restored.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Opacity {
    /// We added WS_EX_LAYERED (otherwise the window was already layered with its own settings).
    pub added: bool,
    pub key: u32,
    pub alpha: u8,
    pub flags: u32,
}

/// Make a window semi-transparent (`alpha` 0…255). Returns what it was before, or None
/// if the window draws itself via UpdateLayeredWindow: such windows must not be touched.
pub fn fade(h: isize, alpha: u8) -> Option<Opacity> {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE);
        let orig = if ex & WS_EX_LAYERED.0 as isize != 0 {
            let (mut key, mut a, mut flags) = (COLORREF(0), 0u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
            GetLayeredWindowAttributes(hwnd(h), Some(&mut key), Some(&mut a), Some(&mut flags)).ok()?;
            Opacity { added: false, key: key.0, alpha: if flags.0 & LWA_ALPHA.0 != 0 { a } else { 255 }, flags: flags.0 }
        } else {
            if !responsive(h, STYLE_WAIT_MS) {
                return None;
            }
            SetWindowLongPtrW(hwnd(h), GWL_EXSTYLE, ex | WS_EX_LAYERED.0 as isize);
            Opacity { added: true, key: 0, alpha: 255, flags: 0 }
        };
        // multiply the window's own transparency by ours, keep the color key (LWA_COLORKEY)
        if !set_alpha(h, &orig, alpha) {
            unfade(h, &orig);
            return None;
        }
        Some(orig)
    }
}

/// Change the transparency of an already dimmed window (`orig` is what `fade` returned). false on failure.
pub fn set_alpha(h: isize, orig: &Opacity, alpha: u8) -> bool {
    let a = (orig.alpha as u32 * alpha as u32 / 255) as u8;
    let flags = LAYERED_WINDOW_ATTRIBUTES_FLAGS((orig.flags & LWA_COLORKEY.0) | LWA_ALPHA.0);
    unsafe { SetLayeredWindowAttributes(hwnd(h), COLORREF(orig.key), a, flags).is_ok() }
}

/// Restore the window's transparency to what it was before `fade`.
pub fn unfade(h: isize, orig: &Opacity) {
    unsafe {
        if orig.added && !responsive(h, STYLE_WAIT_MS) {
            // busy app: make it opaque without touching its style (needs no answer from it)
            let _ = SetLayeredWindowAttributes(hwnd(h), COLORREF(0), 255, LWA_ALPHA);
        } else if orig.added {
            let ex = GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE);
            SetWindowLongPtrW(hwnd(h), GWL_EXSTYLE, ex & !(WS_EX_LAYERED.0 as isize));
            // without the layered style the window has to be redrawn
            let _ = windows::Win32::Graphics::Gdi::RedrawWindow(
                Some(hwnd(h)),
                None,
                None,
                windows::Win32::Graphics::Gdi::RDW_INVALIDATE | windows::Win32::Graphics::Gdi::RDW_FRAME | windows::Win32::Graphics::Gdi::RDW_ALLCHILDREN,
            );
        } else {
            let _ = SetLayeredWindowAttributes(hwnd(h), COLORREF(orig.key), orig.alpha, LAYERED_WINDOW_ATTRIBUTES_FLAGS(orig.flags));
        }
    }
}

/// Current window transparency (for tests): None if the window is not layered.
pub fn layered_alpha(h: isize) -> Option<u8> {
    unsafe {
        let ex = GetWindowLongPtrW(hwnd(h), GWL_EXSTYLE);
        if ex & WS_EX_LAYERED.0 as isize == 0 {
            return None;
        }
        let (mut a, mut flags) = (0u8, LAYERED_WINDOW_ATTRIBUTES_FLAGS(0));
        GetLayeredWindowAttributes(hwnd(h), None, Some(&mut a), Some(&mut flags)).ok()?;
        Some(if flags.0 & LWA_ALPHA.0 != 0 { a } else { 255 })
    }
}
