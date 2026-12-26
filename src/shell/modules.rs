//! Bar modules (like in waybar): built-in and custom (scripts).
//!
//! The shared parts live here: module types and their defaults, click actions, format strings
//! with `{placeholders}`, strftime for the clock, the icon table, state thresholds and the data
//! store of background threads (scripts, media, GPU, disk). Threads never block the UI:
//! they write into the store and wake it via `post_bar`.

pub mod custom;
pub mod disk;
pub mod gpu;
pub mod media;
pub mod notify;

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::Duration;

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use super::bar_cfg::{BarCfg, ModCfg};
use crate::log;

// ---------- module types ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Logo,
    Workspaces,
    Scratchpad,
    Title,
    Tray,
    Barcode,
    Clock,
    Cpu,
    Mem,
    Net,
    Volume,
    Kbd,
    Battery,
    Disk,
    Gpu,
    Media,
    Notify,
    Text,
    Spacer,
    Separator,
    Custom,
}

impl Kind {
    /// Type by type name ("clock", "custom", aliases).
    pub fn parse(s: &str) -> Option<Kind> {
        Some(match s.trim().to_ascii_lowercase().as_str() {
            "logo" => Kind::Logo,
            "workspaces" => Kind::Workspaces,
            "scratchpad" | "scratch" => Kind::Scratchpad,
            "title" | "window" => Kind::Title,
            "tray" => Kind::Tray,
            "barcode" => Kind::Barcode,
            "clock" => Kind::Clock,
            "cpu" => Kind::Cpu,
            "mem" | "memory" => Kind::Mem,
            "net" | "network" => Kind::Net,
            "volume" | "audio" | "pulseaudio" => Kind::Volume,
            "kbd" | "lang" | "language" | "keyboard" => Kind::Kbd,
            "battery" => Kind::Battery,
            "disk" => Kind::Disk,
            "gpu" => Kind::Gpu,
            "media" | "mpris" => Kind::Media,
            "notifications" | "notification" | "notify" => Kind::Notify,
            "text" | "label" => Kind::Text,
            "spacer" => Kind::Spacer,
            "separator" | "sep" => Kind::Separator,
            "custom" => Kind::Custom,
            _ => return None,
        })
    }

    /// Module type by its name in the layout: "cpu", "clock#utc", "custom/temp", or `type = …` in the config.
    pub fn of(name: &str, cfg: Option<&ModCfg>) -> Option<Kind> {
        if let Some(k) = cfg.and_then(|c| c.kind.as_deref()) {
            return Kind::parse(k);
        }
        if name.starts_with("custom/") {
            return Some(Kind::Custom);
        }
        Kind::parse(name.split('#').next().unwrap_or(name))
    }

    /// Canonical type name (the key in `[style.bar.module.*]`).
    pub fn key(self) -> &'static str {
        match self {
            Kind::Logo => "logo",
            Kind::Workspaces => "workspaces",
            Kind::Scratchpad => "scratchpad",
            Kind::Title => "title",
            Kind::Tray => "tray",
            Kind::Barcode => "barcode",
            Kind::Clock => "clock",
            Kind::Cpu => "cpu",
            Kind::Mem => "mem",
            Kind::Net => "net",
            Kind::Volume => "volume",
            Kind::Kbd => "kbd",
            Kind::Battery => "battery",
            Kind::Disk => "disk",
            Kind::Gpu => "gpu",
            Kind::Media => "media",
            Kind::Notify => "notifications",
            Kind::Text => "text",
            Kind::Spacer => "spacer",
            Kind::Separator => "separator",
            Kind::Custom => "custom",
        }
    }

    fn base_toml(self) -> &'static str {
        match self {
            Kind::Logo => BASE_LOGO,
            Kind::Workspaces => BASE_WORKSPACES,
            Kind::Scratchpad => BASE_SCRATCH,
            Kind::Title => BASE_TITLE,
            Kind::Tray => BASE_TRAY,
            Kind::Barcode => BASE_BARCODE,
            Kind::Clock => BASE_CLOCK,
            Kind::Cpu => BASE_CPU,
            Kind::Mem => BASE_MEM,
            Kind::Net => BASE_NET,
            Kind::Volume => BASE_VOLUME,
            Kind::Kbd => BASE_KBD,
            Kind::Battery => BASE_BATTERY,
            Kind::Disk => BASE_DISK,
            Kind::Gpu => BASE_GPU,
            Kind::Media => BASE_MEDIA,
            Kind::Notify => BASE_NOTIFY,
            Kind::Text => "format = \"\"",
            Kind::Spacer => BASE_SPACER,
            Kind::Separator => BASE_SEPARATOR,
            Kind::Custom => BASE_CUSTOM,
        }
    }

    /// Whether the module is drawn as a "text" block (label, icon, meter, value).
    pub fn texty(self) -> bool {
        matches!(
            self,
            Kind::Cpu
                | Kind::Mem
                | Kind::Net
                | Kind::Volume
                | Kind::Kbd
                | Kind::Battery
                | Kind::Disk
                | Kind::Gpu
                | Kind::Media
                | Kind::Notify
                | Kind::Text
                | Kind::Custom
        )
    }
}

// Defaults reproduce the current bar look exactly. Text modules start from BASE_TEXT.
const BASE_TEXT: &str = r##"
color = "ink"
label_color = "ink_faint"
font = { family = "mono", size = 11, weight = 500 }
label_font = { family = "mono", size = 7.5, weight = 500 }
icon_font = { family = "icons", size = 12, weight = 400 }
icon_size = 14
padding = [4, 6]
margin = [10, 0]
inset = 3
meter_fill = ["accent2", "accent"]
meter_track = "#96beff@0.12"
meter_width = 26
meter_height = 3
[state.warning]
meter_fill = ["warn", "crit"]
[state.critical]
meter_fill = ["warn", "crit"]
color = "crit"
"##;

const BASE_LOGO: &str = r##"
color = "accent"
color2 = "accent2"
inner = "bg@0.85"
icon_size = 7
icon_font = { family = "icons", size = 14, weight = 400 }
padding = [4, 4]
margin = [0, 8]
inset = 0
on_click = "launcher"
on_right_click = "start"
on_scroll_up = "workspace prev"
on_scroll_down = "workspace next"
[state.pause]
color = "warn"
color2 = "crit"
[state.game]
color = "crit"
color2 = "accent3"
"##;

