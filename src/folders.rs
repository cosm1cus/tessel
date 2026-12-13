//! Folder index of all NTFS drives (like Everything): the MFT is read once via
//! FSCTL_ENUM_USN_DATA, then changes arrive from the USN journal. The index is saved to disk
//! (`folders-X.bin`), so the next start only reads the journal from the saved position.
//! Requires admin rights, which is why the index lives in the core and the launcher queries it over IPC.
//!
//! Memory: a 24-byte entry per folder + its name in a shared buffer.

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::DeviceIoControl;
use windows::Win32::System::Ioctl::*;
use windows::Win32::System::Threading::*;
use windows::core::PCWSTR;

use crate::ipc::{self, Event, FolderHit};
use crate::log;
use crate::win::wide;

const DELETED: u8 = 1;
const HIDDEN: u8 = 2;

#[derive(Clone, Copy)]
struct Ent {
    frn: u64,
    parent: u64,
    off: u32,
    len: u16,
    flags: u8,
}

struct Vol {
    drive: char,
    h: HANDLE,
    journal: Option<u64>,
    next_usn: i64,
    /// MFT snapshot, sorted by frn.
    ents: Vec<Ent>,
    /// Created / renamed after the snapshot.
    extra: HashMap<u64, Ent>,
    names: String,
}

unsafe impl Send for Vol {}

impl Vol {
    fn get(&self, frn: u64) -> Option<&Ent> {
        if let Some(e) = self.extra.get(&frn) {
            return Some(e);
        }
        let i = self.ents.binary_search_by_key(&frn, |e| e.frn).ok()?;
        let e = &self.ents[i];
        (e.flags & DELETED == 0).then_some(e)
    }

    fn name(&self, e: &Ent) -> &str {
        &self.names[e.off as usize..e.off as usize + e.len as usize]
    }

    /// Full path; None if the chain breaks before the volume root (the parent was already deleted).
    fn path(&self, e: &Ent) -> Option<String> {
        let mut parts = vec![self.name(e)];
        let mut p = e.parent;
        for _ in 0..64 {
            match self.get(p) {
                Some(pe) => {
                    parts.push(self.name(pe));
                    p = pe.parent;
                }
                // NTFS root: MFT entry #5
                None if p & 0x0000_FFFF_FFFF_FFFF == 5 => break,
                None => return None,
            }
        }
        let mut s = format!("{}:", self.drive);
        for part in parts.iter().rev() {
            s.push('\\');
            s.push_str(part);
        }
        Some(s)
    }

    fn add_name(&mut self, name: &str) -> (u32, u16) {
        let off = self.names.len() as u32;
        self.names.push_str(name);
        (off, name.len().min(u16::MAX as usize) as u16)
    }

    fn remove(&mut self, frn: u64) {
        if self.extra.remove(&frn).is_none()
            && let Ok(i) = self.ents.binary_search_by_key(&frn, |e| e.frn)
        {
            self.ents[i].flags |= DELETED;
        }
    }

    fn upsert(&mut self, frn: u64, parent: u64, name: &str, flags: u8) {
        self.remove(frn);
        let (off, len) = self.add_name(name);
        self.extra.insert(frn, Ent { frn, parent, off, len, flags });
    }

    /// Merge journal changes into the main array and drop deleted entries and old names.
    fn compact(&mut self) {
        let live: Vec<Ent> = self
            .ents
            .iter()
            .filter(|e| e.flags & DELETED == 0 && !self.extra.contains_key(&e.frn))
            .chain(self.extra.values())
            .copied()
            .collect();
        let mut names = String::with_capacity(self.names.len());
        let mut ents = Vec::with_capacity(live.len());
        for e in live {
            let off = names.len() as u32;
            names.push_str(self.name(&e));
            ents.push(Ent { off, ..e });
        }
        ents.sort_unstable_by_key(|e| e.frn);
        self.ents = ents;
        self.names = names;
        self.extra.clear();
    }

