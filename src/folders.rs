//! Folder and file index of all NTFS drives (like Everything): the MFT is read once via
//! FSCTL_ENUM_USN_DATA, then changes arrive from the USN journal. The index is saved to disk
//! (`folders-X.bin`), so the next start only reads the journal from the saved position. The file is
//! large (about 90 MB with files on a big drive), so it is written rarely: see `save_due`.
//! Requires admin rights, which is why the index lives in the core and the launcher queries it over IPC.
//!
//! Memory: a 24-byte entry per folder (and file, with `[launcher.folders] files = true`) + its name
//! in a shared buffer. The launcher searches folders, tessel-files searches both.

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
const DIR: u8 = 4;
/// `Vol::resolve` of a drive root.
const ROOT: u64 = u64::MAX;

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
    /// Files are indexed too (not only folders).
    files: bool,
    h: HANDLE,
    journal: Option<u64>,
    next_usn: i64,
    /// MFT snapshot, sorted by frn.
    ents: Vec<Ent>,
    /// Created / renamed after the snapshot.
    extra: HashMap<u64, Ent>,
    names: String,
    /// What the cache on the disk holds: the journal position, and when it was written.
    saved_usn: Option<i64>,
    saved_at: Instant,
    /// How many bytes of changes the journal keeps.
    journal_size: u64,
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

    /// The folder with this lower-case path ("d:\\a\\b"); `ROOT` for the drive itself.
    fn resolve(&self, low: &str) -> Option<u64> {
        let rest = low.get(2..)?.trim_matches('\\');
        if rest.is_empty() {
            return Some(ROOT);
        }
        let last = rest.rsplit('\\').next()?;
        let hit = |e: &&Ent| {
            e.flags & (DIR | DELETED) == DIR
                && self.name(e).to_lowercase() == last
                && self.path(e).is_some_and(|p| p.to_lowercase() == low)
        };
        self.ents.iter().filter(|e| !self.extra.contains_key(&e.frn)).find(hit).or_else(|| self.extra.values().find(hit)).map(|e| e.frn)
    }

    /// Is `e` somewhere below folder `dir` (`ROOT`: anywhere on the drive)?
    fn under(&self, e: &Ent, dir: u64) -> bool {
        let mut p = e.parent;
        for _ in 0..64 {
            if p == dir || (dir == ROOT && p & 0x0000_FFFF_FFFF_FFFF == 5) {
                return true;
            }
            match self.get(p) {
                Some(pe) => p = pe.parent,
                None => return false,
            }
        }
        false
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
        b.extend_from_slice(magic(self.files));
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
            b.extend_from_slice(&[e.flags & (HIDDEN | DIR), 0]);
        }
        b.extend_from_slice(self.names.as_bytes());
        b
    }
}

/// The cache format; folders only or folders and files (a cache of the other kind is rebuilt).
fn magic(files: bool) -> &'static [u8; 8] {
    if files { b"TSLFALL2" } else { b"TSLFDIR2" }
}

struct Cached {
    serial: u32,
    journal: u64,
    next_usn: i64,
    ents: Vec<Ent>,
    names: String,
}

fn decode(b: &[u8], files: bool) -> Option<Cached> {
    let u64_at = |i: usize| Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?));
    if b.get(..8)? != magic(files) {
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

/// Between two writes of a volume's cache, however busy the drive is.
const SAVE_GAP: Duration = Duration::from_secs(3 * 3600);

/// The cache has to be written only before the journal forgets the position saved in it: until then
/// the next start catches up from the journal. `saved` is that position, `next` the current one.
fn save_due(saved: Option<i64>, next: i64, journal_size: u64, since: Duration) -> bool {
    match saved {
        None => true,
        Some(s) => since >= SAVE_GAP && next.saturating_sub(s) as u64 > journal_size / 2,
    }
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
    // after a failure too: not again every few minutes
    v.saved_usn = Some(v.next_usn);
    v.saved_at = Instant::now();
}

struct Index {
    vols: Vec<Vol>,
    files: bool,
    status: String,
    /// `[launcher.folders] exclude`, lowercased: these folders are not shown.
    exclude: Vec<String>,
}

static INDEX: Mutex<Index> = Mutex::new(Index { vols: vec![], files: false, status: String::new(), exclude: vec![] });
static QUERIES: OnceLock<Mutex<Sender<Query>>> = OnceLock::new();

/// What to look for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Dirs,
    All,
}

