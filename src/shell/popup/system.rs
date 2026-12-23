//! The CPU and memory popups: a two-minute graph, the details, and the apps that use the most
//! (processes of one exe are summed, like Task Manager's groups). Processes are only looked at
//! while the popup is open, once a second.

use std::collections::HashMap;

use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::Foundation::*;
use windows::Win32::System::Performance::*;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Registry::*;
use windows::Win32::System::SystemInformation::*;
use windows::Win32::System::WindowsProgramming::SYSTEM_PROCESS_INFORMATION;
use windows::core::{PCWSTR, w};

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
    /// Bytes in RAM: the private memory of every process, and the shared memory of the one that has the most.
    pub mem: u64,
}

/// One process in a sample.
#[derive(Clone, Default)]
pub struct Row {
    pub name: String,
    pub cpu: f32,
    pub private: u64,
    /// Files mapped into memory, shared sections, libraries.
    pub shared: u64,
}

struct Proc {
    pid: u32,
    name: String,
    threads: usize,
    /// Creation time and CPU time so far, 100 ns units.
    created: u64,
    cpu: u64,
    private: u64,
    shared: u64,
}

/// Every process from one system call. Unlike `OpenProcess` it also tells about the ones of the administrator
/// and of Windows itself.
fn processes() -> Vec<Proc> {
    // u64: the records are aligned to 8 bytes
    let mut buf = vec![0u64; 128 * 1024];
    for _ in 0..5 {
        let mut need = 0u32;
        let r = unsafe { NtQuerySystemInformation(SystemProcessInformation, buf.as_mut_ptr() as _, (buf.len() * 8) as u32, &mut need) };
        if r.is_ok() {
            return parse(&buf);
        }
        if r != STATUS_INFO_LENGTH_MISMATCH {
            break;
        }
        // some more: processes may start before the next try
        buf = vec![0; need as usize / 8 + 16 * 1024];
    }
    vec![]
}

fn parse(buf: &[u64]) -> Vec<Proc> {
    let (base, len) = (buf.as_ptr() as *const u8, buf.len() * 8);
    let mut out = vec![];
    let mut at = 0;
    while at + std::mem::size_of::<SYSTEM_PROCESS_INFORMATION>() <= len {
        // the kernel filled the buffer: names point into it
        let p = unsafe { &*(base.add(at) as *const SYSTEM_PROCESS_INFORMATION) };
        // WorkingSetPrivateSize, two counters, CycleTime, CreateTime, UserTime, KernelTime
        let field = |i: usize| u64::from_ne_bytes(p.Reserved1[i * 8..i * 8 + 8].try_into().unwrap());
        let n = &p.ImageName;
        let file = if n.Buffer.is_null() {
            "System Idle Process".to_string()
        } else {
            String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(n.Buffer.0, n.Length as usize / 2) })
        };
        let private = field(0);
        out.push(Proc {
            pid: p.UniqueProcessId.0 as usize as u32,
            name: file.strip_suffix(".exe").unwrap_or(&file).to_string(),
            threads: p.NumberOfThreads as usize,
            created: field(3),
            cpu: field(4) + field(5),
            private,
            shared: (p.WorkingSetSize as u64).saturating_sub(private),
        });
        if p.NextEntryOffset == 0 {
            break;
        }
        at += p.NextEntryOffset as usize;
    }
    out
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
    /// Only for the memory popup.
    lists: Option<PageLists>,
    /// None: Windows does not tell.
    cache: Option<u64>,
}

/// The cache as Task Manager counts it: standby and modified pages. `SystemCache` of `GetPerformanceInfo`
/// is another number, up to a gigabyte or more away.
struct PageLists {
    query: PDH_HQUERY,
    counters: Vec<PDH_HCOUNTER>,
}

impl PageLists {
    fn open() -> Option<PageLists> {
        const PATHS: [PCWSTR; 4] = [
            w!("\\Memory\\Standby Cache Normal Priority Bytes"),
            w!("\\Memory\\Standby Cache Reserve Bytes"),
            w!("\\Memory\\Standby Cache Core Bytes"),
            w!("\\Memory\\Modified Page List Bytes"),
        ];
        let mut query = PDH_HQUERY::default();
        if unsafe { PdhOpenQueryW(None, 0, &mut query) } != 0 {
            return None;
        }
        // from here on Drop closes the query
        let mut lists = PageLists { query, counters: vec![] };
        for path in PATHS {
            let mut c = PDH_HCOUNTER::default();
            if unsafe { PdhAddEnglishCounterW(query, path, 0, &mut c) } != 0 {
                return None;
            }
            lists.counters.push(c);
        }
        Some(lists)
    }

    fn read(&self) -> Option<u64> {
        if unsafe { PdhCollectQueryData(self.query) } != 0 {
            return None;
        }
        self.counters.iter().try_fold(0, |sum, c| {
            let mut v = PDH_FMT_COUNTERVALUE::default();
            let r = unsafe { PdhGetFormattedCounterValue(*c, PDH_FMT_LARGE, None, &mut v) };
            (r == 0).then(|| sum + unsafe { v.Anonymous.largeValue }.max(0) as u64)
        })
    }
}