    /// Snapshot for the cache (after compact). Format: header, 24-byte entries, UTF-8 names.
    fn encode(&self, serial: u32) -> Vec<u8> {
        let mut b = Vec::with_capacity(48 + self.ents.len() * 24 + self.names.len());
        b.extend_from_slice(CACHE_MAGIC);
        b.extend_from_slice(&serial.to_le_bytes());
        b.extend_from_slice(&self.journal.unwrap_or(0).to_le_bytes());
        b.extend_from_slice(&self.next_usn.to_le_bytes());
        b.extend_from_slice(&(self.ents.len() as u64).to_le_bytes());
        b.extend_from_slice(&(self.names.len() as u64).to_le_bytes());
        for e in &self.ents {
            b.extend_from_slice(&e.frn.to_le_bytes());
            b.extend_from_slice(&e.parent.to_le_bytes());
            b.extend_from_slice(&e.off.to_le_bytes());
            b.extend_from_slice(&e.len.to_le_bytes());
            b.extend_from_slice(&[e.flags & HIDDEN, 0]);
        }
        b.extend_from_slice(self.names.as_bytes());
        b
    }
}

const CACHE_MAGIC: &[u8; 8] = b"TSLFDIR1";

struct Cached {
    serial: u32,
    journal: u64,
    next_usn: i64,
    ents: Vec<Ent>,
    names: String,
}

fn decode(b: &[u8]) -> Option<Cached> {
    let u64_at = |i: usize| Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?));
    if b.get(..8)? != CACHE_MAGIC {
        return None;
    }
    let serial = u32::from_le_bytes(b.get(8..12)?.try_into().ok()?);
    let journal = u64_at(12)?;
    let next_usn = u64_at(20)? as i64;
    let n = u64_at(28)? as usize;
    let nl = u64_at(36)? as usize;
    let body: usize = 44;
    let names_at = body.checked_add(n.checked_mul(24)?)?;
    if b.len() != names_at.checked_add(nl)? {
        return None;
    }
    let names = String::from_utf8(b[names_at..].to_vec()).ok()?;
    let mut ents = Vec::with_capacity(n);
    for c in b[body..names_at].as_chunks::<24>().0 {
        let e = Ent {
            frn: u64::from_le_bytes(c[0..8].try_into().ok()?),
            parent: u64::from_le_bytes(c[8..16].try_into().ok()?),
            off: u32::from_le_bytes(c[16..20].try_into().ok()?),
            len: u16::from_le_bytes(c[20..22].try_into().ok()?),
            flags: c[22],
        };
        let end = (e.off as usize).checked_add(e.len as usize)?;
        if end > names.len() || !names.is_char_boundary(e.off as usize) || !names.is_char_boundary(end) {
            return None;
        }
        ents.push(e);
    }
    Some(Cached { serial, journal, next_usn, ents, names })
}

fn cache_path(drive: char) -> std::path::PathBuf {
    log::data_dir().join(format!("folders-{drive}.bin"))
}

fn volume_serial(drive: char) -> u32 {
    let root = wide(&format!("{drive}:\\"));
    let mut serial = 0u32;
    unsafe {
        let _ = GetVolumeInformationW(PCWSTR(root.as_ptr()), None, Some(&mut serial), None, None, None);
    }
    serial
}

/// Write the volume cache (temp file + rename, so a broken one is never left behind).
fn save(v: &mut Vol) {
    if v.journal.is_none() {
        return;
    }
    v.compact();
    let bytes = v.encode(volume_serial(v.drive));
    let path = cache_path(v.drive);
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, &bytes).and_then(|_| std::fs::rename(&tmp, &path)).is_err() {
        log::warn(format!("folders: {}: failed to write the cache", v.drive));
    }
}

struct Index {
    vols: Vec<Vol>,
    status: String,
    /// `[launcher.folders] exclude`, lowercased: these folders are not shown.
    exclude: Vec<String>,
}

