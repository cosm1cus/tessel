//! tessel-e2e — automated test on the live desktop.
//! Starts tessel.exe with a test config, creates coloured test windows A–D,
//! presses hotkeys via SendInput, takes a screenshot after every step
//! and checks the state (hidden/visible, which monitor, no overlaps).
//! Output: out/e2e/report.md + step_XX.png. Do not touch the keyboard or mouse during the test.
//! `--shell` — shell (bar, dock, launcher, IPC) → out/shell/.
//! `--groups` — window groups with tabs (~40 s; with `--one`, only the first picture) → out/groups/.
//! `--clipboard` — clipboard history and emoji (~20 s) → out/clipboard/.
//! `--custom` — customization: themes, include, --check, tessel-msg, hooks, submaps, rules, DWM,
//! overlay border, animations, master, gaps, bar with modules, launcher, tessel-dmenu → out/e2e-custom/.

use std::collections::HashMap;
use std::ffi::c_void;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::mpsc::channel;
use std::time::{Duration, Instant};

use tessel::geom::Rect;
use tessel::monitors::{self, MonitorInfo};
use tessel::win;
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

// ---------- test windows ----------

const COLORS: [(u8, u8, u8); 4] = [(220, 60, 60), (60, 170, 80), (60, 110, 220), (220, 170, 40)];

/// How many times the test windows received TaskbarCreated (it is broadcast to all top-level windows).
static TB_CREATED: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
/// How many characters (WM_CHAR) the test windows received — whether a key reached the app.
static CHARS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// How a test window answers being moved and sized (one window per thread, so per thread).
#[derive(Clone, Copy, Default)]
struct Manner {
    /// Smallest frame it accepts (WM_GETMINMAXINFO), physical px; 0 — the system's.
    min: (i32, i32),
    /// Apply a new position only this long after the last request (as Electron apps lag behind).
    lazy_ms: u32,
}

const T_LAZY: usize = 77;

thread_local! {
    static MANNER: std::cell::Cell<Manner> = std::cell::Cell::new(Manner::default());
    /// A lazy window's last requested position, and whether it is applying it right now.
    static WANTED: std::cell::Cell<(Option<RECT>, bool)> = const { std::cell::Cell::new((None, false)) };
}

unsafe extern "system" fn victim_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        if m == RegisterWindowMessageW(w!("TaskbarCreated")) && GetWindowLongPtrW(h, GWLP_USERDATA) == 0 {
            TB_CREATED.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        if m == WM_CHAR {
            CHARS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        }
        let manner = MANNER.with(|c| c.get());
        match m {
            WM_GETMINMAXINFO if manner.min != (0, 0) => {
                let mmi = &mut *(lp.0 as *mut MINMAXINFO);
                mmi.ptMinTrackSize = POINT { x: manner.min.0, y: manner.min.1 };
                LRESULT(0)
            }
            WM_WINDOWPOSCHANGING if manner.lazy_ms > 0 => {
                let pos = &mut *(lp.0 as *mut WINDOWPOS);
                let (pending, applying) = WANTED.with(|c| c.get());
                if !applying && !pos.flags.contains(SWP_NOMOVE | SWP_NOSIZE) {
                    // a move and a size sent apart add up to one request
                    let mut cur = RECT::default();
                    let _ = GetWindowRect(h, &mut cur);
                    let cur = pending.unwrap_or(cur);
                    let x = if pos.flags.contains(SWP_NOMOVE) { cur.left } else { pos.x };
                    let y = if pos.flags.contains(SWP_NOMOVE) { cur.top } else { pos.y };
                    let (cx, cy) =
                        if pos.flags.contains(SWP_NOSIZE) { (cur.right - cur.left, cur.bottom - cur.top) } else { (pos.cx, pos.cy) };
                    // remember it and stay where we are for now
                    WANTED.with(|c| c.set((Some(RECT { left: x, top: y, right: x + cx, bottom: y + cy }), false)));
                    pos.flags |= SWP_NOMOVE | SWP_NOSIZE;
                    SetTimer(Some(h), T_LAZY, manner.lazy_ms, None);
                }
                DefWindowProcW(h, m, wp, lp)
            }
            WM_TIMER if wp.0 == T_LAZY => {
                let _ = KillTimer(Some(h), T_LAZY);
                if let (Some(r), _) = WANTED.with(|c| c.get()) {
                    WANTED.with(|c| c.set((None, true)));
                    let _ = SetWindowPos(
                        h,
                        None,
                        r.left,
                        r.top,
                        r.right - r.left,
                        r.bottom - r.top,
                        SWP_NOZORDER | SWP_NOACTIVATE,
                    );
                    WANTED.with(|c| c.set((None, false)));
                }
                LRESULT(0)
            }
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                let dc = BeginPaint(h, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(h, &mut rc);
                let idx = GetWindowLongPtrW(h, GWLP_USERDATA) as usize;
                let (r, g, b) = COLORS[idx % 4];
                let br = CreateSolidBrush(COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16));
                FillRect(dc, &rc, br);
                let _ = DeleteObject(br.into());
                let font = CreateFontW(
                    160,
                    0,
                    0,
                    0,
                    800,
                    0,
                    0,
                    0,
                    DEFAULT_CHARSET,
                    OUT_DEFAULT_PRECIS,
                    CLIP_DEFAULT_PRECIS,
                    ANTIALIASED_QUALITY,
                    0,
                    w!("Segoe UI"),
                );
                let old = SelectObject(dc, font.into());
                SetBkMode(dc, TRANSPARENT);
                SetTextColor(dc, COLORREF(0x00FFFFFF));
                let mut t: Vec<u16> = ((b'A' + idx as u8) as char).to_string().encode_utf16().collect();
                DrawTextW(dc, &mut t, &mut rc, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                SelectObject(dc, old);
                let _ = DeleteObject(font.into());
                let _ = EndPaint(h, &ps);
                LRESULT(0)
            }
            WM_SIZE => {
                let _ = InvalidateRect(Some(h), None, true);
                DefWindowProcW(h, m, wp, lp)
            }
            WM_DESTROY => {
                PostQuitMessage(0);
                LRESULT(0)
            }
            _ => DefWindowProcW(h, m, wp, lp),
        }
    }
}

fn spawn_victim(idx: usize) -> isize {
    spawn_victim_titled(idx, &format!("TESSEL-E2E {}", (b'A' + idx as u8) as char))
}

/// Test window with a custom title (for `match_title` rules).
fn spawn_victim_titled(idx: usize, title: &str) -> isize {
    spawn_victim_with(idx, title, Manner::default())
}

/// Test window that answers sizing its own way (a minimum size, lagging behind).
fn spawn_victim_with(idx: usize, title: &str, manner: Manner) -> isize {
    let title = title.to_string();
    let (tx, rx) = channel();
    std::thread::spawn(move || unsafe {
        MANNER.with(|c| c.set(manner));
        let hinst = GetModuleHandleW(PCWSTR::null()).map(|m| HINSTANCE(m.0)).unwrap_or_default();
        let class = w!("TesselE2EVictim");
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(victim_proc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: class,
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR(title.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            300 + idx as i32 * 60,
            250 + idx as i32 * 60,
            600,
            450,
            None,
            None,
            Some(hinst),
            None,
        )
        .expect("window");
        SetWindowLongPtrW(h, GWLP_USERDATA, idx as isize);
        let _ = ShowWindow(h, SW_SHOW);
        let _ = tx.send(h.0 as isize);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    rx.recv().unwrap()
}

// ---------- keys ----------

const LALT: (u16, u16) = (0xA4, 0x38);
const LSHIFT: (u16, u16) = (0xA0, 0x2A);
const LCTRL: (u16, u16) = (0xA2, 0x1D);
const BACKSPACE: (u16, u16) = (0x08, 0x0E);

fn key_input(vk: u16, scan: u16, up: bool) -> INPUT {
    let mut flags = KEYBD_EVENT_FLAGS(0);
    if up {
        flags |= KEYEVENTF_KEYUP;
    }
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 },
        },
    }
}

fn send(i: INPUT) {
    unsafe { SendInput(&[i], std::mem::size_of::<INPUT>() as i32) };
    std::thread::sleep(Duration::from_millis(25));
}

/// Key for a character: (vk, scan).
fn k(c: char) -> (u16, u16) {
    match c {
        '1'..='9' => (0x31 + (c as u16 - '1' as u16), 0x02 + (c as u16 - '1' as u16)),
        'h' => (0x48, 0x23),
        'j' => (0x4A, 0x24),
        'k' => (0x4B, 0x25),
        'l' => (0x4C, 0x26),
        'q' => (0x51, 0x10),
        'r' => (0x52, 0x13),
        's' => (0x53, 0x1F),
        'v' => (0x56, 0x2F),
        'g' => (0x47, 0x22),
        'o' => (0x4F, 0x18),
        '`' => (0xC0, 0x29),
        'f' => (0x46, 0x21),
        'e' => (0x45, 0x12),
        '.' => (0xBE, 0x34),
        '/' => (0xBF, 0x35),
        ' ' => (0x20, 0x39),
        '\t' => (0x09, 0x0F),
        '\r' => (0x0D, 0x1C),
        _ => panic!("key {c}"),
    }
}

fn chord(mods: &[(u16, u16)], c: char) {
    chord_key(mods, k(c));
}

fn chord_key(mods: &[(u16, u16)], (vk, sc): (u16, u16)) {
    for m in mods {
        send(key_input(m.0, m.1, false));
    }
    send(key_input(vk, sc, false));
    send(key_input(vk, sc, true));
    for m in mods.iter().rev() {
        send(key_input(m.0, m.1, true));
    }
}

/// The window under test in the files suite: keys go to it or nowhere (0: any window of the test).
static KEYS_FOR: AtomicIsize = AtomicIsize::new(0);

/// Whether plain keys would land in a window of the test. The user's programs must never get them: with a lost
/// focus the test would type into a chat or an editor, and Enter would send it.
fn may_type() -> bool {
    let target = KEYS_FOR.load(Ordering::SeqCst);
    if target == 0 {
        let ours = || {
            let f = win::foreground();
            let exe = win::exe_of_pid(win::pid(f)).to_lowercase();
            f == 0 || exe.starts_with("tessel") || ["explorer.exe", "conhost.exe"].contains(&exe.as_str())
        };
        // the focus may be on its way
        let ok = poll(1000, ours);
        if !ok {
            println!("  ..   keys not sent: another program's window is in the foreground");
        }
        return ok;
    }
    // while a slow file operation shows its progress, the window is disabled or behind it
    let ready = || win::foreground() == target && unsafe { IsWindowEnabled(win::hwnd(target)) }.as_bool();
    if ready() || poll(2000, || ready() || !win::exists(target)) && win::exists(target) {
        return true;
    }
    if win::exists(target) {
        win::focus(target);
        if poll(20_000, || ready() || !win::exists(target)) && win::exists(target) {
            return true;
        }
    }
    KEYS_FOR.store(0, Ordering::SeqCst);
    release_all();
    let gone = !win::exists(target);
    if !gone {
        unsafe {
            let _ = PostMessageW(Some(win::hwnd(target)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
    }
    panic!("stopped: the window under test {}", if gone { "has closed" } else { "lost the focus" });
}

/// Type text as Unicode input (independent of the keyboard layout).
fn type_text(t: &str) {
    if !may_type() {
        return;
    }
    for u in t.encode_utf16() {
        for up in [false, true] {
            let mut flags = KEYEVENTF_UNICODE;
            if up {
                flags |= KEYEVENTF_KEYUP;
            }
            send(INPUT {
                r#type: INPUT_KEYBOARD,
                Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: u, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
            });
        }
    }
}

fn tap_vk(vk: u16) {
    if may_type() {
        press_vk(vk);
    }
}

fn press_vk(vk: u16) {
    send(key_input(vk, 0, false));
    send(key_input(vk, 0, true));
}

/// Modifiers + key by VK (arrows, Home, letters for Ctrl+A/C/X).
fn chord_vk(mods: &[(u16, u16)], vk: u16) {
    for m in mods {
        send(key_input(m.0, m.1, false));
    }
    press_vk(vk);
    for m in mods.iter().rev() {
        send(key_input(m.0, m.1, true));
    }
}

fn clipboard_text() -> String {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    unsafe {
        if OpenClipboard(None).is_err() {
            return String::new();
        }
        let mut out = String::new();
        if let Ok(h) = GetClipboardData(13) {
            let p = GlobalLock(HGLOBAL(h.0)) as *const u16;
            if !p.is_null() {
                let mut n = 0;
                while *p.add(n) != 0 {
                    n += 1;
                }
                out = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
                let _ = GlobalUnlock(HGLOBAL(h.0));
            }
        }
        let _ = CloseClipboard();
        out
    }
}

/// Screen pixels (BGRA); `blt` — with or without CAPTUREBLT.
fn grab(x: i32, y: i32, w: i32, h: i32, blt: bool) -> Vec<u8> {
    unsafe {
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, w, h);
        let old = SelectObject(mem, bmp.into());
        let rop = if blt { SRCCOPY | CAPTUREBLT } else { SRCCOPY };
        let _ = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, rop);
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: w,
                biHeight: -h,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (w * h * 4) as usize];
        GetDIBits(mem, bmp, 0, h as u32, Some(buf.as_mut_ptr() as _), &mut bi, DIB_RGB_COLORS);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        buf
    }
}

fn luma_std(b: &[u8]) -> f64 {
    let v: Vec<f64> = b.chunks(4).map(|p| 0.11 * p[0] as f64 + 0.59 * p[1] as f64 + 0.3 * p[2] as f64).collect();
    let m = v.iter().sum::<f64>() / v.len() as f64;
    (v.iter().map(|x| (x - m) * (x - m)).sum::<f64>() / v.len() as f64).sqrt()
}

fn cheatsheet_window() -> Option<isize> {
    win::top_level_windows().into_iter().find(|h| win::class(*h) == "TesselCheatsheet" && win::visible(*h))
}

fn popup_window() -> Option<isize> {
    win::top_level_windows().into_iter().find(|h| win::class(*h) == "TesselPopup" && win::visible(*h))
}

fn launcher_window() -> Option<isize> {
    win::top_level_windows().into_iter().find(|h| win::class(*h) == "TesselLauncher" && win::visible(*h))
}

/// Put one format on the clipboard; `private` adds the mark password managers use.
fn put_clipboard(format: u32, data: &[u8], private: bool) {
    use windows::Win32::System::DataExchange::*;
    use windows::Win32::System::Memory::*;
    unsafe {
        if !poll(1000, || OpenClipboard(None).is_ok()) {
            return;
        }
        let _ = EmptyClipboard();
        let put = |f: u32, d: &[u8]| {
            let Ok(m) = GlobalAlloc(GMEM_MOVEABLE, d.len()) else { return };
            let p = GlobalLock(m) as *mut u8;
            std::ptr::copy_nonoverlapping(d.as_ptr(), p, d.len());
            let _ = GlobalUnlock(m);
            let _ = SetClipboardData(f, Some(HANDLE(m.0)));
        };
        if private {
            put(RegisterClipboardFormatW(w!("ExcludeClipboardContentFromMonitorProcessing")), &[1]);
        }
        put(format, data);
        let _ = CloseClipboard();
    }
    // the history reads it a moment later
    std::thread::sleep(Duration::from_millis(400));
}

fn put_text(t: &str, private: bool) {
    let b: Vec<u8> = t.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect();
    put_clipboard(13, &b, private);
}

/// A window that is one big text field.
fn spawn_editor(title: &str) -> isize {
    let title = title.to_string();
    let (tx, rx) = channel();
    std::thread::spawn(move || unsafe {
        let t: Vec<u16> = title.encode_utf16().chain([0]).collect();
        let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE | WINDOW_STYLE((ES_MULTILINE | ES_AUTOVSCROLL) as u32);
        let h = CreateWindowExW(WINDOW_EX_STYLE(0), w!("EDIT"), PCWSTR(t.as_ptr()), style, 300, 250, 700, 450, None, None, None, None).expect("editor");
        let _ = SetWindowTextW(h, w!(""));
        let _ = tx.send(win::val(h));
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    });
    rx.recv().unwrap()
}

/// Clipboard history and emoji: recorded, pasted and typed into the window that was active.
fn clipboard_test(root: &Path, exe: &Path) {
    let out = root.join("out").join("clipboard");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let _ = MSG_EXE.set(exe.parent().unwrap().join("tessel-msg.exe"));
    let cfg = out.join("config.toml");
    std::fs::write(&cfg, format!("include = [{}]\n", lit(&root.join("config").join("default.toml").display().to_string()))).unwrap();
    println!("Clipboard history and emoji: ~20 s. DO NOT touch the keyboard or mouse.");
    std::thread::sleep(Duration::from_secs(2));
    let mut t = T {
        out: out.clone(),
        dump: out.join("state.json"),
        report: "# Clipboard history and emoji\n".into(),
        step: 0,
        fails: 0,
        mons: monitors::enumerate(),
        names: HashMap::new(),
    };
    // the user's own text comes back at the end
    let before = clipboard_text();
    let mut child = std::process::Command::new(exe).arg("--no-elevate").env("TESSEL_CONFIG", &cfg).spawn().expect("tessel.exe");
    let up = poll(8000, || find_tessel_events().is_some()) && poll(8000, || !bar_windows().is_empty());
    t.check(up, "tessel started, bar is present");
    let ed = spawn_editor("TESSEL-E2E editor");
    std::thread::sleep(Duration::from_millis(1500));
    win::focus(ed);
    std::thread::sleep(Duration::from_millis(400));
    // the field's own text (WM_GETTEXT): win::title gives the caption, which a text field does not change
    let text = || {
        let mut b = [0u16; 512];
        let n = unsafe { GetWindowTextW(win::hwnd(ed), &mut b) };
        String::from_utf16_lossy(&b[..n.max(0) as usize])
    };

    put_text("first copy ґ", false);
    put_text("hidden-password", true);
    put_text("line one\r\nneedle in the second line", false);
    let mut dib = vec![0u8; 40];
    dib[0] = 40;
    dib[4] = 200;
    dib[8] = 100;
    dib[12] = 1;
    dib[14] = 32;
    for i in 0..200 * 100u32 {
        dib.extend_from_slice(&[(i % 200) as u8, 90, 220, 0]);
    }
    put_clipboard(8, &dib, false);
    put_text("last copy", false);

    let open = |c: char| {
        launcher_closed();
        chord(&[LALT, LSHIFT], c);
        let ok = poll(2000, || launcher_window().is_some());
        std::thread::sleep(Duration::from_millis(400));
        ok
    };
    let shot = |t: &mut T, name: &str, caption: &str| {
        if let Some(r) = launcher_window().and_then(win::frame_rect) {
            t.shot_rect(name, r, caption);
        }
    };
    t.check(open('v'), "Alt+Shift+V opens the launcher");
    shot(&mut t, "history.png", "Clipboard history: two texts, a picture, the first copy; no private copy");
    type_text("first");
    std::thread::sleep(Duration::from_millis(200));
    tap_vk(0x0D);
    t.check(poll(2500, || text() == "first copy ґ"), &format!("Enter pastes an older entry into the window ({:?})", text()));
    t.check(clipboard_text() == "first copy ґ", "and it is on the clipboard now");

    // no match: Enter does nothing and the launcher stays
    open('v');
    type_text("hidden");
    std::thread::sleep(Duration::from_millis(200));
    tap_vk(0x0D);
    std::thread::sleep(Duration::from_millis(400));
    t.check(launcher_window().is_some() && !text().contains("hidden"), "a copy marked as private is not in the history");

    open('v');
    type_text("needle");
    std::thread::sleep(Duration::from_millis(200));
    chord_vk(&[LSHIFT], 0x0D);
    t.check(poll(1500, || clipboard_text().ends_with("second line")), "found by its second line; Shift+Enter copies it");
    std::thread::sleep(Duration::from_millis(300));
    t.check(text() == "first copy ґ", "without pasting");

    open('v');
    type_text("image");
    std::thread::sleep(Duration::from_millis(200));
    tap_vk(0x0D);
    let has = |f: u32| unsafe { windows::Win32::System::DataExchange::IsClipboardFormatAvailable(f) }.is_ok();
    t.check(poll(2500, || has(8) && !has(13)), "a picture goes back to the clipboard");

    open('v');
    type_text("needle");
    std::thread::sleep(Duration::from_millis(200));
    chord_vk(&[LCTRL, LSHIFT], 0x0D);
    std::thread::sleep(Duration::from_millis(300));
    tap_vk(0x0D);
    std::thread::sleep(Duration::from_millis(300));
    t.check(launcher_window().is_some(), "Ctrl+Shift+Enter forgets an entry: it is not found any more");

    put_text("stays", false);
    t.check(open('.'), "Alt+Shift+. opens the launcher");
    shot(&mut t, "emoji.png", "Emoji");
    type_text("fire");
    std::thread::sleep(Duration::from_millis(250));
    shot(&mut t, "emoji_fire.png", "Emoji, `fire`");
    tap_vk(0x0D);
    t.check(poll(2500, || text() == "first copy ґ🔥"), &format!("Enter types the emoji into the window ({:?})", text()));
    t.check(clipboard_text() == "stays", "the clipboard is as it was");

    // the same key switches the tab of an open launcher, then closes it
    open('v');
    chord(&[LALT, LSHIFT], '.');
    std::thread::sleep(Duration::from_millis(400));
    t.check(launcher_window().is_some(), "another tab's key keeps the launcher open");
    chord(&[LALT, LSHIFT], '.');
    t.check(poll(1500, || launcher_window().is_none()), "the same key closes it");

    release_all();
    let _ = tmsg(&["quit"]);
    if !poll(8000, || matches!(child.try_wait(), Ok(Some(_)))) {
        t.check(false, "tessel exited after quit");
        let _ = child.kill();
    }
    let _ = child.wait();
    if !before.is_empty() {
        put_text(&before, false);
    }
    std::fs::write(out.join("report.md"), &t.report).unwrap();
    println!("Done: {} failed. Report: {}", t.fails, out.join("report.md").display());
}

/// The first group of the core's state dump.
#[derive(Default, Debug, Clone)]
struct GroupDump {
    ws: usize,
    tabs: Vec<isize>,
    active: isize,
    strip: Option<Rect>,
}

fn group_dump(p: &Path) -> Option<GroupDump> {
    let g = dump_value(p)["groups"].get(0)?.clone();
    Some(GroupDump {
        ws: g["ws"].as_u64()? as usize,
        tabs: g["tabs"].as_array()?.iter().filter_map(|x| x.as_i64()).map(|x| x as isize).collect(),
        active: g["active"].as_i64()? as isize,
        strip: serde_json::from_value(g["strip"].clone()).ok(),
    })
}

