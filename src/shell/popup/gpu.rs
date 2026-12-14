//! The GPU popup: a two-minute graph, the card's details (NVIDIA, through the bar's `gpu`
//! module) and the apps that load the GPU most, from the "GPU Engine" performance counters
//! Task Manager uses (any vendor). The counters are only read while the popup is open.

use std::collections::HashMap;

use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::Performance::*;
use windows::core::w;

use super::system::bytes;
use super::{Content, Ctx, Reply, Ui};
use crate::shell::modules;

const TASK_MANAGER: u32 = 1;
const GRAPHICS_SETTINGS: u32 = 2;
/// How many apps the list shows.
const TOP: usize = 6;
/// Values above 100 are real for counters summed over engines: don't clip them.
const FMT: PDH_FMT = PDH_FMT(PDH_FMT_DOUBLE.0 | 0x8000);

#[derive(Clone, Debug, PartialEq)]
pub struct AppUse {
    pub name: String,
    pub count: usize,
    /// % of the busiest engine (as Task Manager's GPU column).
    pub util: f32,
    /// Dedicated video memory, bytes.
    pub vram: u64,
}

/// "pid_1234_luid_0x…_phys_0_eng_3_engtype_3D" → (1234, "3D"); memory instances have no engtype.
pub fn parse_instance(name: &str) -> Option<(u32, &str)> {
    let rest = name.strip_prefix("pid_")?;
    let pid = rest.split('_').next()?.parse().ok()?;
    let eng = name.rsplit_once("_engtype_").map(|(_, e)| e).unwrap_or("");
    Some((pid, eng))
}

/// Per process: the busiest engine type (its instances summed), like Task Manager.
pub fn per_process(engines: &[(String, f64)]) -> HashMap<u32, f32> {
    let mut by: HashMap<(u32, &str), f64> = HashMap::new();
    for (name, v) in engines {
        if let Some((pid, eng)) = parse_instance(name) {
            *by.entry((pid, eng)).or_default() += v;
        }
    }
    let mut out: HashMap<u32, f32> = HashMap::new();
    for ((pid, _), v) in by {
        let e = out.entry(pid).or_default();
        *e = e.max(v as f32);
    }
    out
}

/// Sum processes of one exe into apps; the busiest first, then the largest in video memory.
pub fn group(rows: Vec<(String, f32, u64)>) -> Vec<AppUse> {
    let mut by: HashMap<String, AppUse> = HashMap::new();
    for (name, util, vram) in rows {
        let e = by.entry(name.to_lowercase()).or_insert_with(|| AppUse { name: name.clone(), count: 0, util: 0.0, vram: 0 });
        e.count += 1;
        e.util += util;
        e.vram += vram;
    }
    let mut v: Vec<AppUse> = by.into_values().filter(|a| a.util >= 0.05 || a.vram > 0).collect();
    v.sort_by(|a, b| b.util.total_cmp(&a.util).then(b.vram.cmp(&a.vram)));
    v.truncate(TOP);
    v
}

/// A PDH query over the per-process GPU counters.
struct Counters {
    query: PDH_HQUERY,
    engine: PDH_HCOUNTER,
    memory: PDH_HCOUNTER,
}

impl Counters {
    fn open() -> Option<Counters> {
        unsafe {
            let mut query = PDH_HQUERY::default();
            if PdhOpenQueryW(None, 0, &mut query) != 0 {
                return None;
            }
            let (mut engine, mut memory) = (PDH_HCOUNTER::default(), PDH_HCOUNTER::default());
            if PdhAddEnglishCounterW(query, w!("\\GPU Engine(*)\\Utilization Percentage"), 0, &mut engine) != 0 {
                let _ = PdhCloseQuery(query);
                return None;
            }
            // no memory counter on some drivers: the list then shows the load only
            let _ = PdhAddEnglishCounterW(query, w!("\\GPU Process Memory(*)\\Dedicated Usage"), 0, &mut memory);
            let c = Counters { query, engine, memory };
            let _ = PdhCollectQueryData(query);
            Some(c)
        }
    }