#[derive(Debug)]
enum Query {
    /// The launcher: folders, the reply goes to every client (the shell).
    Folders { id: u64, q: String },
    /// tessel-files: files and folders, the reply goes to `client` only.
    Files { client: u64, id: u64, q: String, scope: Option<String>, limit: usize },
}

impl Query {
    /// Requests that replace each other (typing is faster than searching).
    fn key(&self) -> u64 {
        match self {
            Query::Folders { .. } => 0,
            Query::Files { client, .. } => *client,
        }
    }
}

/// A request from the shell. The reply is Event::Folders over IPC.
pub fn query(id: u64, q: String) {
    if let Some(tx) = QUERIES.get() {
        let _ = tx.lock().unwrap().send(Query::Folders { id, q });
    }
}

/// A file search from tessel-files. The reply is Event::Files to that client.
pub fn query_files(client: u64, id: u64, q: String, scope: Option<String>, limit: usize) {
    match QUERIES.get() {
        Some(tx) => {
            let _ = tx.lock().unwrap().send(Query::Files { client, id, q, scope, limit });
        }
        None => ipc::send_to(client, &Event::Files { id, hits: vec![], status: "the index is not running".into() }),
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

fn query_loop(rx: Receiver<Query>) {
    while let Ok(first) = rx.recv() {
        // typing is faster than searching: answer only the latest request of each asker
        let mut reqs = vec![first];
        while let Ok(r) = rx.try_recv() {
            reqs.retain(|x| x.key() != r.key());
            reqs.push(r);
        }
        for req in reqs {
            let t = Instant::now();
            let idx = INDEX.lock().unwrap();
            let status = idx.status.clone();
            match req {
                Query::Folders { id, q } => {
                    let hits = search(&idx, &Find { q: &q, kind: Kind::Dirs, scope: None }, 40);
                    drop(idx);
                    if t.elapsed() > Duration::from_millis(80) {
                        // what was typed stays out of the log
                        log::info(format!("folders: {} characters: {} in {} ms", q.chars().count(), hits.len(), t.elapsed().as_millis()));
                    }
                    ipc::broadcast(&Event::Folders { id, hits, status });
                }
                Query::Files { client, id, q, scope, limit } => {
                    let scope = scope.map(|s| s.trim_end_matches('\\').to_lowercase());
                    let root = scope.as_deref().map(|s| scope_root(&idx, s));
                    // a non-empty status with no hits tells tessel-files to walk the folder itself
                    let status = if !idx.files && !idx.vols.is_empty() {
                        "files are not indexed: set [launcher.folders] files = true".to_string()
                    } else if root == Some(None) && status.is_empty() {
                        "this folder is not in the drive index".to_string()
                    } else {
                        status
                    };
                    let f = Find { q: &q, kind: Kind::All, scope: scope.as_deref() };
                    let hits = match root {
                        Some(None) => vec![],
                        Some(r) => search_in(&idx, &f, r, limit.clamp(1, 2000)),
                        None => search_in(&idx, &f, None, limit.clamp(1, 2000)),
                    };
                    drop(idx);
                    if t.elapsed() > Duration::from_millis(150) {
                        log::info(format!("files: {} characters: {} in {} ms", q.chars().count(), hits.len(), t.elapsed().as_millis()));
                    }
                    ipc::send_to(client, &Event::Files { id, hits, status });
                }
            }
        }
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
    let files = cfg.launcher.folders.files;
    {
        let mut idx = INDEX.lock().unwrap();
        idx.exclude = cfg.launcher.folders.exclude_lower();
        idx.files = files;
    }
    let mut cfg_stamp = config_stamp();
    for drive in ntfs_drives().into_iter().filter(|d| only.is_empty() || only.contains(d)) {
        INDEX.lock().unwrap().status = format!("indexing {drive}:…");
        let td = Instant::now();
        match open(drive, files) {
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
                v.compact();
                // opened from the cache: it is good for the next start too
                if v.saved_usn.is_none_or(|s| v.next_usn.saturating_sub(s) as u64 > v.journal_size / 2) {
                    save(&mut v);
                }
                INDEX.lock().unwrap().vols.push(v);
            }
            Err(e) => log::warn(format!("folders: {drive}: {e}")),
        }
    }
    {
        let mut idx = INDEX.lock().unwrap();
        idx.status = if idx.vols.is_empty() {
            "The drive index needs admin rights to read NTFS drives: run Tessel as administrator".into()
        } else {
            String::new()
        };
    }
    log::info(format!("folders: indexed {total} in {:.1} s", t.elapsed().as_secs_f32()));
    // from here on only journal changes; every 10 min they are merged into the snapshot (in memory)
    let mut last_merge = Instant::now();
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
        if last_merge.elapsed() > Duration::from_secs(600) {
            last_merge = Instant::now();
            for v in idx.vols.iter_mut().filter(|v| !v.extra.is_empty()) {
                v.compact();
                if save_due(v.saved_usn, v.next_usn, v.journal_size, v.saved_at.elapsed()) {
                    save(v);
                }
            }
        }
    }
}

/// Open a volume: from the cache if the USN journal still remembers the saved position, otherwise a full MFT scan.
fn open(drive: char, files: bool) -> Result<(Vol, &'static str), String> {
    let (h, journal) = open_volume(drive)?;
    if let (Some(j), Ok(bytes)) = (journal, std::fs::read(cache_path(drive)))
        && let Some(c) = decode(&bytes, files)
        && c.serial == volume_serial(drive)
        && c.journal == j.UsnJournalID
        && c.next_usn >= j.LowestValidUsn
        && c.next_usn <= j.NextUsn
    {
        let mut v = Vol {
            drive,
            files,
            h,
            journal: Some(c.journal),
            next_usn: c.next_usn,
            ents: c.ents,
            extra: HashMap::new(),
            names: c.names,
            saved_usn: Some(c.next_usn),
            saved_at: Instant::now(),
            journal_size: j.MaximumSize,
        };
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
    Ok((scan(drive, h, journal, files)?, "MFT scan"))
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

/// Parse USN_RECORD_V2 records in the buffer after the first 8 bytes. Names are decoded for folders
/// only unless `files` (the MFT holds dozens of times more files).
fn records(buf: &[u8], n: usize, files: bool, mut f: impl FnMut(&USN_RECORD_V2, String)) {
    let mut pos = 8;
    while pos + std::mem::size_of::<USN_RECORD_V2>() <= n {
        let r = unsafe { &*(buf.as_ptr().add(pos) as *const USN_RECORD_V2) };
        if r.RecordLength == 0 {
            break;
        }
        if r.MajorVersion == 2 && (files || r.FileAttributes & FILE_ATTRIBUTE_DIRECTORY.0 != 0) {
            let p = unsafe { buf.as_ptr().add(pos + r.FileNameOffset as usize) as *const u16 };
            let name = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, r.FileNameLength as usize / 2) });
            f(r, name);
        }
        pos += r.RecordLength as usize;
    }
}

