//! The Tessel shell: bar, dock, launcher, tray. A separate process without admin rights.
//! A single UI thread with a message queue; the IPC thread only drops events into an inbox
//! and wakes the UI via PostMessage.

pub mod apps;
pub mod bar;
pub mod bar_cfg;
pub mod cheatsheet;
pub mod clipboard;
pub mod popup;
pub mod dmenu;
pub mod dock;
pub mod fuzzy;
pub mod gfx;
pub mod icons;
pub mod launcher;
pub mod launcher_cfg;
pub mod modules;
pub mod startmenu;
pub mod ornament;
pub mod sysinfo;
pub mod tabs;
pub mod textedit;
pub mod tray;

use std::cell::RefCell;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use windows::Win32::Foundation::*;
use windows::Win32::UI::Accessibility::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::{PCWSTR, w};

use crate::ipc::{Conn, Event, Request, State};
use crate::monitors;
use crate::{log, win};
use bar::Bar;
use gfx::Gfx;
use icons::Icons;
use sysinfo::SysInfo;

const WM_IPC: u32 = WM_APP + 1;
const WM_MOUSELEAVE: u32 = 0x02A3;
const T_FAST: usize = 1; // 250 ms: keyboard layout, volume, clock
const T_SLOW: usize = 2; // 2 s: CPU, memory, network
const T_DISPLAY: usize = 3; // delay after a monitor change
const T_ORPHAN: usize = 4; // the core is gone: wait, then exit
const T_LANG: usize = 5; // a modifier was released: look at the keyboard layout a few times
/// How often T_LANG looks before giving up (40 ms apart: the switch lands within ~0.3 s).
const LANG_TRIES: u32 = 8;
static LANG_LEFT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

enum Inbox {
    Wake,
    Connected,
    Disconnected,
    Event(Event),
    /// Bar modules have new data (scripts, media, ...): redraw only the bars.
    Bar,
}

static HIDDEN: AtomicIsize = AtomicIsize::new(0);
static INBOX: Mutex<Vec<Inbox>> = Mutex::new(Vec::new());
static CONN: Mutex<Option<Arc<Conn>>> = Mutex::new(None);

/// Wake the UI thread (e.g. the app catalog finished loading).
pub fn post_wake() {
    post(Inbox::Wake);
}

/// An `Inbox::Bar` is already pending: new module updates are merged into it.
static BAR_PENDING: AtomicBool = AtomicBool::new(false);

/// Redraw the bars (a module's background thread updated its data).
pub fn post_bar() {
    if !BAR_PENDING.swap(true, Ordering::SeqCst) {
        post(Inbox::Bar);
    }
}

fn post(i: Inbox) {
    INBOX.lock().unwrap().push(i);
    let h = HIDDEN.load(Ordering::SeqCst);
    if h != 0 {
        unsafe {
            let _ = PostMessageW(Some(win::hwnd(h)), WM_IPC, WPARAM(0), LPARAM(0));
        }
    }
}

/// Send a request to the core (if connected).
pub fn send(r: &Request) {
    let c = CONN.lock().unwrap().clone();
    if let (Some(c), Ok(s)) = (c, serde_json::to_string(r)) {
        std::thread::spawn(move || {
            c.write_line(&s);
        });
    }
}

pub fn command(cmd: &str, monitor: Option<usize>) {
    send(&Request::Command { cmd: cmd.into(), monitor });
}

fn ipc_thread() {
    loop {
        match Conn::connect() {
            Some(c) => {
                let c = Arc::new(c);
                *CONN.lock().unwrap() = Some(c.clone());
                let hello = serde_json::to_string(&Request::Hello { pid: std::process::id() }).unwrap();
                c.write_line(&hello);
                post(Inbox::Connected);
                c.read_lines(|line| match serde_json::from_str::<Event>(line) {
                    Ok(e) => post(Inbox::Event(e)),
                    Err(e) => log::warn(format!("IPC: unrecognized event: {e}")),
                });
                *CONN.lock().unwrap() = None;
                post(Inbox::Disconnected);
            }
            None => std::thread::sleep(Duration::from_millis(500)),
        }
    }
}

pub struct App {
    g: Gfx,
    sys: SysInfo,
    icons: Icons,
    state: State,
    cfg: crate::config::Config,
    cfg_stamp: Vec<Option<std::time::SystemTime>>,
    bars: Vec<Bar>,
    docks: Vec<dock::Dock>,
    dock_items: Vec<dock::Item>,
    /// Tab strips of the window groups on screen.
    strips: Vec<tabs::TabStrip>,
    mons: Vec<monitors::MonitorInfo>,
    dock_dirty: bool,
    ident: dock::Identity,
    /// Windows from the most recently active to the oldest (for dock clicks).
    mru: Vec<isize>,
    tray_cache: std::collections::HashMap<tray::Key, (u64, Option<windows::Win32::Graphics::Imaging::IWICBitmapSource>)>,
    launcher: Option<launcher::Launcher>,
    cheatsheet: Option<cheatsheet::Cheatsheet>,
    popup: Option<popup::Popup>,
    connected: bool,
    quitting: bool,
}

