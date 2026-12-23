//! TOML config, commands and hotkeys.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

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
    /// true: Alt+N pulls the workspace to the current monitor (swap); false: as in i3/Hyprland.
    pub workspace_on_current_monitor: bool,
    pub game_mode: bool,
    /// Say on the screen that Tessel is paused: on pausing, and when a hotkey is pressed on pause.
    pub pause_note: bool,
    pub verbose_log: bool,
    pub mouse_follows_focus: bool,
    /// Which newly opened windows get the keyboard focus.
    pub focus_new_windows: FocusNew,
    /// What `$mod` in `[keys]` stands for: "alt" (the left one), "win", "ctrl+alt"…
    #[serde(rename = "mod")]
    pub mod_key: String,
    /// Start the shell (bar, dock, launcher) together with the core.
    pub shell: bool,
}

/// `[general] focus_new_windows`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FocusNew {
    /// Windows of what you started from Tessel (a hotkey, the launcher, the dock) in the last
    /// few seconds: Windows itself does not let an app started that way take the focus.
    #[default]
    Launched,
    /// Every new window, as in i3 and Hyprland.
    All,
    /// Only the windows that take the focus themselves.
    Never,
}

impl Default for General {
    fn default() -> Self {
        General {
            hide_taskbar: true,
            workspace_back_and_forth: false,
            workspace_on_current_monitor: false,
            game_mode: true,
            pause_note: true,
            verbose_log: false,
            mouse_follows_focus: true,
            focus_new_windows: FocusNew::Launched,
            mod_key: "alt".into(),
            shell: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct Gaps {
    pub inner: i32,
    pub outer: i32,
    /// A single tiled window on a workspace gets no gaps (like no_gaps_when_only in Hyprland).
    pub smart_gaps: bool,
    /// Per-workspace overrides: `[gaps.workspace.3] inner = 0`.
    pub workspace: HashMap<String, GapOverride>,
    /// Per-monitor overrides: `[gaps.monitor.DISPLAY2] outer = 20` ("primary", "2", part of the name).
    pub monitor: HashMap<String, GapOverride>,
}

impl Default for Gaps {
    fn default() -> Self {
        Gaps { inner: 8, outer: 8, smart_gaps: false, workspace: HashMap::new(), monitor: HashMap::new() }
    }
}

/// Gaps for a single workspace / monitor; anything unset comes from the global values.
#[derive(Debug, Clone, Copy, Default, Deserialize)]
#[serde(default)]
pub struct GapOverride {
    pub inner: Option<i32>,
    pub outer: Option<i32>,
}

impl Gaps {
    /// (inner, outer) in px at 100% for workspace `ws` (0..9) on the monitor that
    /// matches `[gaps.monitor]` keys via `mon_matches`. Priority: workspace > monitor > global.
    pub fn resolve(&self, ws: usize, mon_matches: impl Fn(&str) -> bool) -> (i32, i32) {
        let (mut inner, mut outer) = (self.inner, self.outer);
        // sort the keys so the result does not depend on HashMap order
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

/// Border around the focused window (DWM, Windows 11).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BorderCfg {
    pub enabled: bool,
    /// Color "#rrggbb".
    pub color: String,
}

impl Default for BorderCfg {
    fn default() -> Self {
        BorderCfg { enabled: true, color: "#7fe9ff".into() }
    }
}

impl BorderCfg {
    /// COLORREF (0x00bbggrr), or None if the color failed to parse.
    pub fn colorref(&self) -> Option<u32> {
        let h = self.color.trim().trim_start_matches('#');
        let v = u32::from_str_radix(h, 16).ok().filter(|_| h.len() == 6)?;
        let (r, g, b) = ((v >> 16) & 0xff, (v >> 8) & 0xff, v & 0xff);
        Some(r | (g << 8) | (b << 16))
    }
}

/// Window effects: tile animation and opacity of unfocused windows.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct EffectsCfg {
    /// Duration of the tile move animation, ms; 0 = no animation.
    pub animation_ms: u32,
    /// Opacity of unfocused windows: 1.0 = off, 0.9 = slightly transparent.
    pub inactive_opacity: f32,
    /// Apps (exe) that always stay opaque.
    pub opacity_ignore: Vec<String>,
}

impl Default for EffectsCfg {
    fn default() -> Self {
        EffectsCfg { animation_ms: 180, inactive_opacity: 0.9, opacity_ignore: vec![] }
    }
}

impl EffectsCfg {
    /// Alpha for unfocused windows (255 = transparency off).
    pub fn inactive_alpha(&self) -> u8 {
        (self.inactive_opacity.clamp(0.3, 1.0) * 255.0).round() as u8
    }

    pub fn opacity_ignored(&self, exe: &str) -> bool {
        self.opacity_ignore.iter().any(|e| e.eq_ignore_ascii_case(exe))
    }
}

pub use crate::shell::bar_cfg::BarCfg;

/// Shell dock.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct DockCfg {
    pub enabled: bool,
    /// Pinned apps: Start menu name ("Firefox"), exe ("wt.exe") or AUMID.
    pub pinned: Vec<String>,
    /// true: hide and show when the mouse is near the bottom edge; false: reserve space.
    pub autohide: bool,
    /// Icon size, px at 100%.
    pub icon_size: f32,
    /// "all" = on every monitor, "primary" = on the primary monitor only.
    pub monitors: String,
    /// Icon magnification under the mouse (1.0 = off).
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
    /// Default workspace layout: "dwindle" | "master".
    pub default: LayoutKind,
    /// Master window fraction in the master layout.
    pub master_ratio: f32,
    /// Number of master windows.
    pub master_count: usize,
    /// Where the masters go: "left" | "right" | "top" | "bottom".
    pub master_side: Side,
    /// Per-workspace layout: `[layout.workspace] "2" = "master"`.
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

/// `[groups]`: several windows in one tile, with tabs. The look of the strip is the theme's `[groups]`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct GroupsCfg {
    /// Height of the tab strip, px at 100%; 0: no strip (the keys still work).
    pub height: i32,
    /// Between the strip and the window, px at 100%.
    pub gap: i32,
    /// A window opened while a group has the focus becomes a tab of it.
    pub auto_add: bool,
    /// Keep a group that is down to one window (false: it becomes an ordinary tile again).
    pub keep_last: bool,
}

impl Default for GroupsCfg {
    fn default() -> Self {
        GroupsCfg { height: 26, gap: 4, auto_add: true, keep_last: false }
    }
}

impl LayoutCfg {
    /// Layout of workspace `ws` (0..9) according to the config.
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

/// Window rule. `match_*` is a case-insensitive substring or a regular expression
/// with the `re:` prefix (`match_title = "re:^Picture-in-Picture$"`; for case-insensitivity use `(?i)`).
#[derive(Debug, Clone, Deserialize)]
pub struct Rule {
    pub match_exe: Option<String>,
    pub match_class: Option<String>,
    pub match_title: Option<String>,
    pub action: Option<RuleAction>,
    pub workspace: Option<usize>,
    /// Open on the workspace shown on this monitor ("primary", "2", "DISPLAY2").
    pub monitor: Option<String>,
    /// Floating window size: "800x600" (px at 100%) or "60%x70%" (of the work area).
    pub size: Option<String>,
    /// Floating window position: "center" or "x,y" (px at 100%, or "10%,5%" of the work area).
    pub position: Option<String>,
    /// Opacity of the window when focused (0.3…1).
    pub opacity_active: Option<f32>,
    /// Opacity of the window when unfocused (overrides `[effects] inactive_opacity`).
    pub opacity_inactive: Option<f32>,
    /// No animations.
    #[serde(default)]
    pub no_anim: bool,
    /// No border (neither DWM color nor overlay).
    #[serde(default)]
    pub no_border: bool,
    /// Always opaque.
    #[serde(default)]
    pub no_opacity: bool,
    /// Fullscreen on the monitor right away (like Alt+F).
    #[serde(default)]
    pub fullscreen: bool,
    /// DWM decoration: `decor = { corners = "square", dark_title = true, backdrop = "mica" }`.
    pub decor: Option<crate::decor::WinDecor>,
    /// Compiled `re:` expressions (filled by `compile`).
    #[serde(skip)]
    re: [Option<regex::Regex>; 3],
}

impl Rule {
    /// Compile regular expressions and validate values. Returns warnings for the log
    /// (a field with a bad expression matches nothing; a bad size / position is ignored).
    pub fn compile(&mut self) -> Vec<String> {
        let mut w = vec![];
        for (i, p) in [&self.match_exe, &self.match_class, &self.match_title].into_iter().enumerate() {
            self.re[i] = None;
            if let Some(src) = p.as_deref().and_then(|p| p.strip_prefix("re:")) {
                match regex::Regex::new(src) {
                    Ok(r) => self.re[i] = Some(r),
                    Err(e) => w.push(format!("[[rules]]: bad regular expression \"{src}\": {e}")),
                }
            }
        }
        if let Some(s) = &self.size
            && parse_size(s).is_none()
        {
            w.push(format!("[[rules]]: size = \"{s}\": expected \"800x600\" or \"60%x70%\""));
        }
        if let Some(p) = &self.position
            && !p.trim().eq_ignore_ascii_case("center")
            && parse_position(p).is_none()
        {
            w.push(format!("[[rules]]: position = \"{p}\": expected \"center\" or \"x,y\""));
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

/// Size or position from a rule: a pair of numbers in px (at 100%) or percent.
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

    /// In physical pixels: `full` is the work area size, `scale` converts px at 100% to physical.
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

/// "x,y" / "10%,5%". "center" is handled by the caller.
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
    groups: GroupsCfg,
    #[serde(default)]
    rules: Vec<Rule>,
    #[serde(default)]
    border: BorderCfg,
    #[serde(default)]
    effects: EffectsCfg,
    /// Theme name: built-in ("neon") or the file `themes\<name>.toml` next to the config.
    #[serde(default)]
    theme: Option<String>,
    /// Style overrides on top of the theme: `[style.bar]`, `[style.launcher]`…
    #[serde(default)]
    style: toml::Table,
    #[serde(default)]
    launcher: crate::shell::launcher_cfg::LauncherCfg,
    #[serde(default)]
    hooks: crate::hooks::HooksCfg,
    /// Parsed separately (`DecorCfg::from_value`): a broken section does not break the whole config.
    #[serde(default)]
    decor: Option<toml::Value>,
    #[serde(default)]
    bar: BarCfg,
    #[serde(default)]
    dock: DockCfg,
    /// The file manager (tessel-files).
    #[serde(default)]
    files: crate::files::FilesCfg,
    /// Hotkeys "alt+h" = "focus left" and submaps `[keys.submap.<name>]`.
    #[serde(default)]
    keys: toml::Table,
    /// Pinning workspaces to monitors: "6" = "2" / "primary" / "DISPLAY2".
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
    /// Show / hide the launcher; with a tab's id, open it on that tab.
    Launcher(Option<String>),
    /// Show / hide the key cheatsheet.
    Cheatsheet,
    /// Show / hide a bar popup: calendar, sound, network, cpu, memory, gpu.
    Popup(String),
    /// Show / hide the scratchpad (special workspace in Hyprland).
    Scratchpad,
    /// Move the focused window to the scratchpad.
    MoveToScratchpad,
    Reload,
    Pause,
    Quit,
    /// Layout of the current workspace; `None` toggles dwindle <-> master.
    Layout(Option<LayoutKind>),
    /// Master window fraction: `relative` adds to the current value.
    MasterRatio { value: f32, relative: bool },
    /// Number of master windows.
    MasterCount { value: i32, relative: bool },
    /// Enter a key submap (None exits: `submap reset`).
    Submap(Option<String>),
    /// Focus a specific window: by HWND or by exe (repeat to cycle to the app's next window).
    FocusWindow(WinTarget),
    /// Move the focused window to a monitor: by number (1…) or the neighbour in a direction.
    MoveToMonitor(MonTarget),
    /// Run a line via `cmd /c` without a console window (as the user, not as admin).
    ExecShell(String),
    /// Show a short on-screen notification.
    Notify(String),
    /// Window groups: several windows in one tile, with tabs.
    Group(GroupCmd),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum GroupCmd {
    /// Make the focused window a group, or turn its group back into tiles.
    Toggle,
    Next,
    Prev,
    /// The tab with this number (1…).
    Tab(usize),
    /// Out of the group; a window without one goes into the nearest group on its workspace.
    InOut,
    /// Into the group of the neighbour in this direction (a tile without one gets it).
    Into(Dir),
    /// Out of the group, into a tile of its own.
    Out,
}

/// Target of `focus-window`.
#[derive(Debug, Clone, PartialEq)]
pub enum WinTarget {
    Hwnd(isize),
    /// Case-insensitive exe name; ".exe" may be omitted.
    Exe(String),
}

/// Target of `move-to-monitor`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MonTarget {
    /// 1…
    Index(usize),
    Dir(Dir),
}

/// HWND as a decimal number or 0x…
pub fn parse_hwnd(s: &str) -> Option<isize> {
    let s = s.trim();
    let v = match s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        Some(h) => isize::from_str_radix(h, 16).ok()?,
        None => s.parse::<isize>().ok()?,
    };
    (v != 0).then_some(v)
}

/// "+0.05" / "-0.05" are relative, "0.6" is absolute.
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
        _ => Err(format!("unknown direction \"{a}\"")),
    };
    let ws = |a: &str| match a.parse::<usize>() {
        Ok(n) if (1..=9).contains(&n) => Ok(n),
        _ => Err(format!("workspace must be 1–9, not \"{a}\"")),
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
        "launcher" => Command::Launcher((!arg.is_empty()).then(|| arg.to_lowercase())),
        "cheatsheet" => Command::Cheatsheet,
        "popup" => match arg {
            "calendar" | "sound" | "network" | "cpu" | "memory" | "gpu" | "notifications" => Command::Popup(arg.to_string()),
            _ => {
                return Err(format!("popup: \"{arg}\" — expected calendar, sound, network, cpu, memory, gpu or notifications"));
            }
        },
        "scratchpad" => Command::Scratchpad,
        "move-to-scratchpad" => Command::MoveToScratchpad,
        "reload" => Command::Reload,
        "pause" => Command::Pause,
        "quit" => Command::Quit,
        "layout" => match arg {
            "" | "toggle" => Command::Layout(None),
            a => Command::Layout(Some(
                LayoutKind::parse(a).ok_or_else(|| format!("layout must be dwindle | master | toggle, not \"{a}\""))?,
            )),
        },
        "master-ratio" => match parse_adjust::<f32>(arg) {
            Some((value, relative)) if value.is_finite() => Command::MasterRatio { value, relative },
            _ => return Err(format!("master-ratio: expected \"+0.05\", \"-0.05\" or \"0.6\", not \"{arg}\"")),
        },
        "master-count" => match parse_adjust::<i32>(arg) {
            Some((value, relative)) => Command::MasterCount { value, relative },
            None => return Err(format!("master-count: expected \"+1\", \"-1\" or \"2\", not \"{arg}\"")),
        },
        "submap" => match arg {
            "" => return Err("submap: expected a submap name or reset".into()),
            "reset" => Command::Submap(None),
            a => Command::Submap(Some(a.to_string())),
        },
        "focus-window" if !arg.is_empty() => Command::FocusWindow(match parse_hwnd(arg) {
            Some(h) => WinTarget::Hwnd(h),
            None => WinTarget::Exe(arg.to_string()),
        }),
        "move-to-monitor" => Command::MoveToMonitor(match arg.parse::<usize>() {
            Ok(n) if n >= 1 => MonTarget::Index(n),
            Ok(_) => return Err("monitors are numbered from 1".into()),
            Err(_) => MonTarget::Dir(dir(arg)?),
        }),
        "exec-shell" if !arg.is_empty() => Command::ExecShell(arg.to_string()),
        "notify" if !arg.is_empty() => Command::Notify(arg.to_string()),
        "group" => Command::Group(match arg {
            "toggle" => GroupCmd::Toggle,
            "next" => GroupCmd::Next,
            "prev" => GroupCmd::Prev,
            "out" => GroupCmd::Out,
            "in-out" => GroupCmd::InOut,
            a => match (a.parse::<usize>(), dir(a)) {
                (Ok(n), _) if n >= 1 => GroupCmd::Tab(n),
                (_, Ok(d)) => GroupCmd::Into(d),
                _ => {
                    return Err(format!(
                        "group: \"{a}\": expected toggle, next, prev, in-out, out, a tab number from 1, or left, right, up, down"
                    ));
                }
            },
        }),
        _ => return Err(format!("unknown command \"{s}\"")),
    })
}

/// Hotkey modifiers (Alt always means the left Alt only).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Mods {
    pub alt: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub win: bool,
}

