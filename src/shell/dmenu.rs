//! Launcher dmenu mode: lines from stdin → pick → stdout (like `wofi --dmenu`).
//!
//! `tessel-dmenu` (src/bin/dmenu.rs) is a console program: it reads lines from stdin, shows
//! a separate launcher-style window (its own window class, so it coexists with tessel-shell), and prints
//! the selected line (or its index with `-i`, or the typed text with `--allow-custom`).
//! Exit code: 0 — selected, 1 — Esc / nothing, 2 — error. The Tessel core is not required.

use std::cell::RefCell;
use std::io::{IsTerminal, Read, Write};

use windows::Win32::Foundation::*;
use windows::Win32::Globalization::WideCharToMultiByte;
use windows::Win32::System::Console::{GetConsoleCP, GetConsoleOutputCP};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCSTR, w};

use super::fuzzy;
use super::gfx::{self, Gfx, RectF, Surface};
use super::launcher::style::{self, Chrome, LauncherStyle, Look, RowView};
use crate::monitors::{self, MonitorInfo};
use crate::win;

const T_CARET: usize = 7;
const T_FADE: usize = 8;

pub const USAGE: &str = "tessel-dmenu — pick a line from stdin in the Tessel launcher window

  \"a`nb`nc\" | tessel-dmenu -p \"Pick\"

Options:
  -p, --prompt TEXT        symbol / text in front of the input line
  -l, --lines N            number of visible lines (default — same as the launcher, 8)
      --placeholder TEXT   hint shown in the empty input line
  -i, --index              print the line index (from 0) instead of the line itself
      --allow-custom       allow custom text: Ctrl+Enter, or Enter with no matches
      --utf8               always write UTF-8 (default — the console code page)
  -h, --help               this help

Exit code: 0 — selected, 1 — cancelled (Esc), 2 — error.";

/// Command-line options.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Opts {
    pub prompt: String,
    pub lines: Option<usize>,
    pub placeholder: String,
    pub index: bool,
    pub allow_custom: bool,
    pub utf8: bool,
    pub help: bool,
}

pub fn parse_args(args: &[String]) -> Result<Opts, String> {
    let mut o = Opts::default();
    let mut i = 0;
    while i < args.len() {
        let a = args[i].as_str();
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n, Some(v.to_string())),
            _ => (a, None),
        };
        let value = |i: &mut usize| -> Result<String, String> {
            if let Some(v) = inline.clone() {
                return Ok(v);
            }
            *i += 1;
            args.get(*i).cloned().ok_or_else(|| format!("{name}: value required"))
        };
        match name {
            "-p" | "--prompt" => o.prompt = value(&mut i)?,
            "-l" | "--lines" => {
                let v = value(&mut i)?;
                o.lines = Some(v.trim().parse::<usize>().ok().filter(|n| (1..=40).contains(n)).ok_or(format!("{name}: expected a number 1…40, got \"{v}\""))?);
            }
            "--placeholder" => o.placeholder = value(&mut i)?,
            "-i" | "--index" => o.index = true,
            "--allow-custom" | "--custom" => o.allow_custom = true,
            "--utf8" => o.utf8 = true,
            "-h" | "--help" | "/?" => o.help = true,
            _ => return Err(format!("unknown option \"{a}\"")),
        }
        i += 1;
    }
    Ok(o)
}

/// Indices of lines matching the query: best first, ties in input order.
pub fn filter(q: &str, items: &[String]) -> Vec<usize> {
    let q = q.trim();
    if q.is_empty() {
        return (0..items.len()).collect();
    }
    let low = q.to_lowercase();
    let mut v: Vec<(i32, usize)> = items
        .iter()
        .enumerate()
        .filter_map(|(i, s)| fuzzy::score(q, s).or_else(|| s.to_lowercase().contains(&low).then_some(-50)).map(|sc| (sc, i)))
        .collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    v.into_iter().map(|(_, i)| i).collect()
}

/// How the selection ended.
#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    Item(usize),
    Custom(String),
    Cancel,
}

struct Dmenu {
    hwnd: HWND,
    g: Gfx,
    opts: Opts,
    items: Vec<String>,
    shown: Vec<usize>,
    query: String,
    /// Cursor and selection in the input line.
    edit: super::textedit::Edit,
    pending_surrogate: Option<u16>,
    sel: usize,
    top: usize,
    caret: bool,
    alpha: u8,
    surf: Option<Surface>,
    mon: MonitorInfo,
    s: f32,
    rows: usize,
    hits: Vec<(RectF, usize)>,
    active: bool,
    outcome: Option<Outcome>,
}

thread_local! {
    static DM: RefCell<Option<Dmenu>> = const { RefCell::new(None) };
}

