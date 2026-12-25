//! The tessel-files window: a normal top-level window (the tiling manager arranges it like any app),
//! drawn with Direct2D straight into the window. Keys and the mouse go to the model; its effects are
//! carried out here (reading on the worker pool, file operations on their own threads).

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::Dwm::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL, FILE_FLAGS_AND_ATTRIBUTES};
use windows::Win32::System::Com::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{GUID, PCWSTR, w};

use super::FilesCfg;
use super::archive;
use super::find;
use super::sftp;
use super::entry::{self, Entry, Sort};
use super::keys::{Action, Key, Keymap, Press};
use super::model::{Confirm, Input, Mode, Model, Peek};
use super::ops::{self, Op, Undo};
use super::style::{FilesStyle, Look};
use super::size::{self, DirSize, Known, Sizer};
use super::worker::{Done, Job, Pool};
use crate::shell::gfx::{self, Align, Canvas, Color, Gfx, Paint, RectF};
use crate::shell::launcher::style::paint;
use crate::shell::ornament;
use crate::win::wide;

const WM_DONE: u32 = WM_APP + 1;
const WM_CLIPBOARDUPDATE: u32 = 0x031D;
const WM_MOUSELEAVE: u32 = 0x02A3;
const T_CARET: usize = 1;
const T_POLL: usize = 2;
const T_STATUS: usize = 3;

static INBOX: Mutex<Vec<Done>> = Mutex::new(Vec::new());
static HWND_V: AtomicIsize = AtomicIsize::new(0);
/// The input line is open: key presses get translated into characters.
static INPUT: AtomicBool = AtomicBool::new(false);
/// Own title bar: the header is the caption (see `nc_calc_size`).
static CUSTOM: AtomicBool = AtomicBool::new(false);

fn post(d: Done) {
    INBOX.lock().unwrap().push(d);
    let h = HWND_V.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(h as _)), WM_DONE, WPARAM(0), LPARAM(0));
        }
    }
}

// ---------- icons ----------

/// File icons: one per extension (fast, no disk access), per file only for exe / lnk / ico and drives.
/// A file's own icon is read on the worker threads (an exe is opened, an antivirus may scan it: a folder
/// of programs would freeze the window); until it comes the icon of its kind is drawn.
#[derive(Default)]
struct FileIcons {
    by_kind: HashMap<String, Option<IWICBitmapSource>>,
    types: HashMap<String, String>,
    /// Own icons by (lowercase path, px); None: the file has none, its kind's icon is drawn.
    own: HashMap<(String, i32), Option<IWICBitmapSource>>,
    /// Asked for and not back yet.
    asked: HashSet<(String, i32)>,
    /// To ask the workers for after this frame.
    want: Vec<(PathBuf, i32)>,
}

/// Own icons kept at most (a long scroll through a folder of programs).
const OWN_ICONS_MAX: usize = 2000;

fn shfileinfo(name: &str, dir: bool, flags: SHGFI_FLAGS) -> Option<SHFILEINFOW> {
    let w = wide(name);
    let attrs: FILE_FLAGS_AND_ATTRIBUTES = if dir { FILE_ATTRIBUTE_DIRECTORY } else { FILE_ATTRIBUTE_NORMAL };
    let mut fi = SHFILEINFOW::default();
    let r = unsafe { SHGetFileInfoW(PCWSTR(w.as_ptr()), attrs, Some(&mut fi), std::mem::size_of::<SHFILEINFOW>() as u32, flags | SHGFI_USEFILEATTRIBUTES) };
    (r != 0).then_some(fi)
}

impl FileIcons {
    fn get(&mut self, g: &Gfx, path: &Path, e: &Entry, px: i32) -> Option<IWICBitmapSource> {
        let ext = e.ext();
        let drive = path.parent().is_none();
        if (drive || matches!(ext.as_str(), "exe" | "lnk" | "ico" | "url" | "msc" | "cpl" | "scr" | "appref-ms"))
            && !sftp::is_remote(path)
            && let Some(img) = self.own(path, px)
        {
            return Some(img);
        }
        let key = if e.dir { format!("<dir>:{px}") } else { format!(".{ext}:{px}") };
        if let Some(v) = self.by_kind.get(&key) {
            return v.clone();
        }
        // the small one is 16 px at 100%, 20 at 125%…: never enlarge it when there is a bigger one
        let size = if px <= unsafe { GetSystemMetrics(SM_CXSMICON) } { SHGFI_SMALLICON } else { SHGFI_LARGEICON };
        let name = if e.dir { "folder".to_string() } else { format!("file.{ext}") };
        let v = shfileinfo(&name, e.dir, SHGFI_ICON | size).and_then(|fi| {
            let b = gfx::wic_from_hicon(g, fi.hIcon);
            unsafe {
                let _ = DestroyIcon(fi.hIcon);
            }
            b
        });
        self.by_kind.insert(key, v.clone());
        v
    }

    /// The file's own icon if it has come; asks the workers for it otherwise.
    fn own(&mut self, path: &Path, px: i32) -> Option<IWICBitmapSource> {
        let key = (path.to_string_lossy().to_lowercase(), px);
        if let Some(v) = self.own.get(&key) {
            return v.clone();
        }
        if self.asked.insert(key) {
            self.want.push((path.to_path_buf(), px));
        }
        None
    }

    /// A worker read an own icon.
    fn loaded(&mut self, g: &Gfx, path: &Path, px: i32, pic: Option<(u32, u32, Vec<u8>)>) {
        let key = (path.to_string_lossy().to_lowercase(), px);
        self.asked.remove(&key);
        if self.own.len() >= OWN_ICONS_MAX {
            self.own.clear();
        }
        let img = pic.and_then(|(w, h, px)| gfx::wic_from_pixels(g, w, h, &px));
        self.own.insert(key, img);
    }

    /// "Text Document", "File folder"…
    fn type_name(&mut self, e: &Entry) -> String {
        let key = if e.dir { "<dir>".to_string() } else { e.ext() };
        if let Some(t) = self.types.get(&key) {
            return t.clone();
        }
        let name = if e.dir { "folder".to_string() } else { format!("file.{}", e.ext()) };
        let t = shfileinfo(&name, e.dir, SHGFI_TYPENAME)
            .map(|fi| String::from_utf16_lossy(&fi.szTypeName[..fi.szTypeName.iter().position(|c| *c == 0).unwrap_or(0)]))
            .unwrap_or_default();
        self.types.insert(key, t.clone());
        t
    }
}

// ---------- layout ----------

/// The view settings of `[files]` the model draws with.
fn apply_view(m: &mut Model, c: &FilesCfg) {
    m.keep_drives = c.sidebar || c.status.iter().any(|s| s == "free");
    m.columns = c.columns.clone();
    m.full_dates = c.dates == "full";
}

/// The branch checked out in the repository `dir` is in ("main", or a short commit when detached).
/// The start of a small text file (a `.git` file or HEAD in a folder anyone could have made: never
/// read a huge one whole).
fn read_small(p: &Path) -> Option<String> {
    use std::io::Read;
    let mut buf = Vec::with_capacity(512);
    std::fs::File::open(p).ok()?.take(4096).read_to_end(&mut buf).ok()?;
    Some(String::from_utf8_lossy(&buf).into_owned())
}

fn git_branch(dir: &Path) -> Option<String> {
    let mut d = Some(dir);
    while let Some(p) = d {
        let dot = p.join(".git");
        let head = if dot.is_dir() {
            Some(dot.join("HEAD"))
        } else if dot.is_file() {
            // a worktree or submodule: "gitdir: <path>"
            let t = read_small(&dot)?;
            let g = t.lines().next()?.trim().strip_prefix("gitdir:")?.trim().to_string();
            // a network or device path here would make Windows connect to another machine (and send
            // the user's credentials) just because a folder was opened
            if g.starts_with("\\\\") || g.starts_with("//") {
                return None;
            }
            let g = PathBuf::from(g);
            Some(if g.is_absolute() { g } else { p.join(g) }.join("HEAD"))
        } else {
            None
        };
        if let Some(h) = head {
            let t = read_small(&h)?;
            let t = t.lines().next().unwrap_or("").trim();
            return Some(match t.strip_prefix("ref:") {
                Some(r) => r.trim().trim_start_matches("refs/heads/").to_string(),
                None => t.chars().take(7).collect(),
            });
        }
        d = p.parent();
    }
    None
}

struct Layout {
    w: f32,
    h: f32,
    head: RectF,
    body: RectF,
    status: RectF,
    /// The places panel (zero width when off).
    side: RectF,
    cols: [RectF; 3],
    rows: usize,
}

/// `sidebar`: the places panel is on and the window is wide enough for it.
fn layout(lk: &Look, w: f32, h: f32, preview: bool, sidebar: bool) -> Layout {
    let head = RectF::new(0.0, 0.0, w, lk.head_h);
    let status = RectF::new(0.0, (h - lk.status_h).max(head.bottom()), w, lk.status_h);
    let full = RectF::new(0.0, head.bottom(), w, (status.y - head.bottom()).max(0.0));
    let sw = if sidebar { lk.side_w.min(w * 0.3).round() } else { 0.0 };
    let side = RectF::new(0.0, full.y, sw, full.h);
    let body = RectF::new(sw, full.y, (w - sw).max(0.0), full.h);
    let mut ratio = lk.columns;
    if !preview {
        ratio[2] = 0.0;
    }
    let total: f32 = ratio.iter().sum::<f32>().max(0.01);
    let gaps = ratio.iter().filter(|r| **r > 0.0).count().saturating_sub(1) as f32 * lk.pad;
    let avail = (body.w - lk.pad * 2.0 - gaps).max(10.0);
    let vpad = lk.pad * 0.6;
    let mut x = body.x + lk.pad;
    let mut cols = [RectF::default(); 3];
    for i in 0..3 {
        if ratio[i] <= 0.0 {
            cols[i] = RectF::new(x, body.y + vpad, 0.0, 0.0);
            continue;
        }
        let cw = avail * ratio[i] / total;
        cols[i] = RectF::new(x, body.y + vpad, cw, (body.h - 2.0 * vpad).max(0.0));
        x += cw + lk.pad;
    }
    let rows = (cols[1].h / lk.row).floor().max(1.0) as usize;
    Layout { w, h, head, body, status, side, cols, rows }
}

#[derive(Clone, Debug)]
enum Hit {
    Row(usize),
    Parent(String, bool),
    Preview(String),
    Tab(usize),
    /// A window button of the own title bar: 0 minimize, 1 maximize / restore, 2 close.
    Caption(usize),
    /// A place of the places panel.
    Place(PathBuf),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Col {
    Parent,
    Current,
    Preview,
}

// ---------- the app ----------

struct App {
    hwnd: HWND,
    g: Gfx,
    rt: Option<ID2D1HwndRenderTarget>,
    s: f32,
    m: Model,
    cfg: FilesCfg,
    pool: Pool,
    undo: Vec<Undo>,
    busy: usize,
    caret: bool,
    hits: Vec<(RectF, Hit)>,
    /// Folder → its stamp when it was read (to notice changes).
    stamps: HashMap<PathBuf, u64>,
    icons: FileIcons,
    surrogate: Option<u16>,
    shown_status: Option<super::model::Status>,
    title: String,
    /// The own title bar is on.
    custom: bool,
    /// Window buttons under the mouse / pressed.
    hover: Option<usize>,
    pressed: Option<usize>,
    active: bool,
    head_h: f32,
    /// Pictures shown in the preview column.
    thumbs: HashMap<PathBuf, IWICBitmapSource>,
    /// Entries copied inside an archive (y): they never go to the system clipboard; p extracts them.
    /// Files yanked where the Windows clipboard cannot hold them (inside an archive, on a server), and cut.
    inner_yank: Option<(Vec<PathBuf>, bool)>,
    /// The list of names being edited for a bulk rename.
    bulk_file: Option<PathBuf>,
    /// The git branch of a folder, and when it was looked up.
    git: Option<(PathBuf, Option<String>, std::time::Instant)>,
    /// Counts the size of the hovered folder; what it is counting now, and the sizes known so far.
    sizer: Sizer,
    sizing: Option<PathBuf>,
    sizes: HashMap<PathBuf, Known>,
    /// The preview column is on screen.
    preview_shown: bool,
    /// Poll ticks (1 s): drives are read again every so often.
    ticks: u32,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

unsafe extern "system" fn wndproc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if m == WM_DESTROY {
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    // here, not in on_message: it also comes while the app is busy (SetWindowPos from inside a message)
    if m == WM_NCCALCSIZE && wp.0 != 0 && CUSTOM.load(Ordering::SeqCst) {
        return unsafe { nc_calc_size(h, wp, lp) };
    }
    let r = APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().and_then(|a| a.on_message(m, wp, lp))));
    match r {
        Some(r) => r,
        None => unsafe { DefWindowProcW(h, m, wp, lp) },
    }
}

/// Thickness of the sizing frame (the top one is inside our client area when the caption is ours).
fn frame_y(h: HWND) -> i32 {
    unsafe {
        let dpi = GetDpiForWindow(h);
        GetSystemMetricsForDpi(SM_CYFRAME, dpi) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, dpi)
    }
}

/// No caption: the client area starts at the top of the window. The side and bottom frames stay
/// (resizing, the DWM shadow and rounded corners keep working). Maximized windows hang over the
/// screen edge by the frame, so the top is pushed down by it.
unsafe fn nc_calc_size(h: HWND, wp: WPARAM, lp: LPARAM) -> LRESULT {
    unsafe {
        let p = &mut *(lp.0 as *mut NCCALCSIZE_PARAMS);
        let top = p.rgrc[0].top;
        DefWindowProcW(h, WM_NCCALCSIZE, wp, lp);
        p.rgrc[0].top = top;
        if IsZoomed(h).as_bool() {
            p.rgrc[0].top += frame_y(h);
        }
    }
    LRESULT(0)
}

