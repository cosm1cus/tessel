//! Guard: waits for the core to exit and, if it crashed, brings back hidden windows and the taskbar.
//! Test 1: windows hidden via SetCloak stay hidden after the process dies.
//!
//! tessel-guard.exe <pid>      — watch the core
//! tessel-guard.exe --restore  — emergency-restore everything from the journal now

#![windows_subsystem = "windows"]

use windows::Win32::Foundation::*;
use windows::Win32::System::Threading::*;

use tessel::journal::{Journal, journal_path};
use tessel::{cloak, log, recovery};

fn restore_now(expect_pid: Option<u32>) {
    let Some(mut data) = Journal::read() else {
        log::info("no journal — nothing to restore");
        return;
    };
    if let Some(pid) = expect_pid
        && data.pid != pid
    {
        log::info(format!("journal belongs to another run (pid {}), leaving it alone", data.pid));
        return;
    }
    if data.clean {
        log::info("core exited cleanly");
        return;
    }
    log::warn(format!("core (pid {}) crashed — restoring", data.pid));
    recovery::restore(&data);
    data.cloaked.clear();
    data.taskbar_hidden = false;
    data.clean = true;
    if let Ok(text) = serde_json::to_string_pretty(&data) {
        let _ = std::fs::write(journal_path(), text);
    }
}

fn main() {
    tessel::win::harden_process();
    log::init("tessel-guard");
    cloak::com_init_mta();
    let arg = std::env::args().nth(1).unwrap_or_default();
    if arg == "--restore" {
        restore_now(None);
        return;
    }
    let Ok(pid) = arg.parse::<u32>() else {
        log::error("usage: tessel-guard.exe <pid> | --restore");
        return;
    };
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(h) => {
                log::info(format!("watching core pid {pid}"));
                WaitForSingleObject(h, INFINITE);
                let _ = CloseHandle(h);
            }
            Err(e) => log::warn(format!("failed to open process {pid}: {e} — checking the journal right away")),
        }
    }
    restore_now(Some(pid));
}
