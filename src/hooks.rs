//! Hooks: external commands run on core events (`[hooks]` in the config) and autostart.
//! The call sites are already in the core (wm.rs, main.rs); this module decides what to do with them.
//!
//! How it works:
//! - `emit` is called on the WM thread and never waits: the event goes straight to IPC subscribers
//!   (`tessel-msg subscribe`), and commands go to a separate dispatcher thread;
//! - the dispatcher waits ~30 ms (so the core state has time to update), and focus waits `focus_debounce_ms`:
//!   a burst of quick focus changes runs the hook ONCE, for the last window;
//! - the command runs via `cmd /d /s /c` without a console window. The core has admin rights,
//!   so the process starts with Explorer's token (regular user rights), just like `exec`;
//! - a process running longer than `timeout_s` is killed together with its children (taskkill /T).

use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::{Duration, Instant};

use serde::{Deserialize, Deserializer};
use windows::Win32::Foundation::*;
use windows::Win32::Security::*;
use windows::Win32::System::Threading::*;
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, GetWindowThreadProcessId};
use windows::core::{PCWSTR, PWSTR};

use crate::ipc::{self, Event};
use crate::win::wide;

/// How many hooks with a timeout may run at once; further events are skipped.
const MAX_RUNNING: usize = 8;
/// Delay before launching (except focus): gives the core time to broadcast the new state.
const SETTLE: Duration = Duration::from_millis(30);

/// One command or a list: `on_focus = "..."` or `on_focus = ["...", "..."]`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cmds(pub Vec<String>);

impl<'de> Deserialize<'de> for Cmds {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // lenient: a wrong type is a warning in the log, not a broken config
        let v = toml::Value::deserialize(d)?;
        Ok(Cmds(cmds_from_value(&v).unwrap_or_else(|e| {
            crate::log::warn(format!("[hooks]: {e}, skipped"));
            vec![]
        })))
    }
}

fn cmds_from_value(v: &toml::Value) -> Result<Vec<String>, String> {
    let keep = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    match v {
        toml::Value::String(s) => Ok(keep(s).into_iter().collect()),
        toml::Value::Array(a) => a
            .iter()
            .map(|x| x.as_str().map(keep).ok_or_else(|| format!("expected a string, got {x}")))
            .filter_map(|r| r.transpose())
            .collect(),
        other => Err(format!("expected a string or a list of strings, got {other}")),
    }
}

/// `[hooks]` in config.toml.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct HooksCfg {
    /// Once at core startup (not on config reload).
    pub exec_once: Cmds,
    pub on_workspace: Cmds,
    pub on_focus: Cmds,
    pub on_open: Cmds,
    pub on_close: Cmds,
    pub on_monitors: Cmds,
    pub on_game: Cmds,
    pub on_pause: Cmds,
    pub on_submap: Cmds,
    /// Focus must "settle" for this many ms before on_focus runs.
    pub focus_debounce_ms: u64,
    /// After this many seconds a hook (except exec_once) is killed; 0 means no limit.
    pub timeout_s: u64,
}

impl Default for HooksCfg {
    fn default() -> Self {
        HooksCfg {
            exec_once: Cmds::default(),
            on_workspace: Cmds::default(),
            on_focus: Cmds::default(),
            on_open: Cmds::default(),
            on_close: Cmds::default(),
            on_monitors: Cmds::default(),
            on_game: Cmds::default(),
            on_pause: Cmds::default(),
            on_submap: Cmds::default(),
            focus_debounce_ms: 150,
            timeout_s: 60,
        }
    }
}

impl HooksCfg {
    fn cmds_for(&self, e: &HookEvent) -> &[String] {
        let c = match e {
            HookEvent::Startup => &self.exec_once,
            HookEvent::Workspace { .. } => &self.on_workspace,
            HookEvent::Focus { .. } => &self.on_focus,
            HookEvent::Open { .. } => &self.on_open,
            HookEvent::Close { .. } => &self.on_close,
            HookEvent::Monitors => &self.on_monitors,
            HookEvent::Game(_) => &self.on_game,
            HookEvent::Pause(_) => &self.on_pause,
            HookEvent::Submap(_) => &self.on_submap,
        };
        &c.0
    }
}

