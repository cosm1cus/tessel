//! The launcher (Ctrl+Space), like rofi/wofi. Tabs (Ctrl+Tab, Ctrl+1…9 or a click):
//! - "Apps": apps, open windows, custom entries, calculator, "> command",
//!   "? web search", custom prefixes ("yt cats");
//! - "Folders": folders on all NTFS drives (indexed in the core, src/folders.rs); a leading "/" jumps here;
//! - "Start": the Start menu's pinned apps as a grid, then all apps alphabetically;
//! - "Clipboard" (";"): what was copied (src/shell/clipboard.rs); Enter pastes it into the window
//!   that was active;
//! - "Emoji" (":"): emoji by name (launcher/emoji.rs); Enter types it there;
//! - custom tabs from `[[launcher.tab]]`: folder contents, entries or a script (rofi's script mode).
//!
//! Behaviour: `[launcher]` in config.toml (src/shell/launcher_cfg.rs); look: the theme style
//! `[style.launcher]` (launcher/style.rs). Keys: ↑↓ / Ctrl+J/K / Tab select,
//! Enter (with Ctrl / Shift) runs an action, Esc closes.

mod emoji;
mod sources;
pub mod style;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Imaging::IWICBitmapSource;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::apps::{self, History};
use super::clipboard::{self, Clip, Data, What};
use super::fuzzy;
use super::gfx::{self, Align, Gfx, Paint, RectF, Surface};
use super::icons::Icons;
use super::launcher_cfg::{self as lcfg, Action, Combo, EntryCfg, LauncherCfg, PrefixKind, TabSource};
use super::startmenu::{self, Pin};
use super::textedit::{self, Edit};
use crate::ipc::{FolderHit, Request, State};
use crate::monitors::{self, MonitorInfo};
use crate::win;
use style::{Chrome, LauncherStyle, Look, RowView};

/// Output decoding (UTF-8 or a code page), also used by tessel-dmenu.
pub(crate) use sources::decode_cp;

const T_CARET: usize = 7;
// Start tab: section and letter headers
const SHEAD: f32 = 30.0;
const LETTER: f32 = 26.0;
/// Folder contents are re-read if older than this (s).
const DIRS_TTL: u64 = 30;
/// The last row of the clipboard tab.
const CLEAR_HISTORY: &str = "Clear history";

/// What a tab shows.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum TabKind {
    Apps,
    Folders,
    Start,
    Clipboard,
    Emoji,
    Custom(TabSource),
}

#[derive(Clone, Debug)]
struct Tab {
    id: String,
    title: String,
    glyph: String,
    kind: TabKind,
    prompt: String,
    placeholder: String,
    footer: String,
}

/// Tabs from the config: built-in ones (possibly overridden) and custom ones.
fn build_tabs(cfg: &LauncherCfg) -> Vec<Tab> {
    let mut out = vec![];
    for id in cfg.tab_order() {
        let tc = cfg.tab_cfg(&id);
        let (title, glyph, kind) = match id.as_str() {
            lcfg::APPS => ("Apps".to_string(), "\u{E71D}", TabKind::Apps),
            lcfg::FOLDERS => ("Folders".to_string(), "\u{E8B7}", TabKind::Folders),
            lcfg::START => ("Start".to_string(), "\u{E80F}", TabKind::Start),
            lcfg::CLIPBOARD => ("Clipboard".to_string(), "\u{E77F}", TabKind::Clipboard),
            lcfg::EMOJI => ("Emoji".to_string(), "\u{E76E}", TabKind::Emoji),
            _ => {
                let Some(t) = tc else { continue };
                let src = t.source();
                let g = match src {
                    TabSource::Dirs => "\u{E8B7}",
                    TabSource::Script => "\u{E756}",
                    TabSource::Entries => "\u{E8FD}",
                };
                (t.name.trim().to_string(), g, TabKind::Custom(src))
            }
        };
        let pick = |v: Option<&String>, d: &str| v.map(|s| s.trim()).filter(|s| !s.is_empty()).unwrap_or(d).to_string();
        out.push(Tab {
            title: pick(tc.map(|t| &t.title), &title),
            glyph: pick(tc.map(|t| &t.icon), glyph),
            prompt: pick(tc.map(|t| &t.prompt), ""),
            placeholder: pick(tc.map(|t| &t.placeholder), ""),
            footer: pick(tc.map(|t| &t.footer), ""),
            id,
            kind,
        });
    }
    out
}

#[derive(Clone, Debug)]
enum Kind {
    App(apps::App),
    Window(isize),
    Calc(String),
    Run(String),
    /// A ready URL.
    Web(String),
    Folder(String),
    Pin(Pin),
    Entry(Box<EntryCfg>),
    File(String),
    /// A script row: data for the re-run or its own command.
    Script {
        data: String,
        exec: String,
    },
    /// An entry of the clipboard history.
    Clip(Box<Clip>),
    /// "Clear history".
    ClipClear,
    /// An emoji or a piece of text to type.
    Emoji(String),
}

impl Kind {
    /// Kind for `[launcher.actions.<kind>]`.
    fn name(&self) -> &'static str {
        match self {
            Kind::App(_) | Kind::Pin(_) => "app",
            Kind::Window(_) => "window",
            Kind::Calc(_) => "calc",
            Kind::Run(_) => "run",
            Kind::Web(_) => "web",
            Kind::Folder(_) => "folder",
            Kind::Entry(_) => "entry",
            Kind::File(_) => "file",
            Kind::Script { .. } => "script",
            Kind::Clip(_) | Kind::ClipClear => "clip",
            Kind::Emoji(_) => "emoji",
        }
    }

    /// Key in the launch history. It is written to disk, so nothing from the clipboard goes there.
    fn history_key(&self) -> Option<String> {
        match self {
            Kind::App(a) => Some(a.id.clone()),
            Kind::Pin(p) => Some(p.target.clone()),
            Kind::Folder(p) => Some(format!("dir:{p}")),
            Kind::File(p) => Some(format!("file:{p}")),
            Kind::Entry(e) => Some(format!("entry:{}", e.name)),
            Kind::Emoji(t) => Some(emoji::key(t)),
            _ => None,
        }
    }
}

#[derive(Clone, Debug)]
struct Item {
    title: String,
    sub: String,
    kind: Kind,
    /// Custom icon: a path or a glyph.
    icon: String,
}

impl Item {
    fn new(title: impl Into<String>, sub: impl Into<String>, kind: Kind) -> Item {
        Item { title: title.into(), sub: sub.into(), kind, icon: String::new() }
    }

    fn entry(e: &EntryCfg) -> Item {
        let sub = if e.sub.trim().is_empty() { e.exec.trim().to_string() } else { e.sub.trim().to_string() };
        Item { title: e.name.trim().to_string(), sub, icon: e.icon.trim().to_string(), kind: Kind::Entry(Box::new(e.clone())) }
    }

    /// Match score against the query: the name, plus keywords for entries.
    fn score(&self, q: &str) -> Option<i32> {
        let mut best = fuzzy::score(q, &self.title);
        if let Kind::Entry(e) = &self.kind {
            for k in &e.keywords {
                best = best.max(fuzzy::score(q, k).map(|s| s - 5));
            }
        }
        best
    }
}

/// Item position in the Start tab (logical px, relative to the top of the scrollable area).
#[derive(Clone, Copy, Debug)]
struct Slot {
    x: f32,
    y: f32,
    w: f32,
    h: f32,
}

type Vis = (usize, Item, Option<IWICBitmapSource>, RectF);

/// Cache of a custom tab.
#[derive(Default)]
struct TabData {
    items: Vec<Item>,
    loaded: Option<Instant>,
    /// Number of the latest background request (older replies are ignored).
    ticket: u64,
    pending: bool,
    error: String,
    /// Script: previous levels (Backspace on an empty line goes back).
    stack: Vec<Vec<Item>>,
}