/// Window groups on an empty workspace, with test windows only (`--one`: just the first picture).
fn groups_test(root: &Path, exe: &Path, one: bool) {
    let out = root.join("out").join("groups");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let _ = MSG_EXE.set(exe.parent().unwrap().join("tessel-msg.exe"));
    let cfg = out.join("config.toml");
    let mut text = format!("include = [{}]\n", lit(&root.join("config").join("default.toml").display().to_string()));
    // a mode that waits for one key, and gives up after a second
    text += "[keys]\n\"alt+shift+o\" = \"submap group\"\n[keys.submap.group]\nonce = true\ntimeout = 1\n";
    text += "\"h\" = \"group left\"\n\"j\" = \"group down\"\n\"k\" = \"group up\"\n\"l\" = \"group right\"\n";
    std::fs::write(&cfg, text).unwrap();
    println!("Window groups: ~{} s. DO NOT touch the keyboard or mouse.", if one { 10 } else { 40 });
    std::thread::sleep(Duration::from_secs(2));
    let dump = out.join("state.json");
    let mut t = T {
        out: out.clone(),
        dump: dump.clone(),
        report: "# Window groups\n".into(),
        step: 0,
        fails: 0,
        mons: monitors::enumerate(),
        names: HashMap::new(),
    };
    let mut child = std::process::Command::new(exe)
        .arg("--no-elevate")
        .env("TESSEL_CONFIG", &cfg)
        .env("TESSEL_STATE_DUMP", &dump)
        .spawn()
        .expect("tessel.exe");
    let up = poll(8000, || find_tessel_events().is_some()) && poll(8000, || !bar_windows().is_empty());
    t.check(up, "tessel started, bar is present");

    let group = || group_dump(&dump).unwrap_or_default();
    // the group is what `f` wants, and the screen agrees: one visible tab, in its place, the strip above it
    let settled = |f: &dyn Fn(&GroupDump) -> bool| {
        poll(3000, || {
            let g = group();
            let shown: Vec<isize> = g.tabs.iter().copied().filter(|h| win::cloaked(*h) == 0).collect();
            let strip = find_visible("TesselTabs").and_then(win::window_rect);
            f(&g)
                && shown == [g.active]
                && g.strip.is_some_and(|s| strip.is_some_and(|w| w.near(&s, 1)))
                && dump_target(&dump, g.active).zip(win::frame_rect(g.active)).is_some_and(|(a, b)| a.near(&b, 2))
        })
    };
    // what `settled` saw, for a failed check: tabs by their place in the group
    let state = || {
        let g = group();
        let at = |h: isize| g.tabs.iter().position(|x| *x == h).map(|i| i as i32).unwrap_or(-1);
        let shown: Vec<i32> = g.tabs.iter().filter(|h| win::cloaked(**h) == 0).map(|h| at(*h)).collect();
        format!(
            "active {}, visible {shown:?}, foreground {}, strip {:?} / {:?}, window {:?} / {:?}",
            at(g.active),
            at(win::foreground()),
            g.strip,
            find_visible("TesselTabs").and_then(win::window_rect),
            dump_target(&dump, g.active),
            win::frame_rect(g.active),
        )
    };
    let focus = |h: isize| {
        let _ = tmsg(&["focus-window", &h.to_string()]);
        poll(2000, || win::foreground() == h)
    };
    let shot = |t: &mut T, name: &str, caption: &str| {
        std::thread::sleep(Duration::from_millis(250));
        let g = group();
        if let (Some(s), Some(w)) = (g.strip, win::frame_rect(g.active)) {
            t.shot_rect(name, expand(Rect::from_ltrb(s.x, s.y, s.right(), w.bottom()), 6), caption);
        }
    };

    // an empty workspace: the user's windows stay out of the way and out of the pictures
    let used: Vec<usize> = read_dump(&dump).ws_tiled.iter().filter(|(_, l)| !l.is_empty()).map(|(n, _)| *n).collect();
    let on: Vec<usize> = read_dump(&dump).mon_ws;
    let free: Vec<usize> = (3..=8).filter(|n| !used.contains(n) && !on.contains(n)).collect();
    let (here, there) = (free[0], free[1]);
    let _ = tmsg(&["workspace", &here.to_string()]);
    let (a, b) = (spawn_victim(0), spawn_victim(1));
    let tiles = |ws: usize| read_dump(&dump).ws_tiled.get(&ws).cloned().unwrap_or_default();
    t.check(poll(3000, || tiles(here).len() == 2), &format!("two tiles on the empty workspace {here}"));
    t.check(focus(b), "B has the focus");
    chord(&[LALT], 'g');
    t.check(settled(&|g| g.tabs == [b]), "Alt+G makes a group: a strip above B");
    if let (Some(s), Some(w)) = (group().strip, win::frame_rect(b)) {
        // `settled` lets the end of the move animation be 2 px off
        t.check(w.y >= s.bottom() && (w.x - s.x).abs() <= 2 && (w.w - s.w).abs() <= 2, "the strip is above the window and as wide");
    }
    let c = spawn_victim(2);
    t.check(poll(3000, || group().tabs == [b, c]), "a new window becomes a tab");
    t.check(focus(c) && settled(&|g| g.active == c), "and is shown when it has the focus; B is hidden");
    t.check(tiles(here).len() == 2, "still two tiles");
    shot(&mut t, "group.png", "A group of two");
    if one {
        return groups_finish(t, &mut child, &[a, b, c]);
    }

    // one key, no direction
    focus(a);
    chord(&[LALT, LSHIFT], 'g');
    t.check(settled(&|g| g.tabs == [b, c, a] && g.active == a), "Alt+Shift+G: A joins the group on its workspace");
    t.check(tiles(here) == [a], "one tile left on the workspace");
    shot(&mut t, "three.png", "Three tabs");

    chord(&[LALT], '`');
    t.check(settled(&|g| g.active == b), "Alt+` goes on to the first tab");
    chord(&[LALT, LSHIFT], '`');
    t.check(settled(&|g| g.active == a), "Alt+Shift+` goes back");
    t.check(poll(1000, || win::foreground() == a), "the shown tab has the focus");
    // quickly there and back: late focus events must not switch the tab again
    let mut bad = vec![];
    for round in 0..8 {
        focus(a);
        for _ in 0..5 {
            chord(&[LALT], '`');
        }
        std::thread::sleep(Duration::from_millis(500));
        if !(settled(&|g| g.active == c) && win::foreground() == c) {
            bad.push(format!("{round}: {}", state()));
        }
    }
    t.check(bad.is_empty(), &format!("five quick presses end on the right tab, 8 times over {}", bad.join("; ")));

    let at = |i: i32| group().strip.map(|s| (s.x + 40 + i * (s.w / 3).min(260 * 120 / 96), s.y + s.h / 2)).unwrap_or_default();
    let (x, y) = at(0);
    click(x, y);
    t.check(settled(&|g| g.active == b) && poll(1000, || win::foreground() == b), "a click shows the tab and gives it the focus");
    unsafe { mouse_event(MOUSEEVENTF_WHEEL, 0, 0, -120, 0) };
    t.check(settled(&|g| g.active == c), "the wheel goes to the next tab");
    win::focus(a);
    t.check(settled(&|g| g.active == a), "a tab activated by Windows (Alt+Tab) is shown");

    chord(&[LALT], 'f');
    let mon = t.mons.iter().find(|m| m.rect.contains(x, y)).map(|m| m.rect).unwrap_or_default();
    let covers = |h: isize| poll(2500, || win::frame_rect(h).is_some_and(|r| r.near(&mon, 2)) && win::cloaked(h) == 0);
    t.check(covers(a) && poll(1000, || find_visible("TesselTabs").is_none()), "fullscreen: no strip");
    chord(&[LALT], '`');
    t.check(covers(b) && win::cloaked(a) != 0, "the next tab is fullscreen too");
    chord(&[LALT], 'f');
    t.check(settled(&|g| g.active == b), "and back to the tile");

    let go = |mods: &[(u16, u16)], ws: usize| chord(mods, char::from_digit(ws as u32, 10).unwrap());
    go(&[LALT, LSHIFT], there);
    t.check(
        poll(2000, || group().ws == there && [a, b, c].iter().all(|h| win::cloaked(*h) != 0) && find_visible("TesselTabs").is_none()),
        "the whole group moves to another workspace",
    );
    go(&[LALT], there);
    t.check(settled(&|g| g.active == b && g.tabs == [b, c, a]), "only its visible tab is shown there");

    unsafe { let _ = ShowWindowAsync(win::hwnd(b), SW_MINIMIZE); }
    t.check(settled(&|g| g.tabs == [c, a] && g.active == c), "a minimized tab leaves the strip, its neighbour is shown");
    unsafe { let _ = ShowWindowAsync(win::hwnd(b), SW_RESTORE); }
    t.check(settled(&|g| g.tabs == [b, c, a]), "restored, it is back in its place");

    focus(c);
    chord(&[LALT, LSHIFT], 'g');
    t.check(settled(&|g| g.tabs == [b, a]) && poll(1000, || tiles(there).len() == 2) && t.visible(c), "Alt+Shift+G: C has its own tile");
    std::thread::sleep(Duration::from_millis(500));
    t.check(t.no_overlap(&[c, group().active]), "no overlap");
    // drop it on the strip by the title bar
    if let (Some(r), Some(s)) = (win::frame_rect(c), group().strip) {
        mouse_to(r.x + r.w / 2, r.y + 14);
        mouse(MOUSEEVENTF_LEFTDOWN);
        for i in 1..=10 {
            let k = |from: i32, to: i32| from + (to - from) * i / 10;
            mouse_to(k(r.x + r.w / 2, s.x + s.w / 2), k(r.y + 14, s.y + s.h / 2));
        }
        std::thread::sleep(Duration::from_millis(150));
        mouse(MOUSEEVENTF_LEFTUP);
    }
    t.check(settled(&|g| g.tabs.len() == 3 && g.active == c), "dropped on the strip, it is a tab again");

    let neighbour = { let g = group(); let i = g.tabs.iter().position(|h| *h == c).unwrap_or(0); *g.tabs.get(i + 1).unwrap_or(&g.tabs[i.saturating_sub(1)]) };
    chord(&[LALT], 'q');
    t.check(poll(2000, || !win::exists(c)) && settled(&|g| g.tabs.len() == 2 && g.active == neighbour), "closing the visible tab shows its neighbour");
    chord(&[LALT], 'g');
    t.check(poll(2000, || group_dump(&dump).is_none() && tiles(there) == [b, a]), "Alt+G: two tiles in the order of the tabs");
    std::thread::sleep(Duration::from_millis(500));
    t.check(t.visible(a) && t.visible(b) && t.no_overlap(&[a, b]) && find_visible("TesselTabs").is_none(), "both visible, no overlap, no strip");

    let banner = || find_visible("TesselNotify").is_some();
    focus(a);
    chord(&[LALT, LSHIFT], 'g');
    t.check(poll(1500, &banner) && group_dump(&dump).is_none(), "Alt+Shift+G without a group: nothing but a banner that says so");
    t.check(poll(4000, || !banner()), "the banner goes away");
    let mode = || msg_state().is_some_and(|s| s["submap"] == "group");
    chord(&[LALT, LSHIFT], 'o');
    t.check(poll(500, &mode) && poll(1000, &banner), "a mode shows a banner while it is on");
    if let Some(r) = find_visible("TesselNotify").and_then(win::window_rect) {
        std::thread::sleep(Duration::from_millis(100));
        t.shot_rect("mode.png", r, "The banner of a mode");
    }
    t.check(poll(2500, || !mode() && !banner()), "and is over by itself without a key (timeout = 1)");
    // the direction depends on the shape of the monitor
    let key = match win::frame_rect(a).zip(win::frame_rect(b)).map(|(x, y)| (x.center(), y.center())) {
        Some(((x, _), (gx, _))) if gx - x > 100 => 'l',
        Some(((x, _), (gx, _))) if x - gx > 100 => 'h',
        Some(((_, y), (_, gy))) if gy > y => 'j',
        _ => 'k',
    };
    chord(&[LALT, LSHIFT], 'o');
    std::thread::sleep(Duration::from_millis(150));
    tap_key(key);
    t.check(settled(&|g| g.tabs == [b, a] && g.active == a), &format!("the mode, {key}: A and its neighbour are a group"));
    t.check(!mode() && poll(1000, || !banner()), "the mode is over after one key");
    chord(&[LALT, LSHIFT], 'g');
    t.check(poll(2000, || group_dump(&dump).is_none() && tiles(there).len() == 2), "Alt+Shift+G in a group of two: two tiles");
    chord(&[LALT, LSHIFT], 'g');
    t.check(settled(&|g| g.tabs == [b, a] && g.active == a) && tiles(there) == [a], "the same key again: together again");
    chord(&[LALT, LSHIFT], 'g');
    poll(2000, || group_dump(&dump).is_none());
    focus(b);
    chord(&[LALT, LSHIFT], 'g');
    t.check(settled(&|g| g.tabs == [a, b] && g.active == b), "and from the window that had stayed");
    chord(&[LALT, LSHIFT], 'g');
    t.check(poll(2000, || group_dump(&dump).is_none() && tiles(there).len() == 2), "two tiles again");
    chord(&[LALT], 'g');
    let d = spawn_victim(3);
    t.check(poll(3000, || group().tabs.len() == 2 && group().tabs.contains(&d)), "a group again, D joins it");
    focus(d);
    settled(&|g| g.active == d);
    let i = group().tabs.iter().position(|h| *h == d).unwrap_or(0) as i32;
    let s = group().strip.unwrap_or_default();
    win::set_cursor(s.x + 40 + i * (s.w / 2).min(260 * 120 / 96), s.y + s.h / 2);
    std::thread::sleep(Duration::from_millis(150));
    mouse(MOUSEEVENTF_MIDDLEDOWN);
    mouse(MOUSEEVENTF_MIDDLEUP);
    t.check(poll(2500, || !win::exists(d) && group_dump(&dump).is_none()), "a middle click closes the tab; a single window is no group");
    let _ = (focus(b), chord(&[LALT], 'g'));
    let e = spawn_victim(2);
    poll(3000, || group().tabs.contains(&e));
    groups_finish(t, &mut child, &[a, b, e]);
}

fn groups_finish(mut t: T, child: &mut std::process::Child, left: &[isize]) {
    release_all();
    let _ = tmsg(&["quit"]);
    let gone = poll(8000, || matches!(child.try_wait(), Ok(Some(_))));
    t.check(gone, "tessel exited after quit");
    if !gone {
        let _ = child.kill();
    }
    let _ = child.wait();
    t.check(left.iter().all(|h| t.visible(*h)), "every tab is visible after Tessel has quit");
    std::fs::write(t.out.join("report.md"), &t.report).unwrap();
    println!("Done: {} failed. Report: {}", t.fails, t.out.join("report.md").display());
}

/// Close the launcher if it was left open (so Ctrl+Space opens it instead of hiding it).
fn launcher_closed() {
    if launcher_window().is_some() {
        tap_vk(0x1B);
        std::thread::sleep(Duration::from_millis(400));
    }
}

fn release_all() {
    for m in [LALT, LSHIFT, LCTRL] {
        send(key_input(m.0, m.1, true));
    }
}

// ---------- screenshot ----------

fn screenshot(path: &Path, scale: i32) {
    unsafe {
        let x = GetSystemMetrics(SM_XVIRTUALSCREEN);
        let y = GetSystemMetrics(SM_YVIRTUALSCREEN);
        let w = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        let h = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        screenshot_region(path, x, y, w, h, scale);
    }
}

fn screenshot_region(path: &Path, x: i32, y: i32, w: i32, h: i32, scale: i32) {
    unsafe {
        let (ow, oh) = (w / scale, h / scale);
        let screen = GetDC(None);
        let mem = CreateCompatibleDC(Some(screen));
        let bmp = CreateCompatibleBitmap(screen, ow, oh);
        let old = SelectObject(mem, bmp.into());
        SetStretchBltMode(mem, HALFTONE);
        if scale == 1 {
            let _ = BitBlt(mem, 0, 0, w, h, Some(screen), x, y, SRCCOPY | CAPTUREBLT);
        } else {
            let _ = StretchBlt(mem, 0, 0, ow, oh, Some(screen), x, y, w, h, SRCCOPY | CAPTUREBLT);
        }
        let mut bi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: ow,
                biHeight: -oh,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut buf = vec![0u8; (ow * oh * 4) as usize];
        GetDIBits(mem, bmp, 0, oh as u32, Some(buf.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
        SelectObject(mem, old);
        let _ = DeleteObject(bmp.into());
        let _ = DeleteDC(mem);
        ReleaseDC(None, screen);
        let mut rgb = Vec::with_capacity((ow * oh * 3) as usize);
        for px in buf.chunks(4) {
            rgb.extend_from_slice(&[px[2], px[1], px[0]]);
        }
        let file = std::fs::File::create(path).expect("png");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), ow as u32, oh as u32);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut wr = enc.write_header().unwrap();
        wr.write_image_data(&rgb).unwrap();
    }
}

// ---------- state ----------

#[derive(Default)]
struct Dump {
    focused_mon: usize,
    mon_ws: Vec<usize>,
    ws_tiled: HashMap<usize, Vec<isize>>,
    ws_floating: HashMap<usize, Vec<isize>>,
}

fn read_dump(path: &Path) -> Dump {
    let Ok(text) = std::fs::read_to_string(path) else { return Dump::default() };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&text) else { return Dump::default() };
    let mut d = Dump { focused_mon: v["focused_mon"].as_u64().unwrap_or(1) as usize, ..Default::default() };
    for m in v["mons"].as_array().into_iter().flatten() {
        d.mon_ws.push(m["ws"].as_u64().unwrap_or(0) as usize);
    }
    for w in v["ws"].as_array().into_iter().flatten() {
        let n = w["n"].as_u64().unwrap_or(0) as usize;
        let list =
            |k: &str| w[k].as_array().into_iter().flatten().filter_map(|x| x.as_i64()).map(|x| x as isize).collect();
        d.ws_tiled.insert(n, list("tiled"));
        d.ws_floating.insert(n, list("floating"));
    }
    d
}

struct T {
    out: PathBuf,
    dump: PathBuf,
    report: String,
    step: usize,
    fails: usize,
    mons: Vec<MonitorInfo>,
    names: HashMap<isize, char>,
}

/// A suite that stops halfway still leaves its report, with the reason.
impl Drop for T {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let _ = writeln!(self.report, "- ❌ the test stopped here: it did not finish");
            let _ = std::fs::write(self.out.join("report.md"), &self.report);
        }
    }
}

impl T {
    fn wait(&self) {
        std::thread::sleep(Duration::from_millis(900));
    }

    fn name(&self, h: isize) -> String {
        self.names.get(&h).map(|c| c.to_string()).unwrap_or_else(|| {
            let t = win::title(h);
            if t.is_empty() { format!("{h:#x}") } else { t.chars().take(30).collect() }
        })
    }

    fn mon_of(&self, r: &Rect) -> usize {
        let (cx, cy) = r.center();
        self.mons.iter().position(|m| m.rect.contains(cx, cy)).map(|i| i + 1).unwrap_or(0)
    }

    fn snap(&mut self, title: &str) -> Dump {
        self.wait();
        self.step += 1;
        let png = format!("step_{:02}.png", self.step);
        screenshot(&self.out.join(&png), 3);
        let d = read_dump(&self.dump);
        let _ = writeln!(self.report, "\n## {:02}. {title}\n", self.step);
        let _ = writeln!(self.report, "![]({png})\n");
        let mons: Vec<String> =
            d.mon_ws.iter().enumerate().map(|(i, w)| format!("monitor {} → ws {w}", i + 1)).collect();
        let fg = win::foreground();
        let _ = writeln!(
            self.report,
            "- state: {}; active monitor {}; foreground: \"{}\"",
            mons.join(", "),
            d.focused_mon,
            self.name(fg)
        );
        let mut vs: Vec<(char, isize)> = self.names.iter().map(|(h, c)| (*c, *h)).collect();
        vs.sort();
        for (c, h) in vs {
            if !win::exists(h) {
                let _ = writeln!(self.report, "- {c}: closed");
                continue;
            }
            let r = win::frame_rect(h).unwrap_or_default();
            let ws = d.ws_tiled.iter().chain(d.ws_floating.iter()).find(|(_, l)| l.contains(&h)).map(|(n, _)| *n);
            let _ = writeln!(
                self.report,
                "- {c}: ws {}, {}, monitor {}, {:?}",
                ws.map(|n| n.to_string()).unwrap_or("-".into()),
                if win::cloaked(h) != 0 { "HIDDEN" } else { "visible" },
                self.mon_of(&r),
                r
            );
        }
        d
    }

    fn check(&mut self, ok: bool, what: &str) {
        let _ = writeln!(self.report, "- {} {what}", if ok { "✅" } else { "❌" });
        if !ok {
            self.fails += 1;
        }
        println!("  {} {what}", if ok { "OK  " } else { "FAIL" });
    }

    fn visible(&self, h: isize) -> bool {
        win::exists(h) && win::cloaked(h) == 0
    }

    fn on_monitor(&self, h: isize, mon: usize) -> bool {
        win::frame_rect(h).map(|r| self.mon_of(&r) == mon).unwrap_or(false)
    }

    fn no_overlap(&self, hs: &[isize]) -> bool {
        let rs: Vec<Rect> = hs.iter().filter_map(|h| win::frame_rect(*h)).collect();
        for i in 0..rs.len() {
            for j in i + 1..rs.len() {
                // allow 2 px (shadows/rounding)
                let a = rs[i].shrink(2, 2, 2, 2);
                if a.area_overlap(&rs[j]) > 0 {
                    return false;
                }
            }
        }
        true
    }
}

fn find_tessel_events() -> Option<HWND> {
    unsafe { FindWindowW(w!("TesselEvents"), PCWSTR::null()).ok().filter(|h| !h.is_invalid()) }
}