const BASE_WORKSPACES: &str = r##"
format = "{index:02}"
font = { family = "mono", size = 11.5, weight = 500 }
icon_font = { family = "icons", size = 12, weight = 400 }
icon_size = 14
min_width = 23
padding = [3, 3]
spacing = 2
margin = [0, 2]
inset = 3
offset_y = -1.5
dot_alpha = 0.8
brackets_size = 4
show_empty = true
on_click = "workspace {index}"
on_scroll_up = "workspace prev"
on_scroll_down = "workspace next"
[state.empty]
color = "ink_faint"
[state.occupied]
color = "ink"
[state.visible]
color = "accent2"
[state.focused]
color = "accent"
bg = ["accent@0", "accent@0.14"]
brackets = "accent"
dot_alpha = 1.0
"##;

const BASE_SCRATCH: &str = r##"
format = "S·{count}"
color = "accent3@0.6"
font = { family = "mono", size = 11.5, weight = 500 }
min_width = 34
padding = [4, 4]
margin = [4, 0]
inset = 3
offset_y = -1.5
brackets_size = 4
on_click = "scratchpad"
[state.shown]
color = "accent3"
bg = ["accent3@0", "accent3@0.18"]
brackets = "accent3"
"##;

const BASE_TITLE: &str = r##"
format = "{title}"
color = "ink"
font = { family = "sans", size = 12, weight = 500 }
bg = "#96beff@0.05"
hover = "#96beff@0.10"
border = "accent@0.6"
icon_size = 16
padding = [8, 11]
inset = 4
max_width = 0.42
"##;

const BASE_TRAY: &str = r##"
icon_size = 16
spacing = 9
margin = [14, 4]
inset = 3
border = "line"
icon_color = "ink_dim"
icon_font = { family = "icons", size = 9, weight = 400 }
"##;

const BASE_BARCODE: &str = r##"
color = "ink_dim@0.55"
margin = [12, 0]
inset = 7
min_monitor_width = 1400
"##;

const BASE_CLOCK: &str = r##"
format = "%H:%M"
format_date = "%a, %-d %b"
lang = "en"
fill = "grad:chrome"
color = "ink"
label_color = "ink_dim"
font = { family = "display", size = 12, weight = 400 }
label_font = { family = "mono", size = 7.5, weight = 500 }
brackets = "accent@0.85"
brackets_size = 5
padding = [8, 8]
margin = [14, 0]
inset = 2
on_click = "popup"
on_right_click = "notifications"
"##;

const BASE_CPU: &str = r##"
label = "CPU"
format = "{usage}%"
meter = true
priority = 3
states = { warning = 85 }
on_click = "popup"
on_right_click = "task-manager"
"##;

const BASE_MEM: &str = r##"
label = "MEM"
format = "{percentage}%"
meter = true
priority = 4
states = { warning = 85 }
on_click = "popup"
on_right_click = "task-manager"
"##;

const BASE_NET: &str = r##"
format = "↓{down} ↑{up}"
priority = 5
on_click = "popup"
on_right_click = "quick-settings"
[state.wifi]
icon = "\uE701"
[state.wired]
icon = "\uE839"
[state.disconnected]
icon = "\uF384"
format = "OFF"
color = "crit"
priority = 1
"##;

const BASE_VOLUME: &str = r##"
format = "{volume}"
priority = 1
format_icons = ["\uE992", "\uE993", "\uE994", "\uE995"]
step = 2
on_click = "popup"
on_right_click = "volume-mute"
on_middle_click = "volume-mute"
on_scroll_up = "volume-up"
on_scroll_down = "volume-down"
[state.silent]
color = "ink_dim"
[state.muted]
icon = "\uE74F"
color = "ink_faint"
[state.unavailable]
icon = "\uE74F"
format = "—"
color = "ink_faint"
"##;

const BASE_KBD: &str = r##"
label = "KB"
format = "{lang}"
priority = 0
on_click = "switch-layout"
"##;

const BASE_BATTERY: &str = r##"
label = "BAT"
format = "{capacity}%"
meter = true
priority = 2
states = { critical = 15 }
on_click = "quick-settings"
[state.charging]
format = "{capacity}%+"
color = "ink"
"##;

const BASE_DISK: &str = r##"
label = "DSK"
format = "{free}"
path = "C:\\"
meter = true
interval = 30
priority = 6
states = { warning = 90 }
on_click = "exec explorer.exe ::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"
"##;

const BASE_GPU: &str = r##"
label = "GPU"
format = "{util}%"
meter = true
interval = 2
device = 0
priority = 4
states = { warning = 85 }
tooltip = "{name}: {util}%, {temp} °C, VRAM {mem_used} of {mem_total}"
on_click = "popup"
on_right_click = "task-manager"
"##;

const BASE_MEDIA: &str = r##"
format = "{song}"
icon = "\uE8D6"
max_width = 260
interval = 2
priority = 6
on_click = "media-toggle"
on_right_click = "media-next"
on_scroll_up = "media-prev"
on_scroll_down = "media-next"
[state.paused]
color = "ink_dim"
"##;

const BASE_NOTIFY: &str = r##"
format = "{count}"
icon = "\uEA8F"
priority = 2
on_click = "popup"
on_right_click = "notifications"
[state.empty]
format = ""
color = "ink_faint"
[state.new]
color = "accent"
[state.denied]
format = "!"
color = "ink_faint"
"##;

const BASE_SPACER: &str = r##"
min_width = 12
margin = 0
"##;

const BASE_SEPARATOR: &str = r##"
border = "line"
margin = [6, 6]
inset = 8
"##;

const BASE_CUSTOM: &str = r##"
format = "{text}"
interval = 5
timeout = 10
restart_max = 60
mode = "interval"
return = "text"
"##;