static INDEX: Mutex<Index> = Mutex::new(Index { vols: vec![], status: String::new(), exclude: vec![] });
static QUERIES: OnceLock<Mutex<Sender<(u64, String)>>> = OnceLock::new();

/// A request from the shell. The reply is Event::Folders over IPC.
pub fn query(id: u64, q: String) {
    if let Some(tx) = QUERIES.get() {
        let _ = tx.lock().unwrap().send((id, q));
    }
}

/// Start indexing (in the background) and the request thread.
pub fn start() {
    let (tx, rx) = channel();
    if QUERIES.set(Mutex::new(tx)).is_err() {
        return;
    }
    INDEX.lock().unwrap().status = "indexing drives…".into();
    std::thread::Builder::new().name("folders-query".into()).spawn(move || query_loop(rx)).ok();
    std::thread::Builder::new().name("folders-index".into()).spawn(index_loop).ok();
}

fn query_loop(rx: Receiver<(u64, String)>) {
    while let Ok(mut req) = rx.recv() {
        // typing is faster than searching: answer only the latest request
        while let Ok(r) = rx.try_recv() {
            req = r;
        }
        let (id, q) = req;
        let t = Instant::now();
        let (hits, status) = {
            let idx = INDEX.lock().unwrap();
            (search(&idx, &q, 40), idx.status.clone())
        };
        if t.elapsed() > Duration::from_millis(80) {
            log::info(format!("folders: \"{q}\": {} in {} ms", hits.len(), t.elapsed().as_millis()));
        }
        ipc::broadcast(&Event::Folders { id, hits, status });
    }
}

// ---------- indexing ----------