fn caption_code(i: usize) -> u32 {
    [HTMINBUTTON, HTMAXBUTTON, HTCLOSE][i.min(2)]
}

fn caption_index(code: usize) -> Option<usize> {
    match code as u32 {
        HTMINBUTTON => Some(0),
        HTMAXBUTTON => Some(1),
        HTCLOSE => Some(2),
        _ => None,
    }
}

/// A path to run things in: the folder of the archive for paths inside one, the user's folder on a server.
fn real_dir(p: &Path) -> PathBuf {
    if sftp::is_remote(p) {
        return std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    }
    archive::split(p).and_then(|(a, _)| entry::parent(&a)).unwrap_or_else(|| p.to_path_buf())
}

/// Files that get a picture in the preview (when the shell has a thumbnail for them).
fn thumbable(p: &Path) -> bool {
    let ext = entry::ext_of(&entry::name_of(p));
    (super::style::kind_of(&ext) == super::style::Kind::Media || matches!(ext.as_str(), "pdf" | "jxl" | "dds" | "tga" | "raw" | "cr2" | "nef" | "dng" | "arw"))
        && !archive::is_virtual(p)
        && !sftp::is_remote(p)
}

fn lparam_xy(lp: LPARAM) -> (f32, f32) {
    ((lp.0 & 0xffff) as i16 as f32, ((lp.0 >> 16) & 0xffff) as i16 as f32)
}

/// WM_KEYDOWN → a key as vim sees it. Letters and punctuation follow the US layout positions,
/// so the keys work the same with the Ukrainian layout switched on.
pub fn press_from_vk(vk: u16, ctrl: bool, shift: bool, alt: bool) -> Option<Press> {
    let pick = |a: char, b: char| if shift { b } else { a };
    let key = match VIRTUAL_KEY(vk) {
        VK_UP => Key::Up,
        VK_DOWN => Key::Down,
        VK_LEFT => Key::Left,
        VK_RIGHT => Key::Right,
        VK_RETURN => Key::Enter,
        VK_ESCAPE => Key::Esc,
        VK_BACK => Key::Back,
        VK_TAB => Key::Tab,
        VK_HOME => Key::Home,
        VK_END => Key::End,
        VK_PRIOR => Key::PageUp,
        VK_NEXT => Key::PageDown,
        VK_DELETE => Key::Del,
        VK_SPACE => Key::Char(' '),
        VK_OEM_1 => Key::Char(pick(';', ':')),
        VK_OEM_PLUS => Key::Char(pick('=', '+')),
        VK_OEM_COMMA => Key::Char(pick(',', '<')),
        VK_OEM_MINUS => Key::Char(pick('-', '_')),
        VK_OEM_PERIOD => Key::Char(pick('.', '>')),
        VK_OEM_2 => Key::Char(pick('/', '?')),
        VK_OEM_3 => Key::Char(pick('`', '~')),
        VK_OEM_4 => Key::Char(pick('[', '{')),
        VK_OEM_5 => Key::Char(pick('\\', '|')),
        VK_OEM_6 => Key::Char(pick(']', '}')),
        VK_OEM_7 => Key::Char(pick('\'', '"')),
        VK_DIVIDE => Key::Char('/'),
        VK_MULTIPLY => Key::Char('*'),
        VK_SUBTRACT => Key::Char('-'),
        VK_ADD => Key::Char('+'),
        VK_DECIMAL => Key::Char('.'),
        v if (VK_F1.0..=VK_F24.0).contains(&v.0) => Key::F((v.0 - VK_F1.0 + 1) as u8),
        v if (0x41..=0x5A).contains(&v.0) => {
            let c = (v.0 as u8 as char).to_ascii_lowercase();
            Key::Char(if shift { c.to_ascii_uppercase() } else { c })
        }
        v if (0x30..=0x39).contains(&v.0) => {
            let d = (v.0 - 0x30) as usize;
            Key::Char(if shift { ")!@#$%^&*(".as_bytes()[d] as char } else { (b'0' + d as u8) as char })
        }
        v if (VK_NUMPAD0.0..=VK_NUMPAD9.0).contains(&v.0) => Key::Char((b'0' + (v.0 - VK_NUMPAD0.0) as u8) as char),
        _ => return None,
    };
    Some(Press { key, ctrl, shift, alt })
}

