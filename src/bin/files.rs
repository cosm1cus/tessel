//! tessel-files: the keyboard-first file manager (see `tessel::files`).
#![windows_subsystem = "windows"]

fn main() {
    std::process::exit(tessel::files::run());
}
