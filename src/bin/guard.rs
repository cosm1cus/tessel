//! Охоронець: чекає на завершення ядра і, якщо воно впало, повертає сховані вікна і таскбар.
//! Тест 1: вікна, сховані через SetCloak, лишаються схованими після смерті процесу.
//!
//! tessel-guard.exe <pid>      — стежити за ядром
//! tessel-guard.exe --restore  — аварійно повернути все з журналу зараз

#![windows_subsystem = "windows"]

use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;

use tessel::journal::{Journal, journal_path};
use tessel::{cloak, log, recovery};

fn restore_now(expect_pid: Option<u32>) {
    let Some(mut data) = Journal::read() else {
        log::info("журналу немає — нічого відновлювати");
        return;
    };
    if let Some(pid) = expect_pid
        && data.pid != pid
    {
        log::info(format!("журнал належить іншому запуску (pid {}), не чіпаю", data.pid));
        return;
    }
    if data.clean {
        log::info("ядро завершилось штатно");
        return;
    }
    log::warn(format!("ядро (pid {}) завершилось аварійно — відновлюю", data.pid));
    recovery::restore(&data);
    data.cloaked.clear();
    data.taskbar_hidden = false;
    data.clean = true;
    if let Ok(text) = serde_json::to_string_pretty(&data) {
        let _ = std::fs::write(journal_path(), text);
    }
}

fn main() {
    log::init("tessel-guard");
    cloak::com_init_mta();
    let arg = std::env::args().nth(1).unwrap_or_default();
    if arg == "--restore" {
        restore_now(None);
        return;
    }
    let Ok(pid) = arg.parse::<u32>() else {
        log::error("використання: tessel-guard.exe <pid> | --restore");
        return;
    };
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(h) => {
                log::info(format!("стежу за ядром pid {pid}"));
                WaitForSingleObject(h, INFINITE);
                let _ = CloseHandle(h);
            }
            Err(e) => log::warn(format!("не вдалося відкрити процес {pid}: {e} — перевіряю журнал одразу")),
        }
    }
    restore_now(Some(pid));
}
