//! Clipboard history for the launcher's "Clipboard" tab, and pasting into the window that was active.
//!
//! The history lives in this process's memory only: nothing is written to disk, a restart forgets it.
//! It is recorded on its own thread (a program may take long to hand its data over, and the bar must
//! not wait for it). What the owner marks as private is never read: password managers use the same
//! marks to stay out of the Windows clipboard history (Win+V).
//!
//! Settings: `[launcher.clipboard]` (src/shell/launcher_cfg.rs).

use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use super::launcher_cfg::{self as lcfg, ClipboardCfg};
use crate::{log, win};

const CF_DIB: u32 = 8;
const CF_UNICODETEXT: u32 = 13;
const CF_HDROP: u32 = 15;
/// The clipboard is read this long after it changed: the program that copied may still be working with
/// it, and several changes in a row are one copy.
const SETTLE_MS: u32 = 60;
/// Side of a picture's thumbnail, px.
const THUMB: u32 = 96;
/// Pictures with more pixels are not kept (decoding one takes 4 bytes per pixel).
const MAX_PIXELS: usize = 64 << 20;
/// How much of a text the search looks at.
const SEARCH_CHARS: usize = 8000;

#[derive(Debug)]
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub png: Vec<u8>,
    /// THUMB × THUMB, premultiplied BGRA.
    pub thumb: Vec<u8>,
}

#[derive(Debug, Clone)]
pub enum Data {
    Text(Arc<str>),
    Files(Arc<Vec<PathBuf>>),
    Picture(Arc<Picture>),
}

impl Data {
    fn bytes(&self) -> usize {
        match self {
            Data::Text(t) => t.len(),
            Data::Files(f) => f.iter().map(|p| p.as_os_str().len()).sum(),
            Data::Picture(p) => p.png.len() + p.thumb.len(),
        }
    }
}

/// One copied thing.
#[derive(Debug, Clone)]
pub struct Clip {
    pub id: u64,
    pub data: Data,
    /// The program it was copied from, without ".exe"; may be unknown.
    pub app: String,
    pub at: Instant,
    /// Clipboard sequence number: while it is current, the clipboard still holds this in all its formats.
    seq: u32,
    hash: u64,
    /// What the search looks at, in lowercase.
    low: Arc<str>,
}

impl Clip {
    fn new(data: Data, hash: u64, app: String, seq: u32) -> Clip {
        let low: String = match &data {
            Data::Text(t) => t.chars().take(SEARCH_CHARS).collect::<String>().to_lowercase(),
            Data::Files(f) => f.iter().map(|p| p.to_string_lossy().to_lowercase()).collect::<Vec<_>>().join("\n"),
            Data::Picture(_) => "image picture screenshot".into(),
        };
        Clip { id: 0, data, app, at: Instant::now(), seq, hash, low: low.into() }
    }

    /// The row's title: the first line with text, the file names or the picture's size.
    pub fn title(&self) -> String {
        match &self.data {
            Data::Text(t) => {
                let line = t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
                line.chars().take(200).map(|c| if c.is_control() { ' ' } else { c }).collect()
            }
            Data::Files(f) => {
                let name = |p: &PathBuf| p.file_name().unwrap_or(p.as_os_str()).to_string_lossy().to_string();
                f.iter().take(8).map(name).collect::<Vec<_>>().join(", ")
            }
            Data::Picture(p) => format!("Image {} × {}", p.w, p.h),
        }
    }

    /// The row's subtitle: where from, when, how much.
    pub fn sub(&self) -> String {
        let mut v = vec![];
        if !self.app.is_empty() {
            v.push(self.app.clone());
        }
        v.push(ago(self.at.elapsed()));
        match &self.data {
            Data::Text(t) => {
                let lines = t.trim().lines().count();
                if lines > 1 {
                    v.push(format!("{lines} lines"));
                }
            }
            Data::Files(f) if f.len() > 1 => v.push(format!("{} files", f.len())),
            _ => {}
        }
        v.join(" · ")
    }

    /// The content as text (copy / paste as text, `exec:`): the text itself or the paths.
    pub fn text(&self) -> String {
        match &self.data {
            Data::Text(t) => t.to_string(),
            Data::Files(f) => f.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("\r\n"),
            Data::Picture(_) => self.title(),
        }
    }