/// Key: scan code + extended flag (arrows etc.).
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

/// The name of a key as the cheatsheet shows it: "H", "1", "Space", "F5", "/".
pub fn key_label(k: Key) -> String {
    const NAMED: [(&str, &str); 17] = [
        ("space", "Space"),
        ("enter", "Enter"),
        ("tab", "Tab"),
        ("esc", "Esc"),
        ("backspace", "Backspace"),
        ("left", "←"),
        ("right", "→"),
        ("up", "↑"),
        ("down", "↓"),
        ("home", "Home"),
        ("end", "End"),
        ("pageup", "PgUp"),
        ("pagedown", "PgDn"),
        ("delete", "Del"),
        ("minus", "-"),
        ("equal", "="),
        ("f11", "F11"),
    ];
    for (name, label) in NAMED {
        if key_by_name(name) == Some(k) {
            return label.to_string();
        }
    }
    for c in "abcdefghijklmnopqrstuvwxyz0123456789[];'`\\,./".chars() {
        if key_by_name(&c.to_string()) == Some(k) {
            return c.to_ascii_uppercase().to_string();
        }
    }
    for n in 1..=12 {
        if key_by_name(&format!("f{n}")) == Some(k) {
            return format!("F{n}");
        }
    }
    format!("scan {:#x}", k.scan)
}