/// Defaults for a module type (text modules: on top of the shared BASE_TEXT).
pub fn base(kind: Kind) -> ModCfg {
    static CACHE: OnceLock<Mutex<HashMap<Kind, ModCfg>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some(c) = cache.lock().unwrap().get(&kind) {
        return c.clone();
    }
    let parse = |s: &str| {
        toml::from_str::<ModCfg>(s).unwrap_or_else(|e| {
            log::error(format!("bar: built-in defaults of module {kind:?} are broken: {e}"));
            ModCfg::default()
        })
    };
    let mut c = if kind.texty() { parse(BASE_TEXT) } else { ModCfg::default() };
    c.over(&parse(kind.base_toml()));
    cache.lock().unwrap().insert(kind, c.clone());
    c
}

// ---------- actions ----------

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Button {
    Left,
    Right,
    Middle,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MediaCmd {
    Toggle,
    Next,
    Prev,
}

/// What to do on a click or wheel scroll.
#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    None,
    /// Show / hide the launcher.
    Launcher,
    /// Press a key combination (Win+A, ...).
    Keys(Vec<VIRTUAL_KEY>),
    /// A command for the Tessel core ("workspace next").
    Command(String),
    /// Run a program (visible, without admin rights).
    Run(String),
    /// A command in a hidden console; when it finishes, refresh the module (by name).
    Shell(String, Option<String>),
    VolumeMute,
    Volume(i32),
    Media(MediaCmd),
    Tray(super::tray::Key, super::tray::Button),
    TrayToggle,
    /// The module's own popup (calendar, sound, network, CPU, memory, GPU).
    Popup,
}

/// Parse an action string: built-in names, "exec …", "shell …", "keys win+a", otherwise a core command.
pub fn action(s: &str, step: i32) -> Action {
    let s = s.trim();
    let (head, arg) = match s.split_once(char::is_whitespace) {
        Some((h, a)) => (h, a.trim()),
        None => (s, ""),
    };
    let n = |d: i32| arg.parse::<i32>().map(|v| v.abs()).unwrap_or(d.abs());
    match head.to_ascii_lowercase().as_str() {
        "" | "none" => Action::None,
        "launcher" if arg.is_empty() => Action::Launcher,
        "start" => Action::Keys(vec![VK_LWIN]),
        "quick-settings" => Action::Keys(vec![VK_LWIN, VK_A]),
        "notifications" => Action::Keys(vec![VK_LWIN, VK_N]),
        "switch-layout" => Action::Keys(vec![VK_LWIN, VK_SPACE]),
        "task-manager" => Action::Run("taskmgr.exe".into()),
        "volume-mute" => Action::VolumeMute,
        "volume-up" => Action::Volume(n(step)),
        "volume-down" => Action::Volume(-n(step)),
        "media-toggle" | "media-play-pause" => Action::Media(MediaCmd::Toggle),
        "media-next" => Action::Media(MediaCmd::Next),
        "media-prev" | "media-previous" => Action::Media(MediaCmd::Prev),
        "tray-toggle" => Action::TrayToggle,
        "popup" => Action::Popup,
        "keys" => match keys(arg) {
            Some(k) => Action::Keys(k),
            None => {
                log::warn(format!("bar: unrecognized keys \"{arg}\""));
                Action::None
            }
        },
        "exec" | "run" if !arg.is_empty() => Action::Run(arg.to_string()),
        "shell" if !arg.is_empty() => Action::Shell(arg.to_string(), None),
        _ => {
            if let Err(e) = crate::config::parse_command(s) {
                log::warn(format!("bar: action \"{s}\": {e}"));
                return Action::None;
            }
            Action::Command(s.to_string())
        }
    }
}

/// "win+shift+s" → virtual keys.
pub fn keys(s: &str) -> Option<Vec<VIRTUAL_KEY>> {
    let mut v = vec![];
    for p in s.split('+').map(|p| p.trim().to_ascii_lowercase()) {
        let k = match p.as_str() {
            "win" | "super" | "lwin" => VK_LWIN,
            "ctrl" | "control" => VK_CONTROL,
            "shift" => VK_SHIFT,
            "alt" => VK_MENU,
            "space" => VK_SPACE,
            "tab" => VK_TAB,
            "enter" | "return" => VK_RETURN,
            "esc" | "escape" => VK_ESCAPE,
            "backspace" => VK_BACK,
            "delete" | "del" => VK_DELETE,
            "insert" | "ins" => VK_INSERT,
            "left" => VK_LEFT,
            "right" => VK_RIGHT,
            "up" => VK_UP,
            "down" => VK_DOWN,
            "home" => VK_HOME,
            "end" => VK_END,
            "pageup" => VK_PRIOR,
            "pagedown" => VK_NEXT,
            "printscreen" | "print" => VK_SNAPSHOT,
            "mute" => VK_VOLUME_MUTE,
            "play" | "playpause" => VK_MEDIA_PLAY_PAUSE,
            k if k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric()) => {
                VIRTUAL_KEY(k.to_ascii_uppercase().as_bytes()[0] as u16)
            }
            k if k.starts_with('f') && k[1..].parse::<u16>().is_ok_and(|n| (1..=24).contains(&n)) => {
                VIRTUAL_KEY(VK_F1.0 + k[1..].parse::<u16>().unwrap() - 1)
            }
            _ => return None,
        };
        v.push(k);
    }
    (!v.is_empty()).then_some(v)
}

// ---------- format strings ----------

/// Substitute `{key}`, `{key:02}` (zero-padded), `{key:>6}` / `{key:<6}` / `{key:6}` (width),
/// `{key:.20}` (truncate to 20 chars with "…"). `{{` and `}}` are literal braces. Unknown keys stay as is.
pub fn fmt(tpl: &str, get: &dyn Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(tpl.len() + 8);
    let mut it = tpl.char_indices().peekable();
    while let Some((i, ch)) = it.next() {
        match ch {
            '{' if it.peek().map(|p| p.1) == Some('{') => {
                it.next();
                out.push('{');
            }
            '}' if it.peek().map(|p| p.1) == Some('}') => {
                it.next();
                out.push('}');
            }
            '{' => {
                let rest = &tpl[i + 1..];
                let Some(end) = rest.find('}') else {
                    out.push_str(&tpl[i..]);
                    break;
                };
                let inner = &rest[..end];
                let (key, spec) = inner.split_once(':').unwrap_or((inner, ""));
                match get(key.trim()) {
                    Some(v) => out.push_str(&apply_spec(&v, spec)),
                    None => {
                        out.push('{');
                        out.push_str(inner);
                        out.push('}');
                    }
                }
                for _ in 0..inner.chars().count() + 1 {
                    it.next();
                }
            }
            c => out.push(c),
        }
    }
    out
}