    /// Whether the query (already in lowercase) occurs in it or in the program's name.
    pub fn contains(&self, low: &str) -> bool {
        self.low.contains(low) || self.app.to_lowercase().contains(low)
    }
}

fn ago(d: Duration) -> String {
    let s = d.as_secs();
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86400 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86400),
    }
}

// ---------- the history ----------

/// Newest first.
#[derive(Default)]
struct History {
    clips: Vec<Clip>,
    next: u64,
}

impl History {
    /// Add a copy. The same content copied again moves to the top; the oldest go when there are too many
    /// or they take too much memory (the newest always stays).
    fn push(&mut self, mut c: Clip, max_items: usize, max_bytes: usize) {
        match self.clips.iter().position(|x| x.hash == c.hash) {
            Some(i) => {
                let old = self.clips.remove(i);
                c.id = old.id;
                if c.app.is_empty() {
                    c.app = old.app;
                }
            }
            None => {
                self.next += 1;
                c.id = self.next;
            }
        }
        self.clips.insert(0, c);
        self.clips.truncate(max_items.max(1));
        let mut sum = 0;
        let fit = self
            .clips
            .iter()
            .take_while(|c| {
                sum += c.data.bytes();
                sum <= max_bytes
            })
            .count();
        self.clips.truncate(fit.max(1));
    }
}

static HISTORY: Mutex<History> = Mutex::new(History { clips: vec![], next: 0 });
static STARTED: AtomicBool = AtomicBool::new(false);

/// Everything copied, newest first (cheap: the data is shared).
pub fn list() -> Vec<Clip> {
    HISTORY.lock().unwrap().clips.clone()
}

pub fn get(id: u64) -> Option<Clip> {
    HISTORY.lock().unwrap().clips.iter().find(|c| c.id == id).cloned()
}

pub fn forget(id: u64) {
    HISTORY.lock().unwrap().clips.retain(|c| c.id != id);
}

pub fn clear() {
    HISTORY.lock().unwrap().clips.clear();
}

/// Follow the config: start recording when the tab is on, forget everything when it is off.
pub fn sync(cfg: &lcfg::LauncherCfg) {
    if !cfg.records_clipboard() {
        clear();
    } else if !STARTED.swap(true, Ordering::SeqCst) {
        let r = std::thread::Builder::new().name("clipboard".into()).spawn(listen);
        if let Err(e) = r {
            log::warn(format!("clipboard history: no thread: {e}"));
        }
    }
}

// ---------- recording ----------

unsafe extern "system" fn listener_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_CLIPBOARDUPDATE => {
            unsafe { SetTimer(Some(h), 1, SETTLE_MS, None) };
            LRESULT(0)
        }
        WM_TIMER => {
            unsafe {
                let _ = KillTimer(Some(h), 1);
            }
            record();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, m, wp, lp) },
    }
}

/// The recording thread: a message-only window that Windows tells about every change.
fn listen() {
    unsafe {
        let Ok(hinst) = windows::Win32::System::LibraryLoader::GetModuleHandleW(PCWSTR::null()) else { return };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(listener_proc),
            hInstance: hinst.into(),
            lpszClassName: w!("TesselClipboard"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("TesselClipboard"),
            w!(""),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            Some(hinst.into()),
            None,
        );
        let ok = h.and_then(|h| AddClipboardFormatListener(h));
        if let Err(e) = ok {
            log::warn(format!("clipboard history is off: {e}"));
            return;
        }
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            DispatchMessageW(&msg);
        }
    }
}

fn format(name: PCWSTR) -> u32 {
    unsafe { RegisterClipboardFormatW(name) }
}

fn has(f: u32) -> bool {
    f != 0 && unsafe { IsClipboardFormatAvailable(f) }.is_ok()
}

/// Another program may hold the clipboard for a moment.
fn open() -> bool {
    for _ in 0..12 {
        if unsafe { OpenClipboard(None) }.is_ok() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(12));
    }
    false
}

/// A copy of one format's bytes. The clipboard must be open. None: too large or not there.
fn bytes(f: u32, max: usize) -> Option<Vec<u8>> {
    unsafe {
        let g = HGLOBAL(GetClipboardData(f).ok()?.0);
        let n = GlobalSize(g);
        if n == 0 || n > max {
            return None;
        }
        let p = GlobalLock(g) as *const u8;
        if p.is_null() {
            return None;
        }
        let v = std::slice::from_raw_parts(p, n).to_vec();
        let _ = GlobalUnlock(g);
        Some(v)
    }
}

