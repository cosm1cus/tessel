//! Конфіг TOML, команди і гарячі клавіші.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use serde::Deserialize;

use crate::layout::Dir;
use crate::layout::{LayoutKind, Side};

pub const DEFAULT: &str = include_str!("../config/default.toml");

static VERBOSE: AtomicBool = AtomicBool::new(false);

pub fn verbose() -> bool {
    VERBOSE.load(Ordering::Relaxed)
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct General {
    pub hide_taskbar: bool,
    pub workspace_back_and_forth: bool,
    /// true — Alt+N тягне воркспейс на поточний монітор (обмін); false — як в i3/Hyprland.
    pub workspace_on_current_monitor: bool,
    pub game_mode: bool,
    pub verbose_log: bool,
    pub mouse_follows_focus: bool,
    /// Запускати оболонку (бар, док, лаунчер) разом із ядром.
    pub shell: bool,
}

impl Default for General {
    fn default() -> Self {
        General {
            hide_taskbar: true,
            workspace_back_and_forth: false,
            workspace_on_current_monitor: false,
            game_mode: true,
            verbose_log: false,
            mouse_follows_focus: true,
            shell: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Gaps {
    pub inner: i32,
    pub outer: i32,
    /// Одне тайлове вікно на воркспейсі — без відступів (як no_gaps_when_only у Hyprland).
    pub smart_gaps: bool,
    /// Перевизначення для воркспейсів: `[gaps.workspace.3] inner = 0`.
    pub workspace: HashMap<String, GapOverride>,
    /// Перевизначення для моніторів: `[gaps.monitor.DISPLAY2] outer = 20` ("primary", "2", частина імені).
    pub monitor: HashMap<String, GapOverride>,
}

impl Default for Gaps {
    fn default() -> Self {
        Gaps { inner: 8, outer: 8, smart_gaps: false, workspace: HashMap::new(), monitor: HashMap::new() }
    }
}

/// Відступи для окремого воркспейсу / монітора; не задане — із загальних.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(default)]
pub struct GapOverride {
    pub inner: Option<i32>,
    pub outer: Option<i32>,
}

impl Gaps {
    /// (inner, outer) у px при 100% для воркспейсу `ws` (0..9) на моніторі, який
    /// підходить під ключі `[gaps.monitor]` за `mon_matches`. Пріоритет: воркспейс > монітор > загальні.
    pub fn resolve(&self, ws: usize, mon_matches: impl Fn(&str) -> bool) -> (i32, i32) {
        let (mut inner, mut outer) = (self.inner, self.outer);
        // ключі сортуємо, щоб результат не залежав від порядку в HashMap
        let mut keys: Vec<&String> = self.monitor.keys().collect();
        keys.sort();
        if let Some(o) = keys.into_iter().find(|k| mon_matches(k)).and_then(|k| self.monitor.get(k)) {
            inner = o.inner.unwrap_or(inner);
            outer = o.outer.unwrap_or(outer);
        }
        if let Some(o) = self.workspace.iter().find(|(k, _)| k.trim().parse::<usize>().ok() == Some(ws + 1)).map(|(_, o)| o) {
            inner = o.inner.unwrap_or(inner);
            outer = o.outer.unwrap_or(outer);
        }
        (inner.max(0), outer.max(0))
    }
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct Reserve {
    pub top: i32,
    pub bottom: i32,
}

/// Рамка навколо вікна у фокусі (DWM, Windows 11).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BorderCfg {
    pub enabled: bool,
    /// Колір "#rrggbb".
    pub color: String,
}

impl Default for BorderCfg {
    fn default() -> Self {
        BorderCfg { enabled: true, color: "#7fe9ff".into() }
    }
}

impl BorderCfg {
    /// COLORREF (0x00bbggrr) або None, якщо колір не розібрався.
    pub fn colorref(&self) -> Option<u32> {
        let h = self.color.trim().trim_start_matches('#');
        let v = u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6)?;
        let (r, g, b) = ((v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff);
        Some(r | (g << 8) | (b << 16))
    }
}

/// Ефекти вікон: анімація тайлів і прозорість вікон без фокусу.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct EffectsCfg {
    /// Тривалість анімації переміщення тайлів, мс; 0 — без анімації.
    pub animation_ms: u32,
    /// Непрозорість вікон без фокусу: 1.0 — вимкнено, 0.9 — трохи прозорі.
    pub inactive_opacity: f32,
    /// Програми (exe), які завжди лишаються непрозорими.
    pub opacity_ignore: Vec<String>,
}

impl Default for EffectsCfg {
    fn default() -> Self {
        EffectsCfg { animation_ms: 180, inactive_opacity: 0.9, opacity_ignore: vec![] }
    }
}

impl EffectsCfg {
    /// Альфа для вікон без фокусу (255 — прозорість вимкнена).
    pub fn inactive_alpha(&self) -> u8 {
        (self.inactive_opacity.clamp(0.3, 1.0) * 255.0).round() as u8
    }

    pub fn opacity_ignored(&self, exe: &str) -> bool {
        self.opacity_ignore.iter().any(|e| e.eq_ignore_ascii_case(exe))
    }
}

pub use crate::shell::bar_cfg::BarCfg;

/// Док оболонки.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DockCfg {
    pub enabled: bool,
    /// Закріплені програми: назва з меню «Пуск» ("Firefox"), exe ("wt.exe") або AUMID.
    pub pinned: Vec<String>,
    /// true — ховати і показувати, коли миша біля нижнього краю; false — резервувати місце.
    pub autohide: bool,
    /// Розмір іконки, px при 100%.
    pub icon_size: f32,
    /// "all" — на кожному моніторі, "primary" — лише на головному.
    pub monitors: String,
    /// Збільшення іконок під мишею (1.0 — вимкнено).
    pub magnify: f32,
}

impl Default for DockCfg {
    fn default() -> Self {
        DockCfg { enabled: true, pinned: vec![], autohide: false, icon_size: 40.0, monitors: "all".into(), magnify: 1.35 }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct LayoutCfg {
    pub split_ratio: f32,
    pub resize_step: f32,
    /// Розкладка воркспейсів за замовчуванням: "dwindle" | "master".
    pub default: LayoutKind,
    /// Частка головного вікна в розкладці master.
    pub master_ratio: f32,
    /// Скільки головних вікон.
    pub master_count: usize,
    /// Де головні: "left" | "right" | "top" | "bottom".
    pub master_side: Side,
    /// Розкладка окремих воркспейсів: `[layout.workspace] "2" = "master"`.
    pub workspace: HashMap<String, LayoutKind>,
}

impl Default for LayoutCfg {
    fn default() -> Self {
        LayoutCfg {
            split_ratio: 0.5,
            resize_step: 0.05,
            default: LayoutKind::Dwindle,
            master_ratio: 0.55,
            master_count: 1,
            master_side: Side::Left,
            workspace: HashMap::new(),
        }
    }
}

impl LayoutCfg {
    /// Розкладка воркспейсу `ws` (0..9) за конфігом.
    pub fn kind_for(&self, ws: usize) -> LayoutKind {
        self.workspace
            .iter()
            .find(|(k, _)| k.trim().parse::<usize>().ok() == Some(ws + 1))
            .map(|(_, v)| *v)
            .unwrap_or(self.default)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RuleAction {
    Tile,
    Float,
    Ignore,
}

/// Правило вікна. `match_*` — підрядок без урахування регістру або регулярний вираз
/// з префіксом `re:` (`match_title = "re:^Picture-in-Picture$"`; регістр — `(?i)`).
#[derive(Debug, Clone, Deserialize)]
pub struct Rule {
    pub match_exe: Option<String>,
    pub match_class: Option<String>,
    pub match_title: Option<String>,
    pub action: Option<RuleAction>,
    pub workspace: Option<usize>,
    /// Відкривати на воркспейсі, показаному на цьому моніторі ("primary", "2", "DISPLAY2").
    pub monitor: Option<String>,
    /// Розмір плаваючого вікна: "800x600" (px при 100%) або "60%x70%" (від робочої області).
    pub size: Option<String>,
    /// Позиція плаваючого вікна: "center" або "x,y" (px при 100% чи "10%,5%" від робочої області).
    pub position: Option<String>,
    /// Непрозорість вікна у фокусі (0.3…1).
    pub opacity_active: Option<f32>,
    /// Непрозорість вікна без фокусу (замість `[effects] inactive_opacity`).
    pub opacity_inactive: Option<f32>,
    /// Без анімацій.
    #[serde(default)]
    pub no_anim: bool,
    /// Без рамки (ні кольору DWM, ні оверлею).
    #[serde(default)]
    pub no_border: bool,
    /// Завжди непрозоре.
    #[serde(default)]
    pub no_opacity: bool,
    /// Одразу на весь монітор (як Alt+F).
    #[serde(default)]
    pub fullscreen: bool,
    /// Оформлення DWM: `decor = { corners = "square", dark_title = true, backdrop = "mica" }`.
    pub decor: Option<crate::decor::WinDecor>,
    /// Скомпільовані `re:` вирази (заповнює `compile`).
    #[serde(skip)]
    re: [Option<regex::Regex>; 3],
}

impl Rule {
    /// Скомпілювати регулярні вирази і перевірити значення. Повертає попередження для лога
    /// (поле з поганим виразом нічого не збігає, поганий розмір / позиція ігноруються).
    pub fn compile(&mut self) -> Vec<String> {
        let mut w = vec![];
        for (i, p) in [&self.match_exe, &self.match_class, &self.match_title].into_iter().enumerate() {
            self.re[i] = None;
            if let Some(src) = p.as_deref().and_then(|p| p.strip_prefix("re:")) {
                match regex::Regex::new(src) {
                    Ok(r) => self.re[i] = Some(r),
                    Err(e) => w.push(format!("[[rules]]: поганий регулярний вираз «{src}»: {e}")),
                }
            }
        }
        if let Some(s) = &self.size
            && parse_size(s).is_none()
        {
            w.push(format!("[[rules]]: size = «{s}» — потрібно \"800x600\" або \"60%x70%\""));
        }
        if let Some(p) = &self.position
            && !p.trim().eq_ignore_ascii_case("center")
            && parse_position(p).is_none()
        {
            w.push(format!("[[rules]]: position = «{p}» — потрібно \"center\" або \"x,y\""));
        }
        w
    }

    pub fn matches(&self, exe: &str, class: &str, title: &str) -> bool {
        let m = |pat: &Option<String>, re: &Option<regex::Regex>, val: &str| match pat {
            None => true,
            Some(p) => match p.strip_prefix("re:") {
                Some(src) => match re {
                    Some(r) => r.is_match(val),
                    None => regex::Regex::new(src).map(|r| r.is_match(val)).unwrap_or(false),
                },
                None => val.to_lowercase().contains(&p.to_lowercase()),
            },
        };
        let any = self.match_exe.is_some() || self.match_class.is_some() || self.match_title.is_some();
        any && m(&self.match_exe, &self.re[0], exe)
            && m(&self.match_class, &self.re[1], class)
            && m(&self.match_title, &self.re[2], title)
    }
}

/// Розмір або позиція з правила: пара чисел у px (при 100%) або відсотках.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Dim {
    Px(i32),
    Pct(f32),
}

impl Dim {
    fn parse(s: &str) -> Option<Dim> {
        let s = s.trim();
        match s.strip_suffix('%') {
            Some(p) => p.trim().parse::<f32>().ok().filter(|v| v.is_finite()).map(Dim::Pct),
            None => s.parse::<i32>().ok().map(Dim::Px),
        }
    }

    /// У фізичних пікселях: `full` — розмір робочої області, `scale` — px при 100% → фізичні.
    pub fn resolve(self, full: i32, scale: impl Fn(i32) -> i32) -> i32 {
        match self {
            Dim::Px(v) => scale(v),
            Dim::Pct(p) => (full as f32 * p / 100.0).round() as i32,
        }
    }
}

/// "800x600" / "60%x70%".
pub fn parse_size(s: &str) -> Option<(Dim, Dim)> {
    let (w, h) = s.split_once(['x', 'X', '*'])?;
    Some((Dim::parse(w)?, Dim::parse(h)?))
}

/// "x,y" / "10%,5%". "center" розбирає викликач.
pub fn parse_position(s: &str) -> Option<(Dim, Dim)> {
    let (x, y) = s.split_once([',', ' '])?;
    Some((Dim::parse(x)?, Dim::parse(y)?))
}

#[derive(Debug, Clone, Deserialize)]
struct RawConfig {
    #[serde(default)]
    general: General,
    #[serde(default)]
    gaps: Gaps,
    #[serde(default)]
    reserve: Reserve,
    #[serde(default)]
    layout: LayoutCfg,
    #[serde(default)]
    rules: Vec<Rule>,
    #[serde(default)]
    border: BorderCfg,
    #[serde(default)]
    effects: EffectsCfg,
    /// Назва теми: вбудована ("neon") або файл `themes\<назва>.toml` поруч із конфігом.
    #[serde(default)]
    theme: Option<String>,
    /// Перевизначення стилів поверх теми: `[style.bar]`, `[style.launcher]`…
    #[serde(default)]
    style: toml::Table,
    #[serde(default)]
    launcher: crate::shell::launcher_cfg::LauncherCfg,
    #[serde(default)]
    hooks: crate::hooks::HooksCfg,
    /// Розбирається окремо (`DecorCfg::from_value`): зламана секція не ламає весь конфіг.
    #[serde(default)]
    decor: Option<toml::Value>,
    #[serde(default)]
    bar: BarCfg,
    #[serde(default)]
    dock: DockCfg,
    /// Гарячі клавіші "alt+h" = "focus left" і підмапи `[keys.submap.<назва>]`.
    #[serde(default)]
    keys: toml::Table,
    /// Закріплення воркспейсів за моніторами: "6" = "2" / "primary" / "DISPLAY2".
    #[serde(default)]
    workspaces: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Command {
    Focus(Dir),
    Move(Dir),
    Resize(Dir),
    Workspace(usize),
    WorkspacePrev,
    WorkspaceNext,
    MoveToWorkspace(usize),
    MoveWorkspaceToMonitor(Dir),
    ToggleSplit,
    ToggleFloat,
    Fullscreen,
    Close,
    Exec(String),
    /// Показати / сховати лаунчер.
    Launcher,
    /// Показати / сховати scratchpad (special workspace у Hyprland).
    Scratchpad,
    /// Сховати вікно у фокусі в scratchpad.
    MoveToScratchpad,
    Reload,
    Pause,
    Quit,
    /// Розкладка поточного воркспейсу; `None` — перемкнути dwindle ↔ master.
    Layout(Option<LayoutKind>),
    /// Частка головного вікна (master): `relative` — додати до поточної.
    MasterRatio { value: f32, relative: bool },
    /// Кількість головних вікон (master).
    MasterCount { value: i32, relative: bool },
    /// Увійти в підмапу клавіш (None — вийти: `submap reset`).
    Submap(Option<String>),
    /// Фокус на конкретне вікно: за HWND або за exe (повторно — наступне вікно цієї програми).
    FocusWindow(WinTarget),
    /// Перенести вікно у фокусі на монітор: номер (1…) або сусідній у напрямку.
    MoveToMonitor(MonTarget),
    /// Виконати рядок через `cmd /c` без вікна консолі (від імені користувача, не адміна).
    ExecShell(String),
    /// Показати коротке повідомлення на екрані.
    Notify(String),
}

/// Ціль `focus-window`.
#[derive(Debug, Clone, PartialEq)]
pub enum WinTarget {
    Hwnd(isize),
    /// Ім'я exe без урахування регістру; «.exe» можна не писати.
    Exe(String),
}

/// Ціль `move-to-monitor`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MonTarget {
    /// 1…
    Index(usize),
    Dir(Dir),
}

/// HWND як десяткове число або 0x…
pub fn parse_hwnd(s: &str) -> Option<isize> {
    let s = s.trim();
    let v = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => isize::from_str_radix(h, 16).ok()?,
        None => s.parse::<isize>().ok()?,
    };
    (v != 0).then_some(v)
}

/// "+0.05" / "-0.05" — відносно, "0.6" — абсолютно.
fn parse_adjust<T: std::str::FromStr>(a: &str) -> Option<(T, bool)> {
    let a = a.trim();
    let relative = a.starts_with('+') || a.starts_with('-');
    let v = a.strip_prefix('+').unwrap_or(a).parse::<T>().ok()?;
    Some((v, relative))
}

pub fn parse_command(s: &str) -> Result<Command, String> {
    let s = s.trim();
    let (head, arg) = match s.split_once(char::is_whitespace) {
        Some((h, a)) => (h, a.trim()),
        None => (s, ""),
    };
    let dir = |a: &str| match a {
        "left" => Ok(Dir::Left),
        "right" => Ok(Dir::Right),
        "up" => Ok(Dir::Up),
        "down" => Ok(Dir::Down),
        _ => Err(format!("невідомий напрям «{a}»")),
    };
    let ws = |a: &str| match a.parse::<usize>() {
        Ok(n) if (1..=9).contains(&n) => Ok(n),
        _ => Err(format!("воркспейс має бути 1–9, а не «{a}»")),
    };
    Ok(match head {
        "focus" => Command::Focus(dir(arg)?),
        "move" => Command::Move(dir(arg)?),
        "resize" => Command::Resize(dir(arg)?),
        "workspace" => match arg {
            "prev" => Command::WorkspacePrev,
            "next" => Command::WorkspaceNext,
            a => Command::Workspace(ws(a)?),
        },
        "move-to-workspace" => Command::MoveToWorkspace(ws(arg)?),
        "move-workspace-to-monitor" => Command::MoveWorkspaceToMonitor(dir(arg)?),
        "toggle-split" => Command::ToggleSplit,
        "toggle-float" => Command::ToggleFloat,
        "fullscreen" => Command::Fullscreen,
        "close" => Command::Close,
        "exec" if !arg.is_empty() => Command::Exec(arg.to_string()),
        "launcher" => Command::Launcher,
        "scratchpad" => Command::Scratchpad,
        "move-to-scratchpad" => Command::MoveToScratchpad,
        "reload" => Command::Reload,
        "pause" => Command::Pause,
        "quit" => Command::Quit,
        "layout" => match arg {
            "" | "toggle" => Command::Layout(None),
            a => Command::Layout(Some(
                LayoutKind::parse(a).ok_or_else(|| format!("розкладка має бути dwindle | master | toggle, а не «{a}»"))?,
            )),
        },
        "master-ratio" => match parse_adjust::<f32>(arg) {
            Some((value, relative)) if value.is_finite() => Command::MasterRatio { value, relative },
            _ => return Err(format!("master-ratio: потрібно «+0.05», «-0.05» або «0.6», а не «{arg}»")),
        },
        "master-count" => match parse_adjust::<i32>(arg) {
            Some((value, relative)) => Command::MasterCount { value, relative },
            None => return Err(format!("master-count: потрібно «+1», «-1» або «2», а не «{arg}»")),
        },
        "submap" => match arg {
            "" => return Err("submap: потрібна назва підмапи або reset".into()),
            "reset" => Command::Submap(None),
            a => Command::Submap(Some(a.to_string())),
        },
        "focus-window" if !arg.is_empty() => Command::FocusWindow(match parse_hwnd(arg) {
            Some(h) => WinTarget::Hwnd(h),
            None => WinTarget::Exe(arg.to_string()),
        }),
        "move-to-monitor" => Command::MoveToMonitor(match arg.parse::<usize>() {
            Ok(n) if n >= 1 => MonTarget::Index(n),
            Ok(_) => return Err("монітори рахуються з 1".into()),
            Err(_) => MonTarget::Dir(dir(arg)?),
        }),
        "exec-shell" if !arg.is_empty() => Command::ExecShell(arg.to_string()),
        "notify" if !arg.is_empty() => Command::Notify(arg.to_string()),
        _ => return Err(format!("невідома команда «{s}»")),
    })
}

/// Модифікатори гарячої клавіші (Alt — завжди лише лівий).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Mods {
    pub alt: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub win: bool,
}

/// Клавіша: скан-код + прапор extended (стрілки тощо).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Key {
    pub scan: u32,
    pub extended: bool,
}

pub fn key_by_name(name: &str) -> Option<Key> {
    let k = |scan: u32| Some(Key { scan, extended: false });
    let e = |scan: u32| Some(Key { scan, extended: true });
    let n = name.to_lowercase();
    if n.len() == 1 {
        let c = n.chars().next().unwrap();
        let scan = match c {
            '1'..='9' => 0x02 + (c as u32 - '1' as u32),
            '0' => 0x0B,
            '-' => 0x0C,
            '=' => 0x0D,
            'q' => 0x10,
            'w' => 0x11,
            'e' => 0x12,
            'r' => 0x13,
            't' => 0x14,
            'y' => 0x15,
            'u' => 0x16,
            'i' => 0x17,
            'o' => 0x18,
            'p' => 0x19,
            '[' => 0x1A,
            ']' => 0x1B,
            'a' => 0x1E,
            's' => 0x1F,
            'd' => 0x20,
            'f' => 0x21,
            'g' => 0x22,
            'h' => 0x23,
            'j' => 0x24,
            'k' => 0x25,
            'l' => 0x26,
            ';' => 0x27,
            '\'' => 0x28,
            '`' => 0x29,
            '\\' => 0x2B,
            'z' => 0x2C,
            'x' => 0x2D,
            'c' => 0x2E,
            'v' => 0x2F,
            'b' => 0x30,
            'n' => 0x31,
            'm' => 0x32,
            ',' => 0x33,
            '.' => 0x34,
            '/' => 0x35,
            _ => return None,
        };
        return k(scan);
    }
    match n.as_str() {
        "space" => k(0x39),
        "enter" | "return" => k(0x1C),
        "tab" => k(0x0F),
        "esc" | "escape" => k(0x01),
        "backspace" => k(0x0E),
        "minus" => k(0x0C),
        "equal" => k(0x0D),
        "left" => e(0x4B),
        "right" => e(0x4D),
        "up" => e(0x48),
        "down" => e(0x50),
        "home" => e(0x47),
        "end" => e(0x4F),
        "pageup" => e(0x49),
        "pagedown" => e(0x51),
        "delete" => e(0x53),
        f if f.starts_with('f') => {
            let n: u32 = f[1..].parse().ok()?;
            match n {
                1..=10 => k(0x3B + n - 1),
                11 => k(0x57),
                12 => k(0x58),
                _ => None,
            }
        }
        _ => None,
    }
}

pub fn parse_hotkey(s: &str) -> Result<(Mods, Key), String> {
    let (mods, key) = parse_combo(s)?;
    if !mods.alt {
        return Err(format!("«{s}»: поки що підтримуються лише комбінації з Alt"));
    }
    Ok((mods, key))
}

/// Комбінація клавіш без вимоги Alt (для підмап: "h", "shift+h", "esc").
pub fn parse_combo(s: &str) -> Result<(Mods, Key), String> {
    let mut mods = Mods::default();
    let mut key = None;
    // "alt++" неможливий, тож просто ділимо по '+'
    for part in s.split('+').map(|p| p.trim().to_lowercase()) {
        match part.as_str() {
            "alt" => mods.alt = true,
            "shift" => mods.shift = true,
            "ctrl" | "control" => mods.ctrl = true,
            "win" | "super" => mods.win = true,
            other => {
                if key.is_some() {
                    return Err(format!("дві клавіші в «{s}»"));
                }
                key = Some(key_by_name(other).ok_or_else(|| format!("невідома клавіша «{other}» у «{s}»"))?);
            }
        }
    }
    Ok((mods, key.ok_or_else(|| format!("немає клавіші в «{s}»"))?))
}

#[derive(Debug, Clone)]
pub struct Config {
    pub general: General,
    pub gaps: Gaps,
    pub reserve: Reserve,
    pub layout: LayoutCfg,
    pub rules: Vec<Rule>,
    pub bindings: HashMap<(Mods, Key), Command>,
    pub border: BorderCfg,
    pub effects: EffectsCfg,
    /// Назва теми ("neon" — вбудована).
    pub theme: String,
    /// Сирі `[style.*]` з конфігу (накладаються на секції теми).
    pub style: toml::Table,
    pub launcher: crate::shell::launcher_cfg::LauncherCfg,
    pub hooks: crate::hooks::HooksCfg,
    pub decor: crate::decor::DecorCfg,
    pub bar: BarCfg,
    pub dock: DockCfg,
    /// Воркспейс (0..9) → монітор, за яким він закріплений (як `workspace N output X` в i3).
    pub pinned: [Option<String>; 9],
    /// Файли конфігу: сам config.toml і всі `include` (для гарячого перечитування).
    pub files: Vec<PathBuf>,
    /// Підмапи клавіш (`[keys.submap.<назва>]`): назва → клавіші.
    pub submaps: HashMap<String, HashMap<(Mods, Key), Command>>,
}

/// Розбирає `[keys.submap]`: кожна підтаблиця — підмапа "клавіша" = "команда".
fn parse_submaps(v: &toml::Value, warnings: &mut Vec<String>) -> HashMap<String, HashMap<(Mods, Key), Command>> {
    let mut out = HashMap::new();
    let Some(t) = v.as_table() else {
        warnings.push("[keys.submap]: очікується таблиця [keys.submap.<назва>]".into());
        return out;
    };
    for (name, keys) in t {
        let Some(keys) = keys.as_table() else {
            warnings.push(format!("[keys.submap.{name}]: очікується таблиця \"клавіша\" = \"команда\""));
            continue;
        };
        let mut b = HashMap::new();
        for (k, v) in keys {
            let Some(v) = v.as_str() else {
                warnings.push(format!("[keys.submap.{name}]: «{k}» — команда має бути рядком"));
                continue;
            };
            match (parse_combo(k), parse_command(v)) {
                (Ok(hk), Ok(cmd)) => {
                    b.insert(hk, cmd);
                }
                (Err(e), _) | (_, Err(e)) => warnings.push(format!("[keys.submap.{name}]: {e}")),
            }
        }
        out.insert(name.clone(), b);
    }
    out
}

pub fn config_path() -> PathBuf {
    // для автотестів: TESSEL_CONFIG=шлях до іншого конфігу
    if let Some(p) = std::env::var_os("TESSEL_CONFIG") {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("tessel").join("config.toml")
}

/// Глибоке злиття: таблиці зливаються рекурсивно, решта (числа, рядки, масиви) замінюється.
pub fn deep_merge(base: &mut toml::Table, over: toml::Table) {
    for (k, v) in over {
        match (base.get_mut(&k), v) {
            (Some(toml::Value::Table(b)), toml::Value::Table(o)) => deep_merge(b, o),
            (_, v) => {
                base.insert(k, v);
            }
        }
    }
}

/// Розкрити `include = ["a.toml", …]` у таблиці конфігу: файли (шляхи відносно `dir`) зливаються
/// по черзі, кожен наступний поверх попереднього, а сама таблиця — останньою (вона виграє).
/// Вкладені include працюють; цикли й відсутні чи зламані файли — попередження і пропуск.
fn expand_includes(
    mut table: toml::Table,
    dir: Option<&Path>,
    stack: &mut Vec<PathBuf>,
    files: &mut Vec<PathBuf>,
    warnings: &mut Vec<String>,
) -> toml::Table {
    let names: Vec<String> = match table.remove("include") {
        None => return table,
        Some(toml::Value::String(s)) => vec![s],
        Some(toml::Value::Array(a)) => a
            .into_iter()
            .filter_map(|v| match v {
                toml::Value::String(s) => Some(s),
                v => {
                    warnings.push(format!("include: {v} — потрібен рядок зі шляхом"));
                    None
                }
            })
            .collect(),
        Some(v) => {
            warnings.push(format!("include = {v} — потрібен список файлів, напр. [\"keys.toml\"]"));
            return table;
        }
    };
    let Some(dir) = dir else {
        warnings.push("include: невідомо, де шукати файли (конфіг не з файлу) — пропущено".into());
        return table;
    };
    let mut merged = toml::Table::new();
    for name in names {
        let p = dir.join(name.trim());
        let key = std::fs::canonicalize(&p).unwrap_or_else(|_| p.clone());
        if stack.contains(&key) {
            warnings.push(format!("include «{name}»: цикл ({} уже підключено вище) — пропущено", p.display()));
            continue;
        }
        files.push(p.clone());
        let text = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) => {
                warnings.push(format!("include «{name}»: не вдалося прочитати {}: {e}", p.display()));
                continue;
            }
        };
        // окремий розбір файлу — щоб помилка мала рядок і стовпчик саме цього файлу
        if let Err(e) = toml::from_str::<RawConfig>(&text) {
            warnings.push(format!("include «{name}» ({}): помилка TOML: {e} — файл пропущено", p.display()));
            continue;
        }
        let Ok(t) = toml::from_str::<toml::Table>(&text) else { continue };
        stack.push(key);
        let t = expand_includes(t, p.parent(), stack, files, warnings);
        stack.pop();
        deep_merge(&mut merged, t);
    }
    deep_merge(&mut merged, table);
    merged
}

impl Config {
    pub fn parse(text: &str) -> Result<(Config, Vec<String>), String> {
        Config::parse_at(text, None)
    }

    /// Як `parse`, але текст — це файл `path`: його `include = [...]` шукаються поруч із ним.
    /// `files` у результаті — `path` і всі підключені файли.
    pub fn parse_at(text: &str, path: Option<&Path>) -> Result<(Config, Vec<String>), String> {
        let mut raw: RawConfig = toml::from_str(text).map_err(|e| format!("помилка TOML: {e}"))?;
        let mut warnings = vec![];
        let mut files: Vec<PathBuf> = path.map(Path::to_path_buf).into_iter().collect();
        let table: toml::Table = toml::from_str(text).map_err(|e| format!("помилка TOML: {e}"))?;
        if table.contains_key("include") {
            let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            let mut stack: Vec<PathBuf> = path.map(canon).into_iter().collect();
            let merged = expand_includes(table, path.and_then(Path::parent), &mut stack, &mut files, &mut warnings);
            raw = toml::Value::Table(merged).try_into().map_err(|e| format!("помилка конфігу після include: {e}"))?;
        }
        warnings.extend(raw.bar.warnings.iter().cloned());
        let mut bindings = HashMap::new();
        let mut submaps = HashMap::new();
        for (k, v) in &raw.keys {
            if k == "submap" {
                submaps = parse_submaps(v, &mut warnings);
                continue;
            }
            let Some(v) = v.as_str() else {
                warnings.push(format!("[keys]: «{k}» — команда має бути рядком"));
                continue;
            };
            match (parse_hotkey(k), parse_command(v)) {
                (Ok(hk), Ok(cmd)) => {
                    bindings.insert(hk, cmd);
                }
                (Err(e), _) | (_, Err(e)) => warnings.push(e),
            }
        }
        let mut pinned: [Option<String>; 9] = Default::default();
        for (k, v) in &raw.workspaces {
            match k.trim().parse::<usize>() {
                Ok(n) if (1..=9).contains(&n) && !v.trim().is_empty() => pinned[n - 1] = Some(v.trim().to_string()),
                _ => warnings.push(format!("[workspaces]: «{k}» = «{v}» — потрібно \"1\"…\"9\" = \"монітор\"")),
            }
        }
        VERBOSE.store(raw.general.verbose_log, Ordering::Relaxed);
        let decor = crate::decor::DecorCfg::from_value(raw.decor, &mut warnings);
        let mut rules = raw.rules;
        for r in &mut rules {
            warnings.extend(r.compile());
        }
        for k in raw.gaps.workspace.keys().chain(raw.layout.workspace.keys()) {
            if !matches!(k.trim().parse::<usize>(), Ok(1..=9)) {
                warnings.push(format!("[gaps.workspace] / [layout.workspace]: «{k}» — потрібно \"1\"…\"9\""));
            }
        }
        Ok((
            Config {
                general: raw.general,
                gaps: raw.gaps,
                reserve: raw.reserve,
                layout: raw.layout,
                rules,
                bindings,
                border: raw.border,
                effects: raw.effects,
                theme: raw.theme.unwrap_or_else(|| "neon".into()),
                style: raw.style,
                launcher: raw.launcher,
                hooks: raw.hooks,
                decor,
                bar: raw.bar,
                dock: raw.dock,
                pinned,
                submaps,
                files,
            },
            warnings,
        ))
    }

    /// Читає конфіг користувача; якщо його немає — створює з типового.
    /// Якщо конфіг зламаний — повертає типовий і текст помилки.
    pub fn load() -> (Config, Vec<String>) {
        let path = config_path();
        if !path.exists() {
            if let Some(dir) = path.parent() {
                let _ = std::fs::create_dir_all(dir);
            }
            let _ = std::fs::write(&path, DEFAULT);
        }
        let text = std::fs::read_to_string(&path).unwrap_or_else(|_| DEFAULT.to_string());
        match Config::parse_at(&text, Some(&path)) {
            Ok(r) => r,
            Err(e) => {
                let (mut c, mut w) = Config::parse(DEFAULT).expect("типовий конфіг валідний");
                c.files = vec![path.clone()];
                w.insert(0, format!("{}: {e} — використано типовий конфіг", path.display()));
                (c, w)
            }
        }
    }

    pub fn rule_for(&self, exe: &str, class: &str, title: &str) -> Option<&Rule> {
        self.rules.iter().find(|r| r.matches(exe, class, title))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_parses_without_warnings() {
        let (c, w) = Config::parse(DEFAULT).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(c.bindings.len() > 40);
        assert!(!c.bindings.contains_key(&parse_hotkey("alt+left").unwrap()));
        let (m, k) = parse_hotkey("alt+shift+1").unwrap();
        assert_eq!(c.bindings.get(&(m, k)), Some(&Command::MoveToWorkspace(1)));
    }

    #[test]
    fn hotkeys() {
        let (m, k) = parse_hotkey("Alt+Ctrl+L").unwrap();
        assert!(m.alt && m.ctrl && !m.shift);
        assert_eq!(k, Key { scan: 0x26, extended: false });
        assert_eq!(parse_hotkey("alt+left").unwrap().1, Key { scan: 0x4B, extended: true });
        assert!(parse_hotkey("ctrl+h").is_err());
        assert!(parse_hotkey("alt+nope").is_err());
        assert_eq!(key_by_name("f12"), Some(Key { scan: 0x58, extended: false }));
    }

    #[test]
    fn commands() {
        assert_eq!(parse_command("workspace 3"), Ok(Command::Workspace(3)));
        assert_eq!(parse_command("scratchpad"), Ok(Command::Scratchpad));
        assert_eq!(parse_command("move-to-scratchpad"), Ok(Command::MoveToScratchpad));
        assert_eq!(BorderCfg { enabled: true, color: "#7fe9ff".into() }.colorref(), Some(0xffe97f));
        assert_eq!(BorderCfg { enabled: true, color: "nope".into() }.colorref(), None);
        assert_eq!(parse_command("exec wt.exe -p Yazi"), Ok(Command::Exec("wt.exe -p Yazi".into())));
        assert!(parse_command("workspace 10").is_err());
        assert_eq!(parse_command("move-workspace-to-monitor right"), Ok(Command::MoveWorkspaceToMonitor(Dir::Right)));
        assert!(parse_command("fly away").is_err());
    }

    #[test]
    fn script_commands() {
        assert_eq!(parse_command("submap resize"), Ok(Command::Submap(Some("resize".into()))));
        assert_eq!(parse_command("submap reset"), Ok(Command::Submap(None)));
        assert!(parse_command("submap").is_err());
        assert_eq!(parse_command("focus-window 0x1A2b"), Ok(Command::FocusWindow(WinTarget::Hwnd(0x1a2b))));
        assert_eq!(parse_command("focus-window 4242"), Ok(Command::FocusWindow(WinTarget::Hwnd(4242))));
        assert_eq!(parse_command("focus-window Firefox"), Ok(Command::FocusWindow(WinTarget::Exe("Firefox".into()))));
        assert!(parse_command("focus-window").is_err());
        assert_eq!(parse_command("move-to-monitor 2"), Ok(Command::MoveToMonitor(MonTarget::Index(2))));
        assert_eq!(parse_command("move-to-monitor left"), Ok(Command::MoveToMonitor(MonTarget::Dir(Dir::Left))));
        assert!(parse_command("move-to-monitor 0").is_err());
        assert!(parse_command("move-to-monitor far").is_err());
        assert_eq!(parse_command("exec-shell echo a & echo b"), Ok(Command::ExecShell("echo a & echo b".into())));
        assert_eq!(parse_command("notify Збірка  готова"), Ok(Command::Notify("Збірка  готова".into())));
        assert!(parse_command("notify").is_err());
        assert_eq!(parse_hwnd("0"), None);
        assert_eq!(parse_hwnd("-5"), Some(-5));
    }

    #[test]
    fn submaps_parse() {
        let text = r#"
[keys]
"alt+r" = "submap resize"

[keys.submap.resize]
"h" = "resize left"
"shift+l" = "resize right"
"enter" = "submap reset"
"nope" = "resize up"
"j" = 5

[keys.submap.empty]
"#;
        let (c, w) = Config::parse(text).unwrap();
        assert_eq!(c.bindings.get(&parse_hotkey("alt+r").unwrap()), Some(&Command::Submap(Some("resize".into()))));
        let r = &c.submaps["resize"];
        assert_eq!(r.len(), 3);
        assert_eq!(r.get(&parse_combo("h").unwrap()), Some(&Command::Resize(Dir::Left)));
        let (m, _) = parse_combo("shift+l").unwrap();
        assert!(m.shift && !m.alt);
        assert_eq!(r.get(&parse_combo("enter").unwrap()), Some(&Command::Submap(None)));
        assert!(c.submaps["empty"].is_empty());
        assert_eq!(w.len(), 2, "{w:?}");
        // типовий конфіг: одна підмапа resize, без попереджень
        let (c, w) = Config::parse(DEFAULT).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.submaps.keys().collect::<Vec<_>>(), ["resize"]);
        // неправильні типи — попередження, а не зламаний конфіг
        let (_, w) = Config::parse("[keys]\n\"alt+h\" = 1\nsubmap = \"x\"").unwrap();
        assert_eq!(w.len(), 2, "{w:?}");
    }

    #[test]
    fn rules_match() {
        let (c, _) = Config::parse(DEFAULT).unwrap();
        assert_eq!(c.rule_for("taskmgr.exe", "x", "y").and_then(|r| r.action), Some(RuleAction::Float));
        assert!(c.rule_for("code.exe", "Chrome_WidgetWin_1", "x").is_none());
    }

    #[test]
    fn rules_regex_and_options() {
        let (c, w) = Config::parse(
            r#"
            [[rules]]
            match_title = "re:^Picture-in-Picture$"
            action = "float"
            size = "480x270"
            position = "center"
            opacity_inactive = 0.8
            no_anim = true
            decor = { corners = "square" }
            [[rules]]
            match_exe = 're:(?i)^code\.exe$'
            workspace = 2
            fullscreen = true
            [[rules]]
            match_class = "re:([bad"
            action = "ignore"
            [[rules]]
            match_exe = "zzz.exe"
            size = "big"
            position = "left"
            "#,
        )
        .unwrap();
        assert_eq!(w.len(), 3, "{w:?}");
        let r = c.rule_for("firefox.exe", "MozillaWindowClass", "Picture-in-Picture").unwrap();
        assert_eq!(r.action, Some(RuleAction::Float));
        assert!(r.no_anim && !r.no_border && r.opacity_inactive == Some(0.8));
        assert_eq!(r.decor.as_ref().and_then(|d| d.corners), Some(crate::decor::Corners::Square));
        // регулярний вираз — повний збіг, без підрядка
        assert!(c.rule_for("firefox.exe", "x", "Picture-in-Picture 2").is_none());
        assert_eq!(c.rule_for("Code.exe", "x", "y").and_then(|r| r.workspace), Some(2));
        assert!(c.rule_for("vscode.exe", "x", "y").is_none());
        // поганий вираз нічого не збігає
        assert!(c.rule_for("a", "([bad", "b").is_none());
        // старий синтаксис (підрядок) працює і без compile
        let r = Rule {
            match_exe: Some("TASKMGR".into()),
            match_class: None,
            match_title: Some("re:^Task".into()),
            action: None,
            workspace: None,
            monitor: None,
            size: None,
            position: None,
            opacity_active: None,
            opacity_inactive: None,
            no_anim: false,
            no_border: false,
            no_opacity: false,
            fullscreen: false,
            decor: None,
            re: Default::default(),
        };
        assert!(r.matches("taskmgr.exe", "", "Task Manager"));
        assert!(!r.matches("taskmgr.exe", "", "My Task"));
    }

    #[test]
    fn sizes_and_positions() {
        assert_eq!(parse_size("800x600"), Some((Dim::Px(800), Dim::Px(600))));
        assert_eq!(parse_size("60% x 70%"), Some((Dim::Pct(60.0), Dim::Pct(70.0))));
        assert_eq!(parse_size("800"), None);
        assert_eq!(parse_position("10,-20"), Some((Dim::Px(10), Dim::Px(-20))));
        assert_eq!(parse_position("5%,5%"), Some((Dim::Pct(5.0), Dim::Pct(5.0))));
        assert_eq!(Dim::Px(100).resolve(1000, |v| v * 3 / 2), 150);
        assert_eq!(Dim::Pct(25.0).resolve(1000, |v| v), 250);
    }

    #[test]
    fn gaps_and_layouts() {
        let (c, w) = Config::parse(
            r#"
            [gaps]
            inner = 6
            outer = 10
            smart_gaps = true
            [gaps.workspace.3]
            inner = 0
            [gaps.monitor.DISPLAY2]
            outer = 20
            [layout]
            default = "master"
            master_side = "right"
            [layout.workspace]
            "2" = "dwindle"
            "#,
        )
        .unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(c.gaps.smart_gaps);
        let on2 = |k: &str| k.eq_ignore_ascii_case("display2");
        assert_eq!(c.gaps.resolve(0, |_| false), (6, 10));
        assert_eq!(c.gaps.resolve(0, on2), (6, 20));
        assert_eq!(c.gaps.resolve(2, on2), (0, 20));
        assert_eq!(c.layout.kind_for(0), LayoutKind::Master);
        assert_eq!(c.layout.kind_for(1), LayoutKind::Dwindle);
        assert_eq!(c.layout.master_side, Side::Right);
        let (d, _) = Config::parse(DEFAULT).unwrap();
        assert_eq!((d.gaps.resolve(4, |_| true), d.layout.kind_for(4)), ((8, 8), LayoutKind::Dwindle));
        let (_, w) = Config::parse("[layout.workspace]\n\"12\" = \"master\"").unwrap();
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn layout_commands() {
        assert_eq!(parse_command("layout master"), Ok(Command::Layout(Some(LayoutKind::Master))));
        assert_eq!(parse_command("layout toggle"), Ok(Command::Layout(None)));
        assert_eq!(parse_command("layout"), Ok(Command::Layout(None)));
        assert!(parse_command("layout spiral").is_err());
        assert_eq!(parse_command("master-ratio +0.05"), Ok(Command::MasterRatio { value: 0.05, relative: true }));
        assert_eq!(parse_command("master-ratio -0.05"), Ok(Command::MasterRatio { value: -0.05, relative: true }));
        assert_eq!(parse_command("master-ratio 0.6"), Ok(Command::MasterRatio { value: 0.6, relative: false }));
        assert!(parse_command("master-ratio wide").is_err());
        assert_eq!(parse_command("master-count +1"), Ok(Command::MasterCount { value: 1, relative: true }));
        assert_eq!(parse_command("master-count 2"), Ok(Command::MasterCount { value: 2, relative: false }));
    }

    #[test]
    fn broken_config_reports_error() {
        assert!(Config::parse("[gaps]\ninner = \"wide\"").is_err());
        let (_, w) = Config::parse("[keys]\n\"alt+zz\" = \"focus left\"").unwrap();
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn deep_merge_tables() {
        let mut a: toml::Table = toml::from_str("x = 1\nl = [1, 2]\n[t]\na = 1\nb = { c = 1, d = 2 }").unwrap();
        let b: toml::Table = toml::from_str("l = [3]\n[t]\nb = { d = 5 }\nz = \"new\"").unwrap();
        deep_merge(&mut a, b);
        assert_eq!(a["x"].as_integer(), Some(1));
        assert_eq!(a["l"].as_array().unwrap().len(), 1);
        let t = a["t"].as_table().unwrap();
        assert_eq!(t["a"].as_integer(), Some(1));
        assert_eq!(t["b"]["c"].as_integer(), Some(1));
        assert_eq!(t["b"]["d"].as_integer(), Some(5));
        assert_eq!(t["z"].as_str(), Some("new"));
    }

    #[test]
    fn includes() {
        let d = std::env::temp_dir().join(format!("tessel-include-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("sub")).unwrap();
        let w = |n: &str, t: &str| std::fs::write(d.join(n), t).unwrap();
        w("keys.toml", "include = [\"sub/more.toml\"]\n[keys]\n\"alt+z\" = \"workspace 2\"\n[gaps]\ninner = 3\nouter = 3\n");
        w("sub/more.toml", "include = [\"../keys.toml\"]\n[keys]\n\"alt+x\" = \"workspace 3\"\n[gaps]\ninner = 1\n");
        w("broken.toml", "[gaps]\ninner = \"wide\"\n");
        let main = d.join("config.toml");
        let text = "include = [\"keys.toml\", \"missing.toml\", \"broken.toml\"]\ntheme = \"nord\"\n[gaps]\nouter = 20\n";
        w("config.toml", text);
        let (c, warn) = Config::parse_at(text, Some(&main)).unwrap();
        // цикл (more → keys), відсутній і зламаний файли — попередження, не помилка
        assert_eq!(warn.len(), 3, "{warn:?}");
        assert!(warn.iter().any(|x| x.contains("цикл")));
        assert!(warn.iter().any(|x| x.contains("missing.toml")));
        assert!(warn.iter().any(|x| x.contains("broken.toml")));
        let hk = |s: &str| parse_hotkey(s).unwrap();
        assert_eq!(c.bindings.get(&hk("alt+z")), Some(&Command::Workspace(2)));
        assert_eq!(c.bindings.get(&hk("alt+x")), Some(&Command::Workspace(3)));
        // keys.toml поверх свого include, головний файл — останнім
        assert_eq!((c.gaps.inner, c.gaps.outer), (3, 20));
        assert_eq!(c.theme, "nord");
        assert_eq!(c.files[0], main);
        assert!(c.files.contains(&d.join("keys.toml")) && c.files.contains(&d.join("missing.toml")));
        // без каталогу include пропускається з попередженням
        let (c, warn) = Config::parse(text).unwrap();
        assert_eq!((warn.len(), c.gaps.outer, c.files.len()), (1, 20, 0));
        // помилка в головному файлі лишається помилкою
        assert!(Config::parse_at("include = [\"keys.toml\"]\n[gaps]\ninner = \"x\"", Some(&main)).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