impl App {
    fn invalidate(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    fn client(&self) -> (f32, f32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        ((rc.right - rc.left) as f32, (rc.bottom - rc.top) as f32)
    }

    /// The places panel shows: it is on and the window (physical width `w`) is wide enough.
    fn sidebar_on(&self, w: f32) -> bool {
        self.cfg.sidebar && w >= self.cfg.sidebar_min_window * self.s
    }

    /// Look up the git branch of the current folder when it changed (or every few seconds: a checkout).
    fn refresh_git(&mut self) {
        if !self.cfg.status.iter().any(|s| s == "git") {
            self.git = None;
            return;
        }
        let cwd = self.m.cwd();
        let fresh = self.git.as_ref().is_some_and(|(p, _, t)| p == cwd && t.elapsed().as_secs() < 5);
        if fresh {
            return;
        }
        // only real folders: not This PC, search results, archives or servers
        let real = !cwd.as_os_str().is_empty() && !find::is_find(cwd) && !archive::is_virtual(cwd) && !sftp::is_remote(cwd);
        let b = if real { git_branch(cwd) } else { None };
        self.git = Some((cwd.to_path_buf(), b, std::time::Instant::now()));
    }

    fn update_rows(&mut self) {
        let (st, th) = FilesStyle::current();
        let lk = Look::new(&st, &th, self.s);
        let (w, h) = self.client();
        let lay = layout(&lk, w, h, self.m.preview, self.sidebar_on(w));
        self.m.set_rows(lay.rows);
    }

    fn on_message(&mut self, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        match m {
            WM_PAINT => {
                let mut ps = PAINTSTRUCT::default();
                unsafe { BeginPaint(self.hwnd, &mut ps) };
                self.render();
                unsafe {
                    let _ = EndPaint(self.hwnd, &ps);
                }
                Some(LRESULT(0))
            }
            WM_ERASEBKGND => Some(LRESULT(1)),
            WM_SIZE => {
                if let Some(rt) = &self.rt {
                    let size = D2D_SIZE_U { width: (lp.0 & 0xffff) as u32, height: ((lp.0 >> 16) & 0xffff) as u32 };
                    unsafe {
                        let _ = rt.Resize(&size);
                    }
                }
                self.update_rows();
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_DPICHANGED => {
                self.s = ((wp.0 >> 16) & 0xffff) as f32 / 96.0;
                let r = unsafe { &*(lp.0 as *const RECT) };
                unsafe {
                    let _ = SetWindowPos(self.hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
                }
                self.update_rows();
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_GETMINMAXINFO => {
                let mmi = unsafe { &mut *(lp.0 as *mut MINMAXINFO) };
                mmi.ptMinTrackSize = POINT { x: (360.0 * self.s) as i32, y: (220.0 * self.s) as i32 };
                Some(LRESULT(0))
            }
            WM_NCHITTEST if self.custom => {
                let def = unsafe { DefWindowProcW(self.hwnd, m, wp, lp) };
                if def.0 != HTCLIENT as isize {
                    return Some(def);
                }
                let mut pt = POINT { x: (lp.0 & 0xffff) as i16 as i32, y: ((lp.0 >> 16) & 0xffff) as i16 as i32 };
                unsafe {
                    let _ = ScreenToClient(self.hwnd, &mut pt);
                }
                Some(LRESULT(self.nc_hit(pt.x as f32, pt.y as f32) as isize))
            }
            WM_NCMOUSEMOVE if self.custom => {
                let hv = caption_index(wp.0);
                if hv != self.hover {
                    self.hover = hv;
                    self.invalidate();
                }
                if hv.is_some() {
                    let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE | TME_NONCLIENT, hwndTrack: self.hwnd, dwHoverTime: 0 };
                    unsafe {
                        let _ = TrackMouseEvent(&mut t);
                    }
                }
                None
            }
            WM_NCMOUSELEAVE | WM_MOUSELEAVE => {
                if self.hover.take().is_some() {
                    self.invalidate();
                }
                None
            }
            WM_MOUSEMOVE => {
                if self.hover.take().is_some() {
                    self.invalidate();
                }
                None
            }
            // the window buttons are ours: the default handling would draw classic ones
            WM_NCLBUTTONDOWN | WM_NCLBUTTONDBLCLK if self.custom && caption_index(wp.0).is_some() => {
                self.pressed = caption_index(wp.0);
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_NCLBUTTONUP if self.custom && caption_index(wp.0).is_some() => {
                let b = caption_index(wp.0);
                if b.is_some() && b == self.pressed.take() {
                    let cmd = match b {
                        Some(0) => SC_MINIMIZE,
                        Some(1) if unsafe { IsZoomed(self.hwnd) }.as_bool() => SC_RESTORE,
                        Some(1) => SC_MAXIMIZE,
                        _ => SC_CLOSE,
                    };
                    self.hover = None;
                    unsafe {
                        let _ = PostMessageW(Some(self.hwnd), WM_SYSCOMMAND, WPARAM(cmd as usize), LPARAM(0));
                    }
                }
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_LBUTTONUP => {
                if self.pressed.take().is_some() {
                    self.invalidate();
                }
                None
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => self.key(m, wp),
            WM_SYSKEYUP | WM_SYSCHAR => Some(LRESULT(0)),
            WM_CHAR => {
                self.char(wp.0 as u16);
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let (x, y) = lparam_xy(lp);
                if self.m.help {
                    self.m.help = false;
                } else if let Some(hit) = self.hit(x, y) {
                    match hit {
                        Hit::Row(i) => {
                            self.m.click_row(i);
                            self.after();
                            self.maybe_drag(i, lp);
                        }
                        Hit::Parent(n, d) => self.m.click_parent(&n, d),
                        Hit::Preview(n) => self.m.click_preview(&n),
                        Hit::Tab(i) => self.m.switch_tab(i),
                        Hit::Place(p) => self.m.click_place(p),
                        Hit::Caption(_) => {}
                    }
                }
                self.after();
                Some(LRESULT(0))
            }
            WM_LBUTTONDBLCLK => {
                let (x, y) = lparam_xy(lp);
                if let Some(Hit::Row(i)) = self.hit(x, y) {
                    self.m.open_row(i);
                    self.after();
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let d = ((wp.0 >> 16) & 0xffff) as i16;
                self.m.scroll(if d > 0 { -3 } else { 3 });
                self.after();
                Some(LRESULT(0))
            }
            WM_XBUTTONUP => {
                let b = (wp.0 >> 16) & 0xffff;
                self.m.act(if b == 1 { Action::Back } else { Action::Forward });
                self.after();
                Some(LRESULT(1))
            }
            WM_TIMER => {
                match wp.0 {
                    T_CARET => self.caret = !self.caret,
                    T_STATUS => {
                        self.m.clear_status();
                        self.shown_status = None;
                        unsafe {
                            let _ = KillTimer(Some(self.hwnd), T_STATUS);
                        }
                    }
                    T_POLL => {
                        self.ticks = self.ticks.wrapping_add(1);
                        // free space and new drives (This PC is not watched like a folder)
                        if self.m.keep_drives && self.ticks.is_multiple_of(20) {
                            self.m.reload(Path::new(""));
                            self.flush();
                        }
                        let v: Vec<(PathBuf, u64)> = self.m.watched().into_iter().filter_map(|p| self.stamps.get(&p).map(|s| (p, *s))).collect();
                        if !v.is_empty() {
                            self.pool.push(Job::Stamps(v));
                        }
                        if self.active {
                            self.refresh_size();
                        }
                        return Some(LRESULT(0));
                    }
                    _ => {}
                }
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_DONE => {
                self.drain();
                Some(LRESULT(0))
            }
            WM_CLIPBOARDUPDATE => {
                self.sync_yank();
                self.invalidate();
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                self.active = (wp.0 & 0xffff) != 0;
                self.invalidate();
                None
            }
            _ => None,
        }
    }

    /// The button went down on row `i`: if the mouse moves past the system drag threshold
    /// before it is released, drag the row (or the selection it belongs to) out of the window.
    fn maybe_drag(&mut self, i: usize, lp: LPARAM) {
        let (x, y) = lparam_xy(lp);
        let mut pt = POINT { x: x as i32, y: y as i32 };
        unsafe {
            let _ = ClientToScreen(self.hwnd, &mut pt);
            // DragDetect runs its own little loop: true once the mouse leaves the drag rectangle
            if !DragDetect(self.hwnd, pt).as_bool() {
                return;
            }
        }
        let paths = self.m.drag_paths(i);
        if paths.is_empty() {
            return;
        }
        if paths.iter().any(|p| archive::is_virtual(p)) {
            self.m.set_status("files inside an archive cannot be dragged out: y, then p extracts them", true);
            return;
        }
        if paths.iter().any(|p| sftp::is_remote(p)) {
            self.m.set_status("files on a server cannot be dragged out: y, then p in a folder downloads them", true);
            return;
        }
        let n = paths.len();
        match ops::drag_files(self.hwnd, &paths) {
            Ok(ops::Dropped::Nothing) => {}
            Ok(d) => {
                let what = match d {
                    ops::Dropped::Moved => "moved",
                    ops::Dropped::Linked => "linked",
                    _ => "copied",
                };
                self.m.set_status(format!("{} {what} by drag and drop", if n == 1 { "1 item".to_string() } else { format!("{n} items") }), false);
                if d == ops::Dropped::Moved {
                    let cwd = self.m.cwd().to_path_buf();
                    self.m.reload(&cwd);
                }
            }
            Err(e) => self.m.set_status(format!("drag and drop failed: {}", e.message()), true),
        }
    }

    fn hit(&self, x: f32, y: f32) -> Option<Hit> {
        self.hits.iter().find(|(r, _)| r.contains(x, y)).map(|(_, h)| h.clone())
    }

    /// The own title bar: what is under a client point (resize edge, window button, caption).
    fn nc_hit(&self, x: f32, y: f32) -> u32 {
        let (w, _) = self.client();
        if !unsafe { IsZoomed(self.hwnd) }.as_bool() {
            let b = frame_y(self.hwnd) as f32;
            if y < b {
                return if x < b * 2.0 {
                    HTTOPLEFT
                } else if x > w - b * 2.0 {
                    HTTOPRIGHT
                } else {
                    HTTOP
                };
            }
        }
        match self.hit(x, y) {
            Some(Hit::Caption(i)) => caption_code(i),
            Some(_) => HTCLIENT,
            None if y < self.head_h && !self.m.help => HTCAPTION,
            None => HTCLIENT,
        }
    }

    /// The title bar style changed: rebuild the frame.
    fn set_custom(&mut self, on: bool) {
        self.custom = on;
        CUSTOM.store(on, Ordering::SeqCst);
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }

    fn thumb_px(&self) -> i32 {
        let (w, h) = self.client();
        (w * 0.45).min(h).clamp(128.0, 1024.0) as i32
    }

    fn key(&mut self, msg: u32, wp: WPARAM) -> Option<LRESULT> {
        let vk = wp.0 as u16;
        let down = |k: VIRTUAL_KEY| unsafe { GetKeyState(k.0 as i32) } < 0;
        let (ctrl, shift) = (down(VK_CONTROL), down(VK_SHIFT));
        let alt = msg == WM_SYSKEYDOWN || down(VK_MENU);
        if alt && vk == VK_F4.0 {
            return None;
        }
        if alt && !ctrl && vk == VK_SPACE.0 {
            // the window menu (move, size, minimize…): keys are not translated, so ask for it directly
            unsafe {
                let _ = PostMessageW(Some(self.hwnd), WM_SYSCOMMAND, WPARAM(SC_KEYMENU as usize), LPARAM(' ' as isize));
            }
            return Some(LRESULT(0));
        }
        if self.m.in_input() {
            if alt {
                return Some(LRESULT(0));
            }
            self.m.input_key(VIRTUAL_KEY(vk), ctrl, shift, crate::shell::launcher::get_clipboard, crate::shell::launcher::set_clipboard);
        } else {
            match press_from_vk(vk, ctrl, shift, alt) {
                Some(p) => self.m.press(p),
                None => return Some(LRESULT(0)),
            }
        }
        self.caret = true;
        self.after();
        Some(LRESULT(0))
    }

    fn char(&mut self, c: u16) {
        if !self.m.in_input() {
            return;
        }
        let ch = match c {
            0xD800..=0xDBFF => {
                self.surrogate = Some(c);
                return;
            }
            0xDC00..=0xDFFF => self.surrogate.take().and_then(|hi| String::from_utf16_lossy(&[hi, c]).chars().next()),
            c => char::from_u32(c as u32),
        };
        if let Some(ch) = ch {
            self.m.input_char(ch);
            self.caret = true;
            self.after();
        }
    }

    /// After every change: carry out effects, update timers and the title, repaint.
    fn after(&mut self) {
        self.flush();
        if self.m.quit {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
            return;
        }
        let input = self.m.in_input();
        INPUT.store(input, Ordering::SeqCst);
        unsafe {
            if input {
                SetTimer(Some(self.hwnd), T_CARET, 530, None);
            } else {
                let _ = KillTimer(Some(self.hwnd), T_CARET);
            }
        }
        if self.m.status != self.shown_status {
            self.shown_status = self.m.status.clone();
            if self.shown_status.is_some() {
                unsafe { SetTimer(Some(self.hwnd), T_STATUS, 6000, None) };
            }
        }
        let t = format!("{} — Files", entry::name_of(self.m.cwd()));
        if t != self.title {
            let w = wide(&t);
            unsafe {
                let _ = SetWindowTextW(self.hwnd, PCWSTR(w.as_ptr()));
            }
            self.title = t;
        }
        self.invalidate();
    }

    fn exec(&self, cmd: String, dir: &Path) {
        self.exec_as(cmd, dir, false);
    }

    fn exec_as(&self, cmd: String, dir: &Path, admin: bool) {
        // the folder is the program's working folder only: this process's current folder never
        // changes (Windows would look for programs and DLLs there)
        let dir = (!dir.as_os_str().is_empty()).then(|| real_dir(dir));
        let job = if admin { crate::launch::spawn_admin(cmd, dir, crate::win::val(self.hwnd)) } else { crate::launch::spawn_in(cmd, dir) };
        std::thread::spawn(move || {
            if let Ok(Err(e)) = job.join() {
                post(Done::Status(e, true));
            }
        });
    }

    /// Count the hovered folder if its size is not known or is old. Not during an operation on files.
    fn refresh_size(&mut self) {
        let target = (self.cfg.dir_sizes && self.preview_shown && self.busy == 0)
            .then(|| self.m.hovered().filter(|e| e.dir).map(|e| entry::child(self.m.cwd(), &e.name)))
            .flatten();
        if self.sizing.is_some() && self.sizing == target {
            return;
        }
        if let Some(p) = self.sizing.take() {
            // left before the end: half a size must not stay
            if self.sizes.get(&p).is_some_and(|k| !k.size.done) {
                self.sizes.remove(&p);
            }
            self.sizer.want(None);
        }
        if let Some(p) = target.filter(|p| self.sizes.get(p).is_none_or(Known::due) && size::countable(p)) {
            self.sizer.want(Some(p.clone()));
            self.sizing = Some(p);
        }
    }

    /// `p` was read again: sizes of the folders in it and around it may have changed.
    fn sizes_changed(&mut self, p: &Path) {
        for (k, v) in &mut self.sizes {
            v.stale |= p.starts_with(k) || k.parent() == Some(p);
        }
    }

    fn start_op(&mut self, op: Op, label: &str) {
        self.busy += 1;
        self.refresh_size();
        self.sizer.stop();
        self.m.set_status(label, false);
        let h = self.hwnd.0 as isize;
        ops::spawn_com(move || post(Done::Op(ops::run(op, h))));
    }

    fn flush(&mut self) {
        use super::model::Effect;
        for e in self.m.take_effects() {
            match e {
                Effect::List(p) => self.pool.push(Job::List(p)),
                Effect::Peek(p) => {
                    if self.m.preview && thumbable(&p) {
                        let px = self.thumb_px();
                        self.pool.push(Job::Thumb(p, px));
                    } else {
                        self.pool.push(Job::Peek(p));
                    }
                }
                Effect::Open(p) => ops::spawn_com(move || {
                    let r = local_file(p).and_then(|p| ops::shell_open(&p));
                    if let Err(e) = r {
                        post(Done::Status(e, true));
                    }
                }),
                Effect::OpenWith(p) => {
                    let h = self.hwnd.0 as isize;
                    ops::spawn_com(move || {
                        let r = local_file(p).and_then(|p| ops::open_with(h, &p));
                        if let Err(e) = r {
                            post(Done::Status(e, true));
                        }
                    });
                }
                Effect::Terminal { dir, admin: true } if sftp::is_remote(&dir) => {
                    self.m.set_status("on a server: ! opens a terminal, use sudo in it", true);
                }
                Effect::Terminal { dir, .. } if sftp::is_remote(&dir) => match sftp::terminal_cmd(&dir) {
                    Some(cmd) => self.exec(cmd, &dir),
                    None => self.m.set_status("no terminal here: the path has characters a command line cannot carry safely", true),
                },
                Effect::Terminal { dir, admin } => {
                    let dir = real_dir(&dir);
                    let own = admin && !self.cfg.terminal_admin.trim().is_empty();
                    let cmd = terminal_cmd(if own { &self.cfg.terminal_admin } else { &self.cfg.terminal }, &dir);
                    self.exec_as(cmd, &dir, admin);
                }
                Effect::Properties(p) if archive::is_virtual(&p) => self.m.set_status("no properties for files inside an archive", true),
                Effect::Properties(p) if sftp::is_remote(&p) => self.m.set_status("no properties for files on a server", true),
                Effect::Properties(p) => ops::properties(self.hwnd, &p),
                Effect::Yank { paths, .. } if paths.iter().any(|p| archive::is_virtual(p)) => {
                    let n = paths.len();
                    self.inner_yank = Some((paths, false));
                    self.m.set_status(format!("{} copied from the archive: p extracts {}", n, if n == 1 { "it" } else { "them" }), false);
                }
                // files on a server cannot go on the Windows clipboard: they stay in tessel-files
                Effect::Yank { paths, cut } if paths.iter().any(|p| sftp::is_remote(p)) => {
                    let n = paths.len();
                    self.inner_yank = Some((paths, cut));
                    let verb = if cut { "cut" } else { "copied" };
                    self.m.set_status(format!("{} {verb} on the server: p in a folder pastes {}", n, if n == 1 { "it" } else { "them" }), false);
                }
                Effect::Yank { paths, cut } => {
                    self.inner_yank = None;
                    if !ops::set_clipboard_files(self.hwnd, &paths, cut) {
                        self.m.set_status("the clipboard is busy, try again", true);
                    }
                }
                Effect::Unyank => {
                    self.inner_yank = None;
                    ops::clear_clipboard_files();
                }
                Effect::Paste { dst, force } if self.inner_yank.is_some() => {
                    let (paths, cut) = self.inner_yank.clone().unwrap_or_default();
                    if paths.iter().any(|p| sftp::is_remote(p)) {
                        if cut {
                            self.inner_yank = None;
                        }
                        let label = if cut { "moving…" } else if sftp::is_remote(&dst) { "copying…" } else { "downloading…" };
                        self.start_op(Op::Paste { srcs: paths, dst, cut, force }, label);
                    } else {
                        self.start_op(Op::Extract { paths, dst }, "extracting…");
                    }
                }
                Effect::Paste { dst, force } => match ops::clipboard_files() {
                    Some((srcs, cut)) => {
                        let label = if sftp::is_remote(&dst) { "uploading…" } else if cut { "moving…" } else { "copying…" };
                        self.start_op(Op::Paste { srcs, dst, cut, force }, label)
                    }
                    None => self.m.set_status("no files on the clipboard (y / x copies, Explorer's Ctrl+C works too)", true),
                },
                Effect::Trash(v) => self.start_op(Op::Trash(v), "moving to the Recycle Bin…"),
                Effect::Delete(v) => self.start_op(Op::Delete(v), "deleting…"),
                Effect::Rename { from, to } => self.start_op(Op::Rename { from, to }, "renaming…"),
                Effect::Create { path, dir } => self.start_op(Op::Create { path, dir }, "creating…"),
                Effect::CopyText(t) => crate::shell::launcher::set_clipboard(&t),
                Effect::Undo => match self.undo.pop() {
                    Some(u) => self.start_op(Op::Undo(u), "undoing…"),
                    None => self.m.set_status("nothing to undo", false),
                },
                Effect::SaveMarks => save_marks(&self.m.marks, &self.cfg),
                Effect::Exec(cmd) => {
                    let d = self.m.cwd().to_path_buf();
                    self.exec(cmd, &d);
                }
                Effect::Refresh => self.reload_config(),
                Effect::Extract { paths, dst } => self.start_op(Op::Extract { paths, dst }, "extracting…"),
                Effect::Compress { paths, dst } => self.start_op(Op::Compress { paths, dst }, "packing…"),
                Effect::BulkRename(paths) => self.bulk_start(&paths),
                Effect::BulkApply(paths) => self.bulk_apply(paths),
            }
        }
    }

    fn drain(&mut self) {
        let items: Vec<Done> = std::mem::take(&mut *INBOX.lock().unwrap());
        for d in items {
            match d {
                Done::Listed { path, res, stamp } => {
                    self.stamps.insert(path.clone(), stamp);
                    self.sizes_changed(&path);
                    self.m.listed(path, res);
                }
                Done::Peeked(p, pk) => self.m.peeked(p, pk),
                Done::DirSize(p, size) => {
                    let current = self.sizing.as_ref() == Some(&p);
                    if size.done && current {
                        self.sizing = None;
                    }
                    // while counting again the old size stays on screen
                    if size.done || (current && self.sizes.get(&p).is_none_or(|k| !k.size.done)) {
                        if self.sizes.len() > 1000 {
                            self.sizes.clear();
                        }
                        self.sizes.insert(p, Known { size, at: std::time::Instant::now(), stale: false });
                    }
                }
                Done::Icon(p, px, pic) => self.icons.loaded(&self.g, &p, px, pic),
                Done::Thumb(p, pic) => match pic.and_then(|(w, h, px)| gfx::wic_from_pixels(&self.g, w, h, &px)) {
                    Some(img) => {
                        if self.thumbs.len() > 48 {
                            self.thumbs.clear();
                        }
                        self.thumbs.insert(p.clone(), img);
                        self.m.peeked(p, Peek::Image);
                    }
                    // no picture: show the beginning of the file instead
                    None => self.pool.push(Job::Peek(p)),
                },
                Done::Changed(v) => {
                    for p in v {
                        self.m.peeks.retain(|k, _| k.parent() != Some(p.as_path()));
                        self.thumbs.retain(|k, _| k.parent() != Some(p.as_path()));
                        self.m.reload(&p);
                    }
                }
                Done::Op(r) => {
                    self.busy = self.busy.saturating_sub(1);
                    if let Some(u) = r.undo {
                        self.undo.push(u);
                        if self.undo.len() > 100 {
                            self.undo.remove(0);
                        }
                    }
                    for t in &r.touched {
                        self.m.peeks.retain(|k, _| k.parent() != Some(t.as_path()));
                        self.thumbs.retain(|k, _| k.parent() != Some(t.as_path()));
                        self.m.reload(t);
                    }
                    // search results show files of many folders: run the search again
                    let finds: Vec<PathBuf> = self.m.tabs.iter().map(|t| t.cwd.clone()).filter(|p| find::is_find(p)).collect();
                    for p in finds {
                        self.m.reload(&p);
                    }
                    if r.moved_cut {
                        ops::clear_clipboard_files();
                        self.m.yank_done();
                    }
                    self.m.set_status(r.message, r.error);
                }
                Done::Status(t, e) => self.m.set_status(t, e),
            }
        }
        self.after();
    }

    /// The clipboard changed (here or in Explorer): mark the files that are on it.
    fn sync_yank(&mut self) {
        self.inner_yank = None;
        self.m.yank = ops::clipboard_files().map(|(paths, cut)| super::model::Yank { paths, cut });
    }

    /// Bulk rename, step 1: the names go to a text file, one per line, and the editor opens it.
    fn bulk_start(&mut self, paths: &[PathBuf]) {
        let dir = std::env::temp_dir().join("tessel-files");
        let file = dir.join(format!("rename-{}.txt", std::process::id()));
        let text: String = paths.iter().map(|p| entry::name_of(p) + "\r\n").collect();
        if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, text)) {
            self.m.mode = Mode::Normal;
            self.m.set_status(format!("bulk rename: {}", entry::short_error(&e)), true);
            return;
        }
        let f = file.display().to_string();
        let cmd = if self.cfg.editor.contains("{file}") { self.cfg.editor.replace("{file}", &f) } else { format!("{} \"{f}\"", self.cfg.editor) };
        let cwd = self.m.cwd().to_path_buf();
        self.exec(cmd, &cwd);
        self.bulk_file = Some(file);
    }

    /// Bulk rename, step 2 (Enter): read the names back and rename.
    fn bulk_apply(&mut self, paths: Vec<PathBuf>) {
        let Some(file) = self.bulk_file.clone() else { return };
        let plan = std::fs::read(&file)
            .map_err(|e| entry::short_error(&e))
            .map(|b| String::from_utf8(b.clone()).unwrap_or_else(|_| crate::shell::launcher::decode_cp(&b, unsafe { windows::Win32::Globalization::GetACP() })))
            .and_then(|t| ops::plan_bulk(&paths, &t));
        match plan {
            Ok(pairs) => {
                let _ = std::fs::remove_file(&file);
                self.bulk_file = None;
                if pairs.is_empty() {
                    self.m.set_status("no names changed", false);
                } else {
                    self.start_op(Op::BulkRename(pairs), "renaming…");
                }
            }
            Err(e) => {
                // stay in the mode: fix the file, Enter again
                self.m.mode = Mode::Confirm(Confirm::BulkRename(paths));
                self.m.set_status(e, true);
            }
        }
    }

    fn reload_config(&mut self) {
        let (cfg, mut warns) = crate::shell::launcher_cfg::read_config();
        if let Err(e) = crate::theme::apply(&cfg) {
            warns.push(e);
        }
        self.cfg = cfg.file_manager.clone();
        if self.cfg.custom_titlebar() != self.custom {
            self.set_custom(self.cfg.custom_titlebar());
        }
        let (k, kw) = Keymap::build(&self.cfg.keys);
        warns.extend(kw);
        self.m.keymap = k;
        self.m.preview = self.cfg.preview;
        self.m.confirm_trash = self.cfg.confirm_trash;
        apply_view(&mut self.m, &self.cfg);
        sftp::configure(&self.cfg.sftp);
        self.icons = FileIcons::default();
        match warns.first() {
            Some(w) => self.m.set_status(w.clone(), true),
            None => self.m.set_status("config and theme reloaded", false),
        }
        self.update_rows();
    }

    // ---------- drawing ----------

    fn create_rt(&self) -> Option<ID2D1HwndRenderTarget> {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetClientRect(self.hwnd, &mut rc);
        }
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT { format: DXGI_FORMAT_B8G8R8A8_UNORM, alphaMode: D2D1_ALPHA_MODE_IGNORE },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let hp = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd: self.hwnd,
            pixelSize: D2D_SIZE_U { width: (rc.right - rc.left).max(1) as u32, height: (rc.bottom - rc.top).max(1) as u32 },
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let rt = unsafe { self.g.d2d.CreateHwndRenderTarget(&props, &hp) }.ok()?;
        unsafe { rt.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_CLEARTYPE) };
        Some(rt)
    }

    fn render(&mut self) {
        if self.rt.is_none() {
            self.rt = self.create_rt();
        }
        let Some(rt) = self.rt.clone() else { return };
        let (st, th) = FilesStyle::current();
        let lk = Look::new(&st, &th, self.s);
        let size = unsafe { rt.GetPixelSize() };
        let lay = layout(&lk, size.width as f32, size.height as f32, self.m.preview, self.sidebar_on(size.width as f32));
        self.refresh_git();
        self.preview_shown = lay.cols[2].w > 0.0;
        self.refresh_size();
        if lay.rows != self.m.rows {
            self.m.set_rows(lay.rows);
        }
        let mut hits = vec![];
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&D2D1_COLOR_F { r: lk.base.0, g: lk.base.1, b: lk.base.2, a: 1.0 }));
        }
        let cap = self.custom.then(|| Caption {
            hover: self.hover,
            pressed: self.pressed,
            zoomed: unsafe { IsZoomed(self.hwnd) }.as_bool(),
            active: self.active,
        });
        {
            let App { g, m, icons, busy, caret, thumbs, cfg, git, sizes, .. } = self;
            let mut c = Canvas::new(g, &rt);
            let ui = Ui { busy: *busy, caret: *caret, cap, thumbs, sizes, status: &cfg.status, git: git.as_ref().and_then(|g| g.1.as_deref()) };
            draw(&mut c, &lk, &lay, m, icons, &ui, &mut hits);
        }
        // own icons this frame needed: the newest go first, so the rows on screen come before old requests
        for (p, px) in std::mem::take(&mut self.icons.want) {
            self.pool.push(Job::Icon(p, px));
        }
        self.head_h = lay.head.h;
        if let Err(e) = unsafe { rt.EndDraw(None, None) } {
            if e.code() == D2DERR_RECREATE_TARGET {
                self.rt = None;
                self.invalidate();
            } else {
                crate::log::warn(format!("tessel-files: EndDraw: {e}"));
            }
        }
        self.hits = hits;
    }
}

struct Caption {
    hover: Option<usize>,
    pressed: Option<usize>,
    zoomed: bool,
    active: bool,
}

struct Ui<'a> {
    busy: usize,
    caret: bool,
    /// The own title bar's buttons.
    cap: Option<Caption>,
    thumbs: &'a HashMap<PathBuf, IWICBitmapSource>,
    /// Sizes of folders with everything inside.
    sizes: &'a HashMap<PathBuf, Known>,
    /// `[files] status`.
    status: &'a [String],
    /// The git branch of the current folder.
    git: Option<&'a str>,
}

