//! The CPU and memory popups: a two-minute graph, the details, and the apps that use the most
//! (processes of one exe are summed, like Task Manager's groups). Processes are only looked at
//! while the popup is open, once a second.

use std::collections::HashMap;

use windows::Win32::Foundation::*;
use windows::Win32::System::Diagnostics::ToolHelp::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::Threading::*;
use windows::core::w;

use super::{Content, Ctx, Reply, Ui};
use crate::shell::sysinfo::HISTORY;

const TASK_MANAGER: u32 = 1;
const RESOURCE_MONITOR: u32 = 2;
/// How many apps the list shows.
const TOP: usize = 6;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Focus {
    Cpu,
    Memory,
}

#[derive(Clone, Debug, PartialEq)]
pub struct AppUse {
    pub name: String,
    pub count: usize,
    /// Percent of all CPUs.
    pub cpu: f32,
    /// Bytes (private working set).
    pub mem: u64,
}

pub struct System {
    focus: Focus,
    cpu_name: String,
    threads: usize,
    procs: usize,
    /// pid → (creation time, CPU time) at the last sample.
    prev: HashMap<u32, (u64, u64)>,
    prev_at: Option<std::time::Instant>,
    apps: Vec<AppUse>,
    commit: (u64, u64),
    cache: u64,
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

/// "Intel(R) Core(TM) i7-…" from the registry.
fn cpu_name() -> String {
    let mut buf = [0u16; 128];
    let mut size = (buf.len() * 2) as u32;
    let r = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("HARDWARE\\DESCRIPTION\\System\\CentralProcessor\\0"),
            w!("ProcessorNameString"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as _),
            Some(&mut size),
        )
    };
    if r.is_err() {
        return "CPU".into();
    }
    let n = buf.iter().position(|c| *c == 0).unwrap_or(buf.len());
    String::from_utf16_lossy(&buf[..n]).split_whitespace().collect::<Vec<_>>().join(" ")
}

pub fn bytes(b: u64) -> String {
    let g = b as f64 / 1024.0 / 1024.0 / 1024.0;
    if g >= 10.0 {
        format!("{g:.0} GB")
    } else if g >= 1.0 {
        format!("{g:.1} GB")
    } else {
        format!("{:.0} MB", b as f64 / 1024.0 / 1024.0)
    }
}

fn uptime() -> String {
    let s = unsafe { GetTickCount64() } / 1000;
    let (d, h, m) = (s / 86_400, s / 3600 % 24, s / 60 % 60);
    if d > 0 { format!("{d}d {h}h {m}m") } else { format!("{h}h {m}m") }
}

/// Sum per-process samples into apps, sorted by what the popup is about.
pub fn group(rows: Vec<(String, f32, u64)>, focus: Focus) -> Vec<AppUse> {
    let mut by: HashMap<String, AppUse> = HashMap::new();
    for (name, cpu, mem) in rows {
        let key = name.to_lowercase();
        let e = by.entry(key).or_insert_with(|| AppUse { name: name.clone(), count: 0, cpu: 0.0, mem: 0 });
        e.count += 1;
        e.cpu += cpu;
        e.mem += mem;
    }
    let mut v: Vec<AppUse> = by.into_values().filter(|a| !a.name.eq_ignore_ascii_case("System Idle Process")).collect();
    match focus {
        Focus::Cpu => v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.mem.cmp(&a.mem))),
        Focus::Memory => v.sort_by_key(|a| std::cmp::Reverse(a.mem)),
    }
    v.truncate(TOP);
    v
}

impl System {
    pub fn new(focus: Focus) -> System {
        System {
            focus,
            cpu_name: cpu_name(),
            threads: 0,
            procs: 0,
            prev: HashMap::new(),
            prev_at: None,
            apps: vec![],
            commit: (0, 0),
            cache: 0,
        }
    }