/// "Alt + Shift + H" (modifiers in a fixed order, then the key).
pub fn combo_label(m: Mods, k: Key) -> String {
    let mut v: Vec<String> = [(m.win, "Win"), (m.ctrl, "Ctrl"), (m.alt, "Alt"), (m.shift, "Shift")]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, n)| n.to_string())
        .collect();
    v.push(key_label(k));
    v.join(" + ")
}

/// What the screen says about the pause, with the key that ends it.
pub fn pause_text(paused: bool, bindings: &HashMap<(Mods, Key), Command>) -> String {
    if !paused {
        return "Tessel is on again".into();
    }
    let key = bindings.iter().filter(|(_, c)| **c == Command::Pause).map(|((m, k), _)| combo_label(*m, *k)).min();
    match key {
        Some(k) => format!("Tessel is paused, its shortcuts are off  ·  {k} to resume"),
        None => "Tessel is paused, its shortcuts are off  ·  tessel-msg pause to resume".into(),
    }
}

impl Command {
    /// What the command does, in a few words (the cheatsheet).
    pub fn describe(&self) -> String {
        let dir = |d: &Dir| format!("{d:?}").to_lowercase();
        match self {
            Command::Focus(d) => format!("focus {}", dir(d)),
            Command::Move(d) => format!("move window {}", dir(d)),
            Command::Resize(d) => format!("resize {}", dir(d)),
            Command::Workspace(n) => format!("workspace {n}"),
            Command::WorkspacePrev => "previous workspace".into(),
            Command::WorkspaceNext => "next workspace".into(),
            Command::MoveToWorkspace(n) => format!("move window to workspace {n}"),
            Command::MoveWorkspaceToMonitor(d) => format!("move workspace to monitor {}", dir(d)),
            Command::ToggleSplit => "toggle split direction".into(),
            Command::ToggleFloat => "toggle floating".into(),
            Command::Fullscreen => "fullscreen".into(),
            Command::Close => "close window".into(),
            Command::Exec(c) | Command::ExecShell(c) => format!("run {c}"),
            Command::Launcher(None) => "launcher".into(),
            Command::Launcher(Some(t)) => format!("launcher: {t}"),
            Command::Cheatsheet => "this cheatsheet".into(),
            Command::Popup(p) => format!("the {p} popup"),
            Command::Scratchpad => "show / hide scratchpad".into(),
            Command::MoveToScratchpad => "move window to scratchpad".into(),
            Command::Reload => "reload config".into(),
            Command::Pause => "pause / resume Tessel".into(),
            Command::Quit => "quit Tessel".into(),
            Command::Layout(None) => "toggle layout dwindle / master".into(),
            Command::Layout(Some(k)) => format!("layout {}", k.name()),
            Command::MasterRatio { value, relative: true } => format!("master size {value:+}"),
            Command::MasterRatio { value, relative: false } => format!("master size {value}"),
            Command::MasterCount { value, relative: true } => format!("master windows {value:+}"),
            Command::MasterCount { value, relative: false } => format!("master windows {value}"),
            Command::Submap(Some(n)) => format!("{n} mode"),
            Command::Submap(None) => "leave the mode".into(),
            Command::FocusWindow(WinTarget::Exe(e)) => format!("focus {e}"),
            Command::FocusWindow(WinTarget::Hwnd(h)) => format!("focus window {h:#x}"),
            Command::MoveToMonitor(MonTarget::Index(n)) => format!("move window to monitor {n}"),
            Command::MoveToMonitor(MonTarget::Dir(d)) => format!("move window to monitor {}", dir(d)),
            Command::Notify(t) => format!("notify \"{t}\""),
            Command::Group(GroupCmd::Toggle) => "make / dissolve a group".into(),
            Command::Group(GroupCmd::Next) => "next tab of the group".into(),
            Command::Group(GroupCmd::Prev) => "previous tab of the group".into(),
            Command::Group(GroupCmd::Tab(n)) => format!("group tab {n}"),
            Command::Group(GroupCmd::Into(d)) => format!("into the group {}", dir(d)),
            Command::Group(GroupCmd::Out) => "take the window out of its group".into(),
            Command::Group(GroupCmd::InOut) => "window out of the group / into it".into(),
        }
    }
}

