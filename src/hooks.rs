//! Хуки: зовнішні команди на події ядра (`[hooks]` у конфігу) і автозапуск.
//! Точки виклику вже розставлені в ядрі (wm.rs, main.rs); тут — що з ними робити.
//!
//! Як це працює:
//! - `emit` викликається в потоці WM і нічого не чекає: подія одразу йде підписникам IPC
//!   (`tessel-msg subscribe`), а команди — в окремий потік-диспетчер;
//! - диспетчер чекає ~30 мс (щоб стан ядра встиг оновитись), а фокус — `focus_debounce_ms`:
//!   серія швидких перемикань фокусу дає ОДИН запуск хука для останнього вікна;
//! - команда виконується через `cmd /d /s /c` без вікна консолі. Ядро має права адміністратора,
//!   тому процес стартує з токеном Провідника (звичайні права користувача), як і `exec`;
//! - процес, що працює довше за `timeout_s`, завершується разом із дочірніми (taskkill /T).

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

/// Скільки хуків з таймаутом можуть працювати одночасно; решта подій пропускається.
const MAX_RUNNING: usize = 8;
/// Затримка перед запуском (крім фокусу): ядро встигає розіслати новий стан.
const SETTLE: Duration = Duration::from_millis(30);

/// Одна команда або список: `on_focus = "..."` чи `on_focus = ["...", "..."]`.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Cmds(pub Vec<String>);

impl<'de> Deserialize<'de> for Cmds {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        // поблажливо: неправильний тип — попередження в лог, а не зламаний конфіг
        let v = toml::Value::deserialize(d)?;
        Ok(Cmds(cmds_from_value(&v).unwrap_or_else(|e| {
            crate::log::warn(format!("[hooks]: {e} — пропущено"));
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
            .map(|x| x.as_str().map(keep).ok_or_else(|| format!("очікується рядок, а не {x}")))
            .filter_map(|r| r.transpose())
            .collect(),
        other => Err(format!("очікується рядок або список рядків, а не {other}")),
    }
}

/// `[hooks]` у config.toml.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct HooksCfg {
    /// Один раз при старті ядра (не при перечитуванні конфігу).
    pub exec_once: Cmds,
    pub on_workspace: Cmds,
    pub on_focus: Cmds,
    pub on_open: Cmds,
    pub on_close: Cmds,
    pub on_monitors: Cmds,
    pub on_game: Cmds,
    pub on_pause: Cmds,
    pub on_submap: Cmds,
    /// Фокус «заспокоюється» стільки мс, перш ніж запустити on_focus.
    pub focus_debounce_ms: u64,
    /// Через стільки секунд хук (крім exec_once) примусово завершується; 0 — без обмеження.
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

/// Подія ядра, на яку можна повісити скрипт.
#[derive(Debug, Clone)]
pub enum HookEvent {
    /// Ядро запустилось (для `exec_once`).
    Startup,
    /// На моніторі `monitor` (1…) показано воркспейс `ws` (1…9).
    Workspace { ws: usize, monitor: usize },
    /// Фокус перейшов на вікно.
    Focus { hwnd: isize, exe: String, title: String },
    /// Ядро почало керувати новим вікном.
    Open { hwnd: isize, exe: String, title: String },
    /// Вікно закрилось / більше не кероване.
    Close { hwnd: isize },
    /// Змінились монітори (підключили, відключили, змінили роздільність).
    Monitors,
    /// Режим гри (повноекранна гра) увімкнувся / вимкнувся.
    Game(bool),
    /// Пауза (Alt+Shift+P) увімкнулась / вимкнулась.
    Pause(bool),
    /// Увійшли в підмапу клавіш (None — вийшли).
    Submap(Option<String>),
}

impl HookEvent {
    /// Назва події: TESSEL_EVENT і поле "t" у JSON для підписників.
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

    /// Подія для підписників IPC.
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

/// Змінні середовища для команди хука. `state` — останній стан ядра (для TESSEL_WS / TESSEL_MONITOR,
/// якщо подія сама їх не містить).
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

// ---------- диспетчер ----------

struct Job {
    event: HookEvent,
    cmds: Vec<String>,
    /// Таймаут процесу (None — не чекати і не вбивати).
    timeout: Option<Duration>,
    debounce: Duration,
}

static TX: OnceLock<Sender<Job>> = OnceLock::new();
static RUNNING: AtomicUsize = AtomicUsize::new(0);

/// Викликається ядром на кожну подію. Не блокує: команди запускаються окремо.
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
            crate::log::error(format!("хуки: не вдалося запустити потік: {e}"));
        }
        tx
    });
    let _ = tx.send(job);
}