    fn sample(&mut self) {
        let now = std::time::Instant::now();
        let wall = self.prev_at.map(|t| now.duration_since(t).as_secs_f64()).unwrap_or(0.0);
        let ncpu = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
        let mut rows = vec![];
        let mut next = HashMap::new();
        let (mut threads, mut procs) = (0usize, 0usize);
        unsafe {
            let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) else { return };
            let mut e = PROCESSENTRY32W { dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32, ..Default::default() };
            let mut ok = Process32FirstW(snap, &mut e).is_ok();
            while ok {
                procs += 1;
                threads += e.cntThreads as usize;
                let n = e.szExeFile.iter().position(|c| *c == 0).unwrap_or(e.szExeFile.len());
                let file = String::from_utf16_lossy(&e.szExeFile[..n]);
                let name = file.strip_suffix(".exe").unwrap_or(&file).to_string();
                let (mut cpu, mut mem) = (0.0f32, 0u64);
                if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, e.th32ProcessID) {
                    let (mut c, mut x, mut k, mut u) = Default::default();
                    if GetProcessTimes(h, &mut c, &mut x, &mut k, &mut u).is_ok() {
                        let (created, used) = (ft(c), ft(k) + ft(u));
                        if let Some((pc, pu)) = self.prev.get(&e.th32ProcessID)
                            && *pc == created
                            && wall > 0.0
                        {
                            // 100 ns units
                            cpu = (used.saturating_sub(*pu) as f64 / 1e7 / wall / ncpu * 100.0) as f32;
                        }
                        next.insert(e.th32ProcessID, (created, used));
                    }
                    let mut m = PROCESS_MEMORY_COUNTERS_EX2::default();
                    if K32GetProcessMemoryInfo(h, &mut m as *mut _ as *mut _, std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX2>() as u32)
                        .as_bool()
                    {
                        mem = m.PrivateWorkingSetSize as u64;
                    }
                    let _ = CloseHandle(h);
                }
                rows.push((name, cpu, mem));
                ok = Process32NextW(snap, &mut e).is_ok();
            }
            let _ = CloseHandle(snap);
            let mut pi = PERFORMANCE_INFORMATION { cb: std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32, ..Default::default() };
            if K32GetPerformanceInfo(&mut pi, pi.cb).as_bool() {
                let page = pi.PageSize as u64;
                self.commit = (pi.CommitTotal as u64 * page, pi.CommitLimit as u64 * page);
                self.cache = pi.SystemCache as u64 * page;
            }
        }
        self.threads = threads;
        self.procs = procs;
        self.prev = next;
        self.prev_at = Some(now);
        self.apps = group(rows, self.focus);
    }
}

impl Content for System {
    fn width(&self) -> f32 {
        340.0
    }

    fn draw(&mut self, ui: &mut Ui, ctx: &Ctx) {
        let s = &ctx.sys.snap;
        let h = &ctx.sys.hist;
        let span = format!("{} min", HISTORY * 2 / 60);
        match self.focus {
            Focus::Cpu => {
                ui.title("Processor", Some((TASK_MANAGER, "Task Manager")));
                let v: Vec<f32> = h.cpu.iter().copied().collect();
                ui.graph(&v, 100.0, ui.lk.accent, &span, &format!("{}%", s.cpu));
                ui.row("Model", &self.cpu_name);
                let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
                ui.row("Logical processors", &cores.to_string());
                ui.row("Processes · threads", &format!("{} · {}", self.procs, self.threads));
                ui.row("Up for", &uptime());
            }
            Focus::Memory => {
                ui.title("Memory", Some((TASK_MANAGER, "Task Manager")));
                let v: Vec<f32> = h.mem.iter().copied().collect();
                let used = s.mem_total.saturating_sub(s.mem_avail);
                ui.graph(&v, 100.0, ui.lk.accent, &span, &format!("{}%", s.mem));
                ui.row("In use", &format!("{} of {}", bytes(used), bytes(s.mem_total)));
                ui.row("Available", &bytes(s.mem_avail));
                if self.commit.1 > 0 {
                    ui.row("Committed", &format!("{} of {}", bytes(self.commit.0), bytes(self.commit.1)));
                }
                ui.row("Cached", &bytes(self.cache));
            }
        }
        ui.sep();
        ui.heading(match self.focus {
            Focus::Cpu => "Busiest apps",
            Focus::Memory => "Largest apps",
        });
        if self.prev_at.is_none() || (self.focus == Focus::Cpu && self.apps.iter().all(|a| a.cpu == 0.0)) {
            ui.note("measuring…");
        }
        for a in &self.apps {
            let name = if a.count > 1 { format!("{} ({})", a.name, a.count) } else { a.name.clone() };
            let value = match self.focus {
                Focus::Cpu => format!("{:.1}%", a.cpu),
                Focus::Memory => bytes(a.mem),
            };
            ui.row(&name, &value);
        }
        ui.gap(6.0);
        ui.buttons(&[(TASK_MANAGER, "Task Manager"), (RESOURCE_MONITOR, "Resource Monitor")]);
    }

    fn click(&mut self, id: u32, _ctx: &mut Ctx) -> Reply {
        match id {
            TASK_MANAGER => super::open("taskmgr.exe"),
            RESOURCE_MONITOR => super::open("resmon.exe"),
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
    fn groups_processes_of_one_exe() {
        let rows = vec![
            ("chrome".to_string(), 3.0, 100),
            ("Chrome".to_string(), 2.0, 300),
            ("code".to_string(), 9.0, 50),
            ("System Idle Process".to_string(), 90.0, 0),
        ];
        let cpu = group(rows.clone(), Focus::Cpu);
        assert_eq!(cpu.len(), 2, "the idle process is not an app");
        assert_eq!((cpu[0].name.as_str(), cpu[0].count), ("code", 1));
        assert_eq!((cpu[1].count, cpu[1].mem), (2, 400));
        let mem = group(rows, Focus::Memory);
        assert_eq!(mem[0].mem, 400, "memory sorts by bytes");
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(bytes(512 * 1024 * 1024), "512 MB");
        assert_eq!(bytes(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
        assert_eq!(bytes(32 * 1024 * 1024 * 1024), "32 GB");
    }
}
