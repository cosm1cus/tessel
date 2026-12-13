//! Real file work for tessel-files: the shared clipboard with Explorer (CF_HDROP + "Preferred DropEffect"),
//! copy / move / delete through the Windows shell (IFileOperation: the usual progress and conflict
//! dialogs, Recycle Bin), rename / create, undo, restoring from the Recycle Bin, file previews,
//! opening files.
//!
//! Operations run on their own threads (`run`), never on the window thread.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use windows::Win32::Foundation::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{PCWSTR, w};

use super::entry::{self, name_of};
use super::model::Peek;
use crate::win::wide;

// ---------- clipboard ----------

const CF_HDROP: u32 = 15;
const DROPEFFECT_COPY: u32 = 1;
const DROPEFFECT_MOVE: u32 = 2;
const DROPEFFECT_LINK: u32 = 4;

fn drop_effect_format() -> u32 {
    unsafe { RegisterClipboardFormatW(w!("Preferred DropEffect")) }
}

fn open_clipboard(owner: Option<HWND>) -> bool {
    // another app may hold it for a moment
    for _ in 0..10 {
        if unsafe { OpenClipboard(owner) }.is_ok() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(8));
    }
    false
}

fn global_bytes(data: &[u8]) -> Option<HGLOBAL> {
    unsafe {
        let mem = GlobalAlloc(GMEM_MOVEABLE | GMEM_ZEROINIT, data.len()).ok()?;
        let p = GlobalLock(mem) as *mut u8;
        if p.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
        let _ = GlobalUnlock(mem);
        Some(mem)
    }
}

/// DROPFILES header + a double-NUL-terminated list of UTF-16 paths.
pub fn hdrop_bytes(paths: &[PathBuf]) -> Vec<u8> {
    let mut b = Vec::new();
    b.extend_from_slice(&20u32.to_le_bytes()); // pFiles: offset of the list
    b.extend_from_slice(&[0; 8]); // pt
    b.extend_from_slice(&0u32.to_le_bytes()); // fNC
    b.extend_from_slice(&1u32.to_le_bytes()); // fWide
    for p in paths {
        for u in p.as_os_str().to_string_lossy().encode_utf16() {
            b.extend_from_slice(&u.to_le_bytes());
        }
        b.extend_from_slice(&[0, 0]);
    }
    b.extend_from_slice(&[0, 0]);
    b
}

/// Put files on the clipboard the way Explorer does (copy or cut).
pub fn set_clipboard_files(owner: HWND, paths: &[PathBuf], cut: bool) -> bool {
    if !open_clipboard(Some(owner)) {
        return false;
    }
    let ok = unsafe {
        let _ = EmptyClipboard();
        let files = global_bytes(&hdrop_bytes(paths)).map(|m| SetClipboardData(CF_HDROP, Some(HANDLE(m.0))).is_ok());
        let effect = if cut { DROPEFFECT_MOVE } else { DROPEFFECT_COPY | DROPEFFECT_LINK };
        if let Some(m) = global_bytes(&effect.to_le_bytes()) {
            let _ = SetClipboardData(drop_effect_format(), Some(HANDLE(m.0)));
        }
        files == Some(true)
    };
    unsafe {
        let _ = CloseClipboard();
    }
    ok
}

/// Files on the clipboard (from us or from Explorer) and whether they were cut.
pub fn clipboard_files() -> Option<(Vec<PathBuf>, bool)> {
    unsafe {
        if IsClipboardFormatAvailable(CF_HDROP).is_err() {
            return None;
        }
    }
    if !open_clipboard(None) {
        return None;
    }
    let out = unsafe {
        let mut out = None;
        if let Ok(h) = GetClipboardData(CF_HDROP) {
            let drop = HDROP(h.0);
            let n = DragQueryFileW(drop, u32::MAX, None);
            let mut v = Vec::new();
            for i in 0..n {
                let len = DragQueryFileW(drop, i, None) as usize;
                let mut buf = vec![0u16; len + 1];
                let got = DragQueryFileW(drop, i, Some(&mut buf)) as usize;
                v.push(PathBuf::from(String::from_utf16_lossy(&buf[..got])));
            }
            let mut cut = false;
            if let Ok(e) = GetClipboardData(drop_effect_format()) {
                let g = HGLOBAL(e.0);
                let p = GlobalLock(g) as *const u32;
                if !p.is_null() {
                    let eff = p.read_unaligned();
                    cut = eff & DROPEFFECT_MOVE != 0 && eff & DROPEFFECT_COPY == 0;
                    let _ = GlobalUnlock(g);
                }
            }
            if !v.is_empty() {
                out = Some((v, cut));
            }
        }
        out
    };
    unsafe {
        let _ = CloseClipboard();
    }
    out
}