/// The program that put the data there asked for it not to be recorded. The clipboard must be open.
fn private() -> bool {
    if has(format(w!("ExcludeClipboardContentFromMonitorProcessing"))) || has(format(w!("Clipboard Viewer Ignore"))) {
        return true;
    }
    let f = format(w!("CanIncludeInClipboardHistory"));
    has(f) && !bytes(f, 64).is_some_and(|b| b.iter().any(|x| *x != 0))
}

/// The program that owns the clipboard ("" if unknown or if it is us).
fn owner() -> String {
    let Ok(h) = (unsafe { GetClipboardOwner() }) else { return String::new() };
    let pid = win::pid(win::val(h));
    if pid == 0 || pid == std::process::id() { String::new() } else { win::exe_of_pid(pid) }
}

fn hash_of(x: impl Hash) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    x.hash(&mut h);
    h.finish()
}

/// What was read while the clipboard was open; pictures are decoded after it is closed.
enum Raw {
    Text(String),
    Files,
    Png(Vec<u8>),
    Dib(Vec<u8>),
}

fn read_raw(cfg: &ClipboardCfg) -> Option<Raw> {
    if private() {
        return None;
    }
    if has(CF_HDROP) {
        return Some(Raw::Files);
    }
    if has(CF_UNICODETEXT) {
        // UTF-16 takes up to twice the UTF-8 size
        let b = bytes(CF_UNICODETEXT, cfg.max_text_kb.saturating_mul(2048))?;
        let u: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).take_while(|c| *c != 0).collect();
        let t = String::from_utf16_lossy(&u);
        return (!t.trim().is_empty()).then_some(Raw::Text(t));
    }
    if !cfg.images {
        return None;
    }
    let max = MAX_PIXELS * 4 + 4096;
    let png = format(w!("PNG"));
    if has(png)
        && let Some(b) = bytes(png, max)
    {
        return Some(Raw::Png(b));
    }
    if has(CF_DIB) { bytes(CF_DIB, max).map(Raw::Dib) } else { None }
}

/// The clipboard changed: put it into the history.
fn record() {
    let all = lcfg::current();
    if !all.records_clipboard() {
        clear();
        return;
    }
    let cfg = &all.clipboard;
    let app = owner();
    if cfg.exclude.iter().any(|p| !app.is_empty() && lcfg::glob(p.trim(), &app)) {
        return;
    }
    if !open() {
        log::warn("clipboard history: the clipboard is busy, this copy is skipped");
        return;
    }
    let seq = unsafe { GetClipboardSequenceNumber() };
    let raw = read_raw(cfg);
    unsafe {
        let _ = CloseClipboard();
    }
    let (data, hash) = match raw {
        None => return,
        Some(Raw::Text(t)) => {
            let h = hash_of(("text", &t));
            (Data::Text(t.into()), h)
        }
        Some(Raw::Files) => {
            let Some((f, _)) = crate::files::ops::clipboard_files() else { return };
            let h = hash_of(("files", &f));
            (Data::Files(Arc::new(f)), h)
        }
        Some(Raw::Png(b)) => {
            let Some(px) = decode_png(&b) else { return };
            let h = hash_of(("picture", px.w, px.h, &px.rgba));
            (Data::Picture(Arc::new(Picture { w: px.w, h: px.h, thumb: thumbnail(&px), png: b })), h)
        }
        Some(Raw::Dib(b)) => {
            let Some(px) = decode_dib(&b) else { return };
            let Some(png) = encode_png(&px) else { return };
            let h = hash_of(("picture", px.w, px.h, &px.rgba));
            (Data::Picture(Arc::new(Picture { w: px.w, h: px.h, thumb: thumbnail(&px), png })), h)
        }
    };
    let app = app.strip_suffix(".exe").or(app.strip_suffix(".EXE")).unwrap_or(&app).to_string();
    let c = Clip::new(data, hash, app, seq);
    HISTORY.lock().unwrap().push(c, cfg.max_items, cfg.memory_mb.saturating_mul(1 << 20));
}

// ---------- pictures ----------

/// Decoded picture: straight (not premultiplied) RGBA, top row first.
struct Pixels {
    w: u32,
    h: u32,
    rgba: Vec<u8>,
}