fn index_loop() {
    // Lower priority for the CPU only. THREAD_MODE_BACKGROUND does not fit here:
    // it also drops disk I/O to the lowest priority, and at system startup reading the MFT takes a minute.
    unsafe {
        let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
    let t = Instant::now();
    let mut total = 0;
    // [launcher.folders]: drives are read at startup, exclusions also later when the config changes
    let (cfg, _) = crate::config::Config::load();
    let only = cfg.launcher.folders.drive_letters();
    INDEX.lock().unwrap().exclude = cfg.launcher.folders.exclude_lower();
    let mut cfg_stamp = config_stamp();
    for drive in ntfs_drives().into_iter().filter(|d| only.is_empty() || only.contains(d)) {
        INDEX.lock().unwrap().status = format!("indexing {drive}:…");
        let td = Instant::now();
        match open(drive) {
            Ok((mut v, how)) => {
                total += v.ents.len();
                log::info(format!(
                    "folders: {drive}: {} in {} ms ({}), names {} KB, journal {}",
                    v.ents.len(),
                    td.elapsed().as_millis(),
                    how,
                    v.names.len() / 1024,
                    if v.journal.is_some() { "yes" } else { "no" }
                ));
                save(&mut v);
                INDEX.lock().unwrap().vols.push(v);
            }
            Err(e) => log::warn(format!("folders: {drive}: {e}")),
        }
    }
    {
        let mut idx = INDEX.lock().unwrap();
        idx.status = if idx.vols.is_empty() {
            "Folder search needs admin rights to read NTFS drives: run Tessel as administrator (run-admin.cmd)".into()
        } else {
            String::new()
        };
    }
    log::info(format!("folders: indexed {total} in {:.1} s", t.elapsed().as_secs_f32()));
    // from here on only journal changes; the cache is rewritten every 10 min if anything changed
    let mut last_save = Instant::now();
    loop {
        std::thread::sleep(Duration::from_secs(2));
        let stamp = config_stamp();
        let exclude = (stamp != cfg_stamp).then(|| crate::config::Config::load().0.launcher.folders.exclude_lower());
        cfg_stamp = stamp;
        let mut idx = INDEX.lock().unwrap();
        if let Some(ex) = exclude {
            idx.exclude = ex;
        }
        for v in idx.vols.iter_mut() {
            read_journal(v);
        }
        if last_save.elapsed() > Duration::from_secs(600) {
            last_save = Instant::now();
            for v in idx.vols.iter_mut().filter(|v| !v.extra.is_empty()) {
                save(v);
            }
        }
    }
}

/// Open a volume: from the cache if the USN journal still remembers the saved position, otherwise a full MFT scan.
fn open(drive: char) -> Result<(Vol, &'static str), String> {
    let (h, journal) = open_volume(drive)?;
    if let (Some(j), Ok(bytes)) = (journal, std::fs::read(cache_path(drive)))
        && let Some(c) = decode(&bytes)
        && c.serial == volume_serial(drive)
        && c.journal == j.UsnJournalID
        && c.next_usn >= j.LowestValidUsn
        && c.next_usn <= j.NextUsn
    {
        let mut v = Vol { drive, h, journal: Some(c.journal), next_usn: c.next_usn, ents: c.ents, extra: HashMap::new(), names: c.names };
        // catch up on everything that changed while Tessel was not running
        let mut prev = i64::MIN;
        while v.journal.is_some() && v.next_usn != prev {
            prev = v.next_usn;
            read_journal(&mut v);
        }
        if v.journal.is_some() {
            return Ok((v, "from cache"));
        }
        log::warn(format!("folders: {drive}: cache is stale, scanning the MFT"));
    }
    Ok((scan(drive, h, journal)?, "MFT scan"))
}

fn config_stamp() -> Option<std::time::SystemTime> {
    std::fs::metadata(crate::config::config_path()).and_then(|m| m.modified()).ok()
}

fn ntfs_drives() -> Vec<char> {
    let mask = unsafe { GetLogicalDrives() };
    let mut out = vec![];
    for i in 0..26 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let d = (b'A' + i as u8) as char;
        let root = wide(&format!("{d}:\\"));
        unsafe {
            if GetDriveTypeW(PCWSTR(root.as_ptr())) != 3 {
                continue; // DRIVE_FIXED
            }
            let mut fs = [0u16; 32];
            if GetVolumeInformationW(PCWSTR(root.as_ptr()), None, None, None, None, Some(&mut fs)).is_ok()
                && String::from_utf16_lossy(&fs).trim_end_matches('\0') == "NTFS"
            {
                out.push(d);
            }
        }
    }
    out
}

fn ioctl<I, O>(h: HANDLE, code: u32, input: &I, out: &mut [O]) -> Option<usize> {
    let mut n = 0u32;
    unsafe {
        DeviceIoControl(
            h,
            code,
            Some(input as *const I as *const _),
            std::mem::size_of::<I>() as u32,
            Some(out.as_mut_ptr() as *mut _),
            std::mem::size_of_val(out) as u32,
            Some(&mut n),
            None,
        )
        .ok()?;
    }
    Some(n as usize)
}

/// Parse USN_RECORD_V2 folder records in the buffer after the first 8 bytes
/// (names are decoded for folders only: the MFT holds dozens of times more files).
fn records(buf: &[u8], n: usize, mut f: impl FnMut(&USN_RECORD_V2, String)) {
    let mut pos = 8;
    while pos + std::mem::size_of::<USN_RECORD_V2>() <= n {
        let r = unsafe { &*(buf.as_ptr().add(pos) as *const USN_RECORD_V2) };
        if r.RecordLength == 0 {
            break;
        }
        if r.MajorVersion == 2 && r.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
            let p = unsafe { buf.as_ptr().add(pos + r.FileNameOffset as usize) as *const u16 };
            let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, r.FileNameLength as usize / 2) });
            f(r, name);
        }
        pos += r.RecordLength as usize;
    }
}

fn flags_of(attrs: u32) -> u8 {
    if attrs & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0 { HIDDEN } else { 0 }
}