/// Empty the clipboard if it still holds files (after a cut was pasted, like Explorer does).
pub fn clear_clipboard_files() {
    if unsafe { IsClipboardFormatAvailable(CF_HDROP) }.is_ok() && open_clipboard(None) {
        unsafe {
            let _ = EmptyClipboard();
            let _ = CloseClipboard();
        }
    }
}

// ---------- operations ----------

/// What an operation did, so that it can be undone.
#[derive(Clone, Debug, PartialEq)]
pub enum Undo {
    Renamed { from: PathBuf, to: PathBuf },
    /// The topmost new path (a new folder for "a\b.txt").
    Created(PathBuf),
    /// The new copies.
    Copied(Vec<PathBuf>),
    /// (from, to)
    Moved(Vec<(PathBuf, PathBuf)>),
    /// Original paths of items now in the Recycle Bin.
    Trashed(Vec<PathBuf>),
}

#[derive(Clone, Debug)]
pub enum Op {
    Paste { srcs: Vec<PathBuf>, dst: PathBuf, cut: bool, force: bool },
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    Rename { from: PathBuf, to: PathBuf },
    Create { path: PathBuf, dir: bool },
    Undo(Undo),
}

#[derive(Clone, Debug, Default)]
pub struct OpResult {
    pub message: String,
    pub error: bool,
    pub undo: Option<Undo>,
    /// Folders to read again.
    pub touched: Vec<PathBuf>,
    /// Cut files were moved: the clipboard should be emptied.
    pub moved_cut: bool,
}

fn res(message: impl Into<String>, error: bool) -> OpResult {
    OpResult { message: message.into(), error, ..Default::default() }
}

fn lower(p: &Path) -> String {
    p.to_string_lossy().to_lowercase().trim_end_matches('\\').to_string()
}

fn same(a: &Path, b: &Path) -> bool {
    lower(a) == lower(b)
}

/// `b` is `a` or inside it.
fn inside(b: &Path, a: &Path) -> bool {
    let (a, b) = (lower(a), lower(b));
    b == a || b.starts_with(&format!("{a}\\"))
}

fn parents(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = paths.iter().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
    v.sort();
    v.dedup();
    v
}

fn count(n: usize) -> String {
    super::model::plural(n, "item", "items")
}

/// Carry out an operation (call on a worker thread with COM initialized).
pub fn run(op: Op, owner: isize) -> OpResult {
    let owner = HWND(owner as _);
    match op {
        Op::Paste { srcs, dst, cut, force } => paste(&srcs, &dst, cut, force, owner),
        Op::Trash(paths) => trash(&paths, owner),
        Op::Delete(paths) => delete(&paths, owner),
        Op::Rename { from, to } => rename(&from, &to),
        Op::Create { path, dir } => create(&path, dir),
        Op::Undo(u) => undo(u, owner),
    }
}

/// (source, name in `dst`) for a paste: collisions get " - Copy" names unless `force`;
/// cut files that are already in `dst` are skipped.
pub fn plan_paste(srcs: &[PathBuf], dst: &Path, cut: bool, force: bool, exists: impl Fn(&Path) -> bool) -> Result<Vec<(PathBuf, String)>, String> {
    let mut taken: HashSet<String> = HashSet::new();
    let mut out = vec![];
    for s in srcs {
        if inside(dst, s) {
            return Err(format!("cannot paste \"{}\" into itself", name_of(s)));
        }
        if cut && s.parent().is_some_and(|p| same(p, dst)) {
            continue;
        }
        let name = name_of(s);
        let is_dir = s.is_dir();
        let target = if force {
            name
        } else {
            entry::unique_name(dst, &name, is_dir, |p| exists(p) || p.file_name().is_some_and(|n| taken.contains(&n.to_string_lossy().to_lowercase())))
        };
        taken.insert(target.to_lowercase());
        out.push((s.clone(), target));
    }
    Ok(out)
}