/// Modification time of every config file (config.toml, includes) and of the active theme's files:
/// if any of them changed, appeared or disappeared, we reload.
fn config_stamp(cfg: &crate::config::Config) -> Vec<Option<std::time::SystemTime>> {
    let main = [crate::config::config_path()];
    let files = if cfg.files.is_empty() { &main[..] } else { &cfg.files[..] };
    let theme = crate::theme::current();
    files.iter().chain(&theme.files).map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()).collect()
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Access the state from a message handler. If the state is already borrowed (a nested call
/// from SetWindowPos etc.), returns None and the message goes to DefWindowProc.
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|a| a.try_borrow_mut().ok().and_then(|mut a| a.as_mut().map(f)))
}

unsafe extern "system" fn hidden_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match m {
        WM_IPC => {
            let items: Vec<Inbox> = std::mem::take(&mut *INBOX.lock().unwrap());
            with_app(|a| {
                for i in items {
                    a.on_inbox(i);
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            with_app(|a| a.on_timer(wp.0));
            LRESULT(0)
        }
        WM_INPUT => {
            // a layout switch (Alt+Shift, Ctrl+Shift, Win+Space) happens when its keys are released:
            // look at the layout right then instead of waiting for the 250 ms poll
            if layout_key_released(lp) {
                LANG_LEFT.store(LANG_TRIES, Ordering::Relaxed);
                unsafe { SetTimer(Some(h), T_LANG, 40, None) };
            }
            unsafe { DefWindowProcW(h, m, wp, lp) }
        }
        WM_DISPLAYCHANGE | WM_DPICHANGED => {
            unsafe { SetTimer(Some(h), T_DISPLAY, 700, None) };
            LRESULT(0)
        }
        WM_SETTINGCHANGE => {
            if wp.0 as u32 == SPI_SETWORKAREA.0 {
                unsafe { SetTimer(Some(h), T_DISPLAY, 700, None) };
            }
            LRESULT(0)
        }
        tray::WM_TRAY_CHANGED => {
            with_app(|a| a.render(false));
            LRESULT(0)
        }
        WM_ENDSESSION | WM_CLOSE => {
            with_app(|a| a.quit());
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(h, m, wp, lp) },
    }
}

/// WM_INPUT: was this the release of Shift, Ctrl, Alt, Win or Space?
fn layout_key_released(lp: LPARAM) -> bool {
    use windows::Win32::UI::Input::*;
    let mut raw = RAWINPUT::default();
    let mut size = std::mem::size_of::<RAWINPUT>() as u32;
    let got = unsafe {
        GetRawInputData(HRAWINPUT(lp.0 as _), RID_INPUT, Some(&mut raw as *mut _ as *mut _), &mut size, std::mem::size_of::<RAWINPUTHEADER>() as u32)
    };
    if got == u32::MAX || raw.header.dwType != RIM_TYPEKEYBOARD.0 {
        return false;
    }
    let k = unsafe { raw.data.keyboard };
    let up = k.Flags as u32 & RI_KEY_BREAK != 0;
    up && matches!(
        VIRTUAL_KEY(k.VKey),
        VK_SHIFT | VK_LSHIFT | VK_RSHIFT | VK_CONTROL | VK_LCONTROL | VK_RCONTROL | VK_MENU | VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN | VK_SPACE
    )
}

/// Keyboard Raw Input for the hidden window, also in the background (for the layout indicator).
fn watch_keys(h: HWND) {
    use windows::Win32::UI::Input::*;
    let dev = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_INPUTSINK, hwndTarget: h };
    if let Err(e) = unsafe { RegisterRawInputDevices(&[dev], std::mem::size_of::<RAWINPUTDEVICE>() as u32) } {
        log::warn(format!("layout indicator: no raw keyboard input ({e}); it follows the 250 ms poll only"));
    }
}

/// Messages of the bar windows.
pub(crate) fn bar_message(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let x = (lp.0 & 0xffff) as i16 as i32;
    let y = ((lp.0 >> 16) & 0xffff) as i16 as i32;
    match m {
        WM_MOUSEMOVE => {
            with_app(|a| a.bar_hover(h, Some((x, y))));
            Some(LRESULT(0))
        }
        WM_MOUSELEAVE => {
            with_app(|a| a.bar_hover(h, None));
            Some(LRESULT(0))
        }
        WM_LBUTTONUP | WM_RBUTTONUP | WM_MBUTTONUP => {
            with_app(|a| a.bar_click(h, x, y, m));
            Some(LRESULT(0))
        }
        WM_MOUSEWHEEL => {
            // wheel coordinates are in screen space
            let delta = ((wp.0 >> 16) & 0xffff) as i16 as i32;
            with_app(|a| a.bar_wheel(h, x, y, delta));
            Some(LRESULT(0))
        }
        WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
        bar::WM_APPBAR => {
            with_app(|a| a.on_appbar(h, wp.0 as u32, lp.0));
            Some(LRESULT(0))
        }
        _ => None,
    }
}

/// Messages of the dock windows.
pub(crate) fn dock_message(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let x = (lp.0 & 0xffff) as i16 as i32;
    let y = ((lp.0 >> 16) & 0xffff) as i16 as i32;
    match m {
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut t);
            }
            with_app(|a| a.dock_mouse(h, Some((x, y))));
            Some(LRESULT(0))
        }
        WM_MOUSELEAVE => {
            with_app(|a| a.dock_mouse(h, None));
            Some(LRESULT(0))
        }
        WM_LBUTTONUP | WM_MBUTTONUP | WM_RBUTTONUP => {
            let shift = unsafe { GetKeyState(VK_SHIFT.0 as i32) } < 0;
            with_app(|a| a.dock_click(h, x, y, m, shift));
            Some(LRESULT(0))
        }
        WM_TIMER => {
            with_app(|a| a.dock_timer(h, wp.0));
            Some(LRESULT(0))
        }
        crate::frames::WM_FRAME => {
            with_app(|a| a.dock_timer(h, dock::T_ANIM));
            Some(LRESULT(0))
        }
        WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
        bar::WM_APPBAR => {
            with_app(|a| a.dock_appbar(h, wp.0 as u32, lp.0));
            Some(LRESULT(0))
        }
        _ => None,
    }
}