fn apply_spec(v: &str, spec: &str) -> String {
    let (spec, prec) = match spec.split_once('.') {
        Some((s, p)) => (s, p.parse::<usize>().ok()),
        None => (spec, None),
    };
    let mut s = v.to_string();
    if let Some(p) = prec
        && s.chars().count() > p
    {
        s = s.chars().take(p.saturating_sub(1)).collect::<String>() + "…";
    }
    let pad = |s: String, width: usize, left: bool, fill: char| {
        let n = s.chars().count();
        if n >= width {
            return s;
        }
        let f: String = std::iter::repeat_n(fill, width - n).collect();
        if left { f + &s } else { s + &f }
    };
    if let Some(w) = spec.strip_prefix('0').and_then(|w| w.parse::<usize>().ok()) {
        // zeros go after the minus sign
        return match s.strip_prefix('-') {
            Some(rest) => format!("-{}", pad(rest.to_string(), w.saturating_sub(1), true, '0')),
            None => pad(s, w, true, '0'),
        };
    }
    if let Some(w) = spec.strip_prefix('>').and_then(|w| w.parse::<usize>().ok()) {
        return pad(s, w, true, ' ');
    }
    if let Ok(w) = spec.strip_prefix('<').unwrap_or(spec).parse::<usize>() {
        return pad(s, w, false, ' ');
    }
    s
}

// ---------- icons ----------

/// Short names for Segoe Fluent Icons glyphs.
const GLYPHS: &[(&str, char)] = &[
    ("add", '\u{E710}'),
    ("airplane", '\u{E709}'),
    ("battery", '\u{E83F}'),
    ("bell", '\u{EA8F}'),
    ("bluetooth", '\u{E702}'),
    ("brightness", '\u{E706}'),
    ("calendar", '\u{E787}'),
    ("camera", '\u{E722}'),
    ("chat", '\u{E8BD}'),
    ("check", '\u{E73E}'),
    ("clock", '\u{E823}'),
    ("close", '\u{E711}'),
    ("cloud", '\u{E753}'),
    ("code", '\u{E943}'),
    ("contact", '\u{E77B}'),
    ("delete", '\u{E74D}'),
    ("disk", '\u{EDA2}'),
    ("display", '\u{E7F4}'),
    ("document", '\u{E8A5}'),
    ("download", '\u{E896}'),
    ("edit", '\u{E70F}'),
    ("error", '\u{E783}'),
    ("ethernet", '\u{E839}'),
    ("flash", '\u{E945}'),
    ("folder", '\u{E8B7}'),
    ("game", '\u{E7FC}'),
    ("globe", '\u{E774}'),
    ("headphones", '\u{E7F6}'),
    ("home", '\u{E80F}'),
    ("info", '\u{E946}'),
    ("keyboard", '\u{E765}'),
    ("link", '\u{E71B}'),
    ("location", '\u{E81D}'),
    ("lock", '\u{E72E}'),
    ("mail", '\u{E715}'),
    ("microphone", '\u{E720}'),
    ("moon", '\u{E708}'),
    ("music", '\u{E8D6}'),
    ("mute", '\u{E74F}'),
    ("next", '\u{E893}'),
    ("no-network", '\u{F384}'),
    ("pause", '\u{E769}'),
    ("people", '\u{E716}'),
    ("phone", '\u{E717}'),
    ("pin", '\u{E718}'),
    ("play", '\u{E768}'),
    ("power", '\u{E7E8}'),
    ("prev", '\u{E892}'),
    ("print", '\u{E749}'),
    ("refresh", '\u{E72C}'),
    ("save", '\u{E74E}'),
    ("search", '\u{E721}'),
    ("settings", '\u{E713}'),
    ("share", '\u{E72D}'),
    ("shield", '\u{EA18}'),
    ("speaker", '\u{E7F5}'),
    ("star", '\u{E734}'),
    ("sun", '\u{E706}'),
    ("terminal", '\u{E756}'),
    ("upload", '\u{E898}'),
    ("user", '\u{E77B}'),
    ("video", '\u{E714}'),
    ("volume", '\u{E767}'),
    ("warning", '\u{E7BA}'),
    ("web", '\u{E774}'),
    ("wifi", '\u{E701}'),
];

/// An icon from the config.
#[derive(Clone, Debug, PartialEq)]
pub enum Icon {
    /// Text / a glyph of the icon font.
    Glyph(String),
    /// A PNG file.
    Png(String),
}

/// "\uE774", "wifi", "U+E774", "0xE774", "icons\\temp.png" (relative to the config folder).
pub fn icon(spec: &str) -> Option<Icon> {
    let s = spec.trim();
    if s.is_empty() || s.eq_ignore_ascii_case("none") {
        return None;
    }
    if s.to_ascii_lowercase().ends_with(".png") {
        let p = std::path::Path::new(s);
        let full = if p.is_absolute() {
            p.to_path_buf()
        } else {
            crate::config::config_path().parent().map(|d| d.join(p)).unwrap_or_else(|| p.to_path_buf())
        };
        return Some(Icon::Png(full.to_string_lossy().into_owned()));
    }
    let hex = s.strip_prefix("U+").or_else(|| s.strip_prefix("u+")).or_else(|| s.strip_prefix("0x"));
    if let Some(h) = hex
        && let Some(c) = u32::from_str_radix(h, 16).ok().and_then(char::from_u32)
    {
        return Some(Icon::Glyph(c.to_string()));
    }
    let lower = s.to_ascii_lowercase();
    if let Some((_, c)) = GLYPHS.iter().find(|(n, _)| *n == lower) {
        return Some(Icon::Glyph(c.to_string()));
    }
    Some(Icon::Glyph(s.to_string()))
}