pub fn parse_hotkey(s: &str) -> Result<(Mods, Key), String> {
    let (mods, key) = parse_combo(s)?;
    if !(mods.alt || mods.ctrl || mods.win) {
        return Err(format!("\"{s}\": a global key needs Alt, Ctrl or Win"));
    }
    Ok((mods, key))
}

/// Key combination without the Alt requirement (for submaps: "h", "shift+h", "esc").
pub fn parse_combo(s: &str) -> Result<(Mods, Key), String> {
    let mut mods = Mods::default();
    let mut key = None;
    // "alt++" is impossible, so just split on '+'
    for part in s.split('+').map(|p| p.trim().to_lowercase()) {
        match part.as_str() {
            "alt" => mods.alt = true,
            "shift" => mods.shift = true,
            "ctrl" | "control" => mods.ctrl = true,
            "win" | "super" => mods.win = true,
            other => {
                if key.is_some() {
                    return Err(format!("two keys in \"{s}\""));
                }
                key = Some(key_by_name(other).ok_or_else(|| format!("unknown key \"{other}\" in \"{s}\""))?);
            }
        }
    }
    Ok((mods, key.ok_or_else(|| format!("no key in \"{s}\""))?))
}

#[derive(Debug, Clone)]
pub struct Config {
    pub general: General,
    pub gaps: Gaps,
    pub reserve: Reserve,
    pub layout: LayoutCfg,
    pub groups: GroupsCfg,
    pub rules: Vec<Rule>,
    pub bindings: HashMap<(Mods, Key), Command>,
    pub border: BorderCfg,
    pub effects: EffectsCfg,
    /// Theme name ("neon" is built in).
    pub theme: String,
    /// Raw `[style.*]` from the config (merged over the theme sections).
    pub style: toml::Table,
    pub launcher: crate::shell::launcher_cfg::LauncherCfg,
    pub hooks: crate::hooks::HooksCfg,
    pub decor: crate::decor::DecorCfg,
    pub bar: BarCfg,
    pub dock: DockCfg,
    /// `[files]`: the file manager (tessel-files).
    pub file_manager: crate::files::FilesCfg,
    /// Workspace (0..9) -> the monitor it is pinned to (like `workspace N output X` in i3).
    pub pinned: [Option<String>; 9],
    /// Config files: config.toml itself and every `include` (for hot reload).
    pub files: Vec<PathBuf>,
    /// Key submaps (`[keys.submap.<name>]`): name -> keys.
    pub submaps: HashMap<String, HashMap<(Mods, Key), Command>>,
    /// How each submap behaves.
    pub submap_opts: HashMap<String, SubmapOpts>,
}

