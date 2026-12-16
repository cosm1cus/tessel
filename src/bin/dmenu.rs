//! tessel-dmenu — lines from stdin → pick one in the launcher window → stdout (like `wofi --dmenu`).
//! A console program (so pipes work in PowerShell / cmd); the Tessel core is not required.

fn main() {
    tessel::win::harden_process();
    std::process::exit(tessel::shell::dmenu::run());
}
