//! gpu module: NVIDIA via nvml.dll (only if the driver installed it; otherwise the module is hidden).
//! The library is loaded dynamically from System32 or NVSMI — no build-time dependency.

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
type FnU32 = unsafe extern "C" fn(Device, *mut u32) -> i32;
type FnClock = unsafe extern "C" fn(Device, u32, *mut u32) -> i32;
type FnDriver = unsafe extern "C" fn(*mut u8, u32) -> i32;

const CLOCK_GRAPHICS: u32 = 0;
const CLOCK_MEM: u32 = 2;

struct Nvml {
    lib: HMODULE,
    shutdown: FnInit,
    util: FnUtil,
    temp: FnTemp,
    mem: FnMem,
    name: FnName,
    handle: FnHandle,
    // not every card or driver has these: the popup shows what there is
    power: Option<FnU32>,
    power_limit: Option<FnU32>,
    fan: Option<FnU32>,
    clock: Option<FnClock>,
    driver: Option<FnDriver>,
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
                        power: sym(lib, s!("nvmlDeviceGetPowerUsage")),
                        power_limit: sym(lib, s!("nvmlDeviceGetEnforcedPowerLimit")),
                        fan: sym(lib, s!("nvmlDeviceGetFanSpeed")),
                        clock: sym(lib, s!("nvmlDeviceGetClockInfo")),
                        driver: sym(lib, s!("nvmlSystemGetDriverVersion")),
                    },
                ))
            };
            match syms() {
                Some((init, n)) if init() == 0 => Some(n),
                Some((_, n)) => {
                    // no nvmlShutdown: initialization failed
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
            let text = |f: &dyn Fn(*mut u8, u32) -> i32| {
                let mut buf = [0u8; 96];
                if f(buf.as_mut_ptr(), buf.len() as u32) != 0 {
                    return String::new();
                }
                let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                String::from_utf8_lossy(&buf[..end]).into_owned()
            };
            let name = text(&|p, n| (self.name)(d, p, n));
            let driver = self.driver.map(|f| text(&|p, n| f(p, n))).unwrap_or_default();
            let get = |f: Option<FnU32>| {
                let mut v = 0u32;
                f.filter(|f| f(d, &mut v) == 0).map(|_| v)
            };
            let clock = |kind: u32| {
                let mut v = 0u32;
                self.clock.filter(|f| f(d, kind, &mut v) == 0).map(|_| v).unwrap_or(0)
            };
            Some(GpuInfo {
                name,
                util: u.gpu,
                mem_util: u.memory,
                temp: t,
                mem_used: m.used,
                mem_total: m.total,
                // milliwatts
                power: get(self.power).map(|mw| (mw + 500) / 1000).unwrap_or(0),
                power_limit: get(self.power_limit).map(|mw| (mw + 500) / 1000).unwrap_or(0),
                clock: clock(CLOCK_GRAPHICS),
                mem_clock: clock(CLOCK_MEM),
                fan: get(self.fan),
                driver,
            })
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
        log::info("bar: gpu: nvml.dll not found (no NVIDIA?) — module hidden");
        return;
    };
    let mut warned = false;
    loop {
        let info = nv.read(dev);
        if info.is_none() && !warned {
            log::warn(format!("bar: gpu: device {dev} is not responding"));
            warned = true;
        }
        if ctl.stopped() {
            break;
        }
        let util = info.as_ref().map(|i| i.util as f32);
        super::update(move |s| {
            // the history changes nothing on the bar, so it does not count as a change
            let h = s.gpu_hist.entry(dev).or_default();
            h.every_s = interval.as_secs_f32();
            if let Some(u) = util {
                h.util.push_back(u);
                while h.util.len() > crate::shell::sysinfo::HISTORY {
                    h.util.pop_front();
                }
            }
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