unsafe extern "system" fn dmenu_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let r = DM.with(|d| d.try_borrow_mut().ok().and_then(|mut d| d.as_mut().and_then(|d| d.on_message(m, wp, lp))));
    match r {
        Some(r) => r,
        None => unsafe { DefWindowProcW(h, m, wp, lp) },
    }
}

impl Dmenu {
    fn refilter(&mut self) {
        self.shown = filter(&self.query, &self.items);
        self.sel = 0;
        self.top = 0;
    }

    fn finish(&mut self, o: Outcome) {
        if self.outcome.is_none() {
            self.outcome = Some(o);
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
                PostQuitMessage(0);
            }
        }
    }

    fn accept(&mut self, custom: bool) {
        let q = self.query.trim().to_string();
        if self.opts.allow_custom && !q.is_empty() && (custom || self.shown.is_empty()) {
            self.finish(Outcome::Custom(q));
        } else if let Some(&i) = self.shown.get(self.sel) {
            self.finish(Outcome::Item(i));
        }
    }

    fn move_sel(&mut self, d: isize) {
        if self.shown.is_empty() {
            return;
        }
        let n = self.shown.len() as isize;
        self.sel = (self.sel as isize + d).rem_euclid(n) as usize;
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + self.rows {
            self.top = self.sel + 1 - self.rows;
        }
    }

    fn on_message(&mut self, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        match m {
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = VIRTUAL_KEY(wp.0 as u16);
                let rows = self.rows as isize;
                let edit_key = matches!(vk, VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_DELETE)
                    || (ctrl && matches!(vk, VK_A | VK_C | VK_X | VK_V | VK_INSERT));
                match vk {
                    VK_ESCAPE => self.finish(Outcome::Cancel),
                    VK_RETURN => self.accept(ctrl),
                    VK_DOWN => self.move_sel(1),
                    VK_UP => self.move_sel(-1),
                    VK_TAB => self.move_sel(if shift { -1 } else { 1 }),
                    VK_NEXT => self.move_sel(rows),
                    VK_PRIOR => self.move_sel(-rows),
                    VK_J | VK_N if ctrl => self.move_sel(1),
                    VK_K | VK_P if ctrl => self.move_sel(-1),
                    VK_U if ctrl => {
                        self.query.clear();
                        self.edit.reset(&self.query);
                        self.refilter();
                    }
                    _ if edit_key => {
                        use super::textedit::Outcome;
                        let (get, set) = (super::launcher::get_clipboard, super::launcher::set_clipboard);
                        match self.edit.key(&mut self.query, vk, ctrl, shift, get, set) {
                            Outcome::Changed => self.refilter(),
                            Outcome::Moved => {}
                            Outcome::Ignored => return Some(LRESULT(0)),
                        }
                    }
                    _ => return Some(LRESULT(0)),
                }
                if self.outcome.is_none() {
                    self.caret = true;
                    self.render();
                }
                Some(LRESULT(0))
            }
            WM_CHAR => {
                let c = wp.0 as u16;
                if c < 0x20 && c != 0x08 {
                    return Some(LRESULT(0));
                }
                match c {
                    0x08 => {
                        self.edit.backspace(&mut self.query, false);
                    }
                    0x7f => {
                        self.edit.backspace(&mut self.query, true);
                    }
                    0xD800..=0xDBFF => {
                        self.pending_surrogate = Some(c);
                        return Some(LRESULT(0));
                    }
                    0xDC00..=0xDFFF => {
                        if let Some(hi) = self.pending_surrogate.take() {
                            self.edit.insert(&mut self.query, &String::from_utf16_lossy(&[hi, c]));
                        }
                    }
                    c => {
                        if let Some(ch) = char::from_u32(c as u32) {
                            self.edit.insert(&mut self.query, ch.encode_utf8(&mut [0; 4]));
                        }
                    }
                }
                self.refilter();
                self.caret = true;
                self.render();
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == T_FADE => {
                let (st, _) = LauncherStyle::current();
                self.alpha = self.alpha.saturating_add(st.fade_step.max(1));
                if self.alpha == 255 {
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), T_FADE);
                    }
                }
                self.render();
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == T_CARET => {
                self.caret = !self.caret;
                self.render();
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xffff) as u32 == WA_INACTIVE {
                    // click outside the window — same as Esc (but only if the window was already active)
                    if self.active {
                        self.finish(Outcome::Cancel);
                    }
                } else {
                    self.active = true;
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let x = (lp.0 & 0xffff) as i16 as f32;
                let y = ((lp.0 >> 16) & 0xffff) as i16 as f32;
                if let Some((_, i)) = self.hits.iter().find(|(r, _)| r.contains(x, y)).copied() {
                    self.sel = i;
                    self.accept(false);
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let d = ((wp.0 >> 16) & 0xffff) as i16;
                self.move_sel(if d > 0 { -1 } else { 1 });
                self.render();
                Some(LRESULT(0))
            }
            WM_CLOSE => {
                self.finish(Outcome::Cancel);
                Some(LRESULT(0))
            }
            _ => None,
        }
    }

    fn render(&mut self) {
        let (st, th) = LauncherStyle::current();
        let mut lk = Look::new(&st, &th, self.s);
        lk.rows = self.rows;
        lk.tabs = 0.0;
        lk.show_icons = false;
        lk.show_subtitles = false;
        let body = lk.rows as f32 * lk.row;
        let (w, h) = lk.window_size(body);
        if self.surf.as_ref().map(|x| (x.w, x.h)) != Some((w, h)) {
            self.surf = Surface::new(&self.g, w, h);
        }
        let Some(surf) = self.surf.take() else { return };
        let x = self.mon.rect.x + (self.mon.rect.w - w) / 2;
        let y = self.mon.rect.y + (self.mon.rect.h as f32 * st.top) as i32;
        let panel_h = self.shown.len().clamp(1, lk.rows) as f32 * lk.row;
        let prompt = if self.opts.prompt.is_empty() { st.prompt.clone() } else { self.opts.prompt.clone() };
        let counter = format!("{}/{}", self.shown.len(), self.items.len());
        let footer = if self.opts.allow_custom {
            "↑↓  move     ↵  select     Ctrl+↵  custom text     Esc  cancel"
        } else {
            "↑↓  move     ↵  select     Esc  cancel"
        };
        let rows: Vec<(usize, usize)> = self.shown.iter().copied().enumerate().skip(self.top).take(lk.rows).collect();
        let mut hits = vec![];
        let (items, query, caret, sel, top) = (&self.items, &self.query, self.caret, self.sel, self.top);
        let (cursor, selection) = (self.edit.cur, self.edit.selection());
        let empty = if self.opts.allow_custom && !query.trim().is_empty() { "no matches — Enter sends the typed text" } else { "no matches" };
        surf.present_alpha(&self.g, self.hwnd, x, y, self.alpha, |c| {
            let wf = w as f32;
            let chrome = Chrome {
                prompt: &prompt,
                query,
                placeholder: &self.opts.placeholder,
                caret,
                cursor,
                selection,
                counter: &counter,
                tabs: &[],
                tabs_hint: "",
                footer,
                footer_status: false,
            };
            style::draw_chrome(c, &lk, wf, panel_h, &chrome);
            c.push_clip(RectF::new(0.0, lk.px(lk.body_y()), wf, lk.px(panel_h)));
            if rows.is_empty() {
                style::draw_empty(c, &lk, wf, empty);
            }
            for (pos, idx) in &rows {
                let r = style::row_rect(&lk, pos - top);
                let v = RowView { title: &items[*idx], sub: "", icon: None, glyph: None, emoji: false, selected: *pos == sel };
                style::draw_row(c, &lk, r, &v);
                hits.push((r, *pos));
            }
            c.pop_clip();
        });
        self.surf = Some(surf);
        self.hits = hits;
    }
}

