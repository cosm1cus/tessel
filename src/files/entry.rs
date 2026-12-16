//! Folder entries: reading a folder (and the drive list for "This PC"), natural sorting,
//! human-readable sizes and dates.

use std::cmp::Ordering;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub dir: bool,
    pub size: u64,
    /// Last write time in FILETIME ticks (100 ns since 1601, UTC); 0 = unknown.
    pub modified: u64,
    /// Hidden or system attribute.
    pub hidden: bool,
    /// Symlink or junction.
    pub link: bool,
    /// Extra text: the label and free space of a drive.
    pub note: String,
    /// A drive: its free bytes (`size` is its total).
    pub free: u64,
}

impl Entry {
    pub fn file(name: &str, size: u64) -> Entry {
        Entry { name: name.into(), size, ..Default::default() }
    }

    pub fn folder(name: &str) -> Entry {
        Entry { name: name.into(), dir: true, ..Default::default() }
    }

    /// Lower-case extension without the dot; empty for folders and names without one (".gitignore" too).
    pub fn ext(&self) -> String {
        if self.dir {
            return String::new();
        }
        ext_of(&self.name)
    }
}

pub fn ext_of(name: &str) -> String {
    match name.rfind('.') {
        Some(i) if i > 0 && i + 1 < name.len() => name[i + 1..].to_lowercase(),
        _ => String::new(),
    }
}

