//! The size of a folder with everything inside it. One thread counts one folder at a time: the hovered one.
//! A new request, or `stop`, ends the count at the next entry, so moving through a list costs nothing.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

/// The cursor has to rest on a folder this long before it is read.
const REST: Duration = Duration::from_millis(150);
/// How often a long count reports what it has so far.
const REPORT: Duration = Duration::from_millis(250);

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DirSize {
    pub bytes: u64,
    /// Everything was counted (not a report on the way).
    pub done: bool,
    /// Folders that could not be read (no access): the real size is larger.
    pub skipped: u32,
    pub took: Duration,
}

/// A size on screen and when it was counted.
pub struct Known {
    pub size: DirSize,
    pub at: Instant,
    /// Something changed in or near the folder since.
    pub stale: bool,
}

impl Known {
    /// Time to count again. A folder that takes long to read is read less often.
    pub fn due(&self) -> bool {
        let wait = if self.stale { (self.size.took * 3).max(Duration::from_secs(1)) } else { (self.size.took * 20).max(Duration::from_secs(10)) };
        self.size.done && self.at.elapsed() > wait
    }
}

struct Shared {
    want: Mutex<Option<PathBuf>>,
    wake: Condvar,
    /// Changes with every request: a running count with an older number stops.
    turn: AtomicU64,
    /// Held while folders are being read.
    reading: Mutex<()>,
}

pub struct Sizer(Arc<Shared>);

impl Sizer {
    pub fn new(notify: impl Fn(PathBuf, DirSize) + Send + 'static) -> Sizer {
        let sh = Arc::new(Shared { want: Mutex::new(None), wake: Condvar::new(), turn: AtomicU64::new(0), reading: Mutex::new(()) });
        let s = sh.clone();
        std::thread::spawn(move || {
            unsafe {
                use windows::Win32::System::Threading::*;
                let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
            }
            loop {
                let (path, turn) = {
                    let mut w = s.want.lock().unwrap();
                    loop {
                        let turn = s.turn.load(Ordering::SeqCst);
                        if w.is_none() {
                            w = s.wake.wait(w).unwrap();
                            continue;
                        }
                        w = s.wake.wait_timeout(w, REST).unwrap().0;
                        if s.turn.load(Ordering::SeqCst) == turn
                            && let Some(p) = w.take()
                        {
                            break (p, turn);
                        }
                    }
                };
                let _reading = s.reading.lock().unwrap();
                let go = || s.turn.load(Ordering::SeqCst) == turn;
                if let Some(size) = measure(&path, &go, |part| notify(path.clone(), part)) {
                    notify(path, size);
                }
            }
        });
        Sizer(sh)
    }

    /// Count this folder now instead of the last one; None: nothing.
    pub fn want(&self, p: Option<PathBuf>) {
        let mut w = self.0.want.lock().unwrap();
        self.0.turn.fetch_add(1, Ordering::SeqCst);
        *w = p;
        self.0.wake.notify_one();
    }

    /// Stop and wait until no folder is open: Windows refuses to rename or delete a folder being read.
    pub fn stop(&self) {
        self.want(None);
        drop(self.0.reading.lock().unwrap());
    }
}

/// Sum of the files in `root` and below. Links and junctions inside are not followed: what they point to is
/// elsewhere. None when `go` said to stop.
fn measure(root: &Path, go: &dyn Fn() -> bool, mut report: impl FnMut(DirSize)) -> Option<DirSize> {
    let start = Instant::now();
    let mut last = start;
    let mut s = DirSize::default();
    let mut stack = vec![root.to_path_buf()];
    while let Some(d) = stack.pop() {
        if !go() {
            return None;
        }
        let Ok(rd) = std::fs::read_dir(&d) else {
            s.skipped += 1;
            continue;
        };
        for e in rd.flatten() {
            if !go() {
                return None;
            }
            // both come from the directory listing itself: no extra disk access per entry
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_dir() {
                stack.push(e.path());
            } else if !ft.is_symlink()
                && let Ok(md) = e.metadata()
            {
                s.bytes += md.len();
            }
        }
        if last.elapsed() >= REPORT {
            last = Instant::now();
            report(s);
        }
    }
    s.done = true;
    s.took = start.elapsed();
    Some(s)
}

/// Only folders on this computer's own disks are counted: over a network it would take minutes.
pub fn countable(p: &Path) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    const DRIVE_REMOTE: u32 = 4;
    if p.parent().is_none() || super::find::is_find(p) || super::sftp::is_remote(p) || super::archive::is_virtual(p) {
        return false;
    }
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    if b.len() < 3 || b[1] != b':' {
        return false;
    }
    let root = crate::win::wide(&s[..3]);
    unsafe { GetDriveTypeW(windows::core::PCWSTR(root.as_ptr())) != DRIVE_REMOTE }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("tessel-size-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("a\\b\\c")).unwrap();
        std::fs::write(d.join("top.txt"), [0; 10]).unwrap();
        std::fs::write(d.join("a\\one.bin"), [0; 1000]).unwrap();
        std::fs::write(d.join("a\\b\\c\\deep.bin"), vec![0; 50_000]).unwrap();
        d
    }

    #[test]
    fn counts_everything_below() {
        let d = tree("all");
        // a junction back to the top would make it endless
        let _ = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(d.join("a\\loop")).arg(&d).output();
        assert!(d.join("a\\loop").exists(), "the junction was made");
        let s = measure(&d, &|| true, |_| {}).unwrap();
        assert_eq!((s.bytes, s.done, s.skipped), (51_010, true, 0));
        assert_eq!(measure(&d, &|| false, |_| {}), None, "stops when told to");
        assert_eq!(measure(&d.join("missing"), &|| true, |_| {}).unwrap().skipped, 1);
        std::fs::remove_dir(d.join("a\\loop")).unwrap();
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_the_last_request_is_counted() {
        let d = tree("last");
        let (tx, rx) = std::sync::mpsc::channel();
        let s = Sizer::new(move |p, z| {
            let _ = tx.send((p, z.bytes));
        });
        s.want(Some(d.clone()));
        s.want(Some(d.join("a")));
        assert_eq!(rx.recv_timeout(Duration::from_secs(10)).unwrap(), (d.join("a"), 51_000));
        s.want(Some(d.clone()));
        s.stop();
        assert!(rx.recv_timeout(REST * 3).is_err(), "stopped before it started");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn what_is_countable() {
        assert!(countable(Path::new("C:\\Windows")));
        assert!(!countable(Path::new("C:\\")), "a drive shows its own numbers");
        assert!(!countable(Path::new("\\\\server\\share\\x")));
        assert!(!countable(Path::new("")));
    }

    #[test]
    fn slow_folders_are_counted_less_often() {
        let k = |ago: u64, took: u64, stale: bool| {
            let size = DirSize { done: true, took: Duration::from_secs(took), ..Default::default() };
            Known { size, at: Instant::now().checked_sub(Duration::from_secs(ago)).unwrap(), stale }.due()
        };
        assert!(!k(5, 0, false) && k(11, 0, false));
        assert!(!k(60, 10, false) && k(201, 10, false));
        assert!(k(2, 0, true) && !k(20, 10, true));
    }
}
