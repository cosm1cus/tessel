//! Short on-screen notification (`notify <text>`): a banner at the top center of the monitor for ~2.5 s.
//! `pin` keeps one on screen until `unpin` (the active key mode); a short one covers it for its time.
//! Like the workspace OSD (osd.rs) it uses GDI, never takes focus and lets the mouse through. The window
//! lives in its own thread, created only on the first notification.

use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use crate::geom::Rect;
use crate::win::{hwnd, val};

static HWND_N: AtomicIsize = AtomicIsize::new(0);
static PENDING: Mutex<Option<Note>> = Mutex::new(None);
static SHOWN: Mutex<Option<Note>> = Mutex::new(None);
/// The banner that stays (`pin`): it comes back after a short one.
static PINNED: Mutex<Option<Note>> = Mutex::new(None);
static STARTED: OnceLock<()> = OnceLock::new();
static FADE: AtomicU32 = AtomicU32::new(0);

const WM_NOTE: u32 = WM_APP + 20;
const WM_UNPIN: u32 = WM_APP + 21;
const TIMER_HIDE: usize = 1;
const TIMER_FADE: usize = 2;
const ALPHA: u8 = 235;
const SHOW_MS: u32 = 2500;
/// Longer text is truncated.
const MAX_CHARS: usize = 200;

#[derive(Clone)]
struct Note {
    text: String,
    mon: Rect,
    dpi: u32,
    pinned: bool,
}

/// Text to display: a single line, no control characters, at most MAX_CHARS long.
fn clean(text: &str) -> String {
    let one: String = text.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let one = one.trim();
    if one.chars().count() > MAX_CHARS {
        one.chars().take(MAX_CHARS - 1).collect::<String>() + "…"
    } else {
        one.to_string()
    }
}

/// Shows a notification on monitor `mon` (from any thread, non-blocking).
pub fn show(text: &str, mon: Rect, dpi: u32) {
    post(Note { text: clean(text), mon, dpi: dpi.max(96), pinned: false });
}

/// Shows a banner that stays until `unpin`.
pub fn pin(text: &str, mon: Rect, dpi: u32) {
    let n = Note { text: clean(text), mon, dpi: dpi.max(96), pinned: true };
    *PINNED.lock().unwrap() = Some(n.clone());
    post(n);
}

/// Takes the pinned banner away; a short notification over it stays for its time.
pub fn unpin() {
    if PINNED.lock().unwrap().take().is_some() {
        wake(WM_UNPIN);
    }
}

fn wake(m: u32) {
    let h = HWND_N.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(hwnd(h)), m, WPARAM(0), LPARAM(0));
        }
    }
}

fn post(n: Note) {
    if n.text.is_empty() {
        return;
    }
    *PENDING.lock().unwrap() = Some(n);
    STARTED.get_or_init(|| {
        if let Err(e) = std::thread::Builder::new().name("notify".into()).spawn(thread_main) {
            crate::log::error(format!("notify: failed to start the thread: {e}"));
        }
    });
    wake(WM_NOTE);
    // if the window doesn't exist yet, the thread shows PENDING right after creating it
}

fn thread_main() {
    unsafe {
        let Ok(hinst) = GetModuleHandleW(None) else { return };
        let class = w!("TesselNotify");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let Ok(h) = CreateWindowExW(
            WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TRANSPARENT,
            class,
            w!("tessel notify"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        ) else {
            crate::log::error("notify: failed to create the window");
            return;
        };
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), ALPHA, LWA_ALPHA);
        HWND_N.store(val(h), Ordering::SeqCst);
        let _ = PostMessageW(Some(h), WM_NOTE, WPARAM(0), LPARAM(0));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}

fn font(dpi: u32) -> HFONT {
    let px = 18 * dpi as i32 / 96;
    unsafe {
        CreateFontW(
            px,
            0,
            0,
            0,
            600,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Segoe UI"),
        )
    }
}