/// End of the name without the extension (byte index): where rename puts the cursor.
pub fn stem_len(name: &str, dir: bool) -> usize {
    if dir {
        return name.len();
    }
    match name.rfind('.') {
        Some(i) if i > 0 => i,
        _ => name.len(),
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SortBy {
    #[default]
    Name,
    Modified,
    Size,
    Ext,
}

impl SortBy {
    pub fn label(self) -> &'static str {
        match self {
            SortBy::Name => "name",
            SortBy::Modified => "modified",
            SortBy::Size => "size",
            SortBy::Ext => "ext",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sort {
    pub by: SortBy,
    pub reverse: bool,
}

/// Case-insensitive comparison where digit runs compare as numbers: "file2" < "file10".
pub fn natural_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (x.peek().copied(), y.peek().copied()) {
            (None, None) => return a.cmp(b),
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(c), Some(d)) if c.is_ascii_digit() && d.is_ascii_digit() => {
                let mut n1 = String::new();
                while let Some(c) = x.peek().copied().filter(char::is_ascii_digit) {
                    n1.push(c);
                    x.next();
                }
                let mut n2 = String::new();
                while let Some(d) = y.peek().copied().filter(char::is_ascii_digit) {
                    n2.push(d);
                    y.next();
                }
                let (t1, t2) = (n1.trim_start_matches('0'), n2.trim_start_matches('0'));
                let o = t1.len().cmp(&t2.len()).then_with(|| t1.cmp(t2));
                if o != Ordering::Equal {
                    return o;
                }
            }
            (Some(c), Some(d)) => {
                let o = c.to_lowercase().cmp(d.to_lowercase());
                if o != Ordering::Equal {
                    return o;
                }
                x.next();
                y.next();
            }
        }
    }
}

/// Folders first (in every order), then by the chosen key; ties by name.
/// Default directions: name A→Z, newest first, largest first, extension A→Z.
pub fn sort(v: &mut [Entry], s: Sort) {
    v.sort_by(|a, b| {
        b.dir.cmp(&a.dir).then_with(|| {
            let o = match s.by {
                SortBy::Name => natural_cmp(&a.name, &b.name),
                SortBy::Modified => b.modified.cmp(&a.modified).then_with(|| natural_cmp(&a.name, &b.name)),
                SortBy::Size => b.size.cmp(&a.size).then_with(|| natural_cmp(&a.name, &b.name)),
                SortBy::Ext => a.ext().cmp(&b.ext()).then_with(|| natural_cmp(&a.name, &b.name)),
            };
            if s.reverse { o.reverse() } else { o }
        })
    });
}

/// Parent folder; the parent of a drive root is "This PC" (an empty path).
pub fn parent(p: &Path) -> Option<PathBuf> {
    if p.as_os_str().is_empty() {
        return None;
    }
    // search results: the searched folder or This PC
    if let Some((_, scope)) = super::find::get(p) {
        return Some(scope.unwrap_or_default());
    }
    // the home folder on a server: its real parent once the server told where home is
    if super::sftp::is_home(p)
        && let Some(abs) = super::sftp::absolute(p)
    {
        return parent(&abs);
    }
    match p.parent() {
        Some(par) if !par.as_os_str().is_empty() => Some(par.to_path_buf()),
        _ => Some(PathBuf::new()),
    }
}

/// Whether `name` is one plain path component: not empty, not "." or "..", no slashes, no drive
/// or UNC prefix (names from a server or an archive are not to be trusted).
pub fn plain_name(name: &str) -> bool {
    !name.contains(['/', '\\', '\0']) && matches!(Path::new(name).components().collect::<Vec<_>>()[..], [std::path::Component::Normal(_)])
}

/// Path of an entry inside `dir` ("This PC" entries are drive roots).
pub fn child(dir: &Path, name: &str) -> PathBuf {
    if dir.as_os_str().is_empty() {
        // an SSH host of This PC opens in its home folder
        return super::sftp::host_entry(name).unwrap_or_else(|| PathBuf::from(name));
    }
    // search results are named by their full path (our own walk, not a server's names)
    if super::find::is_find(dir) {
        return PathBuf::from(name);
    }
    if plain_name(name) {
        dir.join(name)
    } else {
        // never let a name leave its folder (`dir.join("C:\\x")` is "C:\\x")
        let safe: String = name.chars().map(|c| if matches!(c, '/' | '\\' | ':' | '\0') { '_' } else { c }).collect();
        let safe = if safe.trim_matches('.').is_empty() { "_".to_string() } else { safe };
        dir.join(safe)
    }
}

/// Name of a path as shown in its parent folder: "C:\" for a drive root, "This PC" for the empty path.
pub fn name_of(p: &Path) -> String {
    if p.as_os_str().is_empty() {
        return "This PC".into();
    }
    if let Some(l) = super::find::label(p) {
        return l;
    }
    if super::sftp::is_home(p)
        && let Some(abs) = super::sftp::absolute(p)
    {
        return name_of(&abs);
    }
    match p.file_name() {
        Some(n) => n.to_string_lossy().into_owned(),
        None => {
            let s = p.to_string_lossy();
            if s.ends_with('\\') { s.into_owned() } else { format!("{s}\\") }
        }
    }
}

/// Last write time of a folder (FILETIME ticks): changes when entries are added, removed or renamed.
pub fn stamp(p: &Path) -> u64 {
    use std::os::windows::fs::MetadataExt;
    if p.as_os_str().is_empty() {
        return unsafe { windows::Win32::Storage::FileSystem::GetLogicalDrives() } as u64;
    }
    // search results and servers are read again only on request (no polling over the network)
    if super::find::is_find(p) || super::sftp::is_remote(p) {
        return 0;
    }
    match std::fs::metadata(p) {
        Ok(m) => m.last_write_time(),
        // a path inside an archive: the archive file's time
        Err(_) => super::archive::stamp(p).unwrap_or(0),
    }
}

/// Read a folder (unsorted). The empty path is "This PC": the list of drives.
pub fn read_dir(path: &Path) -> Result<Vec<Entry>, String> {
    use std::os::windows::fs::MetadataExt;
    if path.as_os_str().is_empty() {
        let mut v = drives();
        v.extend(super::sftp::hosts());
        return Ok(v);
    }
    if super::find::is_find(path) {
        return super::find::read_dir(path);
    }
    if super::sftp::is_remote(path) {
        return super::sftp::read_dir(path);
    }
    if !path.is_dir()
        && let Some((archive, inner)) = super::archive::split(path)
    {
        return super::archive::read_dir(&archive, &inner);
    }
    let rd = std::fs::read_dir(path).map_err(|e| short_error(&e))?;
    let mut out = Vec::new();
    for de in rd.flatten() {
        // on Windows this comes from the directory listing itself: no extra disk access per entry
        let Ok(md) = de.metadata() else { continue };
        let a = md.file_attributes();
        let dir = a & 0x10 != 0;
        out.push(Entry {
            name: de.file_name().to_string_lossy().into_owned(),
            dir,
            size: if dir { 0 } else { md.file_size() },
            modified: md.last_write_time(),
            hidden: a & 0x6 != 0,
            link: a & 0x400 != 0,
            note: String::new(),
            free: 0,
        });
    }
    Ok(out)
}

/// Error text without the "(os error 5)" tail.
pub fn short_error(e: &std::io::Error) -> String {
    let s = e.to_string();
    match s.find(" (os error") {
        Some(i) => s[..i].trim_end_matches('.').to_string(),
        None => s,
    }
}

fn drives() -> Vec<Entry> {
    use windows::Win32::Storage::FileSystem::*;
    use windows::core::PCWSTR;
    let mask = unsafe { GetLogicalDrives() };
    let mut out = vec![];
    for i in 0..26u32 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let root = format!("{}:\\", (b'A' + i as u8) as char);
        let w = crate::win::wide(&root);
        let mut label = [0u16; 128];
        let has_label = unsafe { GetVolumeInformationW(PCWSTR(w.as_ptr()), Some(&mut label), None, None, None, None) }.is_ok();
        let label = if has_label { String::from_utf16_lossy(&label[..label.iter().position(|c| *c == 0).unwrap_or(0)]) } else { String::new() };
        let (mut free, mut total) = (0u64, 0u64);
        let space = unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), None, Some(&mut total), Some(&mut free)) }.is_ok();
        let note = match (label.is_empty(), space) {
            (false, true) => format!("{label} · {} free of {}", human_size(free), human_size(total)),
            (true, true) => format!("{} free of {}", human_size(free), human_size(total)),
            (false, false) => label,
            (true, false) => String::new(),
        };
        out.push(Entry { name: root, dir: true, size: total, note, free: if space { free } else { 0 }, ..Default::default() });
    }
    out
}

