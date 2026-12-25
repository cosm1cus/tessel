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
///
/// First through the shell's own data object for these items: it carries every format
/// Explorer's Ctrl+C does (Shell IDList Array, CF_HDROP, FileNameW…), which is what
/// messengers and browsers (Telegram, Teams, Chromium) read when files are pasted.
/// If that fails, a plain CF_HDROP is written by hand.
pub fn set_clipboard_files(owner: HWND, paths: &[PathBuf], cut: bool) -> bool {
    match shell_clipboard(paths, cut) {
        Ok(()) => return true,
        Err(e) => crate::log::warn(format!("tessel-files: shell clipboard failed ({e}), writing CF_HDROP only")),
    }
    raw_clipboard(owner, paths, cut)
}

/// The shell's own data object for these files: the same one Explorer hands out for
/// Ctrl+C and drag and drop (Shell IDList Array, CF_HDROP, FileNameW…).
fn shell_data_object(paths: &[PathBuf]) -> windows::core::Result<IDataObject> {
    use windows::Win32::UI::Shell::Common::ITEMIDLIST;
    unsafe {
        let mut pidls: Vec<*const ITEMIDLIST> = Vec::with_capacity(paths.len());
        for p in paths {
            let w = wide(&p.to_string_lossy());
            let id = ILCreateFromPathW(PCWSTR(w.as_ptr()));
            if id.is_null() {
                for id in &pidls {
                    ILFree(Some(*id));
                }
                return Err(windows::core::Error::new(E_FAIL, format!("no shell item for {}", p.display())));
            }
            pidls.push(id);
        }
        let items = SHCreateShellItemArrayFromIDLists(&pidls);
        for id in &pidls {
            ILFree(Some(*id));
        }
        items?.BindToHandler(None, &BHID_DataObject)
    }
}

/// OLE (clipboard, drag and drop) on this thread; a second call is harmless.
fn ole_init() {
    unsafe {
        let _ = windows::Win32::System::Ole::OleInitialize(None);
    }
}

fn shell_clipboard(paths: &[PathBuf], cut: bool) -> windows::core::Result<()> {
    use windows::Win32::System::Ole::{OleFlushClipboard, OleSetClipboard};
    ole_init();
    let obj = shell_data_object(paths)?;
    unsafe {
        let effect = if cut { DROPEFFECT_MOVE } else { DROPEFFECT_COPY | DROPEFFECT_LINK };
        if let Some(mem) = global_bytes(&effect.to_le_bytes()) {
            let fmt = FORMATETC {
                cfFormat: drop_effect_format() as u16,
                ptd: std::ptr::null_mut(),
                dwAspect: DVASPECT_CONTENT.0,
                lindex: -1,
                tymed: TYMED_HGLOBAL.0 as u32,
            };
            let medium = STGMEDIUM {
                tymed: TYMED_HGLOBAL.0 as u32,
                u: STGMEDIUM_0 { hGlobal: mem },
                pUnkForRelease: std::mem::ManuallyDrop::new(None),
            };
            // fRelease: the data object owns the memory from now on
            obj.SetData(&fmt, &medium, true)?;
        }
        OleSetClipboard(&obj)?;
        // render everything now: the clipboard keeps working after this window closes
        OleFlushClipboard()
    }
}

/// How a drag and drop ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dropped {
    /// Nothing was dropped (Esc, or released over nothing that takes files).
    Nothing,
    Copied,
    /// The target moved the files away (e.g. Explorer on the same drive).
    Moved,
    Linked,
}