pub struct Launcher {
    pub hwnd: HWND,
    pub visible: bool,
    cfg: Arc<LauncherCfg>,
    st: LauncherStyle,
    tabs: Vec<Tab>,
    tab: usize,
    query: String,
    /// Caret and selection in the input line.
    edit: Edit,
    /// Text the editor last saw: any other query change (clearing, a prefix) moves the caret to the end.
    edit_seen: String,
    pending_surrogate: Option<u16>,
    sel: usize,
    top: usize,
    items: Vec<Item>,
    surf: Option<Surface>,
    mon: Option<MonitorInfo>,
    s: f32,
    caret: bool,
    history: Arc<Mutex<History>>,
    hits: Vec<(RectF, usize)>,
    tab_hits: Vec<(RectF, usize)>,
    prev_fg: isize,
    /// When the fade-in started (the opacity follows the time, see `frames::fade_in`).
    fade_since: Instant,
    /// Fade-in: 0…255.
    alpha: u8,
    /// Number of the latest folder query (replies to older ones are ignored).
    folder_id: u64,
    /// "indexing drives…" and similar from the core.
    status: String,
    /// Start: how many leading items are pinned, their positions, headers, scrolling.
    npins: usize,
    slots: Vec<Slot>,
    headers: Vec<(f32, f32, String)>,
    scroll: f32,
    content_h: f32,
    /// Custom tabs by id.
    data: HashMap<String, TabData>,
    ticket: u64,
    /// Image icons of custom entries (png etc.).
    images: HashMap<(String, i32), Option<IWICBitmapSource>>,
    /// "Clear history" was chosen once: the next Enter does it.
    clear_armed: bool,
}

unsafe extern "system" fn launcher_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if let Some(r) = super::launcher_message(h, m, wp, lp) {
        return r;
    }
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

/// `D:\a\b` → (`b`, `D:\a`).
fn last_component(p: &str) -> (String, String) {
    let t = p.trim_end_matches('\\');
    match t.rfind('\\') {
        Some(i) if i + 1 < t.len() => (t[i + 1..].to_string(), t[..i].to_string()),
        _ => (p.to_string(), String::new()),
    }
}

fn letter_of(name: &str) -> String {
    match name.chars().next() {
        Some(c) if c.is_alphabetic() => c.to_uppercase().collect(),
        _ => "#".into(),
    }
}

/// Sort by query match and history (without a query: by history, or as is).
fn rank(q: &str, items: Vec<Item>, hist: &History, keep_order: bool) -> Vec<Item> {
    let mut out: Vec<(i32, usize, Item)> = vec![];
    for (i, it) in items.into_iter().enumerate() {
        let Some(sc) = it.score(q) else { continue };
        let b = it.kind.history_key().map(|k| hist.bonus(&k)).unwrap_or(0);
        let sc = if q.is_empty() { if keep_order { 0 } else { b * 10 } } else { sc + b };
        out.push((sc, i, it));
    }
    out.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    out.into_iter().map(|(_, _, i)| i).collect()
}

/// Run a custom entry.
fn run_entry(e: &EntryCfg, admin: bool) {
    let exec = lcfg::expand(&e.exec);
    if !e.args.trim().is_empty() {
        super::run_file(&exec, &lcfg::expand(&e.args), admin);
    } else if exec.contains("://") || exec.starts_with("shell:") || std::path::Path::new(&exec).exists() {
        super::run_file(&exec, "", admin);
    } else {
        super::run_target(&exec, admin);
    }
}

impl Launcher {
    pub fn new() -> Option<Launcher> {
        let hwnd = gfx::create_layered(w!("TesselLauncher"), "Tessel — launcher", Some(launcher_proc), true, false)?;
        apps::refresh(|| {});
        startmenu::refresh(|| {});
        let cfg = lcfg::current();
        clipboard::sync(&cfg);
        let tabs = build_tabs(&cfg);
        Some(Launcher {
            hwnd,
            visible: false,
            cfg,
            st: LauncherStyle::current().0,
            tabs,
            tab: 0,
            query: String::new(),
            edit: Edit::default(),
            edit_seen: String::new(),
            pending_surrogate: None,
            sel: 0,
            top: 0,
            items: vec![],
            surf: None,
            mon: None,
            s: 1.0,
            caret: true,
            history: apps::load_history(),
            hits: vec![],
            tab_hits: vec![],
            prev_fg: 0,
            fade_since: Instant::now(),
            alpha: 255,
            folder_id: 0,
            status: String::new(),
            npins: 0,
            slots: vec![],
            headers: vec![],
            scroll: 0.0,
            content_h: 0.0,
            data: HashMap::new(),
            ticket: 0,
            images: HashMap::new(),
            clear_armed: false,
        })
    }

    fn kind(&self) -> TabKind {
        self.tabs.get(self.tab).map(|t| t.kind).unwrap_or(TabKind::Apps)
    }

    fn tab_id(&self) -> String {
        self.tabs.get(self.tab).map(|t| t.id.clone()).unwrap_or_default()
    }

    fn tab_index(&self, id: &str) -> Option<usize> {
        let id = id.trim().to_lowercase();
        self.tabs.iter().position(|t| t.id == id || t.title.to_lowercase() == id)
    }

    fn next_ticket(&mut self) -> u64 {
        self.ticket += 1;
        self.ticket
    }

    /// Show / hide. With a tab: open on it; if another tab is open, switch to it.
    pub fn toggle(&mut self, g: &Gfx, icons: &mut Icons, st: &State, tab: Option<&str>) {
        if !self.visible {
            self.show(g, icons, st, tab);
            return;
        }
        match tab.and_then(|t| self.tab_index(t)) {
            Some(i) if i != self.tab => {
                self.query.clear();
                self.set_tab(i, st);
                self.render(g, icons, st);
            }
            _ => self.hide(),
        }
    }

    pub fn show(&mut self, g: &Gfx, icons: &mut Icons, st: &State, tab: Option<&str>) {
        let all = monitors::enumerate();
        let focused = st.monitors.iter().find(|m| m.focused).map(|m| m.device.clone());
        let mon = focused
            .and_then(|d| all.iter().find(|m| m.device == d).cloned())
            .or_else(|| all.first().cloned());
        let Some(mon) = mon else { return };
        self.s = mon.dpi as f32 / 96.0;
        self.mon = Some(mon);
        // the config is re-read only if the file changed
        let cfg = lcfg::current();
        if !Arc::ptr_eq(&cfg, &self.cfg) {
            self.cfg = cfg;
            self.data.clear();
            clipboard::sync(&self.cfg);
        }
        self.tabs = build_tabs(&self.cfg);
        self.st = LauncherStyle::current().0;
        self.query.clear();
        let wanted = tab.and_then(|t| self.tab_index(t));
        if let (Some(t), None) = (tab, wanted) {
            crate::log::warn(format!("launcher: there is no tab \"{t}\", or it is turned off"));
        }
        self.tab = wanted.or_else(|| self.tab_index(&self.cfg.default_tab)).unwrap_or(0);
        self.status.clear();
        self.prev_fg = win::foreground();
        apps::refresh(super::post_wake);
        startmenu::refresh(super::post_wake);
        self.enter_tab();
        self.update_items(st);
        self.visible = true;
        self.caret = true;
        self.alpha = crate::frames::fade_in(self.st.fade_from, self.st.fade_step, 0.0);
        self.fade_since = Instant::now();
        self.render(g, icons, st);
        if self.alpha < 255 {
            crate::frames::start(win::val(self.hwnd));
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
            SetTimer(Some(self.hwnd), T_CARET, 530, None);
        }
        win::focus(win::val(self.hwnd));
    }