/// 0 B, 512 B, 1.5 KB, 34 KB, 1.2 GB.
pub fn human_size(n: u64) -> String {
    const UNITS: [&str; 5] = ["KB", "MB", "GB", "TB", "PB"];
    if n < 1024 {
        return format!("{n} B");
    }
    let mut v = n as f64 / 1024.0;
    let mut u = 0;
    while v >= 1024.0 && u + 1 < UNITS.len() {
        v /= 1024.0;
        u += 1;
    }
    if v < 10.0 { format!("{:.1} {}", v, UNITS[u]) } else { format!("{:.0} {}", v, UNITS[u]) }
}

/// FILETIME ticks in local time.
fn local_ticks(ticks: u64) -> u64 {
    use windows::Win32::Foundation::FILETIME;
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut local = FILETIME::default();
    match unsafe { windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime(&ft, &mut local) } {
        Ok(()) => (local.dwHighDateTime as u64) << 32 | local.dwLowDateTime as u64,
        Err(_) => ticks,
    }
}

/// FILETIME ticks now (UTC).
pub fn now_ticks() -> u64 {
    let ft = unsafe { windows::Win32::System::SystemInformation::GetSystemTimeAsFileTime() };
    (ft.dwHighDateTime as u64) << 32 | ft.dwLowDateTime as u64
}

const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];

/// A short date for the list: "14:32" today, "12 Dec" this year, "Mar 2024" before.
pub fn short_time(ticks: u64, now: u64) -> String {
    if ticks == 0 {
        return String::new();
    }
    let (y, m, d, h, mi) = civil(local_ticks(ticks));
    let (ny, nm, nd, ..) = civil(local_ticks(now));
    if (y, m, d) == (ny, nm, nd) {
        format!("{h:02}:{mi:02}")
    } else if y == ny {
        format!("{d} {}", MONTHS[(m as usize).clamp(1, 12) - 1])
    } else {
        format!("{} {y}", MONTHS[(m as usize).clamp(1, 12) - 1])
    }
}