fn flags_of(attrs: u32) -> u8 {
    let hidden = if attrs & (FILE_ATTRIBUTE_HIDDEN.0 | FILE_ATTRIBUTE_SYSTEM.0) != 0 { HIDDEN } else { 0 };
    hidden | if attrs & FILE_ATTRIBUTE_DIRECTORY.0 != 0 { DIR } else { 0 }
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

fn scan(drive: char, h: HANDLE, journal: Option<USN_JOURNAL_DATA_V0>, files: bool) -> Result<Vol, String> {
    let mut v = Vol {
        drive,
        files,
        h,
        journal: journal.map(|j| j.UsnJournalID),
        next_usn: journal.map(|j| j.NextUsn).unwrap_or(0),
        ents: Vec::with_capacity(if files { 2_000_000 } else { 200_000 }),
        extra: HashMap::new(),
        names: String::with_capacity(if files { 32 << 20 } else { 4 << 20 }),
        saved_usn: None,
        saved_at: Instant::now(),
        journal_size: journal.map(|j| j.MaximumSize).unwrap_or(0),
    };
    let mut med = MFT_ENUM_DATA_V0 { StartFileReferenceNumber: 0, LowUsn: 0, HighUsn: journal.map(|j| j.NextUsn).unwrap_or(i64::MAX) };
    let mut buf = vec![0u8; 1 << 20];
    while let Some(n) = ioctl(h, FSCTL_ENUM_USN_DATA, &med, &mut buf) {
        if n <= 8 {
            break;
        }
        let mut dirs = vec![];
        records(&buf, n, files, |r, name| {
            // NTFS metadata ($MFT, $Extend…) lives at the root
            if !(name.starts_with('$') && r.ParentFileReferenceNumber & 0x0000_FFFF_FFFF_FFFF == 5) {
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
        records(&buf, n, v.files, |r, name| {
            changes.push((r.Reason, r.FileReferenceNumber, r.ParentFileReferenceNumber, flags_of(r.FileAttributes), name));
        });
        for (reason, frn, parent, flags, name) in changes {
            if reason & USN_REASON_FILE_DELETE != 0 {
                v.remove(frn);
            } else if !(name.starts_with('$') && parent & 0x0000_FFFF_FFFF_FFFF == 5) {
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

struct Find<'a> {
    q: &'a str,
    kind: Kind,
    /// Lower-case folder: only below it.
    scope: Option<&'a str>,
}

/// A folder of the index: its volume and entry (None: not indexed).
fn scope_root(idx: &Index, sc: &str) -> Option<(usize, u64)> {
    let d = sc.chars().next().map(|c| c.to_ascii_uppercase());
    let (vi, v) = idx.vols.iter().enumerate().find(|(_, v)| Some(v.drive) == d)?;
    Some((vi, v.resolve(sc)?))
}

fn search(idx: &Index, f: &Find, limit: usize) -> Vec<FolderHit> {
    match f.scope {
        None => search_in(idx, f, None, limit),
        Some(sc) => scope_root(idx, sc).map(|r| search_in(idx, f, Some(r), limit)).unwrap_or_default(),
    }
}

fn search_in(idx: &Index, f: &Find, root: Option<(usize, u64)>, limit: usize) -> Vec<FolderHit> {
    let mut hits = search_one(idx, f.q, f, root, limit);
    if hits.len() < 5 {
        // typed in the wrong keyboard layout or in Cyrillic
        for alt in crate::shell::fuzzy::variants(f.q) {
            for h in search_one(idx, &alt, f, root, limit) {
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

fn search_one(idx: &Index, q: &str, f: &Find, root: Option<(usize, u64)>, limit: usize) -> Vec<FolderHit> {
    let low = q.to_lowercase();
    let toks: Vec<&str> = low.split(|c: char| c.is_whitespace() || c == '\\' || c == '/').filter(|t| !t.is_empty()).collect();
    let Some(main) = toks.iter().copied().max_by_key(|t| t.len()) else { return vec![] };
    // over files a one-letter query matches millions of names
    if f.kind == Kind::All && f.scope.is_none() && main.chars().count() < 2 {
        return vec![];
    }
    // candidates by name
    let mut cand: Vec<(i32, usize, Ent)> = vec![];
    for (vi, v) in idx.vols.iter().enumerate().filter(|(vi, _)| root.is_none_or(|(r, _)| r == *vi)) {
        let mut take = |e: &Ent| {
            if f.kind == Kind::Dirs && e.flags & DIR == 0 {
                return;
            }
            if let Some(s) = name_score(v.name(e), main)
                && root.is_none_or(|(_, dir)| v.under(e, dir))
            {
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
    let keep = 20_000;
    if cand.len() > keep {
        cand.select_nth_unstable_by_key(keep, |c| std::cmp::Reverse(c.0));
        cand.truncate(keep);
    }
    cand.sort_unstable_by_key(|c| std::cmp::Reverse(c.0));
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
        // folders a little ahead of files with the same name
        let dir = e.flags & DIR != 0;
        out.push(FolderHit { score: s - depth * 2 - junk + if dir { 3 } else { 0 }, path, dir });
        if out.len() >= limit * 8 && out.len() >= 2000 {
            break;
        }
    }
    out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.len().cmp(&b.path.len())));
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cache is ~100 MB: writing it every 10 minutes was 13 GB a day.
    #[test]
    fn the_cache_is_written_rarely() {
        let (size, h) = (32 << 20, |n: u64| Duration::from_secs(n * 3600));
        assert!(save_due(None, 5, size, h(0)), "a fresh scan is worth keeping");
        assert!(!save_due(Some(0), 1000, size, h(100)), "the journal still has all of it");
        assert!(save_due(Some(0), 17 << 20, size, h(3)), "the journal is about to forget it");
        assert!(!save_due(Some(0), 1 << 40, size, h(2)), "a busy drive: not too often either");
    }

    fn dirs(q: &str) -> Find<'_> {
        Find { q, kind: Kind::Dirs, scope: None }
    }

    fn vol() -> Vol {
        let mut v = Vol {
            drive: 'D',
            files: true,
            saved_usn: None,
            saved_at: Instant::now(),
            journal_size: 32 << 20,
            h: HANDLE::default(),
            journal: None,
            next_usn: 0,
            ents: vec![],
            extra: HashMap::new(),
            names: String::new(),
        };
        // 5 = volume root; 10 Projects → 11 tessel → 12 src; 20 node_modules → 21 src
        for (frn, parent, name) in [(10, 5, "Projects"), (11, 10, "tessel"), (12, 11, "src"), (20, 11, "node_modules"), (21, 20, "src")] {
            let (off, len) = v.add_name(name);
            v.ents.push(Ent { frn, parent, off, len, flags: DIR });
        }
        // files: 30 tessel\src\main.rs, 31 tessel\readme.md, 32 node_modules\src (a file named like the folder)
        for (frn, parent, name) in [(30, 12, "main.rs"), (31, 11, "readme.md"), (32, 20, "srcfile.js")] {
            let (off, len) = v.add_name(name);
            v.ents.push(Ent { frn, parent, off, len, flags: 0 });
        }
        v.ents.sort_unstable_by_key(|e| e.frn);
        v
    }

    fn idx(v: Vol) -> Index {
        Index { vols: vec![v], files: true, status: String::new(), exclude: vec![] }
    }

    /// `cargo test --release --lib folders::tests::bench -- --ignored --nocapture`
    #[test]
    #[ignore]
    fn bench() {
        let mut v = vol();
        let words = ["report", "invoice", "photo", "main", "index", "lib", "test", "config", "readme", "data"];
        for i in 0..3_000_000u64 {
            let name = format!("{}_{}.{}", words[(i % 10) as usize], i, if i % 3 == 0 { "rs" } else { "txt" });
            let (off, len) = v.add_name(&name);
            v.ents.push(Ent { frn: 1000 + i, parent: 100 + i % 50_000, off, len, flags: 0 });
        }
        for i in 0..50_000u64 {
            let (off, len) = v.add_name(&format!("dir{i}"));
            v.ents.push(Ent { frn: 100 + i, parent: 12, off, len, flags: DIR });
        }
        v.ents.sort_unstable_by_key(|e| e.frn);
        println!("names {} MB, entries {} MB", v.names.len() >> 20, (v.ents.len() * std::mem::size_of::<Ent>()) >> 20);
        let idx = idx(v);
        for q in ["invoice_12345", "report", "photo 77", "zzz", "dir49999"] {
            let t = Instant::now();
            let h = search(&idx, &Find { q, kind: Kind::All, scope: None }, 300);
            println!("{q:>14}: {:>4} hits in {:>4} ms", h.len(), t.elapsed().as_millis());
        }
        let t = Instant::now();
        let h = search(&idx, &Find { q: "report", kind: Kind::All, scope: Some("d:\\projects\\tessel\\src\\dir7") }, 300);
        println!("scoped report: {} hits in {} ms", h.len(), t.elapsed().as_millis());
        let t = Instant::now();
        let h = search(&idx, &Find { q: "report", kind: Kind::All, scope: Some("d:\\projects\\tessel\\src") }, 300);
        println!("scoped report: {} hits in {} ms", h.len(), t.elapsed().as_millis());
    }

    #[test]
    fn files_and_scope() {
        let idx = idx(vol());
        let all = |q, scope| search(&idx, &Find { q, kind: Kind::All, scope }, 10);
        let h = all("main", None);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].path, "D:\\Projects\\tessel\\src\\main.rs");
        assert!(!h[0].dir);
        assert!(search(&idx, &dirs("main"), 10).is_empty(), "the launcher sees folders only");
        let h = all("src", None);
        assert!(h[0].dir && h[0].path.ends_with("tessel\\src"), "folders first: {h:?}");
        assert!(h.iter().any(|x| x.path.ends_with("srcfile.js")));
        assert_eq!(all("readme", Some("d:\\projects\\tessel")).len(), 1);
        assert!(all("readme", Some("d:\\projects\\tessel\\src")).is_empty(), "outside the scope");
        assert!(all("src", Some("d:\\projects\\tes")).is_empty(), "a scope is a folder, not a prefix");
        assert!(all("r", None).is_empty(), "one letter over the whole index: nothing");
        assert_eq!(all("m", Some("d:\\projects\\tessel\\src")).len(), 1, "one letter inside a folder is fine");
    }

    #[test]
    fn paths_and_ranking() {
        let idx = idx(vol());
        let h = search(&idx, &dirs("src"), 10);
        assert_eq!(h[0].path, "D:\\Projects\\tessel\\src");
        assert_eq!(h.len(), 2);
        let h = search(&idx, &dirs("tessel src"), 10);
        assert!(h.iter().all(|x| x.path.contains("tessel")));
        let h = search(&idx, &dirs("ЕУЫЫУД"), 10); // "tessel" typed in the Cyrillic keyboard layout
        assert_eq!(h[0].path, "D:\\Projects\\tessel");
    }

    #[test]
    fn exclusions() {
        let mut idx = Index { exclude: vec!["node_modules".into()], ..idx(vol()) };
        let h = search(&idx, &dirs("src"), 10);
        assert_eq!(h.len(), 1);
        assert_eq!(h[0].path, "D:\\Projects\\tessel\\src");
        idx.exclude = vec!["d:\\projects\\tessel".into()];
        assert!(search(&idx, &dirs("src"), 10).is_empty());
        assert_eq!(search(&idx, &dirs("projects"), 10).len(), 1);
    }

    #[test]
    fn cache_roundtrip() {
        let mut v = vol();
        v.journal = Some(77);
        v.next_usn = 123_456;
        v.upsert(12, 11, "джерело", HIDDEN | DIR);
        v.remove(21);
        v.compact();
        assert!(decode(&v.encode(42), false).is_none(), "a cache with files is not a folders-only one");
        let c = decode(&v.encode(42), true).expect("decode");
        assert_eq!((c.serial, c.journal, c.next_usn, c.ents.len()), (42, 77, 123_456, 7));
        let w = Vol { drive: 'D', files: true, h: HANDLE::default(), journal: Some(c.journal), next_usn: c.next_usn, ents: c.ents, extra: HashMap::new(), names: c.names, saved_usn: Some(c.next_usn), saved_at: Instant::now(), journal_size: 32 << 20 };
        let idx = idx(w);
        assert_eq!(search(&idx, &dirs("джерело"), 10)[0].path, "D:\\Projects\\tessel\\джерело");
        assert_eq!(search(&idx, &Find { q: "main.rs", kind: Kind::All, scope: None }, 10)[0].path, "D:\\Projects\\tessel\\джерело\\main.rs");
        assert!(search(&idx, &dirs("src"), 10).is_empty());
        // a corrupted file is rejected
        let mut b = v.encode(42);
        b.truncate(b.len() - 1);
        assert!(decode(&b, true).is_none());
    }

    #[test]
    fn journal_updates() {
        let mut v = vol();
        v.upsert(12, 11, "source", DIR); // rename
        v.remove(20);
        v.upsert(40, 11, "docs", DIR);
        let idx = idx(v);
        assert!(search(&idx, &dirs("src"), 10).is_empty()); // node_modules deleted → its src is orphaned and not shown
        assert_eq!(search(&idx, &dirs("source"), 10)[0].path, "D:\\Projects\\tessel\\source");
        assert_eq!(search(&idx, &dirs("docs"), 10)[0].path, "D:\\Projects\\tessel\\docs");
    }
}
