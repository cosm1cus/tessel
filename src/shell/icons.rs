//! Window and app icons. Taken from the Windows shell at the required size
//! (IShellItemImageFactory), for UWP — by AppUserModelID. Ask for the size in real pixels the icon is
//! drawn at: Windows picks the icon made for it, and that is sharper than a larger one made smaller.

use std::collections::HashMap;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::DeleteObject;
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows::Win32::Storage::EnhancedStorage::PKEY_AppUserModel_ID;
use windows::Win32::System::Com::StructuredStorage::PropVariantToStringAlloc;
use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::Shell::PropertiesSystem::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, PWSTR};

use super::gfx::{self, Gfx};
use crate::win::{hwnd, wide};

#[derive(Default)]
pub struct Icons {
    cache: HashMap<(String, i32), Option<IWICBitmapSource>>,
}

impl Icons {
    /// Icon by file path or "shell:AppsFolder\<AUMID>".
    pub fn for_path(&mut self, g: &Gfx, path: &str, size: i32) -> Option<IWICBitmapSource> {
        let key = (path.to_lowercase(), size);
        if let Some(v) = self.cache.get(&key) {
            return v.clone();
        }
        let v = shell_image(g, path, size);
        self.cache.insert(key, v.clone());
        v
    }

    /// Window icon: the app's first (exe or UWP), then the window's own icon.
    pub fn for_window(&mut self, g: &Gfx, h: isize, size: i32) -> Option<IWICBitmapSource> {
        if let Some(id) = app_id(h).filter(|id| !id.contains('\\') && id.contains('!'))
            && let Some(i) = self.for_path(g, &format!("shell:AppsFolder\\{id}"), size) {
                return Some(i);
            }
        if let Some(p) = process_path(h)
            && !p.to_lowercase().ends_with("applicationframehost.exe")
            && let Some(i) = self.for_path(g, &p, size)
        {
            return Some(i);
        }
        let key = (format!("hwnd:{h}"), size);
        if let Some(v) = self.cache.get(&key) {
            return v.clone();
        }
        let v = window_icon(h).and_then(|i| gfx::wic_from_hicon(g, i));
        self.cache.insert(key, v.clone());
        v
    }

    /// Drop icons of closed windows.
    pub fn forget_window(&mut self, h: isize) {
        self.cache.retain(|(k, _), _| k != &format!("hwnd:{h}"));
    }
}

fn shell_image(g: &Gfx, path: &str, size: i32) -> Option<IWICBitmapSource> {
    unsafe {
        let p = wide(path);
        let item: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(p.as_ptr()), None).ok()?;
        let bmp = item.GetImage(SIZE { cx: size, cy: size }, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK).ok()?;
        let r = gfx::wic_from_hbitmap(g, bmp);
        let _ = DeleteObject(bmp.into());
        r
    }
}

fn window_icon(h: isize) -> Option<HICON> {
    unsafe {
        let mut r = 0usize;
        for kind in [ICON_BIG, ICON_SMALL2, ICON_SMALL] {
            let ok = SendMessageTimeoutW(
                hwnd(h),
                WM_GETICON,
                WPARAM(kind as usize),
                LPARAM(0),
                SMTO_ABORTIFHUNG | SMTO_BLOCK,
                50,
                Some(&mut r),
            );
            if ok.0 != 0 && r != 0 {
                return Some(HICON(r as _));
            }
        }
        let c = GetClassLongPtrW(hwnd(h), GCLP_HICON);
        (c != 0).then_some(HICON(c as _))
    }
}

/// AppUserModelID of a window (UWP apps have one, as do apps that set it themselves).
pub fn app_id(h: isize) -> Option<String> {
    unsafe {
        let store: IPropertyStore = SHGetPropertyStoreForWindow(hwnd(h)).ok()?;
        let v = store.GetValue(&PKEY_AppUserModel_ID).ok()?;
        let s: PWSTR = PropVariantToStringAlloc(&v).ok()?;
        let out = s.to_string().ok();
        CoTaskMemFree(Some(s.0 as _));
        out.filter(|s| !s.is_empty())
    }
}

/// Full exe path of the window's process.
pub fn process_path(h: isize) -> Option<String> {
    unsafe {
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd(h), Some(&mut pid));
        let p = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = [0u16; 1024];
        let mut n = buf.len() as u32;
        let r = QueryFullProcessImageNameW(p, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &mut n);
        let _ = CloseHandle(p);
        r.ok()?;
        Some(String::from_utf16_lossy(&buf[..n as usize]))
    }
}