/// A file inside an archive is opened through a temporary copy.
/// A file to hand to Windows: a temporary copy for one inside an archive or on a server; a server copy is
/// sent back whenever it is saved.
fn local_file(p: PathBuf) -> Result<PathBuf, String> {
    if sftp::is_remote(&p) {
        let local = sftp::local_copy(&p)?;
        sftp::watch(local.clone(), p, |t, e| post(Done::Status(t, e)));
        return Ok(local);
    }
    if archive::is_virtual(&p) { archive::temp_copy(&p) } else { Ok(p) }
}

fn draw(c: &mut Canvas, lk: &Look, lay: &Layout, m: &Model, icons: &mut FileIcons, ui: &Ui, hits: &mut Vec<(RectF, Hit)>) {
    let s = lk.s;
    c.fill(RectF::new(0.0, 0.0, lay.w, lay.h), paint(&lk.background, true));
    if let Some(wv) = &lk.wave {
        ornament::wave(c, wv, lay.body, s);
    }
    c.fill(lay.head, paint(&lk.header, true));
    c.line(0.0, lay.head.bottom() - 0.5, lay.w, lay.head.bottom() - 0.5, 1.0, lk.sep);
    draw_header(c, lk, lay, m, ui.cap.as_ref(), hits);
    draw_sidebar(c, lk, lay.side, m, icons, hits);

    let cwd = m.cwd().to_path_buf();
    // separators between the columns
    for i in 0..2 {
        let (a, b) = (lay.cols[i], lay.cols[i + 1]);
        if a.w > 0.0 && b.w > 0.0 {
            let x = (a.right() + b.x) / 2.0;
            c.line(x, a.y, x, a.bottom(), 1.0, lk.sep);
        }
    }
    // parent
    if lay.cols[0].w > 0.0
        && let Some(par) = entry::parent(&cwd)
        && let Some(list) = m.visible(&par)
    {
        let name = entry::name_of(&cwd);
        let cur = list.iter().position(|e| e.name == name);
        let top = side_top(cur, lay.rows, list.len());
        draw_list(c, lk, lay.cols[0], &list, &par, cur, top, Col::Parent, m, icons, hits);
    }
    // current
    let r = lay.cols[1];
    match m.listing(&cwd) {
        None => draw_note(c, lk, r, "loading…", lk.faint),
        Some(l) if l.error.is_some() => draw_note(c, lk, r, l.error.as_deref().unwrap_or(""), lk.error),
        Some(_) => {
            let list = m.shown();
            if list.is_empty() {
                draw_note(c, lk, r, if m.tab().filter.is_empty() { "empty folder" } else { "no matches" }, lk.faint);
            } else {
                draw_list(c, lk, r, &list, &cwd, Some(m.tab().cursor), m.tab().top, Col::Current, m, icons, hits);
            }
        }
    }
    // preview
    let r = lay.cols[2];
    if r.w > 0.0
        && let Some(e) = m.hovered()
    {
        let p = entry::child(&cwd, &e.name);
        if e.dir || m.is_archive_here(e) {
            let visible = m.visible(&p);
            let hh = draw_dir_head(c, lk, r, &p, e, visible.as_deref(), ui.sizes.get(&p).map(|k| &k.size), icons);
            let r = RectF::new(r.x, r.y + hh, r.w, (r.h - hh).max(0.0));
            match (m.listing(&p), visible) {
                (Some(l), _) if l.error.is_some() => draw_note(c, lk, r, l.error.as_deref().unwrap_or(""), lk.error),
                (_, Some(list)) if list.is_empty() => draw_note(c, lk, r, "empty", lk.faint),
                (_, Some(list)) => {
                    let cur = m.memo(&p).and_then(|n| list.iter().position(|x| x.name == n));
                    let rows = (r.h / lk.row).floor().max(1.0) as usize;
                    let top = side_top(cur, rows, list.len());
                    draw_list(c, lk, r, &list, &p, cur, top, Col::Preview, m, icons, hits);
                }
                _ => draw_note(c, lk, r, "reading…", lk.faint),
            }
        } else {
            draw_file(c, lk, r, &p, e, m.peeks.get(&p), ui.thumbs.get(&p), icons);
        }
    }
    draw_status(c, lk, lay, m, ui);
    if m.help {
        draw_help(c, lk, lay, m);
    }
}

/// First row of a side column so that its cursor is visible.
fn side_top(cur: Option<usize>, rows: usize, len: usize) -> usize {
    match cur {
        Some(c) if c >= rows => (c + 1 - rows / 2).min(len.saturating_sub(rows)),
        _ => 0,
    }
}

fn draw_note(c: &mut Canvas, lk: &Look, r: RectF, text: &str, col: Color) {
    let t = RectF::new(r.x + 10.0 * lk.s, r.y, r.w - 20.0 * lk.s, lk.row);
    c.text(text, &lk.f_list, t, Paint::Solid(col), Align::Left);
}