fn size_ok(w: usize, h: usize) -> bool {
    w > 0 && h > 0 && w.checked_mul(h).is_some_and(|n| n <= MAX_PIXELS)
}

fn decode_png(b: &[u8]) -> Option<Pixels> {
    let mut d = png::Decoder::new_with_limits(std::io::Cursor::new(b), png::Limits { bytes: MAX_PIXELS * 4 });
    d.set_transformations(png::Transformations::normalize_to_color8());
    let mut r = d.read_info().ok()?;
    let (w, h) = (r.info().width, r.info().height);
    if !size_ok(w as usize, h as usize) {
        return None;
    }
    let mut buf = vec![0; r.output_buffer_size()];
    let info = r.next_frame(&mut buf).ok()?;
    buf.truncate(info.buffer_size());
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf,
        png::ColorType::Rgb => buf.as_chunks::<3>().0.iter().flat_map(|p| [p[0], p[1], p[2], 255]).collect(),
        png::ColorType::GrayscaleAlpha => buf.as_chunks::<2>().0.iter().flat_map(|p| [p[0], p[0], p[0], p[1]]).collect(),
        png::ColorType::Grayscale => buf.iter().flat_map(|p| [*p, *p, *p, 255]).collect(),
        png::ColorType::Indexed => return None,
    };
    (rgba.len() == w as usize * h as usize * 4).then_some(Pixels { w, h, rgba })
}

/// Opaque pictures are written without the alpha channel.
fn encode_png(px: &Pixels) -> Option<Vec<u8>> {
    let opaque = px.rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255);
    let mut out = vec![];
    let mut e = png::Encoder::new(&mut out, px.w, px.h);
    e.set_depth(png::BitDepth::Eight);
    e.set_compression(png::Compression::Fast);
    e.set_filter(png::FilterType::Sub);
    e.set_color(if opaque { png::ColorType::Rgb } else { png::ColorType::Rgba });
    let mut w = e.write_header().ok()?;
    if opaque {
        let rgb: Vec<u8> = px.rgba.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        w.write_image_data(&rgb).ok()?;
    } else {
        w.write_image_data(&px.rgba).ok()?;
    }
    w.finish().ok()?;
    Some(out)
}

/// CF_DIB: a BITMAPINFO followed by the pixels. 24 and 32 bits per pixel in the usual BGR order
/// (what screenshots and programs put there); anything else is not kept. The fourth byte of a 32-bit
/// pixel is not defined for this format, so the picture is opaque.
fn decode_dib(b: &[u8]) -> Option<Pixels> {
    let u32_at = |i: usize| b.get(i..i + 4).map(|x| u32::from_le_bytes([x[0], x[1], x[2], x[3]]));
    let head = u32_at(0)? as usize;
    if !(40..=1024).contains(&head) {
        return None;
    }
    let w = usize::try_from(u32_at(4)? as i32).ok()?;
    let height = u32_at(8)? as i32;
    let h = height.unsigned_abs() as usize;
    let bpp = u16::from_le_bytes([*b.get(14)?, *b.get(15)?]) as usize;
    let compression = u32_at(16)?;
    if !size_ok(w, h) || !matches!(bpp, 24 | 32) {
        return None;
    }
    let mut off = head;
    match compression {
        0 => {}
        // BI_BITFIELDS: the masks follow a 40-byte header, or are its part in the newer ones
        3 if bpp == 32 => {
            if (u32_at(40)?, u32_at(44)?, u32_at(48)?) != (0x00FF_0000, 0x0000_FF00, 0x0000_00FF) {
                return None;
            }
            if head == 40 {
                off += 12;
            }
        }
        _ => return None,
    }
    // an optional palette for 256-colour screens
    off = off.checked_add((u32_at(32)? as usize).checked_mul(4)?)?;
    let px = bpp / 8;
    let stride = (w * px).div_ceil(4) * 4;
    let data = b.get(off..off.checked_add(stride.checked_mul(h)?)?)?;
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        let row = if height < 0 { y } else { h - 1 - y };
        for p in data[row * stride..][..w * px].chunks_exact(px) {
            rgba.extend_from_slice(&[p[2], p[1], p[0], 255]);
        }
    }
    Some(Pixels { w: w as u32, h: h as u32, rgba })
}