/// `$mod` in a key ("$mod+h") replaced with `[general] mod` ("alt", "win", "ctrl+alt").
fn expand_mod(key: &str, m: &str) -> String {
    key.replace("$mod", m).replace("$MOD", m)
}

/// `[general] mod`, checked: modifiers only. A wrong value falls back to "alt" with a warning.
fn mod_key(raw: &str, warnings: &mut Vec<String>) -> String {
    let m = raw.trim().to_lowercase();
    let ok = !m.is_empty()
        && m.split('+').all(|p| matches!(p.trim(), "alt" | "ctrl" | "control" | "win" | "super" | "shift"))
        && m.split('+').any(|p| p.trim() != "shift");
    if ok {
        m
    } else {
        warnings.push(format!("[general] mod = \"{raw}\": expected modifiers like \"alt\", \"win\" or \"ctrl+alt\"; using \"alt\""));
        "alt".into()
    }
}

/// Options of a submap: `once`, `timeout` and `show` next to its keys.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SubmapOpts {
    /// Any of its keys leaves the mode.
    pub once: bool,
    /// Leave the mode after this long without a key of it; zero: never.
    pub timeout: Duration,
    /// Say on screen that the mode is on.
    pub show: bool,
}

/// `timeout` of a submap with `once = true`: one that waits for a single key must not catch a later one.
const ONCE_TIMEOUT: Duration = Duration::from_secs(3);