/// A core event a script can be attached to.
#[derive(Debug, Clone)]
pub enum HookEvent {
    /// The core has started (for `exec_once`).
    Startup,
    /// Monitor `monitor` (1…) now shows workspace `ws` (1…9).
    Workspace { ws: usize, monitor: usize },
    /// Focus moved to a window.
    Focus { hwnd: isize, exe: String, title: String },
    /// The core started managing a new window.
    Open { hwnd: isize, exe: String, title: String },
    /// A window closed / is no longer managed.
    Close { hwnd: isize },
    /// Monitors changed (connected, disconnected, resolution changed).
    Monitors,
    /// Game mode (a fullscreen game) turned on / off.
    Game(bool),
    /// Pause (Alt+Shift+P) turned on / off.
    Pause(bool),
    /// Entered a key submap (None means it was exited).
    Submap(Option<String>),
}

impl HookEvent {
    /// Event name: TESSEL_EVENT and the "t" field in JSON for subscribers.
    pub fn name(&self) -> &'static str {
        match self {
            HookEvent::Startup => "startup",
            HookEvent::Workspace { .. } => "workspace",
            HookEvent::Focus { .. } => "focus",
            HookEvent::Open { .. } => "open",
            HookEvent::Close { .. } => "close",
            HookEvent::Monitors => "monitors",
            HookEvent::Game(_) => "game",
            HookEvent::Pause(_) => "pause",
            HookEvent::Submap(_) => "submap",
        }
    }

    /// Event for IPC subscribers.
    pub fn to_event(&self) -> Event {
        match self.clone() {
            HookEvent::Startup => Event::Startup,
            HookEvent::Workspace { ws, monitor } => Event::Workspace { ws, monitor },
            HookEvent::Focus { hwnd, exe, title } => Event::Focus { hwnd, exe, title },
            HookEvent::Open { hwnd, exe, title } => Event::Open { hwnd, exe, title },
            HookEvent::Close { hwnd } => Event::Close { hwnd },
            HookEvent::Monitors => Event::Monitors,
            HookEvent::Game(on) => Event::Game { on },
            HookEvent::Pause(on) => Event::Pause { on },
            HookEvent::Submap(name) => Event::Submap { name },
        }
    }
}

/// Environment variables for a hook command. `state` is the last core state (for TESSEL_WS / TESSEL_MONITOR
/// when the event itself does not carry them).
pub fn env_for(e: &HookEvent, state: Option<&ipc::State>) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = vec![("TESSEL_EVENT".into(), e.name().into())];
    let mut put = |k: &str, val: String| v.push((k.into(), val));
    let (mut ws, mut mon) = (None, None);
    if let Some(s) = state
        && let Some((i, m)) = s.monitors.iter().enumerate().find(|(_, m)| m.focused)
    {
        ws = Some(m.ws);
        mon = Some(i + 1);
    }
    match e {
        HookEvent::Workspace { ws: w, monitor } => {
            ws = Some(*w);
            mon = Some(*monitor);
        }
        HookEvent::Focus { hwnd, exe, title } | HookEvent::Open { hwnd, exe, title } => {
            put("TESSEL_HWND", hwnd.to_string());
            put("TESSEL_EXE", exe.clone());
            put("TESSEL_TITLE", title.clone());
        }
        HookEvent::Close { hwnd } => put("TESSEL_HWND", hwnd.to_string()),
        HookEvent::Game(on) | HookEvent::Pause(on) => put("TESSEL_STATE", if *on { "on" } else { "off" }.into()),
        HookEvent::Submap(name) => {
            put("TESSEL_STATE", if name.is_some() { "on" } else { "off" }.into());
            put("TESSEL_SUBMAP", name.clone().unwrap_or_default());
        }
        HookEvent::Startup | HookEvent::Monitors => {}
    }
    if let Some(w) = ws {
        put("TESSEL_WS", w.to_string());
    }
    if let Some(m) = mon {
        put("TESSEL_MONITOR", m.to_string());
    }
    v
}

// ---------- dispatcher ----------

struct Job {
    event: HookEvent,
    cmds: Vec<String>,
    /// Process timeout (None: don't wait and don't kill).
    timeout: Option<Duration>,
    debounce: Duration,
}

