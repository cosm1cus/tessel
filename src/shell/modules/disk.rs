//! disk module: free disk space. Polled on its own thread, so a network drive
//! that has "gone to sleep" won't stall the bar.

use std::sync::Arc;
use std::time::Duration;

use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
use windows::core::PCWSTR;

use super::{Ctl, DiskInfo};

pub fn query(path: &str) -> Option<DiskInfo> {
    let p = crate::win::wide(path);
    let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
    unsafe {
        GetDiskFreeSpaceExW(PCWSTR(p.as_ptr()), Some(&mut avail), Some(&mut total), Some(&mut free)).ok()?;
    }
    (total > 0).then_some(DiskInfo { total, free: avail })
}

pub fn worker(ctl: Arc<Ctl>, path: String, interval: Duration) {
    loop {
        let info = query(&path);
        if ctl.stopped() {
            break;
        }
        let key = path.clone();
        super::update(move |s| {
            if s.disk.get(&key) == info.as_ref() {
                return false;
            }
            match info {
                Some(i) => s.disk.insert(key, i),
                None => s.disk.remove(&key),
            };
            true
        });
        if !ctl.wait(interval) {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn system_drive_has_space() {
        let d = super::query("C:\\").unwrap();
        assert!(d.total > 0 && d.free <= d.total);
        assert!(super::query("C:\\definitely\\not\\here\\").is_none());
    }
}
