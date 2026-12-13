//! Модуль gpu: NVIDIA через nvml.dll (лише якщо драйвер його поставив; інакше модуль схований).
//! Бібліотека вантажиться динамічно з System32 або з NVSMI — жодної залежності при збиранні.

use std::ffi::c_void;
use std::sync::Arc;
use std::time::Duration;

use windows::Win32::Foundation::{FreeLibrary, HMODULE};
use windows::Win32::System::LibraryLoader::*;
use windows::core::{PCSTR, s, w};

use super::{Ctl, GpuInfo};
use crate::log;

type Device = *mut c_void;

#[repr(C)]
#[derive(Default)]
struct Util {
    gpu: u32,
    memory: u32,
}

#[repr(C)]
#[derive(Default)]
struct Mem {
    total: u64,
    free: u64,
    used: u64,
}

type FnInit = unsafe extern "C" fn() -> i32;
type FnHandle = unsafe extern "C" fn(u32, *mut Device) -> i32;
type FnUtil = unsafe extern "C" fn(Device, *mut Util) -> i32;
type FnTemp = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;
type FnMem = unsafe extern "C" fn(Device, *mut Mem) -> i32;
type FnName = unsafe extern "C" fn(Device, *mut u8, u32) -> i32;

struct Nvml {
    lib: HMODULE,
    shutdown: FnInit,
    util: FnUtil,
    temp: FnTemp,
    mem: FnMem,
    name: FnName,
    handle: FnHandle,
}

unsafe fn sym<T>(lib: HMODULE, name: PCSTR) -> Option<T> {
    unsafe {
        let p = GetProcAddress(lib, name)?;
        Some(std::mem::transmute_copy(&p))
    }
}

impl Nvml {
    fn load() -> Option<Nvml> {
        unsafe {
            let lib = LoadLibraryExW(w!("nvml.dll"), None, LOAD_LIBRARY_SEARCH_SYSTEM32)
                .or_else(|_| LoadLibraryW(w!(r"C:\Program Files\NVIDIA Corporation\NVSMI\nvml.dll")))
                .ok()?;
            let syms = || -> Option<(FnInit, Nvml)> {
                Some((
                    sym(lib, s!("nvmlInit_v2"))?,
                    Nvml {
                        lib,
                        shutdown: sym(lib, s!("nvmlShutdown"))?,
                        util: sym(lib, s!("nvmlDeviceGetUtilizationRates"))?,
                        temp: sym(lib, s!("nvmlDeviceGetTemperature"))?,
                        mem: sym(lib, s!("nvmlDeviceGetMemoryInfo"))?,
                        name: sym(lib, s!("nvmlDeviceGetName"))?,
                        handle: sym(lib, s!("nvmlDeviceGetHandleByIndex_v2"))?,
                    },
                ))
            };
            match syms() {
                Some((init, n)) if init() == 0 => Some(n),
                Some((_, n)) => {
                    // без nvmlShutdown: ініціалізація не вдалась
                    let _ = FreeLibrary(n.lib);
                    std::mem::forget(n);
                    None
                }
                None => {
                    let _ = FreeLibrary(lib);
                    None
                }
            }
        }
    }

    fn read(&self, dev: u32) -> Option<GpuInfo> {
        unsafe {
            let mut d: Device = std::ptr::null_mut();
            if (self.handle)(dev, &mut d) != 0 {
                return None;
            }
            let mut u = Util::default();
            if (self.util)(d, &mut u) != 0 {
                return None;
            }
            let mut t = 0u32;
            let _ = (self.temp)(d, 0, &mut t);
            let mut m = Mem::default();
            let _ = (self.mem)(d, &mut m);
            let mut buf = [0u8; 96];
            let name = if (self.name)(d, buf.as_mut_ptr(), buf.len() as u32) == 0 {
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                String::from_utf8_lossy(&buf[..end]).into_owned()
            } else {
                String::new()
            };
            Some(GpuInfo { name, util: u.gpu, mem_util: u.memory, temp: t, mem_used: m.used, mem_total: m.total })
        }
    }
}

impl Drop for Nvml {
    fn drop(&mut self) {
        unsafe {
            (self.shutdown)();
            let _ = FreeLibrary(self.lib);
        }
    }
}

pub fn worker(ctl: Arc<Ctl>, dev: u32, interval: Duration) {
    let Some(nv) = Nvml::load() else {
        log::info("бар: gpu: nvml.dll не знайдено (немає NVIDIA?) — модуль схований");
        return;
    };
    let mut warned = false;
    loop {
        let info = nv.read(dev);
        if info.is_none() && !warned {
            log::warn(format!("бар: gpu: пристрій {dev} не відповідає"));
            warned = true;
        }
        if ctl.stopped() {
            break;
        }
        super::update(move |s| {
            let old = s.gpu.get(&dev);
            if old == info.as_ref() {
                return false;
            }
            match info {
                Some(i) => s.gpu.insert(dev, i),
                None => s.gpu.remove(&dev),
            };
            true
        });
        if !ctl.wait(interval) {
            break;
        }
    }
}