static TX: OnceLock<Sender<Job>> = OnceLock::new();
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Called by the core on every event. Non-blocking: commands are launched separately.
pub fn emit(cfg: &HooksCfg, e: HookEvent) {
    ipc::broadcast_hook(e.name(), &e.to_event());
    let cmds = cfg.cmds_for(&e);
    if cmds.is_empty() {
        return;
    }
    let timeout = match (&e, cfg.timeout_s) {
        (HookEvent::Startup, _) | (_, 0) => None,
        (_, s) => Some(Duration::from_secs(s)),
    };
    let job = Job { event: e, cmds: cmds.to_vec(), timeout, debounce: Duration::from_millis(cfg.focus_debounce_ms) };
    let tx = TX.get_or_init(|| {
        let (tx, rx) = channel::<Job>();
        if let Err(e) = std::thread::Builder::new().name("hooks".into()).spawn(move || dispatcher(rx)) {
            crate::log::error(format!("hooks: failed to start the thread: {e}"));
        }
        tx
    });
    let _ = tx.send(job);
}

/// Queue an event: a focus event replaces the previous focus event that has not run yet (coalescing).
fn schedule(queue: &mut Vec<(Instant, Job)>, job: Job, now: Instant) {
    let due = if matches!(job.event, HookEvent::Focus { .. }) {
        queue.retain(|(_, j)| !matches!(j.event, HookEvent::Focus { .. }));
        now + job.debounce
    } else {
        now + SETTLE
    };
    queue.push((due, job));
}

fn dispatcher(rx: Receiver<Job>) {
    let mut queue: Vec<(Instant, Job)> = vec![];
    loop {
        let next = queue.iter().map(|(d, _)| *d).min();
        let got = match next {
            None => match rx.recv() {
                Ok(j) => Some(j),
                Err(_) => return,
            },
            Some(d) => match rx.recv_timeout(d.saturating_duration_since(Instant::now())) {
                Ok(j) => Some(j),
                Err(RecvTimeoutError::Timeout) => None,
                Err(RecvTimeoutError::Disconnected) => return,
            },
        };
        if let Some(j) = got {
            schedule(&mut queue, j, Instant::now());
        }
        let now = Instant::now();
        while let Some(i) = queue.iter().position(|(d, _)| *d <= now) {
            let (_, j) = queue.remove(i);
            run_job(j);
        }
    }
}

fn last_state() -> Option<ipc::State> {
    let s = ipc::last_state()?;
    match serde_json::from_str::<Event>(&s).ok()? {
        Event::State(st) => Some(st),
        _ => None,
    }
}