/// Drag files out of the window, the way Explorer does: the shell draws the drag image and
/// lets the target (Explorer, Telegram, a browser, a mail app…) copy, move or link them.
/// Blocks until the drop, running the modal drag loop on this (window) thread.
pub fn drag_files(owner: HWND, paths: &[PathBuf]) -> windows::core::Result<Dropped> {
    use windows::Win32::System::Ole::DROPEFFECT;
    ole_init();
    let obj = shell_data_object(paths)?;
    let allowed = DROPEFFECT(DROPEFFECT_COPY | DROPEFFECT_MOVE | DROPEFFECT_LINK);
    let done = unsafe { SHDoDragDrop(Some(owner), &obj, None, allowed)? };
    Ok(match done.0 {
        e if e & DROPEFFECT_MOVE != 0 => Dropped::Moved,
        e if e & DROPEFFECT_COPY != 0 => Dropped::Copied,
        e if e & DROPEFFECT_LINK != 0 => Dropped::Linked,
        _ => Dropped::Nothing,
    })
}

fn raw_clipboard(owner: HWND, paths: &[PathBuf], cut: bool) -> bool {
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
    /// (from, to) of a bulk rename.
    BulkRenamed(Vec<(PathBuf, PathBuf)>),
    /// A change on a server: it cannot be undone, but `u` says so instead of undoing an older change.
    Server,
}

#[derive(Clone, Debug)]
pub enum Op {
    Paste { srcs: Vec<PathBuf>, dst: PathBuf, cut: bool, force: bool },
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    Rename { from: PathBuf, to: PathBuf },
    Create { path: PathBuf, dir: bool },
    Undo(Undo),
    /// Unpack archives (whole) / copy entries out of archives (virtual paths) into `dst`.
    Extract { paths: Vec<PathBuf>, dst: PathBuf },
    Compress { paths: Vec<PathBuf>, dst: PathBuf },
    BulkRename(Vec<(PathBuf, PathBuf)>),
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
        Op::Extract { paths, dst } => extract(&paths, &dst, owner),
        Op::Compress { paths, dst } => compress(&paths, &dst, owner),
        Op::BulkRename(pairs) => match bulk_rename(&pairs) {
            Ok(()) => OpResult {
                message: format!("renamed {}", count(pairs.len())),
                undo: Some(Undo::BulkRenamed(pairs.clone())),
                touched: parents(&pairs.iter().map(|(f, _)| f.clone()).collect::<Vec<_>>()),
                ..Default::default()
            },
            Err(e) => OpResult { message: e, error: true, touched: parents(&pairs.iter().map(|(f, _)| f.clone()).collect::<Vec<_>>()), ..Default::default() },
        },
    }
}

/// Whether this program may create files in `dir` (without administrator rights: not in Program Files).
fn writable(dir: &Path) -> bool {
    use std::os::windows::fs::OpenOptionsExt;
    const GENERIC_WRITE_AND_DELETE: u32 = 0x4000_0000 | 0x0001_0000;
    const DELETE_ON_CLOSE: u32 = 0x0400_0000;
    let probe = dir.join(format!(".tessel-write-{}", std::process::id()));
    let r = std::fs::OpenOptions::new().write(true).create_new(true).access_mode(GENERIC_WRITE_AND_DELETE).custom_flags(DELETE_ON_CLOSE).open(probe);
    !r.is_err_and(|e| e.kind() == std::io::ErrorKind::PermissionDenied)
}

