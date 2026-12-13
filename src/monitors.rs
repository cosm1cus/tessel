//! Монітори: прямокутники, робоча область, DPI, стабільний ідентифікатор.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::*;
use windows::core::BOOL;

use crate::geom::Rect;
use crate::win::rect_of;

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    /// Ім'я пристрою (\\.\DISPLAY1). Стабільне, поки не міняється конфігурація.
    pub device: String,
    pub rect: Rect,
    pub work: Rect,
    pub primary: bool,
    /// Масштаб: 96 = 100%, 120 = 125%.
    pub dpi: u32,
}

impl MonitorInfo {
    /// Переводить «пікселі при 100%» у фізичні пікселі цього монітора.
    pub fn scale(&self, px: i32) -> i32 {
        (px as i64 * self.dpi as i64 / 96) as i32
    }
}

/// Усі монітори: основний першим, далі зліва направо.
pub fn enumerate() -> Vec<MonitorInfo> {
    unsafe extern "system" fn cb(m: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> BOOL {
        unsafe {
            let v = &mut *(lp.0 as *mut Vec<MonitorInfo>);
            let mut mi = MONITORINFOEXW::default();
            mi.monitorInfo.cbSize = std::mem::size_of::<MONITORINFOEXW>() as u32;
            if GetMonitorInfoW(m, &mut mi as *mut MONITORINFOEXW as *mut MONITORINFO).as_bool() {
                let mut dx = 96u32;
                let mut dy = 96u32;
                let _ = GetDpiForMonitor(m, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
                let end = mi.szDevice.iter().position(|&c| c == 0).unwrap_or(mi.szDevice.len());
                v.push(MonitorInfo {
                    device: String::from_utf16_lossy(&mi.szDevice[..end]),
                    rect: rect_of(&mi.monitorInfo.rcMonitor),
                    work: rect_of(&mi.monitorInfo.rcWork),
                    primary: mi.monitorInfo.dwFlags & 1 != 0,
                    dpi: dx,
                });
            }
        }
        true.into()
    }
    let mut v: Vec<MonitorInfo> = vec![];
    unsafe {
        let _ = EnumDisplayMonitors(None, None, Some(cb), LPARAM(&mut v as *mut _ as isize));
    }
    v.sort_by_key(|m| (!m.primary, m.rect.x, m.rect.y));
    v
}