    /// The window that was active before gets the focus back if it is on this monitor (a launched
    /// app's window then takes it from the core), otherwise the desktop does: see `hand_back_focus`.
    pub fn hide(&mut self) {
        if !self.visible {
            return;
        }
        self.visible = false;
        // replies from scripts that are still running are no longer needed
        let g = self.next_ticket();
        for d in self.data.values_mut().filter(|d| d.pending) {
            d.ticket = g;
            d.pending = false;
        }
        super::hand_back_focus(self.hwnd, self.prev_fg);
        crate::frames::stop(win::val(self.hwnd));
        unsafe {
            let _ = KillTimer(Some(self.hwnd), T_CARET);
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// The app catalog, Start's pinned apps or a custom tab's source finished loading: recompute.
    pub fn catalog_ready(&mut self, g: &Gfx, icons: &mut Icons, st: &State) {
        let (changed, close) = self.apply_done();
        if close {
            self.hide();
            return;
        }
        if !self.visible {
            return;
        }
        match self.kind() {
            TabKind::Folders | TabKind::Clipboard | TabKind::Emoji => {}
            TabKind::Custom(_) => {
                if changed {
                    self.update_items(st);
                    self.render(g, icons, st);
                }
            }
            kind => {
                let (sel, scroll) = (self.sel, self.scroll);
                self.update_items(st);
                if kind == TabKind::Start {
                    self.sel = sel.min(self.items.len().saturating_sub(1));
                    self.scroll = scroll;
                    self.clamp_scroll();
                }
                self.render(g, icons, st);
            }
        }
    }

    /// Collect results of background sources. Returns (current tab changed, launcher must close).
    fn apply_done(&mut self) -> (bool, bool) {
        let cur = self.tab_id();
        let (mut changed, mut close) = (false, false);
        for d in sources::take() {
            let Some(td) = self.data.get_mut(&d.tab) else { continue };
            if td.ticket != d.ticket {
                continue;
            }
            td.pending = false;
            match d.result {
                Ok(items) if items.is_empty() && d.close_on_empty => {
                    // the script printed nothing after a selection: the job is done
                    td.stack.clear();
                    close |= d.tab == cur && self.visible;
                }
                Ok(items) => {
                    td.items = items;
                    td.loaded = Some(Instant::now());
                    td.error.clear();
                }
                Err(e) => td.error = e,
            }
            changed |= d.tab == cur;
        }
        (changed, close)
    }

    /// The core's reply to a folder search.
    pub fn folders_result(&mut self, g: &Gfx, icons: &mut Icons, st: &State, id: u64, hits: Vec<FolderHit>, status: String) {
        if !self.visible || self.kind() != TabKind::Folders || id != self.folder_id {
            return;
        }
        self.status = status;
        let hist = self.history.lock().unwrap().clone();
        let mut scored: Vec<(i32, Item)> = hits
            .into_iter()
            .map(|h| {
                let (title, sub) = last_component(&h.path);
                let sc = h.score + hist.bonus(&format!("dir:{}", h.path)) * 2;
                (sc, Item::new(title, sub, Kind::Folder(h.path)))
            })
            .collect();
        scored.sort_by_key(|x| std::cmp::Reverse(x.0));
        self.items = scored.into_iter().map(|(_, i)| i).collect();
        self.sel = 0;
        self.top = 0;
        self.render(g, icons, st);
    }

    fn set_tab(&mut self, i: usize, st: &State) {
        if i == self.tab || i >= self.tabs.len() {
            return;
        }
        self.tab = i;
        if self.kind() == TabKind::Start {
            self.query.clear();
            startmenu::refresh(super::post_wake);
        }
        self.enter_tab();
        self.update_items(st);
    }

    fn step_tab(&mut self, d: isize, st: &State) {
        let n = self.tabs.len().max(1) as isize;
        self.set_tab((self.tab as isize + d).rem_euclid(n) as usize, st);
    }

    /// Entering a custom tab: re-read folders (if stale) or run the script again.
    fn enter_tab(&mut self) {
        let TabKind::Custom(src) = self.kind() else { return };
        let id = self.tab_id();
        let Some(cfg) = self.cfg.tab_cfg(&id).cloned() else { return };
        let g = self.next_ticket();
        let td = self.data.entry(id.clone()).or_default();
        match src {
            TabSource::Entries => {}
            TabSource::Dirs => {
                let fresh = td.loaded.is_some_and(|t| t.elapsed().as_secs() < DIRS_TTL);
                if !fresh && !td.pending {
                    td.ticket = g;
                    td.pending = true;
                    sources::spawn_dirs(cfg, id, g);
                }
            }
            TabSource::Script => {
                td.items.clear();
                td.stack.clear();
                td.error.clear();
                td.ticket = g;
                td.pending = true;
                sources::spawn_script(cfg, id, g, None, String::new());
            }
        }
    }

    /// A script row was selected (or custom text entered): run the script again.
    fn script_select(&mut self, sel: sources::Selection) {
        let id = self.tab_id();
        let Some(cfg) = self.cfg.tab_cfg(&id).cloned() else { return };
        let g = self.next_ticket();
        let query = std::mem::take(&mut self.query);
        let td = self.data.entry(id.clone()).or_default();
        let level = std::mem::take(&mut td.items);
        td.stack.push(level);
        td.error.clear();
        td.ticket = g;
        td.pending = true;
        sources::spawn_script(cfg, id, g, Some(sel), query);
    }

    /// Script: Backspace on an empty line goes one level up.
    fn script_back(&mut self) -> bool {
        if self.kind() != TabKind::Custom(TabSource::Script) {
            return false;
        }
        let g = self.next_ticket();
        let Some(td) = self.data.get_mut(&self.tab_id()) else { return false };
        let Some(prev) = td.stack.pop() else { return false };
        td.items = prev;
        td.ticket = g;
        td.pending = false;
        td.error.clear();
        true
    }

    /// A tab prefix at the start of the query in "Apps" ("/" for folders, "p " for projects…).
    fn try_tab_prefix(&mut self, st: &State) -> bool {
        if self.kind() != TabKind::Apps {
            return false;
        }
        let q = self.query.trim_start().to_string();
        let mut keys: Vec<(String, String)> = self
            .cfg
            .prefixes()
            .into_iter()
            .filter_map(|(p, k)| match k {
                PrefixKind::Tab(t) => Some((p.key.trim().to_string(), t)),
                _ => None,
            })
            .collect();
        let bp = &self.cfg.builtin_prefixes;
        for (key, tab) in [(&bp.folders, lcfg::FOLDERS), (&bp.clipboard, lcfg::CLIPBOARD), (&bp.emoji, lcfg::EMOJI)] {
            keys.push((key.trim().to_string(), tab.to_string()));
        }
        for (key, tab) in keys {
            if let Some(rest) = lcfg::strip_key(&q, &key)
                && let Some(i) = self.tab_index(&tab)
                && i != self.tab
            {
                self.query = rest.to_string();
                self.tab = i;
                if self.kind() == TabKind::Start {
                    self.query.clear();
                    startmenu::refresh(super::post_wake);
                }
                self.enter_tab();
                self.update_items(st);
                return true;
            }
        }
        false
    }

    fn update_items(&mut self, st: &State) {
        self.sel = 0;
        self.top = 0;
        self.scroll = 0.0;
        self.clear_armed = false;
        match self.kind() {
            TabKind::Apps => self.items = self.app_items(st),
            TabKind::Folders => self.folder_items(),
            TabKind::Start => self.start_items(),
            TabKind::Clipboard => self.items = self.clip_items(),
            TabKind::Emoji => {
                let hist = self.history.lock().unwrap().clone();
                self.items = emoji::items(&self.cfg.emoji, self.query.trim(), self.cfg.max_results.max(1), |k| hist.bonus(k));
            }
            TabKind::Custom(src) => self.items = self.custom_items(src),
        }
    }

    fn app_items(&self, st: &State) -> Vec<Item> {
        let cfg = self.cfg.clone();
        let src = &cfg.sources;
        let bp = &cfg.builtin_prefixes;
        let q = self.query.trim().to_string();
        let mut out: Vec<(i32, Item)> = vec![];
        let hist = self.history.lock().unwrap().clone();
        let custom = cfg.prefixes().into_iter().find_map(|(p, k)| match k {
            PrefixKind::Tab(_) => None,
            k => lcfg::strip_key(&q, &p.key).map(|rest| (p, k, rest.to_string())),
        });
        if let Some((p, k, rest)) = custom {
            if !rest.is_empty() {
                let (kind, sub) = match k {
                    PrefixKind::Url(u) => (Kind::Web(lcfg::web_url(&u, &rest)), "search"),
                    PrefixKind::Exec(c) => (Kind::Run(lcfg::fill_query(&c, &rest)), "command"),
                    PrefixKind::Tab(_) => unreachable!(),
                };
                let mut it = Item::new(format!("{}: {rest}", p.title()), sub, kind);
                it.icon = p.icon.trim().to_string();
                out.push((1000, it));
            }
        } else if let Some(cmd) = lcfg::strip_key(&q, &bp.run) {
            if !cmd.is_empty() {
                out.push((1000, Item::new(format!("Run: {cmd}"), "command", Kind::Run(cmd.into()))));
            }
        } else if let Some(text) = lcfg::strip_key(&q, &bp.web) {
            if !text.is_empty() {
                out.push((1000, Item::new(format!("Search: {text}"), cfg.web_name.clone(), Kind::Web(lcfg::web_url(&cfg.web_search, text)))));
            }
        } else {
            let calc_q = lcfg::strip_key(&q, &bp.calc).or(src.calc.then_some(q.as_str()));
            if let Some(v) = calc_q.and_then(fuzzy::calc) {
                let r = fuzzy::fmt_num(v);
                out.push((2000, Item::new(format!("= {r}"), "Enter copies the result", Kind::Calc(r))));
            }
            if src.apps {
                for a in apps::list() {
                    if let Some(sc) = fuzzy::score(&q, &a.name) {
                        let b = hist.bonus(&a.id);
                        let sc = if q.is_empty() { b * 10 } else { sc + b };
                        out.push((sc, Item::new(a.name.clone(), "app", Kind::App(a))));
                    }
                }
            }
            if src.entries {
                for e in cfg.entries_for(lcfg::APPS) {
                    let it = Item::entry(&e);
                    if let Some(sc) = it.score(&q) {
                        let b = it.kind.history_key().map(|k| hist.bonus(&k)).unwrap_or(0);
                        out.push((if q.is_empty() { b * 10 } else { sc + b }, it));
                    }
                }
            }
            if !q.is_empty() {
                if src.windows {
                    for ws in &st.workspaces {
                        for w in &ws.windows {
                            let title = win::title(w.hwnd);
                            if title.is_empty() {
                                continue;
                            }
                            let sc = fuzzy::score(&q, &title).max(fuzzy::score(&q, &w.exe));
                            if let Some(sc) = sc {
                                let sub = format!("window · workspace {} · {}", ws.n, w.exe.trim_end_matches(".exe"));
                                out.push((sc + 5, Item::new(title, sub, Kind::Window(w.hwnd))));
                            }
                        }
                    }
                }
                if src.web {
                    let url = lcfg::web_url(&cfg.web_search, &q);
                    out.push((-10_000, Item::new(format!("Search the web: {q}"), cfg.web_name.clone(), Kind::Web(url))));
                }
            }
        }
        // stable sort: by score, ties by name
        out.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.title.to_lowercase().cmp(&b.1.title.to_lowercase())));
        out.truncate(cfg.max_results.max(1));
        out.into_iter().map(|(_, i)| i).collect()
    }