/// Поставити подію в чергу: фокус замінює попередній ще не запущений фокус (коалесценція).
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

/// Ядро могли запустити при вході в систему раніше за Провідник: exec_once чекає його до 30 с.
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
        // Події фокусу приходять асинхронно: після серії швидких перемикань остання подія може бути
        // застарілою. Хук має отримати вікно, яке у фокусі зараз (якщо Tessel ним керує).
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
            crate::log::warn(format!("хук {}: уже працює {MAX_RUNNING} хуків — «{cmd}» пропущено", j.event.name()));
            continue;
        }
        crate::log::debug(format!("хук {}: {cmd}", j.event.name()));
        if let Err(e) = run_hidden(cmd, &env, j.timeout) {
            crate::log::error(format!("хук {}: «{cmd}»: {e}", j.event.name()));
        }
    }
}

/// `exec-shell`: виконати рядок через cmd без вікна, не чекаючи.
pub fn exec_shell(cmd: String) {
    std::thread::spawn(move || match run_hidden(&cmd, &[("TESSEL_EVENT".into(), "exec".into())], None) {
        Ok(()) => crate::log::info(format!("exec-shell: {cmd}")),
        Err(e) => crate::log::error(format!("exec-shell «{cmd}»: {e}")),
    });
}

// ---------- запуск процесу ----------

/// Командний рядок: `"cmd.exe" /d /s /c "<команда>"` (з /s cmd знімає лише крайні лапки).
fn cmd_line(comspec: &str, cmd: &str) -> String {
    format!("\"{comspec}\" /d /s /c \"{cmd}\"")
}

/// Блок середовища: поточне + наше, відсортоване без урахування регістру, UTF-16 з подвійним нулем.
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

/// PATH з текою tessel.exe попереду: у хуках `tessel-msg` доступний без шляху.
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

/// Каталог конфігу: робоча тека хуків (скрипти поруч із config.toml можна писати без шляху).
fn work_dir() -> Option<Vec<u16>> {
    let p = crate::config::config_path();
    let d = p.parent()?;
    d.is_dir().then(|| wide(&d.to_string_lossy()))
}

fn elevated() -> bool {
    static E: OnceLock<bool> = OnceLock::new();
    *E.get_or_init(crate::win::self_elevated)
}

/// Первинний токен процесу Провідника (вікна робочого столу) — звичайні права користувача.
fn shell_token() -> Result<HANDLE, String> {
    unsafe {
        let hw = GetShellWindow();
        if hw.is_invalid() {
            return Err("немає вікна робочого столу (Провідник не запущено?)".into());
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

/// Запускає команду через cmd без вікна консолі. Якщо ядро адмінське — від імені Провідника.
/// `timeout`: Some — окремий потік чекає процес і вбиває його (з дочірніми) по таймауту.
fn run_hidden(cmd: &str, env: &[(String, String)], timeout: Option<Duration>) -> Result<(), String> {
    let comspec = std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into());
    let line = cmd_line(&comspec, cmd);
    if elevated() && line.encode_utf16().count() > 1024 {
        return Err("команда довша за 1024 символи".into());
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
    // HANDLE не Send — передаємо як число
    let (hp, pid, cmd) = (pi.hProcess.0 as isize, pi.dwProcessId, cmd.to_string());
    RUNNING.fetch_add(1, Ordering::SeqCst);
    let spawned = std::thread::Builder::new().name("hook-wait".into()).spawn(move || {
        let h = HANDLE(hp as _);
        let ms = t.as_millis().min(u32::MAX as u128 - 1) as u32;
        if unsafe { WaitForSingleObject(h, ms) } == WAIT_TIMEOUT {
            crate::log::warn(format!("хук працює довше {} с — завершую: {cmd}", t.as_secs()));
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

/// Завершити процес разом із дочірніми (powershell, запущений із cmd, тощо).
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
        // неправильний тип не ламає конфіг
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