    /// (instance, value) of every instance of a counter, after the last collect.
    fn read(&self, counter: PDH_HCOUNTER) -> Vec<(String, f64)> {
        if counter.0.is_null() {
            return vec![];
        }
        unsafe {
            let (mut size, mut count) = (0u32, 0u32);
            if PdhGetFormattedCounterArrayW(counter, FMT, &mut size, &mut count, None) != PDH_MORE_DATA || size == 0 {
                return vec![];
            }
            // the items and the strings they point to share one buffer; u64 keeps it aligned
            let mut buf = vec![0u64; (size as usize).div_ceil(8)];
            let items = buf.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W;
            if PdhGetFormattedCounterArrayW(counter, FMT, &mut size, &mut count, Some(items)) != 0 {
                return vec![];
            }
            std::slice::from_raw_parts(items, count as usize)
                .iter()
                .filter(|i| i.FmtValue.CStatus == 0)
                .map(|i| (i.szName.to_string().unwrap_or_default(), i.FmtValue.Anonymous.doubleValue))
                .collect()
        }
    }

    /// pid → (load %, dedicated bytes).
    fn sample(&self) -> HashMap<u32, (f32, u64)> {
        unsafe {
            if PdhCollectQueryData(self.query) != 0 {
                return HashMap::new();
            }
        }
        let mut out: HashMap<u32, (f32, u64)> = HashMap::new();
        for (pid, u) in per_process(&self.read(self.engine)) {
            out.entry(pid).or_default().0 = u;
        }
        for (name, v) in self.read(self.memory) {
            if let Some((pid, _)) = parse_instance(&name) {
                out.entry(pid).or_default().1 += v.max(0.0) as u64;
            }
        }
        out.retain(|pid, (u, m)| *pid != 0 && (*u > 0.0 || *m > 0));
        out
    }
}

impl Drop for Counters {
    fn drop(&mut self) {
        unsafe {
            let _ = PdhCloseQuery(self.query);
        }
    }
}

/// pid → exe name without ".exe".
fn process_names() -> HashMap<u32, String> {
    let mut out = HashMap::new();
    unsafe {
        let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return out };
        let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
        let mut ok = Process32FirstW(snap, &mut e).is_ok();
        while ok {
            let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
            let file = String::from_utf16_lossy(&e.szExeFile[..n]);
            out.insert(e.th32ProcessID, file.strip_suffix(".exe").unwrap_or(&file).to_string());
            ok = Process32NextW(snap, &mut e).is_ok();
        }
        let _ = CloseHandle(snap);
    }
    out
}

pub struct Gpu {
    counters: Option<Counters>,
    /// Samples taken (the load needs two).
    samples: u32,
    apps: Vec<AppUse>,
}

impl Default for Gpu {
    fn default() -> Self {
        Self::new()
    }
}

impl Gpu {
    pub fn new() -> Gpu {
        Gpu { counters: Counters::open(), samples: 0, apps: vec![] }
    }

    fn sample(&mut self) {
        let Some(c) = &self.counters else { return };
        let by_pid = c.sample();
        self.samples += 1;
        let names = if by_pid.is_empty() { HashMap::new() } else { process_names() };
        let rows = by_pid
            .into_iter()
            .map(|(pid, (u, m))| (names.get(&pid).cloned().unwrap_or_else(|| format!("pid {pid}")), u, m))
            .collect();
        self.apps = group(rows);
    }
}

impl Content for Gpu {
    fn width(&self) -> f32 {
        340.0
    }