/// Civil date and time from FILETIME ticks: (year, month, day, hour, minute).
pub fn civil(ticks: u64) -> (i64, u32, u32, u32, u32) {
    let secs = (ticks / 10_000_000) as i64 - 11_644_473_600; // 1601 → 1970
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    // Howard Hinnant's days_from_civil, inverted
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    (y, m, d, (rem / 3600) as u32, ((rem % 3600) / 60) as u32)
}

/// "2026-12-13 07:26" in local time; empty for an unknown time.
pub fn format_time(ticks: u64) -> String {
    use windows::Win32::Foundation::FILETIME;
    if ticks == 0 {
        return String::new();
    }
    let ft = FILETIME { dwLowDateTime: ticks as u32, dwHighDateTime: (ticks >> 32) as u32 };
    let mut local = FILETIME::default();
    let t = match unsafe { windows::Win32::Storage::FileSystem::FileTimeToLocalFileTime(&ft, &mut local) } {
        Ok(()) => (local.dwHighDateTime as u64) << 32 | local.dwLowDateTime as u64,
        Err(_) => ticks,
    };
    let (y, m, d, h, mi) = civil(t);
    format!("{y:04}-{m:02}-{d:02} {h:02}:{mi:02}")
}

/// A name that does not exist in `dir` yet, Explorer style: "a - Copy.txt", "a - Copy (2).txt".
pub fn unique_name(dir: &Path, name: &str, is_dir: bool, exists: impl Fn(&Path) -> bool) -> String {
    if !exists(&dir.join(name)) {
        return name.to_string();
    }
    let cut = stem_len(name, is_dir);
    let (stem, ext) = name.split_at(cut);
    for n in 1.. {
        let cand = if n == 1 { format!("{stem} - Copy{ext}") } else { format!("{stem} - Copy ({n}){ext}") };
        if !exists(&dir.join(&cand)) {
            return cand;
        }
    }
    unreachable!()
}