/// Icon for a level 0–100 from the `format_icons` list. The first is for exactly 0, the rest split 1–100.
pub fn level_icon(icons: &[String], v: u32) -> Option<String> {
    match icons.len() {
        0 => None,
        1 => Some(icons[0].clone()),
        n => {
            let i = if v == 0 { 0 } else { 1 + ((v.min(100) as usize * (n - 1)) / 100).min(n - 2) };
            Some(icons[i].clone())
        }
    }
}

// ---------- states ----------

/// State by thresholds: the highest threshold passed (`inverse`: the lowest, for the battery).
pub fn state_for(states: &HashMap<String, f32>, v: f32, inverse: bool) -> Option<String> {
    let mut pass: Vec<(&String, f32)> =
        states.iter().filter(|(_, t)| if inverse { v <= **t } else { v >= **t }).map(|(k, t)| (k, *t)).collect();
    pass.sort_by(|a, b| a.1.total_cmp(&b.1).then_with(|| a.0.cmp(b.0)));
    if inverse { pass.first() } else { pass.last() }.map(|(k, _)| (*k).clone())
}

// ---------- clock ----------

/// Time for `strftime` (local).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Tm {
    pub year: u16,
    pub month: u16,
    pub day: u16,
    /// 0 is Sunday.
    pub wday: u16,
    pub hour: u16,
    pub min: u16,
    pub sec: u16,
}

impl Tm {
    pub fn now() -> Tm {
        let t = unsafe { windows::Win32::System::SystemInformation::GetLocalTime() };
        Tm {
            year: t.wYear,
            month: t.wMonth,
            day: t.wDay,
            wday: t.wDayOfWeek,
            hour: t.wHour,
            min: t.wMinute,
            sec: t.wSecond,
        }
    }

    fn yday(&self) -> u32 {
        const CUM: [u32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
        let y = self.year as u32;
        let leap = (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400);
        let m = (self.month as usize).clamp(1, 12);
        CUM[m - 1] + self.day as u32 + if leap && m > 2 { 1 } else { 0 }
    }
}

pub(crate) const DAYS_UK: [&str; 7] = ["НД", "ПН", "ВТ", "СР", "ЧТ", "ПТ", "СБ"];
pub(crate) const DAYS_UK_LONG: [&str; 7] = ["неділя", "понеділок", "вівторок", "середа", "четвер", "пʼятниця", "субота"];
pub(crate) const MONTHS_UK: [&str; 12] = ["СІЧ", "ЛЮТ", "БЕР", "КВІ", "ТРА", "ЧЕР", "ЛИП", "СЕР", "ВЕР", "ЖОВ", "ЛИС", "ГРУ"];
pub(crate) const MONTHS_UK_LONG: [&str; 12] = [
    "січень",
    "лютий",
    "березень",
    "квітень",
    "травень",
    "червень",
    "липень",
    "серпень",
    "вересень",
    "жовтень",
    "листопад",
    "грудень",
];
pub(crate) const MONTHS_UK_GEN: [&str; 12] = [
    "січня",
    "лютого",
    "березня",
    "квітня",
    "травня",
    "червня",
    "липня",
    "серпня",
    "вересня",
    "жовтня",
    "листопада",
    "грудня",
];
// short names are upper-case like the Ukrainian ones (the bar's date line is all caps)
pub(crate) const DAYS_EN: [&str; 7] = ["SUN", "MON", "TUE", "WED", "THU", "FRI", "SAT"];
pub(crate) const DAYS_EN_LONG: [&str; 7] = ["Sunday", "Monday", "Tuesday", "Wednesday", "Thursday", "Friday", "Saturday"];
pub(crate) const MONTHS_EN: [&str; 12] = ["JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"];
pub(crate) const MONTHS_EN_LONG: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// strftime: %H %I %M %S %p %d %e %m %y %Y %a %A %b %B %q (genitive month name in Ukrainian: "грудня";
/// the same as %B in English) %j %u %w %%. `%-d`, `%-H`… drop the leading zero.
/// `en`: English day / month names, otherwise Ukrainian (the clock module's `lang`, "en" by default).
pub fn strftime(f: &str, t: &Tm, en: bool) -> String {
    let mut out = String::new();
    let mut it = f.chars().peekable();
    let wd = (t.wday % 7) as usize;
    let mo = (t.month as usize).clamp(1, 12) - 1;
    while let Some(c) = it.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let mut nopad = false;
        if it.peek() == Some(&'-') {
            nopad = true;
            it.next();
        }
        let num = |v: u32, w: usize| if nopad { v.to_string() } else { format!("{v:0w$}") };
        let Some(k) = it.next() else {
            out.push('%');
            break;
        };
        let h12 = match t.hour % 12 {
            0 => 12,
            h => h,
        } as u32;
        match k {
            'H' => out.push_str(&num(t.hour as u32, 2)),
            'I' => out.push_str(&num(h12, 2)),
            'M' => out.push_str(&num(t.min as u32, 2)),
            'S' => out.push_str(&num(t.sec as u32, 2)),
            'p' => out.push_str(if t.hour < 12 { "AM" } else { "PM" }),
            'd' => out.push_str(&num(t.day as u32, 2)),
            'e' => out.push_str(&if nopad { t.day.to_string() } else { format!("{:>2}", t.day) }),
            'm' => out.push_str(&num(t.month as u32, 2)),
            'y' => out.push_str(&num(t.year as u32 % 100, 2)),
            'Y' => out.push_str(&t.year.to_string()),
            'j' => out.push_str(&num(t.yday(), 3)),
            'u' => out.push_str(&(if wd == 0 { 7 } else { wd }).to_string()),
            'w' => out.push_str(&wd.to_string()),
            'a' => out.push_str(if en { DAYS_EN[wd] } else { DAYS_UK[wd] }),
            'A' => out.push_str(if en { DAYS_EN_LONG[wd] } else { DAYS_UK_LONG[wd] }),
            'b' | 'h' => out.push_str(if en { MONTHS_EN[mo] } else { MONTHS_UK[mo] }),
            'B' => out.push_str(if en { MONTHS_EN_LONG[mo] } else { MONTHS_UK_LONG[mo] }),
            'q' => out.push_str(if en { MONTHS_EN_LONG[mo] } else { MONTHS_UK_GEN[mo] }),
            'n' => out.push('\n'),
            '%' => out.push('%'),
            other => {
                out.push('%');
                out.push(other);
            }
        }
    }
    out
}