impl Default for SubmapOpts {
    fn default() -> Self {
        SubmapOpts { once: false, timeout: Duration::ZERO, show: true }
    }
}

/// Parses `[keys.submap]`: every subtable is a submap of "key" = "command", with its options.
fn parse_submaps(
    v: &toml::Value,
    m: &str,
    opts: &mut HashMap<String, SubmapOpts>,
    warnings: &mut Vec<String>,
) -> HashMap<String, HashMap<(Mods, Key), Command>> {
    let mut out = HashMap::new();
    let Some(t) = v.as_table() else {
        warnings.push("[keys.submap]: expected a table [keys.submap.<name>]".into());
        return out;
    };
    for (name, keys) in t {
        let Some(keys) = keys.as_table() else {
            warnings.push(format!("[keys.submap.{name}]: expected a table of \"key\" = \"command\""));
            continue;
        };
        let mut b = HashMap::new();
        let mut o = SubmapOpts::default();
        let mut timeout = None;
        for (k, v) in keys {
            let secs = v.as_float().or(v.as_integer().map(|i| i as f64));
            match (k.as_str(), v.as_bool(), secs) {
                ("once", Some(on), _) => {
                    o.once = on;
                    continue;
                }
                ("show", Some(on), _) => {
                    o.show = on;
                    continue;
                }
                ("timeout", _, Some(s)) if (0.0..=3600.0).contains(&s) => {
                    timeout = Some(Duration::from_secs_f64(s));
                    continue;
                }
                ("once" | "show", ..) => {
                    warnings.push(format!("[keys.submap.{name}]: {k} must be true or false"));
                    continue;
                }
                ("timeout", ..) => {
                    warnings.push(format!("[keys.submap.{name}]: timeout must be a number of seconds from 0 (never) to 3600"));
                    continue;
                }
                _ => {}
            }
            let Some(v) = v.as_str() else {
                warnings.push(format!("[keys.submap.{name}]: \"{k}\": the command must be a string"));
                continue;
            };
            match (parse_combo(&expand_mod(k, m)), parse_command(v)) {
                (Ok(hk), Ok(cmd)) => {
                    b.insert(hk, cmd);
                }
                (Err(e), _) | (_, Err(e)) => warnings.push(format!("[keys.submap.{name}]: {e}")),
            }
        }
        o.timeout = timeout.unwrap_or(if o.once { ONCE_TIMEOUT } else { Duration::ZERO });
        opts.insert(name.clone(), o);
        out.insert(name.clone(), b);
    }
    out
}

/// A test-only environment variable. An elevated process ignores them: any program of the user can
/// set variables (HKCU\Environment), and these name files an admin process would read or write.
pub fn test_var(name: &str) -> Option<std::ffi::OsString> {
    let v = std::env::var_os(name)?;
    if crate::win::self_elevated() {
        crate::log::warn(format!("{name} is ignored: Tessel runs as administrator"));
        return None;
    }
    Some(v)
}

pub fn config_path() -> PathBuf {
    // for automated tests: TESSEL_CONFIG=path to another config
    if let Some(p) = test_var("TESSEL_CONFIG") {
        return PathBuf::from(p);
    }
    let base = std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
    base.join("tessel").join("config.toml")
}

/// Deep merge: tables merge recursively, everything else (numbers, strings, arrays) is replaced.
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

/// Expand `include = ["a.toml", …]` in a config table: the files (paths relative to `dir`) are merged
/// in order, each over the previous one, and the table itself goes last (it wins).
/// Nested includes work; cycles and missing or broken files produce a warning and are skipped.
/// `root` is the folder of the config itself (canonical): an elevated core includes only files in it.
fn expand_includes(
    mut table: toml::Table,
    dir: Option<&Path>,
    root: Option<&Path>,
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
                    warnings.push(format!("include: {v}: expected a string with a path"));
                    None
                }
            })
            .collect(),
        Some(v) => {
            warnings.push(format!("include = {v}: expected a list of files, e.g. [\"keys.toml\"]"));
            return table;
        }
    };
    let Some(dir) = dir else {
        warnings.push("include: no base directory to look for files in (config not from a file), skipped".into());
        return table;
    };
    let mut merged = toml::Table::new();
    for name in names {
        let p = dir.join(name.trim());
        // a missing file has no canonical path: take its folder's, so it still counts as in the config folder
        let key = std::fs::canonicalize(&p)
            .or_else(|e| match (p.parent(), p.file_name()) {
                (Some(dir), Some(file)) => std::fs::canonicalize(dir).map(|d| d.join(file)),
                _ => Err(e),
            })
            .unwrap_or_else(|_| p.clone());
        // An elevated core reads files the user may not; a TOML error would quote them into the log.
        if crate::win::self_elevated() && !root.is_some_and(|r| key.starts_with(r)) {
            warnings.push(format!("include \"{name}\": only files in the config folder can be included, skipped"));
            continue;
        }
        if stack.contains(&key) {
            warnings.push(format!("include \"{name}\": cycle ({} is already included above), skipped", p.display()));
            continue;
        }
        files.push(p.clone());
        let text = match std::fs::read_to_string(&p) {
            Ok(t) => t,
            Err(e) => {
                warnings.push(format!("include \"{name}\": failed to read {}: {e}", p.display()));
                continue;
            }
        };
        // parse the file on its own so the error has the line and column of this very file
        if let Err(e) = toml::from_str::<RawConfig>(&text) {
            warnings.push(format!("include \"{name}\" ({}): TOML error: {e}; file skipped", p.display()));
            continue;
        }
        let Ok(t) = toml::from_str::<toml::Table>(&text) else { continue };
        stack.push(key);
        let t = expand_includes(t, p.parent(), root, stack, files, warnings);
        stack.pop();
        deep_merge(&mut merged, t);
    }
    deep_merge(&mut merged, table);
    merged
}