fn main() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let root =
        std::env::current_exe().unwrap().ancestors().find(|a| a.join("Cargo.toml").exists()).unwrap().to_path_buf();
    // every mode clears only its own folder: running the suites one after another keeps all reports
    let out = root.join("out").join("e2e");
    let dump = out.join("state.json");
    let exe = root.join("target").join("release").join("tessel.exe");

    if std::env::args().any(|a| a == "--files") {
        files_test(&root, &root.join("target").join("release").join("tessel-files.exe"));
        return;
    }
    if find_tessel_events().is_some() {
        println!("Tessel is already running — stop it (Alt+Ctrl+Backspace) and run the test again.");
        return;
    }
    if std::env::args().any(|a| a == "--shell") {
        shell_test(&root, &exe);
        return;
    }
    if std::env::args().any(|a| a == "--custom") {
        custom_test(&root, &exe);
        return;
    }
    if let Some(i) = std::env::args().position(|a| a == "--showcase") {
        let mut themes: Vec<String> = std::env::args().skip(i + 1).filter(|a| !a.starts_with('-')).collect();
        if themes.is_empty() {
            themes.push("nocturne".into());
        }
        showcase(&root, &exe, &themes);
        return;
    }
    if std::env::args().any(|a| a == "--groups") {
        groups_test(&root, &exe, std::env::args().any(|a| a == "--one"));
        return;
    }
    if std::env::args().any(|a| a == "--clipboard") {
        clipboard_test(&root, &exe);
        return;
    }
    if let Some(i) = std::env::args().position(|a| a == "--look") {
        let theme = std::env::args().nth(i + 1).unwrap_or_else(|| "neon".into());
        look_test(&root, &exe, &theme);
        return;
    }
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    println!("Tessel e2e test: ~1.5 min. DO NOT touch the keyboard or mouse.");
    std::thread::sleep(Duration::from_secs(3));

    let mut t = T {
        out: out.clone(),
        dump: dump.clone(),
        report: String::from("# Tessel e2e test\n"),
        step: 0,
        fails: 0,
        mons: monitors::enumerate(),
        names: HashMap::new(),
    };
    for (i, m) in t.mons.iter().enumerate() {
        let _ = writeln!(t.report, "- monitor {}: {} {:?} dpi {}", i + 1, m.device, m.rect, m.dpi);
    }

    let mut child = std::process::Command::new(&exe)
        .arg("--no-elevate")
        .env("TESSEL_CONFIG", root.join("config").join("default.toml"))
        .env("TESSEL_STATE_DUMP", &dump)
        .spawn()
        .expect("tessel.exe");
    std::thread::sleep(Duration::from_millis(2500));
    let d0 = t.snap("Tessel started");
    t.check(find_tessel_events().is_some(), "tessel is running");
    t.check(d0.mon_ws.len() == t.mons.len(), "every monitor has a workspace");

    // 1. three windows
    let mut v = vec![];
    for i in 0..3 {
        let h = spawn_victim(i);
        t.names.insert(h, (b'A' + i as u8) as char);
        v.push(h);
        std::thread::sleep(Duration::from_millis(700));
    }
    let (a, b, c) = (v[0], v[1], v[2]);
    let d = t.snap("Opened A, B, C");
    let ws_w = d.ws_tiled.iter().find(|(_, l)| l.contains(&a)).map(|(n, _)| *n).unwrap_or(0);
    let mon_m = d.mon_ws.iter().position(|w| *w == ws_w).map(|i| i + 1).unwrap_or(0);
    let mon_o = if mon_m == 1 { 2 } else { 1 };
    let ws_o = d.mon_ws.get(mon_o - 1).copied().unwrap_or(0);
    let ws_h = (1..=9).find(|n| !d.mon_ws.contains(n)).unwrap();
    t.check(
        ws_w != 0 && [b, c].iter().all(|h| d.ws_tiled[&ws_w].contains(h)),
        &format!("A, B, C on the same workspace ({ws_w})"),
    );
    t.check(
        [a, b, c].iter().all(|h| t.visible(*h) && t.on_monitor(*h, mon_m)),
        &format!("A, B, C visible on monitor {mon_m}"),
    );
    t.check(t.no_overlap(&[a, b, c]), "A, B, C do not overlap");

    // 2. empty workspace
    chord(&[LALT], char::from_digit(ws_h as u32, 10).unwrap());
    std::thread::sleep(Duration::from_millis(200));
    screenshot(&out.join("osd.png"), 2);
    let _ = writeln!(t.report, "\nWorkspace number OSD (0.2 s after Alt+{ws_h}):\n\n![](osd.png)");
    let d = t.snap(&format!("Alt+{ws_h}: empty workspace"));
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_h), &format!("monitor {mon_m} shows ws {ws_h}"));
    t.check([a, b, c].iter().all(|h| !t.visible(*h)), "A, B, C hidden");
    t.check(d.mon_ws.get(mon_o - 1) == Some(&ws_o), "the other monitor did not change");

    // 3. new window on an empty workspace
    let dd = spawn_victim(3);
    t.names.insert(dd, 'D');
    let d = t.snap("Opened D on the empty workspace");
    t.check(d.ws_tiled.get(&ws_h).map(|l| l.contains(&dd)).unwrap_or(false), &format!("D on ws {ws_h}"));
    t.check(t.visible(dd) && t.on_monitor(dd, mon_m), "D visible on the same monitor");

    // 4. back
    chord(&[LALT], char::from_digit(ws_w as u32, 10).unwrap());
    let d = t.snap(&format!("Alt+{ws_w}: back"));
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_w), &format!("monitor {mon_m} shows ws {ws_w} again"));
    t.check([a, b, c].iter().all(|h| t.visible(*h)) && !t.visible(dd), "A, B, C visible, D hidden");

    let cursor_mon = |t: &T| {
        let (x, y) = win::cursor_pos();
        t.mons.iter().position(|m| m.rect.contains(x, y)).map(|i| i + 1).unwrap_or(0)
    };
    let digit = |n: usize| char::from_digit(n as u32, 10).unwrap();

    // 5. workspace visible on another monitor → only move focus there (i3/Hyprland)
    chord(&[LALT], digit(ws_o));
    let d = t.snap(&format!("Alt+{ws_o}: workspace is visible on another monitor — focus moves there"));
    t.check(
        d.mon_ws.get(mon_m - 1) == Some(&ws_w) && d.mon_ws.get(mon_o - 1) == Some(&ws_o),
        "monitors did not swap workspaces",
    );
    t.check(d.focused_mon == mon_o, &format!("active monitor is {mon_o}"));
    t.check(cursor_mon(&t) == mon_o, &format!("cursor moved to monitor {mon_o}"));
    t.check([a, b, c].iter().all(|h| t.visible(*h) && t.on_monitor(*h, mon_m)), &format!("A, B, C stayed on monitor {mon_m}"));

    // 6. from the other monitor, open a hidden non-empty workspace — it appears on its own monitor
    chord(&[LALT], digit(ws_h));
    let d = t.snap(&format!("Alt+{ws_h} from monitor {mon_o}: ws {ws_h} lives on monitor {mon_m}"));
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_h), &format!("ws {ws_h} shown on monitor {mon_m}, not {mon_o}"));
    t.check(d.mon_ws.get(mon_o - 1) == Some(&ws_o), &format!("monitor {mon_o} still shows ws {ws_o}"));
    t.check(t.visible(dd) && t.on_monitor(dd, mon_m), &format!("D visible on monitor {mon_m}"));
    t.check(d.focused_mon == mon_m, &format!("focus returned to monitor {mon_m}"));
    chord(&[LALT], digit(ws_w));
    let d = t.snap(&format!("Alt+{ws_w}: back"));
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_w) && [a, b, c].iter().all(|h| t.visible(*h)), "A, B, C visible again");

    // 7. an empty workspace opens on the monitor you are on
    let ws_e = (1..=9).find(|n| *n != ws_w && *n != ws_o && *n != ws_h).unwrap();
    chord(&[LALT], digit(ws_o));
    std::thread::sleep(Duration::from_millis(400));
    chord(&[LALT], digit(ws_e));
    let d = t.snap(&format!("Alt+{ws_o}, then Alt+{ws_e}: empty workspace on monitor {mon_o}"));
    t.check(d.mon_ws.get(mon_o - 1) == Some(&ws_e), &format!("ws {ws_e} opened on monitor {mon_o}"));
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_w) && t.no_overlap(&[a, b, c]), &format!("monitor {mon_m} did not change"));
    chord(&[LALT], digit(ws_o));
    let d = t.snap(&format!("Alt+{ws_o}: monitor {mon_o} shows its own workspace again"));
    t.check(d.mon_ws.get(mon_o - 1) == Some(&ws_o), &format!("monitor {mon_o} → ws {ws_o}"));

    // 8. Alt+Ctrl+Shift+direction — move the workspace to the neighbouring monitor
    let (cm, co) = (t.mons[mon_m - 1].rect.center(), t.mons[mon_o - 1].rect.center());
    let (to_o, to_m) = if co.0 < cm.0 { ('h', 'l') } else { ('l', 'h') };
    chord(&[LALT], digit(ws_w));
    std::thread::sleep(Duration::from_millis(400));
    chord(&[LALT, LCTRL, LSHIFT], to_o);
    let d = t.snap(&format!("Alt+Ctrl+Shift+{}: ws {ws_w} → monitor {mon_o}", to_o.to_ascii_uppercase()));
    t.check(
        d.mon_ws.get(mon_o - 1) == Some(&ws_w) && d.mon_ws.get(mon_m - 1) == Some(&ws_o),
        &format!("ws {ws_w} on monitor {mon_o}, ws {ws_o} on monitor {mon_m}"),
    );
    t.check([a, b, c].iter().all(|h| t.visible(*h) && t.on_monitor(*h, mon_o)) && t.no_overlap(&[a, b, c]), &format!("A, B, C moved to monitor {mon_o} and do not overlap"));
    chord(&[LALT, LCTRL, LSHIFT], to_m);
    let d = t.snap(&format!("Alt+Ctrl+Shift+{}: back", to_m.to_ascii_uppercase()));
    t.check(
        d.mon_ws.get(mon_m - 1) == Some(&ws_w) && d.mon_ws.get(mon_o - 1) == Some(&ws_o),
        "monitors are back",
    );
    t.check([a, b, c].iter().all(|h| t.on_monitor(*h, mon_m)) && t.no_overlap(&[a, b, c]), "A, B, C in place and do not overlap");

    // 7. focus
    win::focus(a);
    std::thread::sleep(Duration::from_millis(300));
    // direction — towards where B or C actually is relative to A (the layout also depends on the user's windows)
    let ra = win::frame_rect(a).unwrap_or_default();
    let centers: Vec<(i32, i32)> = [b, c].iter().filter_map(|h| win::frame_rect(*h)).map(|r| r.center()).collect();
    let (go, back) = if centers.iter().any(|p| p.0 >= ra.right()) {
        ('l', 'h')
    } else if centers.iter().any(|p| p.1 >= ra.bottom()) {
        ('j', 'k')
    } else if centers.iter().any(|p| p.0 <= ra.x) {
        ('h', 'l')
    } else {
        ('k', 'j')
    };
    let before = win::foreground();
    chord(&[LALT], go);
    t.snap(&format!("Focus on A, then Alt+{}", go.to_ascii_uppercase()));
    let after = win::foreground();
    t.check(before == a && after != a, &format!("focus moved from A to \"{}\"", t.name(after)));
    chord(&[LALT], back);
    t.snap(&format!("Alt+{}", back.to_ascii_uppercase()));
    t.check(win::foreground() == a, &format!("Alt+{} returned focus to A", back.to_ascii_uppercase()));
    // opacity of unfocused windows ([effects] inactive_opacity = 0.9 → alpha 230)
    let (la, lb, lc) = (win::layered_alpha(a), win::layered_alpha(b), win::layered_alpha(c));
    println!("  ..   opacity: A {la:?}, B {lb:?}, C {lc:?}");
    t.check(la.is_none(), "focused window (A) is opaque");
    t.check(lb == Some(230) && lc == Some(230), "unfocused windows (B, C) are translucent");
    chord(&[LALT], go);
    std::thread::sleep(Duration::from_millis(400));
    let now = win::foreground();
    t.check(
        win::layered_alpha(now).is_none() && win::layered_alpha(a) == Some(230),
        &format!("focus on \"{}\": it is opaque, A became translucent", t.name(now)),
    );
    chord(&[LALT], back);
    std::thread::sleep(Duration::from_millis(400));

    // 8. move C to another workspace
    win::focus(c);
    std::thread::sleep(Duration::from_millis(300));
    chord(&[LALT, LSHIFT], char::from_digit(ws_h as u32, 10).unwrap());
    let d = t.snap(&format!("Alt+Shift+{ws_h} on C"));
    t.check(
        !t.visible(c) && d.ws_tiled.get(&ws_h).map(|l| l.contains(&c)).unwrap_or(false),
        &format!("C hidden and on ws {ws_h}"),
    );
    t.check(t.visible(a) && t.visible(b) && t.no_overlap(&[a, b]), "A and B stayed and do not overlap");
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_w), "workspace did not switch");

    // 9. follow it
    chord(&[LALT], char::from_digit(ws_h as u32, 10).unwrap());
    t.snap(&format!("Alt+{ws_h}"));
    t.check(t.visible(c) && t.visible(dd) && t.no_overlap(&[c, dd]), "C and D visible and do not overlap");

    // 10. Alt+V
    win::focus(dd);
    std::thread::sleep(Duration::from_millis(300));
    let r0 = (win::frame_rect(c), win::frame_rect(dd));
    chord(&[LALT], 'v');
    t.snap("Alt+V: change split direction");
    let r1 = (win::frame_rect(c), win::frame_rect(dd));
    t.check(r0 != r1 && t.no_overlap(&[c, dd]), "layout changed and windows do not overlap");

    // 10b. animation: Alt+V once more, sample D every few milliseconds
    let start_r = win::frame_rect(dd).unwrap_or_default();
    chord(&[LALT], 'v');
    let t0 = Instant::now();
    let mut seen = vec![start_r];
    while t0.elapsed() < Duration::from_millis(700) {
        if let Some(r) = win::frame_rect(dd)
            && seen.last() != Some(&r)
        {
            seen.push(r);
        }
        std::thread::sleep(Duration::from_millis(3));
    }
    let end_r = *seen.last().unwrap();
    let mid = seen.iter().filter(|r| **r != start_r && **r != end_r).count();
    println!("  ..   D animation: {} intermediate frames, {:?} → {:?}", mid, start_r, end_r);
    t.check(mid >= 3, &format!("Alt+V: D glides through intermediate positions ({mid} frames)"));
    t.snap("Alt+V again (animated)");
    t.check(
        win::frame_rect(dd).map(|r| r.near(&end_r, 2)).unwrap_or(false) && t.no_overlap(&[c, dd]),
        "after the animation D settles in place and does not overlap C",
    );

    // 11. Alt+F
    chord(&[LALT], 'f');
    t.snap("Alt+F: fullscreen on the monitor");
    let m = t.mons[mon_m - 1].rect;
    t.check(win::frame_rect(dd).map(|r| r.near(&m, 2)).unwrap_or(false), "D fills the whole monitor");
    chord(&[LALT], 'f');
    t.snap("Alt+F again");
    t.check(
        t.no_overlap(&[c, dd]) && win::frame_rect(dd).map(|r| !r.near(&m, 2)).unwrap_or(false),
        "D is tiled again",
    );

    // 12. floating
    chord(&[LALT, LSHIFT], ' ');
    let d = t.snap("Alt+Shift+Space: floating");
    t.check(d.ws_floating.get(&ws_h).map(|l| l.contains(&dd)).unwrap_or(false), "D floating");
    chord(&[LALT, LSHIFT], ' ');
    let d = t.snap("Alt+Shift+Space: tiled again");
    t.check(
        d.ws_tiled.get(&ws_h).map(|l| l.contains(&dd)).unwrap_or(false) && t.no_overlap(&[c, dd]),
        "D tiled again",
    );

    // 13. held Alt+W (auto-repeat) — a single switch
    send(key_input(LALT.0, LALT.1, false));
    let (vk, sc) = k(char::from_digit(ws_w as u32, 10).unwrap());
    for _ in 0..6 {
        send(key_input(vk, sc, false));
        std::thread::sleep(Duration::from_millis(40));
    }
    send(key_input(vk, sc, true));
    send(key_input(LALT.0, LALT.1, true));
    let d = t.snap(&format!("Held Alt+{ws_w} (auto-repeat)"));
    t.check(d.mon_ws.get(mon_m - 1) == Some(&ws_w), &format!("a single switch to ws {ws_w}"));

    // 13b. minimum sizes: a window that only resizes late must not be taken for one that
    // cannot shrink (that squeezed its neighbours to a line), a real minimum is honoured
    let ws_n = (1..=9).find(|n| ![ws_w, ws_o, ws_h, ws_e].contains(n)).unwrap();
    chord(&[LALT], digit(ws_n));
    std::thread::sleep(Duration::from_millis(600));
    let area = work_area(&t.mons[mon_m - 1]);
    let mins_logged = || {
        let b = std::fs::read(tessel::log::data_dir().join("tessel.log")).unwrap_or_default();
        String::from_utf8_lossy(&b).matches("has a minimum size").count()
    };
    let thin = |h: isize| win::frame_rect(h).is_none_or(|r| r.w < area.w / 10 || r.h < area.h / 10);
    let close_all = |hs: &[isize]| {
        for h in hs {
            unsafe {
                let _ = PostMessageW(Some(HWND(*h as _)), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        }
        std::thread::sleep(Duration::from_millis(800));
    };
    let before = mins_logged();
    let late = spawn_victim_with(8, "TESSEL-E2E I", Manner { lazy_ms: 300, ..Default::default() });
    t.names.insert(late, 'I');
    std::thread::sleep(Duration::from_millis(700));
    let e = spawn_victim(4);
    t.names.insert(e, 'E');
    std::thread::sleep(Duration::from_millis(700));
    let f = spawn_victim(5);
    t.names.insert(f, 'F');
    std::thread::sleep(Duration::from_millis(3000));
    t.snap(&format!("ws {ws_n}: I resizes 0.3 s after it is told, then E and F open"));
    t.check([late, e, f].iter().all(|h| !thin(*h)), "no window is squeezed to a line (each ≥ 10% of the screen)");
    t.check(t.no_overlap(&[late, e, f]), "I, E and F do not overlap");
    t.check(mins_logged() == before, "a window that resizes late is not taken for one with a minimum size");
    close_all(&[late, e, f]);

    // the frame is the window minus its invisible borders: ask for a little more
    let need = area.w * 65 / 100;
    let mm = spawn_victim_with(6, "TESSEL-E2E G", Manner { min: (need + 20, 200), ..Default::default() });
    t.names.insert(mm, 'G');
    std::thread::sleep(Duration::from_millis(700));
    let g = spawn_victim(7);
    t.names.insert(g, 'H');
    std::thread::sleep(Duration::from_millis(3000));
    t.snap(&format!("G is at least {need} px wide, H opens next to it"));
    let (rm, rg) = (win::frame_rect(mm).unwrap_or_default(), win::frame_rect(g).unwrap_or_default());
    t.check(rm.w >= need - 4, &format!("G gets the width it needs ({} of {need} px)", rm.w));
    t.check(!thin(g), &format!("H next to it is not squeezed ({}x{})", rg.w, rg.h));
    t.check(t.no_overlap(&[mm, g]), "G and H do not overlap");
    t.check(mins_logged() > before, "the minimum of G is noticed (tessel.log)");
    close_all(&[mm, g]);
    chord(&[LALT], digit(ws_w));
    std::thread::sleep(Duration::from_millis(500));

    // 14. Alt+Q
    win::focus(b);
    std::thread::sleep(Duration::from_millis(300));
    chord(&[LALT], 'q');
    std::thread::sleep(Duration::from_millis(500));
    t.snap("Alt+Q on B");
    t.check(!win::exists(b), "B closed");
    t.check(t.visible(a), "A stayed visible (focus did not jump to another workspace)");

    // 15. exit
    chord_key(&[LALT, LCTRL], BACKSPACE);
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && child.try_wait().ok().flatten().is_none() {
        std::thread::sleep(Duration::from_millis(100));
    }
    t.snap("Alt+Ctrl+Backspace: exit");
    t.check(child.try_wait().ok().flatten().is_some(), "tessel exited");
    let alive: Vec<isize> = t.names.keys().copied().filter(|h| win::exists(*h)).collect();
    t.check(alive.iter().all(|h| win::cloaked(*h) == 0), "all test windows visible after exit");
    t.check(alive.iter().all(|h| win::layered_alpha(*h).is_none()), "after exit, transparency removed from all windows");
    let tray = tessel::taskbar::taskbar_windows();
    t.check(!tray.is_empty() && tray.iter().all(|h| unsafe { IsWindowVisible(*h).as_bool() }), "taskbar is back");

    release_all();
    for h in alive {
        win::close(h);
    }
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }
    let _ = writeln!(t.report, "\n**Summary: {} failures**", t.fails);
    std::fs::write(out.join("report.md"), &t.report).unwrap();
    println!("\nDone: {} failures. Report: {}", t.fails, out.join("report.md").display());
}

// ---------- shell: bar, IPC ----------

fn work_area(m: &MonitorInfo) -> Rect {
    monitors::enumerate().into_iter().find(|x| x.device == m.device).map(|x| x.work).unwrap_or_default()
}

fn bar_windows() -> Vec<isize> {
    win::top_level_windows().into_iter().filter(|h| win::class(*h) == "TesselBar" && win::visible(*h)).collect()
}

fn tray_owner_is_explorer() -> Option<bool> {
    unsafe {
        let h = FindWindowW(w!("Shell_TrayWnd"), PCWSTR::null()).ok()?;
        let mut pid = 0;
        windows::Win32::UI::WindowsAndMessaging::GetWindowThreadProcessId(h, Some(&mut pid));
        let p = windows::Win32::System::Threading::OpenProcess(windows::Win32::System::Threading::PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 512];
        let mut n = buf.len() as u32;
        let r = windows::Win32::System::Threading::QueryFullProcessImageNameW(p, windows::Win32::System::Threading::PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..n as usize]).to_lowercase().ends_with("explorer.exe"))
    }
}