/// Fits the window to the new text and shows it.
unsafe fn place(h: HWND) {
    let Some(n) = PENDING.lock().unwrap().take() else { return };
    if n.pinned && PINNED.lock().unwrap().is_none() {
        // unpinned before it got here
        return;
    }
    let pinned = n.pinned;
    let s = |px: i32| px * n.dpi as i32 / 96;
    unsafe {
        // text width
        let dc = GetDC(Some(h));
        let f = font(n.dpi);
        let old = SelectObject(dc, f.into());
        let text: Vec<u16> = n.text.encode_utf16().collect();
        let mut sz = SIZE::default();
        let _ = GetTextExtentPoint32W(dc, &text, &mut sz);
        SelectObject(dc, old);
        let _ = DeleteObject(f.into());
        ReleaseDC(Some(h), dc);
        let w = (sz.cx + s(48)).clamp(s(160), (n.mon.w * 8 / 10).max(s(160)));
        let ht = s(44);
        let x = n.mon.x + (n.mon.w - w) / 2;
        let y = n.mon.y + s(64);
        *SHOWN.lock().unwrap() = Some(n);
        let _ = KillTimer(Some(h), TIMER_FADE);
        FADE.store(0, Ordering::Relaxed);
        let _ = SetLayeredWindowAttributes(h, COLORREF(0), ALPHA, LWA_ALPHA);
        let _ = SetWindowPos(h, Some(HWND_TOPMOST), x, y, w, ht, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        let _ = InvalidateRect(Some(h), None, true);
        if pinned {
            let _ = KillTimer(Some(h), TIMER_HIDE);
        } else {
            SetTimer(Some(h), TIMER_HIDE, SHOW_MS, None);
        }
    }
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        match m {
            WM_NOTE => {
                place(h);
                LRESULT(0)
            }
            WM_UNPIN => {
                if SHOWN.lock().unwrap().as_ref().is_some_and(|n| n.pinned) {
                    SetTimer(Some(h), TIMER_FADE, 16, None);
                }
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_HIDE => {
                let _ = KillTimer(Some(h), TIMER_HIDE);
                SetTimer(Some(h), TIMER_FADE, 16, None);
                LRESULT(0)
            }
            WM_TIMER if wp.0 == TIMER_FADE => {
                // fade out over ~150 ms
                let step = FADE.fetch_add(1, Ordering::Relaxed) + 1;
                if step >= 9 {
                    let _ = KillTimer(Some(h), TIMER_FADE);
                    let _ = ShowWindow(h, SW_HIDE);
                    let _ = SetLayeredWindowAttributes(h, COLORREF(0), ALPHA, LWA_ALPHA);
                    // the pinned one was under it
                    let back = PINNED.lock().unwrap().clone();
                    if let Some(n) = back {
                        PENDING.lock().unwrap().get_or_insert(n);
                        place(h);
                    }
                } else {
                    let a = (ALPHA as u32 * (9 - step) / 9) as u8;
                    let _ = SetLayeredWindowAttributes(h, COLORREF(0), a, LWA_ALPHA);
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                paint(h, dc);
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_NCHITTEST => LRESULT(-1), // HTTRANSPARENT
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

unsafe fn paint(h: HWND, dc: HDC) {
    let Some(n) = SHOWN.lock().unwrap().clone() else { return };
    let t = crate::theme::current();
    let s = |px: i32| px * n.dpi as i32 / 96;
    unsafe {
        let mut rc = RECT::default();
        let _ = GetClientRect(h, &mut rc);
        let bg = CreateSolidBrush(COLORREF(t.color("bg").colorref()));
        FillRect(dc, &rc, bg);
        let _ = DeleteObject(bg.into());
        let stripe = RECT { right: rc.left + s(4), ..rc };
        let accent = CreateSolidBrush(COLORREF(t.color("accent").colorref()));
        FillRect(dc, &stripe, accent);
        let _ = DeleteObject(accent.into());
        let f = font(n.dpi);
        let old = SelectObject(dc, f.into());
        SetBkMode(dc, TRANSPARENT);
        SetTextColor(dc, COLORREF(t.color("ink").colorref()));
        let mut r = RECT { left: rc.left + s(20), right: rc.right - s(16), ..rc };
        let mut text: Vec<u16> = n.text.encode_utf16().collect();
        DrawTextW(dc, &mut text, &mut r, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS | DT_NOPREFIX);
        SelectObject(dc, old);
        let _ = DeleteObject(f.into());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn text_is_cleaned() {
        assert_eq!(clean("  привіт\nсвіт\t "), "привіт світ");
        let long = "я".repeat(300);
        let c = clean(&long);
        assert_eq!(c.chars().count(), MAX_CHARS);
        assert!(c.ends_with('…'));
        assert_eq!(clean(" \n "), "");
    }
}
