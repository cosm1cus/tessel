//! Monitors: rectangles, work area, DPI, stable identifier.

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::*;
use windows::core::BOOL;

use crate::geom::Rect;
use crate::win::rect_of;

#[derive(Debug, Clone)]
pub struct MonitorInfo {
    /// Device name (\\.\DISPLAY1). Windows may give it to another monitor after a reconnect.
    pub device: String,
    /// The monitor's model from its EDID ("DELL U2720Q"); empty if it reports none.
    pub name: String,
    /// What identifies this very monitor across reconnects: the monitor's device path (its EDID
    /// maker and product, and the port), or `device` if Windows does not report one.
    pub id: String,
    pub rect: Rect,
    pub work: Rect,
    pub primary: bool,
    /// Scale: 96 = 100%, 120 = 125%.
    pub dpi: u32,
}

impl MonitorInfo {
    /// Converts "pixels at 100%" into this monitor's physical pixels.
    pub fn scale(&self, px: i32) -> i32 {
        (px as i64 * self.dpi as i64 / 96) as i32
    }
}

/// All monitors: the primary first, then left to right.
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
                let device = String::from_utf16_lossy(&mi.szDevice[..end]);
                v.push(MonitorInfo {
                    name: String::new(),
                    id: device.clone(),
                    device,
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
    let models = models(&v);
    for m in &mut v {
        if let Some((name, path)) = models.iter().find(|(d, _, _)| *d == m.device).map(|(_, n, p)| (n, p)) {
            m.name = name.clone();
            if !path.is_empty() {
                m.id = path.clone();
            }
        }
    }
    v
}

/// (GDI device, model name, monitor device path) of the active displays, from the display
/// configuration. Asked again only when the set of monitors changes (opening a popup enumerates them).
fn models(mons: &[MonitorInfo]) -> Vec<(String, String, String)> {
    use std::sync::Mutex;
    type Cache = (Vec<(String, Rect)>, Vec<(String, String, String)>);
    static CACHE: Mutex<Option<Cache>> = Mutex::new(None);
    let key: Vec<(String, Rect)> = mons.iter().map(|m| (m.device.clone(), m.rect)).collect();
    let mut c = CACHE.lock().unwrap();
    if let Some((k, v)) = c.as_ref()
        && *k == key
    {
        return v.clone();
    }
    let v = query_models();
    *c = Some((key, v.clone()));
    v
}

fn query_models() -> Vec<(String, String, String)> {
    use windows::Win32::Devices::Display::*;
    let wstr = |w: &[u16]| {
        let end = w.iter().position(|&c| c == 0).unwrap_or(w.len());
        String::from_utf16_lossy(&w[..end])
    };
    let mut out = vec![];
    unsafe {
        let (mut np, mut nm) = (0u32, 0u32);
        if GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &mut np, &mut nm) != ERROR_SUCCESS {
            return out;
        }
        let mut paths = vec![DISPLAYCONFIG_PATH_INFO::default(); np as usize];
        let mut modes = vec![DISPLAYCONFIG_MODE_INFO::default(); nm as usize];
        if QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &mut np, paths.as_mut_ptr(), &mut nm, modes.as_mut_ptr(), None)
            != ERROR_SUCCESS
        {
            return out;
        }
        paths.truncate(np as usize);
        for p in &paths {
            let mut src = DISPLAYCONFIG_SOURCE_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_SOURCE_DEVICE_NAME>() as u32,
                    adapterId: p.sourceInfo.adapterId,
                    id: p.sourceInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut src.header) != 0 {
                continue;
            }
            let mut tgt = DISPLAYCONFIG_TARGET_DEVICE_NAME {
                header: DISPLAYCONFIG_DEVICE_INFO_HEADER {
                    r#type: DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME,
                    size: std::mem::size_of::<DISPLAYCONFIG_TARGET_DEVICE_NAME>() as u32,
                    adapterId: p.targetInfo.adapterId,
                    id: p.targetInfo.id,
                },
                ..Default::default()
            };
            if DisplayConfigGetDeviceInfo(&mut tgt.header) != 0 {
                continue;
            }
            out.push((wstr(&src.viewGdiDeviceName), wstr(&tgt.monitorFriendlyDeviceName), wstr(&tgt.monitorDevicePath)));
        }
    }
    out
}

/// Whether a monitor spec from the config matches this monitor by name: the model ("DELL U2720Q",
/// "u2720"), or the device ("DISPLAY2"). Case-insensitive, a part is enough.
pub fn name_matches(spec: &str, m: &MonitorInfo) -> bool {
    let s = spec.trim().to_lowercase();
    !s.is_empty() && (m.device.to_lowercase().contains(&s) || m.name.to_lowercase().contains(&s))
}