fn open_volume(drive: char) -> Result<(HANDLE, Option<USN_JOURNAL_DATA_V0>), String> {
    let path = wide(&format!("\\\\.\\{drive}:"));
    let h = unsafe {
        CreateFileW(
            PCWSTR(path.as_ptr()),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            None,
            OPEN_EXISTING,
            FILE_FLAGS_AND_ATTRIBUTES(0),
            None,
        )
    }
    .map_err(|e| format!("could not open the volume ({e})"))?;
    let mut jd = [USN_JOURNAL_DATA_V0::default()];
    let journal = ioctl(h, FSCTL_QUERY_USN_JOURNAL, &(), &mut jd).map(|_| jd[0]);
    Ok((h, journal))
}

fn scan(drive: char, h: HANDLE, journal: Option<USN_JOURNAL_DATA_V0>) -> Result<Vol, String> {
    let mut v = Vol {
        drive,
        h,
        journal: journal.map(|j| j.UsnJournalID),
        next_usn: journal.map(|j| j.NextUsn).unwrap_or(0),
        ents: Vec::with_capacity(200_000),
        extra: HashMap::new(),
        names: String::with_capacity(4 << 20),
    };
    let mut med = MFT_ENUM_DATA_V0 { StartFileReferenceNumber: 0, LowUsn: 0, HighUsn: journal.map(|j| j.NextUsn).unwrap_or(i64::MAX) };
    let mut buf = vec![0u8; 1 << 20];
    while let Some(n) = ioctl(h, FSCTL_ENUM_USN_DATA, &med, &mut buf) {
        if n <= 8 {
            break;
        }
        let mut dirs = vec![];
        records(&buf, n, |r, name| {
            if r.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 && !name.starts_with('$') {
                dirs.push((r.FileReferenceNumber, r.ParentFileReferenceNumber, flags_of(r.FileAttributes), name));
            }
        });
        for (frn, parent, flags, name) in dirs {
            let (off, len) = v.add_name(&name);
            v.ents.push(Ent { frn, parent, off, len, flags });
        }
        med.StartFileReferenceNumber = u64::from_le_bytes(buf[..8].try_into().unwrap());
    }
    v.ents.sort_unstable_by_key(|e| e.frn);
    v.ents.shrink_to_fit();
    v.names.shrink_to_fit();
    Ok(v)
}

fn read_journal(v: &mut Vol) {
    let Some(jid) = v.journal else { return };
    let mut buf = vec![0u8; 64 * 1024];
    for _ in 0..64 {
        let rd = READ_USN_JOURNAL_DATA_V0 {
            StartUsn: v.next_usn,
            ReasonMask: USN_REASON_FILE_CREATE | USN_REASON_FILE_DELETE | USN_REASON_RENAME_NEW_NAME,
            ReturnOnlyOnClose: 0,
            Timeout: 0,
            BytesToWaitFor: 0,
            UsnJournalID: jid,
        };
        let Some(n) = ioctl(v.h, FSCTL_READ_USN_JOURNAL, &rd, &mut buf) else {
            // the journal was recreated / overflowed: the snapshot is stale, but we keep using it
            log::warn(format!("folders: {}: USN journal unavailable, updates stopped", v.drive));
            v.journal = None;
            return;
        };
        if n < 8 {
            return;
        }
        let next = i64::from_le_bytes(buf[..8].try_into().unwrap());
        let mut changes = vec![];
        records(&buf, n, |r, name| {
            if r.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0 {
                changes.push((r.Reason, r.FileReferenceNumber, r.ParentFileReferenceNumber, flags_of(r.FileAttributes), name));
            }
        });
        for (reason, frn, parent, flags, name) in changes {
            if reason & USN_REASON_FILE_DELETE != 0 {
                v.remove(frn);
            } else if !name.starts_with('$') {
                v.upsert(frn, parent, &name, flags);
            }
        }
        if next == v.next_usn {
            return;
        }
        v.next_usn = next;
        if n <= 8 {
            return;
        }
    }
}

