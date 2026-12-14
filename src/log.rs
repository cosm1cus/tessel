//! Simple file log at %LOCALAPPDATA%\tessel\<name>.log.
//! Every line starts with the local date and time. When the file grows past 4 MB
//! (at startup or while running) it becomes <name>.old.log and a fresh file is started,
//! so at most ~8 MB per program stays on disk.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;

/// Size at which the log is rotated.
const MAX_LEN: u64 = 4 * 1024 * 1024;

struct Sink {
    file: Option<File>,
    path: PathBuf,
    len: u64,
}

static SINK: Mutex<Option<Sink>> = Mutex::new(None);

pub fn data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    let d = base.join("tessel");
    let _ = std::fs::create_dir_all(&d);
    d
}

/// `name.log` → `name.old.log`.
fn old_path(path: &std::path::Path) -> PathBuf {
    path.with_extension("old.log")
}

fn open(path: &std::path::Path) -> Option<File> {
    OpenOptions::new().create(true).append(true).open(path).ok()
}

pub fn init(name: &str) {
    let path = data_dir().join(format!("{name}.log"));
    if std::fs::metadata(&path).map(|m| m.len() > MAX_LEN).unwrap_or(false) {
        let _ = std::fs::rename(&path, old_path(&path));
    }
    if let Some(file) = open(&path) {
        let len = file.metadata().map(|m| m.len()).unwrap_or(0);
        *SINK.lock().unwrap() = Some(Sink { file: Some(file), path, len });
    }
    info(format!("===== start {name} {} =====", env!("CARGO_PKG_VERSION")));
}

fn stamp() -> String {
    let st = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
        st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond, st.wMilliseconds
    )
}

/// Moves a full log aside and starts a new one (the handle is closed first:
/// Windows refuses to rename an open file).
fn rotate(s: &mut Sink) {
    s.file = None;
    let old = old_path(&s.path);
    let _ = std::fs::remove_file(&old);
    let _ = std::fs::rename(&s.path, &old);
    s.file = open(&s.path);
    s.len = 0;
}

fn write(level: &str, msg: &str) {
    let line = format!("{} {level} {msg}\n", stamp());
    if cfg!(debug_assertions) {
        eprint!("{line}");
    }
    if let Ok(mut g) = SINK.lock()
        && let Some(s) = g.as_mut()
    {
        if s.len + line.len() as u64 > MAX_LEN {
            rotate(s);
            let note = format!("{} INFO  ----- log rotated, the previous part is {} -----\n", stamp(), old_path(&s.path).display());
            if let Some(f) = s.file.as_mut()
                && f.write_all(note.as_bytes()).is_ok()
            {
                s.len += note.len() as u64;
            }
        }
        if let Some(f) = s.file.as_mut()
            && f.write_all(line.as_bytes()).is_ok()
        {
            s.len += line.len() as u64;
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_moves_the_file_aside() {
        let dir = std::env::temp_dir().join(format!("tessel-log-test-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("t.log");
        let _ = std::fs::remove_file(old_path(&path));
        std::fs::write(&path, "old line\n").unwrap();
        let mut s = Sink { file: open(&path), path: path.clone(), len: 9 };
        rotate(&mut s);
        s.file.as_mut().unwrap().write_all(b"new line\n").unwrap();
        drop(s);
        assert_eq!(std::fs::read_to_string(old_path(&path)).unwrap(), "old line\n");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "new line\n");
        assert_eq!(old_path(&path).file_name().unwrap(), "t.old.log");
        assert_eq!(stamp().len(), "2026-12-14 03:24:36.503".len());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