fn item(p: &Path) -> Result<IShellItem, String> {
    let w = wide(&p.to_string_lossy());
    unsafe { SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None) }.map_err(|e| format!("{}: {}", name_of(p), e.message()))
}

fn file_op(owner: HWND, flags: u32) -> Result<IFileOperation, String> {
    unsafe {
        let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL).map_err(|e| e.message())?;
        let _ = op.SetOwnerWindow(owner);
        op.SetOperationFlags(FILEOPERATION_FLAGS(flags)).map_err(|e| e.message())?;
        Ok(op)
    }
}

const FOF_NOCONFIRMATION: u32 = 0x0010;
const FOF_ALLOWUNDO: u32 = 0x0040;
const FOF_NOCONFIRMMKDIR: u32 = 0x0200;
const FOF_WANTNUKEWARNING: u32 = 0x4000;
const FOFX_RECYCLEONDELETE: u32 = 0x0008_0000;

fn perform(op: &IFileOperation) -> Result<bool, String> {
    unsafe {
        let r = op.PerformOperations();
        let aborted = op.GetAnyOperationsAborted().map(|b| b.as_bool()).unwrap_or(false);
        match r {
            Ok(()) => Ok(aborted),
            // cancelled in the dialog
            Err(e) if e.code() == windows::core::HRESULT(0x8007_04C7u32 as i32) || aborted => Ok(true),
            Err(e) => Err(e.message().to_string()),
        }
    }
}

fn paste(srcs: &[PathBuf], dst: &Path, cut: bool, force: bool, owner: HWND) -> OpResult {
    let srcs: Vec<PathBuf> = srcs.iter().filter(|p| p.exists()).cloned().collect();
    if srcs.is_empty() {
        return res("the copied files no longer exist", true);
    }
    let plan = match plan_paste(&srcs, dst, cut, force, |p| p.exists()) {
        Ok(p) => p,
        Err(e) => return res(e, true),
    };
    if plan.is_empty() {
        return res("already here", false);
    }
    let overwrote = plan.iter().any(|(_, n)| dst.join(n).exists());
    let flags = FOF_NOCONFIRMMKDIR | FOF_ALLOWUNDO | if force { FOF_NOCONFIRMATION } else { 0 };
    let run = || -> Result<bool, String> {
        let op = file_op(owner, flags)?;
        let to = item(dst)?;
        for (s, name) in &plan {
            let it = item(s)?;
            let n = wide(name);
            unsafe {
                if cut {
                    op.MoveItem(&it, &to, PCWSTR(n.as_ptr()), None)
                } else {
                    op.CopyItem(&it, &to, PCWSTR(n.as_ptr()), None)
                }
            }
            .map_err(|e| e.message().to_string())?;
        }
        perform(&op)
    };
    let mut touched = vec![dst.to_path_buf()];
    if cut {
        touched.extend(parents(&srcs));
    }
    let aborted = match run() {
        Ok(a) => a,
        Err(e) => return OpResult { message: e, error: true, touched, ..Default::default() },
    };
    let done: Vec<(PathBuf, PathBuf)> =
        plan.iter().map(|(s, n)| (s.clone(), dst.join(n))).filter(|(s, t)| t.exists() && (!cut || !s.exists())).collect();
    let verb = if cut { "moved" } else { "copied" };
    let mut message = format!("{} {verb}", count(done.len()));
    if aborted && done.len() < plan.len() {
        message.push_str(&format!(", {} skipped or cancelled", plan.len() - done.len()));
    }
    let undo = if overwrote || done.is_empty() {
        if overwrote {
            message.push_str(" (overwrote files: cannot be undone)");
        }
        None
    } else if cut {
        Some(Undo::Moved(done.clone()))
    } else {
        Some(Undo::Copied(done.iter().map(|(_, t)| t.clone()).collect()))
    };
    OpResult { message, error: false, undo, touched, moved_cut: cut && !done.is_empty() }
}

fn delete_items(paths: &[PathBuf], owner: HWND, recycle: bool) -> Result<bool, String> {
    let flags = if recycle { FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOFX_RECYCLEONDELETE } else { FOF_NOCONFIRMATION };
    let op = file_op(owner, flags)?;
    for p in paths {
        let it = item(p)?;
        unsafe { op.DeleteItem(&it, None) }.map_err(|e| e.message().to_string())?;
    }
    perform(&op)
}

