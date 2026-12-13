//! Ховання вікон через недокументований IApplicationView::SetCloak (як komorebi/GlazeWM).
//! Перевірено тестами 1, 3, 7: працює для чужих вікон, переживає перезапуск Провідника,
//! мініатюри DWM для схованих вікон лишаються живими.
//!
//! Шлях: CLSID_ImmersiveShell → IServiceProvider::QueryService(IApplicationViewCollection)
//! → GetViewForHwnd → IApplicationView::SetCloak(1, 2|0). Методи викликаємо за індексами vtable.
//! Потік, що викликає, має бути COM-ініціалізований.

use std::ffi::c_void;

use windows::Win32::System::Com::*;
use windows::core::{GUID, HRESULT, IUnknown, Interface};

use crate::win::hwnd;

const CLSID_IMMERSIVE_SHELL: GUID = GUID::from_u128(0xC2F03A33_21F5_47FA_B4BB_156362A2F239);
const IID_SERVICE_PROVIDER: GUID = GUID::from_u128(0x6D5140C1_7436_11CE_8034_00AA006009FA);
const IID_APP_VIEW_COLLECTION: GUID = GUID::from_u128(0x1841C6D7_4F9D_42C0_AF41_8747538F10E5);

type QueryServiceFn = unsafe extern "system" fn(*mut c_void, *const GUID, *const GUID, *mut *mut c_void) -> HRESULT;
type GetViewForHwndFn =
    unsafe extern "system" fn(*mut c_void, windows::Win32::Foundation::HWND, *mut *mut c_void) -> HRESULT;
type SetCloakFn = unsafe extern "system" fn(*mut c_void, u32, i32) -> HRESULT;
type ReleaseFn = unsafe extern "system" fn(*mut c_void) -> u32;

unsafe fn vfn(obj: *mut c_void, idx: usize) -> usize {
    unsafe {
        let vtbl = *(obj as *const *const usize);
        *vtbl.add(idx)
    }
}

unsafe fn release(obj: *mut c_void) {
    unsafe {
        if !obj.is_null() {
            let f: ReleaseFn = std::mem::transmute(vfn(obj, 2));
            f(obj);
        }
    }
}

/// Тримає IApplicationViewCollection між викликами; при помилці створює заново
/// (після перезапуску Провідника старий об'єкт мертвий).
pub struct Cloaker {
    coll: *mut c_void,
}

// Об'єкт використовується лише з потоку, що його створив (потік стану).
unsafe impl Send for Cloaker {}

impl Default for Cloaker {
    fn default() -> Self {
        Cloaker::new()
    }
}

impl Cloaker {
    pub fn new() -> Cloaker {
        Cloaker { coll: std::ptr::null_mut() }
    }

    fn collection(&mut self) -> Result<*mut c_void, String> {
        if !self.coll.is_null() {
            return Ok(self.coll);
        }
        unsafe {
            let unk: IUnknown = CoCreateInstance(&CLSID_IMMERSIVE_SHELL, None, CLSCTX_ALL)
                .map_err(|e| format!("CoCreateInstance(ImmersiveShell): {e}"))?;
            let mut sp: *mut c_void = std::ptr::null_mut();
            let hr = unk.query(&IID_SERVICE_PROVIDER, &mut sp);
            if hr.is_err() || sp.is_null() {
                return Err(format!("IServiceProvider: {hr:?}"));
            }
            let qs: QueryServiceFn = std::mem::transmute(vfn(sp, 3));
            let mut coll: *mut c_void = std::ptr::null_mut();
            let hr = qs(sp, &IID_APP_VIEW_COLLECTION, &IID_APP_VIEW_COLLECTION, &mut coll);
            release(sp);
            if hr.is_err() || coll.is_null() {
                return Err(format!("IApplicationViewCollection: {hr:?}"));
            }
            self.coll = coll;
            Ok(coll)
        }
    }

    /// Скидає кешований об'єкт (після TaskbarCreated).
    pub fn reset(&mut self) {
        unsafe { release(self.coll) };
        self.coll = std::ptr::null_mut();
    }

    fn try_set(&mut self, h: isize, cloak: bool) -> Result<(), String> {
        let coll = self.collection()?;
        unsafe {
            let gv: GetViewForHwndFn = std::mem::transmute(vfn(coll, 6));
            let mut view: *mut c_void = std::ptr::null_mut();
            let hr = gv(coll, hwnd(h), &mut view);
            if hr.is_err() || view.is_null() {
                return Err(format!("GetViewForHwnd: {hr:?}"));
            }
            let sc: SetCloakFn = std::mem::transmute(vfn(view, 12));
            let hr = sc(view, 1, if cloak { 2 } else { 0 });
            release(view);
            if hr.is_err() {
                return Err(format!("SetCloak: {hr:?}"));
            }
        }
        Ok(())
    }

    /// cloak = true ховає, false показує. Одна повторна спроба з новим COM-об'єктом.
    pub fn set(&mut self, h: isize, cloak: bool) -> Result<(), String> {
        match self.try_set(h, cloak) {
            Ok(()) => Ok(()),
            Err(_) => {
                self.reset();
                self.try_set(h, cloak)
            }
        }
    }
}

impl Drop for Cloaker {
    fn drop(&mut self) {
        self.reset();
    }
}

/// COM для поточного потоку (MTA: потік стану не крутить чергу повідомлень).
pub fn com_init_mta() {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
}