impl Config {
    /// Submaps left after any of their keys.
    pub fn once_submaps(&self) -> Vec<String> {
        self.submap_opts.iter().filter(|(_, o)| o.once).map(|(n, _)| n.clone()).collect()
    }

    pub fn parse(text: &str) -> Result<(Config, Vec<String>), String> {
        Config::parse_at(text, None)
    }

    /// Like `parse`, but the text is the file `path`: its `include = [...]` are looked up next to it.
    /// `files` in the result are `path` and every included file.
    pub fn parse_at(text: &str, path: Option<&Path>) -> Result<(Config, Vec<String>), String> {
        let mut raw: RawConfig = toml::from_str(text).map_err(|e| format!("TOML error: {e}"))?;
        let mut warnings = vec![];
        let mut files: Vec<PathBuf> = path.map(Path::to_path_buf).into_iter().collect();
        let table: toml::Table = toml::from_str(text).map_err(|e| format!("TOML error: {e}"))?;
        if table.contains_key("include") {
            let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
            let mut stack: Vec<PathBuf> = path.map(canon).into_iter().collect();
            let dir = path.and_then(Path::parent);
            let root = dir.and_then(|d| std::fs::canonicalize(d).ok());
            let merged = expand_includes(table, dir, root.as_deref(), &mut stack, &mut files, &mut warnings);
            raw = toml::Value::Table(merged).try_into().map_err(|e| format!("config error after include: {e}"))?;
        }
        warnings.extend(raw.bar.warnings.iter().cloned());
        let mut bindings = HashMap::new();
        let mut submaps = HashMap::new();
        let mut submap_opts = HashMap::new();
        let m = mod_key(&raw.general.mod_key, &mut warnings);
        raw.general.mod_key = m.clone();
        for (k, v) in &raw.keys {
            if k == "submap" {
                submaps = parse_submaps(v, &m, &mut submap_opts, &mut warnings);
                continue;
            }
            let Some(v) = v.as_str() else {
                warnings.push(format!("[keys]: \"{k}\": the command must be a string"));
                continue;
            };
            match (parse_hotkey(&expand_mod(k, &m)), parse_command(v)) {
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
                _ => warnings.push(format!("[workspaces]: \"{k}\" = \"{v}\": expected \"1\"…\"9\" = \"monitor\"")),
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
                warnings.push(format!("[gaps.workspace] / [layout.workspace]: \"{k}\": expected \"1\"…\"9\""));
            }
        }
        warnings.extend(raw.files.validate());
        for c in bindings.values().chain(submaps.values().flat_map(|m: &HashMap<_, Command>| m.values())) {
            if let Command::Launcher(Some(t)) = c
                && !raw.launcher.has_tab(t)
            {
                warnings.push(format!("[keys]: \"launcher {t}\": there is no such tab"));
            }
        }
        Ok((
            Config {
                general: raw.general,
                gaps: raw.gaps,
                reserve: raw.reserve,
                layout: raw.layout,
                groups: raw.groups,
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
                file_manager: raw.files,
                pinned,
                submaps,
                submap_opts,
                files,
            },
            warnings,
        ))
    }