// ---------- background data ----------

/// What a custom module's script returned.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Output {
    pub text: String,
    pub tooltip: String,
    pub classes: Vec<String>,
    pub color: Option<String>,
    pub icon: Option<String>,
    pub percentage: Option<f32>,
    pub alt: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct MediaInfo {
    pub title: String,
    pub artist: String,
    pub album: String,
    /// AppUserModelID of the source app.
    pub app: String,
    pub playing: bool,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct GpuInfo {
    pub name: String,
    /// Utilization, %.
    pub util: u32,
    pub mem_util: u32,
    /// °C
    pub temp: u32,
    /// Bytes.
    pub mem_used: u64,
    pub mem_total: u64,
    /// Board power draw and its limit, W (0: the card does not report it).
    pub power: u32,
    pub power_limit: u32,
    /// Graphics and memory clocks, MHz.
    pub clock: u32,
    pub mem_clock: u32,
    /// Fan, % of its maximum (None: no fan reported, e.g. a laptop).
    pub fan: Option<u32>,
    pub driver: String,
}

/// The GPU load over the last samples (for the popup's graph), and how often they are taken.
#[derive(Clone, Debug, Default)]
pub struct GpuHistory {
    pub every_s: f32,
    pub util: std::collections::VecDeque<f32>,
}

/// A notification in Windows' notification center.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Note {
    pub id: u32,
    /// The app's display name, and its AppUserModelID (to open it).
    pub app: String,
    pub aumid: String,
    /// FILETIME ticks (UTC).
    pub time: i64,
    pub title: String,
    pub body: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Notes {
    /// Newest first. Read only for the popup (see `notify`): `current` says if it is up to date.
    pub list: Vec<Note>,
    pub current: bool,
    /// How many there are, as Windows tells it (None: not known yet).
    pub count: Option<usize>,
    /// How many of them arrived since the popup was last opened.
    pub new: usize,
    /// The newest time already seen (the popup was opened after it): later ones are "new".
    pub seen: i64,
    /// Whether Windows lets Tessel read them (None: not asked yet).
    pub allowed: Option<bool>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DiskInfo {
    pub total: u64,
    pub free: u64,
}

/// Data of the background threads (a snapshot for a frame).
#[derive(Clone, Debug, Default)]
pub struct Store {
    pub custom: HashMap<String, Output>,
    pub media: Option<MediaInfo>,
    pub gpu: HashMap<u32, GpuInfo>,
    pub gpu_hist: HashMap<u32, GpuHistory>,
    pub disk: HashMap<String, DiskInfo>,
    pub notes: Notes,
}

static STORE: Mutex<Option<Store>> = Mutex::new(None);

/// Data snapshot for a frame.
pub fn store() -> Store {
    STORE.lock().unwrap().clone().unwrap_or_default()
}

/// Modify the store; if anything changed, wake the bar.
pub fn update(f: impl FnOnce(&mut Store) -> bool) {
    let changed = {
        let mut g = STORE.lock().unwrap();
        f(g.get_or_insert_with(Store::default))
    };
    if changed {
        super::post_bar();
    }
}

/// Control of a background thread: stop and "kick" (refresh now).
pub struct Ctl {
    stop: AtomicBool,
    kicked: Mutex<bool>,
    cv: Condvar,
    job: Mutex<Option<Arc<custom::Job>>>,
}

impl Ctl {
    fn new() -> Arc<Ctl> {
        Arc::new(Ctl {
            stop: AtomicBool::new(false),
            kicked: Mutex::new(false),
            cv: Condvar::new(),
            job: Mutex::new(None),
        })
    }

    pub fn stopped(&self) -> bool {
        self.stop.load(Ordering::SeqCst)
    }

    /// Wait for `d` or a kick. false means the thread should exit.
    pub fn wait(&self, d: Duration) -> bool {
        let g = self.kicked.lock().unwrap();
        let mut g = self.cv.wait_timeout_while(g, d, |k| !*k && !self.stopped()).unwrap().0;
        *g = false;
        !self.stopped()
    }

    pub fn kick(&self) {
        *self.kicked.lock().unwrap() = true;
        self.cv.notify_all();
    }

    pub fn set_job(&self, j: Option<Arc<custom::Job>>) {
        *self.job.lock().unwrap() = j;
    }

    fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(j) = self.job.lock().unwrap().take() {
            j.kill();
        }
        self.kick();
    }
}

struct Worker {
    sig: String,
    ctl: Arc<Ctl>,
}

static WORKERS: Mutex<Option<HashMap<String, Worker>>> = Mutex::new(None);

fn secs(v: Option<f32>, default: f32, min: f32) -> Duration {
    Duration::from_secs_f32(v.filter(|v| v.is_finite()).unwrap_or(default).clamp(min, 86_400.0))
}

/// Effective module settings: the type's defaults + `[bar.module.<name>]`.
pub fn effective(name: &str, cfg: &BarCfg) -> Option<(Kind, ModCfg)> {
    let user = cfg.module_cfg(name);
    let kind = Kind::of(name, user.as_deref())?;
    let mut c = base(kind);
    if let Some(u) = user {
        c.over(&u);
    }
    Some((kind, c))
}

/// Body of a background thread.
type Run = Box<dyn FnOnce(Arc<Ctl>) + Send>;

/// Start / stop background threads to match the current config (stop the unneeded ones, restart changed ones).
pub fn sync(cfg: &BarCfg) {
    let mut want: Vec<(String, String, Run)> = vec![];
    if cfg.enabled {
        for name in cfg.used_modules() {
            let Some((kind, c)) = effective(&name, cfg) else { continue };
            match kind {
                Kind::Custom => {
                    let Some(exec) = c.exec.clone().filter(|e| !e.trim().is_empty()) else {
                        log::warn(format!("bar: module \"{name}\" has no exec, skipping"));
                        continue;
                    };
                    let job = custom::Spec {
                        name: name.clone(),
                        exec,
                        stream: c.mode.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("stream")),
                        json: c.output.as_deref().is_some_and(|m| m.eq_ignore_ascii_case("json")),
                        interval: c.interval.filter(|v| *v > 0.0).map(|v| secs(Some(v), 5.0, 0.5)),
                        timeout: secs(c.timeout, 10.0, 0.5),
                        restart_max: secs(c.restart_max, 60.0, 1.0),
                    };
                    let sig = format!("{job:?}");
                    want.push((format!("custom:{name}"), sig, Box::new(move |ctl| custom::worker(job, ctl))));
                }
                Kind::Notify => {
                    want.push(("notify".into(), String::new(), Box::new(notify::worker)));
                }
                Kind::Media => {
                    let iv = secs(c.interval, 2.0, 0.5);
                    want.push(("media".into(), format!("{iv:?}"), Box::new(move |ctl| media::worker(ctl, iv))));
                }
                Kind::Gpu => {
                    let iv = secs(c.interval, 2.0, 0.5);
                    let dev = c.device.unwrap_or(0);
                    want.push((
                        format!("gpu:{dev}"),
                        format!("{iv:?}"),
                        Box::new(move |ctl| gpu::worker(ctl, dev, iv)),
                    ));
                }
                Kind::Disk => {
                    let iv = secs(c.interval, 30.0, 1.0);
                    let path = c.path.clone().unwrap_or_else(|| "C:\\".into());
                    let key = format!("disk:{path}");
                    want.push((key, format!("{iv:?}"), Box::new(move |ctl| disk::worker(ctl, path, iv))));
                }
                _ => {}
            }
        }
    }
    let mut g = WORKERS.lock().unwrap();
    let workers = g.get_or_insert_with(HashMap::new);
    let keep: Vec<(String, String)> = want.iter().map(|(k, s, _)| (k.clone(), s.clone())).collect();
    workers.retain(|k, w| {
        let ok = keep.iter().any(|(kk, s)| kk == k && *s == w.sig);
        if !ok {
            w.ctl.stop();
            forget(k);
        }
        ok
    });
    for (key, sig, run) in want {
        if workers.contains_key(&key) {
            continue;
        }
        let ctl = Ctl::new();
        let c2 = ctl.clone();
        let name = format!("bar-{key}");
        match std::thread::Builder::new().name(name).spawn(move || run(c2)) {
            Ok(_) => {
                workers.insert(key, Worker { sig, ctl });
            }
            Err(e) => log::warn(format!("bar: failed to start thread {key}: {e}")),
        }
    }
}