#[allow(clippy::too_many_arguments)]
fn draw_list(c: &mut Canvas, lk: &Look, r: RectF, list: &[&Entry], dir: &Path, cursor: Option<usize>, top: usize, col: Col, m: &Model, icons: &mut FileIcons, hits: &mut Vec<(RectF, Hit)>) {
    let s = lk.s;
    let rows = (r.h / lk.row).floor().max(1.0) as usize;
    let cols = if col == Col::Current { list_columns(c, lk, r, m) } else { vec![] };
    let now = entry::now_ticks();
    c.push_clip(r);
    for (i, e) in list.iter().enumerate().skip(top).take(rows) {
        let y = r.y + (i - top) as f32 * lk.row;
        let rr = RectF::new(r.x, y, r.w, lk.row);
        let path = entry::child(dir, &e.name);
        let is_cur = cursor == Some(i);
        let active = col == Col::Current;
        let selected = if active { m.is_selected(i, &path) } else { m.is_selected_path(&path) };
        if selected {
            c.fill_round(rr.inset(0.0, 1.0), lk.radius, Paint::Solid(lk.marked.alpha(0.12)));
        }
        if is_cur {
            let fill = if active { &lk.cursor } else { &lk.cursor_inactive };
            c.fill_round(rr.inset(0.0, 1.0), lk.radius, paint(fill, false));
            if active && lk.bar_w > 0.0 {
                c.fill(RectF::new(rr.x, rr.y + rr.h * 0.22, lk.bar_w, rr.h * 0.56), Paint::Solid(lk.bar));
            }
        }
        if selected {
            c.fill_round(RectF::new(rr.x + lk.bar_w + 2.0 * s, rr.y + rr.h * 0.25, 3.0 * s, rr.h * 0.5), 1.5 * s, Paint::Solid(lk.marked));
        }
        let mut x = rr.x + 11.0 * s;
        if lk.show_icons {
            let ir = RectF::new(x, rr.y + (rr.h - lk.icon) / 2.0, lk.icon, lk.icon);
            if is_cur
                && active
                && let Some(g) = lk.glow
            {
                c.glow(RectF::new(ir.x - lk.icon * 0.8, ir.y - lk.icon * 0.6, lk.icon * 2.6, lk.icon * 2.2), g);
            }
            if let Some(img) = icons.get(c.g, &path, e, lk.icon.round() as i32) {
                c.image(&img, ir, if e.hidden { lk.hidden_alpha } else { 1.0 });
            }
            x += lk.icon + 7.0 * s;
        }
        let mut right = rr.right() - 8.0 * s;
        if active {
            let ic = if is_cur { lk.dim } else { lk.faint };
            if !e.note.is_empty() {
                // a drive's label and free space, a host's kind
                // (a little slack: DirectWrite trims text that is a hair wider than the measured box)
                let iw = (c.g.measure(&e.note, &lk.f_info).0 + 4.0 * s).min(r.w * 0.5);
                c.text(&e.note, &lk.f_info, RectF::new(right - iw, rr.y, iw, rr.h), Paint::Solid(ic), Align::Right);
                right -= iw + 12.0 * s;
            } else {
                for (name, w) in cols.iter().rev() {
                    let text = match name.as_str() {
                        "size" if !e.dir => entry::human_size(e.size),
                        "modified" if m.full_dates => entry::format_time(e.modified),
                        "modified" => entry::short_time(e.modified, now),
                        "type" => icons.type_name(e),
                        _ => String::new(),
                    };
                    let align = if name == "type" { Align::Left } else { Align::Right };
                    c.text(&text, &lk.f_info, RectF::new(right - w, rr.y, *w, rr.h), Paint::Solid(ic), align);
                    right -= w + 14.0 * s;
                }
            }
        }
        let mut color = match m.yanked(&path) {
            Some(true) => lk.cut,
            Some(false) => lk.copied,
            None if is_cur && active => lk.cursor_text,
            None => lk.name_color(e.dir, e.link, &e.ext()),
        };
        if col == Col::Parent && !is_cur {
            color = color.alpha(0.7);
        }
        if e.hidden {
            color = color.alpha(lk.hidden_alpha);
        }
        if find::is_find(dir) {
            // a search result: its name, then the folder it is in
            let (name, folder) = find::split_name(&e.name);
            let nw = (c.g.measure(&name, &lk.f_list).0 + 2.0 * s).min((right - x).max(0.0));
            c.text(&name, &lk.f_list, RectF::new(x, rr.y, nw, rr.h), Paint::Solid(color), Align::Left);
            let fx = x + nw + 10.0 * s;
            if right > fx {
                let fc = if is_cur && active { lk.dim } else { lk.faint };
                c.text(&folder, &lk.f_info, RectF::new(fx, rr.y, right - fx, rr.h), Paint::Solid(fc), Align::Left);
            }
        } else {
            let name = if e.link { format!("{}  ⤷", e.name) } else { e.name.clone() };
            c.text(&name, &lk.f_list, RectF::new(x, rr.y, (right - x).max(0.0), rr.h), Paint::Solid(color), Align::Left);
        }
        hits.push((
            rr,
            match col {
                Col::Current => Hit::Row(i),
                Col::Parent => Hit::Parent(e.name.clone(), e.dir),
                Col::Preview => Hit::Preview(e.name.clone()),
            },
        ));
    }
    c.pop_clip();
    if col == Col::Current && list.len() > rows {
        let th = (r.h * rows as f32 / list.len() as f32).max(18.0 * s);
        let ty = r.y + (r.h - th) * (top as f32 / (list.len() - rows) as f32).min(1.0);
        c.fill_round(RectF::new(r.right() - 2.5 * s, ty, 2.5 * s, th), 1.25 * s, Paint::Solid(lk.faint.alpha(0.7)));
    }
}

/// The columns after the name that fit in the current list, left to right, with their widths:
/// the name keeps at least 35 % of the width; the first configured columns give way first.
fn list_columns(c: &Canvas, lk: &Look, r: RectF, m: &Model) -> Vec<(String, f32)> {
    let s = lk.s;
    let gap = 14.0 * s;
    let name_min = (r.w * 0.35).max(140.0 * s);
    let mut used = 11.0 * s + lk.icon + 7.0 * s + 8.0 * s;
    let mut out: Vec<(String, f32)> = vec![];
    for name in m.columns.iter().rev() {
        let w = match name.as_str() {
            "size" => c.g.measure("999.9 MB", &lk.f_info).0,
            "modified" if m.full_dates => c.g.measure("2026-12-16 14:32", &lk.f_info).0,
            "modified" => c.g.measure("Sep 2026", &lk.f_info).0,
            "type" => 104.0 * s,
            _ => continue,
        } + 4.0 * s;
        if r.w - used - w - gap < name_min {
            break;
        }
        used += w + gap;
        out.insert(0, (name.clone(), w));
    }
    out
}

/// Whether the folder `cwd` is `p` or inside it (case does not matter).
fn under(cwd: &Path, p: &Path) -> bool {
    let a = cwd.to_string_lossy().to_lowercase();
    let b = p.to_string_lossy().to_lowercase();
    let b = b.trim_end_matches('\\');
    a == b || a.strip_prefix(b).is_some_and(|rest| rest.starts_with('\\'))
}

/// A drive's label from its note ("Data · 12 GB free of 1 TB" → "Data").
fn drive_label(e: &Entry) -> String {
    match e.note.split_once(" · ") {
        Some((l, _)) => l.to_string(),
        None if e.note.contains(" free of ") => String::new(),
        None => e.note.clone(),
    }
}

/// A thin usage bar.
fn meter(c: &mut Canvas, lk: &Look, r: RectF, used: f32) {
    let used = used.clamp(0.0, 1.0);
    c.fill_round(r, r.h / 2.0, Paint::Solid(lk.meter_track));
    if used > 0.0 {
        let col = if used > 0.9 { lk.meter_full } else { lk.meter };
        c.fill_round(RectF::new(r.x, r.y, (r.w * used).max(r.h), r.h), r.h / 2.0, Paint::Solid(col));
    }
}

struct Place {
    label: String,
    path: PathBuf,
    /// The shell's icon of this path (special folders, drives, the network) instead of a plain folder.
    icon: Option<String>,
    note: String,
    used: Option<f32>,
}

/// The places panel: home folders, bookmarks, drives, SFTP hosts.
fn draw_sidebar(c: &mut Canvas, lk: &Look, r: RectF, m: &Model, icons: &mut FileIcons, hits: &mut Vec<(RectF, Hit)>) {
    if r.w <= 0.0 {
        return;
    }
    let s = lk.s;
    c.fill(r, paint(&lk.sidebar, true));
    c.line(r.right() - 0.5, r.y, r.right() - 0.5, r.bottom(), 1.0, lk.sep);
    let mut sections: Vec<(&str, Vec<Place>)> = vec![];
    let places: Vec<Place> = [("home", "Home"), ("desktop", "Desktop"), ("documents", "Documents"), ("downloads", "Downloads"), ("pictures", "Pictures")]
        .iter()
        .filter_map(|(k, label)| m.places.get(*k).map(|p| Place { label: label.to_string(), path: p.clone(), icon: Some(p.to_string_lossy().into_owned()), note: String::new(), used: None }))
        .collect();
    sections.push(("PLACES", places));
    let marks: Vec<Place> = m
        .marks
        .iter()
        .map(|(k, p)| Place { label: entry::name_of(p), path: p.clone(), icon: None, note: format!("'{k}"), used: None })
        .collect();
    if !marks.is_empty() {
        sections.push(("BOOKMARKS", marks));
    }
    let pc = m.listing(Path::new("")).map(|l| l.entries.as_slice()).unwrap_or(&[]);
    let drives: Vec<Place> = pc
        .iter()
        .filter(|e| !sftp::is_remote(Path::new(&e.name)))
        .map(|e| {
            let letter = e.name.trim_end_matches('\\');
            let label = drive_label(e);
            Place {
                label: if label.is_empty() { letter.to_string() } else { format!("{label} ({letter})") },
                path: PathBuf::from(&e.name),
                icon: Some(e.name.clone()),
                note: if e.size > 0 { entry::human_size(e.free) } else { String::new() },
                used: (e.size > 0).then_some(1.0 - e.free as f32 / e.size as f32),
            }
        })
        .collect();
    if !drives.is_empty() {
        sections.push(("DRIVES", drives));
    }
    let hosts: Vec<Place> = pc
        .iter()
        .filter(|e| sftp::is_remote(Path::new(&e.name)))
        .map(|e| Place {
            label: e.name.trim_start_matches(sftp::PREFIX).to_string(),
            path: entry::child(Path::new(""), &e.name),
            icon: Some("::{F02C1A0D-BE21-4350-88B0-7367FC96EF3C}".into()),
            note: String::new(),
            used: None,
        })
        .collect();
    if !hosts.is_empty() {
        sections.push(("SERVERS", hosts));
    }
    // the place the current folder is in (the deepest one)
    let cwd = m.cwd();
    let active = sections
        .iter()
        .flat_map(|(_, v)| v.iter())
        .filter(|p| under(cwd, &p.path) || (sftp::is_remote(&p.path) && sftp::split(cwd).map(|x| x.0) == sftp::split(&p.path).map(|x| x.0)))
        .max_by_key(|p| p.path.as_os_str().len())
        .map(|p| p.path.clone());
    c.push_clip(r);
    let x0 = r.x + lk.pad * 0.6;
    let w = r.w - lk.pad * 1.2;
    let mut y = r.y + lk.pad * 0.6;
    for (head, items) in &sections {
        let hh = lk.row * 0.85;
        c.text(head, &lk.f_info, RectF::new(x0 + 8.0 * s, y, w, hh), Paint::Solid(lk.side_head), Align::Left);
        y += hh;
        for p in items {
            let h = if p.used.is_some() { lk.row + 6.0 * s } else { lk.row };
            let rr = RectF::new(x0, y, w, h);
            let on = active.as_ref() == Some(&p.path);
            if on {
                c.fill_round(rr.inset(0.0, 1.0), lk.radius, paint(&lk.cursor_inactive, false));
                if lk.bar_w > 0.0 {
                    c.fill(RectF::new(rr.x, rr.y + rr.h * 0.22, lk.bar_w, rr.h * 0.56), Paint::Solid(lk.bar));
                }
            }
            let mut x = rr.x + 8.0 * s;
            let ir = RectF::new(x, rr.y + (lk.row - lk.icon) / 2.0, lk.icon, lk.icon);
            let img = match &p.icon {
                Some(target) => icons.own(Path::new(target), lk.icon.round() as i32),
                None => icons.get(c.g, &p.path, &Entry::folder(&p.label), lk.icon.round() as i32),
            };
            if let Some(img) = img {
                c.image(&img, ir, 1.0);
            }
            x += lk.icon + 7.0 * s;
            let mut right = rr.right() - 6.0 * s;
            if !p.note.is_empty() {
                let nw = c.g.measure(&p.note, &lk.f_info).0 + 4.0 * s;
                c.text(&p.note, &lk.f_info, RectF::new(right - nw, rr.y, nw, lk.row), Paint::Solid(lk.faint), Align::Right);
                right -= nw + 6.0 * s;
            }
            let tc = if on { lk.cursor_text } else { lk.text.alpha(0.88) };
            c.text(&p.label, &lk.f_list, RectF::new(x, rr.y, (right - x).max(0.0), lk.row), Paint::Solid(tc), Align::Left);
            if let Some(u) = p.used {
                meter(c, lk, RectF::new(x, rr.y + lk.row - 2.0 * s, (rr.right() - 6.0 * s - x).max(0.0), 3.0 * s), u);
            }
            hits.push((rr, Hit::Place(p.path.clone())));
            y += h;
        }
        y += lk.row * 0.4;
    }
    c.pop_clip();
}

/// The top of the preview of a folder or drive: its icon, name, and what is inside.
/// Returns the height it took.
#[allow(clippy::too_many_arguments)]
fn draw_dir_head(c: &mut Canvas, lk: &Look, r: RectF, path: &Path, e: &Entry, list: Option<&[&Entry]>, size: Option<&DirSize>, icons: &mut FileIcons) -> f32 {
    let s = lk.s;
    let big = (32.0 * s).round();
    let ir = RectF::new(r.x + 8.0 * s, r.y + 6.0 * s, big, big);
    if let Some(img) = icons.get(c.g, path, e, big as i32) {
        c.image(&img, ir, 1.0);
    }
    let tx = ir.right() + 10.0 * s;
    let tw = (r.right() - tx - 4.0 * s).max(0.0);
    let drive = e.size > 0 && e.name.len() == 3 && e.name.ends_with(":\\");
    let name = if drive {
        let l = drive_label(e);
        if l.is_empty() { e.name.clone() } else { format!("{l} ({})", e.name.trim_end_matches('\\')) }
    } else {
        entry::name_of(Path::new(&e.name))
    };
    c.text(&name, &lk.f_list, RectF::new(tx, ir.y - 2.0 * s, tw, 20.0 * s), Paint::Solid(lk.text), Align::Left);
    let meta = if drive {
        format!("{} free of {}", entry::human_size(e.free), entry::human_size(e.size))
    } else if let Some(list) = list {
        let dirs = list.iter().filter(|x| x.dir).count();
        let files = list.len() - dirs;
        let direct: u64 = list.iter().filter(|x| !x.dir).map(|x| x.size).sum();
        // first, so that a narrow column cuts the date and not the size
        let mut parts: Vec<String> = folder_size(size, direct, dirs, files).into_iter().collect();
        if dirs > 0 {
            parts.push(super::model::plural(dirs, "folder", "folders"));
        }
        if files > 0 {
            parts.push(super::model::plural(files, "file", "files"));
        }
        if list.is_empty() {
            parts.push("empty".into());
        }
        let t = entry::format_time(e.modified);
        if !t.is_empty() {
            parts.push(t);
        }
        parts.join("  ·  ")
    } else if !e.note.is_empty() {
        e.note.clone()
    } else {
        "reading…".into()
    };
    c.text(&meta, &lk.f_info, RectF::new(tx, ir.y + 17.0 * s, tw, 17.0 * s), Paint::Solid(lk.dim), Align::Left);
    let mut y0 = ir.bottom() + 10.0 * s;
    if drive {
        meter(c, lk, RectF::new(tx, ir.bottom() + 4.0 * s, tw, 4.0 * s), 1.0 - e.free as f32 / e.size.max(1) as f32);
        y0 += 6.0 * s;
    }
    c.line(r.x, y0, r.right(), y0, 1.0, lk.sep);
    y0 + 6.0 * s - r.y
}