/// Archivers cannot ask for administrator rights, Windows' own file copy can. For a protected folder the work is
/// done in a temporary one, and what it `made` is copied to `dst`, with the usual prompt of Windows.
fn through_temp(dst: &Path, owner: HWND, work: impl FnOnce(&Path) -> Result<Vec<PathBuf>, String>) -> Result<OpResult, String> {
    static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let n = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = std::env::temp_dir().join("tessel-files").join(format!("work-{}-{n}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| entry::short_error(&e))?;
    let r = work(&tmp).map(|made| paste(&made, dst, false, false, owner));
    let _ = std::fs::remove_dir_all(&tmp);
    let r = r?;
    // nothing arrived: the prompt was declined
    if !r.error && r.undo.is_none() { Err("cancelled: this folder needs administrator rights".into()) } else { Ok(r) }
}

fn extract(paths: &[PathBuf], dst: &Path, owner: HWND) -> OpResult {
    if writable(dst) {
        return extract_to(paths, dst);
    }
    let made = through_temp(dst, owner, |tmp| {
        let r = extract_to(paths, tmp);
        match r.undo {
            Some(Undo::Copied(made)) if !r.error => Ok(made),
            _ => Err(r.message),
        }
    });
    match made {
        Ok(r) if r.error => r,
        Ok(r) => OpResult { message: r.message.replace("copied", "extracted"), ..r },
        Err(e) => res(e, true),
    }
}

fn extract_to(paths: &[PathBuf], dst: &Path) -> OpResult {
    let (inside, whole): (Vec<PathBuf>, Vec<PathBuf>) = paths.iter().cloned().partition(|p| super::archive::is_virtual(p));
    let mut made = vec![];
    let mut errors = vec![];
    if !inside.is_empty() {
        match super::archive::extract_members(&inside, dst) {
            Ok(v) => made.extend(v),
            Err(e) => errors.push(e),
        }
    }
    for a in &whole {
        match super::archive::extract_all(a, dst) {
            Ok(f) => made.push(f),
            Err(e) => errors.push(format!("{}: {e}", name_of(a))),
        }
    }
    let message = if errors.is_empty() {
        match made.as_slice() {
            [one] if !inside.is_empty() || whole.is_empty() => format!("extracted {}", name_of(one)),
            [one] => format!("unpacked into {}", name_of(one)),
            v => format!("extracted {}", count(v.len())),
        }
    } else {
        errors.join("; ")
    };
    OpResult {
        message,
        error: !errors.is_empty(),
        undo: (!made.is_empty()).then_some(Undo::Copied(made)),
        touched: vec![dst.to_path_buf()],
        moved_cut: false,
    }
}

fn compress(paths: &[PathBuf], dst: &Path, owner: HWND) -> OpResult {
    let touched = parents(&[dst.to_path_buf()]);
    if dst.exists() {
        return OpResult { message: format!("\"{}\" already exists", name_of(dst)), error: true, touched, ..Default::default() };
    }
    let Some(dir) = paths.first().and_then(|p| p.parent()) else { return res("nothing to pack", true) };
    if paths.iter().any(|p| p.parent() != Some(dir)) {
        return res("pack entries of one folder at a time", true);
    }
    let names: Vec<String> = paths.iter().map(|p| name_of(p)).collect();
    let folder = dst.parent().unwrap_or(dir);
    let done = if writable(folder) {
        super::archive::create(dst, dir, &names)
    } else {
        through_temp(folder, owner, |tmp| {
            let file = tmp.join(name_of(dst));
            super::archive::create(&file, dir, &names).map(|()| vec![file])
        })
        .and_then(|r| if r.error { Err(r.message) } else { Ok(()) })
    };
    match done {
        Ok(()) => OpResult {
            message: format!("packed {} into {}", count(names.len()), name_of(dst)),
            undo: Some(Undo::Created(dst.to_path_buf())),
            touched,
            ..Default::default()
        },
        Err(e) => OpResult { message: e, error: true, touched, ..Default::default() },
    }
}

/// The edited list of names → (from, to) of the entries that change.
pub fn plan_bulk(paths: &[PathBuf], text: &str) -> Result<Vec<(PathBuf, PathBuf)>, String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut lines: Vec<&str> = text.lines().map(|l| l.trim_end_matches('\r')).collect();
    while lines.last().is_some_and(|l| l.trim().is_empty()) {
        lines.pop();
    }
    if lines.len() != paths.len() {
        return Err(format!("the file has {} lines for {} names: keep one name per line, in the same order", lines.len(), paths.len()));
    }
    let mut out = vec![];
    let mut seen = HashSet::new();
    for (p, l) in paths.iter().zip(lines) {
        let name = l.trim();
        entry::valid_name(name)?;
        if name.contains(['\\', '/']) {
            return Err(format!("\"{name}\": a name cannot contain \\ or /"));
        }
        let dir = p.parent().map(Path::to_path_buf).unwrap_or_default();
        let to = dir.join(name);
        if !seen.insert(lower(&to)) {
            return Err(format!("\"{name}\" is used twice"));
        }
        if name != name_of(p) {
            out.push((p.clone(), to));
        }
    }
    Ok(out)
}

/// Rename many entries; swaps (a→b, b→a) work. All or nothing: on an error the done renames are rolled back.
pub fn bulk_rename(pairs: &[(PathBuf, PathBuf)]) -> Result<(), String> {
    let sources: HashSet<String> = pairs.iter().map(|(f, _)| lower(f)).collect();
    for (f, t) in pairs {
        if !f.exists() {
            return Err(format!("\"{}\" no longer exists", name_of(f)));
        }
        if t.exists() && !same(f, t) && !sources.contains(&lower(t)) {
            return Err(format!("\"{}\" already exists", name_of(t)));
        }
    }
    // 1: everything to temporary names, 2: temporary names to the new ones
    let tmp: Vec<PathBuf> = pairs
        .iter()
        .enumerate()
        .map(|(i, (f, _))| f.with_file_name(format!(".tessel-rename-{}-{i}", std::process::id())))
        .collect();
    let mut stage1 = 0;
    let mut err = None;
    for (i, (f, _)) in pairs.iter().enumerate() {
        if let Err(e) = std::fs::rename(f, &tmp[i]) {
            err = Some(format!("{}: {}", name_of(f), entry::short_error(&e)));
            break;
        }
        stage1 += 1;
    }
    let mut stage2 = 0;
    if err.is_none() {
        for (i, (_, t)) in pairs.iter().enumerate() {
            if let Err(e) = std::fs::rename(&tmp[i], t) {
                err = Some(format!("{}: {}", name_of(t), entry::short_error(&e)));
                break;
            }
            stage2 += 1;
        }
    }
    let Some(e) = err else { return Ok(()) };
    for i in (0..stage2).rev() {
        let _ = std::fs::rename(&pairs[i].1, &tmp[i]);
    }
    for i in (0..stage1).rev() {
        let _ = std::fs::rename(&tmp[i], &pairs[i].0);
    }
    Err(e)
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
    if super::sftp::is_remote(dst) || srcs.iter().any(|p| super::sftp::is_remote(p)) {
        return paste_server(srcs, dst, cut, force, owner);
    }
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

/// A paste to, from or on a server (see `sftp::paste`); cut local files go to the Recycle Bin afterwards.
fn paste_server(srcs: &[PathBuf], dst: &Path, cut: bool, force: bool, owner: HWND) -> OpResult {
    let remote_dst = super::sftp::is_remote(dst);
    let exists = |p: &Path| if remote_dst { super::sftp::exists(p) } else { p.exists() };
    let plan = match plan_paste(srcs, dst, cut, force, exists) {
        Ok(p) => p,
        Err(e) => return res(e, true),
    };
    if plan.is_empty() {
        return res("already here", false);
    }
    let mut p = super::sftp::paste(&plan, dst, cut);
    if !p.trash_local.is_empty() {
        if let Err(e) = delete_items(&p.trash_local, owner, true) {
            p.result.message.push_str(&format!("; the originals stay: {e}"));
            p.result.error = true;
        }
        p.result.touched.extend(parents(&p.trash_local));
    }
    p.result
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
    // no Recycle Bin on a server (the model asked "permanently?" for these)
    if paths.iter().any(|p| super::sftp::is_remote(p)) {
        return super::sftp::delete(paths);
    }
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
    if paths.iter().any(|p| super::sftp::is_remote(p)) {
        return super::sftp::delete(paths);
    }
    let touched = parents(paths);
    if let Err(e) = delete_items(paths, owner, false) {
        return OpResult { message: e, error: true, touched, ..Default::default() };
    }
    let gone = paths.iter().filter(|p| !p.exists()).count();
    OpResult { message: format!("{} deleted permanently", count(gone)), error: gone < paths.len(), touched, ..Default::default() }
}

fn rename(from: &Path, to: &Path) -> OpResult {
    if super::sftp::is_remote(from) || super::sftp::is_remote(to) {
        return super::sftp::rename(from, to);
    }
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
    if super::sftp::is_remote(path) {
        return super::sftp::create(path, dir);
    }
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
        Undo::Server => res("the last change was on a server: it cannot be undone (a server has no Recycle Bin)", true),
        Undo::Renamed { from, to } if super::sftp::is_remote(&from) => {
            let mut r = super::sftp::rename(&to, &from);
            r.undo = None;
            if !r.error {
                r.message = format!("undone: rename back to {}", name_of(&from));
            }
            r
        }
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
        Undo::BulkRenamed(pairs) => {
            let back: Vec<(PathBuf, PathBuf)> = pairs.iter().map(|(f, t)| (t.clone(), f.clone())).collect();
            let touched = parents(&pairs.iter().map(|(f, _)| f.clone()).collect::<Vec<_>>());
            match bulk_rename(&back) {
                Ok(()) => OpResult { message: format!("undone: {} renamed back", count(back.len())), touched, ..Default::default() },
                Err(e) => OpResult { message: format!("undo: {e}"), error: true, touched, ..Default::default() },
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
    if super::sftp::is_remote(p) {
        match super::sftp::cat(p, buf.len()) {
            Ok(b) => buf = b,
            Err(e) => return Peek::Error(e),
        }
    }
    let n = if super::sftp::is_remote(p) {
        buf.len()
    } else {
        match std::fs::File::open(p).and_then(|mut f| f.read(&mut buf)) {
        Ok(n) => n,
        Err(e) => match super::archive::split(p).filter(|(a, _)| a != p) {
            Some((a, inner)) => match super::archive::cat(&a, &inner, buf.len()) {
                Ok(b) => {
                    buf = b;
                    buf.len()
                }
                Err(e) => return Peek::Error(e),
            },
            None => return Peek::Error(entry::short_error(&e)),
        },
        }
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

/// A thumbnail from the shell (pictures, videos, PDFs… anything with a thumbnail handler) at most `px` big:
/// (width, height, premultiplied BGRA top-down). None when there is no real thumbnail (no icon fallback).
pub fn thumbnail(path: &Path, px: i32) -> Option<(u32, u32, Vec<u8>)> {
    shell_pixels(path, px, SIIGBF_RESIZETOFIT | SIIGBF_THUMBNAILONLY)
}

/// The icon of this very file (an exe's own, a shortcut's target's, a drive's) as BGRA pixels.
/// Reading it can take a while (the file is opened, an antivirus may scan it): call it off the window thread.
pub fn shell_icon(path: &Path, px: i32) -> Option<(u32, u32, Vec<u8>)> {
    shell_pixels(path, px, SIIGBF_ICONONLY | SIIGBF_BIGGERSIZEOK)
}

fn shell_pixels(path: &Path, px: i32, flags: SIIGBF) -> Option<(u32, u32, Vec<u8>)> {
    use windows::Win32::Graphics::Gdi::DeleteObject;
    let w = wide(&path.to_string_lossy());
    unsafe {
        let f: IShellItemImageFactory = SHCreateItemFromParsingName(PCWSTR(w.as_ptr()), None).ok()?;
        let hb = f.GetImage(SIZE { cx: px, cy: px }, flags).ok()?;
        let r = crate::shell::gfx::pixels_from_hbitmap(hb);
        let _ = DeleteObject(hb.into());
        r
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
    fn archives_for_protected_folders() {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let dir = std::env::temp_dir().join(format!("tessel-files-protected-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let (locked, open) = (dir.join("locked"), dir.join("open"));
        std::fs::create_dir_all(&locked).unwrap();
        std::fs::create_dir_all(&open).unwrap();
        std::fs::write(dir.join("a.txt"), "text").unwrap();
        // a folder where nobody may create files
        let icacls = |args: &[&str]| std::process::Command::new("icacls.exe").arg(&locked).args(args).output().unwrap().status.success();
        assert!(icacls(&["/deny", "*S-1-1-0:(WD)"]));
        let denied = !writable(&locked);
        assert!(icacls(&["/remove:d", "*S-1-1-0"]));
        assert!(denied);
        assert!(writable(&open) && std::fs::read_dir(&open).unwrap().next().is_none(), "the probe leaves nothing");
        // the way around, into a folder that needs no prompt
        let mut seen = PathBuf::new();
        let r = through_temp(&open, HWND::default(), |tmp| {
            seen = tmp.to_path_buf();
            let file = tmp.join("pack.zip");
            super::super::archive::create(&file, &dir, &["a.txt".into()]).map(|()| vec![file])
        })
        .unwrap();
        assert!(!r.error && r.undo == Some(Undo::Copied(vec![open.join("pack.zip")])), "{}", r.message);
        assert!(super::super::archive::read_dir(&open.join("pack.zip"), "").is_ok_and(|v| v.len() == 1));
        assert!(!seen.exists(), "the temporary folder is gone");
        assert!(through_temp(&open, HWND::default(), |_| Err("no".into())).is_err_and(|e| e == "no"));
        let _ = std::fs::remove_dir_all(&dir);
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
    fn shell_thumbnails() {
        let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_default();
        let img = root.join("Web\\Wallpaper\\Windows\\img0.jpg");
        if !img.is_file() {
            return;
        }
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
        }
        let (w, h, px) = thumbnail(&img, 256).expect("a thumbnail for a jpeg");
        assert!(w <= 256 && h <= 256 && (w == 256 || h == 256), "{w}x{h}");
        assert_eq!(px.len(), (w * h * 4) as usize);
        assert!(px.as_chunks::<4>().0.iter().any(|p| p[3] == 255 && p[0] > 0), "opaque, not empty");
        assert!(thumbnail(&root.join("win.ini"), 256).is_none(), "no icon fallback for text files");
    }

    #[test]
    fn bulk_plans_and_swaps() {
        let dir = std::env::temp_dir().join(format!("tessel-files-bulk-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (n, t) in [("a.txt", "A"), ("b.txt", "B"), ("c.txt", "C")] {
            std::fs::write(dir.join(n), t).unwrap();
        }
        let paths: Vec<PathBuf> = ["a.txt", "b.txt", "c.txt"].iter().map(|n| dir.join(n)).collect();
        assert!(plan_bulk(&paths, "x\r\ny\r\n").is_err(), "line count must match");
        assert!(plan_bulk(&paths, "x\ny\nx\n").is_err(), "duplicates");
        assert!(plan_bulk(&paths, "x\ny\nz:z\n").is_err(), "invalid names");
        assert!(plan_bulk(&paths, "x\nsub\\y\nz\n").is_err(), "no folders");
        assert_eq!(plan_bulk(&paths, "\u{feff}a.txt\nb.txt\nc.txt\n\n").unwrap(), vec![], "nothing changed");
        // a swap and a plain rename
        let plan = plan_bulk(&paths, "b.txt\r\na.txt\r\n  d.txt  \r\n").unwrap();
        assert_eq!(plan.len(), 3);
        bulk_rename(&plan).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "B");
        assert_eq!(std::fs::read_to_string(dir.join("b.txt")).unwrap(), "A");
        assert_eq!(std::fs::read_to_string(dir.join("d.txt")).unwrap(), "C");
        // undo puts everything back
        let u = undo(Undo::BulkRenamed(plan), HWND::default());
        assert!(!u.error, "{}", u.message);
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "A");
        assert_eq!(std::fs::read_to_string(dir.join("c.txt")).unwrap(), "C");
        // a collision with an entry outside the set fails before touching anything
        std::fs::write(dir.join("e.txt"), "E").unwrap();
        let plan = plan_bulk(&paths, "e.txt\nb.txt\nc.txt\n").unwrap();
        assert!(bulk_rename(&plan).is_err());
        assert_eq!(std::fs::read_to_string(dir.join("a.txt")).unwrap(), "A");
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