/// CF_DIB for programs that do not take PNG: 32 bits, bottom row first, transparent parts over white.
fn encode_dib(px: &Pixels) -> Vec<u8> {
    let (w, h) = (px.w as usize, px.h as usize);
    let mut out = Vec::with_capacity(40 + px.rgba.len());
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&(px.w as i32).to_le_bytes());
    out.extend_from_slice(&(px.h as i32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&32u16.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&(px.rgba.len() as u32).to_le_bytes());
    out.extend_from_slice(&[0; 16]);
    for y in (0..h).rev() {
        for p in px.rgba[y * w * 4..][..w * 4].as_chunks::<4>().0.iter() {
            let a = p[3] as u32;
            let over = |c: u8| ((c as u32 * a + 255 * (255 - a)) / 255) as u8;
            out.extend_from_slice(&[over(p[2]), over(p[1]), over(p[0]), 255]);
        }
    }
    out
}

/// The picture fitted into THUMB × THUMB (each pixel is the average of its area), the rest transparent.
fn thumbnail(px: &Pixels) -> Vec<u8> {
    let (w, h, t) = (px.w as usize, px.h as usize, THUMB as usize);
    let k = (t as f64 / w.max(h) as f64).min(1.0);
    let fit = |v: usize| ((v as f64 * k).round() as usize).clamp(1, t);
    let (tw, th) = (fit(w), fit(h));
    let (ox, oy) = ((t - tw) / 2, (t - th) / 2);
    let mut out = vec![0u8; t * t * 4];
    for y in 0..th {
        let (y0, y1) = (y * h / th, ((y + 1) * h / th).max(y * h / th + 1));
        for x in 0..tw {
            let (x0, x1) = (x * w / tw, ((x + 1) * w / tw).max(x * w / tw + 1));
            // at most 16 × 16 samples per pixel: enough, and fast on a 4K screenshot
            let (sy, sx) = ((y1 - y0).div_ceil(16), (x1 - x0).div_ceil(16));
            let (mut sum, mut n) = ([0u64; 4], 0u64);
            for yy in (y0..y1).step_by(sy) {
                for xx in (x0..x1).step_by(sx) {
                    let p = &px.rgba[(yy * w + xx) * 4..][..4];
                    let a = p[3] as u64;
                    sum[0] += p[2] as u64 * a / 255;
                    sum[1] += p[1] as u64 * a / 255;
                    sum[2] += p[0] as u64 * a / 255;
                    sum[3] += a;
                    n += 1;
                }
            }
            let i = ((oy + y) * t + ox + x) * 4;
            for c in 0..4 {
                out[i + c] = (sum[c] / n) as u8;
            }
        }
    }
    out
}

/// A picture's thumbnail for the launcher's list.
pub fn thumb_icon(g: &super::gfx::Gfx, p: &Picture) -> Option<windows::Win32::Graphics::Imaging::IWICBitmapSource> {
    super::gfx::wic_from_pixels(g, THUMB, THUMB, &p.thumb)
}

// ---------- putting it back ----------

/// Put these formats on the clipboard. An empty list leaves it alone.
fn set(formats: &[(u32, &[u8])]) -> bool {
    if formats.is_empty() || !open() {
        return false;
    }
    let mut ok = false;
    unsafe {
        let _ = EmptyClipboard();
        for (f, data) in formats {
            let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, data.len()) else { continue };
            let p = GlobalLock(mem) as *mut u8;
            if p.is_null() {
                let _ = GlobalFree(Some(mem));
                continue;
            }
            std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
            let _ = GlobalUnlock(mem);
            // from here on the memory belongs to the clipboard
            match SetClipboardData(*f, Some(HANDLE(mem.0))) {
                Ok(_) => ok = true,
                Err(_) => {
                    let _ = GlobalFree(Some(mem));
                }
            }
        }
        let _ = CloseClipboard();
    }
    ok
}

fn set_text(t: &str) -> bool {
    let b: Vec<u8> = t.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect();
    set(&[(CF_UNICODETEXT, &b)])
}

/// Put a history entry on the clipboard. While it is still there, nothing is touched, so its other
/// formats (bold text, table cells) survive.
fn put(c: &Clip) -> bool {
    if unsafe { GetClipboardSequenceNumber() } == c.seq {
        return true;
    }
    match &c.data {
        Data::Text(t) => set_text(t),
        Data::Files(f) => crate::files::ops::set_clipboard_files(HWND::default(), f, false),
        Data::Picture(p) => {
            let Some(px) = decode_png(&p.png) else { return false };
            set(&[(format(w!("PNG")), &p.png), (CF_DIB, &encode_dib(&px))])
        }
    }
}