/// Monitor under the foreground window (the terminal it was launched from), otherwise the primary monitor.
fn pick_monitor() -> Option<MonitorInfo> {
    let all = monitors::enumerate();
    let (cx, cy) = win::window_rect(win::foreground()).map(|r| r.center()).unwrap_or_else(win::cursor_pos);
    all.iter().find(|m| cx >= m.rect.x && cx < m.rect.right() && cy >= m.rect.y && cy < m.rect.bottom()).cloned().or_else(|| all.first().cloned())
}

/// Lines from stdin (UTF-8 or the console code page); empty lines are skipped.
fn read_stdin() -> Vec<String> {
    let mut stdin = std::io::stdin();
    if stdin.is_terminal() {
        return vec![];
    }
    let mut buf = vec![];
    let _ = stdin.read_to_end(&mut buf);
    // no console — OEM (CP_OEMCP = 1)
    let cp = unsafe { GetConsoleCP() };
    let text = super::launcher::decode_cp(&buf, if cp == 0 { 1 } else { cp });
    text.lines().map(|l| l.trim_end_matches('\r').to_string()).filter(|l| !l.trim().is_empty()).collect()
}

/// Text → bytes in code page `cp` (for a non-UTF-8 console).
fn encode_cp(s: &str, cp: u32) -> Vec<u8> {
    let w: Vec<u16> = s.encode_utf16().collect();
    if w.is_empty() {
        return vec![];
    }
    unsafe {
        let n = WideCharToMultiByte(cp, 0, &w, None, PCSTR::null(), None);
        if n <= 0 {
            return s.as_bytes().to_vec();
        }
        let mut out = vec![0u8; n as usize];
        let n = WideCharToMultiByte(cp, 0, &w, Some(&mut out), PCSTR::null(), None);
        out.truncate(n.max(0) as usize);
        out
    }
}