/// The size of a folder in words. `size` is the count of everything inside, if there is one; `direct` is the sum
/// of the files right in the folder, which is the whole size only when it has no folders.
fn folder_size(size: Option<&DirSize>, direct: u64, dirs: usize, files: usize) -> Option<String> {
    match size {
        Some(s) if !s.done => Some(format!("counting… {}", entry::human_size(s.bytes))),
        Some(s) if s.skipped > 0 => Some(format!("over {}", entry::human_size(s.bytes))),
        Some(s) if s.bytes > 0 || files + dirs > 0 => Some(entry::human_size(s.bytes)),
        None if files > 0 && dirs == 0 => Some(entry::human_size(direct)),
        None if files > 0 => Some(format!("{} without folders", entry::human_size(direct))),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_file(c: &mut Canvas, lk: &Look, r: RectF, path: &Path, e: &Entry, peek: Option<&Peek>, thumb: Option<&IWICBitmapSource>, icons: &mut FileIcons) {
    let s = lk.s;
    let big = (32.0 * s).round();
    let ir = RectF::new(r.x + 8.0 * s, r.y + 6.0 * s, big, big);
    if let Some(img) = icons.get(c.g, path, e, big as i32) {
        c.image(&img, ir, 1.0);
    }
    let tx = ir.right() + 10.0 * s;
    let tw = (r.right() - tx - 4.0 * s).max(0.0);
    c.text(&entry::name_of(Path::new(&e.name)), &lk.f_list, RectF::new(tx, ir.y - 2.0 * s, tw, 20.0 * s), Paint::Solid(lk.text), Align::Left);
    let kind = icons.type_name(e);
    let meta = [kind, entry::human_size(e.size), entry::format_time(e.modified)].into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join("  ·  ");
    c.text(&meta, &lk.f_info, RectF::new(tx, ir.y + 17.0 * s, tw, 17.0 * s), Paint::Solid(lk.dim), Align::Left);
    let y0 = ir.bottom() + 10.0 * s;
    c.line(r.x, y0, r.right(), y0, 1.0, lk.sep);
    let body = RectF::new(r.x, y0 + 6.0 * s, r.w, (r.bottom() - y0 - 6.0 * s).max(0.0));
    match peek {
        Some(Peek::Text(lines)) => {
            let lh = (lk.f_preview.size * 1.55).round();
            let gutter = c.g.measure(&format!("{}", lines.len().max(10)), &lk.f_preview).0 + 10.0 * s;
            c.push_clip(body);
            let mut y = body.y;
            for (n, l) in lines.iter().enumerate() {
                if y > body.bottom() {
                    break;
                }
                c.text(&(n + 1).to_string(), &lk.f_preview, RectF::new(body.x, y, gutter - 8.0 * s, lh), Paint::Solid(lk.faint.alpha(0.7)), Align::Right);
                c.text(l, &lk.f_preview, RectF::new(body.x + gutter, y, body.w - gutter - 4.0 * s, lh), Paint::Solid(lk.text.alpha(0.85)), Align::Left);
                y += lh;
            }
            c.pop_clip();
        }
        Some(Peek::Binary) => draw_note(c, lk, body, "binary file", lk.faint),
        Some(Peek::Image) => {
            if let Some(img) = thumb {
                let (mut w, mut h) = (0u32, 0u32);
                let _ = unsafe { img.GetSize(&mut w, &mut h) };
                let area = body.inset(4.0 * s, 4.0 * s);
                if w > 0 && h > 0 && area.w > 0.0 && area.h > 0.0 {
                    // never upscale: small pictures stay sharp
                    let k = (area.w / w as f32).min(area.h / h as f32).min(1.0);
                    let (dw, dh) = ((w as f32 * k).round(), (h as f32 * k).round());
                    let ir = RectF::new((area.x + (area.w - dw) / 2.0).round(), area.y, dw, dh);
                    c.image(img, ir, 1.0);
                    c.stroke_round(ir.inset(-0.5, -0.5), 0.0, 1.0, Paint::Solid(lk.sep));
                }
            }
        }
        Some(Peek::Error(e)) => draw_note(c, lk, body, e, lk.error),
        None => {}
    }
}

/// Home shortened to "~": ("~\Projects\", "tessel").
fn path_parts(cwd: &Path, home: Option<&Path>) -> (String, String) {
    if cwd.as_os_str().is_empty() {
        return (String::new(), "This PC".into());
    }
    if let Some(l) = find::label(cwd) {
        return ("search ".into(), l);
    }
    if let Some(l) = sftp::label(cwd) {
        return ("sftp ".into(), l);
    }
    let full = cwd.display().to_string();
    let shown = match home.map(|h| h.display().to_string()) {
        Some(h) if full.to_lowercase().starts_with(&h.to_lowercase()) && (full.len() == h.len() || full[h.len()..].starts_with('\\')) => {
            format!("~{}", &full[h.len()..])
        }
        _ => full,
    };
    if shown.ends_with('\\') {
        return (String::new(), shown);
    }
    match shown.rfind('\\') {
        Some(i) => (shown[..=i].to_string(), shown[i + 1..].to_string()),
        None => (String::new(), shown),
    }
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n { s.to_string() } else { format!("{}…", s.chars().take(n - 1).collect::<String>()) }
}

/// Minimize, maximize / restore and close, drawn with lines in the theme's colors.
fn draw_caption(c: &mut Canvas, lk: &Look, r: RectF, cap: &Caption, hits: &mut Vec<(RectF, Hit)>) -> f32 {
    let s = lk.s;
    let bw = lk.cap_w.round();
    let x0 = r.right() - bw * 3.0;
    let white = Color(1.0, 1.0, 1.0, 1.0);
    for i in 0..3 {
        let br = RectF::new(x0 + bw * i as f32, r.y, bw, r.h);
        let hot = cap.hover == Some(i);
        let down = cap.pressed == Some(i) && hot;
        if hot || down {
            let fill = if i == 2 { lk.cap_close.alpha(if down { 0.75 } else { 1.0 }) } else { lk.cap_hover.alpha(if down { 1.6 } else { 1.0 }) };
            c.fill(br, Paint::Solid(fill));
        }
        let mut col = if i == 2 && hot { white } else if hot { lk.text } else { lk.cap_glyph };
        if !cap.active && !hot {
            col = col.alpha(0.55);
        }
        let g = (10.0 * s).round();
        let w = s.max(1.0);
        let cx = (br.x + br.w / 2.0).round();
        let cy = (br.y + br.h / 2.0).round();
        let (l, t) = (cx - g / 2.0, cy - g / 2.0);
        match i {
            0 => c.line(l, cy + 0.5, l + g, cy + 0.5, w, col),
            1 if cap.zoomed => {
                let o = (2.0 * s).round();
                c.stroke_round(RectF::new(l + 0.5, t + o + 0.5, g - o, g - o), s, w, Paint::Solid(col));
                c.line(l + o + 0.5, t + 0.5, l + g + 0.5, t + 0.5, w, col);
                c.line(l + g + 0.5, t + 0.5, l + g + 0.5, t + g - o + 0.5, w, col);
            }
            1 => c.stroke_round(RectF::new(l + 0.5, t + 0.5, g, g), s, w, Paint::Solid(col)),
            _ => {
                c.line(l, t, l + g, t + g, w, col);
                c.line(l, t + g, l + g, t, w, col);
            }
        }
        hits.push((br, Hit::Caption(i)));
    }
    x0
}

fn draw_header(c: &mut Canvas, lk: &Look, lay: &Layout, m: &Model, cap: Option<&Caption>, hits: &mut Vec<(RectF, Hit)>) {
    let s = lk.s;
    let r = lay.head;
    let mut right = r.right() - lk.pad;
    if let Some(cap) = cap {
        right = draw_caption(c, lk, r, cap, hits) - lk.pad;
    }
    if m.tabs.len() > 1 {
        let labels: Vec<String> = m.tabs.iter().enumerate().map(|(i, t)| format!("{}  {}", i + 1, short(&entry::name_of(&t.cwd), 18))).collect();
        let widths: Vec<f32> = labels.iter().map(|l| c.g.measure(l, &lk.f_tab).0 + 22.0 * s).collect();
        let total = widths.iter().sum::<f32>() + 4.0 * s * (labels.len() - 1) as f32;
        let mut x = right - total;
        for (i, (l, tw)) in labels.iter().zip(&widths).enumerate() {
            let tr = RectF::new(x, r.y + 5.0 * s, *tw, r.h - 10.0 * s);
            let on = i == m.cur;
            if on {
                c.fill_round(tr, lk.radius, paint(&lk.tab_active, true));
                c.fill(RectF::new(tr.x + 8.0 * s, tr.bottom() - 2.0 * s, tr.w - 16.0 * s, 1.5 * s), Paint::Solid(lk.tab_underline));
            }
            c.text(l, &lk.f_tab, tr, Paint::Solid(if on { lk.tab_text_on } else { lk.tab_text }), Align::Center);
            hits.push((tr, Hit::Tab(i)));
            x += tw + 4.0 * s;
        }
        right -= total + 14.0 * s;
    }
    let (prefix, last) = path_parts(m.cwd(), m.places.get("home").map(PathBuf::as_path));
    let pr = RectF::new(lk.pad + 4.0 * s, r.y, (right - lk.pad - 4.0 * s).max(0.0), r.h);
    let pw = c.g.measure(&prefix, &lk.f_path).0;
    let lw = c.g.measure(&last, &lk.f_path).0;
    if pw + lw <= pr.w {
        c.text(&prefix, &lk.f_path, RectF::new(pr.x, pr.y, pw + 1.0, pr.h), Paint::Solid(lk.path), Align::Left);
        c.text(&last, &lk.f_path, RectF::new(pr.x + pw, pr.y, pr.w - pw, pr.h), Paint::Solid(lk.path_current), Align::Left);
    } else {
        // too long: keep the end visible
        let mut p = prefix.clone();
        while !p.is_empty() && c.g.measure(&format!("…{p}{last}"), &lk.f_path).0 > pr.w {
            p.remove(0);
        }
        let head = format!("…{p}");
        let hw = c.g.measure(&head, &lk.f_path).0;
        c.text(&head, &lk.f_path, RectF::new(pr.x, pr.y, hw + 1.0, pr.h), Paint::Solid(lk.path), Align::Left);
        c.text(&last, &lk.f_path, RectF::new(pr.x + hw, pr.y, (pr.w - hw).max(0.0), pr.h), Paint::Solid(lk.path_current), Align::Left);
    }
}

fn draw_status(c: &mut Canvas, lk: &Look, lay: &Layout, m: &Model, ui: &Ui) {
    let s = lk.s;
    let r = lay.status;
    c.fill(r, paint(&lk.status, true));
    c.line(0.0, r.y + 0.5, lay.w, r.y + 0.5, 1.0, lk.sep);
    let label = m.mode_label();
    let mc = match &m.mode {
        Mode::Normal if m.tab().visual.is_some() => lk.mode_visual,
        Mode::Normal => lk.mode_normal,
        Mode::Input(_) => lk.mode_input,
        Mode::Confirm(_) => lk.mode_confirm,
    };
    let (mw, _) = c.g.measure(label, &lk.f_mode);
    let pill = RectF::new(lk.pad, r.y + 5.0 * s, mw + 20.0 * s, r.h - 10.0 * s);
    c.fill_round(pill, lk.radius.max(2.0 * s), Paint::Solid(mc));
    c.text(label, &lk.f_mode, pill, Paint::Solid(lk.mode_text), Align::Center);
    let x = pill.right() + 12.0 * s;

    let t = m.tab();
    let mut segs: Vec<(String, Color)> = vec![];
    if !m.seq.is_empty() {
        segs.push((m.seq.join(""), lk.bar));
    }
    if ui.busy > 0 {
        segs.push(("working…".into(), lk.mode_input));
    }
    if !t.filter.is_empty() {
        segs.push((format!("filter: {}", t.filter), lk.mode_input));
    }
    if !t.selected.is_empty() {
        let mut text = format!("{} selected", t.selected.len());
        if ui.status.iter().any(|s| s == "selection") {
            // the size of what is selected here: files, and the folders that have been counted
            let (mut here, mut unknown) = (0, false);
            for e in m.listing(m.cwd()).iter().flat_map(|l| &l.entries) {
                let p = entry::child(m.cwd(), &e.name);
                if t.selected.contains(&p) {
                    match ui.sizes.get(&p).filter(|k| k.size.done) {
                        _ if !e.dir => here += e.size,
                        Some(k) => here += k.size.bytes,
                        None => unknown = true,
                    }
                }
            }
            if here > 0 {
                text.push_str(&format!(" · {}{}", entry::human_size(here), if unknown { " + folders" } else { "" }));
            }
        }
        segs.push((text, lk.marked));
    }
    if let Some(y) = &m.yank {
        segs.push((format!("{} {}", y.paths.len(), if y.cut { "cut" } else { "copied" }), if y.cut { lk.cut } else { lk.copied }));
    }
    if m.sort != Sort::default() {
        segs.push((format!("sort: {}{}", m.sort.by.label(), if m.sort.reverse { " (rev)" } else { "" }), lk.faint));
    }
    if m.show_hidden {
        segs.push(("hidden shown".into(), lk.faint));
    }
    for item in ui.status {
        match item.as_str() {
            "free" => {
                let cwd = m.cwd();
                let drive = m.listing(Path::new("")).and_then(|l| l.entries.iter().find(|e| e.size > 0 && under(cwd, Path::new(&e.name))));
                if let Some(d) = drive {
                    segs.push((format!("{} {} free", d.name.trim_end_matches('\\'), entry::human_size(d.free)), lk.faint));
                }
            }
            "counts" if m.listing(m.cwd()).is_some_and(|l| l.error.is_none()) && !m.cwd().as_os_str().is_empty() => {
                let shown = m.shown();
                let dirs = shown.iter().filter(|e| e.dir).count();
                let files = shown.len() - dirs;
                segs.push((format!("{} · {}", super::model::plural(dirs, "folder", "folders"), super::model::plural(files, "file", "files")), lk.faint));
            }
            "git" => {
                if let Some(b) = ui.git {
                    segs.push((format!("⎇ {b}"), lk.git));
                }
            }
            _ => {}
        }
    }
    let n = t.shown.len();
    segs.push((if n == 0 { "0/0".into() } else { format!("{}/{n}", t.cursor + 1) }, lk.dim));
    let mut rx = r.right() - lk.pad;
    for (text, col) in segs.iter().rev() {
        let (tw, _) = c.g.measure(text, &lk.f_status);
        if rx - tw < x + 120.0 * s {
            break;
        }
        c.text(text, &lk.f_status, RectF::new(rx - tw, r.y, tw + 1.0, r.h), Paint::Solid(*col), Align::Left);
        rx -= tw + 18.0 * s;
    }
    let avail = RectF::new(x, r.y, (rx - x - 8.0 * s).max(0.0), r.h);
    if let Some((label, inp)) = m.input() {
        draw_input(c, lk, avail, label, inp, ui.caret);
    } else if let Some(q) = m.confirm_text() {
        c.text(&q, &lk.f_status, avail, Paint::Solid(lk.error), Align::Left);
    } else if let Some(st) = &m.status {
        c.text(&st.text, &lk.f_status, avail, Paint::Solid(if st.error { lk.error } else { lk.info }), Align::Left);
    } else if let Some(e) = m.hovered() {
        let info = if !e.note.is_empty() {
            e.note.clone()
        } else {
            let mut parts = vec![];
            if !e.dir {
                parts.push(entry::human_size(e.size));
            }
            parts.push(entry::format_time(e.modified));
            if e.hidden {
                parts.push("hidden".into());
            }
            if e.link {
                parts.push("link".into());
            }
            parts.retain(|p| !p.is_empty());
            parts.join("  ·  ")
        };
        c.text(&info, &lk.f_status, avail, Paint::Solid(lk.faint), Align::Left);
    }
}

fn draw_input(c: &mut Canvas, lk: &Look, r: RectF, label: &str, inp: &Input, caret: bool) {
    let s = lk.s;
    let lw = c.g.measure(label, &lk.f_input).0;
    c.text(label, &lk.f_input, RectF::new(r.x, r.y, lw + 2.0, r.h), Paint::Solid(lk.mode_input), Align::Left);
    let x0 = r.x + lw + 6.0 * s;
    let text = &inp.text;
    let upto = |i: usize| text.get(..i).unwrap_or(text);
    if let Some((a, b)) = inp.edit.selection() {
        let xa = x0 + c.g.measure(upto(a), &lk.f_input).0;
        let xb = x0 + c.g.measure(upto(b), &lk.f_input).0;
        c.fill(RectF::new(xa, r.y + 6.0 * s, xb - xa, r.h - 12.0 * s), Paint::Solid(lk.mode_input.alpha(0.35)));
    }
    c.text(text, &lk.f_input, RectF::new(x0, r.y, (r.right() - x0).max(0.0), r.h), Paint::Solid(lk.text), Align::Left);
    if caret {
        let cx = x0 + c.g.measure(upto(inp.edit.cur), &lk.f_input).0;
        c.fill(RectF::new(cx, r.y + 6.0 * s, 1.5 * s, r.h - 12.0 * s), Paint::Solid(lk.mode_input));
    }
}

fn draw_help(c: &mut Canvas, lk: &Look, lay: &Layout, m: &Model) {
    let s = lk.s;
    let r = lay.body;
    c.fill(r, Paint::Solid(lk.base));
    c.fill(r, paint(&lk.background, true));
    let x0 = r.x + lk.pad * 2.0;
    let title = RectF::new(x0, r.y + 8.0 * s, r.w - lk.pad * 4.0, 26.0 * s);
    c.text("KEYS", &lk.f_mode, title, Paint::Solid(lk.mode_normal), Align::Left);
    c.text("any key closes  ·  [files.keys] in config.toml changes them", &lk.f_info, title, Paint::Solid(lk.faint), Align::Right);
    let lines = m.keymap.help();
    let lh = 19.0 * s;
    let top = title.bottom() + 8.0 * s;
    let avail_h = (r.bottom() - top - 8.0 * s).max(lh);
    let per_col_fit = (avail_h / lh).floor().max(1.0) as usize;
    let ncols = lines.len().div_ceil(per_col_fit).max(((r.w - lk.pad * 4.0) / (360.0 * s)).floor().max(1.0) as usize).max(1);
    let per = lines.len().div_ceil(ncols).max(1);
    let col_w = (r.w - lk.pad * 4.0) / ncols as f32;
    let key_w = (col_w * 0.34).min(120.0 * s);
    for (i, (k, d)) in lines.iter().enumerate() {
        let (cx, cy) = (i / per, i % per);
        let x = x0 + cx as f32 * col_w;
        let y = top + cy as f32 * lh;
        c.text(k, &lk.f_info, RectF::new(x, y, key_w - 8.0 * s, lh), Paint::Solid(lk.bar), Align::Left);
        c.text(d, &lk.f_info, RectF::new(x + key_w, y, col_w - key_w - 10.0 * s, lh), Paint::Solid(lk.text), Align::Left);
    }
}

// ---------- startup ----------

fn known_folder(id: &GUID) -> Option<PathBuf> {
    unsafe {
        let p = SHGetKnownFolderPath(id, KNOWN_FOLDER_FLAG(0), None).ok()?;
        let s = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as _));
        s.map(PathBuf::from)
    }
}

