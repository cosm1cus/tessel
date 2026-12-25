//! Archives as folders: `D:\x\pack.zip\docs\a.txt` is a path inside `pack.zip`.
//!
//! The work is done by 7-Zip (`7z.exe`, found in Program Files) when it is installed: it reads zip, 7z, rar,
//! tar, gz, iso, cab… and handles any file names. Otherwise Windows' own `tar.exe` (libarchive) is used; it
//! reads the same formats but fails on names outside the system code page.
//!
//! Inside an archive everything is read-only: files are copied out (y + p, E), opened through a temporary copy.

use std::collections::HashMap;
use std::io::Read;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};

use super::entry::{self, Entry};

/// Extensions that open as folders.
pub const EXTS: &[&str] = &[
    "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "tbz", "tbz2", "xz", "txz", "zst", "tzst", "lz", "lzma", "cab", "iso", "wim",
    "jar", "apk", "nupkg", "whl", "cbz", "cbr", "cb7", "arj", "lzh", "z",
];

/// Formats `compress` can create (by the extension of the new file).
pub const CREATE_EXTS: &[&str] = &["zip", "7z", "tar", "tgz", "gz", "xz", "txz", "bz2", "tbz2", "zst", "tzst", "wim"];

pub fn is_archive_name(name: &str) -> bool {
    let e = entry::ext_of(name);
    EXTS.contains(&e.as_str())
}

/// The archive file and the path inside it (with `\`, "" for its root), if `path` is inside an archive
/// (or is an archive file itself).
pub fn split(path: &Path) -> Option<(PathBuf, String)> {
    // an archive on a server is a file like any other (it opens through a local copy)
    if super::sftp::is_remote(path) {
        return None;
    }
    for a in path.ancestors() {
        let Some(name) = a.file_name() else { break };
        if is_archive_name(&name.to_string_lossy()) && a.is_file() {
            let inner = path.strip_prefix(a).ok()?.to_string_lossy().trim_matches('\\').to_string();
            return Some((a.to_path_buf(), inner));
        }
    }
    None
}

pub fn is_virtual(path: &Path) -> bool {
    split(path).is_some_and(|(a, _)| a != path)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    /// Path inside the archive with `\`, no leading `.\` or trailing `\`.
    pub path: String,
    /// The name as the tool knows it (for extraction).
    pub raw: String,
    pub dir: bool,
    pub size: u64,
    pub modified: u64,
    pub hidden: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Tool {
    SevenZip(PathBuf),
    Tar(PathBuf),
}

/// 7-Zip if installed, else Windows' tar.exe.
pub fn tool() -> Option<&'static Tool> {
    static T: OnceLock<Option<Tool>> = OnceLock::new();
    T.get_or_init(|| {
        let mut places = vec![];
        for var in ["ProgramFiles", "ProgramW6432", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Some(v) = std::env::var_os(var) {
                let base = PathBuf::from(v);
                places.push(base.join("7-Zip").join("7z.exe"));
                places.push(base.join("Programs").join("7-Zip").join("7z.exe"));
            }
        }
        if let Some(p) = places.into_iter().find(|p| p.is_file()) {
            return Some(Tool::SevenZip(p));
        }
        let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
        let tar = root.join("System32").join("tar.exe");
        tar.is_file().then_some(Tool::Tar(tar))
    })
    .as_ref()
}

pub fn tool_name() -> &'static str {
    match tool() {
        Some(Tool::SevenZip(_)) => "7-Zip",
        Some(Tool::Tar(_)) => "tar.exe",
        None => "none",
    }
}

const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// A password that is never right: encrypted archives fail at once instead of asking.
const NO_PASSWORD: &str = "-ptessel-files-no-password";

fn command(exe: &Path) -> Command {
    let mut c = Command::new(exe);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(CREATE_NO_WINDOW);
    c
}