/// What to put into the window.
pub enum What {
    Clip(Clip),
    Text(String),
}

impl What {
    fn put(&self) -> bool {
        let ok = match self {
            What::Clip(c) => put(c),
            What::Text(t) => set_text(t),
        };
        if !ok {
            log::warn("the clipboard is busy: nothing was copied");
        }
        ok
    }
}

/// Copy without pasting. In the background: a large picture takes a moment.
pub fn copy(what: What) {
    std::thread::spawn(move || what.put());
}

/// Copy it, and press `keys` (Ctrl+V) once `target`, the window that was active before the launcher,
/// has the focus back. If it does not get it, the data is on the clipboard and nothing is pressed.
pub fn paste(what: What, target: isize, keys: Vec<VIRTUAL_KEY>) {
    std::thread::spawn(move || {
        if !what.put() || !focused(target) {
            return;
        }
        if out_of_reach(target) {
            super::command("notify Copied: paste it with Ctrl+V (this window runs as administrator)", None);
            return;
        }
        let mut v = release_mods();
        v.extend(keys.iter().map(|k| key(*k, false)));
        v.extend(keys.iter().rev().map(|k| key(*k, true)));
        send(&v);
    });
}

/// Type the text into `target` as if from a keyboard: the clipboard stays as it was. Where that is
/// impossible, the text is copied instead.
pub fn type_text(text: String, target: isize) {
    std::thread::spawn(move || {
        if !focused(target) {
            What::Text(text).put();
            return;
        }
        if out_of_reach(target) {
            if What::Text(text).put() {
                super::command("notify Copied: paste it with Ctrl+V (this window runs as administrator)", None);
            }
            return;
        }
        let mut v = release_mods();
        for u in text.encode_utf16() {
            for up in [false, true] {
                let mut i = key(VIRTUAL_KEY(0), up);
                unsafe {
                    i.Anonymous.ki.wScan = u;
                    i.Anonymous.ki.dwFlags |= KEYEVENTF_UNICODE;
                }
                v.push(i);
            }
        }
        send(&v);
    });
}