fn shell_test(root: &Path, exe: &Path) {
    let out = root.join("out").join("shell");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let _ = MSG_EXE.set(exe.parent().unwrap().join("tessel-msg.exe"));
    println!("Shell test: ~1 min. DO NOT touch the keyboard or mouse.");
    std::thread::sleep(Duration::from_secs(2));
    let mut t = T {
        out: out.clone(),
        dump: out.join("state.json"),
        report: String::from("# Tessel shell test\n"),
        step: 0,
        fails: 0,
        mons: monitors::enumerate(),
        names: HashMap::new(),
    };
    let before: Vec<Rect> = t.mons.iter().map(|m| m.work).collect();
    let mut child = std::process::Command::new(exe)
        .arg("--no-elevate")
        .env("TESSEL_CONFIG", root.join("config").join("default.toml"))
        .env("TESSEL_STATE_DUMP", out.join("state.json"))
        .spawn()
        .expect("tessel.exe");
    std::thread::sleep(Duration::from_millis(4500));
    let bars = bar_windows();
    t.check(bars.len() == t.mons.len(), &format!("bar on every monitor ({} of {})", bars.len(), t.mons.len()));
    let dock_on = std::fs::read_to_string(root.join("config").join("default.toml"))
        .ok()
        .and_then(|s| tessel::config::Config::parse(&s).ok())
        .map(|(c, _)| c.dock.enabled)
        .unwrap_or(false);
    let docks: Vec<isize> =
        win::top_level_windows().into_iter().filter(|h| win::class(*h) == "TesselDock" && win::visible(*h)).collect();
    if dock_on {
        t.check(docks.len() == t.mons.len(), &format!("dock on every monitor ({} of {})", docks.len(), t.mons.len()));
    } else {
        t.check(docks.is_empty(), "dock disabled in the config — not present");
    }
    let deadline = Instant::now() + Duration::from_secs(3);
    while tray_owner_is_explorer() != Some(false) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
    }
    t.check(tray_owner_is_explorer() == Some(false), "tray: our Shell_TrayWnd comes first in FindWindow");
    let mons = t.mons.clone();
    for (i, m) in mons.iter().enumerate() {
        let s = m.dpi as f32 / 96.0;
        let bar_h = (40.0 * s).round() as i32;
        let wa = work_area(m);
        t.check(
            wa.y >= m.rect.y + bar_h - 1,
            &format!("monitor {}: work area starts below the bar (y {} ≥ {})", i + 1, wa.y, m.rect.y + bar_h),
        );
        let dock_res = ((40.0 + 22.0 + 8.0) * s).round() as i32;
        let dock_res = if dock_on { dock_res } else { 0 };
        t.check(
            wa.bottom() <= m.rect.bottom() - dock_res + 1,
            &format!("monitor {}: work area ends above the dock ({} ≤ {})", i + 1, wa.bottom(), m.rect.bottom() - dock_res),
        );
        let png = format!("bar_m{}.png", i + 1);
        screenshot_region(&out.join(&png), m.rect.x, m.rect.y, m.rect.w, bar_h + 8, 1);
        let _ = writeln!(t.report, "\nMonitor {} (bar close-up):\n\n![]({png})", i + 1);
    }
    let a = spawn_victim(0);
    t.names.insert(a, 'A');
    std::thread::sleep(Duration::from_millis(1200));
    t.snap("Opened A");
    let r = win::frame_rect(a).unwrap_or_default();
    let mi = t.mon_of(&r).max(1) - 1;
    let bar_bottom = t.mons[mi].rect.y + (40.0 * t.mons[mi].dpi as f32 / 96.0).round() as i32;
    t.check(r.y >= bar_bottom, &format!("A does not go under the bar (top {} ≥ {})", r.y, bar_bottom));
    std::thread::sleep(Duration::from_millis(1500)); // app catalog for the pinned icons
    for (i, m) in t.mons.clone().iter().enumerate().filter(|_| dock_on) {
        let s = m.dpi as f32 / 96.0;
        let dh = ((40.0 + 22.0 + 8.0 + 14.0 + 34.0) * s).round() as i32;
        let png = format!("dock_m{}.png", i + 1);
        screenshot_region(&out.join(&png), m.rect.x, m.rect.bottom() - dh, m.rect.w, dh, 1);
        let _ = writeln!(t.report, "\nDock, monitor {}:\n\n![]({png})", i + 1);
    }

    // IPC: connect as a client, receive the state and send a command
    let conn = tessel::ipc::Conn::connect();
    t.check(conn.is_some(), "IPC: the core's pipe opens");
    if let Some(c) = conn {
        let c = std::sync::Arc::new(c);
        let (tx, rx) = std::sync::mpsc::channel::<String>();
        let rc = c.clone();
        std::thread::spawn(move || rc.read_lines(|l| {
            let _ = tx.send(l.to_string());
        }));
        let first = rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default();
        t.check(first.starts_with(r#"{"t":"state""#), "IPC: state arrives immediately");
        c.write_line(r#"{"t":"command","cmd":"workspace 5","monitor":1}"#);
        std::thread::sleep(Duration::from_millis(900));
        let d = read_dump(&out.join("state.json"));
        t.check(d.mon_ws.first() == Some(&5), "IPC: command `workspace 5` on monitor 1 succeeded");
        let m0 = t.mons[0].clone();
        screenshot_region(&out.join("bar_ws5.png"), m0.rect.x, m0.rect.y, m0.rect.w, (48.0 * m0.dpi as f32 / 96.0) as i32, 1);
        let _ = writeln!(t.report, "\nAfter `workspace 5`:\n\n![](bar_ws5.png)");
        c.write_line(r#"{"t":"command","cmd":"workspace 1","monitor":1}"#);
        std::thread::sleep(Duration::from_millis(700));
    }
    // ---- launcher ----
    win::focus(a);
    std::thread::sleep(Duration::from_millis(400));
    chord(&[LCTRL], ' ');
    std::thread::sleep(Duration::from_millis(900));
    let lw = launcher_window();
    // strip on the right of launcher rows where nothing is drawn: must be opaque
    if let Some(r) = lw.and_then(win::frame_rect) {
        let sc = r.w as f32 / 680.0;
        let probe = (r.x + r.w - (60.0 * sc) as i32, r.y + ((60.0 + 6.0 + 3.0 * 48.0) * sc) as i32, (40.0 * sc) as i32, (4.0 * 48.0 * sc) as i32);
        let fg = grab(probe.0, probe.1, probe.2, probe.3, false);
        let fg2 = grab(probe.0, probe.1, probe.2, probe.3, true);
        tap_vk(0x1B);
        std::thread::sleep(Duration::from_millis(500));
        let bg = grab(probe.0, probe.1, probe.2, probe.3, false);
        let (sb, sf, sf2) = (luma_std(&bg), luma_std(&fg), luma_std(&fg2));
        println!("  ..   background σ {sb:.1}; with launcher {sf:.1} (CAPTUREBLT: {sf2:.1})");
        t.check(sb < 8.0 || sf < sb * 0.15, &format!("launcher is opaque (background σ {sb:.1} → {sf:.1})"));
        win::focus(a);
        std::thread::sleep(Duration::from_millis(300));
        chord(&[LCTRL], ' ');
        std::thread::sleep(Duration::from_millis(900));
    }
    t.check(lw.is_some(), "Ctrl+Space opens the launcher");
    t.check(lw.is_some() && win::foreground() == lw.unwrap(), "launcher got input focus");
    std::thread::sleep(Duration::from_millis(1500)); // app catalog
    type_text("note");
    std::thread::sleep(Duration::from_millis(500));
    let shot = |t: &mut T, name: &str, caption: &str| {
        if let Some(r) = launcher_window().and_then(win::frame_rect) {
            screenshot_region(&t.out.join(name), r.x, r.y, r.w, r.h, 1);
            let _ = writeln!(t.report, "\n{caption}:\n\n![]({name})");
        }
    };
    shot(&mut t, "launcher_search.png", "Launcher, `note`");
    tap_vk(0x1B); // Esc
    std::thread::sleep(Duration::from_millis(500));
    t.check(launcher_window().is_none(), "Esc closes the launcher");
    t.check(win::foreground() == a, "focus returned to A");

    chord(&[LCTRL], ' ');
    std::thread::sleep(Duration::from_millis(800));
    // Ctrl+A + typing replaces the whole query
    type_text("1+1");
    chord_vk(&[LCTRL], 0x41); // Ctrl+A
    type_text("6*7+0,5");
    std::thread::sleep(Duration::from_millis(400));
    shot(&mut t, "launcher_calc.png", "Launcher, calculator");
    tap_vk(0x0D); // Enter
    std::thread::sleep(Duration::from_millis(500));
    t.check(launcher_window().is_none(), "Enter closes the launcher");
    let clip = clipboard_text();
    t.check(clip == "42.5", &format!("Ctrl+A replaced the query; result in the clipboard (`{clip}`)"));

    // line editing: Home + insert, Ctrl+Shift+← + Ctrl+C, Ctrl+A + Ctrl+X
    chord(&[LCTRL], ' ');
    std::thread::sleep(Duration::from_millis(800));
    type_text("7*8");
    tap_vk(0x24); // Home
    type_text("1");
    std::thread::sleep(Duration::from_millis(300));
    tap_vk(0x0D);
    std::thread::sleep(Duration::from_millis(500));
    let clip = clipboard_text();
    t.check(clip == "136", &format!("Home + `1` before `7*8` → 17*8 = 136 (`{clip}`)"));
    chord(&[LCTRL], ' ');
    std::thread::sleep(Duration::from_millis(800));
    type_text("abc def");
    chord_vk(&[LCTRL, LSHIFT], 0x25); // Ctrl+Shift+← — select a word
    std::thread::sleep(Duration::from_millis(200));
    shot(&mut t, "launcher_select.png", "Launcher: selected word (Ctrl+Shift+←)");
    chord_vk(&[LCTRL], 0x43); // Ctrl+C
    std::thread::sleep(Duration::from_millis(300));
    let clip = clipboard_text();
    t.check(clip == "def" && launcher_window().is_some(), &format!("Ctrl+Shift+← and Ctrl+C copy the word, launcher stays open (`{clip}`)"));
    chord_vk(&[LCTRL], 0x41);
    chord_vk(&[LCTRL], 0x58); // Ctrl+X
    std::thread::sleep(Duration::from_millis(300));
    let clip = clipboard_text();
    type_text("2*3");
    std::thread::sleep(Duration::from_millis(300));
    tap_vk(0x0D);
    std::thread::sleep(Duration::from_millis(500));
    let res = clipboard_text();
    t.check(clip == "abc def" && res == "6", &format!("Ctrl+A, Ctrl+X cut the whole query (`{clip}`), then `2*3` → `{res}`"));

    chord(&[LCTRL], ' ');
    std::thread::sleep(Duration::from_millis(800));
    shot(&mut t, "launcher_empty.png", "Launcher with no query (history)");
    chord(&[LCTRL], ' ');
    std::thread::sleep(Duration::from_millis(500));
    t.check(launcher_window().is_none(), "a second Ctrl+Space hides the launcher");

    // ---- launcher tabs: folders and Start ----
    let lshot = |t: &mut T, name: &str, caption: &str| {
        if let Some(r) = launcher_window().and_then(win::frame_rect) {
            screenshot_region(&t.out.join(name), r.x, r.y, r.w, r.h, 1);
            let _ = writeln!(t.report, "\n{caption}:\n\n![]({name})");
        }
    };
    chord(&[LCTRL], ' ');
    std::thread::sleep(Duration::from_millis(700));
    chord(&[LCTRL], '\t');
    std::thread::sleep(Duration::from_millis(500));
    lshot(&mut t, "launcher_folders_empty.png", "\"Folders\" tab with no query");
    if win::self_elevated() {
        // the index is built in the background since the core started — wait until this folder shows up
        let want = root.to_string_lossy().to_lowercase();
        let mut got = String::new();
        let deadline = Instant::now() + Duration::from_secs(40);
        type_text("tessel");
        while Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(1500));
            if launcher_window().is_none() {
                break;
            }
            // Shift+Enter copies the path of the first result and closes the launcher
            lshot(&mut t, "launcher_folders.png", "\"Folders\" tab, `tessel`");
            chord(&[LSHIFT], '\r');
            std::thread::sleep(Duration::from_millis(500));
            got = clipboard_text();
            if got.to_lowercase() == want {
                break;
            }
            // not ready yet — reopen and retry
            launcher_closed();
            chord(&[LCTRL], ' ');
            std::thread::sleep(Duration::from_millis(600));
            chord(&[LCTRL], '\t');
            std::thread::sleep(Duration::from_millis(300));
            type_text("tessel");
        }
        t.check(got.to_lowercase() == want, &format!("folder search: `tessel` → {got}"));
        if launcher_window().is_some() {
            tap_vk(0x1B);
            std::thread::sleep(Duration::from_millis(400));
        }
        // several words: `tessel src`
        launcher_closed();
        chord(&[LCTRL], ' ');
        std::thread::sleep(Duration::from_millis(600));
        type_text("/tessel src");
        std::thread::sleep(Duration::from_millis(1200));
        lshot(&mut t, "launcher_folders_2.png", "`/tessel src` (a slash switches straight to folders)");
        chord(&[LSHIFT], '\r');
        std::thread::sleep(Duration::from_millis(500));
        let got = clipboard_text();
        t.check(got.to_lowercase() == format!("{want}\\src"), &format!("«/tessel src» → {got}"));
    } else {
        // without admin rights NTFS volumes cannot be opened — the launcher must say so honestly
        type_text("tessel");
        std::thread::sleep(Duration::from_millis(1200));
        lshot(&mut t, "launcher_folders.png", "\"Folders\" tab without admin rights");
        println!("  ..   folder search skipped: the test is not running as admin (run it from an elevated terminal)");
        t.check(launcher_window().is_some(), "folders without admin rights: launcher is open and shows the reason");
    }
    launcher_closed();
    chord(&[LCTRL], ' ');
    std::thread::sleep(Duration::from_millis(600));
    chord(&[LCTRL], '3'); // straight to Start
    std::thread::sleep(Duration::from_millis(3500)); // the first Export-StartLayout takes ~2 s
    let lw = launcher_window().and_then(win::frame_rect).unwrap_or_default();
    lshot(&mut t, "launcher_start.png", "\"Start\" tab: pinned and all apps");
    t.check(lw.h > 0, "Start tab opened");
    for _ in 0..4 {
        tap_vk(0x28); // ↓
        std::thread::sleep(Duration::from_millis(120));
    }
    std::thread::sleep(Duration::from_millis(300));
    lshot(&mut t, "launcher_start_list.png", "Start: arrow down to the app list");
    tap_vk(0x1B);
    std::thread::sleep(Duration::from_millis(400));
    t.check(launcher_window().is_none(), "Esc closes Start");

    // ---- key cheatsheet (Alt+/) ----
    win::focus(a);
    std::thread::sleep(Duration::from_millis(400));
    chord(&[LALT], '/');
    std::thread::sleep(Duration::from_millis(800));
    let cs = cheatsheet_window();
    t.check(cs.is_some(), "Alt+/ opens the key cheatsheet");
    t.check(cs.is_some_and(|h| win::foreground() == h), "the cheatsheet has input focus");
    if let Some(r) = cs.and_then(win::frame_rect) {
        let m = t.mons.iter().find(|m| m.rect.contains(r.center().0, r.center().1)).cloned();
        t.check(
            m.as_ref().is_some_and(|m| r.x >= m.rect.x && r.y >= m.rect.y && r.right() <= m.rect.right() && r.bottom() <= m.rect.bottom()),
            &format!("the cheatsheet fits on its monitor ({}x{})", r.w, r.h),
        );
        screenshot_region(&t.out.join("cheatsheet.png"), r.x, r.y, r.w, r.h, 1);
        let _ = writeln!(t.report, "\nKey cheatsheet (Alt+/):\n\n![](cheatsheet.png)");
    }
    tap_vk(0x4A); // J: any key closes it
    std::thread::sleep(Duration::from_millis(500));
    t.check(cheatsheet_window().is_none(), "a key closes the cheatsheet");
    t.check(win::foreground() == a, "focus went back to A");
    chord(&[LALT], '/');
    std::thread::sleep(Duration::from_millis(700));
    chord(&[LALT], '/');
    std::thread::sleep(Duration::from_millis(500));
    t.check(cheatsheet_window().is_none(), "a second Alt+/ hides the cheatsheet");

    // ---- bar popups: calendar, sound, network, CPU, memory, GPU, notifications ----
    let mut popup_shots = String::new();
    for name in ["calendar", "sound", "network", "cpu", "memory", "gpu", "notifications"] {
        win::focus(a);
        std::thread::sleep(Duration::from_millis(300));
        let o = tmsg(&["popup", name]);
        let p = poll(3000, || popup_window().is_some()).then(popup_window).flatten();
        t.check(o.code == Some(0) && p.is_some(), &format!("tessel-msg popup {name} opens it"));
        let Some(p) = p else { continue };
        // it takes the focus right after it is shown
        let focused = poll(1000, || win::foreground() == p);
        let holder = if focused { String::new() } else { format!(" (it is with {})", win::class(win::foreground())) };
        t.check(focused, &format!("the {name} popup has input focus{holder}"));
        // two ticks: live data (processes, Wi-Fi, apps) arrives after the first second
        std::thread::sleep(Duration::from_millis(2200));
        if let Some(r) = win::frame_rect(p) {
            let m = t.mons.iter().find(|m| m.rect.contains(r.center().0, r.center().1)).cloned();
            t.check(
                m.as_ref().is_some_and(|m| r.x >= m.rect.x && r.y >= m.rect.y && r.right() <= m.rect.right() && r.bottom() <= m.rect.bottom()),
                &format!("the {name} popup fits on its monitor ({}x{} at {},{})", r.w, r.h, r.x, r.y),
            );
            let bar = bar_windows().into_iter().filter_map(win::frame_rect).find(|b| b.contains(r.center().0, b.center().1));
            t.check(
                bar.is_some_and(|b| r.y >= b.bottom() - 2 || r.bottom() <= b.y + 2),
                &format!("the {name} popup sits next to the bar, not over it"),
            );
            screenshot_region(&t.out.join(format!("popup-{name}.png")), r.x, r.y, r.w, r.h, 1);
            popup_shots.push_str(&format!("\n`popup {name}`:\n\n![](popup-{name}.png)\n"));
            // a click on the module under it closes it, a second click opens it again
            // (the gpu module is on the bar only with an NVIDIA driver)
            let on_bar = name != "gpu" || std::path::Path::new(r"C:\Windows\System32\nvml.dll").exists();
            if let Some(b) = bar.filter(|_| on_bar) {
                // the popup sets where its module is (it may be pushed off-center at the edge)
                let ax = unsafe { GetPropW(HWND(p as _), w!("TesselAnchor")) }.0 as isize as i32;
                let (mx, my) = (if ax != 0 { ax } else { r.center().0 }, b.center().1);
                click(mx, my);
                std::thread::sleep(Duration::from_millis(500));
                t.check(popup_window().is_none(), &format!("a click on the {name} module closes its popup"));
                click(mx, my);
                let again = poll(2000, || popup_window().is_some());
                t.check(again, &format!("a click on the {name} module opens its popup"));
            }
        }
        tap_vk(0x1B);
        std::thread::sleep(Duration::from_millis(400));
        t.check(popup_window().is_none(), &format!("Esc closes the {name} popup"));
    }
    let _ = write!(t.report, "\nBar popups:\n{popup_shots}");
    win::focus(a);
    std::thread::sleep(Duration::from_millis(300));
    let o = tmsg(&["popup", "calendar"]);
    let opened = o.code == Some(0) && poll(3000, || popup_window().is_some());
    win::focus(a);
    std::thread::sleep(Duration::from_millis(600));
    t.check(opened && popup_window().is_none(), "the popup closes when another window takes the focus");

    // ---- TaskbarCreated does not loop ----
    let tb0 = TB_CREATED.load(std::sync::atomic::Ordering::Relaxed);
    std::thread::sleep(Duration::from_secs(4));
    let tb = TB_CREATED.load(std::sync::atomic::Ordering::Relaxed) - tb0;
    t.check(tb == 0, &format!("TaskbarCreated is not re-broadcast in a loop ({tb} in 4 s)"));

    // ---- Alt+F: fullscreen, the bar does not cover it ----
    let bar_on = |r: &Rect| bar_windows().into_iter().any(|h| win::frame_rect(h).map(|b| r.contains(b.center().0, b.center().1)).unwrap_or(false));
    // strict = exactly the whole monitor; otherwise (classic console) — from the corner, full width and not below
    // the work area: conhost does not grow taller than the work area (and it remembers the bounds of the monitor
    // it was created on — so on a taller monitor we compare against the smallest work area)
    let fs_check = |t: &mut T, h: isize, who: &str, png: &str, strict: bool| {
        win::focus(h);
        std::thread::sleep(Duration::from_millis(600));
        let mi = t.mon_of(&win::frame_rect(h).unwrap_or_default()).max(1) - 1;
        let mr = t.mons[mi].rect;
        // as conhost sees them now, with the bar on screen: `t.mons` is from before the start
        let works: Vec<Rect> = t.mons.iter().map(work_area).collect();
        chord(&[LALT], 'f');
        std::thread::sleep(Duration::from_millis(1200));
        let fr = win::frame_rect(h).unwrap_or_default();
        let ok = if strict {
            fr.near(&mr, 2)
        } else {
            let cap = works.iter().map(|w| w.h).min().unwrap_or(mr.h);
            (fr.x - mr.x).abs() <= 2 && (fr.y - mr.y).abs() <= 2 && (fr.w - mr.w).abs() <= 2 && fr.h + 2 >= cap
        };
        t.check(ok, &format!("Alt+F: {who} fullscreen on the monitor ({}x{} @ {},{}; monitor {}x{}, work area {})", fr.w, fr.h, fr.x, fr.y, mr.w, mr.h, works[mi].h));
        t.check(!bar_on(&mr), &format!("Alt+F: the bar does not cover {who}"));
        let s = if mr.w > 1600 { 2 } else { 1 };
        screenshot_region(&t.out.join(png), mr.x, mr.y, mr.w, mr.h, s);
        let _ = writeln!(t.report, "\n{who} fullscreen:\n\n![]({png})");
        chord(&[LALT], 'f');
        std::thread::sleep(Duration::from_millis(1200));
        t.check(bar_on(&mr), &format!("Alt+F again: {who} back to tiled, the bar is back"));
    };
    fs_check(&mut t, a, "A", "fullscreen_a.png", true);

    // a console with a big buffer and window (130x52), as long-running console tools set
    let ps = "$Host.UI.RawUI.WindowTitle='TESSEL-E2E CON'; $ui=$Host.UI.RawUI; \
              $w=[math]::Min(130,$ui.MaxPhysicalWindowSize.Width); $h=[math]::Min(52,$ui.MaxPhysicalWindowSize.Height); \
              if($ui.BufferSize.Width -lt $w -or $ui.BufferSize.Height -lt $h){$ui.BufferSize=New-Object Management.Automation.Host.Size([math]::Max($ui.BufferSize.Width,$w),[math]::Max($ui.BufferSize.Height,$h))}; \
              $ui.WindowSize=New-Object Management.Automation.Host.Size($w,$h); 'console 130x52'; Start-Sleep 300";
    use std::os::windows::process::CommandExt;
    // specifically classic conhost, not Windows Terminal
    let con_proc = std::process::Command::new("conhost.exe")
        .args(["powershell.exe", "-NoProfile", "-NoLogo", "-Command", ps])
        .creation_flags(0x10) // CREATE_NEW_CONSOLE
        .spawn();
    let mut con = 0;
    let deadline = Instant::now() + Duration::from_secs(10);
    while con == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(300));
        con = win::top_level_windows().into_iter().find(|h| win::visible(*h) && win::title(*h) == "TESSEL-E2E CON").unwrap_or(0);
    }
    if con != 0 {
        let _ = writeln!(t.report, "\nconsole: class {}", win::class(con));
        std::thread::sleep(Duration::from_millis(1500));
        fs_check(&mut t, con, "console", "fullscreen_console.png", false);
    } else {
        t.check(false, "the console window appeared");
    }
    if let Ok(mut p) = con_proc {
        let _ = p.kill();
    }
    std::thread::sleep(Duration::from_millis(800));

    // ---- focus border ----
    let b = spawn_victim(1);
    t.names.insert(b, 'B');
    std::thread::sleep(Duration::from_millis(1500));
    let is_ice = |px: &[u8]| (px[0] as i32 - 255).abs() < 40 && (px[1] as i32 - 233).abs() < 40 && (px[2] as i32 - 127).abs() < 50;
    let edge_has_ice = |h: isize| -> bool {
        let Some(r) = win::frame_rect(h) else { return false };
        let col = grab(r.x + r.w / 2, r.y - 1, 1, 4, true);
        col.chunks(4).any(is_ice)
    };
    t.check(win::foreground() == b, "B is focused");
    t.check(edge_has_ice(b), "ice-coloured border around the focused window (B)");
    t.check(!edge_has_ice(a), "unfocused window (A) has a normal border");
    t.snap("Focus border on B");

    // ---- scratchpad ----
    win::focus(a);
    std::thread::sleep(Duration::from_millis(500));
    chord(&[LALT, LSHIFT], 's');
    std::thread::sleep(Duration::from_millis(900));
    let d = read_dump(&out.join("state.json"));
    let on_any_ws = |d: &Dump, h: isize| d.ws_tiled.values().chain(d.ws_floating.values()).any(|v| v.contains(&h));
    t.check(!on_any_ws(&d, a), "Alt+Shift+S: A left its workspaces for the scratchpad");
    t.check(win::cloaked(a) != 0, "A hidden");
    let mb = t.mon_of(&win::frame_rect(b).unwrap_or_default()).max(1) - 1;
    let mbi = t.mons[mb].clone();
    screenshot_region(&out.join("bar_scratch.png"), mbi.rect.x, mbi.rect.y, mbi.rect.w.min(900), (44.0 * mbi.dpi as f32 / 96.0) as i32, 1);
    let _ = writeln!(t.report, "\nBar with the scratchpad indicator:\n\n![](bar_scratch.png)");
    chord(&[LALT], 's');
    std::thread::sleep(Duration::from_millis(900));
    t.check(win::cloaked(a) == 0, "Alt+S: scratchpad shown");
    t.check(win::foreground() == a, "A focused on top of everything");
    t.snap("Scratchpad shown");
    chord(&[LALT], 's');
    std::thread::sleep(Duration::from_millis(800));
    t.check(win::cloaked(a) != 0, "Alt+S again: scratchpad hidden");
    t.check(win::foreground() != a, "focus returned to the workspace");
    chord(&[LALT], 's');
    std::thread::sleep(Duration::from_millis(800));
    chord(&[LALT, LSHIFT], 's');
    std::thread::sleep(Duration::from_millis(1000));
    let d = read_dump(&out.join("state.json"));
    t.check(on_any_ws(&d, a) && win::cloaked(a) == 0, "Alt+Shift+S in the scratchpad: A returned to a workspace");
    win::close(b);
    std::thread::sleep(Duration::from_millis(600));

    chord_key(&[LALT, LCTRL], BACKSPACE);
    let deadline = Instant::now() + Duration::from_secs(6);
    while Instant::now() < deadline && child.try_wait().ok().flatten().is_none() {
        std::thread::sleep(Duration::from_millis(100));
    }
    std::thread::sleep(Duration::from_millis(1500));
    t.check(child.try_wait().ok().flatten().is_some(), "tessel exited");
    t.check(bar_windows().is_empty(), "bars disappeared together with the core");
    t.check(!edge_has_ice(a), "after exit the border is back to the system one");
    t.check(tray_owner_is_explorer() == Some(true), "tray returned to Explorer");
    let after: Vec<Rect> = t.mons.iter().map(work_area).collect();
    t.check(after == before, "work area restored to what it was");
    release_all();
    win::close(a);
    let _ = writeln!(t.report, "\n**Summary: {} failures**", t.fails);
    std::fs::write(out.join("report.md"), &t.report).unwrap();
    println!("\nDone: {} failures. Report: {}", t.fails, out.join("report.md").display());
}

// ---------- customization (--custom): themes, include, CLI, hooks, submaps, rules, decor ----------

/// tessel-msg.exe next to tessel.exe (target/release).
static MSG_EXE: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Result of a child process: exit code (None — did not finish in time and was killed), stdout, stderr.
struct Out {
    code: Option<i32>,
    out: String,
    err: String,
}

/// Child process with captured output (read on background threads).
struct Proc {
    child: std::process::Child,
    out: std::sync::mpsc::Receiver<Vec<u8>>,
    err: std::sync::mpsc::Receiver<Vec<u8>>,
}

fn drain<R: std::io::Read + Send + 'static>(p: Option<R>) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let mut b = vec![];
        if let Some(mut p) = p {
            let _ = p.read_to_end(&mut b);
        }
        let _ = tx.send(b);
    });
    rx
}

impl Proc {
    /// Spawn it; `input` — what to feed to stdin (then close it).
    fn spawn(mut c: std::process::Command, input: Option<&str>) -> Option<Proc> {
        use std::io::Write as _;
        use std::process::Stdio;
        c.stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        let mut child = c.spawn().ok()?;
        if let Some(s) = input
            && let Some(mut i) = child.stdin.take()
        {
            let _ = i.write_all(s.as_bytes());
        }
        let out = drain(child.stdout.take());
        let err = drain(child.stderr.take());
        Some(Proc { child, out, err })
    }

    /// Wait for it to exit (at most `timeout`, otherwise kill it) and collect the output.
    fn finish(mut self, timeout: Duration) -> Out {
        let deadline = Instant::now() + timeout;
        let code = loop {
            match self.child.try_wait() {
                Ok(Some(s)) => break s.code(),
                Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
                _ => {
                    let _ = self.child.kill();
                    let _ = self.child.wait();
                    break None;
                }
            }
        };
        let txt = |rx: &std::sync::mpsc::Receiver<Vec<u8>>| {
            String::from_utf8_lossy(&rx.recv_timeout(Duration::from_secs(2)).unwrap_or_default()).into_owned()
        };
        Out { code, out: txt(&self.out), err: txt(&self.err) }
    }
}

fn run_out(c: std::process::Command, timeout: Duration) -> Out {
    match Proc::spawn(c, None) {
        Some(p) => p.finish(timeout),
        None => Out { code: None, out: String::new(), err: "process failed to start".into() },
    }
}

/// `tessel-msg <args>` with a 10 s timeout.
fn tmsg(args: &[&str]) -> Out {
    let mut c = std::process::Command::new(MSG_EXE.get().expect("tessel-msg"));
    c.args(args);
    run_out(c, Duration::from_secs(10))
}

/// `tessel-msg --compact state` as JSON.
fn msg_state() -> Option<serde_json::Value> {
    let o = tmsg(&["--compact", "state"]);
    if o.code == Some(0) { serde_json::from_str(o.out.trim()).ok() } else { None }
}

/// Wait until `f` becomes true (at most `ms`).
fn poll(ms: u64, mut f: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_millis(ms);
    loop {
        if f() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn dump_value(p: &Path) -> serde_json::Value {
    std::fs::read_to_string(p).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}

/// Layout target of a window from the core's state dump.
fn dump_target(p: &Path, h: isize) -> Option<Rect> {
    serde_json::from_value(dump_value(p)["targets"][h.to_string()].clone()).ok()
}

/// Non-empty lines of a file (cmd output is in the console code page, so no strict UTF-8).
fn file_lines(p: &Path) -> Vec<String> {
    std::fs::read(p)
        .map(|b| String::from_utf8_lossy(&b).lines().map(|l| l.trim().to_string()).filter(|l| !l.is_empty()).collect())
        .unwrap_or_default()
}

fn find_visible(class: &str) -> Option<isize> {
    win::top_level_windows().into_iter().find(|h| win::class(*h) == class && win::visible(*h) && win::cloaked(*h) == 0)
}

fn find_any(class: &str) -> Option<isize> {
    win::top_level_windows().into_iter().find(|h| win::class(*h) == class)
}

/// Visible console windows (classic conhost and Windows Terminal).
fn console_windows() -> Vec<isize> {
    win::top_level_windows()
        .into_iter()
        .filter(|h| {
            let c = win::class(*h);
            (c == "ConsoleWindowClass" || c == "CASCADIA_HOSTING_WINDOW_CLASS") && win::visible(*h)
        })
        .collect()
}

/// DwmGetWindowAttribute(attr) as u32; None — the attribute cannot be read.
fn dwm_attr(h: isize, attr: i32) -> Option<u32> {
    use windows::Win32::Graphics::Dwm::{DWMWINDOWATTRIBUTE, DwmGetWindowAttribute};
    let mut v: u32 = 0;
    unsafe { DwmGetWindowAttribute(win::hwnd(h), DWMWINDOWATTRIBUTE(attr), &mut v as *mut u32 as *mut c_void, 4) }
        .ok()
        .map(|_| v)
}

/// DWMWA_USE_IMMERSIVE_DARK_MODE.
const DWMWA_DARK: i32 = 20;
/// DWMWA_WINDOW_CORNER_PREFERENCE.
const DWMWA_CORNERS: i32 = 33;

fn mouse(flags: MOUSE_EVENT_FLAGS) {
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 { mi: MOUSEINPUT { dx: 0, dy: 0, mouseData: 0, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
    });
}

/// Move the mouse with real input (so drag loops see it), absolute screen coordinates.
fn mouse_to(x: i32, y: i32) {
    let (vx, vy, vw, vh) = unsafe {
        (GetSystemMetrics(SM_XVIRTUALSCREEN), GetSystemMetrics(SM_YVIRTUALSCREEN), GetSystemMetrics(SM_CXVIRTUALSCREEN), GetSystemMetrics(SM_CYVIRTUALSCREEN))
    };
    let dx = ((x - vx) as i64 * 65535 / (vw - 1).max(1) as i64) as i32;
    let dy = ((y - vy) as i64 * 65535 / (vh - 1).max(1) as i64) as i32;
    send(INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT { dx, dy, mouseData: 0, dwFlags: MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, time: 0, dwExtraInfo: 0 },
        },
    });
}

