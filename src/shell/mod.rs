//! Оболонка Tessel: бар, док, лаунчер, трей. Окремий процес без прав адміністратора.
//! Один потік інтерфейсу з чергою повідомлень; потік IPC лише складає події в скриньку
//! і будить інтерфейс через PostMessage.

pub mod apps;
pub mod bar;
pub mod bar_cfg;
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
const T_FAST: usize = 1; // 250 мс: мова, гучність, годинник
const T_SLOW: usize = 2; // 2 с: процесор, пам'ять, мережа
const T_DISPLAY: usize = 3; // затримка після зміни моніторів
const T_ORPHAN: usize = 4; // ядро зникло — чекаємо і виходимо

enum Inbox {
    Wake,
    Connected,
    Disconnected,
    Event(Event),
    /// Модулі бару мають нові дані (скрипти, медіа…) — перемалювати лише бари.
    Bar,
}

static HIDDEN: AtomicIsize = AtomicIsize::new(0);
static INBOX: Mutex<Vec<Inbox>> = Mutex::new(Vec::new());
static CONN: Mutex<Option<Arc<Conn>>> = Mutex::new(None);

/// Розбудити потік інтерфейсу (напр., каталог програм довантажився).
pub fn post_wake() {
    post(Inbox::Wake);
}

/// Уже чекає `Inbox::Bar` — нові оновлення модулів зливаються з ним.
static BAR_PENDING: AtomicBool = AtomicBool::new(false);

/// Перемалювати бари (фоновий потік модуля оновив дані).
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

/// Надіслати запит ядру (якщо під'єднані).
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
                    Err(e) => log::warn(format!("IPC: незрозуміла подія: {e}")),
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
    dock_dirty: bool,
    ident: dock::Identity,
    /// Вікна від останнього активного до найдавнішого (для кліку по доку).
    mru: Vec<isize>,
    tray_cache: std::collections::HashMap<tray::Key, (u64, Option<windows::Win32::Graphics::Imaging::IWICBitmapSource>)>,
    launcher: Option<launcher::Launcher>,
    connected: bool,
    quitting: bool,
}

/// Час зміни кожного файлу конфігу (config.toml, include) і файлів активної теми:
/// змінився, з'явився чи зник будь-який — перечитуємо.
fn config_stamp(cfg: &crate::config::Config) -> Vec<Option<std::time::SystemTime>> {
    let main = [crate::config::config_path()];
    let files = if cfg.files.is_empty() { &main[..] } else { &cfg.files[..] };
    let theme = crate::theme::current();
    files.iter().chain(&theme.files).map(|p| std::fs::metadata(p).and_then(|m| m.modified()).ok()).collect()
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// Доступ до стану з обробника повідомлень. Якщо стан уже зайнятий (вкладений виклик
/// з SetWindowPos тощо) — повертає None, і повідомлення йде в DefWindowProc.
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

/// Повідомлення вікон бару.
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
            // координати колеса — екранні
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

/// Повідомлення вікон доку.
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
        WM_MOUSEACTIVATE => Some(LRESULT(MA_NOACTIVATE as isize)),
        bar::WM_APPBAR => {
            with_app(|a| a.dock_appbar(h, wp.0 as u32, lp.0));
            Some(LRESULT(0))
        }
        _ => None,
    }
}

