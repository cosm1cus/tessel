//! Telemetry for the bar: CPU, memory, network, volume, keyboard layout, battery, time.
//! Everything is polled every 1–2 s and costs microseconds.

use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::Globalization::LCIDToLocaleName;
use windows::Win32::Media::Audio::Endpoints::IAudioEndpointVolume;
use windows::Win32::Media::Audio::*;
use windows::Win32::NetworkManagement::IpHelper::*;
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::System::Com::*;
use windows::Win32::System::Power::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::GetSystemTimes;
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayout;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// 0–100
    pub cpu: u32,
    pub mem: u32,
    /// Memory, bytes: total and available.
    pub mem_total: u64,
    pub mem_avail: u64,
    /// Bytes/s
    pub down: u64,
    pub up: u64,
    pub net: Net,
    /// 0–100, None — no output device
    pub volume: Option<u32>,
    pub muted: bool,
    /// "UK", "EN"…
    pub lang: String,
    /// (percent, charging)
    pub battery: Option<(u32, bool)>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Net {
    #[default]
    None,
    Wired,
    Wifi,
}

/// The last `HISTORY` slow samples (2 s apart): the popups draw them as graphs.
pub const HISTORY: usize = 60;

#[derive(Default)]
pub struct History {
    pub cpu: std::collections::VecDeque<f32>,
    pub mem: std::collections::VecDeque<f32>,
    pub down: std::collections::VecDeque<f32>,
    pub up: std::collections::VecDeque<f32>,
}

impl History {
    fn push(&mut self, s: &Snapshot) {
        for (q, v) in [(&mut self.cpu, s.cpu as f32), (&mut self.mem, s.mem as f32), (&mut self.down, s.down as f32), (&mut self.up, s.up as f32)] {
            if q.len() == HISTORY {
                q.pop_front();
            }
            q.push_back(v);
        }
    }
}

pub struct SysInfo {
    pub hist: History,
    cpu_prev: Option<(u64, u64)>,
    net_prev: Option<(Instant, u64, u64)>,
    vol: Option<IAudioEndpointVolume>,
    vol_age: Option<Instant>,
    pub snap: Snapshot,
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

impl SysInfo {
    pub fn new() -> SysInfo {
        let mut s = SysInfo { hist: History::default(), cpu_prev: None, net_prev: None, vol: None, vol_age: None, snap: Snapshot::default() };
        s.poll_slow();
        s.poll_fast();
        s
    }

    /// Every 2 s: CPU, memory, network, battery.
    pub fn poll_slow(&mut self) {
        unsafe {
            let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
            if GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).is_ok() {
                let total = ft(kernel) + ft(user); // kernel includes idle
                let idle = ft(idle);
                if let Some((pt, pi)) = self.cpu_prev {
                    let dt = total.saturating_sub(pt);
                    let di = idle.saturating_sub(pi);
                    if let Some(idle_pct) = (di * 100).checked_div(dt) {
                        self.snap.cpu = (100 - idle_pct.min(100)) as u32;
                    }
                }
                self.cpu_prev = Some((total, idle));
            }
            let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
            if GlobalMemoryStatusEx(&mut m).is_ok() {
                self.snap.mem = m.dwMemoryLoad;
                self.snap.mem_total = m.ullTotalPhys;
                self.snap.mem_avail = m.ullAvailPhys;
            }
            self.poll_net();
            let mut p = SYSTEM_POWER_STATUS::default();
            self.snap.battery = if GetSystemPowerStatus(&mut p).is_ok() && p.BatteryFlag != 128 && p.BatteryLifePercent <= 100
            {
                Some((p.BatteryLifePercent as u32, p.ACLineStatus == 1))
            } else {
                None
            };
        }
        // the first sample has no rates yet
        if self.cpu_prev.is_some() && self.net_prev.is_some() {
            self.hist.push(&self.snap);
        }
    }

    fn poll_net(&mut self) {
        unsafe {
            let mut t: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
            if GetIfTable2(&mut t) != NO_ERROR || t.is_null() {
                return;
            }
            let n = (*t).NumEntries as usize;
            let rows = std::slice::from_raw_parts((*t).Table.as_ptr(), n);
            let (mut rx, mut tx) = (0u64, 0u64);
            let mut kind = Net::None;
            for r in rows {
                // only real network adapters that are currently up
                let hw = r.InterfaceAndOperStatusFlags._bitfield & 1 != 0;
                if !hw || r.OperStatus != IfOperStatusUp || r.Type == 24 {
                    continue;
                }
                rx += r.InOctets;
                tx += r.OutOctets;
                if r.Type == 71 {
                    kind = Net::Wifi;
                } else if kind == Net::None {
                    kind = Net::Wired;
                }
            }
            FreeMibTable(t as _);
            let now = Instant::now();
            if let Some((t0, r0, x0)) = self.net_prev {
                let dt = now.duration_since(t0).as_secs_f64().max(0.001);
                self.snap.down = (rx.saturating_sub(r0) as f64 / dt) as u64;
                self.snap.up = (tx.saturating_sub(x0) as f64 / dt) as u64;
            }
            self.net_prev = Some((now, rx, tx));
            self.snap.net = kind;
        }
    }