fn click(x: i32, y: i32) {
    win::set_cursor(x, y);
    std::thread::sleep(Duration::from_millis(150));
    mouse(MOUSEEVENTF_LEFTDOWN);
    std::thread::sleep(Duration::from_millis(60));
    mouse(MOUSEEVENTF_LEFTUP);
}

fn tap_key(c: char) {
    if !may_type() {
        return;
    }
    let (vk, sc) = k(c);
    send(key_input(vk, sc, false));
    send(key_input(vk, sc, true));
}

/// TOML literal string without escaping ('…'): paths with \ and quotes " inside as is.
fn lit(s: &str) -> String {
    assert!(!s.contains('\''), "a TOML literal string cannot contain '");
    format!("'{s}'")
}

fn expand(r: Rect, d: i32) -> Rect {
    Rect::new(r.x - d, r.y - d, r.w + 2 * d, r.h + 2 * d)
}

fn log_tail(name: &str) -> String {
    let b = std::fs::read(tessel::log::data_dir().join(name)).unwrap_or_default();
    String::from_utf8_lossy(&b[b.len().saturating_sub(20_000)..]).into_owned()
}

impl T {
    fn section(&mut self, s: &str) {
        let _ = writeln!(self.report, "\n## {s}\n");
        println!("\n== {s}");
    }

    /// Report line without a verdict (info for whoever reads the report).
    fn note(&mut self, s: &str) {
        let _ = writeln!(self.report, "- {s}");
        println!("  ..   {s}");
    }

    fn shot_rect(&mut self, name: &str, r: Rect, caption: &str) {
        screenshot_region(&self.out.join(name), r.x, r.y, r.w.max(1), r.h.max(1), 1);
        let _ = writeln!(self.report, "\n{caption}:\n\n![]({name})\n");
    }
}

/// Test environment: report folder, default config, test config.
struct Fx {
    out: PathBuf,
    def: PathBuf,
    cfg: PathBuf,
}

impl Fx {
    fn p(&self, name: &str) -> String {
        self.out.join(name).display().to_string()
    }