    fn folder_items(&mut self) {
        let q = self.query.trim().to_string();
        if !q.is_empty() {
            // results will come from the core (folders_result); keep the previous ones until then
            self.folder_id += 1;
            super::send(&Request::FindFolders { id: self.folder_id, query: q });
            return;
        }
        // no query: recently opened and the main folders
        let hist = self.history.lock().unwrap().clone();
        let mut recent: Vec<(i32, String)> = hist
            .runs
            .keys()
            .filter_map(|k| k.strip_prefix("dir:"))
            .filter(|p| std::path::Path::new(p).is_dir())
            .map(|p| (hist.bonus(&format!("dir:{p}")), p.to_string()))
            .collect();
        recent.sort_by_key(|x| std::cmp::Reverse(x.0));
        let mut paths: Vec<String> = recent.into_iter().map(|(_, p)| p).take(12).collect();
        if let Ok(home) = std::env::var("USERPROFILE") {
            for sub in ["Desktop", "Downloads", "Documents", ""] {
                let p = if sub.is_empty() { home.clone() } else { format!("{home}\\{sub}") };
                if std::path::Path::new(&p).is_dir() && !paths.iter().any(|x| x.eq_ignore_ascii_case(&p)) {
                    paths.push(p);
                }
            }
        }
        self.items = paths
            .into_iter()
            .map(|p| {
                let (title, sub) = last_component(&p);
                Item::new(title, sub, Kind::Folder(p))
            })
            .collect();
    }

    fn custom_items(&self, src: TabSource) -> Vec<Item> {
        let id = self.tab_id();
        let mut base: Vec<Item> = self.data.get(&id).map(|d| d.items.clone()).unwrap_or_default();
        if src != TabSource::Script {
            base.extend(self.cfg.entries_for(&id).iter().map(Item::entry));
        }
        let hist = self.history.lock().unwrap().clone();
        let mut out = rank(self.query.trim(), base, &hist, src == TabSource::Script);
        if !self.query.trim().is_empty() {
            out.truncate(self.cfg.max_results.max(1));
        }
        out
    }

    /// The clipboard history, newest first. The query is looked for in the whole text; what matches
    /// only loosely, by the title, comes after.
    fn clip_items(&self) -> Vec<Item> {
        let q = self.query.trim();
        let item = |c: Clip| Item::new(c.title(), c.sub(), Kind::Clip(Box::new(c)));
        if q.is_empty() {
            let mut out: Vec<Item> = clipboard::list().into_iter().map(item).collect();
            if !out.is_empty() {
                out.push(Item::new(CLEAR_HISTORY, "what is on the clipboard now stays there", Kind::ClipClear));
            }
            return out;
        }
        let mut words = vec![q.to_lowercase()];
        words.extend(fuzzy::variants(q));
        let (exact, rest): (Vec<Clip>, Vec<Clip>) = clipboard::list().into_iter().partition(|c| words.iter().any(|w| c.contains(w)));
        let loose = rest.into_iter().filter(|c| fuzzy::score(q, &c.title()).is_some());
        exact.into_iter().chain(loose).take(self.cfg.max_results.max(1)).map(item).collect()
    }

    fn start_items(&mut self) {
        let pins = startmenu::pins();
        self.npins = pins.len();
        let mut items: Vec<Item> = pins.into_iter().map(|p| Item::new(p.name.clone(), "", Kind::Pin(p))).collect();
        let mut all = apps::list();
        all.sort_by_key(|a| a.name.to_lowercase());
        items.extend(all.into_iter().map(|a| Item::new(a.name.clone(), "", Kind::App(a))));
        self.items = items;
        // layout: a grid of pinned apps, then an alphabetical list with letter headers
        let (width, cols, cell, srow) = (self.st.width, self.st.start_columns, self.st.start_cell_height, self.st.start_row_height);
        let cw = (width - 28.0) / cols as f32;
        let mut slots = vec![];
        let mut headers = vec![];
        let mut y = 0.0;
        if self.npins > 0 {
            headers.push((y, SHEAD, "PINNED".to_string()));
            y += SHEAD;
            for i in 0..self.npins {
                let (r, c) = (i / cols, i % cols);
                slots.push(Slot { x: 14.0 + c as f32 * cw, y: y + r as f32 * cell, w: cw, h: cell });
            }
            y += self.npins.div_ceil(cols) as f32 * cell + 8.0;
        }
        headers.push((y, SHEAD, "ALL APPS".to_string()));
        y += SHEAD;
        let mut prev = String::new();
        for it in &self.items[self.npins..] {
            let l = letter_of(&it.title);
            if l != prev {
                headers.push((y, LETTER, l.clone()));
                y += LETTER;
                prev = l;
            }
            slots.push(Slot { x: 10.0, y, w: width - 20.0, h: srow });
            y += srow;
        }
        self.slots = slots;
        self.headers = headers;
        self.content_h = y + 8.0;
    }

    /// The item's path / text for "copy", "exec:…" etc.
    fn path_of(it: &Item) -> String {
        match &it.kind {
            Kind::App(a) => a.target(),
            Kind::Pin(p) => p.target.clone(),
            Kind::Window(h) => super::icons::process_path(*h).unwrap_or_default(),
            Kind::Calc(s) | Kind::Run(s) | Kind::Web(s) | Kind::Folder(s) | Kind::File(s) => s.clone(),
            Kind::Entry(e) => lcfg::expand(&e.exec),
            Kind::Script { data, .. } => if data.is_empty() { it.title.clone() } else { data.clone() },
            Kind::Clip(c) => c.text(),
            Kind::ClipClear => String::new(),
            Kind::Emoji(t) => t.clone(),
        }
    }