/// The core may start at logon before Explorer: exec_once waits for it up to 30 s.
fn wait_shell() {
    for _ in 0..60 {
        if !unsafe { GetShellWindow() }.is_invalid() {
            return;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
}

fn run_job(mut j: Job) {
    if matches!(j.event, HookEvent::Startup) && elevated() {
        wait_shell();
    }
    let st = last_state();
    if let HookEvent::Focus { hwnd, .. } = &j.event {
        // Focus events arrive asynchronously: after a burst of quick changes the last event may be
        // stale. The hook must get the window that is focused now (if Tessel manages it).
        let fg = crate::win::foreground();
        let managed = |h: isize| {
            st.as_ref().is_some_and(|s| s.workspaces.iter().any(|w| w.windows.iter().any(|x| x.hwnd == h)))
        };
        if fg != 0 && fg != *hwnd && managed(fg) {
            let i = crate::win::info(fg);
            j.event = HookEvent::Focus { hwnd: fg, exe: i.exe, title: i.title };
        }
    }
    let env = env_for(&j.event, st.as_ref());
    for cmd in &j.cmds {
        if j.timeout.is_some() && RUNNING.load(Ordering::SeqCst) >= MAX_RUNNING {
            crate::log::warn(format!("hook {}: {MAX_RUNNING} hooks running, \"{cmd}\" skipped", j.event.name()));
            continue;
        }
        crate::log::debug(format!("hook {}: {cmd}", j.event.name()));
        if let Err(e) = run_hidden(cmd, &env, j.timeout) {
            crate::log::error(format!("hook {}: \"{cmd}\": {e}", j.event.name()));
        }
    }
}

/// `exec-shell`: run a string via cmd without a window, without waiting.
pub fn exec_shell(cmd: String) {
    std::thread::spawn(move || match run_hidden(&cmd, &[("TESSEL_EVENT".into(), "exec".into())], None) {
        Ok(()) => crate::log::info(format!("exec-shell: {cmd}")),
        Err(e) => crate::log::error(format!("exec-shell \"{cmd}\": {e}")),
    });
}

// ---------- process launch ----------

/// Command line: `"cmd.exe" /d /s /c "<command>"` (with /s, cmd strips only the outer quotes).
fn cmd_line(comspec: &str, cmd: &str) -> String {
    format!("\"{comspec}\" /d /s /c \"{cmd}\"")
}

/// Environment block: current + ours, sorted case-insensitively, UTF-16 with a double null.
fn env_block(base: impl IntoIterator<Item = (String, String)>, extra: &[(String, String)]) -> Vec<u16> {
    let mut map: HashMap<String, (String, String)> = HashMap::new();
    for (k, v) in base.into_iter().chain(extra.iter().cloned()) {
        if k.is_empty() || (k.contains('=') && !k.starts_with('=')) {
            continue;
        }
        map.insert(k.to_uppercase(), (k, v));
    }
    let mut vars: Vec<(String, (String, String))> = map.into_iter().collect();
    vars.sort_by(|a, b| a.0.cmp(&b.0));
    let mut out = vec![];
    for (_, (k, v)) in vars {
        out.extend(format!("{k}={v}").encode_utf16());
        out.push(0);
    }
    out.push(0);
    out
}

/// PATH with the tessel.exe folder first: hooks can call `tessel-msg` without a path.
fn path_with_exe_dir(base: &[(String, String)]) -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?.to_string_lossy().into_owned();
    let old = base.iter().find(|(k, _)| k.eq_ignore_ascii_case("PATH")).map(|(_, v)| v.as_str()).unwrap_or("");
    Some(prepend_path(&dir, old))
}

fn prepend_path(dir: &str, old: &str) -> String {
    if old.split(';').any(|p| p.trim_end_matches('\\').eq_ignore_ascii_case(dir.trim_end_matches('\\'))) {
        old.to_string()
    } else if old.is_empty() {
        dir.to_string()
    } else {
        format!("{dir};{old}")
    }
}

/// Config directory: the hooks' working folder (scripts next to config.toml can be called without a path).
fn work_dir() -> Option<Vec<u16>> {
    let p = crate::config::config_path();
    let d = p.parent()?;
    d.is_dir().then(|| wide(&d.to_string_lossy()))
}

fn elevated() -> bool {
    static E: OnceLock<bool> = OnceLock::new();
    *E.get_or_init(crate::win::self_elevated)
}

/// Primary token of the Explorer process (desktop window): regular user rights.
fn shell_token() -> Result<HANDLE, String> {
    unsafe {
        let hw = GetShellWindow();
        if hw.is_invalid() {
            return Err("no desktop window (is Explorer not running?)".into());
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hw, Some(&mut pid));
        let hp = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(|e| format!("OpenProcess: {e}"))?;
        let mut tok = HANDLE::default();
        let r = OpenProcessToken(hp, TOKEN_DUPLICATE, &mut tok);
        let _ = CloseHandle(hp);
        r.map_err(|e| format!("OpenProcessToken: {e}"))?;
        let mut dup = HANDLE::default();
        let access =
            TOKEN_QUERY | TOKEN_DUPLICATE | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT | TOKEN_ADJUST_SESSIONID;
        let r = DuplicateTokenEx(tok, access, None, SecurityImpersonation, TokenPrimary, &mut dup);
        let _ = CloseHandle(tok);
        r.map_err(|e| format!("DuplicateTokenEx: {e}"))?;
        Ok(dup)
    }
}

/// Runs a command via cmd without a console window. If the core is elevated, runs it as Explorer.
/// `timeout`: Some means a separate thread waits for the process and kills it (with children) on timeout.
fn run_hidden(cmd: &str, env: &[(String, String)], timeout: Option<Duration>) -> Result<(), String> {
    let comspec = std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into());
    let line = cmd_line(&comspec, cmd);
    if elevated() && line.encode_utf16().count() > 1024 {
        return Err("command is longer than 1024 characters".into());
    }
    let mut line_w = wide(&line);
    let base: Vec<(String, String)> =
        std::env::vars_os().map(|(k, v)| (k.to_string_lossy().into_owned(), v.to_string_lossy().into_owned())).collect();
    let mut extra = env.to_vec();
    if let Some(p) = path_with_exe_dir(&base) {
        extra.push(("PATH".into(), p));
    }
    let envb = env_block(base, &extra);
    let dir = work_dir();
    let dir_p = dir.as_ref().map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null());
    let mut desktop = wide("winsta0\\default");
    let si = STARTUPINFOW {
        cb: std::mem::size_of::<STARTUPINFOW>() as u32,
        lpDesktop: PWSTR(desktop.as_mut_ptr()),
        ..Default::default()
    };
    let mut pi = PROCESS_INFORMATION::default();
    let flags = CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT;
    unsafe {
        if elevated() {
            let tok = shell_token()?;
            let r = CreateProcessWithTokenW(
                tok,
                CREATE_PROCESS_LOGON_FLAGS(0),
                PCWSTR::null(),
                Some(PWSTR(line_w.as_mut_ptr())),
                flags,
                Some(envb.as_ptr() as _),
                dir_p,
                &si,
                &mut pi,
            );
            let _ = CloseHandle(tok);
            r.map_err(|e| format!("CreateProcessWithTokenW: {e}"))?;
        } else {
            CreateProcessW(
                PCWSTR::null(),
                Some(PWSTR(line_w.as_mut_ptr())),
                None,
                None,
                false,
                flags,
                Some(envb.as_ptr() as _),
                dir_p,
                &si,
                &mut pi,
            )
            .map_err(|e| format!("CreateProcessW: {e}"))?;
        }
        let _ = CloseHandle(pi.hThread);
    }
    let Some(t) = timeout else {
        unsafe {
            let _ = CloseHandle(pi.hProcess);
        }
        return Ok(());
    };
    // HANDLE is not Send: pass it as a number
    let (hp, pid, cmd) = (pi.hProcess.0 as isize, pi.dwProcessId, cmd.to_string());
    RUNNING.fetch_add(1, Ordering::SeqCst);
    let spawned = std::thread::Builder::new().name("hook-wait".into()).spawn(move || {
        let h = HANDLE(hp as _);
        let ms = t.as_millis().min(u32::MAX as u128 - 1) as u32;
        if unsafe { WaitForSingleObject(h, ms) } == WAIT_TIMEOUT {
            crate::log::warn(format!("hook running longer than {} s, killing it: {cmd}", t.as_secs()));
            kill_tree(pid);
            unsafe {
                let _ = TerminateProcess(h, 1);
            }
        }
        unsafe {
            let _ = CloseHandle(h);
        }
        RUNNING.fetch_sub(1, Ordering::SeqCst);
    });
    if spawned.is_err() {
        RUNNING.fetch_sub(1, Ordering::SeqCst);
        unsafe {
            let _ = CloseHandle(HANDLE(hp as _));
        }
    }
    Ok(())
}