fn trash(paths: &[PathBuf], owner: HWND) -> OpResult {
    let touched = parents(paths);
    if let Err(e) = delete_items(paths, owner, true) {
        return OpResult { message: e, error: true, touched, ..Default::default() };
    }
    let gone: Vec<PathBuf> = paths.iter().filter(|p| !p.exists()).cloned().collect();
    let message = if gone.len() == paths.len() {
        format!("{} moved to the Recycle Bin", count(gone.len()))
    } else {
        format!("{} of {} moved to the Recycle Bin", gone.len(), paths.len())
    };
    OpResult { message, error: false, undo: (!gone.is_empty()).then_some(Undo::Trashed(gone)), touched, moved_cut: false }
}

fn delete(paths: &[PathBuf], owner: HWND) -> OpResult {
    let touched = parents(paths);
    if let Err(e) = delete_items(paths, owner, false) {
        return OpResult { message: e, error: true, touched, ..Default::default() };
    }
    let gone = paths.iter().filter(|p| !p.exists()).count();
    OpResult { message: format!("{} deleted permanently", count(gone)), error: gone < paths.len(), touched, ..Default::default() }
}

fn rename(from: &Path, to: &Path) -> OpResult {
    let touched = parents(&[from.to_path_buf()]);
    // only the case changes: the "target" is the same file
    if to.exists() && !same(from, to) {
        return OpResult { message: format!("\"{}\" already exists", name_of(to)), error: true, touched, ..Default::default() };
    }
    match std::fs::rename(from, to) {
        Ok(()) => OpResult {
            message: format!("renamed to {}", name_of(to)),
            undo: Some(Undo::Renamed { from: from.to_path_buf(), to: to.to_path_buf() }),
            touched,
            ..Default::default()
        },
        Err(e) => OpResult { message: entry::short_error(&e), error: true, touched, ..Default::default() },
    }
}

fn create(path: &Path, dir: bool) -> OpResult {
    if path.exists() {
        return res(format!("\"{}\" already exists", name_of(path)), true);
    }
    // the topmost folder that does not exist yet (undo removes it)
    let mut top = path.to_path_buf();
    while let Some(p) = top.parent() {
        if p.exists() {
            break;
        }
        top = p.to_path_buf();
    }
    let r = if dir {
        std::fs::create_dir_all(path)
    } else {
        path.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| std::fs::OpenOptions::new().write(true).create_new(true).open(path).map(|_| ()))
    };
    let touched = parents(&[top.clone()]);
    match r {
        Ok(()) => OpResult { message: format!("created {}", name_of(path)), undo: Some(Undo::Created(top)), touched, ..Default::default() },
        Err(e) => OpResult { message: entry::short_error(&e), error: true, touched, ..Default::default() },
    }
}

fn undo(u: Undo, owner: HWND) -> OpResult {
    match u {
        Undo::Renamed { from, to } => {
            let mut r = rename(&to, &from);
            r.undo = None;
            if !r.error {
                r.message = format!("undone: rename back to {}", name_of(&from));
            }
            r
        }
        Undo::Created(p) => undo_trash(&[p], "creation", owner),
        Undo::Copied(v) => undo_trash(&v, "copy", owner),
        Undo::Moved(pairs) => {
            let mut touched = vec![];
            let mut errors = vec![];
            let mut back = 0;
            for (from, to) in &pairs {
                touched.extend(parents(&[from.clone(), to.clone()]));
                if from.exists() {
                    errors.push(format!("\"{}\" already exists", name_of(from)));
                    continue;
                }
                let r = (|| -> Result<bool, String> {
                    let op = file_op(owner, FOF_NOCONFIRMMKDIR | FOF_ALLOWUNDO)?;
                    let dir = from.parent().ok_or("no parent folder")?;
                    std::fs::create_dir_all(dir).map_err(|e| entry::short_error(&e))?;
                    let n = wide(&name_of(from));
                    unsafe { op.MoveItem(&item(to)?, &item(dir)?, PCWSTR(n.as_ptr()), None) }.map_err(|e| e.message().to_string())?;
                    perform(&op)
                })();
                match r {
                    Ok(_) if from.exists() => back += 1,
                    Ok(_) => {}
                    Err(e) => errors.push(e),
                }
            }
            touched.sort();
            touched.dedup();
            OpResult {
                message: if errors.is_empty() { format!("undone: {} moved back", count(back)) } else { format!("undo: {}", errors.join("; ")) },
                error: !errors.is_empty(),
                touched,
                ..Default::default()
            }
        }
        Undo::Trashed(paths) => {
            let (n, errors) = restore(&paths);
            OpResult {
                message: if errors.is_empty() { format!("undone: {} restored from the Recycle Bin", count(n)) } else { format!("undo: {}", errors.join("; ")) },
                error: !errors.is_empty(),
                touched: parents(&paths),
                ..Default::default()
            }
        }
    }
}