    /// The folder to open a terminal in / to reveal.
    fn dir_of(it: &Item) -> Option<String> {
        let p = match &it.kind {
            Kind::Folder(p) => return Some(p.clone()),
            Kind::File(p) => p.clone(),
            Kind::Entry(e) => lcfg::expand(&e.exec),
            _ => return None,
        };
        let path = std::path::Path::new(&p);
        if path.is_dir() {
            Some(p)
        } else if path.is_file() {
            path.parent().map(|d| d.to_string_lossy().to_string())
        } else {
            None
        }
    }

    /// What "copy" and "paste" work with: a name for apps and windows, otherwise the path or the text.
    fn content_of(it: &Item) -> What {
        match &it.kind {
            Kind::Clip(c) => What::Clip((**c).clone()),
            Kind::App(_) | Kind::Pin(_) | Kind::Window(_) => What::Text(it.title.clone()),
            _ => What::Text(Self::path_of(it)),
        }
    }

    /// Put the item into the window that was active before the launcher.
    fn paste(&mut self, it: &Item) {
        let target = self.prev_fg;
        self.hide();
        match &it.kind {
            Kind::Emoji(t) if !self.cfg.emoji.insert.trim().eq_ignore_ascii_case("paste") => clipboard::type_text(t.clone(), target),
            _ => {
                let keys = super::modules::keys(&self.cfg.clipboard.paste_keys).unwrap_or_else(|| vec![VK_CONTROL, VK_V]);
                clipboard::paste(Self::content_of(it), target, keys);
            }
        }
    }

    /// "Clear history" asks once more: the first Enter only changes the row.
    fn clear_history(&mut self, st: &State) {
        if self.clear_armed {
            clipboard::clear();
            self.update_items(st);
        } else {
            self.clear_armed = true;
            let n = self.items.len() - 1;
            if let Some(it) = self.items.last_mut() {
                it.title = format!("Press Enter again to forget {n} {}", if n == 1 { "entry" } else { "entries" });
            }
        }
    }

    /// Forget one entry; the selection stays where it was.
    fn forget(&mut self, id: u64, st: &State) {
        let (sel, top) = (self.sel, self.top);
        clipboard::forget(id);
        self.update_items(st);
        self.sel = sel.min(self.items.len().saturating_sub(1));
        self.top = top.min(self.sel);
    }

    /// Open / run the item (the "open" action and the fallback for others).
    fn open(&mut self, it: &Item, admin: bool) {
        match &it.kind {
            Kind::App(a) => {
                self.hide();
                super::run_target(&a.target(), admin);
            }
            Kind::Pin(p) => {
                self.hide();
                super::run_file(&p.target, "", admin);
            }
            Kind::Window(h) => {
                self.hide();
                super::send(&Request::Focus { hwnd: *h });
            }
            Kind::Calc(r) => {
                set_clipboard(r);
                self.hide();
            }
            Kind::Run(cmd) => {
                self.hide();
                super::run_target(cmd, admin);
            }
            Kind::Web(url) => {
                self.hide();
                super::run_target(url, false);
            }
            Kind::Folder(p) | Kind::File(p) => {
                self.hide();
                super::run_file(p, "", admin);
            }
            Kind::Entry(e) => {
                self.hide();
                run_entry(e, admin || e.admin);
            }
            Kind::Script { data, exec } => {
                if exec.trim().is_empty() {
                    self.script_select(sources::Selection { text: it.title.clone(), data: data.clone(), retv: 1 });
                } else {
                    self.hide();
                    super::run_target(exec, admin);
                }
            }
            Kind::Clip(_) | Kind::Emoji(_) => self.paste(it),
            Kind::ClipClear => {}
        }
    }

    fn activate(&mut self, idx: usize, ctrl: bool, shift: bool, st: &State) {
        let Some(it) = self.items.get(idx).cloned() else {
            // script with no matches: Enter sends the typed text (like rofi)
            if self.kind() == TabKind::Custom(TabSource::Script) && !self.query.trim().is_empty() {
                let text = self.query.trim().to_string();
                self.script_select(sources::Selection { text, data: String::new(), retv: 2 });
            }
            return;
        };
        if matches!(it.kind, Kind::ClipClear) {
            self.clear_history(st);
            return;
        }
        let action = self.cfg.action_in(&self.tab_id(), it.kind.name(), Combo::of(ctrl, shift));
        if action != Action::Nothing
            && let Some(k) = it.kind.history_key()
        {
            self.history.lock().unwrap().record(&k);
        }
        match action {
            Action::Open => self.open(&it, false),
            Action::Admin => self.open(&it, true),
            Action::Nothing => {}
            Action::Copy => {
                clipboard::copy(Self::content_of(&it));
                self.hide();
            }
            Action::Paste => self.paste(&it),
            Action::Forget => {
                if let Kind::Clip(c) = &it.kind {
                    self.forget(c.id, st);
                }
            }
            Action::Terminal => match Self::dir_of(&it) {
                Some(dir) => {
                    self.hide();
                    // a quoted root `D:\` would escape the closing quote, so use `D:\.`
                    let dir = if dir.ends_with('\\') { format!("{dir}.") } else { dir };
                    super::run_file("wt.exe", &format!("-d \"{dir}\""), false);
                }
                None => self.open(&it, false),
            },
            Action::Reveal => match &it.kind {
                Kind::Folder(p) | Kind::File(p) => {
                    self.hide();
                    super::run_file("explorer.exe", &format!("/select,\"{}\"", p.trim_end_matches('\\')), false);
                }
                _ => match Self::dir_of(&it) {
                    Some(d) => {
                        self.hide();
                        super::run_file(&d, "", false);
                    }
                    None => self.open(&it, false),
                },
            },
            Action::Exec(t) => {
                let data = if let Kind::Script { data, .. } = &it.kind { data.clone() } else { String::new() };
                // Titles (any program or web page sets its window title), script data and the query
                // must not end a quoted argument: `"` and `%` (expanded by cmd) are dropped from them.
                // The same goes for a copied text, which must also stay one line.
                let clean = |s: &str| s.replace(['"', '%'], "");
                let path = match &it.kind {
                    Kind::Clip(c) if !matches!(c.data, Data::Files(_)) => clean(&c.text()).replace(['\r', '\n', '\0'], " "),
                    _ => Self::path_of(&it),
                };
                let cmd = t
                    .replace("{path}", &path)
                    .replace("{name}", &clean(&it.title))
                    .replace("{q}", &clean(self.query.trim()))
                    .replace("{data}", &clean(&data));
                self.hide();
                super::run_target(&cmd, false);
            }
        }
    }

    fn move_sel(&mut self, d: isize) {
        if self.items.is_empty() {
            return;
        }
        if std::mem::take(&mut self.clear_armed)
            && let Some(it) = self.items.last_mut()
        {
            it.title = CLEAR_HISTORY.into();
        }
        let n = self.items.len() as isize;
        self.sel = (self.sel as isize + d).rem_euclid(n) as usize;
        self.follow_sel();
    }

    fn follow_sel(&mut self) {
        if self.kind() == TabKind::Start {
            let Some(sl) = self.slots.get(self.sel).copied() else { return };
            let body = self.st.start_height;
            // the header above a section's first item must be visible too
            let top = if self.sel == 0 || self.sel == self.npins { sl.y - SHEAD - LETTER } else { sl.y - 4.0 };
            if top < self.scroll {
                self.scroll = top.max(0.0);
            } else if sl.y + sl.h > self.scroll + body - 8.0 {
                self.scroll = sl.y + sl.h - body + 8.0;
            }
            self.clamp_scroll();
            return;
        }
        let rows = self.st.rows;
        if self.sel < self.top {
            self.top = self.sel;
        } else if self.sel >= self.top + rows {
            self.top = self.sel + 1 - rows;
        }
    }

    fn clamp_scroll(&mut self) {
        self.scroll = self.scroll.clamp(0.0, (self.content_h - self.st.start_height).max(0.0));
    }