/// Kill a process together with its children (powershell started from cmd, etc.).
fn kill_tree(pid: u32) {
    use std::os::windows::process::CommandExt;
    let _ = std::process::Command::new("taskkill.exe")
        .args(["/T", "/F", "/PID", &pid.to_string()])
        .creation_flags(CREATE_NO_WINDOW.0)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Wrap {
        hooks: HooksCfg,
    }

    #[test]
    fn cmds_string_or_list() {
        let w: Wrap = toml::from_str(
            "[hooks]\nexec_once = \"wt.exe\"\non_focus = [\"a\", \"  \", \"b\"]\nfocus_debounce_ms = 50\non_game = 5",
        )
        .unwrap();
        assert_eq!(w.hooks.exec_once, Cmds(vec!["wt.exe".into()]));
        assert_eq!(w.hooks.on_focus, Cmds(vec!["a".into(), "b".into()]));
        assert_eq!(w.hooks.focus_debounce_ms, 50);
        // a wrong type does not break the config
        assert!(w.hooks.on_game.0.is_empty());
        assert_eq!(w.hooks.timeout_s, 60);
        let w: Wrap = toml::from_str("").unwrap();
        assert!(w.hooks.on_workspace.0.is_empty());
        assert_eq!(w.hooks.focus_debounce_ms, 150);
    }

    #[test]
    fn env_vars() {
        let st = ipc::State {
            monitors: vec![
                ipc::MonState { ws: 2, focused: false, ..Default::default() },
                ipc::MonState { ws: 7, focused: true, ..Default::default() },
            ],
            ..Default::default()
        };
        let get = |v: &[(String, String)], k: &str| v.iter().find(|(a, _)| a == k).map(|(_, b)| b.clone());
        let e = env_for(&HookEvent::Focus { hwnd: 42, exe: "a.exe".into(), title: "Привіт".into() }, Some(&st));
        assert_eq!(get(&e, "TESSEL_EVENT").as_deref(), Some("focus"));
        assert_eq!(get(&e, "TESSEL_HWND").as_deref(), Some("42"));
        assert_eq!(get(&e, "TESSEL_TITLE").as_deref(), Some("Привіт"));
        assert_eq!(get(&e, "TESSEL_WS").as_deref(), Some("7"));
        assert_eq!(get(&e, "TESSEL_MONITOR").as_deref(), Some("2"));
        let e = env_for(&HookEvent::Workspace { ws: 3, monitor: 1 }, Some(&st));
        assert_eq!(get(&e, "TESSEL_WS").as_deref(), Some("3"));
        assert_eq!(get(&e, "TESSEL_MONITOR").as_deref(), Some("1"));
        let e = env_for(&HookEvent::Game(true), None);
        assert_eq!(get(&e, "TESSEL_STATE").as_deref(), Some("on"));
        assert_eq!(get(&e, "TESSEL_WS"), None);
    }

    #[test]
    fn focus_is_coalesced() {
        let job = |e: HookEvent| Job {
            event: e,
            cmds: vec!["x".into()],
            timeout: None,
            debounce: Duration::from_millis(100),
        };
        let f = |h| HookEvent::Focus { hwnd: h, exe: String::new(), title: String::new() };
        let now = Instant::now();
        let mut q = vec![];
        schedule(&mut q, job(f(1)), now);
        schedule(&mut q, job(HookEvent::Close { hwnd: 1 }), now);
        schedule(&mut q, job(f(2)), now);
        schedule(&mut q, job(f(3)), now);
        assert_eq!(q.len(), 2);
        assert!(matches!(q[0].1.event, HookEvent::Close { .. }));
        assert!(matches!(q[1].1.event, HookEvent::Focus { hwnd: 3, .. }));
        assert_eq!(q[1].0, now + Duration::from_millis(100));
        assert_eq!(q[0].0, now + SETTLE);
    }

    #[test]
    fn command_line_and_env_block() {
        assert_eq!(cmd_line("C:\\cmd.exe", "echo \"a\" & b"), "\"C:\\cmd.exe\" /d /s /c \"echo \"a\" & b\"");
        let b = env_block(
            vec![("Path".to_string(), "x".to_string()), ("b".into(), "1".into())],
            &[("PATH".into(), "y".into()), ("TESSEL_WS".into(), "2".into())],
        );
        let s = String::from_utf16(&b).unwrap();
        assert_eq!(s, "b=1\0PATH=y\0TESSEL_WS=2\0\0");
    }

    #[test]
    fn path_gets_exe_dir() {
        assert_eq!(prepend_path(r"C:\t", r"C:\Windows;C:\x"), r"C:\t;C:\Windows;C:\x");
        assert_eq!(prepend_path(r"C:\t", r"C:\Windows;c:\T\"), r"C:\Windows;c:\T\");
        assert_eq!(prepend_path(r"C:\t", ""), r"C:\t");
    }

    #[test]
    fn event_json() {
        let e = HookEvent::Workspace { ws: 3, monitor: 1 }.to_event();
        assert_eq!(serde_json::to_string(&e).unwrap(), r#"{"t":"workspace","ws":3,"monitor":1}"#);
        assert_eq!(HookEvent::Pause(true).name(), "pause");
        let e = HookEvent::Submap(None).to_event();
        assert_eq!(serde_json::to_string(&e).unwrap(), r#"{"t":"submap","name":null}"#);
    }
}