/// Messages of the tab strips.
pub(crate) fn tabs_message(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    let x = (lp.0 & 0xffff) as i16 as i32;
    let y = ((lp.0 >> 16) & 0xffff) as i16 as i32;
    match m {
        WM_MOUSEMOVE => {
            let mut t = TRACKMOUSEEVENT { cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            unsafe {
                let _ = TrackMouseEvent(&mut t);
            }
            with_app(|a| a.tabs_mouse(h, Some((x, y))));
        }
        WM_MOUSELEAVE => {
            with_app(|a| a.tabs_mouse(h, None));
        }
        WM_LBUTTONUP | WM_MBUTTONUP => {
            with_app(|a| a.tabs_click(h, x, y, m));
        }
        WM_MOUSEWHEEL => {
            let delta = ((wp.0 >> 16) & 0xffff) as i16 as i32;
            with_app(|a| a.tabs_wheel(h, delta));
        }
        WM_MOUSEACTIVATE => return Some(LRESULT(MA_NOACTIVATE as isize)),
        _ => return None,
    }
    Some(LRESULT(0))
}

/// Messages of the launcher window.
pub(crate) fn launcher_message(_h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    with_app(|a| {
        let App { g, icons, state, launcher, .. } = a;
        launcher.as_mut().and_then(|l| l.on_message(g, icons, state, m, wp, lp))
    })
    .flatten()
}

/// Messages of the module popup window.
pub(crate) fn popup_message(_h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    with_app(|a| {
        let App { popup, g, sys, .. } = a;
        popup.as_mut().and_then(|p| p.on_message(g, sys, m, wp, lp))
    })
    .flatten()
}

/// Messages of the cheatsheet window.
pub(crate) fn cheatsheet_message(_h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    with_app(|a| a.cheatsheet.as_mut().and_then(|c| c.on_message(m, wp, lp))).flatten()
}

unsafe extern "system" fn win_event(_: HWINEVENTHOOK, ev: u32, h: HWND, obj: i32, child: i32, _: u32, _: u32) {
    if obj != OBJID_WINDOW.0 || child != 0 {
        return;
    }
    let hv = win::val(h);
    with_app(|a| a.on_win_event(ev, hv));
}

impl App {
    fn new() -> Option<App> {
        let g = Gfx::new().map_err(|e| log::error(format!("graphics: {e}"))).ok()?;
        let (cfg, warnings) = crate::config::Config::load();
        for w in warnings {
            log::warn(w);
        }
        if let Err(e) = crate::theme::apply(&cfg) {
            log::warn(format!("theme: {e}"));
        }
        let cfg_stamp = config_stamp(&cfg);
        let mut a = App {
            g,
            sys: SysInfo::new(),
            icons: Icons::default(),
            state: State::default(),
            cfg,
            cfg_stamp,
            bars: vec![],
            docks: vec![],
            dock_items: vec![],
            strips: vec![],
            mons: vec![],
            dock_dirty: true,
            ident: dock::Identity::default(),
            mru: vec![],
            tray_cache: Default::default(),
            launcher: launcher::Launcher::new(),
            cheatsheet: cheatsheet::Cheatsheet::new(),
            popup: popup::Popup::new(),
            connected: false,
            quitting: false,
        };
        a.build_panels();
        Some(a)
    }

    /// (Re)create the bars and docks on all monitors.
    fn build_panels(&mut self) {
        for mut b in self.bars.drain(..) {
            b.destroy();
        }
        for mut d in self.docks.drain(..) {
            d.destroy();
        }
        modules::sync(&self.cfg.bar);
        self.mons = monitors::enumerate();
        for m in self.mons.clone() {
            if self.cfg.bar.enabled
                && let Some(layout) = self.cfg.bar.layout_for(&m)
            {
                log::info(format!("bar on {} {:?} dpi {}", m.device, m.rect, m.dpi));
                if let Some(b) = Bar::new(&self.g, m.clone(), &self.cfg.bar, layout) {
                    self.bars.push(b);
                }
            }
            let want_dock = self.cfg.dock.enabled && (self.cfg.dock.monitors != "primary" || m.primary);
            if want_dock && let Some(d) = dock::Dock::new(&self.g, m, &self.cfg.dock) {
                self.docks.push(d);
            }
        }
        self.dock_dirty = true;
        self.render(true);
    }

    fn tray_views(&mut self) -> Vec<bar::TrayView> {
        if !self.cfg.bar.tray {
            return vec![];
        }
        let size = 32;
        let list = tray::icons();
        self.tray_cache.retain(|k, _| list.iter().any(|i| i.key == *k));
        list.into_iter()
            .map(|ic| {
                let e = self.tray_cache.entry(ic.key).or_insert((u64::MAX, None));
                if e.0 != ic.rev {
                    let bmp = if ic.hicon != 0 {
                        gfx::wic_from_hicon(&self.g, windows::Win32::UI::WindowsAndMessaging::HICON(ic.hicon as _))
                    } else {
                        None
                    };
                    *e = (ic.rev, bmp);
                }
                let _ = size;
                bar::TrayView { key: ic.key, rev: ic.rev, tip: ic.tip.clone(), bmp: e.1.clone() }
            })
            .collect()
    }

    fn render(&mut self, force: bool) {
        let tray = self.tray_views();
        let tray_max = self.cfg.bar.tray_max;
        for b in &mut self.bars {
            // the tray lives only on the primary monitor's bar
            let t: &[bar::TrayView] = if b.mon.primary { &tray } else { &[] };
            b.render(&self.g, &mut self.icons, &self.state, &self.sys.snap, t, tray_max, force);
        }
        if self.dock_dirty {
            self.dock_dirty = false;
            let alive: Vec<isize> = self.state.workspaces.iter().flat_map(|w| w.windows.iter().map(|x| x.hwnd)).collect();
            self.ident.retain(|h| alive.contains(&h));
            let catalog = apps::list();
            self.dock_items = dock::build_items(&self.cfg.dock, &self.state, &mut self.ident, &catalog);
        }
        for d in &mut self.docks {
            d.render(&self.g, &mut self.icons, &self.dock_items, force);
        }
        self.render_strips(force);
    }

    /// One strip for every group the core gives a place to.
    fn sync_strips(&mut self) {
        let want: Vec<_> = self.state.groups.iter().filter(|g| g.strip.is_some()).cloned().collect();
        self.strips.retain_mut(|s| {
            let keep = want.iter().any(|g| g.id == s.group.id);
            if !keep {
                s.destroy();
            }
            keep
        });
        for g in want {
            match self.strips.iter_mut().find(|s| s.group.id == g.id) {
                Some(s) => s.group = g,
                None => self.strips.extend(tabs::TabStrip::new(g)),
            }
        }
    }

    fn render_strips(&mut self, force: bool) {
        for s in &mut self.strips {
            let Some((x, y)) = s.group.strip.map(|r| r.center()) else { continue };
            if let Some(m) = self.mons.iter().find(|m| m.rect.contains(x, y)) {
                s.render(&self.g, &mut self.icons, m, self.state.focused, force);
            }
        }
    }

    fn tabs_mouse(&mut self, h: HWND, pos: Option<(i32, i32)>) {
        if let Some(s) = self.strips.iter_mut().find(|s| s.hwnd == h)
            && s.mouse(pos)
        {
            self.render_strips(false);
        }
    }

    fn tabs_click(&mut self, h: HWND, x: i32, y: i32, button: u32) {
        let Some(hwnd) = self.strips.iter().find(|s| s.hwnd == h).and_then(|s| s.hit(x, y)) else { return };
        send(&if button == WM_MBUTTONUP { Request::Close { hwnd } } else { Request::Focus { hwnd } });
    }

    fn tabs_wheel(&mut self, h: HWND, delta: i32) {
        let step = if delta > 0 { -1 } else { 1 };
        if let Some(hwnd) = self.strips.iter().find(|s| s.hwnd == h).and_then(|s| s.beside(step)) {
            send(&Request::Focus { hwnd });
        }
    }

    fn render_bar(&mut self, i: usize) {
        let tray = if self.bars[i].mon.primary { self.tray_views() } else { vec![] };
        let tray_max = self.cfg.bar.tray_max;
        self.bars[i].render(&self.g, &mut self.icons, &self.state, &self.sys.snap, &tray, tray_max, false);
    }

    /// Whether this monitor has a window made fullscreen with Alt+F (then the bar must not cover it).
    fn tessel_fullscreen(&self, mon: &crate::monitors::MonitorInfo) -> bool {
        self.state
            .monitors
            .iter()
            .find(|m| m.device == mon.device)
            .and_then(|m| self.state.workspaces.iter().find(|w| w.n == m.ws))
            .map(|w| w.fullscreen)
            .unwrap_or(false)
    }

    fn should_hide(&self, mon: &crate::monitors::MonitorInfo, rude: bool) -> bool {
        self.tessel_fullscreen(mon) || ((self.state.game || rude) && bar::fullscreen_on(mon))
    }

    fn update_visibility(&mut self) {
        for i in 0..self.bars.len() {
            let hide = self.should_hide(&self.bars[i].mon, self.bars[i].rude);
            self.bars[i].set_hidden(hide);
        }
        for i in 0..self.docks.len() {
            let hide = self.should_hide(&self.docks[i].mon, false);
            self.docks[i].set_hidden(hide);
        }
    }

    fn on_inbox(&mut self, i: Inbox) {
        match i {
            Inbox::Connected => {
                log::info("connected to the core");
                self.connected = true;
                unsafe {
                    let _ = KillTimer(Some(hidden()), T_ORPHAN);
                }
            }
            Inbox::Disconnected => {
                log::warn("the core disconnected");
                self.connected = false;
                // the core may have been restarted: wait 15 s, then exit
                unsafe { SetTimer(Some(hidden()), T_ORPHAN, 15_000, None) };
            }
            Inbox::Event(Event::State(s)) => {
                let gone: Vec<isize> = self
                    .state
                    .workspaces
                    .iter()
                    .flat_map(|w| w.windows.iter().map(|x| x.hwnd))
                    .filter(|h| !s.workspaces.iter().any(|w| w.windows.iter().any(|x| x.hwnd == *h)))
                    .collect();
                for h in gone {
                    self.icons.forget_window(h);
                }
                self.state = s;
                if let Some(f) = self.state.focused {
                    self.mru.retain(|h| *h != f);
                    self.mru.insert(0, f);
                    self.mru.truncate(200);
                }
                self.dock_dirty = true;
                self.sync_strips();
                self.update_visibility();
                self.render(false);
            }
            Inbox::Event(Event::Popup { name }) => self.popup_by_name(&name),
            Inbox::Event(Event::Cheatsheet) => {
                if let Some(c) = self.cheatsheet.as_mut() {
                    c.toggle(&self.g, &self.cfg, &self.state);
                }
            }
            Inbox::Event(Event::Launcher { tab }) => {
                if let Some(l) = self.launcher.as_mut() {
                    l.toggle(&self.g, &mut self.icons, &self.state, tab.as_deref());
                }
            }
            Inbox::Wake => {
                if let Some(l) = self.launcher.as_mut() {
                    l.catalog_ready(&self.g, &mut self.icons, &self.state);
                }
                // the dock's pinned apps are looked up in the catalog
                self.dock_dirty = true;
                self.render(false);
            }
            Inbox::Event(Event::Quit) => self.quit(),
            Inbox::Bar => {
                BAR_PENDING.store(false, Ordering::SeqCst);
                for i in 0..self.bars.len() {
                    self.render_bar(i);
                }
            }
            Inbox::Event(Event::Folders { id, hits, status }) => {
                if let Some(l) = self.launcher.as_mut() {
                    l.folders_result(&self.g, &mut self.icons, &self.state, id, hits, status);
                }
            }
            // hook events and tessel-msg replies are not sent to the shell (it does not subscribe)
            Inbox::Event(_) => {}
        }
    }

    fn on_timer(&mut self, id: usize) {
        match id {
            T_FAST => {
                self.sys.poll_fast();
                self.render(false);
            }
            T_LANG => {
                let left = LANG_LEFT.load(Ordering::Relaxed).saturating_sub(1);
                LANG_LEFT.store(left, Ordering::Relaxed);
                let changed = self.sys.poll_lang();
                if changed || left == 0 {
                    unsafe {
                        let _ = KillTimer(Some(hidden()), T_LANG);
                    }
                }
                if changed {
                    for i in 0..self.bars.len() {
                        self.render_bar(i);
                    }
                }
            }
            T_SLOW => {
                self.sys.poll_slow();
                let stamp = config_stamp(&self.cfg);
                if stamp != self.cfg_stamp {
                    let (cfg, warnings) = crate::config::Config::load();
                    for w in warnings {
                        log::warn(w);
                    }
                    log::info("shell: config changed, rebuilding the bar and dock");
                    if let Err(e) = crate::theme::apply(&cfg) {
                        log::warn(format!("theme: {e}"));
                    }
                    // new file list (includes and the theme may have changed)
                    self.cfg_stamp = config_stamp(&cfg);
                    let tray_was = self.cfg.bar.tray && self.cfg.bar.enabled;
                    self.cfg = cfg;
                    let tray_now = self.cfg.bar.tray && self.cfg.bar.enabled;
                    if tray_was != tray_now {
                        if tray_now { tray::start(hidden()) } else { tray::stop() }
                    }
                    self.build_panels();
                    return;
                }
                self.render(false);
            }
            T_DISPLAY => {
                unsafe {
                    let _ = KillTimer(Some(hidden()), T_DISPLAY);
                }
                let fresh = monitors::enumerate();
                self.mons = fresh.clone();
                let same = |m: &crate::monitors::MonitorInfo| {
                    fresh.iter().any(|a| a.device == m.device && a.rect == m.rect && a.dpi == m.dpi)
                };
                let unchanged = self.bars.iter().all(|b| same(&b.mon))
                    && self.docks.iter().all(|d| same(&d.mon))
                    && (!self.cfg.bar.enabled
                        || fresh.iter().filter(|m| self.cfg.bar.layout_for(m).is_some()).count() == self.bars.len());
                if unchanged {
                    for b in &mut self.bars {
                        b.reposition();
                    }
                    for d in &mut self.docks {
                        d.reposition();
                    }
                    self.render(true);
                } else {
                    self.build_panels();
                }
            }
            T_ORPHAN
                if !self.connected => {
                    log::warn("no core for 15 s, exiting");
                    self.quit();
                }
            _ => {}
        }
    }

    fn on_win_event(&mut self, ev: u32, h: isize) {
        match ev {
            EVENT_OBJECT_NAMECHANGE => {
                // redraw only if the title of a window shown on the bar changed
                let shown = self.state.monitors.iter().any(|m| {
                    self.state.workspaces.get(m.ws.wrapping_sub(1)).and_then(|w| w.focus) == Some(h)
                }) || self.strips.iter().any(|s| s.group.tabs.contains(&h));
                if shown {
                    self.render(false);
                }
            }
            EVENT_SYSTEM_FOREGROUND => {
                self.sys.poll_fast();
                self.update_visibility();
                self.render(false);
            }
            _ => {}
        }
    }

    fn bar_index(&self, h: HWND) -> Option<usize> {
        self.bars.iter().position(|b| b.hwnd == h)
    }

    fn bar_hover(&mut self, h: HWND, pos: Option<(i32, i32)>) {
        let Some(i) = self.bar_index(h) else { return };
        let hit = pos.and_then(|(x, y)| self.bars[i].hit(x, y));
        if pos.is_some() {
            let mut t = TRACKMOUSEEVENT {
                cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
                dwFlags: TME_LEAVE,
                hwndTrack: h,
                dwHoverTime: 0,
            };
            unsafe {
                let _ = TrackMouseEvent(&mut t);
            }
        }
        if self.bars[i].hover != hit {
            self.bars[i].hover = hit;
            self.render_bar(i);
        }
    }

    fn bar_click(&mut self, h: HWND, x: i32, y: i32, button: u32) {
        let Some(i) = self.bar_index(h) else { return };
        let b = match button {
            WM_RBUTTONUP => modules::Button::Right,
            WM_MBUTTONUP => modules::Button::Middle,
            _ => modules::Button::Left,
        };
        let act = self.bars[i].click(x, y, b);
        self.bar_action(i, act);
    }

    fn bar_wheel(&mut self, h: HWND, sx: i32, sy: i32, delta: i32) {
        let Some(i) = self.bar_index(h) else { return };
        let b = &self.bars[i];
        // wheel coordinates are in screen space; the bar window sits at (rect.x, top of the strip)
        let mut wr = RECT::default();
        let top = unsafe { GetWindowRect(b.hwnd, &mut wr) }.map(|_| wr.top).unwrap_or(b.mon.rect.y);
        let act = b.wheel(sx - b.mon.rect.x, sy - top, delta > 0);
        self.bar_action(i, act);
    }

    /// Run a bar module's action.
    fn bar_action(&mut self, i: usize, act: modules::Action) {
        use modules::Action;
        let mon = self.bars[i].core_index(&self.state);
        match act {
            Action::None => {}
            Action::Launcher => {
                if let Some(l) = self.launcher.as_mut() {
                    l.toggle(&self.g, &mut self.icons, &self.state, None);
                }
            }
            Action::Keys(k) => tap_keys(&k),
            Action::Command(c) => command(&c, mon),
            Action::Run(c) => run(&c),
            Action::Shell(c, then) => modules::shell(&c, then),
            Action::VolumeMute => {
                self.sys.toggle_mute();
                self.render(false);
            }
            Action::Volume(d) => {
                self.sys.change_volume(d);
                self.render(false);
            }
            Action::Media(m) => modules::media::send(m),
            Action::Tray(key, b) => tray::click(key, b, win::cursor_pos()),
            Action::TrayToggle => {
                self.bars[i].tray_open = !self.bars[i].tray_open;
                self.render_bar(i);
            }
            Action::Popup => {
                let (x, y) = win::cursor_pos();
                let Some((anchor, kind, lang)) = self.bars[i].popup_anchor(x, y) else { return };
                let Some(k) = popup::Kind::of_module(kind) else {
                    log::warn(format!("bar: the {kind:?} module has no popup"));
                    return;
                };
                if let Some(p) = self.popup.as_mut() {
                    p.toggle(&self.g, &mut self.sys, k, anchor, lang.as_deref());
                }
            }
        }
    }

    /// `popup calendar` from a key or tessel-msg: under that module on the focused monitor's
    /// bar (or any bar that has it), else at the top of the focused monitor.
    fn popup_by_name(&mut self, name: &str) {
        let Some(kind) = popup::Kind::parse(name) else { return };
        let focused = self.state.monitors.iter().find(|m| m.focused).map(|m| m.device.clone());
        let mut order: Vec<usize> = (0..self.bars.len()).collect();
        order.sort_by_key(|i| Some(&self.bars[*i].mon.device) != focused.as_ref());
        let found = order.iter().find_map(|i| self.bars[*i].module_anchor(kind.module()));
        let (anchor, lang) = found.unwrap_or_else(|| {
            let all = monitors::enumerate();
            let m = all.iter().find(|m| Some(&m.device) == focused.as_ref()).or(all.first());
            let r = m.map(|m| m.work).unwrap_or_default();
            (RECT { left: r.x + r.w / 2, top: r.y, right: r.x + r.w / 2, bottom: r.y }, None)
        });
        if let Some(p) = self.popup.as_mut() {
            p.toggle(&self.g, &mut self.sys, kind, anchor, lang.as_deref());
        }
    }

    fn on_appbar(&mut self, h: HWND, code: u32, lp: isize) {
        let Some(i) = self.bar_index(h) else { return };
        match code {
            ABN_POSCHANGED => self.bars[i].reposition(),
            ABN_FULLSCREENAPP => {
                self.bars[i].rude = lp != 0;
                self.update_visibility();
            }
            _ => {}
        }
        self.bars[i].hover = None;
        self.render(true);
    }

    // ---------- dock ----------

    fn dock_index(&self, h: HWND) -> Option<usize> {
        self.docks.iter().position(|d| d.hwnd == h)
    }

    fn dock_mouse(&mut self, h: HWND, pos: Option<(i32, i32)>) {
        let Some(i) = self.dock_index(h) else { return };
        if self.docks[i].mouse(pos) {
            self.docks[i].render(&self.g, &mut self.icons, &self.dock_items, true);
        }
    }

    fn dock_timer(&mut self, h: HWND, id: usize) {
        let Some(i) = self.dock_index(h) else { return };
        let redraw = match id {
            dock::T_ANIM => self.docks[i].anim_tick(),
            dock::T_AUTOHIDE => self.docks[i].autohide_tick(),
            _ => false,
        };
        if redraw {
            self.docks[i].render(&self.g, &mut self.icons, &self.dock_items, true);
        }
    }

    fn dock_click(&mut self, h: HWND, x: i32, y: i32, button: u32, shift: bool) {
        let Some(i) = self.dock_index(h) else { return };
        let Some(idx) = self.docks[i].hit(x, y) else { return };
        let Some(it) = self.docks[i].items.get(idx).cloned() else { return };
        let new_instance = button == WM_MBUTTONUP || (button == WM_LBUTTONUP && shift);
        if new_instance || (button == WM_LBUTTONUP && it.windows.is_empty()) {
            if let Some(l) = &it.launch {
                log::info(format!("dock: launching {}", it.name));
                run_target(l, false);
            }
            return;
        }
        if it.windows.is_empty() {
            return;
        }
        let target = if button == WM_RBUTTONUP {
            // right button: cycle in reverse
            let cur = self.state.focused.and_then(|f| it.windows.iter().position(|w| *w == f));
            let n = it.windows.len();
            it.windows[cur.map(|c| (c + n - 1) % n).unwrap_or(n - 1)]
        } else if it.focused {
            // already here: the app's next window
            let cur = self.state.focused.and_then(|f| it.windows.iter().position(|w| *w == f)).unwrap_or(0);
            it.windows[(cur + 1) % it.windows.len()]
        } else {
            self.mru.iter().find(|h| it.windows.contains(h)).copied().unwrap_or(it.windows[0])
        };
        send(&Request::Focus { hwnd: target });
    }

    fn dock_appbar(&mut self, h: HWND, code: u32, lp: isize) {
        let Some(i) = self.dock_index(h) else { return };
        match code {
            ABN_POSCHANGED => self.docks[i].reposition(),
            ABN_FULLSCREENAPP => {
                let full = lp != 0 && bar::fullscreen_on(&self.docks[i].mon);
                self.docks[i].set_hidden(full);
            }
            _ => {}
        }
        self.docks[i].render(&self.g, &mut self.icons, &self.dock_items, true);
    }

    fn quit(&mut self) {
        if self.quitting {
            return;
        }
        self.quitting = true;
        log::info("shell: quitting");
        modules::shutdown();
        for b in &mut self.bars {
            b.destroy();
        }
        for d in &mut self.docks {
            d.destroy();
        }
        for s in &mut self.strips {
            s.destroy();
        }
        if let Some(l) = self.launcher.as_mut() {
            l.hide();
        }
        tray::stop();
        unsafe { PostQuitMessage(0) };
    }
}

fn hidden() -> HWND {
    win::hwnd(HIDDEN.load(Ordering::SeqCst))
}

/// Press and release a key combination (Win+A etc.).
pub fn tap_keys(keys: &[VIRTUAL_KEY]) {
    let mut v = vec![];
    for k in keys {
        v.push(key(*k, false));
    }
    for k in keys.iter().rev() {
        v.push(key(*k, true));
    }
    unsafe {
        SendInput(&v, std::mem::size_of::<INPUT>() as i32);
    }
}

fn key(vk: VIRTUAL_KEY, up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: if up { KEYEVENTF_KEYUP } else { KEYBD_EVENT_FLAGS(0) },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

/// Run a program (we have no admin rights anyway).
pub fn run(cmd: &str) {
    run_target(cmd, false);
}

/// Run a file, shortcut, shell:AppsFolder\..., URL or command; `admin` runs it via "runas".
pub fn run_target(cmd: &str, admin: bool) {
    let (file, args) = if cmd.starts_with("shell:") || cmd.contains("://") {
        (cmd.to_string(), String::new())
    } else {
        let (f, a) = crate::launch::split_command(cmd);
        (crate::launch::resolve_own(&f), a)
    };
    run_file(&file, &args, admin);
}

/// Where the overlay that has just closed was, and when (see `hand_back_focus`).
static CLOSED_AT: Mutex<Option<((i32, i32), std::time::Instant)>> = Mutex::new(None);

/// An overlay (launcher, cheatsheet) is closing: hand the focus on *before* it is hidden.
/// Hiding the active window first lets Windows activate whatever is next in the z-order,
/// often a window on another monitor, and the focus jumped there. `prev` (the window active
/// before the overlay) gets it back only if it is still shown on the overlay's monitor;
/// otherwise the desktop does, and the focused monitor stays the same.
pub(crate) fn hand_back_focus(overlay: HWND, prev: isize) {
    use windows::Win32::Graphics::Gdi::{MONITOR_DEFAULTTONEAREST, MonitorFromWindow};
    let o = win::val(overlay);
    if let Some(r) = win::window_rect(o) {
        *CLOSED_AT.lock().unwrap() = Some((r.center(), std::time::Instant::now()));
    }
    let same_monitor = |h: isize| unsafe {
        MonitorFromWindow(win::hwnd(h), MONITOR_DEFAULTTONEAREST) == MonitorFromWindow(overlay, MONITOR_DEFAULTTONEAREST)
    };
    if prev != 0
        && win::exists(prev)
        && !win::is_desktop(prev)
        && win::visible(prev)
        && win::cloaked(prev) == 0
        && same_monitor(prev)
    {
        win::focus(prev);
    } else {
        win::focus_desktop();
    }
}

/// Tell the core where a launch starts: the overlay it was started from (the launcher closes
/// before running it), otherwise the mouse cursor (a click in the dock or bar).
fn announce_launch() {
    let at = CLOSED_AT.lock().unwrap().take().filter(|(_, t)| t.elapsed() < Duration::from_secs(2)).map(|(p, _)| p);
    let (x, y) = at.unwrap_or_else(crate::win::cursor_pos);
    send(&Request::Launching { x, y });
}

/// Run / open a file, folder or shortcut as is (the path is not split into words).
pub fn run_file(file: &str, args: &str, admin: bool) {
    announce_launch();
    let cmd = format!("{file} {args}");
    let verb = crate::win::wide("runas");
    let f = crate::win::wide(file);
    let a = crate::win::wide(args);
    unsafe {
        let mut sei = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
            lpVerb: if admin { PCWSTR(verb.as_ptr()) } else { PCWSTR::null() },
            lpFile: PCWSTR(f.as_ptr()),
            lpParameters: if args.is_empty() { PCWSTR::null() } else { PCWSTR(a.as_ptr()) },
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        if let Err(e) = ShellExecuteExW(&mut sei) {
            log::warn(format!("failed to run \"{cmd}\": {e}"));
        }
    }
}

/// Entry point of the shell process.
pub fn main() {
    // the core passes the path to its config (TESSEL_CONFIG may not reach the child process)
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--config")
        && let Some(p) = args.get(i + 1)
    {
        // SAFETY: still a single thread, nobody reads the environment concurrently
        unsafe { std::env::set_var("TESSEL_CONFIG", p) };
    }
    log::init("tessel-shell");
    std::panic::set_hook(Box::new(|p| log::error(format!("PANIC: {p}"))));
    unsafe {
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        let Ok(m) = CreateMutexW(None, true, w!("Local\\tessel-shell")) else {
            log::error("failed to create the shell mutex");
            return;
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // the previous shell may still be exiting (core restart): wait until it releases the mutex
            let r = WaitForSingleObject(m, 10_000);
            if r != WAIT_OBJECT_0 && r != WAIT_ABANDONED {
                log::warn("the shell is already running, exiting");
                return;
            }
            log::info("the previous shell exited, starting");
        }

        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    log::info(format!("===== tessel shell {} starting =====", env!("CARGO_PKG_VERSION")));

    // hidden window: timers, IPC, monitor changes
    let hinst = unsafe { windows::Win32::System::LibraryLoader::GetModuleHandleW(PCWSTR::null()).unwrap() };
    unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(hidden_proc),
            hInstance: hinst.into(),
            lpszClassName: w!("TesselShell"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
        let h = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("TesselShell"),
            w!("tessel shell"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .expect("hidden window");
        HIDDEN.store(win::val(h), Ordering::SeqCst);
        // let the (elevated) core send WM_CLOSE on shutdown
        let _ = ChangeWindowMessageFilterEx(h, WM_CLOSE, MSGFLT_ALLOW, None);
    }

    let Some(app) = App::new() else {
        log::error("the shell failed to start");
        return;
    };
    let want_tray = app.cfg.bar.enabled && app.cfg.bar.tray;
    APP.with(|a| *a.borrow_mut() = Some(app));
    if want_tray {
        tray::start(hidden());
    }
    std::thread::Builder::new().name("ipc".into()).spawn(ipc_thread).expect("IPC thread");

    unsafe {
        SetTimer(Some(hidden()), T_FAST, 250, None);
        watch_keys(hidden());
        SetTimer(Some(hidden()), T_SLOW, 2000, None);
        // if the core never shows up, do not hang forever
        SetTimer(Some(hidden()), T_ORPHAN, 20_000, None);
        let flags = WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS;
        SetWinEventHook(EVENT_OBJECT_NAMECHANGE, EVENT_OBJECT_NAMECHANGE, None, Some(win_event), 0, 0, flags);
        SetWinEventHook(EVENT_SYSTEM_FOREGROUND, EVENT_SYSTEM_FOREGROUND, None, Some(win_event), 0, 0, flags);

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    with_app(|a| a.quit());
    log::info("shell: process exiting");
}