/// Run to the end: stdout, or the first meaningful error line.
fn run(mut c: Command) -> Result<Vec<u8>, String> {
    let out = c.output().map_err(|e| format!("cannot start the archiver: {e}"))?;
    if out.status.success() {
        return Ok(out.stdout);
    }
    Err(error_text(&String::from_utf8_lossy(&out.stderr)))
}

/// One line for the status out of what the archiver printed. 7-Zip spreads it over several lines:
/// "Error:", "cannot open file", the path, "Access is denied."
fn error_text(err: &str) -> String {
    let all = err.to_lowercase();
    let has = |s: &str| all.contains(s);
    if has("wrong password") {
        return "the archive is encrypted (passwords are not supported yet)".into();
    }
    if has("can not open the file as") || has("cannot open the file as") || has("unrecognized archive") || has("is not archive") {
        return "not an archive, or a format the archiver does not know".into();
    }
    let lines: Vec<&str> = err.lines().map(str::trim).collect();
    // the files that could not be read, with the reason
    if let Some(i) = lines.iter().position(|l| *l == "WARNINGS for files:")
        && let Some(l) = lines[i + 1..].iter().find(|l| !l.is_empty())
    {
        return l.to_string();
    }
    let heading = |l: &str| ["error:", "errors:", "system error:"].contains(&l.to_lowercase().as_str());
    let Some(first) = lines.iter().position(|l| !l.is_empty() && !heading(l) && !l.starts_with("7-Zip")) else {
        return "the archiver failed".into();
    };
    let is_path = |l: &str| l.starts_with(r"\\") || l.get(1..3) == Some(r":\");
    let line = if first > 0 && heading(lines[first - 1]) {
        let block = lines[first..].iter().take_while(|l| !l.is_empty()).filter(|l| !is_path(l));
        block.copied().collect::<Vec<_>>().join(": ")
    } else {
        lines[first].trim_start_matches("ERROR: ").to_string()
    };
    if line.to_lowercase().contains("encrypted") {
        return "the archive is encrypted (passwords are not supported yet)".into();
    }
    if line.is_empty() { "the archiver failed".into() } else { line }
}

// ---------- listing ----------

/// Local "YYYY-MM-DD HH:MM:SS" → FILETIME ticks (UTC).
fn ticks_from_local(y: i64, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> u64 {
    // days from 1601-01-01 (civil-from-days inverse, Howard Hinnant)
    let (y2, m2) = if mo <= 2 { (y - 1, mo + 9) } else { (y, mo - 3) };
    let era = y2.div_euclid(400);
    let yoe = y2 - era * 400;
    let doy = (153 * m2 as i64 + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days_1970 = era * 146097 + doe - 719468;
    let secs = days_1970 * 86400 + (h * 3600 + mi * 60 + s) as i64 + 11_644_473_600;
    if secs <= 0 {
        return 0;
    }
    let local = secs as u64 * 10_000_000;
    let ft = windows::Win32::Foundation::FILETIME { dwLowDateTime: local as u32, dwHighDateTime: (local >> 32) as u32 };
    let mut utc = windows::Win32::Foundation::FILETIME::default();
    if unsafe { windows::Win32::Storage::FileSystem::LocalFileTimeToFileTime(&ft, &mut utc) }.is_ok() {
        ((utc.dwHighDateTime as u64) << 32) | utc.dwLowDateTime as u64
    } else {
        local
    }
}

fn clean(path: &str) -> String {
    let p = path.replace('/', "\\");
    let p = p.trim_start_matches(".\\").trim_matches('\\');
    if p == "." { String::new() } else { p.to_string() }
}

/// `7z l -slt` blocks.
pub fn parse_7z(text: &str) -> Vec<Member> {
    let mut out = vec![];
    for block in text.replace("\r\n", "\n").split("\n\n") {
        let mut kv: HashMap<&str, &str> = HashMap::new();
        for line in block.lines() {
            if let Some((k, v)) = line.split_once(" = ") {
                kv.insert(k.trim(), v.trim());
            } else if let Some(k) = line.strip_suffix(" =") {
                kv.insert(k.trim(), "");
            }
        }
        let Some(raw) = kv.get("Path").copied() else { continue };
        let attrs = kv.get("Attributes").copied().unwrap_or("");
        let dir = kv.get("Folder").is_some_and(|f| *f == "+") || attrs.starts_with('D');
        let modified = kv
            .get("Modified")
            .and_then(|m| {
                let (d, t) = m.split_once(' ')?;
                let mut dp = d.split('-').filter_map(|x| x.parse::<u32>().ok());
                let mut tp = t.split(['.', ':']).filter_map(|x| x.parse::<u32>().ok());
                let (y, mo, dd) = (dp.next()?, dp.next()?, dp.next()?);
                let (h, mi, s) = (tp.next().unwrap_or(0), tp.next().unwrap_or(0), tp.next().unwrap_or(0));
                Some(ticks_from_local(y as i64, mo, dd, h, mi, s))
            })
            .unwrap_or(0);
        let path = clean(raw);
        if path.is_empty() {
            continue;
        }
        out.push(Member {
            path,
            raw: raw.to_string(),
            dir,
            size: kv.get("Size").and_then(|s| s.parse().ok()).unwrap_or(0),
            modified,
            hidden: attrs.contains('H'),
        });
    }
    out
}

/// `tar -tv` lines: `-rw-r--r--  0 0  0   1234 Dec 13 20:08 path/name` (or `Mar 04  2019`).
pub fn parse_tar(text: &str, this_year: i64) -> Vec<Member> {
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    let mut out = vec![];
    for line in text.lines() {
        let mut rest = line;
        let mut f = vec![];
        for _ in 0..8 {
            rest = rest.trim_start();
            let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
            f.push(&rest[..end]);
            rest = &rest[end..];
        }
        let raw = rest.strip_prefix(' ').unwrap_or(rest).trim_end_matches(['\r', '\n']);
        if f.len() < 8 || raw.is_empty() {
            continue;
        }
        let dir = f[0].starts_with('d') || raw.ends_with('/');
        let mo = MONTHS.iter().position(|m| *m == f[5]).map(|i| i as u32 + 1).unwrap_or(1);
        let day = f[6].parse().unwrap_or(1);
        let (year, h, mi) = match f[7].split_once(':') {
            Some((h, m)) => (this_year, h.parse().unwrap_or(0), m.parse().unwrap_or(0)),
            None => (f[7].parse().unwrap_or(this_year), 0, 0),
        };
        let path = clean(raw);
        if path.is_empty() {
            continue;
        }
        out.push(Member {
            path,
            raw: raw.trim_end_matches('/').to_string(),
            dir,
            size: f[4].parse().unwrap_or(0),
            modified: ticks_from_local(year, mo, day, h, mi, 0),
            hidden: false,
        });
    }
    out
}

fn list_now(archive: &Path) -> Result<Vec<Member>, String> {
    match tool().ok_or("no archiver: install 7-Zip")? {
        Tool::SevenZip(z) => {
            let mut c = command(z);
            c.args(["l", "-slt", "-ba", "-sccUTF-8", NO_PASSWORD]).arg(archive);
            let out = run(c)?;
            Ok(parse_7z(&String::from_utf8_lossy(&out)))
        }
        Tool::Tar(t) => {
            let mut c = command(t);
            c.arg("-tvf").arg(archive);
            let out = run(c)?;
            let year = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() }.wYear as i64;
            Ok(parse_tar(&String::from_utf8_lossy(&out), year))
        }
    }
}

type Cached = (u64, Arc<Vec<Member>>);

/// Members of an archive (cached until the file changes).
pub fn members(archive: &Path) -> Result<Arc<Vec<Member>>, String> {
    static CACHE: Mutex<Option<HashMap<PathBuf, Cached>>> = Mutex::new(None);
    let stamp = entry::stamp(archive);
    if let Some((s, m)) = CACHE.lock().unwrap().get_or_insert_with(HashMap::new).get(archive)
        && *s == stamp
    {
        return Ok(m.clone());
    }
    let m = Arc::new(list_now(archive)?);
    let mut g = CACHE.lock().unwrap();
    let map = g.get_or_insert_with(HashMap::new);
    if map.len() > 16 {
        map.clear();
    }
    map.insert(archive.to_path_buf(), (stamp, m.clone()));
    Ok(m)
}

/// The entries of one folder inside the member list (folders implied by deeper paths included).
pub fn children(members: &[Member], inner: &str) -> Vec<Entry> {
    let prefix = if inner.is_empty() { String::new() } else { format!("{}\\", inner.to_lowercase()) };
    let mut by_name: HashMap<String, Entry> = HashMap::new();
    for m in members {
        let lower = m.path.to_lowercase();
        let Some(rest) = lower.strip_prefix(&prefix) else { continue };
        if rest.is_empty() {
            continue;
        }
        let start = m.path.len() - rest.len();
        let rest = &m.path[start..];
        let (name, deeper) = match rest.split_once('\\') {
            Some((n, _)) => (n, true),
            None => (rest, false),
        };
        let key = name.to_lowercase();
        let e = by_name.entry(key).or_insert_with(|| if deeper || m.dir { Entry::folder(name) } else { Entry::file(name, m.size) });
        if !deeper {
            e.dir = m.dir;
            e.size = if m.dir { 0 } else { m.size };
            e.modified = m.modified;
            e.hidden = m.hidden;
        }
    }
    by_name.into_values().collect()
}

pub fn read_dir(archive: &Path, inner: &str) -> Result<Vec<Entry>, String> {
    let m = members(archive)?;
    if !inner.is_empty() && !m.iter().any(|x| x.path.eq_ignore_ascii_case(inner) || x.path.to_lowercase().starts_with(&format!("{}\\", inner.to_lowercase()))) {
        return Err("no such folder in the archive".into());
    }
    Ok(children(&m, inner))
}

/// The first `max` bytes of a file inside an archive.
pub fn cat(archive: &Path, inner: &str, max: usize) -> Result<Vec<u8>, String> {
    let m = members(archive)?;
    let raw = m.iter().find(|x| x.path.eq_ignore_ascii_case(inner)).map(|x| x.raw.clone()).ok_or("no such file in the archive")?;
    check_members(std::slice::from_ref(&raw))?;
    let mut c = match tool().ok_or("no archiver")? {
        Tool::SevenZip(z) => {
            let mut c = command(z);
            c.args(["e", "-so", "-spd", NO_PASSWORD]).arg(archive).arg("--").arg(&raw);
            c
        }
        Tool::Tar(t) => {
            let mut c = command(t);
            c.arg("-xOf").arg(archive).arg("--").arg(&raw);
            c
        }
    };
    c.stderr(Stdio::null());
    let mut child = c.spawn().map_err(|e| e.to_string())?;
    let mut buf = vec![0u8; max];
    let mut n = 0;
    if let Some(out) = child.stdout.as_mut() {
        while n < max {
            match out.read(&mut buf[n..]) {
                Ok(0) | Err(_) => break,
                Ok(k) => n += k,
            }
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    buf.truncate(n);
    Ok(buf)
}

/// Member names passed to the archiver must be names, not switches or paths out of the folder:
/// a member called "-spf" (7-Zip: keep full paths) or "-P" (tar: allow "..") next to
/// "x/../../../Startup/evil.bat" would write outside the folder it extracts into.
fn check_members(raws: &[String]) -> Result<(), String> {
    for r in raws {
        let parts: Vec<&str> = r.split(['/', '\\']).collect();
        let bad = r.starts_with('-')
            || r.starts_with(['/', '\\'])
            || r.contains(':')
            || r.contains('\0')
            || parts.contains(&"..");
        if bad {
            return Err(format!("not extracted: the archive has an unsafe name \"{r}\""));
        }
    }
    Ok(())
}

/// Files that came out of a downloaded archive keep its Mark of the Web (the Zone.Identifier
/// stream), so SmartScreen, Office's Protected View and macro blocking still see them.
fn mark_of_the_web(archive: &Path, dir: &Path) {
    let Ok(zone) = std::fs::read(format!("{}:Zone.Identifier", archive.display())) else { return };
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                stack.push(e.path());
            } else if t.is_file() {
                let _ = std::fs::write(format!("{}:Zone.Identifier", e.path().display()), &zone);
            }
        }
    }
}

fn extract_into(archive: &Path, raws: &[String], dir: &Path) -> Result<(), String> {
    check_members(raws)?;
    std::fs::create_dir_all(dir).map_err(|e| entry::short_error(&e))?;
    let c = match tool().ok_or("no archiver: install 7-Zip")? {
        Tool::SevenZip(z) => {
            let mut c = command(z);
            c.args(["x", "-y", "-spd", "-bso0", "-bsp0", NO_PASSWORD]).arg(format!("-o{}", dir.display())).arg(archive).arg("--").args(raws);
            c
        }
        Tool::Tar(t) => {
            let mut c = command(t);
            c.arg("-xf").arg(archive).arg("-C").arg(dir).arg("--").args(raws);
            c
        }
    };
    run(c)?;
    mark_of_the_web(archive, dir);
    Ok(())
}

static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn staging(next_to: &Path) -> PathBuf {
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    next_to.join(format!(".tessel-extract-{}-{n}", std::process::id()))
}

/// Copy items out of an archive into `dst` (name collisions get " - Copy" names). Returns the new paths.
/// `paths` are virtual paths inside one or more archives.
pub fn extract_members(paths: &[PathBuf], dst: &Path) -> Result<Vec<PathBuf>, String> {
    let mut groups: Vec<(PathBuf, Vec<String>)> = vec![];
    for p in paths {
        let (a, inner) = split(p).ok_or_else(|| format!("{} is not inside an archive", p.display()))?;
        match groups.iter_mut().find(|(x, _)| *x == a) {
            Some((_, v)) => v.push(inner),
            None => groups.push((a, vec![inner])),
        }
    }
    let mut made = vec![];
    for (archive, inners) in groups {
        let m = members(&archive)?;
        let mut raws = vec![];
        for i in &inners {
            match m.iter().find(|x| x.path.eq_ignore_ascii_case(i)) {
                Some(x) => raws.push(x.raw.clone()),
                // a folder implied only by deeper paths: take everything under it
                None => raws.extend(m.iter().filter(|x| x.path.to_lowercase().starts_with(&format!("{}\\", i.to_lowercase()))).map(|x| x.raw.clone())),
            }
        }
        let st = staging(dst);
        let r = extract_into(&archive, &raws, &st);
        if let Err(e) = r {
            let _ = std::fs::remove_dir_all(&st);
            return Err(e);
        }
        for i in &inners {
            let src = st.join(i);
            if !src.exists() {
                continue;
            }
            let name = entry::name_of(&src);
            let target = entry::unique_name(dst, &name, src.is_dir(), |p| p.exists());
            let to = dst.join(&target);
            if let Err(e) = std::fs::rename(&src, &to) {
                let _ = std::fs::remove_dir_all(&st);
                return Err(format!("{name}: {}", entry::short_error(&e)));
            }
            made.push(to);
        }
        let _ = std::fs::remove_dir_all(&st);
    }
    Ok(made)
}

/// Unpack a whole archive into a new folder in `dst` named after it. Returns the folder.
pub fn extract_all(archive: &Path, dst: &Path) -> Result<PathBuf, String> {
    let name = entry::name_of(archive);
    let stem = name[..entry::stem_len(&name, false)].trim_end_matches(".tar").to_string();
    let folder = dst.join(entry::unique_name(dst, if stem.is_empty() { "archive" } else { &stem }, true, |p| p.exists()));
    let st = staging(dst);
    if let Err(e) = extract_into(archive, &[], &st) {
        let _ = std::fs::remove_dir_all(&st);
        return Err(e);
    }
    std::fs::rename(&st, &folder).map_err(|e| {
        let _ = std::fs::remove_dir_all(&st);
        entry::short_error(&e)
    })?;
    Ok(folder)
}

/// A file inside an archive copied to a temporary folder (to open it with its app).
pub fn temp_copy(path: &Path) -> Result<PathBuf, String> {
    let (archive, inner) = split(path).ok_or("not inside an archive")?;
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    archive.hash(&mut h);
    let dir = std::env::temp_dir().join("tessel-files").join(format!("{:016x}", h.finish()));
    let m = members(&archive)?;
    let raw = m.iter().find(|x| x.path.eq_ignore_ascii_case(&inner)).map(|x| x.raw.clone()).ok_or("no such file in the archive")?;
    extract_into(&archive, &[raw], &dir)?;
    let p = dir.join(&inner);
    if p.exists() { Ok(p) } else { Err("the archiver did not produce the file".into()) }
}

/// Pack `names` (entries of `dir`) into a new archive `dst`; the format follows its extension.
pub fn create(dst: &Path, dir: &Path, names: &[String]) -> Result<(), String> {
    let lower = entry::name_of(dst).to_lowercase();
    let seven_ok = [".zip", ".7z", ".tar", ".wim"].iter().any(|e| lower.ends_with(e));
    let c = match tool() {
        Some(Tool::SevenZip(z)) if seven_ok => {
            let mut c = command(z);
            c.args(["a", "-y", "-spd", "-bso0", "-bsp0", "-sccUTF-8"]).arg(dst).arg("--").args(names).current_dir(dir);
            c
        }
        _ => {
            let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\Windows"));
            let mut c = command(&root.join("System32").join("tar.exe"));
            c.arg("-a").arg("-cf").arg(dst).arg("-C").arg(dir).args(names);
            c
        }
    };
    let r = run(c).map(|_| ());
    if r.is_err() {
        let _ = std::fs::remove_file(dst);
    }
    r
}

/// Folder mtime-like stamp of a path inside an archive: the archive file's.
pub fn stamp(path: &Path) -> Option<u64> {
    split(path).map(|(a, _)| entry::stamp(&a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unsafe_member_names() {
        assert!(check_members(&["docs/readme.md".into(), r"src\main.rs".into(), "a..b".into()]).is_ok());
        for bad in ["-spf", "-P", "../x", r"a\..\..\x", "/etc/passwd", r"\x", "C:/x", "file:stream"] {
            assert!(check_members(&[bad.into()]).is_err(), "{bad}");
        }
    }

    #[test]
    fn errors_in_one_line() {
        let denied = "\r\nError:\r\ncannot open file\r\nC:\\Program Files\\x\\lib.zip\r\nAccess is denied.\r\n\r\n\r\nSystem ERROR:\r\nAccess is denied.\r\n";
        assert_eq!(error_text(denied), "cannot open file: Access is denied.");
        let bad = "\nERROR: bad.zip : bad.zip\nOpen ERROR: Cannot open the file as [zip] archive\n\n\nERRORS:\nIs not archive\n";
        assert!(error_text(bad).starts_with("not an archive"));
        let locked = "\nWARNING: The file is in use.\na.txt\n\nWARNINGS for files:\n\na.txt : The file is in use.\n----------------\n";
        assert_eq!(error_text(locked), "a.txt : The file is in use.");
        assert_eq!(error_text("ERROR: Wrong password : a.txt"), "the archive is encrypted (passwords are not supported yet)");
        assert_eq!(error_text("tar.exe: could not open x"), "tar.exe: could not open x");
        assert_eq!(error_text("\nError:\n"), "the archiver failed");
        assert_eq!(error_text(""), "the archiver failed");
    }

    #[test]
    fn names_and_members() {
        assert!(is_archive_name("a.ZIP") && is_archive_name("x.tar.gz") && !is_archive_name("a.docx"));
        let sz = "Path = src\\a\nSize = 0\nModified = 2026-12-13 20:08:02.99\nAttributes = D\n\nPath = src\\a\\y.md\nSize = 13\nModified = 2019-03-04 00:00:00\nAttributes = A\n\nPath = src\\тека з пробілом\\файл.txt\nSize = 2\nModified = \nAttributes = AH\n";
        let m = parse_7z(sz);
        assert_eq!(m.len(), 3);
        assert!(m[0].dir && !m[1].dir && m[2].hidden);
        assert_eq!(m[1].size, 13);
        assert!(m[1].modified > 0);
        let root = children(&m, "");
        assert_eq!(root.len(), 1);
        assert!(root[0].dir && root[0].name == "src");
        let mut src = children(&m, "src");
        src.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(src.iter().map(|e| (e.name.as_str(), e.dir)).collect::<Vec<_>>(), [("a", true), ("тека з пробілом", true)]);
        let a = children(&m, "SRC\\A");
        assert_eq!(a.len(), 1);
        assert_eq!((a[0].name.as_str(), a[0].size), ("y.md", 13));
    }

    #[test]
    fn tar_lines() {
        let t = "drwxrwxrwx  0 0      0           0 Dec 13 20:08 ./a/\n-rw-rw-rw-  0 0      0          13 Mar 04  2019 ./a/my file.md\n";
        let m = parse_tar(t, 2026);
        assert_eq!(m.len(), 2);
        assert!(m[0].dir && m[0].path == "a");
        assert_eq!(m[1].path, "a\\my file.md");
        assert_eq!(m[1].raw, "./a/my file.md");
        assert_eq!(m[1].size, 13);
        assert!(m[1].modified < m[0].modified);
    }

    #[test]
    fn virtual_paths() {
        let dir = std::env::temp_dir().join(format!("tessel-arch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("folder.zip")).unwrap();
        std::fs::write(dir.join("a.zip"), b"PK").unwrap();
        assert_eq!(split(&dir.join("a.zip\\x\\y.txt")), Some((dir.join("a.zip"), "x\\y.txt".into())));
        assert_eq!(split(&dir.join("a.zip")), Some((dir.join("a.zip"), String::new())));
        assert!(is_virtual(&dir.join("a.zip\\x")) && !is_virtual(&dir.join("a.zip")));
        assert_eq!(split(&dir.join("folder.zip\\x")), None, "a folder named .zip is a folder");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn real_round_trip() {
        if tool().is_none() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("tessel-arch-rt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src\\sub")).unwrap();
        std::fs::write(dir.join("src\\one.txt"), "first line\nsecond").unwrap();
        std::fs::write(dir.join("src\\sub\\two.md"), "# two").unwrap();
        create(&dir.join("pack.zip"), &dir.join("src"), &["one.txt".into(), "sub".into()]).unwrap();
        let root = read_dir(&dir.join("pack.zip"), "").unwrap();
        assert_eq!(root.len(), 2, "{root:?}");
        assert_eq!(cat(&dir.join("pack.zip"), "one.txt", 5).unwrap(), b"first");
        let out = dir.join("out");
        std::fs::create_dir_all(&out).unwrap();
        let made = extract_members(&[dir.join("pack.zip\\sub"), dir.join("pack.zip\\one.txt")], &out).unwrap();
        assert_eq!(made.len(), 2);
        assert!(out.join("sub\\two.md").is_file() && out.join("one.txt").is_file());
        let again = extract_members(&[dir.join("pack.zip\\one.txt")], &out).unwrap();
        assert_eq!(again, vec![out.join("one - Copy.txt")]);
        let all = extract_all(&dir.join("pack.zip"), &out).unwrap();
        assert_eq!(all, out.join("pack"));
        assert!(all.join("sub\\two.md").is_file());
        assert!(std::fs::read_dir(&out).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().starts_with(".tessel")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
