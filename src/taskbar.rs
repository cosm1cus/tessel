//! Таскбар Windows (тест 2): ховаємо лише разом з автоприховуванням,
//! інакше 60 px внизу лишаються зарезервованими. Explorer іноді показує його знову —
//! сторож на EVENT_OBJECT_SHOW (у потоці подій) ховає назад.

use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::PCWSTR;

use crate::win::{val, wide};

const ABS_AUTOHIDE: u32 = 1;

/// Чи має сторож ховати таскбар (вмикає ядро).
pub static KEEP_HIDDEN: AtomicBool = AtomicBool::new(false);

pub fn is_taskbar_class(class: &str) -> bool {
    class == "Shell_TrayWnd" || class == "Shell_SecondaryTrayWnd"
}

pub fn taskbar_windows() -> Vec<HWND> {
    let mut out = vec![];
    for class in ["Shell_TrayWnd", "Shell_SecondaryTrayWnd"] {
        let cls = wide(class);
        let mut after: Option<HWND> = None;
        unsafe {
            loop {
                match FindWindowExW(None, after, PCWSTR(cls.as_ptr()), PCWSTR::null()) {
                    Ok(h) if !h.is_invalid() => {
                        out.push(h);
                        after = Some(h);
                    }
                    _ => break,
                }
            }
        }
    }
    out
}

/// Справжній таскбар Explorer (а не чийсь перехоплювач трею з тим самим класом).
pub fn explorer_tray() -> Option<HWND> {
    taskbar_windows().into_iter().find(|h| {
        crate::win::class(val(*h)) == "Shell_TrayWnd"
            && crate::win::exe_of_pid(crate::win::pid(val(*h))).eq_ignore_ascii_case("explorer.exe")
    })
}

pub fn autohide_state() -> u32 {
    let mut abd = APPBARDATA { cbSize: std::mem::size_of::<APPBARDATA>() as u32, ..Default::default() };
    unsafe { SHAppBarMessage(ABM_GETSTATE, &mut abd) as u32 }
}

pub fn set_autohide_state(state: u32) {
    let mut abd = APPBARDATA {
        cbSize: std::mem::size_of::<APPBARDATA>() as u32,
        hWnd: explorer_tray().unwrap_or_default(),
        lParam: LPARAM(state as isize),
        ..Default::default()
    };
    unsafe { SHAppBarMessage(ABM_SETSTATE, &mut abd) };
}

/// Ховає всі таскбари. Повертає початковий стан автоприховування.
pub fn hide() -> u32 {
    let orig = autohide_state();
    if orig & ABS_AUTOHIDE == 0 {
        set_autohide_state(orig | ABS_AUTOHIDE);
    }
    KEEP_HIDDEN.store(true, Ordering::SeqCst);
    hide_windows();
    orig
}

/// Ховає вікна таскбару (без зміни автоприховування) — для сторожа.
pub fn hide_windows() {
    for h in taskbar_windows() {
        unsafe {
            if IsWindowVisible(h).as_bool() {
                let _ = ShowWindow(h, SW_HIDE);
            }
        }
    }
}

/// Повертає таскбар і початковий стан автоприховування.
pub fn restore(orig: Option<u32>) {
    KEEP_HIDDEN.store(false, Ordering::SeqCst);
    set_autohide_state(orig.unwrap_or(0));
    for h in taskbar_windows() {
        unsafe {
            let _ = ShowWindow(h, SW_SHOWNA);
        }
    }
}