fn places() -> HashMap<String, PathBuf> {
    let mut m = HashMap::new();
    let home = std::env::var_os("USERPROFILE").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("C:\\"));
    m.insert("home".to_string(), home);
    for (k, id) in [("downloads", &FOLDERID_Downloads), ("desktop", &FOLDERID_Desktop), ("documents", &FOLDERID_Documents), ("pictures", &FOLDERID_Pictures)] {
        if let Some(p) = known_folder(id) {
            m.insert(k.to_string(), p);
        }
    }
    if let Some(p) = crate::config::config_path().parent() {
        m.insert("config".into(), p.to_path_buf());
    }
    m.insert("temp".into(), super::model::normalize(&std::env::temp_dir()));
    m
}

/// What the command line asks for.
#[derive(Debug, PartialEq)]
enum Launch {
    /// A folder or a file (None: `[files] start`, then home).
    Open(Option<String>),
    ThisPc,
    /// `--find [query]`: the search prompt, or the results of the query on all drives.
    Find(String),
    /// What only Explorer shows (Control Panel, Recycle Bin, libraries…): handed to explorer.exe.
    Explorer,
}

const THIS_PC: &str = "::{20d04fe0-3aea-1069-a2d8-08002b30309d}";

/// The command line, also as Windows passes it to a file manager: Explorer's switches
/// (`/select,<path>`, `/e,`, `/n`, `/root,<path>`), `::{CLSID}` and `shell:` places.
fn parse_args(args: &[String], places: &HashMap<String, PathBuf>) -> Launch {
    if args.first().is_some_and(|a| a == "--find") {
        return Launch::Find(args[1..].join(" ").trim().to_string());
    }
    let mut path: Option<String> = None;
    for a in args {
        let mut rest = a.trim();
        // "/e,/root,C:\x" or "/select," then the path in the next argument
        while let Some(r) = rest.strip_prefix('/') {
            rest = r.split_once(',').map(|(_, t)| t.trim()).unwrap_or("");
        }
        let rest = rest.trim_matches('"');
        if !rest.is_empty() {
            path = Some(rest.to_string());
        }
    }
    let Some(p) = path else { return Launch::Open(None) };
    let low = p.to_lowercase();
    if low.starts_with(THIS_PC) || low == "shell:mycomputerfolder" {
        return Launch::ThisPc;
    }
    if let Some(name) = low.strip_prefix("shell:") {
        let key = match name.trim_end_matches('\\') {
            "downloads" => "downloads",
            "desktop" => "desktop",
            "personal" | "documents" | "my documents" => "documents",
            "my pictures" | "pictures" => "pictures",
            "profile" | "userprofile" => "home",
            _ => "",
        };
        return match places.get(key) {
            Some(d) => Launch::Open(Some(d.display().to_string())),
            None => Launch::Explorer,
        };
    }
    if low.starts_with("::") {
        return Launch::Explorer;
    }
    Launch::Open(Some(p))
}

/// Our arguments again, for explorer.exe (they are `::{CLSID}` and `shell:` names, so simple quoting does).
fn raw_args(args: &[String]) -> String {
    args.iter().map(|a| if a.contains(' ') { format!("\"{a}\"") } else { a.clone() }).collect::<Vec<_>>().join(" ")
}

/// Folder to open and the entry to put the cursor on: the command-line argument (a folder or a file),
/// then `[files] start`, then home.
fn start_path(arg: Option<&str>, cfg: &FilesCfg, home: &Path) -> (PathBuf, Option<String>, Option<String>) {
    let raw = arg.map(str::to_string).filter(|s| !s.trim().is_empty()).or_else(|| (!cfg.start.trim().is_empty()).then(|| cfg.start.clone()));
    let Some(raw) = raw else { return (home.to_path_buf(), None, None) };
    if let Some(p) = sftp::parse(&raw) {
        return (p, None, None);
    }
    let s = crate::shell::launcher_cfg::expand(raw.trim().trim_matches('"'));
    let s = if s.len() == 2 && s.ends_with(':') { format!("{s}\\") } else { s };
    let p = super::model::normalize(&std::path::absolute(&s).unwrap_or_else(|_| PathBuf::from(&s)));
    if p.is_dir() {
        (p, None, None)
    } else if p.is_file() {
        let name = entry::name_of(&p);
        (p.parent().map(Path::to_path_buf).unwrap_or_default(), Some(name), None)
    } else {
        (home.to_path_buf(), None, Some(format!("not found: {s}")))
    }
}

#[derive(Serialize, Deserialize, Default)]
struct State {
    #[serde(default)]
    bookmarks: BTreeMap<String, String>,
}

fn state_path() -> PathBuf {
    crate::log::data_dir().join("files-state.toml")
}

fn config_marks(cfg: &FilesCfg, m: &Model) -> BTreeMap<char, PathBuf> {
    cfg.bookmarks
        .iter()
        .filter_map(|(k, v)| {
            let mut ch = k.chars();
            match (ch.next(), ch.next()) {
                (Some(c), None) => Some((c, m.expand_path(v))),
                _ => None,
            }
        })
        .collect()
}

fn load_marks(cfg: &FilesCfg, m: &Model) -> BTreeMap<char, PathBuf> {
    let mut out = config_marks(cfg, m);
    if let Ok(t) = std::fs::read_to_string(state_path())
        && let Ok(st) = toml::from_str::<State>(&t)
    {
        for (k, v) in st.bookmarks {
            if let Some(c) = k.chars().next() {
                out.insert(c, PathBuf::from(v));
            }
        }
    }
    out
}

/// Bookmarks set at runtime (the ones from the config stay in the config).
fn save_marks(marks: &BTreeMap<char, PathBuf>, cfg: &FilesCfg) {
    let fixed: BTreeMap<String, String> = cfg.bookmarks.clone();
    let st = State {
        bookmarks: marks
            .iter()
            .map(|(k, v)| (k.to_string(), v.display().to_string()))
            .filter(|(k, v)| fixed.get(k).is_none_or(|f| !f.eq_ignore_ascii_case(v)))
            .collect(),
    };
    if let Ok(t) = toml::to_string(&st) {
        let _ = std::fs::write(state_path(), t);
    }
}

fn create_window() -> Option<HWND> {
    unsafe {
        let hinst = windows::Win32::System::LibraryLoader::GetModuleHandleW(PCWSTR::null()).ok()?;
        // the exe's own icon (build.rs), else the shell's folder icon
        let own = |cx: i32| {
            LoadImageW(Some(hinst.into()), PCWSTR(1 as _), IMAGE_ICON, cx, cx, LR_DEFAULTCOLOR).ok().map(|h| HICON(h.0))
        };
        let (cx, sx) = (GetSystemMetrics(SM_CXICON), GetSystemMetrics(SM_CXSMICON));
        let big = own(cx).or_else(|| shfileinfo("folder", true, SHGFI_ICON | SHGFI_LARGEICON).map(|f| f.hIcon)).unwrap_or_default();
        let small = own(sx).or_else(|| shfileinfo("folder", true, SHGFI_ICON | SHGFI_SMALLICON).map(|f| f.hIcon)).unwrap_or_default();
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_DBLCLKS | CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            hIcon: big,
            hIconSm: small,
            lpszClassName: w!("TesselFiles"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let s = GetDpiForSystem() as f32 / 96.0;
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("TesselFiles"),
            w!("Files"),
            WS_OVERLAPPEDWINDOW,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            (1180.0 * s) as i32,
            (720.0 * s) as i32,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .ok()
    }
}

/// Dark title bar in the colors of the theme (Tessel's decor may recolor it too).
fn dark_frame(hwnd: HWND, lk: &Look) {
    let cref = |c: Color| COLORREF(((c.0 * 255.0) as u32) | (((c.1 * 255.0) as u32) << 8) | (((c.2 * 255.0) as u32) << 16));
    unsafe {
        let on: i32 = 1;
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, &on as *const _ as _, 4);
        let cap = cref(lk.base);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_CAPTION_COLOR, &cap as *const _ as _, 4);
        let txt = cref(lk.text);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_TEXT_COLOR, &txt as *const _ as _, 4);
    }
}