fn undo_trash(paths: &[PathBuf], what: &str, owner: HWND) -> OpResult {
    let exist: Vec<PathBuf> = paths.iter().filter(|p| p.exists()).cloned().collect();
    let touched = parents(paths);
    if exist.is_empty() {
        return OpResult { message: "nothing to undo: the files are gone".into(), touched, ..Default::default() };
    }
    match delete_items(&exist, owner, true) {
        Ok(_) => OpResult { message: format!("undone: {what} ({} moved to the Recycle Bin)", count(exist.len())), touched, ..Default::default() },
        Err(e) => OpResult { message: e, error: true, touched, ..Default::default() },
    }
}

// ---------- Recycle Bin ----------

/// `$I…` info file of the Recycle Bin: (deletion time, original path). Versions 1 (Vista/7) and 2 (Windows 10+).
pub fn parse_info(b: &[u8]) -> Option<(u64, String)> {
    if b.len() < 24 {
        return None;
    }
    let version = u64::from_le_bytes(b[0..8].try_into().ok()?);
    let time = u64::from_le_bytes(b[16..24].try_into().ok()?);
    let units: Vec<u16> = match version {
        1 => b.get(24..24 + 520)?.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect(),
        2 => {
            let n = u32::from_le_bytes(b.get(24..28)?.try_into().ok()?) as usize;
            b.get(28..28 + n * 2)?.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect()
        }
        _ => return None,
    };
    let end = units.iter().position(|u| *u == 0).unwrap_or(units.len());
    Some((time, String::from_utf16_lossy(&units[..end])))
}

/// Put items back from the Recycle Bin to where they were (the newest deletion of each path).
/// Returns how many were restored and the errors.
pub fn restore(paths: &[PathBuf]) -> (usize, Vec<String>) {
    let mut done = 0;
    let mut errors = vec![];
    for p in paths {
        let s = p.to_string_lossy();
        let Some(root) = s.get(..3).filter(|r| r.ends_with(":\\")) else {
            errors.push(format!("{}: not on a local drive", name_of(p)));
            continue;
        };
        let mut best: Option<(u64, PathBuf)> = None;
        if let Ok(sids) = std::fs::read_dir(format!("{root}$Recycle.Bin")) {
            for sid in sids.flatten() {
                let Ok(items) = std::fs::read_dir(sid.path()) else { continue };
                for it in items.flatten() {
                    let name = it.file_name().to_string_lossy().to_string();
                    if !name.starts_with("$I") {
                        continue;
                    }
                    let Ok(bytes) = std::fs::read(it.path()) else { continue };
                    if let Some((t, orig)) = parse_info(&bytes)
                        && same(Path::new(&orig), p)
                        && best.as_ref().is_none_or(|(bt, _)| t > *bt)
                    {
                        best = Some((t, it.path()));
                    }
                }
            }
        }
        let Some((_, info)) = best else {
            errors.push(format!("{}: not found in the Recycle Bin", name_of(p)));
            continue;
        };
        let name = info.file_name().map(|n| n.to_string_lossy().replacen("$I", "$R", 1)).unwrap_or_default();
        let data = info.with_file_name(name);
        if p.exists() {
            errors.push(format!("\"{}\" already exists", name_of(p)));
            continue;
        }
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        match std::fs::rename(&data, p) {
            Ok(()) => {
                let _ = std::fs::remove_file(&info);
                done += 1;
                notify_dir(&format!("{root}$Recycle.Bin"));
            }
            Err(e) => errors.push(format!("{}: {}", name_of(p), entry::short_error(&e))),
        }
    }
    (done, errors)
}

