//! tessel-shell — bar, dock, launcher and tray. Started by the core.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    tessel::win::harden_process();
    tessel::shell::main();
}