// ---------- search ----------

/// Case-insensitive "contains"; no allocations for ASCII.
fn find_ci(hay: &str, needle_low: &str) -> Option<usize> {
    if hay.is_ascii() && needle_low.is_ascii() {
        let (h, n) = (hay.as_bytes(), needle_low.as_bytes());
        if n.len() > h.len() {
            return None;
        }
        (0..=h.len() - n.len()).find(|&i| h[i..i + n.len()].iter().zip(n).all(|(a, b)| a.to_ascii_lowercase() == *b))
    } else {
        hay.to_lowercase().find(needle_low)
    }
}

fn name_score(name: &str, tok: &str) -> Option<i32> {
    let i = find_ci(name, tok)?;
    let exact = name.len() == tok.len() || name.chars().count() == tok.chars().count();
    let at_word = i == 0 || !name.as_bytes().get(i - 1).map(|b| b.is_ascii_alphanumeric()).unwrap_or(false);
    Some(if exact {
        100
    } else if i == 0 {
        80
    } else if at_word {
        60
    } else {
        40
    })
}

const JUNK: &[(&str, i32)] = &[
    ("\\windows\\", 35),
    ("\\winsxs\\", 60),
    ("\\appdata\\", 25),
    ("\\programdata\\", 25),
    ("\\node_modules\\", 40),
    ("\\.git\\", 40),
    ("\\__pycache__", 40),
    ("\\site-packages\\", 30),
    ("\\.cargo\\registry", 30),
    ("\\.rustup\\", 30),
    ("\\target\\release\\", 20),
    ("\\target\\debug\\", 20),
    ("\\program files", 8),
    ("\\$recycle.bin", 60),
    ("\\system volume information", 60),
];

fn search(idx: &Index, q: &str, limit: usize) -> Vec<FolderHit> {
    let mut hits = search_one(idx, q, limit);
    if hits.len() < 5 {
        // typed in the wrong keyboard layout or in Cyrillic
        for alt in crate::shell::fuzzy::variants(q) {
            for h in search_one(idx, &alt, limit) {
                if !hits.iter().any(|x| x.path == h.path) {
                    hits.push(FolderHit { score: h.score - 8, ..h });
                }
            }
        }
        hits.sort_by_key(|h| std::cmp::Reverse(h.score));
        hits.truncate(limit);
    }
    hits
}