/// Drop the data of a stopped thread so the module does not show stale values.
fn forget(key: &str) {
    let k = key.to_string();
    update(move |s| {
        if let Some(n) = k.strip_prefix("custom:") {
            s.custom.remove(n).is_some()
        } else if k == "media" {
            s.media.take().is_some()
        } else if k == "notify" {
            std::mem::take(&mut s.notes) != Notes::default()
        } else if let Some(d) = k.strip_prefix("gpu:") {
            s.gpu.remove(&d.parse().unwrap_or(0)).is_some()
        } else if let Some(p) = k.strip_prefix("disk:") {
            s.disk.remove(p).is_some()
        } else {
            false
        }
    });
}

/// Refresh a custom module now (after a click).
pub fn kick(name: &str) {
    if let Some(w) = WORKERS.lock().unwrap().as_ref().and_then(|w| w.get(&format!("custom:{name}"))) {
        w.ctl.kick();
    }
}

/// Kick a thread by key ("media").
pub(crate) fn kick_key(key: &str) {
    if let Some(w) = WORKERS.lock().unwrap().as_ref().and_then(|w| w.get(key)) {
        w.ctl.kick();
    }
}

/// Stop all threads and kill child processes (shell exit).
pub fn shutdown() {
    if let Some(w) = WORKERS.lock().unwrap().take() {
        for (_, w) in w {
            w.ctl.stop();
        }
    }
}

/// Run a command in a hidden console (the "shell …" action), then refresh module `then`.
pub fn shell(cmd: &str, then: Option<String>) {
    let cmd = cmd.to_string();
    let _ = std::thread::Builder::new().name("bar-shell".into()).spawn(move || {
        custom::run_detached(&cmd);
        if let Some(n) = then {
            kick(&n);
        }
    });
}