    /// Arrow keys in the Start tab: by rows and columns in the grid, one by one in the list.
    fn start_nav(&mut self, vk: VIRTUAL_KEY) {
        let (n, np, cols) = (self.items.len(), self.npins, self.st.start_columns);
        if n == 0 {
            return;
        }
        let s = self.sel;
        self.sel = match vk {
            VK_LEFT => s.saturating_sub(1),
            VK_RIGHT => (s + 1).min(n - 1),
            VK_DOWN if s < np => {
                if s + cols < np {
                    s + cols
                } else {
                    np.min(n - 1)
                }
            }
            VK_UP if s < np => s.checked_sub(cols).unwrap_or(s),
            // from the list's first app to the start of the grid's last row
            VK_UP if s == np && np > 0 => (np - 1) / cols * cols,
            VK_DOWN => (s + 1).min(n - 1),
            VK_UP => s.saturating_sub(1),
            _ => s,
        };
        self.follow_sel();
    }

    /// Typing in the Start tab searches apps (if the "Apps" tab exists).
    fn leave_start(&mut self) -> bool {
        match self.tab_index(lcfg::APPS) {
            Some(i) => {
                self.tab = i;
                true
            }
            None => false,
        }
    }

    /// The query changed not from the keyboard (clearing, a prefix, a tab switch): caret to the end.
    fn sync_edit(&mut self) {
        if self.query != self.edit_seen {
            self.edit.reset(&self.query);
            self.edit_seen = self.query.clone();
        }
    }

    pub fn on_message(&mut self, g: &Gfx, icons: &mut Icons, st: &State, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
        let ctrl = unsafe { GetKeyState(VK_CONTROL.0 as i32) } < 0;
        let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
        let start = self.kind() == TabKind::Start;
        match m {
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = VIRTUAL_KEY(wp.0 as u16);
                let rows = self.st.rows as isize;
                self.sync_edit();
                let edit_key = matches!(vk, VK_LEFT | VK_RIGHT | VK_HOME | VK_END | VK_DELETE)
                    || (ctrl && matches!(vk, VK_A | VK_C | VK_X | VK_V | VK_INSERT));
                match vk {
                    VK_ESCAPE => self.hide(),
                    VK_RETURN => self.activate(self.sel, ctrl, shift, st),
                    VK_TAB if ctrl => self.step_tab(if shift { -1 } else { 1 }, st),
                    VK_1 | VK_2 | VK_3 | VK_4 | VK_5 | VK_6 | VK_7 | VK_8 | VK_9 if ctrl => {
                        self.set_tab((vk.0 - VK_1.0) as usize, st);
                    }
                    VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN if start => self.start_nav(vk),
                    VK_V if ctrl && start => {
                        // pasting in the Start tab searches apps
                        if let Some(t) = get_clipboard() {
                            if !self.leave_start() {
                                return Some(LRESULT(0));
                            }
                            self.edit.insert(&mut self.query, t.lines().next().unwrap_or(""));
                            self.edit_seen = self.query.clone();
                            if !self.try_tab_prefix(st) {
                                self.update_items(st);
                            }
                        }
                    }
                    _ if edit_key && !start => {
                        match self.edit.key(&mut self.query, vk, ctrl, shift, get_clipboard, set_clipboard) {
                            textedit::Outcome::Changed => {
                                self.edit_seen = self.query.clone();
                                if !self.try_tab_prefix(st) {
                                    self.update_items(st);
                                }
                            }
                            textedit::Outcome::Moved => {}
                            textedit::Outcome::Ignored => return Some(LRESULT(0)),
                        }
                    }
                    VK_DOWN => self.move_sel(1),
                    VK_UP => self.move_sel(-1),
                    VK_TAB => self.move_sel(if shift { -1 } else { 1 }),
                    VK_NEXT => self.move_sel(rows),
                    VK_PRIOR => self.move_sel(-rows),
                    VK_J if ctrl => self.move_sel(1),
                    VK_K if ctrl => self.move_sel(-1),
                    VK_N if ctrl => self.move_sel(1),
                    VK_P if ctrl => self.move_sel(-1),
                    VK_U if ctrl => {
                        self.query.clear();
                        self.update_items(st);
                    }
                    _ => return Some(LRESULT(0)),
                }
                if self.visible {
                    self.caret = true;
                    self.render(g, icons, st);
                }
                Some(LRESULT(0))
            }
            WM_CHAR => {
                let c = wp.0 as u16;
                // Tab, Enter and Ctrl+letters are not query characters
                if c < 0x20 && c != 0x08 {
                    return Some(LRESULT(0));
                }
                if start {
                    if c == 0x08 || c == 0x7f {
                        return Some(LRESULT(0));
                    }
                    // typing in the Start tab searches apps
                    if !self.leave_start() {
                        return Some(LRESULT(0));
                    }
                }
                self.sync_edit();
                match c {
                    0x08 if self.query.is_empty() && self.script_back() => {}
                    0x08 => {
                        self.edit.backspace(&mut self.query, false);
                    }
                    // Ctrl+Backspace deletes a word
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
                self.edit_seen = self.query.clone();
                // "/" jumps straight to folder search, "p " to the tab with that prefix
                if !self.try_tab_prefix(st) {
                    self.update_items(st);
                }
                self.caret = true;
                self.render(g, icons, st);
                Some(LRESULT(0))
            }
            crate::frames::WM_FRAME => {
                let h = win::val(self.hwnd);
                crate::frames::handled(h);
                let ms = self.fade_since.elapsed().as_secs_f32() * 1000.0;
                self.alpha = crate::frames::fade_in(self.st.fade_from, self.st.fade_step, ms);
                if self.alpha == 255 || !self.visible {
                    crate::frames::stop(h);
                }
                self.render(g, icons, st);
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == T_CARET => {
                self.caret = !self.caret;
                self.render(g, icons, st);
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xffff) as u32 == WA_INACTIVE && self.visible {
                    self.hide();
                }
                Some(LRESULT(0))
            }
            WM_LBUTTONDOWN => {
                let x = (lp.0 & 0xffff) as i16 as f32;
                let y = ((lp.0 >> 16) & 0xffff) as i16 as f32;
                if let Some((_, t)) = self.tab_hits.iter().find(|(r, _)| r.contains(x, y)).copied() {
                    self.set_tab(t, st);
                    self.render(g, icons, st);
                } else if let Some((_, i)) = self.hits.iter().find(|(r, _)| r.contains(x, y)).copied() {
                    self.sel = i;
                    self.activate(i, ctrl, shift, st);
                    if self.visible {
                        self.render(g, icons, st);
                    }
                }
                Some(LRESULT(0))
            }
            WM_MOUSEWHEEL => {
                let d = ((wp.0 >> 16) & 0xffff) as i16;
                if start {
                    let step = self.st.start_row_height * 3.0;
                    self.scroll += if d > 0 { -step } else { step };
                    self.clamp_scroll();
                } else {
                    self.move_sel(if d > 0 { -1 } else { 1 });
                }
                self.render(g, icons, st);
                Some(LRESULT(0))
            }
            _ => None,
        }
    }

    /// Icon from a custom spec (path to an exe / ico / png…), cached.
    fn custom_icon(&mut self, g: &Gfx, icons: &mut Icons, spec: &str, size: i32) -> Option<IWICBitmapSource> {
        let path = lcfg::expand(spec);
        if style::is_image(&path) {
            let key = (path.to_lowercase(), size);
            if let Some(v) = self.images.get(&key) {
                return v.clone();
            }
            let v = style::load_image(g, &path, size.max(1) as u32);
            self.images.insert(key, v.clone());
            return v;
        }
        icons.for_path(g, &path, size)
    }