    /// Every 250 ms: keyboard layout and volume (they change from keys and must update immediately).
    pub fn poll_fast(&mut self) {
        self.poll_lang();
        self.poll_volume();
    }

    /// The keyboard layout of the foreground window; true if it changed.
    pub fn poll_lang(&mut self) -> bool {
        let before = std::mem::take(&mut self.snap.lang);
        unsafe {
            let fg = GetForegroundWindow();
            let tid = GetWindowThreadProcessId(fg, None);
            let hkl = GetKeyboardLayout(tid);
            let lang_id = (hkl.0 as usize & 0xffff) as u32;
            let mut buf = [0u16; 85];
            let n = LCIDToLocaleName(lang_id, Some(&mut buf), 0);
            if n > 1 {
                let name = String::from_utf16_lossy(&buf[..(n - 1) as usize]);
                let lang = name.split('-').next().unwrap_or("").to_uppercase();
                self.snap.lang = if lang == "UK" { "UA".into() } else { lang };
            }
        }
        if self.snap.lang.is_empty() {
            self.snap.lang = before.clone();
        }
        self.snap.lang != before
    }

    fn endpoint(&mut self) -> Option<IAudioEndpointVolume> {
        // reconnect every 10 s: the default device may have changed
        let stale = self.vol_age.map(|t| t.elapsed().as_secs() >= 10).unwrap_or(true);
        if self.vol.is_none() || stale {
            self.vol = unsafe {
                CoCreateInstance::<_, IMMDeviceEnumerator>(&MMDeviceEnumerator, None, CLSCTX_ALL)
                    .and_then(|e| e.GetDefaultAudioEndpoint(eRender, eConsole))
                    .and_then(|d| d.Activate::<IAudioEndpointVolume>(CLSCTX_ALL, None))
                    .ok()
            };
            self.vol_age = Some(Instant::now());
        }
        self.vol.clone()
    }

    fn poll_volume(&mut self) {
        let Some(v) = self.endpoint() else {
            self.snap.volume = None;
            return;
        };
        unsafe {
            match v.GetMasterVolumeLevelScalar() {
                Ok(l) => {
                    self.snap.volume = Some((l * 100.0).round() as u32);
                    self.snap.muted = v.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                }
                Err(_) => {
                    self.vol = None;
                    self.snap.volume = None;
                }
            }
        }
    }

    pub fn change_volume(&mut self, delta: i32) {
        if let Some(v) = self.endpoint() {
            unsafe {
                let cur = v.GetMasterVolumeLevelScalar().unwrap_or(0.0);
                let new = (cur + delta as f32 / 100.0).clamp(0.0, 1.0);
                let _ = v.SetMasterVolumeLevelScalar(new, std::ptr::null());
                if delta > 0 {
                    let _ = v.SetMute(false, std::ptr::null());
                }
            }
        }
        self.poll_volume();
    }

    /// Master volume, 0…1 (unmutes when above zero).
    pub fn set_volume(&mut self, frac: f32) {
        if let Some(v) = self.endpoint() {
            unsafe {
                let _ = v.SetMasterVolumeLevelScalar(frac.clamp(0.0, 1.0), std::ptr::null());
                if frac > 0.0 {
                    let _ = v.SetMute(false, std::ptr::null());
                }
            }
        }
        self.poll_volume();
    }

    /// The default output device changed: talk to the new one.
    pub fn reconnect_audio(&mut self) {
        self.vol = None;
        self.poll_volume();
    }

    pub fn toggle_mute(&mut self) {
        if let Some(v) = self.endpoint() {
            unsafe {
                let m = v.GetMute().map(|b| b.as_bool()).unwrap_or(false);
                let _ = v.SetMute(!m, std::ptr::null());
            }
        }
        self.poll_volume();
    }
}

impl Default for SysInfo {
    fn default() -> Self {
        Self::new()
    }
}

/// "1.2M", "340K", "0"
pub fn rate(bps: u64) -> String {
    let b = bps as f64;
    if b >= 1024.0 * 1024.0 {
        format!("{:.1}M", b / 1024.0 / 1024.0)
    } else if b >= 1024.0 {
        format!("{:.0}K", b / 1024.0)
    } else {
        format!("{}B", bps)
    }
}
#[cfg(test)]
mod tests {
    #[test]
    fn rates() {
        assert_eq!(super::rate(500), "500B");
        assert_eq!(super::rate(2048), "2K");
        assert_eq!(super::rate(3 * 1024 * 1024 / 2), "1.5M");
    }
}
