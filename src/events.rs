//! Потік подій: WinEvent-хуки (поза процесом) + приховане вікно для широкомовних
//! повідомлень (WM_DISPLAYCHANGE, TaskbarCreated, пробудження). Колбеки лише фільтрують
//! і пересилають у канал — уся логіка в потоці стану.

use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use windows::Win32::Foundation::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::msg::{Msg, send, send_later};
use crate::taskbar;
use crate::win::{self, val};

static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static THREAD: AtomicU32 = AtomicU32::new(0);

const OBJID_WINDOW: i32 = 0;
const CHILDID_SELF: i32 = 0;
const SPI_SETWORKAREA: usize = 0x002F;
const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

unsafe extern "system" fn on_event(_: HWINEVENTHOOK, ev: u32, h: HWND, id_obj: i32, id_child: i32, _: u32, _: u32) {
    if id_obj != OBJID_WINDOW || id_child != CHILDID_SELF || h.is_invalid() {
        return;
    }
    let hv = val(h);
    match ev {
        EVENT_OBJECT_SHOW => {
            if taskbar::KEEP_HIDDEN.load(Ordering::Relaxed) && taskbar::is_taskbar_class(&win::class(hv)) {
                taskbar::hide_windows();
                return;
            }
            if win::root(hv) == hv {
                send(Msg::Shown(hv));
            }
        }
        EVENT_OBJECT_UNCLOAKED => {
            if win::root(hv) == hv {
                send(Msg::Shown(hv));
            }
        }
        EVENT_OBJECT_DESTROY => send(Msg::Destroyed(hv)),
        EVENT_OBJECT_HIDE => send(Msg::Hidden(hv)),
        EVENT_SYSTEM_FOREGROUND => send(Msg::Foreground(hv)),
        EVENT_SYSTEM_MINIMIZESTART => send(Msg::MinimizeStart(hv)),
        EVENT_SYSTEM_MINIMIZEEND => send(Msg::MinimizeEnd(hv)),
        EVENT_SYSTEM_MOVESIZEEND => send(Msg::MoveSizeEnd(hv)),
        _ => {}
    }
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let tc = TASKBAR_CREATED.load(Ordering::Relaxed);
    if tc != 0 && m == tc {
        // Explorer щойно перезапустився: дати йому піднятись.
        send_later(Duration::from_millis(1500), Msg::TaskbarCreated);
        return LRESULT(0);
    }
    match m {
        WM_DISPLAYCHANGE => send_later(Duration::from_millis(600), Msg::DisplayChanged),
        WM_SETTINGCHANGE if wp.0 == SPI_SETWORKAREA => send_later(Duration::from_millis(300), Msg::DisplayChanged),
        WM_POWERBROADCAST if wp.0 == PBT_APMRESUMEAUTOMATIC => send_later(Duration::from_secs(2), Msg::DisplayChanged),
        WM_ENDSESSION if wp.0 != 0 => send(Msg::Shutdown),
        // `taskkill /im tessel.exe` (без /f) шле WM_CLOSE — завершуємось штатно
        WM_CLOSE => {
            send(Msg::Shutdown);
            return LRESULT(0);
        }
        _ => {}
    }
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

/// Запускає потік подій. Повертається одразу.
pub fn start() {
    std::thread::Builder::new()
        .name("events".into())
        .spawn(|| unsafe {
            THREAD.store(GetCurrentThreadId(), Ordering::SeqCst);
            let tc = RegisterWindowMessageW(w!("TaskbarCreated"));
            TASKBAR_CREATED.store(tc, Ordering::SeqCst);

            let hinst = GetModuleHandleW(PCWSTR::null()).map(|m| HINSTANCE(m.0)).unwrap_or_default();
            let class = w!("TesselEvents");
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(wndproc),
                hInstance: hinst,
                lpszClassName: class,
                ..Default::default()
            };
            RegisterClassExW(&wc);
            // Звичайне верхньорівневе (не message-only) вікно: широкомовні повідомлення
            // приходять лише таким. Ніколи не показується.
            let hwnd = CreateWindowExW(
                WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class,
                w!("tessel events"),
                WS_POPUP,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst),
                None,
            );
            if hwnd.is_err() {
                crate::log::error("не вдалося створити вікно подій");
            }
            crate::osd::init(hinst);
            // Дозволити TaskbarCreated з Explorer, навіть якщо ядро з правами адміністратора (UIPI).
            if let Ok(h) = hwnd {
                let _ = ChangeWindowMessageFilterEx(h, tc, MSGFLT_ALLOW, None);
                // stop.cmd без прав адміністратора теж має могти штатно зупинити ядро
                let _ = ChangeWindowMessageFilterEx(h, WM_CLOSE, MSGFLT_ALLOW, None);
            }

            let events = [
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_HIDE,
                EVENT_OBJECT_DESTROY,
                EVENT_OBJECT_UNCLOAKED,
                EVENT_SYSTEM_FOREGROUND,
                EVENT_SYSTEM_MINIMIZESTART,
                EVENT_SYSTEM_MINIMIZEEND,
                EVENT_SYSTEM_MOVESIZEEND,
            ];
            let mut hooks = vec![];
            for e in events {
                let hk =
                    SetWinEventHook(e, e, None, Some(on_event), 0, 0, WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS);
                if hk.is_invalid() {
                    crate::log::error(format!("SetWinEventHook({e:#x}) не вдався"));
                }
                hooks.push(hk);
            }
            crate::log::info("потік подій запущено");

            let mut msg = MSG::default();
            while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
            for hk in hooks {
                let _ = UnhookWinEvent(hk);
            }
        })
        .expect("потік подій");
}

pub fn stop() {
    let tid = THREAD.load(Ordering::SeqCst);
    if tid != 0 {
        unsafe {
            let _ = PostThreadMessageW(tid, WM_QUIT, WPARAM(0), LPARAM(0));
        }
    }
}
