// Release builds have no console window (log goes to %LOCALAPPDATA%\tessel\tessel.log).
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::channel;
use std::time::Duration;

use tessel::config::Config;
use tessel::journal::Journal;
use tessel::msg::{self, Msg};
use tessel::wm::Wm;
use tessel::{cloak, events, hook, log, recovery, win};

use windows::Win32::Foundation::*;
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::HiDpi::*;
use windows::core::{BOOL, w};

static DONE: AtomicBool = AtomicBool::new(false);

unsafe extern "system" fn ctrl_handler(_: u32) -> BOOL {
    msg::send(Msg::Shutdown);
    // Give the state thread time to restore windows and the taskbar before Windows kills the process.
    for _ in 0..40 {
        if DONE.load(Ordering::SeqCst) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    true.into()
}

fn spawn_guard() {
    let Ok(exe) = std::env::current_exe() else { return };
    let guard = exe.with_file_name("tessel-guard.exe");
    if !guard.exists() {
        log::warn(format!("no guard ({}): after a crash, windows will have to be restored by hand", guard.display()));
        return;
    }
    match std::process::Command::new(&guard).arg(std::process::id().to_string()).spawn() {
        Ok(c) => log::info(format!("guard started, pid {}", c.id())),
        Err(e) => log::error(format!("failed to start the guard: {e}")),
    }
}

/// The shell (bar, dock, launcher) is a separate process without admin rights:
/// a crash there does not affect windows, and apps launched from the dock start as normal ones.
fn spawn_shell(elevated: bool) {
    let Ok(exe) = std::env::current_exe() else { return };
    let shell = exe.with_file_name("tessel-shell.exe");
    if !shell.exists() {
        log::warn(format!("no shell ({}): running without bar and dock", shell.display()));
        return;
    }
    log::info("starting the shell");
    let cfg = tessel::config::config_path();
    tessel::launch::spawn(format!("\"{}\" --config \"{}\"", shell.display(), cfg.display()), elevated);
}

fn main() {
    tessel::win::harden_process();
    log::init("tessel");
    std::panic::set_hook(Box::new(|p| {
        log::error(format!("PANIC: {p}"));
    }));

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--check") {
        unsafe {
            let _ =
                windows::Win32::System::Console::AttachConsole(windows::Win32::System::Console::ATTACH_PARENT_PROCESS);
        }
        // check the config (with includes) and the theme: starts and changes nothing
        let (report, code) = tessel::theme::check();
        for line in report {
            println!("{line}");
        }
        std::process::exit(code);
    }
    if args.iter().any(|a| a == "--version" || a == "--list") {
        unsafe {
            // release build has no console: attach to the console we were launched from
            let _ =
                windows::Win32::System::Console::AttachConsole(windows::Win32::System::Console::ATTACH_PARENT_PROCESS);
        }
        println!("tessel {}", env!("CARGO_PKG_VERSION"));
        if args.iter().any(|a| a == "--list") {
            list();
        }
        return;
    }

    // Already running? (the mutex of an elevated core is not visible from here; its pipe is)
    if tessel::ipc::Conn::connect().is_some() {
        log::warn("tessel is already running, exiting");
        return;
    }
    // Admin rights: the hook must see elevated windows, the drive index must read the MFT.
    // Test runs (TESSEL_CONFIG) and --no-elevate stay as they are.
    if !win::self_elevated() && !args.iter().any(|a| a == "--no-elevate") && std::env::var_os("TESSEL_CONFIG").is_none() {
        match tessel::elevate::relaunch(&args) {
            Ok(how) => {
                log::info(format!("starting again with admin rights {how}"));
                return;
            }
            Err(e) => log::warn(format!("no admin rights ({e}): going on without them")),
        }
    }

    // Single instance.
    unsafe {
        let _m = CreateMutexW(None, true, w!("Local\\tessel-core"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            log::warn("tessel is already running, exiting");
            return;
        }
        std::mem::forget(_m);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    cloak::com_init_mta();

    // Did the previous run crash before the guard could clean up (or was there no guard)?
    if let Some(old) = Journal::read()
        && !old.clean
        && (!old.cloaked.is_empty() || old.taskbar_hidden || !old.faded.is_empty() || !old.decor.is_empty())
    {
        log::warn("journal of the previous run is not clean, restoring");
        recovery::restore(&old);
    }

    let (cfg, warnings) = Config::load();
    for w in &warnings {
        log::warn(format!("config: {w}"));
    }
    if let Err(e) = tessel::theme::apply(&cfg) {
        log::warn(format!("theme: {e}"));
    }
    log::info(format!(
        "admin rights: {}; bindings: {}",
        if win::self_elevated() {
            "yes"
        } else {
            "no (hotkeys will not work over elevated windows)"
        },
        cfg.bindings.len()
    ));

    let journal = Journal::create(std::process::id());
    spawn_guard();

    let (tx, rx) = channel::<Msg>();
    msg::init(tx);
    hook::set_bindings(cfg.bindings.clone());
    hook::set_submaps(cfg.submaps.clone());
    hook::set_once(cfg.submaps_once.clone());

    let hide_taskbar = cfg.general.hide_taskbar;
    let mut wm = Wm::new(cfg, journal);
    if hide_taskbar {
        wm.hide_taskbar();
    }
    events::start();
    if hide_taskbar {
        // The work area is not updated immediately after auto-hide, and the notification
        // may have arrived before the event window existed, so re-read the monitors ourselves.
        std::thread::sleep(Duration::from_millis(300));
        wm.on_display_changed();
    }
    wm.scan();
    wm.show_all_initial();
    tessel::hooks::emit(&wm.cfg.hooks, tessel::hooks::HookEvent::Startup);
    hook::start();
    tessel::folders::start();
    tessel::ipc::start_server(|r| match r {
        tessel::ipc::Request::FindFolders { id, query } => tessel::folders::query(id, query),
        tessel::ipc::Request::FindFiles { id, query, scope, limit, client } => tessel::folders::query_files(client, id, query, scope, limit),
        r => msg::send(Msg::Ipc(r)),
    });
    if wm.cfg.general.shell {
        spawn_shell(win::self_elevated());
    }
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
    }
    tessel::stall::start();
    log::info(format!("ready; {}", tessel::stall::usage()));

    while wm.running {
        let Ok(first) = rx.recv() else { break };
        let mut batch = vec![first];
        while let Ok(m) = rx.try_recv() {
            batch.push(m);
        }
        let kinds: Vec<String> = batch.iter().map(Msg::kind).collect();
        tessel::stall::begin(tessel::stall::describe(kinds.iter().map(String::as_str)));
        wm.handle_batch(batch);
        tessel::stall::end();
    }

    hook::stop();
    events::stop();
    wm.shutdown();
    // let the shell receive "quit"
    std::thread::sleep(Duration::from_millis(150));
    DONE.store(true, Ordering::SeqCst);
    log::info("exit");
}

/// `tessel --list`: only shows the monitors and the filter verdict for each window. Changes nothing.
fn list() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let (cfg, warnings) = Config::load();
    for w in &warnings {
        println!("config: {w}");
    }
    println!("admin rights: {}", if win::self_elevated() { "yes" } else { "no" });
    println!("\nMonitors:");
    for (i, m) in tessel::monitors::enumerate().iter().enumerate() {
        println!(
            "  {} {} \"{}\" {:?} work {:?} dpi {}{} → workspace {}",
            i + 1,
            m.device,
            m.name,
            m.rect,
            m.work,
            m.dpi,
            if m.primary { " (primary)" } else { "" },
            i + 1
        );
    }
    println!("\nWindows (top to bottom in Z order):");
    let me = std::process::id();
    for h in win::top_level_windows() {
        let i = win::info(h);
        let v = win::classify(&i, me);
        if !win::visible(h) {
            continue;
        }
        let rule = cfg.rule_for(&i.exe, &i.class, &i.title).and_then(|r| r.action);
        let verdict = match (v, rule) {
            (win::Verdict::Ignore, _) => "ignore".to_string(),
            (win::Verdict::NotYet, _) => "skip (hidden/untitled)".to_string(),
            (_, Some(a)) => format!("rule: {a:?}"),
            (win::Verdict::Float, None) => "floating".to_string(),
            (win::Verdict::Tile, None) => "tiled".to_string(),
        };
        let mut t = i.title.clone();
        if t.chars().count() > 50 {
            t = t.chars().take(50).collect::<String>() + "…";
        }
        println!("  {h:#010x} {verdict:<36} {:<24} {:<32} \"{t}\"", i.exe, i.class);
    }
}