/// A file name Windows accepts: not empty, no reserved characters, not "." / "..", no trailing dot or space.
pub fn valid_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("empty name".into());
    }
    if let Some(c) = name.chars().find(|c| matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') || (*c as u32) < 32) {
        return Err(format!("a name cannot contain \"{c}\""));
    }
    if name == "." || name == ".." || name.ends_with('.') || name.ends_with(' ') {
        return Err(format!("\"{name}\" is not a valid name"));
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    let reserved = ["CON", "PRN", "AUX", "NUL"].contains(&stem.as_str())
        || ((stem.starts_with("COM") || stem.starts_with("LPT")) && stem.len() == 4 && stem.as_bytes()[3].is_ascii_digit());
    if reserved {
        return Err(format!("\"{name}\" is a reserved name in Windows"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_stay_in_their_folder() {
        let d = Path::new(r"sftp:host\home");
        assert!(plain_name("notes.txt") && plain_name("ab:c") && plain_name(".bashrc"));
        assert!(!plain_name("a:b"), "a drive-relative path");
        for bad in ["", ".", "..", r"C:\x", "C:", r"\\evil\s\x.lnk", "a/b", r"a\b", "x\0y"] {
            assert!(!plain_name(bad), "{bad:?}");
            assert!(child(d, bad).starts_with(d) && child(d, bad) != d, "{bad:?}");
        }
        assert_eq!(child(d, r"C:\Users"), d.join("C__Users"));
    }

    #[test]
    fn short_dates() {
        // a fixed "now" and times relative to it (local time: noon avoids the date line moving)
        let day = 864_000_000_000u64;
        let now = now_ticks();
        assert_eq!(short_time(0, now), "");
        let today = short_time(now, now);
        assert!(today.len() == 5 && today.contains(':'), "{today}");
        let old = short_time(now - 800 * day, now);
        assert!(old.chars().last().is_some_and(|c| c.is_ascii_digit()) && old.len() == 8, "{old}");
    }

    #[test]
    fn natural_order() {
        let mut v = vec!["file10", "File2", "file1", "a", "file02b", "B"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, ["a", "B", "file1", "File2", "file02b", "file10"]);
        assert_eq!(natural_cmp("x9", "x10"), Ordering::Less);
        assert_eq!(natural_cmp("abc", "ABC"), "abc".cmp("ABC"));
    }

    #[test]
    fn sorts_dirs_first() {
        let mut v = vec![Entry::file("b.txt", 10), Entry::folder("z"), Entry::file("a.rs", 300), Entry::folder("a")];
        sort(&mut v, Sort::default());
        let names: Vec<_> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a", "z", "a.rs", "b.txt"]);
        sort(&mut v, Sort { by: SortBy::Size, reverse: false });
        assert_eq!(v[2].name, "a.rs");
        sort(&mut v, Sort { by: SortBy::Name, reverse: true });
        let names: Vec<_> = v.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["z", "a", "b.txt", "a.rs"]);
        sort(&mut v, Sort { by: SortBy::Ext, reverse: false });
        assert_eq!(v[2].name, "a.rs");
    }

    #[test]
    fn paths() {
        assert_eq!(parent(Path::new("C:\\a\\b")), Some(PathBuf::from("C:\\a")));
        assert_eq!(parent(Path::new("C:\\")), Some(PathBuf::new()));
        assert_eq!(parent(Path::new("")), None);
        assert_eq!(child(Path::new(""), "D:\\"), PathBuf::from("D:\\"));
        assert_eq!(child(Path::new("C:\\a"), "b"), PathBuf::from("C:\\a\\b"));
        assert_eq!(name_of(Path::new("C:\\")), "C:\\");
        assert_eq!(name_of(Path::new("C:\\a\\b")), "b");
        assert_eq!(name_of(Path::new("")), "This PC");
    }

    #[test]
    fn names() {
        assert_eq!(Entry::file("a.TXT", 0).ext(), "txt");
        assert_eq!(Entry::file(".gitignore", 0).ext(), "");
        assert_eq!(Entry::folder("x.y").ext(), "");
        assert_eq!(stem_len("photo.jpg", false), 5);
        assert_eq!(stem_len(".env", false), 4);
        assert_eq!(stem_len("dir.x", true), 5);
        assert!(valid_name("ok.txt").is_ok());
        assert!(valid_name("a:b").is_err());
        assert!(valid_name("con.txt").is_err());
        assert!(valid_name("com1").is_err());
        assert!(valid_name("command").is_ok());
        assert!(valid_name("trailing.").is_err());
    }

    #[test]
    fn unique_names() {
        let taken = ["a.txt", "a - Copy.txt", "dir"];
        let ex = |p: &Path| taken.iter().any(|t| p.ends_with(t));
        assert_eq!(unique_name(Path::new("C:\\x"), "b.txt", false, ex), "b.txt");
        assert_eq!(unique_name(Path::new("C:\\x"), "a.txt", false, ex), "a - Copy (2).txt");
        assert_eq!(unique_name(Path::new("C:\\x"), "dir", true, ex), "dir - Copy");
    }

    #[test]
    fn sizes_and_dates() {
        assert_eq!(human_size(0), "0 B");
        assert_eq!(human_size(1536), "1.5 KB");
        assert_eq!(human_size(34 * 1024), "34 KB");
        assert_eq!(human_size(5 * 1024 * 1024 * 1024), "5.0 GB");
        // 2026-12-13 07:26 UTC
        let secs: u64 = 1_797_146_760;
        let ticks = (secs + 11_644_473_600) * 10_000_000;
        assert_eq!(civil(ticks), (2026, 12, 13, 7, 26));
        assert_eq!(civil(116_444_736_000_000_000), (1970, 1, 1, 0, 0));
    }
}