    /// Test config: include of the default one + only what we test.
    /// `zero_ws` — workspace without gaps; `extra` — phase sections (bar, broken bar…).
    fn config(&self, theme: &str, zero_ws: Option<usize>, extra: &str) -> String {
        let mut s = String::new();
        let _ = writeln!(s, "# tessel-e2e --custom: include of the default config + only the changes for the test");
        let _ = writeln!(s, "include = [{}]", lit(&self.def.display().to_string()));
        let _ = writeln!(s, "theme = {}", lit(theme));
        s.push_str("\n[hooks]\n");
        let _ = writeln!(
            s,
            "exec_once = [{}, {}]",
            lit(&format!(r#">"{}" echo started"#, self.p("once.txt"))),
            lit(&format!(r#"whoami /groups /fo csv >"{}""#, self.p("il.txt")))
        );
        // redirection goes first: cmd would read `… %TESSEL_MONITOR%>>` as `1>>` and eat the number
        let _ = writeln!(
            s,
            "on_workspace = {}",
            lit(&format!(r#">>"{}" echo ev=%TESSEL_EVENT% ws=%TESSEL_WS% mon=%TESSEL_MONITOR%"#, self.p("hook_ws.txt")))
        );
        let _ = writeln!(s, "on_focus = {}", lit(&format!(r#">>"{}" echo %TESSEL_HWND%"#, self.p("hook_focus.txt"))));
        s.push_str("focus_debounce_ms = 300\n");
        s.push_str(
            r#"
[keys]
"alt+r" = "submap resize"

[keys.submap.resize]
"h" = "resize left"
"l" = "resize right"

[gaps]
smart_gaps = true
"#,
        );
        if let Some(n) = zero_ws {
            let _ = write!(s, "\n[gaps.workspace.{n}]\ninner = 0\nouter = 0\n");
        }
        s.push_str(
            r#"
[decor]
corners = "square"
dark_title = true

[decor.border]
mode = "overlay"
width = 3

[decor.animations]
workspace = { style = "slide", ms = 300 }

[[rules]]
match_title = 're:^TESSEL-E2E FLOAT$'
action = "float"
size = "400x300"
position = "center"

[[rules]]
match_title = 're:^TESSEL-E2E OPAQ$'
action = "float"
size = "360x240"
position = "40,40"
opacity_inactive = 0.5

[launcher]
tabs = ["apps", "e2edirs", "e2escript"]

[[launcher.entry]]
name = "Tesselzapys E2E"
exec = "wscript.exe"
"#,
        );
        let js = self.p("touch.js");
        let _ = writeln!(s, "args = {}", lit(&format!(r#""{js}" "{}" entry-ok"#, self.p("entry.txt"))));
        s.push_str("\n[[launcher.prefix]]\nkey = \"e2ep\"\ntitle = \"E2E prefix\"\n");
        let _ = writeln!(s, "exec = {}", lit(&format!(r#"wscript.exe "{js}" "{}" {{q}}"#, self.p("prefix.txt"))));
        s.push_str("\n[[launcher.tab]]\nname = \"e2edirs\"\ntitle = \"E2E dirs\"\n");
        let _ = writeln!(s, "dirs = [{}]", lit(&self.p("dirs")));
        s.push_str("\n[[launcher.tab]]\nname = \"e2escript\"\ntitle = \"E2E script\"\ntimeout_ms = 5000\n");
        let _ = writeln!(s, "script = {}", lit(&self.p("script.cmd")));
        s.push_str(extra);
        s
    }

    /// Bar at the bottom of the primary monitor only, a text module with an action and a script module.
    fn bar_extra(&self) -> String {
        format!(
            r##"
[bar]
monitors = "primary"
left = ["text#e2e", "custom/e2e", "workspaces"]

[bar.module."text#e2e"]
format = "E2E"
on_click = {}

[bar.module."custom/e2e"]
exec = {}
interval = 1

[style.bar]
position = "bottom"
"##,
            lit(&format!(r#"shell >"{}" echo clicked"#, self.p("click.txt"))),
            lit(&format!(r#">>"{}" echo x"#, self.p("custom.txt")))
        )
    }

    fn write(&self, text: &str) {
        std::fs::write(&self.cfg, text).expect("test config");
    }
}

/// Write the config and have the core reload it (`tessel-msg reload`); the shell picks it up on its own in ~2 s.
fn reload(t: &mut T, fx: &Fx, text: &str, what: &str) {
    fx.write(text);
    std::thread::sleep(Duration::from_millis(50));
    let o = tmsg(&["reload"]);
    t.check(o.code == Some(0), &format!("tessel-msg reload ({what}) → exit code 0"));
}

/// Finish the test: clean up windows and processes, write the report.
fn custom_finish(t: T, child: &mut std::process::Child, victims: &[isize], t0: Instant) {
    let mut t = t;
    release_all();
    for h in victims {
        if win::exists(*h) {
            win::close(*h);
        }
    }
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }
    let _ = writeln!(t.report, "\n**Summary: {} failures** (time: {:.0} s)", t.fails, t0.elapsed().as_secs_f32());
    std::fs::write(t.out.join("report.md"), &t.report).unwrap();
    println!("\nDone: {} failures. Report: {}", t.fails, t.out.join("report.md").display());
}

fn custom_test(root: &Path, exe: &Path) {
    use std::sync::atomic::Ordering::Relaxed;
    let out = root.join("out").join("e2e-custom");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(&out).unwrap();
    let bin = exe.parent().unwrap().to_path_buf();
    let _ = MSG_EXE.set(bin.join("tessel-msg.exe"));
    let dmenu_exe = bin.join("tessel-dmenu.exe");
    println!("Tessel customization test (--custom): ~3 min. DO NOT touch the keyboard or mouse.");
    std::thread::sleep(Duration::from_secs(3));
    let t0 = Instant::now();
    let dump = out.join("state.json");
    let mut t = T {
        out: out.clone(),
        dump: dump.clone(),
        report: String::from("# Tessel customization test (--custom)\n"),
        step: 0,
        fails: 0,
        mons: monitors::enumerate(),
        names: HashMap::new(),
    };
    for (i, m) in t.mons.iter().enumerate() {
        let _ = writeln!(t.report, "- monitor {}: {} {:?} work {:?} dpi {}", i + 1, m.device, m.rect, m.work, m.dpi);
    }
    let elevated = win::self_elevated();
    let _ = writeln!(t.report, "- e2e (and therefore the core) running as admin: {}", if elevated { "yes" } else { "no" });
    let fx = Fx { out: out.clone(), def: root.join("config").join("default.toml"), cfg: out.join("config.toml") };

    // fixtures: write to a file without a console window (wscript), launcher tab script, folders
    std::fs::write(
        out.join("touch.js"),
        "// tessel-e2e: write arguments 2.. to the file given in argument 1 (wscript — no console window)\r\n\
         var a = WScript.Arguments;\r\n\
         var fso = new ActiveXObject(\"Scripting.FileSystemObject\");\r\n\
         var f = fso.CreateTextFile(a(0), true);\r\n\
         var parts = [];\r\n\
         for (var i = 1; i < a.length; i++) parts.push(a(i));\r\n\
         f.WriteLine(parts.join(\" \"));\r\n\
         f.Close();\r\n",
    )
    .unwrap();
    std::fs::write(
        out.join("script.cmd"),
        format!(
            "@echo off\r\nif \"%TESSEL_RETV%\"==\"0\" (\r\n  echo alpha-e2e\r\n  echo beta-e2e\r\n  exit /b 0\r\n)\r\n\
             >\"{}\" echo retv=%TESSEL_RETV% sel=%TESSEL_SELECTION%\r\nexit /b 0\r\n",
            fx.p("script.txt")
        ),
    )
    .unwrap();
    for d in ["e2e-one", "e2e-two", "e2e-three"] {
        std::fs::create_dir_all(out.join("dirs").join(d)).unwrap();
    }

    // ================= 1. tessel-msg without the core =================
    t.section("1. tessel-msg without the core");
    let o = tmsg(&["--help"]);
    t.check(o.code == Some(0) && o.out.contains("tessel-msg"), "tessel-msg --help → exit code 0 and help text");
    let o = tmsg(&[]);
    t.check(o.code == Some(2), &format!("tessel-msg with no arguments → exit code 2 (got {:?})", o.code));
    let o = tmsg(&["state"]);
    t.check(o.code == Some(3), &format!("tessel-msg state without the core → exit code 3 (got {:?})", o.code));

    // ================= 2. tessel.exe --check =================
    t.section("2. tessel.exe --check");
    let main_cfg = fx.config("neon", None, "");
    fx.write(&main_cfg);
    let check_run = |p: &Path| {
        let mut c = std::process::Command::new(exe);
        c.arg("--check").env("TESSEL_CONFIG", p);
        run_out(c, Duration::from_secs(15))
    };
    let o = check_run(&fx.cfg);
    t.check(o.code == Some(0), &format!("test config (include of the default + changes) → exit code 0 (got {:?})", o.code));
    if o.out.trim().is_empty() {
        t.note("--check output not captured (the process writes to the parent's console) — only the exit code was checked");
    } else {
        let _ = writeln!(t.report, "\n```\n{}\n```", o.out.trim());
        t.check(o.out.contains("include:"), "--check lists the file pulled in via include");
    }
    let warn_cfg = out.join("check_warn.toml");
    std::fs::write(&warn_cfg, format!("include = [{}]\n\n[style.dock]\nhover = \"acent@0.2\"\n", lit(&fx.def.display().to_string())))
        .unwrap();
    let o = check_run(&warn_cfg);
    t.check(o.code == Some(1), &format!("unknown colour token `acent` → exit code 1 (got {:?})", o.code));
    if !o.out.trim().is_empty() {
        t.check(o.out.contains("acent"), "--check names the broken token `acent`");
    }
    let bad_cfg = out.join("check_bad.toml");
    std::fs::write(&bad_cfg, "[gaps]\ninner = \"x\"\n").unwrap();
    let o = check_run(&bad_cfg);
    t.check(o.code == Some(2), &format!("[gaps] inner = \"x\" (wrong type) → exit code 2 (got {:?})", o.code));
    t.check(find_tessel_events().is_none() && bar_windows().is_empty(), "--check starts nothing (no core, no bar)");
    t.check(!out.join("themes").exists(), "--check does not create the themes folder");

    // ================= 3. start with the test config =================
    t.section("3. Start: include, themes, exec_once, hook integrity level");
    // a user theme file must survive the start (bundled themes are copied only if missing)
    let themes = out.join("themes");
    std::fs::create_dir_all(&themes).unwrap();
    let my_paper = "# tessel-e2e: user file — Tessel must not overwrite it\nextends = \"neon\"\n[colors]\naccent = \"#ff8800\"\n";
    std::fs::write(themes.join("paper.toml"), my_paper).unwrap();
    // a window from before the start: original DWM attributes, which the core must restore on exit
    let pre = spawn_victim_titled(4, "TESSEL-E2E PRE");
    t.names.insert(pre, 'P');
    std::thread::sleep(Duration::from_millis(400));
    let (pre_dark, pre_corners) = (dwm_attr(pre, DWMWA_DARK), dwm_attr(pre, DWMWA_CORNERS));
    t.note(&format!("window P before the start: dark title bar (20) = {pre_dark:?}, corners (33) = {pre_corners:?}"));
    let work_before: Vec<Rect> = t.mons.iter().map(|m| m.work).collect();

    // console watchdog: any new visible console window during the whole test is a failure (hooks, bar and launcher scripts — no windows)
    let base_consoles: std::collections::HashSet<isize> = console_windows().into_iter().collect();
    let stop_watch = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
    let seen_consoles = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let watcher = {
        let (stop, seen) = (stop_watch.clone(), seen_consoles.clone());
        std::thread::spawn(move || {
            let mut known = base_consoles;
            while !stop.load(Relaxed) {
                for h in console_windows() {
                    if known.insert(h) {
                        seen.lock().unwrap().push(format!("{h:#x} {} «{}»", win::class(h), win::title(h)));
                    }
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        })
    };

    let mut child = std::process::Command::new(exe)
        .arg("--no-elevate")
        .env("TESSEL_CONFIG", &fx.cfg)
        .env("TESSEL_STATE_DUMP", &dump)
        .spawn()
        .expect("tessel.exe");
    let up = poll(8000, || find_tessel_events().is_some()) && poll(8000, || !bar_windows().is_empty());
    t.check(up, "tessel started with the test config, bar is present");
    let mut victims: Vec<isize> = vec![pre];
    if !up {
        stop_watch.store(true, Relaxed);
        let _ = watcher.join();
        custom_finish(t, &mut child, &victims, t0);
        return;
    }
    // effective config (gaps, master ratio, opacity) — as the core sees it
    let parse = |text: &str| tessel::config::Config::parse_at(text, Some(&fx.cfg)).map(|(c, _)| c);
    let cfg = parse(&main_cfg).unwrap_or_else(|e| {
        println!("  ..   test config does not parse: {e}");
        tessel::config::Config::parse(tessel::config::DEFAULT).unwrap().0
    });
    t.check(cfg.files.len() >= 2, &format!("include: default config included (config files: {})", cfg.files.len()));

    let once = out.join("once.txt");
    t.check(
        poll(5000, || file_lines(&once).first().is_some_and(|l| l == "started")),
        "exec_once: once.txt appeared after the start",
    );
    let once_mtime = std::fs::metadata(&once).and_then(|m| m.modified()).ok();
    let il = out.join("il.txt");
    poll(5000, || std::fs::metadata(&il).map(|m| m.len() > 0).unwrap_or(false));
    std::thread::sleep(Duration::from_millis(300));
    let il_text = String::from_utf8_lossy(&std::fs::read(&il).unwrap_or_default()).into_owned();
    // integrity level SIDs do not depend on the Windows language: Medium = S-1-16-8192, High = S-1-16-12288
    t.check(
        il_text.contains("S-1-16-8192") && !il_text.contains("S-1-16-12288"),
        &format!(
            "hook runs at Medium integrity level, not High (whoami /groups; core is admin: {})",
            if elevated { "yes" } else { "no" }
        ),
    );
    let have = |n: &str| themes.join(format!("{n}.toml")).exists();
    t.check(poll(3000, || have("neon") && have("nord")), "themes folder next to the config: neon.toml and nord.toml appeared");
    t.check(
        std::fs::read_to_string(themes.join("paper.toml")).ok().as_deref() == Some(my_paper),
        "user themes\\paper.toml not overwritten",
    );

    // ================= 4. tessel-msg with the core =================
    t.section("4. tessel-msg: state, commands, subscription");
    let st = msg_state();
    t.check(st.is_some(), "tessel-msg state → exit code 0 and valid JSON");
    let st = st.unwrap_or_default();
    t.check(st["submap"].is_null(), "state: \"submap\": null");
    t.check(st["workspaces"].as_array().map(|a| a.len()) == Some(9), "state: 9 workspaces");
    t.check(
        st["monitors"].as_array().map(|a| a.len()) == Some(t.mons.len()),
        "state: as many monitors as the system has",
    );
    let o = tmsg(&["state"]);
    t.check(o.out.is_ascii(), "state output is ASCII only (Cyrillic is escaped)");
    // two empty hidden workspaces for the test
    let shown: Vec<usize> =
        st["monitors"].as_array().into_iter().flatten().filter_map(|m| m["ws"].as_u64()).map(|n| n as usize).collect();
    let empty: Vec<usize> = st["workspaces"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|w| w["windows"].as_array().is_some_and(|a| a.is_empty()))
        .filter_map(|w| w["n"].as_u64())
        .map(|n| n as usize)
        .filter(|n| !shown.contains(n))
        .collect();
    if empty.len() < 2 {
        t.check(false, &format!("there are two empty hidden workspaces for the test (got {empty:?})"));
        stop_watch.store(true, Relaxed);
        let _ = watcher.join();
        let _ = tmsg(&["quit"]);
        poll(8000, || child.try_wait().ok().flatten().is_some());
        custom_finish(t, &mut child, &victims, t0);
        return;
    }
    let (e1, e2) = (empty[0], empty[1]);
    t.note(&format!("test workspaces: {e1} (main) and {e2} (no gaps)"));
    // config with zero gaps for e2 — also tests reload
    let main_cfg = fx.config("neon", Some(e2), "");
    reload(&mut t, &fx, &main_cfg, &format!("[gaps.workspace.{e2}]"));
    let cfg = parse(&main_cfg).unwrap_or(cfg);
    // focus the primary monitor (its workspace → focus goes there), then the empty e1 opens on it
    if let Some(w0) = shown.first() {
        let _ = tmsg(&["workspace", &w0.to_string()]);
    }
    let o = tmsg(&["workspace", &e1.to_string()]);
    t.check(o.code == Some(0) && o.out.trim() == "ok", &format!("tessel-msg workspace {e1} → `ok`, exit code 0"));
    let st = msg_state().unwrap_or_default();
    let mi = st["monitors"].as_array().into_iter().flatten().position(|m| m["ws"].as_u64() == Some(e1 as u64));
    t.check(mi.is_some(), &format!("right after the reply, tessel-msg state shows ws {e1} on a monitor"));
    let mi = mi.unwrap_or(0);
    t.check(poll(1500, || read_dump(&dump).mon_ws.get(mi) == Some(&e1)), "the core's state dump sees the switch too");
    let mon = t.mons[mi].clone();
    t.note(&format!("test monitor: {} ({})", mi + 1, mon.device));
    let hook_ws = out.join("hook_ws.txt");
    let want_line = format!("ev=workspace ws={e1} mon={}", mi + 1);
    t.check(
        poll(3000, || file_lines(&hook_ws).contains(&want_line)),
        &format!("on_workspace hook wrote `{want_line}` (TESSEL_EVENT / WS / MONITOR)"),
    );
    let o = tmsg(&["fly-away"]);
    t.check(
        o.code == Some(1) && !o.err.trim().is_empty(),
        &format!("unknown command → exit code 1 and an error on stderr (got {:?})", o.code),
    );

    // subscription: child process tessel-msg subscribe workspace
    let mut sub = std::process::Command::new(MSG_EXE.get().unwrap())
        .args(["subscribe", "workspace"])
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .ok();
    let (stx, srx) = channel::<String>();
    if let Some(so) = sub.as_mut().and_then(|s| s.stdout.take()) {
        std::thread::spawn(move || {
            use std::io::BufRead as _;
            for l in std::io::BufReader::new(so).lines().map_while(Result::ok) {
                let _ = stx.send(l);
            }
        });
    }
    std::thread::sleep(Duration::from_millis(800));
    let _ = tmsg(&["workspace", &e2.to_string()]);
    let deadline = Instant::now() + Duration::from_secs(3);
    let mut got = String::new();
    while let Ok(l) = srx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        let v: serde_json::Value = serde_json::from_str(&l).unwrap_or_default();
        if v["t"] == "workspace" && v["ws"].as_u64() == Some(e2 as u64) {
            got = l;
            break;
        }
    }
    t.check(!got.is_empty(), &format!("subscribe workspace: got event {got}"));
    if let Some(mut s) = sub.take() {
        let _ = s.kill();
        let _ = s.wait();
    }
    // bars may be recreated after the reload above — compare count and positions, not HWNDs
    let bar_rects = || {
        let mut v: Vec<(i32, i32, i32, i32)> =
            bar_windows().iter().filter_map(|h| win::window_rect(*h)).map(|r| (r.x, r.y, r.w, r.h)).collect();
        v.sort();
        v
    };
    let bars0 = bar_rects();
    let o = tmsg(&["workspace", &e1.to_string()]);
    std::thread::sleep(Duration::from_millis(500));
    let bars1 = bar_rects();
    t.check(
        o.code == Some(0) && !bars1.is_empty() && bars1 == bars0,
        "after the subscriber is killed the core responds, and the shell bars are the same and in place",
    );

    // ================= 5. Windows: smart_gaps, DWM, overlay border, master =================
    t.section("5. Windows: smart_gaps, DWM, overlay border, master");
    let tiled_on = |n: usize, h: isize| read_dump(&dump).ws_tiled.get(&n).is_some_and(|l| l.contains(&h));
    let floating_on = |n: usize, h: isize| read_dump(&dump).ws_floating.get(&n).is_some_and(|l| l.contains(&h));
    let frame = |h: isize| win::frame_rect(h).unwrap_or_default();
    let tile_area = |mon: &MonitorInfo, outer: i32| {
        let o = mon.scale(outer);
        work_area(mon).shrink(o, o + mon.scale(cfg.reserve.top), o, o + mon.scale(cfg.reserve.bottom))
    };
    let a = spawn_victim_titled(0, "TESSEL-E2E A");
    t.names.insert(a, 'A');
    victims.push(a);
    t.check(poll(3000, || tiled_on(e1, a)), &format!("A tiled on ws {e1}"));
    t.check(
        poll(2000, || frame(a).near(&tile_area(&mon, 0), 2)),
        &format!("smart_gaps: a single window without gaps fills the whole work area ({:?})", frame(a)),
    );
    let b = spawn_victim_titled(1, "TESSEL-E2E B");
    t.names.insert(b, 'B');
    victims.push(b);
    t.check(poll(3000, || tiled_on(e1, b)), "B tiled next to A");
    t.check(
        poll(2000, || {
            let (r, w) = (frame(a), tile_area(&mon, cfg.gaps.outer));
            (r.x - w.x).abs() <= 2 && (r.y - w.y).abs() <= 2
        }),
        &format!("smart_gaps: with a second window the edge gap is back ({} px)", mon.scale(cfg.gaps.outer)),
    );
    let c = spawn_victim_titled(2, "TESSEL-E2E C");
    t.names.insert(c, 'C');
    victims.push(c);
    t.check(poll(3000, || tiled_on(e1, c)), "C tiled");
    t.check(poll(1500, || t.no_overlap(&[a, b, c])), "A, B, C do not overlap");
    t.snap(&format!("ws {e1}: A, B, C (dwindle, overlay border)"));

    // tessel-msg windows / focused / focus-window
    let o = tmsg(&["--compact", "windows"]);
    let wl: serde_json::Value = serde_json::from_str(o.out.trim()).unwrap_or_default();
    let ea = wl.as_array().into_iter().flatten().find(|w| w["hwnd"].as_i64() == Some(a as i64)).cloned().unwrap_or_default();
    t.check(
        ea["ws"].as_u64() == Some(e1 as u64) && ea["title"] == "TESSEL-E2E A",
        &format!("tessel-msg windows: A with ws {e1} and title `TESSEL-E2E A`"),
    );
    let o = tmsg(&["focus-window", &a.to_string()]);
    t.check(o.code == Some(0) && poll(1500, || win::foreground() == a), "tessel-msg focus-window <hwnd A> → A focused");
    let o = tmsg(&["--compact", "focused"]);
    let fv: serde_json::Value = serde_json::from_str(o.out.trim()).unwrap_or_default();
    t.check(fv["hwnd"].as_i64() == Some(win::foreground() as i64), "tessel-msg focused → hwnd of the foreground window");

    // [decor]: corners and dark title bar
    t.check(
        poll(1500, || dwm_attr(a, DWMWA_DARK) == Some(1)),
        "[decor] dark_title: DWMWA_USE_IMMERSIVE_DARK_MODE (20) = 1 on A",
    );
    match dwm_attr(a, DWMWA_CORNERS) {
        Some(v) => t.check(v == 1, &format!("[decor] corners = \"square\": DWMWA_WINDOW_CORNER_PREFERENCE (33) = 1 on A (got {v})")),
        None => {
            let j = tessel::journal::Journal::read().unwrap_or_default();
            t.check(
                j.decor.get(&a).and_then(|x| x.corners).is_some(),
                "[decor] corners: attribute 33 cannot be read — the journal holds A's original corners (the core changed them)",
            );
        }
    }
    t.check(dwm_attr(pre, DWMWA_DARK) == Some(1), "[decor] also applies to the window opened before the start (P)");

    // overlay border
    let bw = ((3.0 * mon.dpi as f32 / 96.0).round() as i32).max(1);
    poll(2000, || find_visible("TesselBorder").is_some());
    let ov = find_any("TesselBorder");
    t.check(ov.is_some_and(win::visible), "[decor.border] mode = \"overlay\": visible TesselBorder window");
    let ov = ov.unwrap_or(0);
    t.check(ov != 0 && win::pid(ov) == child.id(), "the border window belongs to the core process");
    let ex = win::ex_style(ov);
    t.check(
        ov != 0 && ex.contains(WS_EX_TRANSPARENT) && ex.contains(WS_EX_LAYERED) && ex.contains(WS_EX_NOACTIVATE),
        "the border lets the mouse through and does not take focus (WS_EX_TRANSPARENT | LAYERED | NOACTIVATE)",
    );
    let ov_on = |h: isize| win::visible(ov) && win::window_rect(ov).is_some_and(|r| r.near(&expand(frame(h), bw), 1));
    t.check(
        poll(1500, || ov_on(a)),
        &format!("border = A's frame expanded by {bw} px ({:?} / {:?})", win::window_rect(ov), frame(a)),
    );
    t.shot_rect("overlay.png", expand(frame(a), 40), "Overlay border around A");
    let _ = tmsg(&["focus-window", &b.to_string()]);
    t.check(poll(1500, || ov_on(b)), "focus on B — the border moved to B");
    let _ = tmsg(&["fullscreen"]);
    t.check(poll(1500, || !win::visible(ov)), "B fullscreen — the border is hidden");
    let _ = tmsg(&["fullscreen"]);
    t.check(poll(2000, || ov_on(b)), "B back to tiled — the border is around B again");

    // master
    let _ = tmsg(&["focus-window", &a.to_string()]);
    std::thread::sleep(Duration::from_millis(400));
    let dw: Vec<(isize, Rect)> = [a, b, c].iter().map(|h| (*h, frame(*h))).collect();
    let o = tmsg(&["layout", "master"]);
    t.check(o.code == Some(0), "tessel-msg layout master → exit code 0");
    t.check(
        poll(1500, || dump_value(&dump)["ws"][e1 - 1]["layout"] == "master"),
        &format!("dump: ws {e1} has layout = \"master\""),
    );
    let expect = |ratio: f32| -> Vec<(isize, Rect)> {
        let leaves = read_dump(&dump).ws_tiled.get(&e1).cloned().unwrap_or_default();
        tessel::layout::master_layout(
            &leaves,
            tile_area(&mon, cfg.gaps.outer),
            mon.scale(cfg.gaps.inner),
            ratio,
            cfg.layout.master_count.clamp(1, 9),
            cfg.layout.master_side,
        )
    };
    let fits =
        |e: &[(isize, Rect)]| e.len() == 3 && e.iter().all(|(h, r)| win::frame_rect(*h).is_some_and(|f| f.near(r, 2)));
    let r0 = cfg.layout.master_ratio;
    t.check(
        poll(2500, || fits(&expect(r0))),
        &format!("master: the master window takes {r0} of the area on the {:?} side, the rest stacked next to it", cfg.layout.master_side),
    );
    let ex0 = expect(r0);
    if ex0.len() == 3 {
        let (s1, s2) = (frame(ex0[1].0), frame(ex0[2].0));
        t.check(
            (s1.h - s2.h).abs() <= 2 && (s1.w - s2.w).abs() <= 2 && t.no_overlap(&[a, b, c]),
            "master: the stack is split evenly, no overlaps",
        );
    }
    t.snap(&format!("ws {e1}: layout master"));
    let _ = tmsg(&["master-ratio", "0.3"]);
    t.check(poll(2500, || fits(&expect(0.3))), "master-ratio 0.3 → master window 30%");
    let _ = tmsg(&["master-ratio", "+0.1"]);
    t.check(poll(2500, || fits(&expect(0.4))), "master-ratio +0.1 → 40%");
    let _ = tmsg(&["layout", "toggle"]);
    t.check(
        poll(2500, || dw.iter().all(|(h, r)| frame(*h).near(r, 2)))
            && dump_value(&dump)["ws"][e1 - 1]["layout"] == "dwindle",
        "layout toggle → dwindle with the same rectangles as before",
    );

    // ================= 6. Submap =================
    t.section("6. Submap resize (Alt+R)");
    let lw = [a, b, c].into_iter().min_by_key(|h| frame(*h).x).unwrap();
    let _ = tmsg(&["focus-window", &lw.to_string()]);
    poll(1500, || win::foreground() == lw);
    std::thread::sleep(Duration::from_millis(300));
    let w0 = frame(lw).w;
    let c0 = CHARS.load(Relaxed);
    chord(&[LALT], 'r');
    t.check(
        poll(1500, || msg_state().is_some_and(|s| s["submap"] == "resize")),
        "Alt+R → state.submap = \"resize\"",
    );
    for _ in 0..3 {
        tap_key('l');
        std::thread::sleep(Duration::from_millis(150));
    }
    t.check(poll(1500, || frame(lw).w > w0 + 10), &format!("l in the submap: the left window grows wider ({w0} → {})", frame(lw).w));
    t.check(CHARS.load(Relaxed) == c0, "l in the submap did not reach the window (no WM_CHAR)");
    tap_vk(0x1B);
    t.check(
        poll(1500, || msg_state().is_some_and(|s| s["submap"].is_null())),
        "Esc → leaves the submap (submap = null)",
    );
    tap_key('l');
    t.check(poll(1500, || CHARS.load(Relaxed) > c0), "after Esc, l goes to the app again (the window got WM_CHAR)");

    // ================= 7. on_focus: a burst of switches — a single run =================
    t.section("7. on_focus with debounce (focus_debounce_ms = 300)");
    let ipc = tessel::ipc::Conn::connect().map(std::sync::Arc::new);
    if let Some(cn) = &ipc {
        let rc = cn.clone();
        std::thread::spawn(move || rc.read_lines(|_| {}));
    }
    let ipc_cmd = |cmd: &str| {
        if let Some(cn) = &ipc {
            cn.write_line(&serde_json::json!({"t": "command", "cmd": cmd}).to_string());
        }
    };
    t.check(ipc.is_some(), "a raw IPC client connected to the core's pipe");
    let _ = tmsg(&["focus-window", &lw.to_string()]);
    std::thread::sleep(Duration::from_millis(900));
    let hook_focus = out.join("hook_focus.txt");
    let _ = std::fs::remove_file(&hook_focus);
    for i in 0..10 {
        ipc_cmd(if i % 2 == 0 { "focus right" } else { "focus left" });
        std::thread::sleep(Duration::from_millis(12));
    }
    std::thread::sleep(Duration::from_millis(1400));
    let fl = file_lines(&hook_focus);
    let fg = win::foreground();
    // 10 commands, the first `right`, the last `left` — focus ends up on the left window again
    t.check(
        fl.len() == 1 && fl[0] == lw.to_string(),
        &format!(
            "10 rapid focus switches → {} on_focus run(s) with the HWND of the last window ({fl:?}, expected {lw}, foreground {fg})",
            fl.len()
        ),
    );

    // ================= 8. Rules =================
    t.section("8. [[rules]]: regex, float + size + center, opacity");
    let fw = spawn_victim_titled(5, "TESSEL-E2E FLOAT");
    t.names.insert(fw, 'F');
    victims.push(fw);
    t.check(poll(3000, || floating_on(e1, fw)), "re:^TESSEL-E2E FLOAT$ → window is floating");
    let want = {
        let area = tile_area(&mon, cfg.gaps.outer);
        let (ew, eh) = (mon.scale(400), mon.scale(300));
        Rect::new(area.x + (area.w - ew) / 2, area.y + (area.h - eh) / 2, ew, eh)
    };
    t.check(
        poll(2000, || frame(fw).near(&want, 3)),
        &format!("size = \"400x300\", position = \"center\": {:?} ≈ {want:?}", frame(fw)),
    );
    let fw2 = spawn_victim_titled(6, "TESSEL-E2E FLOAT 2");
    t.names.insert(fw2, 'G');
    victims.push(fw2);
    t.check(poll(3000, || tiled_on(e1, fw2)), "`TESSEL-E2E FLOAT 2` does not match ^…$ — it is tiled");
    win::close(fw2);
    poll(2000, || !win::exists(fw2));
    let op = spawn_victim_titled(7, "TESSEL-E2E OPAQ");
    t.names.insert(op, 'O');
    victims.push(op);
    t.check(poll(3000, || floating_on(e1, op)), "OPAQ rule: window is floating");
    let _ = tmsg(&["focus-window", &lw.to_string()]);
    t.check(
        poll(2000, || matches!(win::layered_alpha(op), Some(127..=128))),
        &format!("opacity_inactive = 0.5 → alpha ≈ 128 when unfocused (got {:?})", win::layered_alpha(op)),
    );
    t.check(matches!(win::layered_alpha(lw), None | Some(255)), "focused window is opaque");
    let other = [a, b, c].into_iter().find(|h| *h != lw).unwrap();
    let ina = cfg.effects.inactive_alpha();
    t.check(
        poll(1500, || win::layered_alpha(other) == Some(ina) || (ina == 255 && win::layered_alpha(other).is_none())),
        &format!("window without a rule — alpha {ina} from [effects] (got {:?})", win::layered_alpha(other)),
    );
    t.snap("Rules: F (400x300 centered), O (opacity 0.5)");
    for h in [fw, op] {
        win::close(h);
    }
    poll(2000, || !win::exists(fw) && !win::exists(op));

    // ================= 9. Per-workspace gaps and the slide animation =================
    t.section(&format!("9. [gaps.workspace.{e2}] = 0 and [decor.animations] workspace = slide"));
    for h in [b, c] {
        let _ = tmsg(&["focus-window", &h.to_string()]);
        std::thread::sleep(Duration::from_millis(250));
        let _ = tmsg(&["move-to-workspace", &e2.to_string()]);
        std::thread::sleep(Duration::from_millis(250));
    }
    t.check(poll(2000, || tiled_on(e2, b) && tiled_on(e2, c)), &format!("B and C moved to ws {e2}"));
    t.check(
        poll(2000, || frame(a).near(&tile_area(&mon, 0), 2)),
        "A is alone again — fills the whole work area again (smart_gaps)",
    );
    let _ = tmsg(&["workspace", &e2.to_string()]);
    let touch = || {
        let (rb, rc, w) = (frame(b), frame(c), tile_area(&mon, 0));
        let bb = Rect::from_ltrb(rb.x.min(rc.x), rb.y.min(rc.y), rb.right().max(rc.right()), rb.bottom().max(rc.bottom()));
        let adj = (rb.right() - rc.x).abs() <= 1
            || (rc.right() - rb.x).abs() <= 1
            || (rb.bottom() - rc.y).abs() <= 1
            || (rc.bottom() - rb.y).abs() <= 1;
        bb.near(&w, 2) && adj && rb.area_overlap(&rc) <= 0
    };
    t.check(
        poll(2500, touch),
        &format!("ws {e2}: B and C flush against each other and the work area edges ({:?}, {:?})", frame(b), frame(c)),
    );
    t.snap(&format!("ws {e2}: inner = 0, outer = 0"));
    // back to e1: A slides in from the side and lands exactly on its target
    let fin_want = tile_area(&mon, 0);
    let mut seen: Vec<Rect> = vec![];
    ipc_cmd(&format!("workspace {e1}"));
    let ts = Instant::now();
    while ts.elapsed() < Duration::from_millis(800) {
        if let Some(r) = win::frame_rect(a)
            && seen.last() != Some(&r)
        {
            seen.push(r);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    poll(1000, || frame(a).near(&fin_want, 1));
    let fin = frame(a);
    let sign = if e1 > e2 { 1 } else { -1 };
    let dist = (mon.rect.w as f32 * 0.2) as i32;
    let shifted: Vec<i32> = seen.iter().map(|r| r.x - fin.x).filter(|d| d.abs() > 10).collect();
    let max_d = shifted.iter().map(|d| d.abs()).max().unwrap_or(0);
    println!("  ..   slide: {} frames, offsets {:?}", seen.len(), shifted);
    t.check(
        shifted.len() >= 2 && shifted.iter().all(|d| d.signum() == sign) && max_d <= dist + 4,
        &format!(
            "slide: A slides in from the {} side ({} frames with an offset, largest {max_d} ≤ {dist} px)",
            if sign < 0 { "left" } else { "right" },
            shifted.len()
        ),
    );
    t.check(
        fin.near(&fin_want, 1) && dump_target(&dump, a).is_some_and(|r| r.near(&fin, 1)),
        &format!("slide ends exactly at the layout target ({fin:?})"),
    );
    t.check(poll(1000, || matches!(win::layered_alpha(a), None | Some(255))), "after the animation A (focused) is opaque");
    let hl = file_lines(&hook_ws);
    t.check(
        hl.contains(&format!("ev=workspace ws={e2} mon={}", mi + 1)) && hl.contains(&format!("ev=workspace ws={e1} mon={}", mi + 1)),
        "on_workspace fires on every switch",
    );

    // ================= 10. Launcher =================
    t.section("10. Launcher: entry, prefix, folders tab, script tab");
    let _ = tmsg(&["focus-window", &a.to_string()]);
    std::thread::sleep(Duration::from_millis(400));
    let open_launcher = || {
        launcher_closed();
        chord(&[LCTRL], ' ');
        let ok = poll(2000, || launcher_window().is_some());
        std::thread::sleep(Duration::from_millis(500));
        ok
    };
    t.check(open_launcher(), "Ctrl+Space opens the launcher");
    std::thread::sleep(Duration::from_millis(1000)); // app catalog
    type_text("tesselzapys");
    std::thread::sleep(Duration::from_millis(700));
    if let Some(r) = launcher_window().and_then(win::frame_rect) {
        t.shot_rect("launcher_entry.png", r, "Launcher, custom entry `Tesselzapys E2E`");
    }
    tap_vk(0x0D);
    t.check(poll(2000, || launcher_window().is_none()), "Enter on the entry closes the launcher");
    let entry = out.join("entry.txt");
    t.check(
        poll(4000, || file_lines(&entry).first().is_some_and(|l| l == "entry-ok")),
        "[[launcher.entry]] ran exec + args (entry.txt)",
    );

    open_launcher();
    type_text("e2ep hello42");
    std::thread::sleep(Duration::from_millis(600));
    tap_vk(0x0D);
    let pf = out.join("prefix.txt");
    t.check(
        poll(4000, || file_lines(&pf).first().is_some_and(|l| l == "hello42")),
        "[[launcher.prefix]] `e2ep hello42` → exec with {q} = hello42",
    );
    t.check(poll(1500, || launcher_window().is_none()), "launcher closed after the prefix");

    open_launcher();
    chord(&[LCTRL], '2');
    std::thread::sleep(Duration::from_millis(1200));
    if let Some(r) = launcher_window().and_then(win::frame_rect) {
        t.shot_rect("launcher_dirs.png", r, "Folders tab \"E2E dirs\" (Ctrl+2)");
    }
    type_text("two");
    std::thread::sleep(Duration::from_millis(700));
    chord(&[LSHIFT], '\r');
    std::thread::sleep(Duration::from_millis(500));
    let want_dir = out.join("dirs").join("e2e-two").display().to_string().to_lowercase();
    let got = clipboard_text().replace('/', "\\").to_lowercase();
    t.check(got == want_dir, &format!("dirs tab: `two` + Shift+Enter → subfolder path in the clipboard ({got})"));
    launcher_closed();

    open_launcher();
    chord(&[LCTRL], '3');
    std::thread::sleep(Duration::from_millis(1500));
    if let Some(r) = launcher_window().and_then(win::frame_rect) {
        t.shot_rect("launcher_script.png", r, "Script tab \"E2E script\" (Ctrl+3)");
    }
    type_text("alpha");
    std::thread::sleep(Duration::from_millis(500));
    tap_vk(0x0D);
    let sf = out.join("script.txt");
    t.check(
        poll(5000, || file_lines(&sf).first().is_some_and(|l| l == "retv=1 sel=alpha-e2e")),
        "script tab: Enter on `alpha-e2e` reruns the script with TESSEL_RETV=1 and TESSEL_SELECTION",
    );
    t.check(poll(2000, || launcher_window().is_none()), "empty script output closes the launcher");
    launcher_closed();

    // ================= 11. tessel-dmenu =================
    t.section("11. tessel-dmenu");
    let dmenu = |keys: &dyn Fn()| -> (Out, bool) {
        let mut c = std::process::Command::new(&dmenu_exe);
        c.args(["-p", "e2e", "--utf8"]).env("TESSEL_CONFIG", &fx.cfg);
        let Some(p) = Proc::spawn(c, Some("alpha\nbeta\ngamma\n")) else {
            return (Out { code: None, out: String::new(), err: "failed to start".into() }, false);
        };
        let shown = poll(5000, || find_visible("TesselDmenu").is_some());
        if let Some(h) = find_visible("TesselDmenu") {
            std::thread::sleep(Duration::from_millis(400));
            if win::foreground() != h {
                win::focus(h);
                std::thread::sleep(Duration::from_millis(300));
            }
            keys();
        }
        (p.finish(Duration::from_secs(6)), shown)
    };
    let (o, shown) = dmenu(&|| {
        type_text("bet");
        std::thread::sleep(Duration::from_millis(500));
        tap_vk(0x0D);
    });
    t.check(shown, "TesselDmenu window appeared");
    t.check(
        o.code == Some(0) && o.out.trim() == "beta",
        &format!("`alpha beta gamma` | tessel-dmenu, `bet` + Enter → stdout `{}`, exit code {:?}", o.out.trim(), o.code),
    );
    let (o, _) = dmenu(&|| tap_vk(0x1B));
    t.check(
        o.code == Some(1) && o.out.trim().is_empty(),
        &format!("Esc → exit code 1 and empty stdout (exit code {:?})", o.code),
    );
    t.check(poll(1500, || find_visible("TesselDmenu").is_none()), "dmenu window is gone");

    // ================= 12. Bar =================
    t.section("12. Bar: at the bottom, primary monitor only, text and custom modules");
    reload(&mut t, &fx, &fx.config("neon", Some(e2), &fx.bar_extra()), "bar at the bottom");
    let pm = t.mons[0].clone();
    let p_bar_h = (40.0 * pm.dpi as f32 / 96.0).round() as i32;
    let bottom_ok = || {
        let bars = bar_windows();
        bars.len() == 1
            && win::window_rect(bars[0])
                .is_some_and(|r| (r.bottom() - pm.rect.bottom()).abs() <= 2 && pm.rect.contains(r.center().0, r.center().1))
    };
    t.check(
        poll(8000, bottom_ok),
        &format!("monitors = \"primary\" + position = \"bottom\": one bar, at the bottom of the primary monitor (bars: {})", bar_windows().len()),
    );
    t.check(
        poll(3000, || {
            let w = work_area(&pm);
            w.bottom() <= pm.rect.bottom() - p_bar_h + 1 && w.y <= pm.rect.y + 1
        }),
        &format!("the primary monitor's work area shrinks from the bottom, not the top ({:?})", work_area(&pm)),
    );
    for (i, m) in t.mons.clone().iter().enumerate().skip(1) {
        t.check(
            poll(2000, || work_area(m).y <= m.rect.y + 1),
            &format!("monitor {}: no bar — the work area starts at the very top", i + 1),
        );
    }
    if let Some(r) = bar_windows().first().and_then(|h| win::window_rect(*h)) {
        t.shot_rect("bar_bottom.png", Rect::new(r.x, r.y - 8, r.w, r.h + 8), "Bar at the bottom (E2E modules, custom/e2e, workspaces)");
        let cf = out.join("custom.txt");
        poll(6000, || !file_lines(&cf).is_empty());
        let n0 = file_lines(&cf).len();
        std::thread::sleep(Duration::from_secs(3));
        let n1 = file_lines(&cf).len();
        t.check(n1 >= n0 + 2, &format!("custom/e2e with interval = 1: {} more runs in 3 s (need ≥ 2)", n1.saturating_sub(n0)));
        let sb = pm.dpi as f32 / 96.0;
        click(r.x + ((8.0 + 10.0 + 10.0) * sb) as i32, r.y + r.h / 2);
        let cl = out.join("click.txt");
        t.check(
            poll(3000, || file_lines(&cl).first().is_some_and(|l| l == "clicked")),
            "click on module text#e2e → action `shell …` ran",
        );
        win::set_cursor(pm.rect.x + pm.rect.w / 2, pm.rect.y + pm.rect.h / 2);
    } else {
        t.check(false, "bottom bar found");
    }

    // ================= 13. nord theme =================
    t.section("13. nord theme (screenshots for a visual check)");
    reload(&mut t, &fx, &fx.config("nord", Some(e2), ""), "theme = nord");
    t.check(
        poll(8000, || bar_windows().len() == t.mons.len() && work_area(&pm).y >= pm.rect.y + p_bar_h - 1),
        "without the test's [bar] — bars are back at the top on all monitors",
    );
    std::thread::sleep(Duration::from_millis(1500));
    t.shot_rect("nord_bar.png", Rect::new(pm.rect.x, pm.rect.y, pm.rect.w, p_bar_h + 8), "Bar, nord theme");
    let _ = tmsg(&["focus-window", &a.to_string()]);
    std::thread::sleep(Duration::from_millis(300));
    if open_launcher() {
        std::thread::sleep(Duration::from_millis(600));
        if let Some(r) = launcher_window().and_then(win::frame_rect) {
            t.shot_rect("nord_launcher.png", r, "Launcher, nord theme");
        }
    }
    launcher_closed();
    ipc_cmd(&format!("workspace {e2}"));
    poll(1000, || find_visible("TesselOsd").is_some());
    std::thread::sleep(Duration::from_millis(150));
    match find_visible("TesselOsd").and_then(win::window_rect) {
        Some(r) => t.shot_rect("nord_osd.png", expand(r, 24), "Workspace OSD, nord theme"),
        None => t.note("did not catch the OSD in time — screenshot skipped"),
    }
    let _ = tmsg(&["workspace", &e1.to_string()]);

    // ================= 14. Missing theme and a broken bar =================
    t.section("14. Missing theme and a broken bar");
    reload(&mut t, &fx, &fx.config("nope", Some(e2), ""), "theme = nope");
    std::thread::sleep(Duration::from_millis(3000));
    t.check(
        msg_state().is_some() && bar_windows().len() == t.mons.len(),
        "theme = \"nope\": the core responds, bars in place",
    );
    t.note(&format!(
        "for reference (not a check): tessel.log {} a mention of theme `nope`",
        if log_tail("tessel.log").contains("nope") { "has" } else { "has no" }
    ));
    let bars_n = bar_windows().len();
    let broken = "\n[bar.module.cpu]\ncolor = 5\n\n[style.bar]\nheight = \"x\"\n";
    reload(&mut t, &fx, &fx.config("neon", Some(e2), broken), "broken bar");
    std::thread::sleep(Duration::from_millis(3500));
    t.check(
        bars_n > 0 && bar_windows().len() == bars_n,
        "broken [bar.module.cpu] color = 5 and [style.bar] height = \"x\": the shell is alive, bars in place",
    );
    t.check(msg_state().is_some(), "the core responds after the broken bar");
    t.note(&format!(
        "for reference: tessel-shell.log {} a warning about height",
        if log_tail("tessel-shell.log").contains("height") { "has" } else { "has no" }
    ));
    let mt = std::fs::metadata(&once).and_then(|m| m.modified()).ok();
    t.check(once_mtime.is_some() && mt == once_mtime, "exec_once did not run again after reload (once.txt mtime unchanged)");

    // ================= 15. Exit and restore =================
    t.section("15. Exit: everything is restored");
    let quit = {
        let mut c = std::process::Command::new(MSG_EXE.get().unwrap());
        c.arg("quit");
        Proc::spawn(c, None)
    };
    let exited = poll(8000, || child.try_wait().ok().flatten().is_some());
    if let Some(q) = quit {
        let _ = q.finish(Duration::from_secs(6));
    }
    t.check(exited, "tessel-msg quit → the core exited");
    t.check(poll(4000, || bar_windows().is_empty()), "bars are gone");
    t.check(find_any("TesselBorder").is_none_or(|h| !win::visible(h)), "no overlay border");
    let alive: Vec<isize> = victims.iter().copied().filter(|h| win::exists(*h)).collect();
    t.check(alive.iter().all(|h| win::cloaked(*h) == 0), "all test windows visible");
    t.check(alive.iter().all(|h| win::layered_alpha(*h).is_none()), "transparency (WS_EX_LAYERED) removed from all test windows");
    t.check(
        dwm_attr(pre, DWMWA_DARK) == pre_dark && dwm_attr(pre, DWMWA_CORNERS) == pre_corners,
        &format!(
            "P: DWM attributes as before the start (20 = {:?}, 33 = {:?})",
            dwm_attr(pre, DWMWA_DARK),
            dwm_attr(pre, DWMWA_CORNERS)
        ),
    );
    t.check(
        dwm_attr(a, DWMWA_DARK) == pre_dark && dwm_attr(a, DWMWA_CORNERS) == pre_corners,
        "A: dark title bar and corners are back to the system defaults",
    );
    let j = tessel::journal::Journal::read();
    let jd = j
        .as_ref()
        .map(|j| format!("clean {}, decor {}, faded {}, cloaked {}", j.clean, j.decor.len(), j.faded.len(), j.cloaked.len()))
        .unwrap_or_else(|| "no journal".into());
    t.check(
        j.as_ref().is_some_and(|j| j.clean && j.decor.is_empty() && j.faded.is_empty() && j.cloaked.is_empty()),
        &format!("journal is clean: clean, no decor / faded / cloaked ({jd})"),
    );
    t.check(
        poll(4000, || t.mons.iter().map(work_area).collect::<Vec<_>>() == work_before),
        "monitors' work area restored to what it was",
    );
    stop_watch.store(true, Relaxed);
    let _ = watcher.join();
    let seen = seen_consoles.lock().unwrap().clone();
    t.check(seen.is_empty(), &format!("not a single console window appeared during the whole test {seen:?}"));
    custom_finish(t, &mut child, &victims, t0);
}


/// `--look <theme>`: start Tessel with a theme and capture the bar, launcher, OSD and bordered windows (~20 s).
/// Themes are taken from the repo's config/themes (copied to out/look/themes), so edits show up immediately.
fn look_test(root: &Path, exe: &Path, theme: &str) {
    let out = root.join("out").join("look");
    let _ = std::fs::remove_dir_all(&out);
    std::fs::create_dir_all(out.join("themes")).unwrap();
    let bin = exe.parent().unwrap().to_path_buf();
    let _ = MSG_EXE.set(bin.join("tessel-msg.exe"));
    for e in std::fs::read_dir(root.join("config").join("themes")).unwrap().flatten() {
        let _ = std::fs::copy(e.path(), out.join("themes").join(e.file_name()));
    }
    let cfg = out.join("config.toml");
    let def = root.join("config").join("default.toml");
    std::fs::write(&cfg, format!("include = [{}]\ntheme = {}\n", lit(&def.display().to_string()), lit(theme))).unwrap();
    println!("Theme `{theme}` screenshots: ~20 s. DO NOT touch the keyboard or mouse.");
    std::thread::sleep(Duration::from_secs(2));
    let mut t = T {
        out: out.clone(),
        dump: out.join("state.json"),
        report: format!("# Theme `{theme}`\n"),
        step: 0,
        fails: 0,
        mons: monitors::enumerate(),
        names: HashMap::new(),
    };
    let mut child = std::process::Command::new(exe).arg("--no-elevate").env("TESSEL_CONFIG", &cfg).spawn().expect("tessel.exe");
    let up = poll(8000, || find_tessel_events().is_some()) && poll(8000, || !bar_windows().is_empty());
    t.check(up, "tessel started, bar is present");
    let a = spawn_victim_titled(0, "TESSEL-E2E A");
    let b = spawn_victim_titled(1, "TESSEL-E2E B");
    std::thread::sleep(Duration::from_millis(2500));
    let pm = t.mons[0].clone();
    let bh = (48.0 * pm.dpi as f32 / 96.0).round() as i32;
    t.shot_rect("screen.png", pm.rect, "Primary monitor");
    t.shot_rect("bar_left.png", Rect::new(pm.rect.x, pm.rect.y, pm.rect.w / 2, bh), "Bar, left half");
    t.shot_rect("bar_right.png", Rect::new(pm.rect.x + pm.rect.w / 2, pm.rect.y, pm.rect.w / 2, bh), "Bar, right half");
    for (i, m) in t.mons.clone().iter().enumerate().skip(1) {
        t.shot_rect(&format!("bar_m{}.png", i + 1), Rect::new(m.rect.x, m.rect.y, m.rect.w, bh), "Bar on another monitor");
    }
    launcher_closed();
    chord(&[LCTRL], ' ');
    poll(2000, || launcher_window().is_some());
    std::thread::sleep(Duration::from_millis(1500));
    type_text("no");
    std::thread::sleep(Duration::from_millis(600));
    if let Some(r) = launcher_window().and_then(win::frame_rect) {
        t.shot_rect("launcher.png", expand(r, 16), "Launcher");
    }
    chord_vk(&[LCTRL, LSHIFT], 0x25);
    std::thread::sleep(Duration::from_millis(300));
    if let Some(r) = launcher_window().and_then(win::frame_rect) {
        t.shot_rect("launcher_select.png", Rect::new(r.x, r.y, r.w, r.h.min(120)), "Launcher: selection");
    }
    chord(&[LCTRL], '3');
    std::thread::sleep(Duration::from_millis(900));
    if let Some(r) = launcher_window().and_then(win::frame_rect) {
        t.shot_rect("launcher_start.png", expand(r, 16), "Launcher: Start");
    }
    tap_vk(0x1B);
    std::thread::sleep(Duration::from_millis(400));
    let _ = tmsg(&["workspace", "3"]);
    poll(1000, || find_visible("TesselOsd").is_some());
    std::thread::sleep(Duration::from_millis(120));
    match find_visible("TesselOsd").and_then(win::window_rect) {
        Some(r) => t.shot_rect("osd.png", expand(r, 24), "OSD"),
        None => t.note("did not catch the OSD in time"),
    }
    let _ = tmsg(&["workspace", "1"]);
    std::thread::sleep(Duration::from_millis(800));
    // focus: the same two windows with A, then B focused (border, title bars, opacity)
    let pair = |a: isize, b: isize| {
        let (ra, rb) = (win::frame_rect(a)?, win::frame_rect(b)?);
        let (l, tp) = (ra.x.min(rb.x), ra.y.min(rb.y));
        Some(Rect::new(l - 12, tp - 12, ra.right().max(rb.right()) - l + 24, ra.bottom().max(rb.bottom()) - tp + 24))
    };
    for (who, h) in [("a", a), ("b", b)] {
        win::focus(h);
        std::thread::sleep(Duration::from_millis(700));
        if let Some(r) = pair(a, b) {
            t.shot_rect(&format!("focus_{who}.png"), r, &format!("Focus on {}", who.to_uppercase()));
        }
    }
    // the bar popups and the cheatsheet
    for name in ["calendar", "sound", "network", "cpu", "memory", "gpu", "notifications"] {
        let _ = tmsg(&["popup", name]);
        if poll(2000, || find_visible("TesselPopup").is_some()) {
            std::thread::sleep(Duration::from_millis(2300));
            if let Some(r) = find_visible("TesselPopup").and_then(win::window_rect) {
                t.shot_rect(&format!("popup_{name}.png"), expand(r, 16), &format!("Popup: {name}"));
            }
        }
        tap_vk(0x1B);
        std::thread::sleep(Duration::from_millis(400));
    }
    win::focus(a);
    std::thread::sleep(Duration::from_millis(400));
    chord(&[LALT], '/');
    if poll(2000, || cheatsheet_window().is_some()) {
        std::thread::sleep(Duration::from_millis(400));
        if let Some(r) = cheatsheet_window().and_then(win::window_rect) {
            t.shot_rect("cheatsheet.png", expand(r, 16), "Key cheatsheet");
        }
    }
    tap_vk(0x1B);
    std::thread::sleep(Duration::from_millis(400));
    t.shot_rect("screen_after.png", pm.rect, "Primary monitor after restore");
    release_all();
    for h in [a, b] {
        if win::exists(h) {
            win::close(h);
        }
    }
    let _ = tmsg(&["quit"]);
    if !poll(5000, || child.try_wait().ok().flatten().is_some()) {
        let _ = child.kill();
    }
    std::fs::write(out.join("report.md"), &t.report).unwrap();
    println!("Done: {} failures. Screenshots: {}", t.fails, out.display());
}

// ---------- README screenshots ----------

const DEMO: &str = r"C:\Users\Public\aurora";

/// A small made-up project for the screenshots (nothing of the user's).
fn demo_tree(root: &Path) -> PathBuf {
    let d = PathBuf::from(DEMO);
    let _ = std::fs::remove_dir_all(&d);
    let w = |rel: &str, text: &str| {
        let p = d.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    };
    w("README.md", "# aurora\n\nA tiny weather widget for the desktop.\n\n## Build\n\n```\ncargo build --release\n```\n\n## Features\n\n- current conditions and a 24 h forecast\n- works offline with the last data\n- themes: dark, light, high contrast\n\n## License\n\nMIT\n");
    w("Cargo.toml", "[package]\nname = \"aurora\"\nversion = \"0.4.2\"\nedition = \"2024\"\n\n[dependencies]\nserde = \"1\"\n");
    w("src/main.rs", "mod forecast;\nmod render;\n\nfn main() {\n    let data = forecast::load().unwrap_or_default();\n    render::draw(&data);\n}\n");
    w("src/forecast.rs", "#[derive(Default)]\npub struct Forecast {\n    pub hours: Vec<f32>,\n}\n\npub fn load() -> Option<Forecast> {\n    None\n}\n");
    w("src/render.rs", "use crate::forecast::Forecast;\n\npub fn draw(f: &Forecast) {\n    for (i, t) in f.hours.iter().enumerate() {\n        println!(\"{i:02}:00  {t:>5.1}°\");\n    }\n}\n");
    w("docs/guide.md", "# Guide\n\nStart aurora and pin it to a corner.\n");
    w("docs/changelog.md", "## 0.4.2\n\n- smoother graph\n");
    w("tests/forecast.rs", "#[test]\nfn empty() {}\n");
    w(".gitignore", "/target\n");
    w("LICENSE", "MIT License\n");
    w("notes.txt", "ideas:\n- hourly rain bars\n- a tray icon\n");
    w(".git/HEAD", "ref: refs/heads/main\n");
    for (name, src) in [("assets/wallpaper.png", "nocturne-2560x1440.png"), ("assets/wallpaper-tall.png", "nocturne-1080x1920.png")] {
        let from = root.join("assets").join("wallpapers").join(src);
        if from.exists() {
            std::fs::create_dir_all(d.join("assets")).unwrap();
            let _ = std::fs::copy(from, d.join(name));
        }
    }
    let _ = std::fs::copy(root.join("assets").join("icons").join("tessel.ico"), d.join("assets").join("icon.ico"));
    d
}

/// The launcher shows only standard Windows tools in the screenshots, never the apps, windows or
/// history of whoever runs the test.
const SHOWCASE_LAUNCHER: &str = r#"[general]
focus_new_windows = "all"

# the demo workspace is on the monitor that is photographed, whichever one has the focus. The
# monitor starts on 1, so the windows already open there (the core takes them onto its start
# workspace) stay off the demo workspace.
[workspaces]
"1" = "primary"
"6" = "primary"

[launcher.sources]
apps = false
windows = false
web = false

[[launcher.entry]]
name = "Settings"
exec = "ms-settings:"
icon = "settings"
sub = "Windows"

[[launcher.entry]]
name = "Task Manager"
exec = "taskmgr.exe"

[[launcher.entry]]
name = "Snipping Tool"
exec = "snippingtool.exe"

[[launcher.entry]]
name = "Windows PowerShell"
exec = "powershell.exe"

[[launcher.entry]]
name = "System Information"
exec = "msinfo32.exe"

[[launcher.entry]]
name = "Services"
exec = "services.msc"
icon = "settings"

[[launcher.entry]]
name = "Notepad"
exec = "notepad.exe"
"#;

/// Is the demo workspace the one on screen? A window that keeps taking the focus (a game, its
/// launcher) pulls Tessel to its own workspace, and the screenshots would show it instead.
fn demo_on_screen(files: isize, mon: Rect) -> bool {
    for _ in 0..3 {
        let on = msg_state().is_some_and(|st| {
            st["monitors"].as_array().is_some_and(|ms| {
                ms.iter().any(|m| m["ws"] == 6 && m["rect"]["x"] == mon.x && m["rect"]["y"] == mon.y && m["rect"]["w"] == mon.w)
            })
        });
        if on && win::foreground() == files {
            return true;
        }
        // the core may take the foreground (a test process may not): it focuses the window and
        // shows its workspace
        let _ = tmsg(&["focus-window", &files.to_string()]);
        std::thread::sleep(Duration::from_millis(900));
    }
    false
}

/// A classic console running a PowerShell script (UTF-8 with BOM, so PowerShell 5 reads it right).
fn demo_console(dir: &Path, name: &str, script: &str) -> std::process::Child {
    let p = dir.join(format!("{name}.ps1"));
    let mut b = vec![0xEF, 0xBB, 0xBF];
    b.extend_from_slice(script.as_bytes());
    std::fs::write(&p, b).unwrap();
    std::process::Command::new("conhost.exe")
        .args(["powershell.exe", "-NoProfile", "-NoLogo", "-ExecutionPolicy", "Bypass", "-File"])
        .arg(&p)
        .spawn()
        .expect("conhost")
}

/// `--showcase [theme…]`: the README screenshots, out/showcase/<theme>/. Only made-up content is on
/// screen: an empty workspace, a demo project in tessel-files (no bookmarks, no SSH hosts of yours),
/// two consoles with fixed text, a bar without the tray. Popups that list your apps or networks are
/// not taken.
fn showcase(root: &Path, exe: &Path, themes: &[String]) {
    let base = root.join("out").join("showcase");
    let bin = exe.parent().unwrap().to_path_buf();
    let _ = MSG_EXE.set(bin.join("tessel-msg.exe"));
    // a fullscreen game (or video) would end up in the screenshots instead of the desktop
    let pm0 = monitors::enumerate()[0].clone();
    let covering: Vec<String> = win::top_level_windows()
        .into_iter()
        .filter(|h| win::visible(*h) && win::cloaked(*h) == 0)
        .filter(|h| win::window_rect(*h).is_some_and(|r| r.x <= pm0.rect.x && r.y <= pm0.rect.y && r.right() >= pm0.rect.right() && r.bottom() >= pm0.rect.bottom()))
        .map(|h| format!("{} ({})", win::title(h), win::class(h)))
        .filter(|t| !t.contains("(Progman)") && !t.contains("(WorkerW)") && !t.contains("(Shell_TrayWnd)"))
        .collect();
    if !covering.is_empty() {
        println!("A window covers the whole primary monitor, close it first: {}", covering.join(", "));
        std::fs::create_dir_all(&base).unwrap();
        let _ = std::fs::remove_file(base.join(themes[0].as_str()).join("report.md"));
        return;
    }
    let demo = demo_tree(root);
    println!("README screenshots ({}): ~{} s. DO NOT touch the keyboard or mouse.", themes.join(", "), 25 + 25 * themes.len());
    std::thread::sleep(Duration::from_secs(2));
    for (ti, theme) in themes.iter().enumerate() {
        let out = base.join(theme);
        let _ = std::fs::remove_dir_all(&out);
        std::fs::create_dir_all(&out).unwrap();
        let home = base.join("home");
        let local = base.join("local");
        let _ = std::fs::create_dir_all(&home);
        let _ = std::fs::create_dir_all(&local);
        let cfg = out.join("config.toml");
        let def = root.join("config").join("default.toml");
        let d = demo.display().to_string();
        std::fs::write(
            &cfg,
            format!(
                "include = [{}]\ntheme = {}\n\n[bar]\nright = [\"cpu\", \"mem\", \"gpu\", \"net\", \"volume\", \"kbd\", \"clock\", \"barcode\"]\n\n[files.bookmarks]\na = {}\nd = {}\n\n{}",
                lit(&def.display().to_string()),
                lit(theme),
                lit(&d),
                lit(&format!("{d}\\docs")),
                SHOWCASE_LAUNCHER,
            ),
        )
        .unwrap();
        let mut t = T {
            out: out.clone(),
            dump: out.join("state.json"),
            report: format!("# Showcase `{theme}`\n"),
            step: 0,
            fails: 0,
            mons: monitors::enumerate(),
            names: HashMap::new(),
        };
        let pm = t.mons[0].clone();
        // the workspace opens on the monitor with the cursor
        win::set_cursor(pm.rect.x + pm.rect.w / 2, pm.rect.y + pm.rect.h / 2);
        let mut core = std::process::Command::new(exe).arg("--no-elevate").env("TESSEL_CONFIG", &cfg).spawn().expect("tessel.exe");
        let up = poll(8000, || find_tessel_events().is_some()) && poll(8000, || !bar_windows().is_empty());
        t.check(up, "tessel started, bar is present");
        std::thread::sleep(Duration::from_millis(1500));
        let _ = tmsg(&["workspace", "6"]);
        std::thread::sleep(Duration::from_millis(900));
        let files_exe = bin.join("tessel-files.exe");
        let files = std::process::Command::new(&files_exe)
            .arg(demo.join("README.md"))
            .env("TESSEL_CONFIG", &cfg)
            .env("USERPROFILE", &home)
            .env("LOCALAPPDATA", &local)
            .spawn()
            .expect("tessel-files.exe");
        t.check(poll(8000, || find_visible("TesselFiles").is_some()), "tessel-files opened");
        std::thread::sleep(Duration::from_millis(700));
        let fetch = format!(
            r#"$Host.UI.RawUI.WindowTitle = 'fetch'
$logo = @('  ████ ██', '  ████ ██', '  ████   ', '  ████ ██', '  ████ ██')
$info = @(('tessel', 'Windows 11 tiling shell'), ('wm', 'dwindle, 9 workspaces'), ('bar', 'tessel-shell'), ('launcher', 'Ctrl+Space'), ('files', 'tessel-files'), ('theme', '{theme}'))
Write-Host ''
for ($i = 0; $i -lt 6; $i++) {{
  $l = if ($i -lt $logo.Count) {{ $logo[$i] }} else {{ '         ' }}
  Write-Host ('  ' + $l + '   ') -ForegroundColor Cyan -NoNewline
  Write-Host ($info[$i][0].PadRight(10)) -ForegroundColor Magenta -NoNewline
  Write-Host $info[$i][1]
}}
Write-Host ''
Write-Host '                 ' -NoNewline
foreach ($c in 'DarkGray','Red','Green','Yellow','Blue','Magenta','Cyan','White') {{ Write-Host '███' -ForegroundColor $c -NoNewline }}
Write-Host ''
Start-Sleep 600
"#
        );
        let c1 = demo_console(&out, "fetch", &fetch);
        std::thread::sleep(Duration::from_millis(600));
        let cargo = r#"$Host.UI.RawUI.WindowTitle = 'cargo test'
Write-Host '   Compiling ' -ForegroundColor Green -NoNewline; Write-Host 'aurora v0.4.2'
Write-Host '    Finished ' -ForegroundColor Green -NoNewline; Write-Host '`test` profile [unoptimized + debuginfo] target(s) in 2.84s'
Write-Host '     Running ' -ForegroundColor Green -NoNewline; Write-Host 'unittests src\main.rs'
Write-Host ''
Write-Host 'running 6 tests'
foreach ($n in 'forecast::empty_is_default','forecast::parses_hours','render::draws_24_rows','render::rounds_to_tenths','render::theme_colors','tests::offline_cache') {
  Write-Host "test $n ... " -NoNewline; Write-Host 'ok' -ForegroundColor Green
}
Write-Host ''
Write-Host 'test result: ' -NoNewline; Write-Host 'ok' -ForegroundColor Green -NoNewline; Write-Host '. 6 passed; 0 failed; 0 ignored'
Start-Sleep 600
"#;
        let c2 = demo_console(&out, "cargo", cargo);
        std::thread::sleep(Duration::from_millis(2500));
        let fh = find_visible("TesselFiles").unwrap_or(0);
        if !demo_on_screen(fh, pm.rect) {
            let fg = win::foreground();
            println!(
                "Stopped: another window keeps the focus, close it and run again: \"{}\" ({})",
                win::title(fg),
                win::exe_of_pid(win::pid(fg))
            );
            t.check(false, "the demo workspace stays on screen");
            for mut c in [c1, c2, files] {
                let _ = c.kill();
                let _ = c.wait();
            }
            let _ = tmsg(&["quit"]);
            if !poll(6000, || core.try_wait().ok().flatten().is_some()) {
                let _ = core.kill();
            }
            std::fs::write(out.join("report.md"), &t.report).unwrap();
            break;
        }
        std::thread::sleep(Duration::from_millis(600));
        t.shot_rect("screen.png", pm.rect, "Primary monitor");
        // --one: only this frame, to check the setup before the whole run
        let one = std::env::args().any(|a| a == "--one");
        let full = ti == 0 && !one;
        if full {
            if let Some(r) = find_visible("TesselFiles").and_then(win::frame_rect) {
                t.shot_rect("files.png", expand(r, 12), "tessel-files");
            }
            let bh = (48.0 * pm.dpi as f32 / 96.0).round() as i32;
            t.shot_rect("bar.png", Rect::new(pm.rect.x, pm.rect.y, pm.rect.w, bh), "Bar");
        }
        launcher_closed();
        chord(&[LCTRL], ' ');
        poll(2000, || launcher_window().is_some());
        std::thread::sleep(Duration::from_millis(1200));
        type_text("s");
        std::thread::sleep(Duration::from_millis(700));
        if !one
            && let Some(r) = launcher_window().and_then(win::frame_rect)
        {
            t.shot_rect("launcher.png", expand(r, 16), "Launcher");
        }
        tap_vk(0x1B);
        std::thread::sleep(Duration::from_millis(400));
        if full {
            launcher_closed();
            chord(&[LCTRL], ' ');
            poll(2000, || launcher_window().is_some());
            std::thread::sleep(Duration::from_millis(1000));
            type_text("12*(7+5)");
            std::thread::sleep(Duration::from_millis(600));
            if let Some(r) = launcher_window().and_then(win::frame_rect) {
                t.shot_rect("launcher_calc.png", expand(r, 16), "Launcher: calculator");
            }
            tap_vk(0x1B);
            std::thread::sleep(Duration::from_millis(400));
            let _ = tmsg(&["popup", "calendar"]);
            if poll(2000, || find_visible("TesselPopup").is_some()) {
                std::thread::sleep(Duration::from_millis(1500));
                if let Some(r) = find_visible("TesselPopup").and_then(win::window_rect) {
                    t.shot_rect("calendar.png", expand(r, 16), "Calendar");
                }
            }
            tap_vk(0x1B);
            std::thread::sleep(Duration::from_millis(400));
            let _ = tmsg(&["focus-window", &fh.to_string()]);
            std::thread::sleep(Duration::from_millis(500));
            chord(&[LALT], '/');
            if poll(2000, || cheatsheet_window().is_some()) {
                std::thread::sleep(Duration::from_millis(500));
                if let Some(r) = cheatsheet_window().and_then(win::window_rect) {
                    t.shot_rect("cheatsheet.png", expand(r, 16), "Key cheatsheet");
                }
            }
            tap_vk(0x1B);
            std::thread::sleep(Duration::from_millis(400));
            // the master layout on the same windows
            let _ = tmsg(&["layout", "master"]);
            std::thread::sleep(Duration::from_millis(1200));
            if demo_on_screen(fh, pm.rect) {
                t.shot_rect("master.png", pm.rect, "Master layout");
            }
            let _ = tmsg(&["layout", "dwindle"]);
            std::thread::sleep(Duration::from_millis(600));
            let _ = tmsg(&["workspace", "7"]);
            poll(1000, || find_visible("TesselOsd").is_some());
            std::thread::sleep(Duration::from_millis(120));
            if let Some(r) = find_visible("TesselOsd").and_then(win::window_rect) {
                t.shot_rect("osd.png", expand(r, 24), "Workspace OSD");
            }
            let _ = tmsg(&["workspace", "6"]);
            std::thread::sleep(Duration::from_millis(600));
        }
        release_all();
        for mut c in [c1, c2, files] {
            let _ = c.kill();
            let _ = c.wait();
        }
        let _ = tmsg(&["quit"]);
        if !poll(6000, || core.try_wait().ok().flatten().is_some()) {
            let _ = core.kill();
        }
        std::fs::write(out.join("report.md"), &t.report).unwrap();
        std::thread::sleep(Duration::from_millis(1500));
        if one {
            break;
        }
    }
    let _ = std::fs::remove_dir_all(&demo);
    println!("Done. Screenshots: {}", base.display());
}

// ---------- tessel-files ----------

/// Normal-mode keys as the US layout types them (Shift for capitals and symbols).
fn vim(keys: &str) {
    for c in keys.chars() {
        let (vk, shift) = match c {
            'a'..='z' => (0x41 + (c as u16 - 'a' as u16), false),
            'A'..='Z' => (0x41 + (c as u16 - 'A' as u16), true),
            '0'..='9' => (0x30 + (c as u16 - '0' as u16), false),
            ' ' => (0x20, false),
            '/' => (0xBF, false),
            '?' => (0xBF, true),
            '.' => (0xBE, false),
            ',' => (0xBC, false),
            ':' => (0xBA, true),
            '\'' => (0xDE, false),
            '[' => (0xDB, false),
            ']' => (0xDD, false),
            '!' => (0x31, true),
            _ => panic!("vim key {c}"),
        };
        if shift {
            if may_type() {
                chord_vk(&[LSHIFT], vk);
            }
        } else {
            tap_vk(vk);
        }
        std::thread::sleep(Duration::from_millis(40));
    }
    std::thread::sleep(Duration::from_millis(250));
}

/// An Explorer window showing a folder with this name (its title is "name" or "name - File Explorer").
fn explorer_on(name: &str) -> Option<isize> {
    win::top_level_windows().into_iter().find(|h| {
        let t = win::title(*h);
        win::class(*h) == "CabinetWClass" && win::visible(*h) && (t == name || t.starts_with(&format!("{name} - ")))
    })
}

fn clipboard_has_files() -> bool {
    unsafe { windows::Win32::System::DataExchange::IsClipboardFormatAvailable(15).is_ok() }
}

/// Search for a name and stop on it (`/name` Enter).
fn files_go(name: &str) {
    vim("/");
    type_text(name);
    tap_vk(0x0D);
    std::thread::sleep(Duration::from_millis(300));
}

fn files_test(root: &Path, exe: &Path) {
    let out = root.join("out").join("files");
    let _ = std::fs::remove_dir_all(&out);
    let tree = out.join("tree");
    for d in ["docs", "photos", "src"] {
        std::fs::create_dir_all(tree.join(d)).unwrap();
    }
    std::fs::write(tree.join("docs").join("guide.md"), "# Guide\n").unwrap();
    std::fs::write(tree.join("docs").join("notes.txt"), "notes\n").unwrap();
    std::fs::write(tree.join("photos").join("sunset.png"), [0x89u8, b'P', b'N', b'G', 0, 0, 0, 0]).unwrap();
    std::fs::write(
        tree.join("src").join("main.rs"),
        "fn main() {\n    let files = tessel::files::run();\n    std::process::exit(files);\n}\n",
    )
    .unwrap();
    // a real archive with a non-Latin name inside (tar.exe fails on those; 7-Zip does not)
    let pack = out.join("pack-src");
    std::fs::create_dir_all(pack.join("inside")).unwrap();
    std::fs::write(pack.join("inside").join("guide.md"), "# Inside the archive\n").unwrap();
    std::fs::write(pack.join("нотатки.txt"), "привіт з архіву\n").unwrap();
    if let Err(e) = tessel::files::archive::create(&tree.join("archive.zip"), &pack, &["inside".into(), "нотатки.txt".into()]) {
        println!("could not build the test archive: {e}");
    }
    let wallpaper = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into())).join("Web\\Wallpaper\\Windows\\img0.jpg");
    let _ = std::fs::copy(&wallpaper, tree.join("photos").join("wallpaper.jpg"));
    // bulk rename: a hidden "editor" that prefixes every name with "new-"
    let helper = out.join("rename.ps1");
    std::fs::write(&helper, "$p = $args[0]\r\n$l = Get-Content -LiteralPath $p -Encoding utf8\r\n$l | ForEach-Object { 'new-' + $_ } | Set-Content -LiteralPath $p -Encoding utf8\r\n").unwrap();
    let readme: String = (1..=40).map(|i| format!("Line {i}: tessel-files shows the beginning of text files here.\n")).collect();
    std::fs::write(tree.join("readme.md"), format!("# tessel-files\n\nA keyboard-first file manager.\n\n{readme}")).unwrap();
    std::fs::write(tree.join("report.pdf"), b"%PDF-1.4\n").unwrap();
    std::fs::write(tree.join("setup.exe"), [b'M', b'Z', 0, 0]).unwrap();
    let theme = std::env::args().skip_while(|a| a != "--files").nth(1).filter(|a| !a.starts_with("--")).unwrap_or_else(|| "nocturne".into());
    std::fs::create_dir_all(out.join("themes")).unwrap();
    for e in std::fs::read_dir(root.join("config").join("themes")).unwrap().flatten() {
        let _ = std::fs::copy(e.path(), out.join("themes").join(e.file_name()));
    }
    let cfg = out.join("config.toml");
    let def = root.join("config").join("default.toml");
    let editor = format!("conhost.exe --headless powershell.exe -NoProfile -ExecutionPolicy Bypass -File \"{}\" \"{{file}}\"", helper.display());
    std::fs::write(&cfg, format!("include = [{}]\ntheme = {}\n\n[files]\neditor = {}\n", lit(&def.display().to_string()), lit(&theme), lit(&editor))).unwrap();

    println!("tessel-files e2e (theme `{theme}`): ~40 s. DO NOT touch the keyboard or mouse.");
    std::thread::sleep(Duration::from_secs(2));
    let mut t = T {
        out: out.clone(),
        dump: out.join("state.json"),
        report: format!("# tessel-files e2e (theme `{theme}`)\n"),
        step: 0,
        fails: 0,
        mons: monitors::enumerate(),
        names: HashMap::new(),
    };
    let mut child = std::process::Command::new(exe).arg(&tree).env("TESSEL_CONFIG", &cfg).spawn().expect("tessel-files.exe");
    let up = poll(8000, || find_visible("TesselFiles").is_some());
    t.check(up, "the window opened");
    let Some(h) = find_visible("TesselFiles") else {
        let _ = child.kill();
        let _ = child.wait();
        std::fs::write(out.join("report.md"), &t.report).unwrap();
        println!("Done: the window did not open. Log: %LOCALAPPDATA%\\tessel\\tessel-files.log");
        return;
    };
    let pm = t.mons[0].clone();
    let s = pm.dpi as f32 / 96.0;
    let (w, hh) = ((1100.0 * s) as i32, (660.0 * s) as i32);
    unsafe {
        let _ = SetWindowPos(win::hwnd(h), None, pm.rect.x + (60.0 * s) as i32, pm.rect.y + (90.0 * s) as i32, w, hh, SWP_NOZORDER);
    }
    std::thread::sleep(Duration::from_millis(1200));
    if win::foreground() != h
        && let Some(r) = win::frame_rect(h)
    {
        // the status line: a click there only focuses the window
        click(r.x + r.w / 2, r.y + r.h - (12.0 * s) as i32);
        std::thread::sleep(Duration::from_millis(400));
    }
    t.check(win::foreground() == h, "the window has the keyboard focus");
    KEYS_FOR.store(h, Ordering::SeqCst);
    let shot = |t: &mut T, name: &str, caption: &str| {
        std::thread::sleep(Duration::from_millis(500));
        if let Some(r) = win::frame_rect(h) {
            t.shot_rect(name, r, caption);
        }
    };
    t.check(win::title(h).starts_with("tree"), &format!("the title names the folder ({})", win::title(h)));
    shot(&mut t, "start.png", "Start: folders first, the preview shows the hovered folder");

    t.section("Own title bar");
    let hw = win::hwnd(h);
    let (mut wr, mut cr) = (RECT::default(), RECT::default());
    let mut org = POINT::default();
    unsafe {
        let _ = GetWindowRect(hw, &mut wr);
        let _ = GetClientRect(hw, &mut cr);
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hw, &mut org);
    }
    t.check((org.y - wr.top).abs() <= 1, &format!("no system caption: the client area starts at the window top ({} vs {})", org.y, wr.top));
    let nc = |x: i32, y: i32| unsafe { SendMessageW(hw, WM_NCHITTEST, Some(WPARAM(0)), Some(LPARAM(((y as isize & 0xffff) << 16) | (x as isize & 0xffff)))) }.0 as u32;
    let (right, mid) = (org.x + cr.right, org.y + (18.0 * s) as i32);
    let bw = (46.0 * s) as i32;
    t.check(nc(right - bw / 2, mid) == HTCLOSE, "the close button answers HTCLOSE");
    t.check(nc(right - bw - bw / 2, mid) == HTMAXBUTTON, "the maximize button answers HTMAXBUTTON (Windows 11 snap layouts)");
    t.check(nc(right - 2 * bw - bw / 2, mid) == HTMINBUTTON, "the minimize button answers HTMINBUTTON");
    t.check(nc(org.x + (400.0 * s) as i32, mid) == HTCAPTION, "empty header space drags the window (HTCAPTION)");
    t.check(nc(org.x + (400.0 * s) as i32, org.y + 2) == HTTOP, "the top edge resizes");
    t.check(nc(org.x + cr.right / 2, org.y + cr.bottom / 2) == HTCLIENT, "the columns are client area");
    win::set_cursor(right - bw / 2, mid);
    std::thread::sleep(Duration::from_millis(300));
    win::set_cursor(right - bw / 2 + 2, mid);
    shot(&mut t, "caption_close_hover.png", "The own title bar: path, tabs and window buttons in the theme; close hovered");
    click(right - bw - bw / 2, mid);
    t.check(poll(3000, || unsafe { IsZoomed(hw) }.as_bool()), "the maximize button maximizes");
    std::thread::sleep(Duration::from_millis(500));
    let mut cr2 = RECT::default();
    let mut org2 = POINT::default();
    unsafe {
        let _ = GetClientRect(hw, &mut cr2);
        let _ = windows::Win32::Graphics::Gdi::ClientToScreen(hw, &mut org2);
    }
    t.check(org2.y >= pm.rect.y, &format!("maximized, the header is not cut off ({} vs monitor top {})", org2.y, pm.rect.y));
    click(org2.x + cr2.right - bw - bw / 2, org2.y + (18.0 * s) as i32);
    t.check(poll(3000, || !unsafe { IsZoomed(hw) }.as_bool()), "the same button restores");
    win::set_cursor(org.x + cr.right / 2, org.y + cr.bottom / 2);
    std::thread::sleep(Duration::from_millis(600));
    if win::foreground() != h {
        click(org.x + cr.right / 2, org.y + cr.bottom - (12.0 * s) as i32);
    }

    t.section("Moving and previews");
    vim("jjjj");
    shot(&mut t, "preview_text.png", "jjjj: readme.md with its text in the third column");
    vim("cf");
    std::thread::sleep(Duration::from_millis(300));
    t.check(clipboard_text() == "readme.md", &format!("cf copies the name ({:?})", clipboard_text()));
    vim("G");
    vim("cf");
    std::thread::sleep(Duration::from_millis(300));
    t.check(clipboard_text() == "setup.exe", "G goes to the last entry");
    vim("gg");
    vim("l");
    vim("cc");
    std::thread::sleep(Duration::from_millis(300));
    t.check(clipboard_text() == tree.join("docs").join("guide.md").display().to_string(), "l enters a folder, cc copies the full path");
    vim("h");
    vim("cf");
    std::thread::sleep(Duration::from_millis(300));
    t.check(clipboard_text() == "docs", "h comes back with the cursor on the folder we left");

    t.section("Search");
    vim("/");
    type_text("rep");
    shot(&mut t, "search.png", "/rep: the search line jumps while typing");
    tap_vk(0x0D);
    vim("cf");
    std::thread::sleep(Duration::from_millis(300));
    t.check(clipboard_text() == "report.pdf", "the search stops on report.pdf");

    t.section("Archives");
    files_go("archive");
    vim("l");
    std::thread::sleep(Duration::from_millis(800));
    t.check(win::title(h).starts_with("archive.zip"), &format!("l opens the archive like a folder ({})", win::title(h)));
    vim("gg");
    vim("cf");
    std::thread::sleep(Duration::from_millis(300));
    t.check(clipboard_text() == "inside", &format!("its folders come first ({:?})", clipboard_text()));
    vim("G");
    std::thread::sleep(Duration::from_millis(600));
    shot(&mut t, "archive.png", "Inside archive.zip: a Cyrillic file name, its text in the preview");
    let size = std::fs::metadata(tree.join("archive.zip")).map(|m| m.len()).unwrap_or(0);
    vim("dd");
    std::thread::sleep(Duration::from_millis(600));
    t.check(std::fs::metadata(tree.join("archive.zip")).map(|m| m.len()).unwrap_or(0) == size, "dd inside an archive changes nothing (read-only)");
    vim("y");
    vim("h");
    std::thread::sleep(Duration::from_millis(400));
    vim("p");
    t.check(
        poll(6000, || std::fs::read_to_string(tree.join("нотатки.txt")).is_ok_and(|t| t.contains("привіт"))),
        "y inside, p outside: the file is extracted",
    );
    files_go("archive");
    vim("E");
    t.check(poll(6000, || tree.join("archive").join("inside").join("guide.md").is_file()), "E unpacks the archive into a folder named after it");
    files_go("docs");
    vim("Z");
    std::thread::sleep(Duration::from_millis(300));
    shot(&mut t, "compress.png", "Z: the name of the new archive (docs.zip)");
    tap_vk(0x0D);
    t.check(
        poll(6000, || tessel::files::archive::read_dir(&tree.join("docs.zip"), "").is_ok_and(|v| v.iter().any(|e| e.name == "docs"))),
        "Z + Enter packs the folder into docs.zip",
    );

    t.section("Picture previews");
    files_go("photos");
    vim("l");
    files_go("wallpaper");
    std::thread::sleep(Duration::from_millis(1200));
    shot(&mut t, "thumbnail.png", "A picture in the preview column (the shell's thumbnail)");
    vim("h");

    t.section("Bulk rename");
    vim(":");
    type_text(&format!("cd {}", tree.join("docs").display()));
    tap_vk(0x0D);
    std::thread::sleep(Duration::from_millis(600));
    t.check(win::title(h).starts_with("docs —"), &format!(":cd goes to a folder ({})", win::title(h)));
    vim("ggvj");
    vim("r");
    let list = std::env::temp_dir().join("tessel-files").join(format!("rename-{}.txt", child.id()));
    t.check(
        poll(8000, || std::fs::read_to_string(&list).is_ok_and(|t| t.contains("new-guide.md"))),
        "r with a selection writes the names to a file and opens the editor (here: a script)",
    );
    shot(&mut t, "bulk_rename.png", "Bulk rename: waiting for Enter after the names were edited");
    tap_vk(0x0D);
    t.check(
        poll(5000, || tree.join("docs").join("new-guide.md").is_file() && tree.join("docs").join("new-notes.txt").is_file()),
        "Enter renames both",
    );
    vim("u");
    t.check(poll(5000, || tree.join("docs").join("guide.md").is_file() && tree.join("docs").join("notes.txt").is_file()), "u renames them back");
    vim("h");

    t.section("File search");
    // F searches this folder: the core's index when it runs, otherwise a walk of the folder
    vim("F");
    std::thread::sleep(Duration::from_millis(300));
    type_text("guide");
    tap_vk(0x0D);
    t.check(
        poll(15000, || win::title(h).starts_with("\"guide\" in")),
        &format!("F + query lists the results as a folder ({})", win::title(h)),
    );
    std::thread::sleep(Duration::from_millis(1500));
    shot(&mut t, "find.png", "F guide: the results, each with its folder dimmed");
    vim("gg");
    vim("cc");
    std::thread::sleep(Duration::from_millis(300));
    let found = clipboard_text();
    t.check(found.ends_with("guide.md") && std::path::Path::new(&found).is_file(), &format!("a result is the real file ({found})"));
    vim("gf");
    std::thread::sleep(Duration::from_millis(600));
    vim("cf");
    std::thread::sleep(Duration::from_millis(300));
    t.check(clipboard_text() == "guide.md" && !win::title(h).starts_with('"'), &format!("gf goes to its folder, the cursor on it ({})", win::title(h)));
    vim("H");
    std::thread::sleep(Duration::from_millis(600));
    t.check(win::title(h).starts_with("\"guide\" in"), "H comes back to the results");
    vim("h");
    std::thread::sleep(Duration::from_millis(600));
    t.check(win::title(h).starts_with("tree"), &format!("h goes to the searched folder ({})", win::title(h)));

    t.section("Create, rename");
    vim("a");
    type_text("new-folder\\");
    tap_vk(0x0D);
    t.check(poll(20_000, || tree.join("new-folder").is_dir()), "a + name\\ creates a folder");
    std::thread::sleep(Duration::from_millis(600));
    vim("r");
    chord_vk(&[LCTRL], 0x41);
    type_text("renamed");
    tap_vk(0x0D);
    t.check(poll(20_000, || tree.join("renamed").is_dir() && !tree.join("new-folder").exists()), "r renames it");

    t.section("Clipboard, paste");
    files_go("readme");
    vim("y");
    std::thread::sleep(Duration::from_millis(400));
    t.check(clipboard_has_files(), "y puts the file on the clipboard as files (Explorer can paste it)");
    shot(&mut t, "yanked.png", "y: the copied file is marked");
    files_go("renamed");
    vim("l");
    std::thread::sleep(Duration::from_millis(400));
    vim("p");
    t.check(poll(20_000, || tree.join("renamed").join("readme.md").is_file()), "p pastes the copy");
    vim("p");
    t.check(poll(20_000, || tree.join("renamed").join("readme - Copy.md").is_file()), "a second p makes \"readme - Copy.md\"");
    shot(&mut t, "pasted.png", "Two pastes into the folder");
    vim("u");
    t.check(poll(20_000, || !tree.join("renamed").join("readme - Copy.md").exists()), "u undoes the last paste");
    vim("h");

    t.section("Recycle Bin and undo");
    files_go("report");
    vim("d");
    std::thread::sleep(Duration::from_millis(500));
    t.check(tree.join("report.pdf").is_file(), "a single d does nothing");
    vim("dd");
    std::thread::sleep(Duration::from_millis(500));
    t.check(tree.join("report.pdf").is_file(), "dd only asks first");
    vim("n");
    std::thread::sleep(Duration::from_millis(400));
    t.check(tree.join("report.pdf").is_file(), "n keeps the file");
    vim("ddy");
    t.check(poll(20_000, || !tree.join("report.pdf").exists()), "dd, y moves the file to the Recycle Bin");
    vim("u");
    t.check(poll(20_000, || tree.join("report.pdf").is_file()), "u restores it from the Recycle Bin");

    t.section("Permanent delete");
    files_go("renamed");
    vim("D");
    shot(&mut t, "confirm.png", "D asks before deleting permanently");
    t.check(tree.join("renamed").exists(), "nothing is deleted before the answer");
    vim("y");
    t.check(poll(20_000, || !tree.join("renamed").exists()), "y deletes it");

    t.section("Visual mode, tabs, help");
    vim("gg");
    vim("vjj");
    shot(&mut t, "visual.png", "v + jj: a visual selection");
    tap_vk(0x1B);
    vim("t");
    vim("l");
    shot(&mut t, "tabs.png", "t: a second tab");
    vim("q");
    std::thread::sleep(Duration::from_millis(300));
    vim(".");
    shot(&mut t, "hidden.png", "Hidden files shown (none here) and the sort/hidden marks in the status line");
    vim(".");
    vim("?");
    shot(&mut t, "help.png", "? lists every key");
    tap_vk(0x1B);
    vim(":");
    type_text("sort size rev");
    shot(&mut t, "command.png", ": the command line");
    tap_vk(0x0D);
    std::thread::sleep(Duration::from_millis(400));
    shot(&mut t, "sorted.png", ":sort size rev");

    t.section("Drag and drop into Explorer");
    let src = out.join("drag-src");
    let drop = out.join("drop");
    std::fs::create_dir_all(&src).unwrap();
    std::fs::create_dir_all(&drop).unwrap();
    std::fs::write(src.join("a-stays.txt"), "stays\n").unwrap();
    std::fs::write(src.join("drag-me.txt"), "dragged\n").unwrap();
    vim(":");
    type_text(&format!("cd {}", src.display()));
    tap_vk(0x0D);
    std::thread::sleep(Duration::from_millis(600));
    // the selection made earlier (in another folder) would be what `cf` copies: clear it
    tap_vk(0x1B);
    tap_vk(0x1B);
    std::thread::sleep(Duration::from_millis(200));
    let _ = std::process::Command::new("explorer.exe").arg(&drop).spawn();
    let explorer = poll(10_000, || explorer_on("drop").is_some()).then(|| explorer_on("drop")).flatten();
    t.check(explorer.is_some(), "Explorer opened the drop folder");
    if let (Some(ex), Some(fr)) = (explorer, win::frame_rect(h)) {
        // Explorer to the right of tessel-files, on the same monitor
        let ex_x = fr.right() + (30.0 * s) as i32;
        let ex_w = (pm.rect.right() - ex_x - (20.0 * s) as i32).min((800.0 * s) as i32);
        unsafe {
            let _ = SetWindowPos(win::hwnd(ex), None, ex_x, fr.y, ex_w, fr.h, SWP_NOZORDER | SWP_NOACTIVATE);
        }
        std::thread::sleep(Duration::from_millis(800));
        win::focus(h);
        std::thread::sleep(Duration::from_millis(400));
        // find drag-me.txt on screen: click down the current column until `cf` copies its name
        let x = fr.x + (fr.w as f32 * 0.3) as i32;
        let mut row_y = None;
        let mut seen: Vec<String> = vec![];
        let mut y = fr.y + (40.0 * s) as i32;
        while y < fr.y + (300.0 * s) as i32 && row_y.is_none() {
            click(x, y);
            std::thread::sleep(Duration::from_millis(120));
            vim("cf");
            let got = clipboard_text();
            if got == "drag-me.txt" {
                row_y = Some(y);
            }
            if seen.last() != Some(&got) {
                seen.push(got);
            }
            y += (8.0 * s) as i32;
        }
        t.check(row_y.is_some(), &format!("found the drag-me.txt row on screen (the cursor went over {seen:?})"));
        if row_y.is_none() {
            screenshot_region(&out.join("drag-probe.png"), fr.x, fr.y, fr.w, fr.h, 1);
            let _ = writeln!(t.report, "\nWhere the rows were looked for:\n\n![](drag-probe.png)");
        }
        if let (Some(y), Some(er)) = (row_y, win::frame_rect(ex)) {
            mouse_to(x, y);
            std::thread::sleep(Duration::from_millis(150));
            mouse(MOUSEEVENTF_LEFTDOWN);
            std::thread::sleep(Duration::from_millis(80));
            // past the system drag threshold, then across to Explorer's file list
            let (tx, ty) = (er.x + er.w / 2, er.y + er.h / 2);
            for i in 1..=24 {
                mouse_to(x + (tx - x) * i / 24, y + (ty - y) * i / 24);
                std::thread::sleep(Duration::from_millis(40));
            }
            std::thread::sleep(Duration::from_millis(600));
            let png = "drag.png";
            screenshot_region(&out.join(png), fr.x, fr.y, er.right() - fr.x, fr.h, 1);
            let _ = writeln!(t.report, "\nDragging drag-me.txt over Explorer:\n\n![]({png})");
            mouse(MOUSEEVENTF_LEFTUP);
            t.check(poll(6000, || drop.join("drag-me.txt").is_file()), "a file dragged out of tessel-files lands in Explorer");
            t.check(src.join("a-stays.txt").is_file(), "only the dragged file went");
            std::thread::sleep(Duration::from_millis(500));
        }
        unsafe {
            let _ = PostMessageW(Some(win::hwnd(ex)), WM_CLOSE, WPARAM(0), LPARAM(0));
        }
        std::thread::sleep(Duration::from_millis(500));
        win::focus(h);
        std::thread::sleep(Duration::from_millis(300));
    }

    vim("Q");
    KEYS_FOR.store(0, Ordering::SeqCst);
    t.check(poll(4000, || child.try_wait().ok().flatten().is_some()), "Q quits");
    if child.try_wait().ok().flatten().is_none() {
        let _ = child.kill();
    }
    let _ = child.wait();
    release_all();
    let log = log_tail("tessel-files.log");
    let run = log.rfind("===== start tessel-files").map(|i| &log[i..]).unwrap_or(&log);
    let bad: Vec<&str> = run.lines().filter(|l| l.contains("ERROR") || l.contains("WARN")).collect();
    t.check(bad.is_empty(), &format!("no warnings in tessel-files.log ({bad:?})"));
    std::fs::write(out.join("report.md"), &t.report).unwrap();
    println!("Done: {} failures. Report and screenshots: {}", t.fails, out.display());
}