    /// Reads the user config; creates it from the default if missing.
    /// If the config is broken, returns the default one plus the error text.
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
                let (mut c, mut w) = Config::parse(DEFAULT).expect("the default config is valid");
                c.files = vec![path.clone()];
                w.insert(0, format!("{}: {e}; using the default config", path.display()));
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
    fn mod_variable_stands_for_the_chosen_modifier() {
        let text = "[general]\nmod = \"win\"\n[keys]\n\"$mod+h\" = \"focus left\"\n\"$mod+shift+h\" = \"move left\"\n\
                    [keys.submap.resize]\n\"$mod+h\" = \"resize left\"\n";
        let (c, w) = Config::parse(text).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.bindings.get(&parse_hotkey("win+h").unwrap()), Some(&Command::Focus(Dir::Left)));
        assert_eq!(c.bindings.get(&parse_hotkey("win+shift+h").unwrap()), Some(&Command::Move(Dir::Left)));
        assert!(c.submaps["resize"].contains_key(&parse_combo("win+h").unwrap()));
        // the default is the left Alt; a key without $mod is untouched
        let (c, _) = Config::parse("[keys]\n\"$mod+h\" = \"focus left\"\n\"ctrl+space\" = \"launcher\"").unwrap();
        assert!(c.bindings.contains_key(&parse_hotkey("alt+h").unwrap()));
        assert!(c.bindings.contains_key(&parse_hotkey("ctrl+space").unwrap()));
        // a wrong value: warning, back to alt
        let (c, w) = Config::parse("[general]\nmod = \"h\"\n[keys]\n\"$mod+h\" = \"focus left\"").unwrap();
        assert!(w.iter().any(|x| x.contains("[general] mod")));
        assert!(c.bindings.contains_key(&parse_hotkey("alt+h").unwrap()));
    }

    #[test]
    fn the_pause_names_its_key() {
        let mut b = HashMap::new();
        b.insert(parse_hotkey("alt+1").unwrap(), Command::Workspace(1));
        assert!(pause_text(true, &b).contains("tessel-msg pause"));
        b.insert(parse_hotkey("alt+shift+p").unwrap(), Command::Pause);
        assert!(pause_text(true, &b).ends_with("Alt + Shift + P to resume"), "{}", pause_text(true, &b));
        assert!(!pause_text(false, &b).contains("paused"));
    }

    #[test]
    fn hotkeys() {
        let (m, k) = parse_hotkey("Alt+Ctrl+L").unwrap();
        assert!(m.alt && m.ctrl && !m.shift);
        assert_eq!(k, Key { scan: 0x26, extended: false });
        assert_eq!(parse_hotkey("alt+left").unwrap().1, Key { scan: 0x4B, extended: true });
        assert!(parse_hotkey("ctrl+space").is_ok_and(|(m, _)| m.ctrl && !m.alt));
        assert!(parse_hotkey("shift+h").is_err() && parse_hotkey("h").is_err());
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
    fn group_commands() {
        let g = |s: &str| parse_command(&format!("group {s}"));
        assert_eq!(g("toggle"), Ok(Command::Group(GroupCmd::Toggle)));
        assert_eq!(g("next"), Ok(Command::Group(GroupCmd::Next)));
        assert_eq!(g("3"), Ok(Command::Group(GroupCmd::Tab(3))));
        assert_eq!(g("left"), Ok(Command::Group(GroupCmd::Into(Dir::Left))));
        assert_eq!(g("out"), Ok(Command::Group(GroupCmd::Out)));
        assert_eq!(g("in-out"), Ok(Command::Group(GroupCmd::InOut)));
        for bad in ["", "0", "sideways"] {
            assert!(g(bad).is_err(), "{bad}");
        }
        let (c, w) = Config::parse("[groups]\nheight = 0\nauto_add = false").unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!((c.groups.height, c.groups.gap, c.groups.auto_add, c.groups.keep_last), (0, 4, false, false));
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

[keys.submap.group]
once = true
"o" = "group out"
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
        assert_eq!(c.submaps["group"].len(), 1);
        assert_eq!(c.submap_opts["resize"], SubmapOpts::default());
        assert_eq!(c.submap_opts["group"], SubmapOpts { once: true, timeout: ONCE_TIMEOUT, show: true });
        let (c, w) = Config::parse("[keys.submap.a]\nonce = true\ntimeout = 0\n[keys.submap.b]\ntimeout = 1.5\nshow = false").unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.submap_opts["a"], SubmapOpts { once: true, timeout: Duration::ZERO, show: true });
        assert_eq!(c.submap_opts["b"], SubmapOpts { once: false, timeout: Duration::from_millis(1500), show: false });
        let (_, w) = Config::parse("[keys.submap.a]\nonce = 1\ntimeout = -1\nshow = \"no\"").unwrap();
        assert_eq!(w.len(), 3, "{w:?}");
        // default config: one resize submap, no warnings
        let (c, w) = Config::parse(DEFAULT).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(c.submaps.keys().collect::<Vec<_>>(), ["resize"]);
        // wrong types: warnings, not a broken config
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
        // regular expression: full match, not a substring
        assert!(c.rule_for("firefox.exe", "x", "Picture-in-Picture 2").is_none());
        assert_eq!(c.rule_for("Code.exe", "x", "y").and_then(|r| r.workspace), Some(2));
        assert!(c.rule_for("vscode.exe", "x", "y").is_none());
        // a bad expression matches nothing
        assert!(c.rule_for("a", "([bad", "b").is_none());
        // the old syntax (substring) works even without compile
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
        // cycle (more -> keys), missing and broken files: warnings, not an error
        assert_eq!(warn.len(), 3, "{warn:?}");
        assert!(warn.iter().any(|x| x.contains("cycle")));
        assert!(warn.iter().any(|x| x.contains("missing.toml")));
        assert!(warn.iter().any(|x| x.contains("broken.toml")));
        let hk = |s: &str| parse_hotkey(s).unwrap();
        assert_eq!(c.bindings.get(&hk("alt+z")), Some(&Command::Workspace(2)));
        assert_eq!(c.bindings.get(&hk("alt+x")), Some(&Command::Workspace(3)));
        // keys.toml over its own include, the main file last
        assert_eq!((c.gaps.inner, c.gaps.outer), (3, 20));
        assert_eq!(c.theme, "nord");
        assert_eq!(c.files[0], main);
        assert!(c.files.contains(&d.join("keys.toml")) && c.files.contains(&d.join("missing.toml")));
        // without a directory, include is skipped with a warning
        let (c, warn) = Config::parse(text).unwrap();
        assert_eq!((warn.len(), c.gaps.outer, c.files.len()), (1, 20, 0));
        // an error in the main file stays an error
        assert!(Config::parse_at("include = [\"keys.toml\"]\n[gaps]\ninner = \"x\"", Some(&main)).is_err());
        let _ = std::fs::remove_dir_all(&d);
    }
}