/// Wait until the window has the focus (the launcher has just handed it back).
fn focused(target: isize) -> bool {
    if target == 0 || win::is_desktop(target) {
        return false;
    }
    for _ in 0..40 {
        if win::foreground() == target {
            // the window still has to put the focus into its text field
            std::thread::sleep(Duration::from_millis(30));
            return win::foreground() == target;
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    false
}

/// Windows drops key presses sent to a window with more rights than ours. (The core could send them,
/// but then any program could type into administrator windows through it.)
fn out_of_reach(h: isize) -> bool {
    win::pid_elevated(win::pid(h)) && !win::self_elevated()
}

/// Key-ups for the modifiers still held from Shift+Enter and the like.
fn release_mods() -> Vec<INPUT> {
    [VK_LSHIFT, VK_RSHIFT, VK_LCONTROL, VK_RCONTROL]
        .into_iter()
        .filter(|k| unsafe { GetAsyncKeyState(k.0 as i32) } < 0)
        .map(|k| key(k, true))
        .collect()
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    let mut i = super::key(vk, up);
    // the mark that makes the core's hotkey hook let it through
    i.Anonymous.ki.dwExtraInfo = win::INPUT_TAG;
    i
}

fn send(v: &[INPUT]) {
    unsafe { SendInput(v, std::mem::size_of::<INPUT>() as i32) };
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> Clip {
        Clip::new(Data::Text(t.into()), hash_of(t), "app".into(), 0)
    }

    fn titles(h: &History) -> Vec<String> {
        h.clips.iter().map(|c| c.title()).collect()
    }

    #[test]
    fn history_order_and_limits() {
        let mut h = History::default();
        for t in ["one", "two", "three"] {
            h.push(text(t), 10, 1000);
        }
        assert_eq!(titles(&h), ["three", "two", "one"]);
        // copied again: moves to the top and keeps its id and program
        let id = h.clips[2].id;
        let mut again = text("one");
        again.app.clear();
        h.push(again, 10, 1000);
        assert_eq!(titles(&h), ["one", "three", "two"]);
        assert_eq!((h.clips[0].id, h.clips[0].app.as_str()), (id, "app"));
        // by count
        h.push(text("four"), 2, 1000);
        assert_eq!(titles(&h), ["four", "one"]);
        // by size: the newest stays even if it alone is over the limit
        h.push(text("a long one"), 10, 12);
        assert_eq!(titles(&h), ["a long one"]);
        h.push(text("another long one"), 10, 5);
        assert_eq!(titles(&h), ["another long one"]);
    }

    #[test]
    fn rows() {
        let c = text("\r\n   first\tline  \r\nsecond\r\n");
        assert_eq!(c.title(), "first line");
        assert_eq!(c.sub(), "app · just now · 2 lines");
        assert!(c.contains("second") && c.contains("app") && !c.contains("third"));
        let f = Clip::new(Data::Files(Arc::new(vec!["C:\\a\\x.txt".into(), "D:\\".into()])), 1, String::new(), 0);
        assert_eq!(f.title(), "x.txt, D:\\");
        assert_eq!(f.sub(), "just now · 2 files");
        assert_eq!(f.text(), "C:\\a\\x.txt\r\nD:\\");
        assert_eq!(ago(Duration::from_secs(59)), "just now");
        assert_eq!(ago(Duration::from_secs(150)), "2 min ago");
        assert_eq!(ago(Duration::from_secs(7300)), "2 h ago");
    }

    fn sample() -> Pixels {
        // 3 × 2, every pixel different
        let rgba = (0..6u8).flat_map(|i| [i * 40, 255 - i * 40, i, 255]).collect();
        Pixels { w: 3, h: 2, rgba }
    }

    #[test]
    fn pictures_round_trip() {
        let px = sample();
        let back = decode_png(&encode_png(&px).unwrap()).unwrap();
        assert_eq!((back.w, back.h, &back.rgba), (3, 2, &px.rgba));
        let back = decode_dib(&encode_dib(&px)).unwrap();
        assert_eq!((back.w, back.h, &back.rgba), (3, 2, &px.rgba));
        // transparency survives in PNG and becomes white in a DIB
        let clear = Pixels { w: 1, h: 1, rgba: vec![10, 20, 30, 0] };
        assert_eq!(decode_png(&encode_png(&clear).unwrap()).unwrap().rgba, clear.rgba);
        assert_eq!(decode_dib(&encode_dib(&clear)).unwrap().rgba, [255; 4]);
    }

    #[test]
    fn dib_variants() {
        // 24 bits, top row first, rows padded to 4 bytes
        let mut b = vec![0u8; 40];
        b[0] = 40;
        b[4] = 1;
        b[8..12].copy_from_slice(&(-2i32).to_le_bytes());
        b[14] = 24;
        b.extend_from_slice(&[1, 2, 3, 0, 4, 5, 6, 0]);
        assert_eq!(decode_dib(&b).unwrap().rgba, [3, 2, 1, 255, 6, 5, 4, 255]);
        // cut short, absurd sizes and unknown layouts are refused, not read past the end
        assert!(decode_dib(&b[..b.len() - 1]).is_none());
        for n in 0..b.len() {
            assert!(decode_dib(&b[..n]).is_none());
        }
        for (at, v) in [(0, 12u32), (0, u32::MAX), (4, u32::MAX), (4, 0x7FFF_FFFF), (8, 0x8000_0000), (16, 1), (32, u32::MAX)] {
            let mut bad = b.clone();
            bad[at..at + 4].copy_from_slice(&v.to_le_bytes());
            assert!(decode_dib(&bad).is_none(), "{at} {v}");
        }
        assert!(decode_png(b"not a png").is_none());
    }

    #[test]
    fn thumbnails() {
        // a wide red picture: a red band in the middle, transparent above and below
        let px = Pixels { w: 400, h: 100, rgba: [255, 0, 0, 255].repeat(400 * 100) };
        let t = thumbnail(&px);
        let at = |x: usize, y: usize| &t[(y * THUMB as usize + x) * 4..][..4];
        assert_eq!(at(48, 48), [0, 0, 255, 255]);
        assert_eq!(at(48, 2), [0; 4]);
        // smaller than the thumbnail: not stretched
        let t = thumbnail(&sample());
        assert_eq!(t.as_chunks::<4>().0.iter().filter(|p| p[3] != 0).count(), 6);
    }
}
