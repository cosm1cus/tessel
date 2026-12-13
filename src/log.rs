//! Простий лог у файл %LOCALAPPDATA%\tessel\tessel.log (обрізається при старті, якщо > 4 МБ).

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

static FILE: Mutex<Option<File>> = Mutex::new(None);

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let d = base.join("tessel");
    let _ = std::fs::create_dir_all(&d);
    d
}

pub fn init(name: &str) {
    let path = data_dir().join(format!("{name}.log"));
    if std::fs::metadata(&path).map(|m| m.len() > 4 * 1024 * 1024).unwrap_or(false) {
        let _ = std::fs::rename(&path, data_dir().join(format!("{name}.old.log")));
    }
    if let Ok(f) = OpenOptions::new().create(true).append(true).open(&path) {
        *FILE.lock().unwrap() = Some(f);
    }
    info(format!("===== старт {name} {} =====", env!("CARGO_PKG_VERSION")));
}

fn stamp() -> String {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!("{:02}:{:02}:{:02}.{:03}", st.wHour, st.wMinute, st.wSecond, st.wMilliseconds)
}

fn write(level: &str, msg: &str) {
    let line = format!("{} {level} {msg}\n", stamp());
    if cfg!(debug_assertions) {
        eprint!("{line}");
    }
    if let Ok(mut g) = FILE.lock()
        && let Some(f) = g.as_mut()
    {
        let _ = f.write_all(line.as_bytes());
    }
}

pub fn info(msg: impl AsRef<str>) {
    write("INFO ", msg.as_ref());
}

pub fn warn(msg: impl AsRef<str>) {
    write("WARN ", msg.as_ref());
}

pub fn error(msg: impl AsRef<str>) {
    write("ERROR", msg.as_ref());
}

pub fn debug(msg: impl AsRef<str>) {
    if crate::config::verbose() {
        write("DEBUG", msg.as_ref());
    }
}