/// "12.3G", "512M", "900K" (binary units).
pub fn bytes(b: u64) -> String {
    let b = b as f64;
    const K: f64 = 1024.0;
    if b >= K * K * K * K {
        format!("{:.1}T", b / K / K / K / K)
    } else if b >= K * K * K {
        format!("{:.1}G", b / K / K / K)
    } else if b >= K * K {
        format!("{:.0}M", b / K / K)
    } else {
        format!("{:.0}K", b / K)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_defaults_parse() {
        for k in [
            Kind::Logo,
            Kind::Workspaces,
            Kind::Scratchpad,
            Kind::Title,
            Kind::Tray,
            Kind::Barcode,
            Kind::Clock,
            Kind::Cpu,
            Kind::Mem,
            Kind::Net,
            Kind::Volume,
            Kind::Kbd,
            Kind::Battery,
            Kind::Disk,
            Kind::Gpu,
            Kind::Media,
            Kind::Notify,
            Kind::Text,
            Kind::Spacer,
            Kind::Separator,
            Kind::Custom,
        ] {
            toml::from_str::<ModCfg>(BASE_TEXT).unwrap();
            toml::from_str::<ModCfg>(k.base_toml()).unwrap_or_else(|e| panic!("{k:?}: {e}"));
        }
        let cpu = base(Kind::Cpu);
        assert_eq!(cpu.look.label.as_deref(), Some("CPU"));
        assert_eq!(cpu.look.color, Some("ink".into()));
        assert!(cpu.look.state.contains_key("warning"));
        let vol = base(Kind::Volume);
        assert_eq!(vol.format_icons.as_ref().map(|v| v.len()), Some(4));
        assert_eq!(vol.look.state["muted"].icon.as_deref(), Some("\u{E74F}"));
        assert_eq!(base(Kind::Clock).look.margin.unwrap().lr(), (14.0, 0.0));
    }

    #[test]
    fn kinds() {
        assert_eq!(Kind::of("clock#utc", None), Some(Kind::Clock));
        assert_eq!(Kind::of("custom/temp", None), Some(Kind::Custom));
        assert_eq!(Kind::of("memory", None), Some(Kind::Mem));
        assert_eq!(Kind::of("nope", None), None);
        let c = ModCfg { kind: Some("text".into()), ..Default::default() };
        assert_eq!(Kind::of("hello", Some(&c)), Some(Kind::Text));
    }

    #[test]
    fn format_strings() {
        let get = |k: &str| match k {
            "index" => Some("3".to_string()),
            "title" => Some("Привіт, світе".to_string()),
            "neg" => Some("-5".to_string()),
            _ => None,
        };
        assert_eq!(fmt("{index:02}", &get), "03");
        assert_eq!(fmt("[{index:>3}]", &get), "[  3]");
        assert_eq!(fmt("[{index:3}]", &get), "[3  ]");
        assert_eq!(fmt("{title:.6}", &get), "Приві…");
        assert_eq!(fmt("{neg:03}", &get), "-05");
        assert_eq!(fmt("{{x}} {nope} {index}", &get), "{x} {nope} 3");
        assert_eq!(fmt("↓{index} ↑{index}", &get), "↓3 ↑3");
        assert_eq!(fmt("broken {index", &get), "broken {index");
    }

    #[test]
    fn clock_format() {
        let t = Tm { year: 2026, month: 12, day: 11, wday: 4, hour: 9, min: 5, sec: 7 };
        // English (the default)
        assert_eq!(strftime("%H:%M", &t, true), "09:05");
        assert_eq!(strftime("%a, %-d %b", &t, true), "THU, 11 DEC");
        assert_eq!(strftime("%A, %B %-d %Y", &t, true), "Thursday, December 11 2026");
        assert_eq!(strftime("%-d %q %Y", &t, true), "11 December 2026");
        assert_eq!(strftime("%I:%M:%S %p %%", &t, true), "09:05:07 AM %");
        assert_eq!(strftime("%a %b %j %u", &t, true), "THU DEC 345 4");
        assert_eq!(strftime("%-H:%M %x", &t, true), "9:05 %x");
        // Ukrainian (`lang = "uk"`)
        assert_eq!(strftime("%H:%M", &t, false), "09:05");
        assert_eq!(strftime("%a, %-d %b", &t, false), "ЧТ, 11 ГРУ");
        assert_eq!(strftime("%-d %q %Y, %A", &t, false), "11 грудня 2026, четвер");
        assert_eq!(strftime("%B", &t, false), "грудень");
        assert_eq!(strftime("%-H:%M %x", &t, false), "9:05 %x");
        // the clock module defaults to English
        assert_eq!(base(Kind::Clock).lang.as_deref(), Some("en"));
    }

    #[test]
    fn states_and_levels() {
        let mut st = HashMap::new();
        st.insert("warning".to_string(), 70.0);
        st.insert("critical".to_string(), 90.0);
        assert_eq!(state_for(&st, 50.0, false), None);
        assert_eq!(state_for(&st, 75.0, false).as_deref(), Some("warning"));
        assert_eq!(state_for(&st, 95.0, false).as_deref(), Some("critical"));
        let mut b = HashMap::new();
        b.insert("warning".to_string(), 30.0);
        b.insert("critical".to_string(), 15.0);
        assert_eq!(state_for(&b, 20.0, true).as_deref(), Some("warning"));
        assert_eq!(state_for(&b, 10.0, true).as_deref(), Some("critical"));
        assert_eq!(state_for(&b, 80.0, true), None);
        let icons: Vec<String> = ["0", "1", "2", "3"].iter().map(|s| s.to_string()).collect();
        let lv = |v| level_icon(&icons, v).unwrap();
        assert_eq!(
            (lv(0), lv(1), lv(33), lv(34), lv(66), lv(67), lv(100)),
            ("0".into(), "1".into(), "1".into(), "2".into(), "2".into(), "3".into(), "3".into())
        );
    }

    #[test]
    fn actions_and_icons() {
        assert_eq!(action("workspace next", 2), Action::Command("workspace next".into()));
        assert_eq!(action("fly away", 2), Action::None);
        assert_eq!(action("exec notepad.exe a.txt", 2), Action::Run("notepad.exe a.txt".into()));
        assert_eq!(action("volume-up", 2), Action::Volume(2));
        assert_eq!(action("volume-down 5", 2), Action::Volume(-5));
        assert_eq!(action("keys win+shift+s", 2), Action::Keys(vec![VK_LWIN, VK_SHIFT, VK_S]));
        assert_eq!(action("keys ctrl+f5", 2), Action::Keys(vec![VK_CONTROL, VK_F5]));
        assert_eq!(action("shell echo 1", 2), Action::Shell("echo 1".into(), None));
        assert_eq!(action("", 2), Action::None);
        assert_eq!(icon("wifi"), Some(Icon::Glyph("\u{E701}".into())));
        assert_eq!(icon("U+E774"), Some(Icon::Glyph("\u{E774}".into())));
        assert_eq!(icon("★"), Some(Icon::Glyph("★".into())));
        assert!(matches!(icon("icons\\temp.PNG"), Some(Icon::Png(p)) if p.ends_with("temp.PNG")));
        assert_eq!(icon(""), None);
        assert_eq!(bytes(5 * 1024 * 1024 * 1024 / 2), "2.5G");
    }

    #[test]
    fn ctl_wait_and_kick() {
        let c = Ctl::new();
        let c2 = c.clone();
        let t = std::thread::spawn(move || c2.wait(Duration::from_secs(30)));
        std::thread::sleep(Duration::from_millis(50));
        c.kick();
        assert!(t.join().unwrap());
        let c2 = c.clone();
        let t = std::thread::spawn(move || c2.wait(Duration::from_secs(30)));
        c.stop();
        assert!(!t.join().unwrap());
    }
}