/// Tell Explorer a folder changed (the Recycle Bin window refreshes).
fn notify_dir(dir: &str) {
    let w = wide(dir);
    unsafe { SHChangeNotify(SHCNE_UPDATEDIR, SHCNF_PATHW, Some(w.as_ptr() as _), None) };
}

// ---------- preview ----------

/// The beginning of a file as text lines (UTF-8, UTF-16 with BOM, or the ANSI code page), or Binary.
pub fn peek_file(p: &Path, max_lines: usize) -> Peek {
    use std::io::Read;
    let mut buf = vec![0u8; 64 * 1024];
    let n = match std::fs::File::open(p).and_then(|mut f| f.read(&mut buf)) {
        Ok(n) => n,
        Err(e) => return Peek::Error(entry::short_error(&e)),
    };
    buf.truncate(n);
    let text = if buf.starts_with(&[0xFF, 0xFE]) {
        let u: Vec<u16> = buf[2..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        String::from_utf16_lossy(&u)
    } else {
        let b = buf.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(&buf);
        if b.iter().take(8192).any(|c| *c == 0) {
            return Peek::Binary;
        }
        match std::str::from_utf8(b) {
            Ok(s) => s.to_string(),
            // cut in the middle of a character at the 64 KB edge
            Err(e) if e.error_len().is_none() => String::from_utf8_lossy(&b[..e.valid_up_to()]).into_owned(),
            Err(_) => crate::shell::launcher::decode_cp(b, 0),
        }
    };
    let text = text.strip_suffix('\n').unwrap_or(&text);
    let lines = text
        .split('\n')
        .take(max_lines)
        .map(|l| {
            let l = l.trim_end_matches('\r').replace('\t', "    ");
            if l.chars().count() > 300 { l.chars().take(300).collect() } else { l }
        })
        .collect();
    Peek::Text(lines)
}

// ---------- shell ----------

/// ShellExecuteEx (on a thread with COM): open a file with its app. Errors come back as text.
pub fn shell_open(path: &Path) -> Result<(), String> {
    let f = wide(&path.to_string_lossy());
    let dir = path.parent().map(|d| wide(&d.to_string_lossy()));
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC,
            lpFile: PCWSTR(f.as_ptr()),
            lpDirectory: dir.as_ref().map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        ShellExecuteExW(&mut sei).map_err(|e| format!("{}: {}", name_of(path), e.message()))
    }
}

/// The "Open with" dialog.
pub fn open_with(owner: isize, path: &Path) -> Result<(), String> {
    let f = wide(&path.to_string_lossy());
    let info = OPENASINFO { pcszFile: PCWSTR(f.as_ptr()), pcszClass: PCWSTR::null(), oaifInFlags: OPEN_AS_INFO_FLAGS(1 | 4) };
    unsafe { SHOpenWithDialog(Some(HWND(owner as _)), &info) }.map_err(|e| e.message().to_string())
}

/// The Explorer properties dialog (modeless, lives on the calling thread).
pub fn properties(owner: HWND, path: &Path) {
    let f = wide(&path.to_string_lossy());
    unsafe {
        let _ = SHObjectProperties(Some(owner), SHOP_FILEPATH, PCWSTR(f.as_ptr()), PCWSTR::null());
    }
}