    /// Icon of a list item.
    fn icon_for(&mut self, g: &Gfx, icons: &mut Icons, it: &Item, size: i32) -> Option<IWICBitmapSource> {
        if !it.icon.is_empty() {
            return if lcfg::path_like(&it.icon) { self.custom_icon(g, icons, &it.icon, size) } else { None };
        }
        match &it.kind {
            Kind::App(a) => icons.for_path(g, &a.target(), size),
            Kind::Pin(p) => icons.for_path(g, &p.target, size),
            Kind::Window(hw) => icons.for_window(g, *hw, size),
            Kind::File(p) => icons.for_path(g, p, size),
            Kind::Clip(c) => match &c.data {
                Data::Picture(p) => clipboard::thumb_icon(g, p),
                Data::Files(f) => icons.for_path(g, &f.first()?.to_string_lossy(), size),
                Data::Text(_) => None,
            },
            Kind::Entry(e) => {
                let exec = lcfg::expand(&e.exec);
                if exec.starts_with("shell:") || (lcfg::path_like(&exec) && !exec.contains("://")) {
                    icons.for_path(g, &exec, size)
                } else {
                    None
                }
            }
            _ => None,
        }
    }

    /// Glyph used when there is no icon: (glyph, kind for the color).
    fn glyph_for(it: &Item) -> (&str, &'static str) {
        let kind = it.kind.name();
        if !it.icon.is_empty() && !lcfg::path_like(&it.icon) {
            return (it.icon.as_str(), kind);
        }
        let g = match &it.kind {
            Kind::Calc(_) => "\u{E8EF}",
            Kind::Run(_) => "\u{E756}",
            Kind::Web(_) => "\u{E721}",
            Kind::Folder(_) => "\u{E8B7}",
            Kind::File(_) => "\u{E8A5}",
            Kind::Entry(e) if e.exec.contains("://") => "\u{E774}",
            Kind::Entry(_) => "\u{E756}",
            Kind::Script { .. } => "\u{E76C}",
            Kind::Clip(_) => "\u{E8D2}",
            Kind::ClipClear => "\u{E74D}",
            _ => return ("\u{E737}", "app"),
        };
        (g, kind)
    }

    /// Visible items with their rectangles (physical px) and icons.
    fn visible_items(&mut self, g: &Gfx, icons: &mut Icons, lk: &Look) -> Vec<Vis> {
        let s = self.s;
        let px = |v: f32| v * s;
        let body_y = lk.body_y();
        let mut out = vec![];
        if self.kind() == TabKind::Start {
            let body = lk.start_body;
            for i in 0..self.items.len().min(self.slots.len()) {
                let sl = self.slots[i];
                if sl.y + sl.h < self.scroll || sl.y > self.scroll + body {
                    continue;
                }
                let it = self.items[i].clone();
                let r = RectF::new(px(sl.x), px(body_y + sl.y - self.scroll), px(sl.w), px(sl.h));
                let isz = px(if i < self.npins { lk.start_icon } else { lk.start_list_icon }).round() as i32;
                let ic = self.icon_for(g, icons, &it, isz);
                out.push((i, it, ic, r));
            }
        } else {
            let isz = px(lk.icon).round() as i32;
            let shown: Vec<(usize, Item)> = self.items.iter().enumerate().skip(self.top).take(lk.rows).map(|(i, it)| (i, it.clone())).collect();
            for (row, (i, it)) in shown.into_iter().enumerate() {
                let r = style::row_rect(lk, row);
                let ic = if lk.show_icons { self.icon_for(g, icons, &it, isz) } else { None };
                out.push((i, it, ic, r));
            }
        }
        out
    }

    /// Status message of the current tab (indexing, loading, script error).
    fn status_text(&self) -> String {
        if let TabKind::Custom(_) = self.kind()
            && let Some(td) = self.data.get(&self.tab_id())
        {
            if !td.error.is_empty() {
                return td.error.clone();
            }
            if td.pending {
                return "loading…".into();
            }
            return String::new();
        }
        match self.kind() {
            TabKind::Clipboard if self.query.trim().is_empty() => return "nothing copied yet (the history starts with Tessel)".into(),
            TabKind::Clipboard | TabKind::Emoji => return String::new(),
            _ => {}
        }
        self.status.clone()
    }

    fn placeholder(&self) -> String {
        let t = &self.tabs[self.tab.min(self.tabs.len() - 1)];
        if !t.placeholder.is_empty() {
            return t.placeholder.clone();
        }
        match t.kind {
            TabKind::Apps => "app, window, = expression, > command, ? search, / folders",
            TabKind::Folders => "folder name (several words work: tessel src)",
            TabKind::Start => "start typing to search apps",
            TabKind::Clipboard => "search in what you copied",
            TabKind::Emoji => "emoji name: fire, lol, thumbs up",
            TabKind::Custom(TabSource::Script) => "filter; Enter with no matches sends your text",
            TabKind::Custom(_) => "search",
        }
        .to_string()
    }

    fn footer(&self) -> String {
        let t = &self.tabs[self.tab.min(self.tabs.len() - 1)];
        if !t.footer.is_empty() {
            return t.footer.clone();
        }
        match t.kind {
            TabKind::Apps => "↑↓  select     ↵  run     Ctrl+Shift+↵  as admin     Ctrl+Tab  tab     Esc",
            TabKind::Folders => "↵  open     Ctrl+↵  terminal here     Shift+↵  copy path     Ctrl+Tab  tab     Esc",
            TabKind::Start => "←→↑↓  select     ↵  run     type to search     Ctrl+Tab  tab     Esc",
            TabKind::Clipboard => "↵  paste     Shift+↵  copy     Ctrl+Shift+↵  forget     Ctrl+Tab  tab     Esc",
            TabKind::Emoji => "↵  insert     Shift+↵  copy     Ctrl+Tab  tab     Esc",
            TabKind::Custom(TabSource::Dirs) => "↵  open     Ctrl+↵  terminal / in Explorer     Shift+↵  copy path     Ctrl+Tab  tab     Esc",
            TabKind::Custom(TabSource::Script) => "↑↓  select     ↵  choose     Backspace  back     Ctrl+Tab  tab     Esc",
            TabKind::Custom(TabSource::Entries) => "↑↓  select     ↵  run     Ctrl+Tab  tab     Esc",
        }
        .to_string()
    }

    fn prompt(&self) -> String {
        let t = &self.tabs[self.tab.min(self.tabs.len() - 1)];
        if !t.prompt.is_empty() {
            return t.prompt.clone();
        }
        if let Some(p) = self.st.prompts.get(&t.id) {
            return p.clone();
        }
        if t.kind == TabKind::Folders { "/".into() } else { self.st.prompt.clone() }
    }