    fn draw(&mut self, ui: &mut Ui, _ctx: &Ctx) {
        ui.title("Graphics", Some((TASK_MANAGER, "Task Manager")));
        let store = modules::store();
        // the bar module's device (the lowest one it reads)
        let dev = store.gpu.keys().min().copied();
        match dev.and_then(|d| store.gpu.get(&d).map(|g| (g, store.gpu_hist.get(&d)))) {
            Some((g, hist)) => {
                let v: Vec<f32> = hist.map(|h| h.util.iter().copied().collect()).unwrap_or_default();
                let every = hist.map(|h| h.every_s).unwrap_or(2.0);
                let span = (crate::shell::sysinfo::HISTORY as f32 * every / 60.0).round().max(1.0);
                ui.graph(&v, 100.0, ui.col.graph, &format!("{span} min"), &format!("{}%", g.util));
                ui.row("Model", &g.name);
                if g.mem_total > 0 {
                    ui.row("Video memory", &format!("{} of {}", bytes(g.mem_used), bytes(g.mem_total)));
                }
                ui.row("Memory controller", &format!("{}%", g.mem_util));
                ui.row("Temperature", &format!("{} °C", g.temp));
                if g.power > 0 {
                    let limit = if g.power_limit > 0 { format!(" of {} W", g.power_limit) } else { String::new() };
                    ui.row("Power", &format!("{} W{limit}", g.power));
                }
                if g.clock > 0 {
                    ui.row("Clocks", &format!("{} · {} MHz", g.clock, g.mem_clock));
                }
                if let Some(f) = g.fan {
                    ui.row("Fan", &format!("{f}%"));
                }
                if !g.driver.is_empty() {
                    ui.row("Driver", &g.driver);
                }
            }
            None => ui.note("The card's details need an NVIDIA GPU and the bar's gpu module."),
        }
        ui.sep();
        ui.heading("Busiest apps");
        if self.counters.is_none() {
            ui.note("Windows has no GPU counters here.");
        } else if self.samples < 2 {
            ui.note("measuring…");
        } else if self.apps.is_empty() {
            ui.note("nothing uses the GPU right now");
        }
        for a in &self.apps {
            let name = if a.count > 1 { format!("{} ({})", a.name, a.count) } else { a.name.clone() };
            let value = if a.vram > 0 { format!("{:.1}% · {}", a.util, bytes(a.vram)) } else { format!("{:.1}%", a.util) };
            ui.row(&name, &value);
        }
        ui.gap(6.0);
        ui.buttons(&[(TASK_MANAGER, "Task Manager"), (GRAPHICS_SETTINGS, "Graphics settings")]);
    }

    fn click(&mut self, id: u32, _ctx: &mut Ctx) -> Reply {
        match id {
            TASK_MANAGER => super::open("taskmgr.exe"),
            GRAPHICS_SETTINGS => super::open("ms-settings:display-advancedgraphics"),
            _ => return Reply::None,
        }
        Reply::Close
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        self.sample();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_counter_instances() {
        assert_eq!(parse_instance("pid_1234_luid_0x00000000_0x0000D1B5_phys_0_eng_3_engtype_3D"), Some((1234, "3D")));
        assert_eq!(parse_instance("pid_88_luid_0x00000000_0x0000D1B5_phys_0"), Some((88, "")));
        assert_eq!(parse_instance("_Total"), None);
    }

    #[test]
    fn a_process_is_its_busiest_engine() {
        let e = |n: &str, v: f64| (n.to_string(), v);
        let rows = [
            e("pid_7_luid_0x0_0x1_phys_0_eng_0_engtype_3D", 20.0),
            e("pid_7_luid_0x0_0x1_phys_0_eng_1_engtype_3D", 15.0),
            e("pid_7_luid_0x0_0x1_phys_0_eng_5_engtype_VideoDecode", 30.0),
            e("pid_9_luid_0x0_0x1_phys_0_eng_0_engtype_Copy", 4.0),
        ];
        let p = per_process(&rows);
        assert_eq!(p[&7], 35.0, "3D engines summed beat the decoder");
        assert_eq!(p[&9], 4.0);
    }

    #[test]
    fn groups_apps_and_drops_idle_ones() {
        let rows = vec![
            ("chrome".to_string(), 3.0, 100),
            ("Chrome".to_string(), 2.0, 300),
            ("game".to_string(), 60.0, 4000),
            ("idle".to_string(), 0.0, 0),
        ];
        let g = group(rows);
        assert_eq!(g.len(), 2);
        assert_eq!(g[0].name, "game");
        assert_eq!((g[1].count, g[1].vram), (2, 400));
    }
}