/// Повідомлення вікна лаунчера.
pub(crate) fn launcher_message(_h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> Option<LRESULT> {
    with_app(|a| {
        let App { g, icons, state, launcher, .. } = a;
        launcher.as_mut().and_then(|l| l.on_message(g, icons, state, m, wp, lp))
    })
    .flatten()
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
        let g = Gfx::new().map_err(|e| log::error(format!("графіка: {e}"))).ok()?;
        let (cfg, warnings) = crate::config::Config::load();
        for w in warnings {
            log::warn(w);
        }
        if let Err(e) = crate::theme::apply(&cfg) {
            log::warn(format!("тема: {e}"));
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
            dock_dirty: true,
            ident: dock::Identity::default(),
            mru: vec![],
            tray_cache: Default::default(),
            launcher: launcher::Launcher::new(),
            connected: false,
            quitting: false,
        };
        a.build_panels();
        Some(a)
    }

    /// (Пере)створити бари і доки на всіх моніторах.
    fn build_panels(&mut self) {
        for mut b in self.bars.drain(..) {
            b.destroy();
        }
        for mut d in self.docks.drain(..) {
            d.destroy();
        }
        modules::sync(&self.cfg.bar);
        for m in monitors::enumerate() {
            if self.cfg.bar.enabled
                && let Some(layout) = self.cfg.bar.layout_for(&m)
            {
                log::info(format!("бар на {} {:?} dpi {}", m.device, m.rect, m.dpi));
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
            // трей — лише на барі головного монітора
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
    }

    fn render_bar(&mut self, i: usize) {
        let tray = if self.bars[i].mon.primary { self.tray_views() } else { vec![] };
        let tray_max = self.cfg.bar.tray_max;
        self.bars[i].render(&self.g, &mut self.icons, &self.state, &self.sys.snap, &tray, tray_max, false);
    }

    /// Чи на цьому моніторі вікно на весь екран через Alt+F (тоді бар не має його перекривати).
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
                log::info("під'єднався до ядра");
                self.connected = true;
                unsafe {
                    let _ = KillTimer(Some(hidden()), T_ORPHAN);
                }
            }
            Inbox::Disconnected => {
                log::warn("ядро від'єдналось");
                self.connected = false;
                // ядро могли перезапустити — чекаємо 15 с, потім виходимо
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
                self.update_visibility();
                self.render(false);
            }
            Inbox::Event(Event::Launcher) => {
                if let Some(l) = self.launcher.as_mut() {
                    l.toggle(&self.g, &mut self.icons, &self.state);
                }
            }
            Inbox::Wake => {
                if let Some(l) = self.launcher.as_mut() {
                    l.catalog_ready(&self.g, &mut self.icons, &self.state);
                }
                // закріплені програми доку шукаються в каталозі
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
            // події хуків і відповіді tessel-msg оболонці не надсилаються (вона не підписується)
            Inbox::Event(_) => {}
        }
    }

    fn on_timer(&mut self, id: usize) {
        match id {
            T_FAST => {
                self.sys.poll_fast();
                self.render(false);
            }
            T_SLOW => {
                self.sys.poll_slow();
                let stamp = config_stamp(&self.cfg);
                if stamp != self.cfg_stamp {
                    let (cfg, warnings) = crate::config::Config::load();
                    for w in warnings {
                        log::warn(w);
                    }
                    log::info("оболонка: конфіг змінився — перебудовую бар і док");
                    if let Err(e) = crate::theme::apply(&cfg) {
                        log::warn(format!("тема: {e}"));
                    }
                    // новий список файлів (include і тема могли змінитись)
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
                    log::warn("ядра немає 15 с — виходжу");
                    self.quit();
                }
            _ => {}
        }
    }

    fn on_win_event(&mut self, ev: u32, h: isize) {
        match ev {
            EVENT_OBJECT_NAMECHANGE => {
                // перемальовуємо лише якщо змінився заголовок вікна, яке показує бар
                let shown = self.state.monitors.iter().any(|m| {
                    self.state.workspaces.get(m.ws.wrapping_sub(1)).and_then(|w| w.focus) == Some(h)
                });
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
        // координати колеса — екранні; вікно бару стоїть у (rect.x, верх смуги)
        let mut wr = RECT::default();
        let top = unsafe { GetWindowRect(b.hwnd, &mut wr) }.map(|_| wr.top).unwrap_or(b.mon.rect.y);
        let act = b.wheel(sx - b.mon.rect.x, sy - top, delta > 0);
        self.bar_action(i, act);
    }

    /// Виконати дію модуля бару.
    fn bar_action(&mut self, i: usize, act: modules::Action) {
        use modules::Action;
        let mon = self.bars[i].core_index(&self.state);
        match act {
            Action::None => {}
            Action::Launcher => {
                if let Some(l) = self.launcher.as_mut() {
                    l.toggle(&self.g, &mut self.icons, &self.state);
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

    // ---------- док ----------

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
                log::info(format!("док: запуск {}", it.name));
                run_target(l, false);
            }
            return;
        }
        if it.windows.is_empty() {
            return;
        }
        let target = if button == WM_RBUTTONUP {
            // права кнопка — по колу в зворотному напрямку
            let cur = self.state.focused.and_then(|f| it.windows.iter().position(|w| *w == f));
            let n = it.windows.len();
            it.windows[cur.map(|c| (c + n - 1) % n).unwrap_or(n - 1)]
        } else if it.focused {
            // уже тут — наступне вікно цієї програми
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
        log::info("оболонка: вихід");
        modules::shutdown();
        for b in &mut self.bars {
            b.destroy();
        }
        for d in &mut self.docks {
            d.destroy();
        }
        if let Some(l) = self.launcher.as_mut() {
            l.hide(false);
        }
        tray::stop();
        unsafe { PostQuitMessage(0) };
    }
}

fn hidden() -> HWND {
    win::hwnd(HIDDEN.load(Ordering::SeqCst))
}

/// Натиснути й відпустити комбінацію (Win+A тощо).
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

/// Запустити програму (ми й так без прав адміністратора).
pub fn run(cmd: &str) {
    run_target(cmd, false);
}

/// Запустити файл, ярлик, shell:AppsFolder\..., URL або команду; `admin` — через «runas».
pub fn run_target(cmd: &str, admin: bool) {
    let (file, args) = if cmd.starts_with("shell:") || cmd.contains("://") {
        (cmd.to_string(), String::new())
    } else {
        crate::launch::split_command(cmd)
    };
    run_file(&file, &args, admin);
}

/// Запустити / відкрити файл, папку чи ярлик як є (шлях не ділиться на слова).
pub fn run_file(file: &str, args: &str, admin: bool) {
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
            log::warn(format!("не вдалося запустити «{cmd}»: {e}"));
        }
    }
}

/// Точка входу процесу оболонки.
pub fn main() {
    // ядро передає шлях до свого конфігу (TESSEL_CONFIG у дочірній процес може не дійти)
    let args: Vec<String> = std::env::args().collect();
    if let Some(i) = args.iter().position(|a| a == "--config")
        && let Some(p) = args.get(i + 1)
    {
        // SAFETY: ще один потік, змінні середовища ніхто не читає паралельно
        unsafe { std::env::set_var("TESSEL_CONFIG", p) };
    }
    log::init("tessel-shell");
    std::panic::set_hook(Box::new(|p| log::error(format!("ПАНІКА: {p}"))));
    unsafe {
        use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject};
        let Ok(m) = CreateMutexW(None, true, w!("Local\\tessel-shell")) else {
            log::error("м'ютекс оболонки не створився");
            return;
        };
        if GetLastError() == ERROR_ALREADY_EXISTS {
            // попередня оболонка може ще завершуватись (перезапуск ядра) — чекаємо, поки звільнить
            let r = WaitForSingleObject(m, 10_000);
            if r != WAIT_OBJECT_0 && r != WAIT_ABANDONED {
                log::warn("оболонка вже запущена — виходжу");
                return;
            }
            log::info("попередня оболонка завершилась — стартую");
        }

        let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(
            windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        );
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_APARTMENTTHREADED);
    }
    log::info(format!("===== старт оболонки tessel {} =====", env!("CARGO_PKG_VERSION")));

    // приховане вікно: таймери, IPC, зміни моніторів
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
        .expect("приховане вікно");
        HIDDEN.store(win::val(h), Ordering::SeqCst);
        // дозволити ядру (адмін) надіслати WM_CLOSE при завершенні
        let _ = ChangeWindowMessageFilterEx(h, WM_CLOSE, MSGFLT_ALLOW, None);
    }

    let Some(app) = App::new() else {
        log::error("оболонка не змогла стартувати");
        return;
    };
    let want_tray = app.cfg.bar.enabled && app.cfg.bar.tray;
    APP.with(|a| *a.borrow_mut() = Some(app));
    if want_tray {
        tray::start(hidden());
    }
    std::thread::Builder::new().name("ipc".into()).spawn(ipc_thread).expect("потік IPC");

    unsafe {
        SetTimer(Some(hidden()), T_FAST, 250, None);
        SetTimer(Some(hidden()), T_SLOW, 2000, None);
        // якщо ядро так і не з'явиться — не висіти вічно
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
    log::info("оболонка: процес завершується");
}