/// tessel-files entry point. Returns the exit code.
pub fn run() -> i32 {
    crate::log::init("tessel-files");
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let (cfg, mut warns) = crate::shell::launcher_cfg::read_config();
    if let Err(e) = crate::theme::apply(&cfg) {
        warns.push(e);
    }
    let fcfg = cfg.file_manager.clone();
    let places = places();
    let home = places.get("home").cloned().unwrap_or_default();
    let args: Vec<String> = std::env::args().skip(1).collect();
    let launch = parse_args(&args, &places);
    if launch == Launch::Explorer {
        use std::os::windows::process::CommandExt;
        let raw = raw_args(&args);
        crate::log::info(format!("tessel-files: handing \"{raw}\" to Explorer"));
        let _ = std::process::Command::new("explorer.exe").raw_arg(&raw).spawn();
        return 0;
    }
    let (start, select, start_err) = match &launch {
        Launch::ThisPc => (PathBuf::new(), None, None),
        Launch::Open(arg) => start_path(arg.as_deref(), &fcfg, &home),
        _ => start_path(None, &fcfg, &home),
    };
    sftp::configure(&fcfg.sftp);
    let (keymap, kw) = Keymap::build(&fcfg.keys);
    warns.extend(kw);
    let mut m = Model::new(start, select, keymap);
    m.places = places;
    m.show_hidden = fcfg.show_hidden;
    m.sort = Sort { by: fcfg.sort, reverse: fcfg.sort_reverse };
    m.preview = fcfg.preview;
    m.confirm_trash = fcfg.confirm_trash;
    apply_view(&mut m, &fcfg);
    m.marks = load_marks(&fcfg, &m);
    if let Launch::Find(q) = &launch {
        if q.is_empty() {
            m.act(Action::FindAll);
        } else {
            m.find_files(q, None);
        }
    }
    for w in &warns {
        crate::log::warn(format!("tessel-files: {w}"));
    }
    if let Some(e) = start_err.or_else(|| warns.first().cloned()) {
        m.set_status(e, true);
    }
    let g = match Gfx::new() {
        Ok(g) => g,
        Err(e) => {
            crate::log::error(format!("tessel-files: graphics: {e}"));
            return 2;
        }
    };
    let Some(hwnd) = create_window() else {
        crate::log::error("tessel-files: failed to create the window");
        return 2;
    };
    HWND_V.store(hwnd.0 as isize, Ordering::SeqCst);
    let custom = fcfg.custom_titlebar();
    let s = unsafe { GetDpiForWindow(hwnd) } as f32 / 96.0;
    {
        let (st, th) = FilesStyle::current();
        dark_frame(hwnd, &Look::new(&st, &th, s));
    }
    let pool = Pool::new(3, Arc::new(post));
    let mut app = App {
        hwnd,
        g,
        rt: None,
        s: if s > 0.0 { s } else { 1.0 },
        m,
        cfg: fcfg,
        pool,
        undo: vec![],
        busy: 0,
        caret: true,
        hits: vec![],
        stamps: HashMap::new(),
        icons: FileIcons::default(),
        surrogate: None,
        shown_status: None,
        title: String::new(),
        custom,
        hover: None,
        pressed: None,
        active: true,
        head_h: 0.0,
        thumbs: HashMap::new(),
        inner_yank: None,
        bulk_file: None,
        git: None,
        sizer: Sizer::new(|p, s| post(Done::DirSize(p, s))),
        sizing: None,
        sizes: HashMap::new(),
        preview_shown: false,
        ticks: 0,
    };
    if custom {
        app.set_custom(true);
    }
    app.sync_yank();
    app.update_rows();
    app.after();
    APP.with(|a| *a.borrow_mut() = Some(app));
    unsafe {
        let _ = windows::Win32::System::DataExchange::AddClipboardFormatListener(hwnd);
        SetTimer(Some(hwnd), T_POLL, 1000, None);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetForegroundWindow(hwnd);
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let key = msg.message == WM_KEYDOWN || msg.message == WM_SYSKEYDOWN;
            // in normal mode keys are commands: no WM_CHAR (so ":" opening the command line is not typed into it)
            if !key || INPUT.load(Ordering::SeqCst) {
                let _ = TranslateMessage(&msg);
            }
            DispatchMessageW(&msg);
        }
    }
    HWND_V.store(0, Ordering::SeqCst);
    APP.with(|a| a.borrow_mut().take());
    0
}

/// The command that opens a terminal in `dir`.
fn terminal_cmd(template: &str, dir: &Path) -> String {
    let d = dir.display().to_string();
    // a quoted root `D:\` would escape the closing quote
    let d = if d.ends_with('\\') { format!("{d}.") } else { d };
    // Windows Terminal splits its command line at `;` even inside quotes: a folder
    // named "x; cmd /c calc" would start a second command. `\;` is a plain `;` to it.
    let (program, _) = crate::launch::split_command(template);
    let wt = Path::new(&program).file_stem().is_some_and(|s| s.eq_ignore_ascii_case("wt"));
    template.replace("{dir}", &if wt { d.replace(';', "\\;") } else { d })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_sizes_in_words() {
        let mb = 1 << 20;
        let s = |bytes, done, skipped| DirSize { bytes, done, skipped, ..Default::default() };
        let f = |size: Option<DirSize>, direct, dirs, files| folder_size(size.as_ref(), direct, dirs, files).unwrap_or_default();
        assert_eq!(f(Some(s(122 << 30, true, 0)), 2 * mb, 3, 4), "122 GB", "not the 2 MB of its own files");
        assert_eq!(f(Some(s(5 << 30, false, 0)), 2 * mb, 3, 4), "counting… 5.0 GB");
        assert_eq!(f(Some(s(5 << 30, true, 1)), 2 * mb, 3, 4), "over 5.0 GB");
        assert_eq!(f(None, 2 * mb, 0, 4), "2.0 MB");
        assert_eq!(f(None, 2 * mb, 3, 4), "2.0 MB without folders");
        assert_eq!(f(None, 0, 3, 0), "");
        assert_eq!(f(Some(s(0, true, 0)), 0, 0, 0), "", "it says empty");
    }

    #[test]
    fn keys_from_vk() {
        let k = |vk: VIRTUAL_KEY, shift: bool| press_from_vk(vk.0, false, shift, false).map(|p| super::super::keys::token(&p));
        assert_eq!(k(VK_J, false).as_deref(), Some("j"));
        assert_eq!(k(VK_G, true).as_deref(), Some("G"));
        assert_eq!(k(VK_OEM_1, true).as_deref(), Some(":"));
        assert_eq!(k(VK_OEM_2, false).as_deref(), Some("/"));
        assert_eq!(k(VK_OEM_7, false).as_deref(), Some("'"));
        assert_eq!(k(VK_1, true).as_deref(), Some("!"));
        assert_eq!(k(VK_SPACE, false).as_deref(), Some("<Space>"));
        assert_eq!(k(VK_F5, false).as_deref(), Some("<F5>"));
        assert_eq!(k(VK_SHIFT, true), None);
        assert_eq!(press_from_vk(VK_D.0, true, false, false).map(|p| super::super::keys::token(&p)).as_deref(), Some("<C-d>"));
    }

    #[test]
    fn terminal_commands() {
        let wt = r#"wt.exe -d "{dir}""#;
        assert_eq!(terminal_cmd(wt, Path::new(r"C:\a b")), r#"wt.exe -d "C:\a b""#);
        assert_eq!(terminal_cmd(wt, Path::new(r"D:\")), r#"wt.exe -d "D:\.""#);
        // a folder name must not start a second command, least of all as administrator
        assert_eq!(terminal_cmd(wt, Path::new(r"C:\x; calc")), r#"wt.exe -d "C:\x\; calc""#);
        assert_eq!(terminal_cmd(r#""C:\y z\WT.exe" -d "{dir}""#, Path::new(r"C:\x; calc")), r#""C:\y z\WT.exe" -d "C:\x\; calc""#);
        assert_eq!(terminal_cmd("alacritty --working-directory \"{dir}\"", Path::new(r"C:\x; y")), "alacritty --working-directory \"C:\\x; y\"");
    }

    #[test]
    fn launch_args() {
        let places: HashMap<String, PathBuf> = [("downloads".to_string(), PathBuf::from("C:\\Users\\me\\Downloads"))].into();
        let p = |a: &[&str]| parse_args(&a.iter().map(|s| s.to_string()).collect::<Vec<_>>(), &places);
        assert_eq!(p(&[]), Launch::Open(None));
        assert_eq!(p(&["D:\\x y"]), Launch::Open(Some("D:\\x y".into())));
        // "C:\" quoted by the shell verb arrives as C:" (the backslash escapes the quote)
        assert_eq!(p(&["C:\""]), Launch::Open(Some("C:".into())));
        assert_eq!(p(&["/select,D:\\a\\b.txt"]), Launch::Open(Some("D:\\a\\b.txt".into())));
        assert_eq!(p(&["/select,", "D:\\a b\\c.txt"]), Launch::Open(Some("D:\\a b\\c.txt".into())));
        assert_eq!(p(&["/e,/root,D:\\x"]), Launch::Open(Some("D:\\x".into())));
        assert_eq!(p(&["/n"]), Launch::Open(None));
        assert_eq!(p(&["::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"]), Launch::ThisPc);
        assert_eq!(p(&["shell:Downloads"]), Launch::Open(Some("C:\\Users\\me\\Downloads".into())));
        assert_eq!(p(&["shell:RecycleBinFolder"]), Launch::Explorer);
        assert_eq!(p(&["::{645FF040-5081-101B-9F08-00AA002F954E}"]), Launch::Explorer);
        assert_eq!(p(&["--find"]), Launch::Find(String::new()));
        assert_eq!(p(&["--find", "big", "report"]), Launch::Find("big report".into()));
    }

    #[test]
    fn header_path() {
        let home = Path::new("C:\\Users\\me");
        assert_eq!(path_parts(Path::new("C:\\Users\\me\\Downloads"), Some(home)), ("~\\".into(), "Downloads".into()));
        assert_eq!(path_parts(Path::new("C:\\Users\\me"), Some(home)), (String::new(), "~".into()));
        assert_eq!(path_parts(Path::new("C:\\Users\\meow"), Some(home)), ("C:\\Users\\".into(), "meow".into()));
        assert_eq!(path_parts(Path::new("D:\\"), Some(home)), (String::new(), "D:\\".into()));
        assert_eq!(path_parts(Path::new(""), Some(home)), (String::new(), "This PC".into()));
    }

    #[test]
    fn layout_columns() {
        let st = FilesStyle::default();
        let lk = Look::new(&st, &crate::theme::Theme::builtin(), 1.0);
        let l = layout(&lk, 1000.0, 600.0, true, false);
        assert!(l.cols[1].w > l.cols[2].w && l.cols[2].w > l.cols[0].w);
        assert!((l.cols[2].right() - (1000.0 - lk.pad)).abs() < 0.5);
        assert_eq!(l.side.w, 0.0);
        let l = layout(&lk, 1000.0, 600.0, false, false);
        assert_eq!(l.cols[2].w, 0.0);
        assert!(l.rows >= 20);
        // the places panel takes the left; the columns start after it and still end at the right edge
        let l = layout(&lk, 1200.0, 600.0, true, true);
        assert_eq!(l.side.w, lk.side_w.round());
        assert!(l.cols[0].x >= l.side.right() && (l.cols[2].right() - (1200.0 - lk.pad)).abs() < 0.5);
        assert_eq!(side_top(Some(3), 10, 50), 0);
        assert_eq!(side_top(Some(30), 10, 50), 26);
        assert_eq!(side_top(Some(49), 10, 50), 40);
    }

    #[test]
    fn places_drives_and_git() {
        assert!(under(Path::new(r"C:\Users\Me\Docs"), Path::new(r"c:\users\me")));
        assert!(under(Path::new(r"D:\"), Path::new(r"D:\")) && under(Path::new(r"D:\x"), Path::new(r"D:\")));
        assert!(!under(Path::new(r"C:\Users\Mew"), Path::new(r"C:\Users\Me")));
        let d = |note: &str| Entry { note: note.into(), ..Entry::folder("C:\\") };
        assert_eq!(drive_label(&d("Data · 1 GB free of 2 GB")), "Data");
        assert_eq!(drive_label(&d("1 GB free of 2 GB")), "");
        assert_eq!(drive_label(&d("Backup")), "Backup");
        let dir = std::env::temp_dir().join(format!("tessel-git-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("src").join("deep")).unwrap();
        std::fs::write(dir.join(".git").join("HEAD"), "ref: refs/heads/feature/x\n").unwrap();
        assert_eq!(git_branch(&dir.join("src").join("deep")).as_deref(), Some("feature/x"));
        std::fs::write(dir.join(".git").join("HEAD"), "0123456789abcdef\n").unwrap();
        assert_eq!(git_branch(&dir).as_deref(), Some("0123456"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