/// Run `f` on a new thread with COM (shell calls must not block the window).
pub fn spawn_com(f: impl FnOnce() + Send + 'static) {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        f();
        unsafe { CoUninitialize() };
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn info_files() {
        let path = "C:\\x\\тест.txt";
        let mut v2 = vec![];
        v2.extend_from_slice(&2u64.to_le_bytes());
        v2.extend_from_slice(&123u64.to_le_bytes());
        v2.extend_from_slice(&777u64.to_le_bytes());
        let units: Vec<u16> = path.encode_utf16().chain([0]).collect();
        v2.extend_from_slice(&(units.len() as u32).to_le_bytes());
        for u in &units {
            v2.extend_from_slice(&u.to_le_bytes());
        }
        assert_eq!(parse_info(&v2), Some((777, path.to_string())));
        let mut v1 = vec![];
        v1.extend_from_slice(&1u64.to_le_bytes());
        v1.extend_from_slice(&0u64.to_le_bytes());
        v1.extend_from_slice(&5u64.to_le_bytes());
        let mut fixed = vec![0u8; 520];
        for (i, u) in path.encode_utf16().enumerate() {
            fixed[i * 2..i * 2 + 2].copy_from_slice(&u.to_le_bytes());
        }
        v1.extend_from_slice(&fixed);
        assert_eq!(parse_info(&v1), Some((5, path.to_string())));
        assert_eq!(parse_info(&[1, 2, 3]), None);
    }

    #[test]
    fn paste_plans() {
        let taken = ["c:\\d\\a.txt"];
        let ex = |p: &Path| taken.contains(&p.to_string_lossy().to_lowercase().as_str());
        let srcs = [PathBuf::from("C:\\s\\a.txt"), PathBuf::from("C:\\t\\a.txt"), PathBuf::from("C:\\s\\b.txt")];
        let plan = plan_paste(&srcs, Path::new("C:\\d"), false, false, ex).unwrap();
        let names: Vec<_> = plan.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(names, ["a - Copy.txt", "a - Copy (2).txt", "b.txt"]);
        let plan = plan_paste(&srcs[..1], Path::new("C:\\d"), false, true, ex).unwrap();
        assert_eq!(plan[0].1, "a.txt", "force keeps the name (overwrite)");
        // cut-paste into the same folder does nothing
        assert!(plan_paste(&[PathBuf::from("C:\\d\\x.txt")], Path::new("C:\\d"), true, false, ex).unwrap().is_empty());
        // a folder into itself
        assert!(plan_paste(&[PathBuf::from("C:\\d")], Path::new("C:\\d\\sub"), true, false, ex).is_err());
        assert!(plan_paste(&[PathBuf::from("C:\\d")], Path::new("C:\\d"), false, false, ex).is_err());
        // a sibling with a common prefix is fine
        assert!(plan_paste(&[PathBuf::from("C:\\d")], Path::new("C:\\dd"), true, false, ex).is_ok());
    }

    #[test]
    fn hdrop_layout() {
        let b = hdrop_bytes(&[PathBuf::from("C:\\a"), PathBuf::from("D:\\b")]);
        assert_eq!(&b[0..4], &20u32.to_le_bytes());
        assert_eq!(&b[16..20], &1u32.to_le_bytes());
        let units: Vec<u16> = b[20..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        assert_eq!(String::from_utf16_lossy(&units), "C:\\a\0D:\\b\0\0");
    }

    #[test]
    fn previews() {
        let dir = std::env::temp_dir().join(format!("tessel-files-peek-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let t = dir.join("a.txt");
        std::fs::write(&t, "\u{feff}one\r\n\ttwo\nтри").unwrap();
        assert_eq!(peek_file(&t, 10), Peek::Text(vec!["one".into(), "    two".into(), "три".into()]));
        let b = dir.join("b.bin");
        std::fs::write(&b, [1u8, 0, 2, 3]).unwrap();
        assert_eq!(peek_file(&b, 10), Peek::Binary);
        assert!(matches!(peek_file(&dir.join("missing"), 10), Peek::Error(_)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn create_rename_undo() {
        let dir = std::env::temp_dir().join(format!("tessel-files-ops-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = create(&dir.join("x\\y\\z.txt"), false);
        assert!(!r.error, "{}", r.message);
        assert_eq!(r.undo, Some(Undo::Created(dir.join("x"))));
        assert!(create(&dir.join("x\\y\\z.txt"), false).error, "creating twice fails");
        let r = rename(&dir.join("x\\y\\z.txt"), &dir.join("x\\y\\w.txt"));
        assert!(!r.error, "{}", r.message);
        std::fs::write(dir.join("x\\y\\q.txt"), "").unwrap();
        assert!(rename(&dir.join("x\\y\\w.txt"), &dir.join("x\\y\\q.txt")).error, "rename never overwrites");
        // case-only rename works
        assert!(!rename(&dir.join("x\\y\\q.txt"), &dir.join("x\\y\\Q.txt")).error);
        let u = undo(Undo::Renamed { from: dir.join("x\\y\\z.txt"), to: dir.join("x\\y\\w.txt") }, HWND::default());
        assert!(!u.error, "{}", u.message);
        assert!(dir.join("x\\y\\z.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
