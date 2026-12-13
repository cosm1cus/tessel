// У релізі — без консольного вікна (лог у %LOCALAPPDATA%\tessel\tessel.log).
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
    // Дати потоку стану повернути вікна і таскбар до того, як Windows уб'є процес.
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
        log::warn(format!("охоронця немає ({}): після аварії вікна доведеться повертати вручну", guard.display()));
        return;
    }
    match std::process::Command::new(&guard).arg(std::process::id().to_string()).spawn() {
        Ok(c) => log::info(format!("охоронець запущено, pid {}", c.id())),
        Err(e) => log::error(format!("не вдалося запустити охоронця: {e}")),
    }
}

/// Оболонка (бар, док, лаунчер) — окремий процес без прав адміністратора:
/// її падіння не зачіпає вікна, а програми з доку стартують як звичайні.
fn spawn_shell(elevated: bool) {
    let Ok(exe) = std::env::current_exe() else { return };
    let shell = exe.with_file_name("tessel-shell.exe");
    if !shell.exists() {
        log::warn(format!("оболонки немає ({}) — без бару і доку", shell.display()));
        return;
    }
    log::info("запускаю оболонку");
    let cfg = tessel::config::config_path();
    tessel::launch::spawn(format!("\"{}\" --config \"{}\"", shell.display(), cfg.display()), elevated);
}

fn main() {
    log::init("tessel");
    std::panic::set_hook(Box::new(|p| {
        log::error(format!("ПАНІКА: {p}"));
    }));

    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--check") {
        unsafe {
            let _ =
                windows::Win32::System::Console::AttachConsole(windows::Win32::System::Console::ATTACH_PARENT_PROCESS);
        }
        // перевірити конфіг (з include) і тему: нічого не запускає і не змінює
        let (report, code) = tessel::theme::check();
        for line in report {
            println!("{line}");
        }
        std::process::exit(code);
    }
    if args.iter().any(|a| a == "--version" || a == "--list") {
        unsafe {
            // релізна збірка без консолі: під'єднатись до консолі, з якої запустили
            let _ =
                windows::Win32::System::Console::AttachConsole(windows::Win32::System::Console::ATTACH_PARENT_PROCESS);
        }
        println!("tessel {}", env!("CARGO_PKG_VERSION"));
        if args.iter().any(|a| a == "--list") {
            list();
        }
        return;
    }

    // Один екземпляр.
    unsafe {
        let _m = CreateMutexW(None, true, w!("Local\\tessel-core"));
        if GetLastError() == ERROR_ALREADY_EXISTS {
            log::warn("tessel уже запущено — виходжу");
            return;
        }
        std::mem::forget(_m);
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    cloak::com_init_mta();

    // Попередній запуск упав, а охоронець не встиг (або його не було)?
    if let Some(old) = Journal::read()
        && !old.clean
        && (!old.cloaked.is_empty() || old.taskbar_hidden || !old.faded.is_empty() || !old.decor.is_empty())
    {
        log::warn("журнал попереднього запуску не чистий — відновлюю");
        recovery::restore(&old);
    }

    let (cfg, warnings) = Config::load();
    for w in &warnings {
        log::warn(format!("конфіг: {w}"));
    }
    if let Err(e) = tessel::theme::apply(&cfg) {
        log::warn(format!("тема: {e}"));
    }
    log::info(format!(
        "права адміністратора: {}; клавіш: {}",
        if win::self_elevated() {
            "так"
        } else {
            "ні (гарячі клавіші не працюватимуть над вікнами адміністратора)"
        },
        cfg.bindings.len()
    ));

    let journal = Journal::create(std::process::id());
    spawn_guard();

    let (tx, rx) = channel::<Msg>();
    msg::init(tx);
    hook::set_bindings(cfg.bindings.clone());
    hook::set_submaps(cfg.submaps.clone());

    let hide_taskbar = cfg.general.hide_taskbar;
    let mut wm = Wm::new(cfg, journal);
    if hide_taskbar {
        wm.hide_taskbar();
    }
    events::start();
    if hide_taskbar {
        // Робоча область після автоприховування оновлюється не миттєво, а повідомлення
        // про це могло прийти ще до вікна подій — перечитуємо монітори самі.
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
        r => msg::send(Msg::Ipc(r)),
    });
    if wm.cfg.general.shell {
        spawn_shell(win::self_elevated());
    }
    unsafe {
        let _ = SetConsoleCtrlHandler(Some(ctrl_handler), true);
    }
    log::info("готово");

    while wm.running {
        let Ok(first) = rx.recv() else { break };
        let mut batch = vec![first];
        while let Ok(m) = rx.try_recv() {
            batch.push(m);
        }
        wm.handle_batch(batch);
    }

    hook::stop();
    events::stop();
    wm.shutdown();
    // дати оболонці отримати «quit»
    std::thread::sleep(Duration::from_millis(150));
    DONE.store(true, Ordering::SeqCst);
    log::info("вихід");
}

/// `tessel --list`: лише показує монітори і рішення фільтра для кожного вікна. Нічого не змінює.
fn list() {
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let (cfg, warnings) = Config::load();
    for w in &warnings {
        println!("конфіг: {w}");
    }
    println!("права адміністратора: {}", if win::self_elevated() { "так" } else { "ні" });
    println!("\nМонітори:");
    for (i, m) in tessel::monitors::enumerate().iter().enumerate() {
        println!(
            "  {} {} {:?} робоча {:?} dpi {}{} → воркспейс {}",
            i + 1,
            m.device,
            m.rect,
            m.work,
            m.dpi,
            if m.primary { " (основний)" } else { "" },
            i + 1
        );
    }
    println!("\nВікна (згори вниз за Z):");
    let me = std::process::id();
    for h in win::top_level_windows() {
        let i = win::info(h);
        let v = win::classify(&i, me);
        if !win::visible(h) {
            continue;
        }
        let rule = cfg.rule_for(&i.exe, &i.class, &i.title).and_then(|r| r.action);
        let verdict = match (v, rule) {
            (win::Verdict::Ignore, _) => "не чіпати".to_string(),
            (win::Verdict::NotYet, _) => "пропустити (сховане/без заголовка)".to_string(),
            (_, Some(a)) => format!("правило: {a:?}"),
            (win::Verdict::Float, None) => "плаваюче".to_string(),
            (win::Verdict::Tile, None) => "тайл".to_string(),
        };
        let mut t = i.title.clone();
        if t.chars().count() > 50 {
            t = t.chars().take(50).collect::<String>() + "…";
        }
        println!("  {h:#010x} {verdict:<36} {:<24} {:<32} «{t}»", i.exe, i.class);
    }
}