fn print_line(s: &str, utf8: bool) {
    let mut out = std::io::stdout();
    if out.is_terminal() {
        // Rust writes to the console via WriteConsoleW — encoding doesn't matter
        let _ = writeln!(out, "{s}");
        return;
    }
    let cp = unsafe { GetConsoleOutputCP() };
    let line = format!("{s}\n");
    let bytes = if utf8 || cp == 0 || cp == 65001 { line.into_bytes() } else { encode_cp(&line, cp) };
    let _ = out.write_all(&bytes);
    let _ = out.flush();
}

/// tessel-dmenu entry point. Returns the exit code.
pub fn run() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match parse_args(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("tessel-dmenu: {e}\n\n{USAGE}");
            return 2;
        }
    };
    if opts.help {
        println!("{USAGE}");
        return 0;
    }
    let items = read_stdin();
    if items.is_empty() && !opts.allow_custom {
        return 1;
    }
    unsafe {
        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    // theme and style come from the Tessel config, same as the launcher
    let (cfg, _) = super::launcher_cfg::read_config();
    let _ = crate::theme::apply(&cfg);
    let g = match Gfx::new() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("tessel-dmenu: graphics: {e}");
            return 2;
        }
    };
    let Some(mon) = pick_monitor() else {
        eprintln!("tessel-dmenu: no monitors");
        return 2;
    };
    let Some(hwnd) = gfx::create_layered(w!("TesselDmenu"), "Tessel — dmenu", Some(dmenu_proc), true, false) else {
        eprintln!("tessel-dmenu: failed to create the window");
        return 2;
    };
    let (st, _) = LauncherStyle::current();
    let rows = opts.lines.unwrap_or(st.rows).clamp(1, 40);
    let mut d = Dmenu {
        hwnd,
        g,
        opts,
        shown: (0..items.len()).collect(),
        items,
        query: String::new(),
        edit: Default::default(),
        pending_surrogate: None,
        sel: 0,
        top: 0,
        caret: true,
        alpha: if st.fade_step == 0 { 255 } else { st.fade_from },
        surf: None,
        s: mon.dpi as f32 / 96.0,
        mon,
        rows,
        hits: vec![],
        active: false,
        outcome: None,
    };
    d.render();
    let fade = d.alpha < 255;
    DM.with(|x| *x.borrow_mut() = Some(d));
    unsafe {
        if fade {
            SetTimer(Some(hwnd), T_FADE, 12, None);
        }
        SetTimer(Some(hwnd), T_CARET, 530, None);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
        let _ = SetFocus(Some(hwnd));
    }
    win::focus(win::val(hwnd));
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let _ = DestroyWindow(hwnd);
    }
    let Some(d) = DM.with(|x| x.borrow_mut().take()) else { return 1 };
    match d.outcome {
        Some(Outcome::Item(i)) => {
            let s = if d.opts.index { i.to_string() } else { d.items[i].clone() };
            print_line(&s, d.opts.utf8);
            0
        }
        Some(Outcome::Custom(t)) => {
            print_line(&t, d.opts.utf8);
            0
        }
        _ => 1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(s: &[&str]) -> Vec<String> {
        s.iter().map(|x| x.to_string()).collect()
    }

    #[test]
    fn parses_args() {
        let o = parse_args(&args(&["-p", "Pick:", "--lines=5", "-i", "--allow-custom", "--placeholder", "something"])).unwrap();
        assert_eq!(o.prompt, "Pick:");
        assert_eq!(o.lines, Some(5));
        assert!(o.index && o.allow_custom && !o.utf8 && !o.help);
        assert_eq!(o.placeholder, "something");
        assert_eq!(parse_args(&args(&["--prompt=x"])).unwrap().prompt, "x");
        assert!(parse_args(&args(&["-l", "0"])).is_err());
        assert!(parse_args(&args(&["-l"])).is_err());
        assert!(parse_args(&args(&["--bogus"])).is_err());
        assert!(parse_args(&args(&["-h"])).unwrap().help);
        assert_eq!(parse_args(&[]).unwrap(), Opts::default());
    }

    #[test]
    fn filters_lines() {
        let items: Vec<String> = ["Firefox", "Visual Studio Code", "foo", "notepad"].iter().map(|s| s.to_string()).collect();
        assert_eq!(filter("", &items), vec![0, 1, 2, 3]);
        assert_eq!(filter("vsc", &items), vec![1]);
        assert_eq!(filter("f", &items).len(), 2);
        // a substring in the middle of a word matches too
        assert_eq!(filter("o", &items).len(), 4);
        assert!(filter("zzz", &items).is_empty());
    }

    #[test]
    fn encodes_for_console() {
        assert_eq!(encode_cp("тест", 866), vec![0xE2, 0xA5, 0xE1, 0xE2]);
        assert_eq!(encode_cp("abc", 65001), b"abc".to_vec());
    }
}