    fn render(&mut self, g: &Gfx, icons: &mut Icons, _st: &State) {
        let Some(mon) = self.mon.clone() else { return };
        if self.tabs.is_empty() {
            return;
        }
        // the style is read from the theme every time, so a theme change shows up immediately
        let (st, th) = LauncherStyle::current();
        self.st = st;
        let lk = Look::new(&self.st, &th, self.s);
        let s = self.s;
        let px = |v: f32| v * s;
        let start = self.kind() == TabKind::Start;
        let body = if start { lk.start_body } else { lk.rows as f32 * lk.row };
        let (w, h) = lk.window_size(body);
        if self.surf.as_ref().map(|x| (x.w, x.h)) != Some((w, h)) {
            self.surf = Surface::new(g, w, h);
        }
        let Some(surf) = self.surf.take() else { return };
        let x = mon.rect.x + (mon.rect.w - w) / 2;
        let y = mon.rect.y + (mon.rect.h as f32 * if start { self.st.start_top } else { self.st.top }) as i32;
        let body_y = lk.body_y();
        let visible = self.visible_items(g, icons, &lk);
        let headers: Vec<(f32, f32, String)> =
            self.headers.iter().filter(|(hy, hh, _)| start && hy + hh >= self.scroll && *hy <= self.scroll + body).cloned().collect();
        let mut hits = vec![];
        let mut tab_rects = vec![];
        self.sync_edit();
        let (query, sel, caret, scroll, npins) = (self.query.clone(), self.sel, self.caret, self.scroll, self.npins);
        let (cursor, selection) = (self.edit.cur, self.edit.selection());
        let counter = format!("{}", self.items.len());
        let status = self.status_text();
        let custom = matches!(self.kind(), TabKind::Custom(_));
        let panel_h = if start { body } else { self.items.len().clamp(1, lk.rows) as f32 * lk.row };
        let content_h = self.content_h;
        let tabs: Vec<(String, String, bool)> = self.tabs.iter().enumerate().map(|(i, t)| (t.title.clone(), t.glyph.clone(), i == self.tab)).collect();
        let (prompt, placeholder) = (self.prompt(), self.placeholder());
        let status_foot = (self.kind() == TabKind::Folders || custom) && !status.is_empty() && !visible.is_empty();
        let footer = if status_foot { status.clone() } else { self.footer() };
        let glyphs: Vec<(String, gfx::Color)> = visible
            .iter()
            .map(|(_, it, _, _)| {
                let (gl, kind) = Self::glyph_for(it);
                (gl.to_string(), lk.glyph_color(kind))
            })
            .collect();
        surf.present_alpha(g, self.hwnd, x, y, self.alpha, |c| {
            let wf = w as f32;
            let chrome = Chrome {
                prompt: &prompt,
                query: &query,
                placeholder: &placeholder,
                caret: caret && !start,
                cursor,
                selection: if start { None } else { selection },
                counter: &counter,
                tabs: &tabs,
                tabs_hint: "Ctrl+Tab",
                footer: &footer,
                footer_status: status_foot,
            };
            tab_rects = style::draw_chrome(c, &lk, wf, panel_h, &chrome);
            c.push_clip(RectF::new(0.0, px(body_y), wf, px(panel_h)));
            if visible.is_empty() {
                let msg = if !status.is_empty() {
                    status.as_str()
                } else if start {
                    "pinned apps are still loading…"
                } else {
                    "nothing found"
                };
                style::draw_empty(c, &lk, wf, msg);
            }
            if start {
                for (hy, hh, text) in &headers {
                    let r = RectF::new(px(18.0), px(body_y + hy - scroll), wf - px(36.0), px(*hh));
                    if text.chars().count() == 1 {
                        c.text(text, &lk.f_start_letter, r, Paint::Solid(lk.accent), Align::Left);
                    } else {
                        c.text(text, &lk.f_start_header, r, Paint::Solid(lk.dim), Align::Left);
                        c.line(r.x + px(110.0), r.y + r.h / 2.0, r.right(), r.y + r.h / 2.0, px(1.0), lk.sep);
                    }
                }
                let (pin_icon, list_icon) = (px(lk.start_icon), px(lk.start_list_icon));
                for (i, it, ic, r) in &visible {
                    let on = *i == sel;
                    if *i < npins {
                        let cell = r.inset(px(4.0), px(3.0));
                        if on {
                            c.fill(cell, style::paint(&lk.start_sel, true));
                            c.stroke_round(cell, px(2.0), px(1.0), Paint::Solid(lk.start_sel_border));
                        }
                        let ib = RectF::new(cell.x + (cell.w - pin_icon) / 2.0, cell.y + px(10.0), pin_icon, pin_icon);
                        match ic {
                            Some(img) => c.image(img, ib, 1.0),
                            None => c.text("\u{E737}", &lk.f_glyph, ib, Paint::Solid(lk.dim), Align::Center),
                        }
                        let nr = RectF::new(cell.x + px(4.0), ib.bottom() + px(8.0), cell.w - px(8.0), px(18.0));
                        c.text(&it.title, &lk.f_start_name, nr, Paint::Solid(if on { lk.text_sel } else { lk.text }), Align::Center);
                    } else {
                        if on {
                            c.fill(*r, style::paint(&lk.selection, false));
                            c.fill(RectF::new(r.x, r.y, px(lk.bar_w), r.h), Paint::Solid(lk.bar));
                        }
                        let ib = RectF::new(r.x + px(14.0), r.y + (r.h - list_icon) / 2.0, list_icon, list_icon);
                        if let Some(img) = ic {
                            c.image(img, ib, 1.0);
                        }
                        let tx = ib.right() + px(12.0);
                        c.text(&it.title, &lk.f_start_item, RectF::new(tx, r.y, r.right() - tx - px(12.0), r.h), Paint::Solid(if on { lk.text_sel } else { lk.text }), Align::Left);
                    }
                    hits.push((*r, *i));
                }
                // scrollbar
                if content_h > body {
                    let track = px(panel_h);
                    let thumb = (track * body / content_h).max(px(24.0));
                    let ty = px(body_y) + (track - thumb) * scroll / (content_h - body);
                    c.fill(RectF::new(wf - px(5.0), ty, px(2.0), thumb), Paint::Solid(lk.start_scroll));
                }
            } else {
                for ((i, it, ic, r), (gl, gc)) in visible.iter().zip(&glyphs) {
                    let row = RowView { title: &it.title, sub: &it.sub, icon: ic.as_ref(), glyph: Some((gl.as_str(), *gc)), emoji: matches!(it.kind, Kind::Emoji(_)), selected: *i == sel };
                    style::draw_row(c, &lk, *r, &row);
                    hits.push((*r, *i));
                }
            }
            c.pop_clip();
        });
        self.surf = Some(surf);
        self.hits = hits;
        self.tab_hits = tab_rects.into_iter().enumerate().map(|(i, r)| (r, i)).collect();
    }
}

pub fn set_clipboard(text: &str) {
    let data: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        if OpenClipboard(None).is_err() {
            return;
        }
        let _ = EmptyClipboard();
        if let Ok(mem) = GlobalAlloc(GMEM_MOVEABLE, data.len() * 2) {
            let p = GlobalLock(mem) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(data.as_ptr(), p, data.len());
                let _ = GlobalUnlock(mem);
                let _ = SetClipboardData(13, Some(HANDLE(mem.0)));
            }
        }
        let _ = CloseClipboard();
    }
}

pub(crate) fn get_clipboard() -> Option<String> {
    unsafe {
        OpenClipboard(None).ok()?;
        let r = (|| {
            let h = GetClipboardData(13).ok()?;
            let p = GlobalLock(HGLOBAL(h.0)) as *const u16;
            if p.is_null() {
                return None;
            }
            // another program owns this memory: never read past its end, even without a final 0
            let max = GlobalSize(HGLOBAL(h.0)) / 2;
            let mut n = 0;
            while n < max && *p.add(n) != 0 {
                n += 1;
            }
            let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, n));
            let _ = GlobalUnlock(HGLOBAL(h.0));
            Some(s)
        })();
        let _ = CloseClipboard();
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url() {
        assert_eq!(lcfg::url_encode("a b&c"), "a+b%26c");
        assert_eq!(lcfg::url_encode("тест"), "%D1%82%D0%B5%D1%81%D1%82");
    }

    #[test]
    fn tabs_from_config() {
        let t = build_tabs(&LauncherCfg::default());
        let ids: Vec<&str> = t.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, vec!["apps", "folders", "start", "clipboard", "emoji"]);
        assert_eq!((t[0].title.as_str(), t[0].glyph.as_str()), ("Apps", "\u{E71D}"));
        let cfg: LauncherCfg = toml::from_str(
            "tabs = [\"projects\", \"apps\"]\n[[tab]]\nname = \"Projects\"\ndirs = [\"C:\\\\\"]\n[[tab]]\nname = \"apps\"\ntitle = \"Apps\"\nicon = \"A\"",
        )
        .unwrap();
        let t = build_tabs(&cfg);
        assert_eq!(t.len(), 2);
        assert_eq!((t[0].id.as_str(), t[0].title.as_str(), t[0].kind), ("projects", "Projects", TabKind::Custom(TabSource::Dirs)));
        assert_eq!((t[1].title.as_str(), t[1].glyph.as_str(), t[1].kind), ("Apps", "A", TabKind::Apps));
    }

    #[test]
    fn ranking_uses_keywords_and_keeps_script_order() {
        let e = EntryCfg { name: "Tessel repo".into(), exec: "D:\\x".into(), keywords: vec!["wm".into()], ..Default::default() };
        let items = vec![Item::new("zeta", "", Kind::Run("z".into())), Item::entry(&e), Item::new("alpha", "", Kind::Run("a".into()))];
        let h = History::default();
        let r = rank("", items.clone(), &h, true);
        assert_eq!(r[0].title, "zeta");
        let r = rank("wm", items.clone(), &h, false);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].title, "Tessel repo");
        assert_eq!(Item::entry(&e).sub, "D:\\x");
        assert_eq!(Item::entry(&e).kind.name(), "entry");
    }
}