impl Drop for PageLists {
    fn drop(&mut self) {
        unsafe {
            let _ = PdhCloseQuery(self.query);
        }
    }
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
/// Processes of one app mostly share the same memory (its libraries): it is counted once, or 20 browser
/// processes would look several times larger than they are.
pub fn group(rows: Vec<Row>, focus: Focus) -> Vec<AppUse> {
    let mut by: HashMap<String, (AppUse, u64)> = HashMap::new();
    for r in rows {
        let key = r.name.to_lowercase();
        let (e, shared) = by.entry(key).or_insert_with(|| (AppUse { name: r.name, count: 0, cpu: 0.0, mem: 0 }, 0));
        e.count += 1;
        e.cpu += r.cpu;
        e.mem += r.private;
        *shared = r.shared.max(*shared);
    }
    let apps = by.into_values().map(|(a, shared)| AppUse { mem: a.mem + shared, ..a });
    let mut v: Vec<AppUse> = apps.filter(|a| !a.name.eq_ignore_ascii_case("System Idle Process")).collect();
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
            lists: if focus == Focus::Memory { PageLists::open() } else { None },
            cache: None,
        }
    }

    fn sample(&mut self) {
        let now = std::time::Instant::now();
        let wall = self.prev_at.map(|t| now.duration_since(t).as_secs_f64()).unwrap_or(0.0);
        let ncpu = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1) as f64;
        let mut rows = vec![];
        let mut next = HashMap::new();
        let list = processes();
        self.procs = list.len();
        self.threads = list.iter().map(|p| p.threads).sum();
        for p in list {
            let mut cpu = 0.0;
            if let Some((created, used)) = self.prev.get(&p.pid)
                && *created == p.created
                && wall > 0.0
            {
                // 100 ns units
                cpu = (p.cpu.saturating_sub(*used) as f64 / 1e7 / wall / ncpu * 100.0) as f32;
            }
            next.insert(p.pid, (p.created, p.cpu));
            rows.push(Row { name: p.name, cpu, private: p.private, shared: p.shared });
        }
        unsafe {
            let mut pi = PERFORMANCE_INFORMATION { cb: std::mem::size_of::<PERFORMANCE_INFORMATION>() as u32, ..Default::default() };
            if K32GetPerformanceInfo(&mut pi, pi.cb).as_bool() {
                let page = pi.PageSize as u64;
                self.commit = (pi.CommitTotal as u64 * page, pi.CommitLimit as u64 * page);
            }
        }
        self.cache = self.lists.as_ref().and_then(|l| l.read());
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
                ui.graph(&v, 100.0, ui.col.graph, &span, &format!("{}%", s.cpu));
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
                ui.graph(&v, 100.0, ui.col.graph, &span, &format!("{}%", s.mem));
                ui.row("In use", &format!("{} of {}", bytes(used), bytes(s.mem_total)));
                ui.row("Available", &bytes(s.mem_avail));
                if self.commit.1 > 0 {
                    ui.row("Committed", &format!("{} of {}", bytes(self.commit.0), bytes(self.commit.1)));
                }
                if let Some(c) = self.cache {
                    ui.row("Cached", &bytes(c));
                }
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
        if self.focus == Focus::Memory && !self.apps.is_empty() {
            // so that the list adds up to "In use": smaller apps, Windows and its drivers
            let listed: u64 = self.apps.iter().map(|a| a.mem).sum();
            ui.row("Everything else", &bytes(s.mem_total.saturating_sub(s.mem_avail).saturating_sub(listed)));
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
        let row = |name: &str, cpu, private, shared| Row { name: name.into(), cpu, private, shared };
        let rows = vec![
            row("chrome", 3.0, 100, 70),
            row("Chrome", 2.0, 300, 80),
            row("code", 9.0, 50, 5),
            row("System Idle Process", 90.0, 0, 0),
        ];
        let cpu = group(rows.clone(), Focus::Cpu);
        assert_eq!(cpu.len(), 2, "the idle process is not an app");
        assert_eq!((cpu[0].name.as_str(), cpu[0].count), ("code", 1));
        assert_eq!((cpu[1].count, cpu[1].mem), (2, 480), "shared memory counts once");
        let mem = group(rows, Focus::Memory);
        assert_eq!(mem[0].mem, 480, "memory sorts by bytes");
    }

    #[test]
    fn every_process_is_seen() {
        let v = processes();
        let me = v.iter().find(|p| p.pid == std::process::id()).expect("this process");
        assert!(me.private > 0 && me.shared > 0 && me.threads > 0 && me.created > 0);
        // the same numbers as Windows gives for a process we may open
        let mut m = PROCESS_MEMORY_COUNTERS::default();
        let ok = unsafe { K32GetProcessMemoryInfo(windows::Win32::System::Threading::GetCurrentProcess(), &mut m, std::mem::size_of_val(&m) as u32) };
        assert!(ok.as_bool());
        let (ours, theirs) = ((me.private + me.shared) as f64, m.WorkingSetSize as f64);
        assert!((ours / theirs - 1.0).abs() < 0.5, "{ours} and {theirs}");
        // one that a normal user cannot open
        assert!(v.iter().any(|p| p.name == "csrss" && p.private + p.shared > 0));
    }

    #[test]
    fn the_cache_is_a_part_of_the_memory() {
        let cache = PageLists::open().expect("counters").read().expect("values");
        let mut m = MEMORYSTATUSEX { dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
        unsafe { GlobalMemoryStatusEx(&mut m) }.unwrap();
        println!("cache {}", bytes(cache));
        assert!(cache > 0 && cache < m.ullTotalPhys);
    }

    #[test]
    fn sizes_read_well() {
        assert_eq!(bytes(512 * 1024 * 1024), "512 MB");
        assert_eq!(bytes(3 * 1024 * 1024 * 1024 / 2), "1.5 GB");
        assert_eq!(bytes(32 * 1024 * 1024 * 1024), "32 GB");
    }
}