fn search_one(idx: &Index, q: &str, limit: usize) -> Vec<FolderHit> {
    let low = q.to_lowercase();
    let toks: Vec<&str> = low.split(|c: char| c.is_whitespace() || c == '\\' || c == '/').filter(|t| !t.is_empty()).collect();
    let Some(main) = toks.iter().copied().max_by_key(|t| t.len()) else { return vec![] };
    // candidates by folder name
    let mut cand: Vec<(i32, usize, Ent)> = vec![];
    for (vi, v) in idx.vols.iter().enumerate() {
        let mut take = |e: &Ent| {
            if let Some(s) = name_score(v.name(e), main) {
                cand.push((s - if e.flags & HIDDEN != 0 { 20 } else { 0 }, vi, *e));
            }
        };
        for e in v.ents.iter().filter(|e| e.flags & DELETED == 0 && !v.extra.contains_key(&e.frn)) {
            take(e);
        }
        for e in v.extra.values() {
            take(e);
        }
    }
    cand.sort_unstable_by_key(|c| std::cmp::Reverse(c.0));
    cand.truncate(20_000);
    let mut out: Vec<FolderHit> = vec![];
    for (s, vi, e) in cand {
        let v = &idx.vols[vi];
        let Some(path) = v.path(&e) else { continue };
        let plow = path.to_lowercase();
        if !toks.iter().all(|t| plow.contains(t)) || crate::shell::launcher_cfg::excluded(&plow, &idx.exclude) {
            continue;
        }
        let depth = path.matches('\\').count() as i32;
        let junk: i32 = JUNK.iter().filter(|(p, _)| plow.contains(p)).map(|(_, w)| *w).sum();
        out.push(FolderHit { score: s - depth * 2 - junk, path });
    }
    out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.len().cmp(&b.path.len())));
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vol() -> Vol {
        let mut v = Vol {
            drive: 'D',
            h: HANDLE::default(),
            journal: None,
            next_usn: 0,
            ents: vec![],
            extra: HashMap::new(),
            names: String::new(),
        };
        // 5 = volume root; 10 04_Projects → 11 tessel → 12 src; 20 node_modules → 21 src
        for (frn, parent, name) in [(10, 5, "04_Projects"), (11, 10, "tessel"), (12, 11, "src"), (20, 11, "node_modules"), (21, 20, "src")] {
            let (off, len) = v.add_name(name);
            v.ents.push(Ent { frn, parent, off, len, flags: 0 });
        }
        v
    }

    #[test]
    fn paths_and_ranking() {
        let idx = Index { vols: vec![vol()], status: String::new(), exclude: vec![] };
        let h = search(&idx, "src", 10);
        assert_eq!(h[0].path, "D:\\04_Projects\\tessel\\src");
        assert_eq!(h.len(), 2);
        let h = search(&idx, "tessel src", 10);
        assert!(h.iter().all(|x| x.path.contains("tessel")));
        let h = search(&idx, "ЕУЫЫУД", 10); // "tessel" typed in the Cyrillic keyboard layout
        assert_eq!(h[0].path, "D:\\04_Projects\\tessel");
    }

    #[test]
    fn exclusions() {
        let mut idx = Index { vols: vec![vol()], status: String::new(), exclude: vec!["node_modules".into()] };
        let h = search(&idx, "src", 10);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].path, "D:\\04_Projects\\tessel\\src");
        idx.exclude = vec!["d:\\04_projects\\tessel".into()];
        assert!(search(&idx, "src", 10).is_empty());
        assert_eq!(search(&idx, "04_projects", 10).len(), 1);
    }

    #[test]
    fn cache_roundtrip() {
        let mut v = vol();
        v.journal = Some(77);
        v.next_usn = 123_456;
        v.upsert(12, 11, "джерело", HIDDEN);
        v.remove(21);
        v.compact();
        let c = decode(&v.encode(42)).expect("decode");
        assert_eq!((c.serial, c.journal, c.next_usn, c.ents.len()), (42, 77, 123_456, 4));
        let w = Vol { drive: 'D', h: HANDLE::default(), journal: Some(c.journal), next_usn: c.next_usn, ents: c.ents, extra: HashMap::new(), names: c.names };
        let idx = Index { vols: vec![w], status: String::new(), exclude: vec![] };
        assert_eq!(search(&idx, "джерело", 10)[0].path, "D:\\04_Projects\\tessel\\джерело");
        assert!(search(&idx, "src", 10).is_empty());
        // a corrupted file is rejected
        let mut b = v.encode(42);
        b.truncate(b.len() - 1);
        assert!(decode(&b).is_none());
    }

    #[test]
    fn journal_updates() {
        let mut v = vol();
        v.upsert(12, 11, "source", 0); // rename
        v.remove(20);
        v.upsert(30, 11, "docs", 0);
        let idx = Index { vols: vec![v], status: String::new(), exclude: vec![] };
        assert!(search(&idx, "src", 10).is_empty()); // node_modules deleted → its src is orphaned and not shown
        assert_eq!(search(&idx, "source", 10)[0].path, "D:\\04_Projects\\tessel\\source");
        assert_eq!(search(&idx, "docs", 10)[0].path, "D:\\04_Projects\\tessel\\docs");
    }
}
