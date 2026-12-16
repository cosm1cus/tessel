//! Bar settings: `[bar]` in config.toml (modules, layout, monitors) and the bar style
//! (the theme's `[bar]` section + `[style.bar]` from the config).
//!
//! `[bar]` is parsed leniently: a broken module or field produces a warning in the log and
//! falls back to the default for that item only; the rest of the config keeps working.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Deserializer};

use crate::monitors::MonitorInfo;
use crate::theme::{ColorRef, Fill, FontSpec};

/// Default layout (as it was before modules).
pub const LEFT: &[&str] = &["logo", "workspaces", "scratchpad"];
pub const CENTER: &[&str] = &["title"];
pub const RIGHT: &[&str] = &["tray", "cpu", "mem", "gpu", "battery", "net", "volume", "kbd", "notifications", "clock", "barcode"];

/// The shell bar (tessel-shell).
#[derive(Debug, Clone)]
pub struct BarCfg {
    pub enabled: bool,
    /// Tray icons in the bar.
    pub tray: bool,
    /// How many tray icons to show; the rest go under `⌃`.
    pub tray_max: usize,
    /// Which monitors get a bar: empty — all; otherwise "primary", "2", "DISPLAY2"…
    pub monitors: Vec<String>,
    pub left: Vec<String>,
    pub center: Vec<String>,
    pub right: Vec<String>,
    /// Per-monitor overrides (in config order).
    pub monitor: Vec<MonitorLayout>,
    /// `[bar.module.<name>]`.
    pub module: HashMap<String, Arc<ModCfg>>,
    /// What failed to parse (Config::parse adds these to its own warnings).
    pub warnings: Vec<String>,
}

impl Default for BarCfg {
    fn default() -> Self {
        let v = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        BarCfg {
            enabled: true,
            tray: true,
            tray_max: 8,
            monitors: vec![],
            left: v(LEFT),
            center: v(CENTER),
            right: v(RIGHT),
            monitor: vec![],
            module: HashMap::new(),
            warnings: vec![],
        }
    }
}

/// `[bar.monitor."2"]` or `[[bar.monitor]] match = "DISPLAY2"`.
#[derive(Debug, Clone, Default)]
pub struct MonitorLayout {
    /// "primary", "secondary", a number (1…), a device name ("DISPLAY2") or "all".
    pub matches: String,
    pub enabled: Option<bool>,
    pub left: Option<Vec<String>>,
    pub center: Option<Vec<String>>,
    pub right: Option<Vec<String>>,
}

/// Modules for a single bar.
#[derive(Debug, Clone, PartialEq)]
pub struct Layout {
    pub left: Vec<String>,
    pub center: Vec<String>,
    pub right: Vec<String>,
}

impl<'de> Deserialize<'de> for BarCfg {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let t = toml::Table::deserialize(d)?;
        Ok(BarCfg::from_table(&t))
    }
}

fn get<T: serde::de::DeserializeOwned>(t: &toml::Table, key: &str, ctx: &str, warn: &mut Vec<String>) -> Option<T> {
    let v = t.get(key)?;
    match v.clone().try_into::<T>() {
        Ok(x) => Some(x),
        Err(e) => {
            warn.push(format!("[{ctx}] {key}: {} — using the default", e.to_string().trim()));
            None
        }
    }
}

fn names(t: &toml::Table, key: &str, ctx: &str, warn: &mut Vec<String>) -> Option<Vec<String>> {
    get::<Vec<String>>(t, key, ctx, warn)
}

/// Keeps only the table keys that parse into `T` (each broken one gives a warning and the
/// field falls back to the default). waybar-style keys (`on-click`) are read as `on_click`.
/// `state` / `module` are tables of looks: they are cleaned one by one, so an error in one state
/// doesn't lose the rest. `ignored(x)` — the key changed nothing, i.e. it is unknown (a typo).
fn clean<T: serde::de::DeserializeOwned>(
    t: &toml::Table,
    ctx: &str,
    warn: &mut Vec<String>,
    ignored: fn(&T) -> bool,
) -> toml::Table {
    let mut good = toml::Table::new();
    for (raw, v) in t {
        let k = raw.replace('-', "_");
        let v = match (k.as_str(), v) {
            ("state" | "module", toml::Value::Table(looks)) => toml::Value::Table(
                looks
                    .iter()
                    .map(|(lk, lv)| match lv {
                        toml::Value::Table(x) => {
                            let c = clean::<Look>(x, &format!("{ctx}.{k}.{lk}"), warn, |l| *l == Look::default());
                            (lk.clone(), toml::Value::Table(c))
                        }
                        other => (lk.clone(), other.clone()),
                    })
                    .collect(),
            ),
            _ => v.clone(),
        };
        let one = toml::Table::from_iter([(k.clone(), v.clone())]);
        match toml::Value::Table(one).try_into::<T>() {
            Ok(x) if ignored(&x) && !v.as_table().is_some_and(|t| t.is_empty()) => {
                warn.push(format!("[{ctx}]: unknown key \"{raw}\" — skipped"))
            }
            Ok(_) => {
                good.insert(k, v);
            }
            Err(e) => warn.push(format!("[{ctx}] {raw}: {} — using the default", e.to_string().trim())),
        }
    }
    good
}

impl BarCfg {
    pub fn from_table(t: &toml::Table) -> BarCfg {
        let mut c = BarCfg::default();
        let mut w = vec![];
        let ctx = "bar";
        if let Some(v) = get(t, "enabled", ctx, &mut w) {
            c.enabled = v;
        }
        if let Some(v) = get(t, "tray", ctx, &mut w) {
            c.tray = v;
        }
        if let Some(v) = get(t, "tray_max", ctx, &mut w) {
            c.tray_max = v;
        }
        match t.get("monitors") {
            Some(toml::Value::String(s)) if s.eq_ignore_ascii_case("all") || s.is_empty() => {}
            Some(toml::Value::String(s)) => c.monitors = vec![s.clone()],
            Some(toml::Value::Integer(n)) => c.monitors = vec![n.to_string()],
            Some(toml::Value::Array(a)) => {
                c.monitors = a
                    .iter()
                    .filter_map(|v| match v {
                        toml::Value::String(s) => Some(s.clone()),
                        toml::Value::Integer(n) => Some(n.to_string()),
                        _ => None,
                    })
                    .collect()
            }
            Some(_) => w.push("[bar] monitors: expected \"all\", \"primary\" or a list of monitors".into()),
            None => {}
        }
        if let Some(v) = names(t, "left", ctx, &mut w) {
            c.left = v;
        }
        if let Some(v) = names(t, "center", ctx, &mut w) {
            c.center = v;
        }
        if let Some(v) = names(t, "right", ctx, &mut w) {
            c.right = v;
        }
        let mon = |key: String, t: &toml::Table, w: &mut Vec<String>| {
            let ctx = format!("bar.monitor.{key}");
            MonitorLayout {
                matches: get::<String>(t, "match", &ctx, w).unwrap_or(key),
                enabled: get(t, "enabled", &ctx, w),
                left: names(t, "left", &ctx, w),
                center: names(t, "center", &ctx, w),
                right: names(t, "right", &ctx, w),
            }
        };
        match t.get("monitor") {
            Some(toml::Value::Table(m)) => {
                for (k, v) in m {
                    match v {
                        toml::Value::Table(mt) => c.monitor.push(mon(k.clone(), mt, &mut w)),
                        _ => w.push(format!("[bar.monitor] \"{k}\": expected a table")),
                    }
                }
            }
            Some(toml::Value::Array(a)) => {
                for v in a {
                    match v {
                        toml::Value::Table(mt) => c.monitor.push(mon(String::new(), mt, &mut w)),
                        _ => w.push("[[bar.monitor]]: expected a table".into()),
                    }
                }
            }
            Some(_) => w.push("[bar] monitor: expected a table of monitors".into()),
            None => {}
        }
        match t.get("module") {
            Some(toml::Value::Table(m)) => {
                for (k, v) in m {
                    let toml::Value::Table(mt) = v else {
                        w.push(format!("[bar.module.\"{k}\"]: expected a table — module uses default settings"));
                        continue;
                    };
                    let good = clean::<ModCfg>(mt, &format!("bar.module.\"{k}\""), &mut w, |m| *m == ModCfg::default());
                    match toml::Value::Table(good).try_into::<ModCfg>() {
                        Ok(mc) => {
                            c.module.insert(k.clone(), Arc::new(mc));
                        }
                        Err(e) => w.push(format!(
                            "[bar.module.\"{k}\"]: {} — module uses default settings",
                            e.to_string().trim()
                        )),
                    }
                }
            }
            Some(_) => w.push("[bar] module: expected a table of modules".into()),
            None => {}
        }
        for k in t.keys() {
            if !["enabled", "tray", "tray_max", "monitors", "left", "center", "right", "monitor", "module"]
                .contains(&k.as_str())
            {
                w.push(format!("[bar]: unknown key \"{k}\" (bar style goes in [style.bar])"));
            }
        }
        c.warnings = w;
        c
    }

    /// Layout for a monitor, or None — no bar on it.
    pub fn layout_for(&self, mon: &MonitorInfo) -> Option<Layout> {
        let all = crate::monitors::enumerate();
        let index = all.iter().position(|m| m.device == mon.device).map(|i| i + 1).unwrap_or(0);
        self.layout_at(mon, index)
    }

    /// Same, with a known monitor number (1…, in `monitors::enumerate` order).
    pub fn layout_at(&self, mon: &MonitorInfo, index: usize) -> Option<Layout> {
        if !self.monitors.is_empty() && !self.monitors.iter().any(|p| monitor_matches(p, mon, index)) {
            return None;
        }
        let mut l = Layout { left: self.left.clone(), center: self.center.clone(), right: self.right.clone() };
        for o in self.monitor.iter().filter(|o| monitor_matches(&o.matches, mon, index)) {
            if o.enabled == Some(false) {
                return None;
            }
            if let Some(v) = &o.left {
                l.left = v.clone();
            }
            if let Some(v) = &o.center {
                l.center = v.clone();
            }
            if let Some(v) = &o.right {
                l.right = v.clone();
            }
        }
        Some(l)
    }

    /// Module settings from the config (may be absent).
    pub fn module_cfg(&self, name: &str) -> Option<Arc<ModCfg>> {
        self.module.get(name).cloned()
    }

    /// All module names shown anywhere.
    pub fn used_modules(&self) -> Vec<String> {
        let mut v: Vec<String> = vec![];
        let mut add = |l: &Vec<String>| {
            for n in l {
                if !v.contains(n) {
                    v.push(n.clone());
                }
            }
        };
        add(&self.left);
        add(&self.center);
        add(&self.right);
        for o in &self.monitor {
            for l in [&o.left, &o.center, &o.right].into_iter().flatten() {
                add(l);
            }
        }
        v
    }
}

/// Whether a monitor matches the pattern ("primary", "2", "DISPLAY2", "DELL U2720Q", "all").
pub fn monitor_matches(pat: &str, mon: &MonitorInfo, index: usize) -> bool {
    let p = pat.trim();
    let strip = |s: &str| s.trim_start_matches(r"\\.\").to_string();
    match p.to_ascii_lowercase().as_str() {
        "" | "all" | "*" => true,
        "primary" => mon.primary,
        "secondary" => !mon.primary,
        n if n.parse::<usize>().is_ok() => n.parse::<usize>().ok() == Some(index),
        // the device exactly, or a part of the model ("u2720")
        _ => strip(p).eq_ignore_ascii_case(&strip(&mon.device)) || (!mon.name.is_empty() && mon.name.to_lowercase().contains(&p.to_lowercase())),
    }
}

/// A single number or a `[left, right]` pair.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Pair {
    One(f32),
    Two([f32; 2]),
}

impl Pair {
    pub fn lr(&self) -> (f32, f32) {
        match *self {
            Pair::One(v) => (v, v),
            Pair::Two([l, r]) => (l, r),
        }
    }
}

/// CSS-style spacing: 1, 2 or 4 numbers (top, right, bottom, left).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Edges {
    One(f32),
    Many(Vec<f32>),
}

impl Edges {
    /// (top, right, bottom, left)
    pub fn trbl(&self) -> (f32, f32, f32, f32) {
        match self {
            Edges::One(v) => (*v, *v, *v, *v),
            Edges::Many(v) => match v.as_slice() {
                [a] => (*a, *a, *a, *a),
                [a, b] => (*a, *b, *a, *b),
                [a, b, c] => (*a, *b, *c, *b),
                [a, b, c, d, ..] => (*a, *b, *c, *d),
                [] => (0.0, 0.0, 0.0, 0.0),
            },
        }
    }
}

/// Look of a module (or one of its states). All fields are optional and applied in layers
/// (module type default → theme → config → states).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Look {
    /// String with `{placeholders}`; for the clock — strftime ("%H:%M").
    pub format: Option<String>,
    /// Label before the value ("CPU").
    pub label: Option<String>,
    /// Icon: a glyph ("\uE774"), a name ("wifi"), "U+E774" or a path to a PNG.
    pub icon: Option<String>,
    /// Priority when space runs out (lower is more important; right side only).
    pub priority: Option<u8>,
    /// Hide the module (useful in states: `state.paused.hidden = true`).
    pub hidden: Option<bool>,
    /// Value color.
    pub color: Option<ColorRef>,
    /// Second color (logo: bottom of the diamond).
    pub color2: Option<ColorRef>,
    /// Gradient text fill ("grad:chrome"); otherwise `color`.
    pub fill: Option<Fill>,
    pub label_color: Option<ColorRef>,
    pub icon_color: Option<ColorRef>,
    /// Module background.
    pub bg: Option<Fill>,
    /// Background on hover.
    pub hover: Option<ColorRef>,
    /// Lines: the title's side lines, the separator, the logo outline.
    pub border: Option<ColorRef>,
    /// HUD corner brackets around the module.
    pub brackets: Option<ColorRef>,
    pub brackets_size: Option<f32>,
    /// Inner diamond of the logo.
    pub inner: Option<ColorRef>,
    /// Dot under a non-empty workspace.
    pub dot: Option<ColorRef>,
    /// A short line under the workspace (XMB-style cursor; set it in `state.focused`). Replaces the dot.
    pub underline: Option<ColorRef>,
    pub dot_alpha: Option<f32>,
    /// Meter (cpu, mem…): fill, track, size.
    pub meter_fill: Option<Fill>,
    pub meter_track: Option<ColorRef>,
    pub meter_width: Option<f32>,
    pub meter_height: Option<f32>,
    pub font: Option<FontSpec>,
    pub label_font: Option<FontSpec>,
    pub icon_font: Option<FontSpec>,
    /// Inner padding: a number or [left, right].
    pub padding: Option<Pair>,
    /// Spacing to neighbours: a number or [left, right].
    pub margin: Option<Pair>,
    /// Inset from the top and bottom of the panel.
    pub inset: Option<f32>,
    /// Vertical text offset.
    pub offset_y: Option<f32>,
    pub min_width: Option<f32>,
    /// Maximum width (px); for the title, ≤ 1 means a fraction of the panel width.
    pub max_width: Option<f32>,
    pub icon_size: Option<f32>,
    /// Gap between inner items (workspaces, tray).
    pub spacing: Option<f32>,
    /// Soft glow behind the module / cell (like the selected-icon highlight on the PSP).
    pub glow: Option<ColorRef>,
    /// Glow size relative to the block (1 — exactly its bounds).
    pub glow_size: Option<f32>,
    /// Looks per state: `[bar.module.cpu.state.critical]`.
    pub state: HashMap<String, Look>,
}

fn font_over(base: &mut Option<FontSpec>, top: &Option<FontSpec>) {
    let Some(t) = top else { return };
    let b = base.get_or_insert_with(FontSpec::default);
    if !t.family.is_empty() {
        b.family = t.family.clone();
    }
    if t.size > 0.0 {
        b.size = t.size;
    }
    if t.weight > 0 {
        b.weight = t.weight;
    }
    if t.italic {
        b.italic = true;
    }
}

macro_rules! over {
    ($s:ident, $t:ident; $($f:ident),* $(,)?) => {
        $( if $t.$f.is_some() { $s.$f = $t.$f.clone(); } )*
    };
}

impl Look {
    /// Layers `top` over this (fields set in `top` win; fonts are merged field by field).
    pub fn over(&mut self, top: &Look) {
        over!(self, top; format, label, icon, priority, hidden, color, color2, fill, label_color, icon_color, bg, hover,
            border, brackets, brackets_size, inner, dot, underline, dot_alpha, meter_fill, meter_track, meter_width, meter_height,
            padding, margin, inset, offset_y, min_width, max_width, icon_size, spacing, glow, glow_size);
        font_over(&mut self.font, &top.font);
        font_over(&mut self.label_font, &top.label_font);
        font_over(&mut self.icon_font, &top.icon_font);
        for (k, v) in &top.state {
            self.state.entry(k.clone()).or_default().over(v);
        }
    }

    /// Look with states applied (in class order: later ones win), without nested states.
    pub fn with_classes(&self, classes: &[String]) -> Look {
        let mut l = Look { state: HashMap::new(), ..self.clone() };
        for c in classes {
            if let Some(s) = self.state.get(c) {
                l.over(&Look { state: HashMap::new(), ..s.clone() });
            }
        }
        l
    }
}

/// `[bar.module.<name>]`: module behaviour + its look (the `Look` fields live right here).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ModCfg {
    /// Type, if the name differs ("clock#utc" is a clock anyway; "my-clock" needs type = "clock").
    #[serde(rename = "type")]
    pub kind: Option<String>,
    /// Tooltip (with placeholders) — shown in the bar center on hover.
    pub tooltip: Option<String>,
    /// Seconds between updates (scripts, disk, GPU, media).
    pub interval: Option<f32>,
    pub on_click: Option<String>,
    pub on_right_click: Option<String>,
    pub on_middle_click: Option<String>,
    pub on_scroll_up: Option<String>,
    pub on_scroll_down: Option<String>,
    /// State thresholds: { warning = 70, critical = 90 } (for the battery they mean "at most").
    pub states: Option<HashMap<String, f32>>,
    /// Show a meter (percentage).
    pub meter: Option<bool>,
    /// Hide on monitors narrower than this (px at 100%).
    pub min_monitor_width: Option<f32>,
    // clock
    pub format_date: Option<String>,
    /// Language for day and month names: "uk" or "en".
    pub lang: Option<String>,
    // workspaces
    pub names: Option<HashMap<String, String>>,
    pub icons: Option<HashMap<String, String>>,
    pub show_empty: Option<bool>,
    /// Icons by level (volume, battery…): from lowest to highest.
    pub format_icons: Option<Vec<String>>,
    /// Volume step per wheel notch, %.
    pub step: Option<i32>,
    // disk / GPU
    pub path: Option<String>,
    pub device: Option<u32>,
    // media
    pub hide_paused: Option<bool>,
    // custom modules (custom/<name>)
    pub exec: Option<String>,
    /// "interval" (default) or "stream".
    pub mode: Option<String>,
    /// "text" (default) or "json".
    #[serde(rename = "return")]
    pub output: Option<String>,
    /// Maximum script run time, s.
    pub timeout: Option<f32>,
    /// Maximum delay between stream-script restarts, s.
    pub restart_max: Option<f32>,
    #[serde(flatten)]
    pub look: Look,
}

impl ModCfg {
    /// Layers `top` over this.
    pub fn over(&mut self, top: &ModCfg) {
        over!(self, top; kind, tooltip, interval, on_click, on_right_click, on_middle_click, on_scroll_up, on_scroll_down,
            meter, min_monitor_width, format_date, lang, show_empty, format_icons, step, path, device, hide_paused,
            exec, mode, output, timeout, restart_max);
        for (mine, theirs) in [(&mut self.names, &top.names), (&mut self.icons, &top.icons)] {
            if let Some(t) = theirs {
                mine.get_or_insert_with(HashMap::new).extend(t.iter().map(|(k, v)| (k.clone(), v.clone())));
            }
        }
        if top.states.is_some() {
            self.states = top.states.clone();
        }
        self.look.over(&top.look);
    }
}

/// Bar style: the theme's `[bar]` section + `[style.bar]` from the config.
/// The defaults reproduce the current look pixel for pixel.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BarStyle {
    /// "top" or "bottom".
    pub position: String,
    /// Panel height, px at 100%.
    pub height: f32,
    /// Panel margins from the strip edges (top, right, bottom, left); strip = height + top + bottom.
    pub margin: Edges,
    /// Reserve space (AppBar) so windows don't go under the bar.
    pub exclusive: bool,
    pub background: Fill,
    pub border: ColorRef,
    pub border_width: f32,
    /// Cut corners (top-left and bottom-right); 0 — no cuts.
    pub cut: f32,
    /// Corner radius (if > 0, used instead of cuts).
    pub radius: f32,
    /// Light line along the panel edge.
    pub accent: Fill,
    pub accent_height: f32,
    /// Where the line starts (fraction of the width).
    pub accent_start: f32,
    pub accent_alpha: f32,
    /// Line brightness on an unfocused monitor.
    pub accent_alpha_unfocused: f32,
    /// "bottom", "top" or "none".
    pub accent_edge: String,
    /// Padding inside the panel: [left, right].
    pub padding: Pair,
    /// Gap between the left group and the center.
    pub section_gap: f32,
    /// Minimum distance from the center to the side groups.
    pub center_gap: f32,
    /// How much room to leave the title when the right-side modules are cramped (wide / narrow monitor).
    pub title_space: f32,
    pub title_space_narrow: f32,
    /// A monitor counts as "wide" from this width (px at 100%).
    pub wide: f32,
    /// A title narrower than this is not shown.
    pub title_min: f32,
    /// Module background on hover (default for all).
    pub hover: ColorRef,
    /// Module looks by name or type: `[bar.module.cpu]`.
    pub module: HashMap<String, Look>,
    /// Shared state looks for all modules: `[bar.state.critical]`.
    pub state: HashMap<String, Look>,
    /// XMB wave on the panel background: `wave = { count = 2, color = "accent@0.1" }`.
    pub wave: Option<crate::shell::ornament::Wave>,
    /// Frame with diamonds inside the panel: `frame = { corner = 3 }`.
    pub frame: Option<crate::shell::ornament::Frame>,
}

impl Default for BarStyle {
    fn default() -> Self {
        BarStyle {
            position: "top".into(),
            height: 30.0,
            margin: Edges::Many(vec![6.0, 8.0, 4.0, 8.0]),
            exclusive: true,
            background: Fill::Even(vec!["bg2".into(), "bg".into()]),
            border: "line".into(),
            border_width: 1.0,
            cut: 9.0,
            radius: 0.0,
            accent: Fill::Stops(vec![
                (0.0, "accent3@0".into()),
                (0.35, "accent3".into()),
                (0.6, "accent2".into()),
                (0.85, "accent".into()),
                (1.0, "white".into()),
            ]),
            accent_height: 1.5,
            accent_start: 0.45,
            accent_alpha: 0.9,
            accent_alpha_unfocused: 0.35,
            accent_edge: "bottom".into(),
            padding: Pair::Two([10.0, 12.0]),
            section_gap: 8.0,
            center_gap: 10.0,
            title_space: 220.0,
            title_space_narrow: 12.0,
            wide: 1400.0,
            title_min: 60.0,
            hover: "accent@0.08".into(),
            module: HashMap::new(),
            state: HashMap::new(),
            wave: None,
            frame: None,
        }
    }
}

impl BarStyle {
    /// Bar style from the theme (the `[bar]` section with `[style.bar]` already applied). Lenient:
    /// a broken field gives a warning in the log (once) and falls back to the default for that field only.
    pub fn of(t: &crate::theme::Theme) -> BarStyle {
        let (s, w) = BarStyle::parse(t.sections.get("bar"));
        static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        for m in w {
            if !seen.contains(&m) {
                crate::log::warn(format!("theme \"{}\": {m}", t.name));
                seen.push(m);
            }
        }
        s
    }

    /// Parses the style section: (style, warnings).
    pub fn parse(v: Option<&toml::Value>) -> (BarStyle, Vec<String>) {
        let mut w = vec![];
        let s = match v {
            None => BarStyle::default(),
            Some(toml::Value::Table(tb)) => toml::Value::Table(clean::<BarStyle>(tb, "style.bar", &mut w, |_| false))
                .try_into::<BarStyle>()
                .unwrap_or_else(|e| {
                    w.push(format!("[style.bar]: {} — using the default bar style", e.to_string().trim()));
                    BarStyle::default()
                }),
            Some(_) => {
                w.push("[style.bar]: expected a table — using the default bar style".into());
                BarStyle::default()
            }
        };
        (s, w)
    }

    pub fn bottom(&self) -> bool {
        self.position.trim().eq_ignore_ascii_case("bottom")
    }

    /// Height of the bar strip (the reserved area), px at 100%.
    pub fn strip(&self) -> f32 {
        let (t, _, b, _) = self.margin.trbl();
        (t.max(0.0) + self.height.max(8.0) + b.max(0.0)).min(400.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(device: &str, primary: bool) -> MonitorInfo {
        MonitorInfo { device: device.into(), name: String::new(), id: device.into(), rect: Default::default(), work: Default::default(), primary, dpi: 96 }
    }

    #[test]
    fn defaults_and_old_keys() {
        let c: BarCfg = toml::from_str("enabled = true\ntray = false\ntray_max = 3").unwrap();
        assert!(c.enabled && !c.tray && c.tray_max == 3);
        assert!(c.warnings.is_empty(), "{:?}", c.warnings);
        assert_eq!(c.right.last().map(|s| s.as_str()), Some("barcode"));
        let s = BarStyle::default();
        assert_eq!(s.strip(), 40.0);
        assert!(!s.bottom());
    }

    #[test]
    fn lenient_module_parsing() {
        let c: BarCfg = toml::from_str(
            r##"
            left = ["logo"]
            tray_max = "many"
            [module.cpu]
            format = "{usage}%"
            states = { warning = 70, critical = 90 }
            color = "warn"
            font = { size = 12 }
            padding = [2, 3]
            [module.cpu.state.critical]
            color = "crit"
            [module."custom/miner"]
            exec = "echo hi"
            interval = "soon"
            "##,
        )
        .unwrap();
        assert_eq!(c.left, vec!["logo"]);
        assert_eq!(c.tray_max, 8);
        assert_eq!(c.warnings.len(), 2, "{:?}", c.warnings);
        let cpu = c.module_cfg("cpu").unwrap();
        assert_eq!(cpu.look.format.as_deref(), Some("{usage}%"));
        assert_eq!(cpu.states.as_ref().unwrap()["critical"], 90.0);
        assert_eq!(cpu.look.color, Some("warn".into()));
        assert_eq!(cpu.look.font.as_ref().unwrap().size, 12.0);
        assert_eq!(cpu.look.padding.unwrap().lr(), (2.0, 3.0));
        assert_eq!(cpu.look.state["critical"].color, Some("crit".into()));
        // a broken field doesn't lose the module: only interval falls back to the default
        let miner = c.module_cfg("custom/miner").unwrap();
        assert_eq!((miner.exec.as_deref(), miner.interval), (Some("echo hi"), None));
    }

    #[test]
    fn lenient_states_and_junk() {
        let c: BarCfg = toml::from_str(
            r##"
            [module.cpu]
            color = 5
            label = "C"
            [module.cpu.state.warning]
            color = "warn"
            font = "big"
            [module.cpu.state.critical]
            color = "crit"
            [module.mem]
            nope = 1
            on-click = "exec taskmgr.exe"
            format-icons = ["a", "b"]
            [module.mem.state.warning]
            colour = "warn"
            "##,
        )
        .unwrap();
        assert_eq!(c.warnings.len(), 4, "{:?}", c.warnings);
        assert!(c.warnings.iter().any(|w| w.contains("\"nope\"")) && c.warnings.iter().any(|w| w.contains("\"colour\"")));
        let cpu = c.module_cfg("cpu").unwrap();
        assert_eq!((cpu.look.color.clone(), cpu.look.label.as_deref()), (None, Some("C")));
        assert_eq!(cpu.look.state["warning"].color, Some("warn".into()));
        assert!(cpu.look.state["warning"].font.is_none());
        assert_eq!(cpu.look.state["critical"].color, Some("crit".into()));
        let mem = c.module_cfg("mem").unwrap();
        assert_eq!(mem.on_click.as_deref(), Some("exec taskmgr.exe"));
        assert_eq!(mem.format_icons.as_ref().map(|v| v.len()), Some(2));
        let c: BarCfg = toml::from_str("module = 3\nleft = \"logo\"\n[monitor]\nx = 1").unwrap();
        assert_eq!(c.warnings.len(), 3, "{:?}", c.warnings);
        assert_eq!(c.left.len(), LEFT.len());
    }

    #[test]
    fn monitors_and_overrides() {
        let c: BarCfg = toml::from_str(
            r#"
            monitors = ["primary", 2]
            [monitor."2"]
            right = ["clock"]
            [monitor.DISPLAY3]
            enabled = false
            "#,
        )
        .unwrap();
        let p = mon(r"\\.\DISPLAY1", true);
        let s = mon(r"\\.\DISPLAY2", false);
        let t = mon(r"\\.\DISPLAY3", false);
        assert_eq!(c.layout_at(&p, 1).unwrap().right.len(), RIGHT.len());
        assert_eq!(c.layout_at(&s, 2).unwrap().right, vec!["clock"]);
        assert!(c.layout_at(&t, 3).is_none());
        let c: BarCfg = toml::from_str("[[monitor]]\nmatch = \"display3\"\nleft = []").unwrap();
        assert!(c.layout_at(&t, 3).unwrap().left.is_empty());
        assert_eq!(c.layout_at(&p, 1).unwrap().left.len(), LEFT.len());
        assert!(monitor_matches("secondary", &s, 2) && !monitor_matches("secondary", &p, 1));
    }

    #[test]
    fn look_layers_and_states() {
        let mut base: Look = toml::from_str("color = \"ink\"\nfont = { family = \"mono\", size = 11, weight = 500 }\n[state.warning]\nmeter_fill = [\"warn\", \"crit\"]").unwrap();
        let top: Look = toml::from_str("font = { size = 13 }\n[state.warning]\ncolor = \"warn\"").unwrap();
        base.over(&top);
        let f = base.font.clone().unwrap();
        assert_eq!((f.family.as_str(), f.size, f.weight), ("mono", 13.0, 500));
        let w = base.with_classes(&["warning".into()]);
        assert_eq!(w.color, Some("warn".into()));
        assert!(w.meter_fill.is_some() && w.state.is_empty());
        let w = base.with_classes(&["nope".into()]);
        assert_eq!(w.color, Some("ink".into()));
    }

    /// config/parts/bar.toml parses without warnings — both as is and with the examples uncommented.
    #[test]
    fn proposed_config_part() {
        let part = include_str!("../../config/parts/bar.toml");
        let open: String = part
            .lines()
            .map(|l| match l.strip_prefix("# ") {
                Some(r) if r.starts_with('[') || r.contains(" = ") => r,
                _ => l,
            })
            .collect::<Vec<_>>()
            .join("\n");
        for text in [part, open.as_str()] {
            let (cfg, warnings) = crate::config::Config::parse(text).unwrap();
            assert!(warnings.is_empty(), "{warnings:?}");
            assert!(cfg.bar.enabled);
        }
        let (cfg, _) = crate::config::Config::parse(&open).unwrap();
        assert_eq!(cfg.bar.module_cfg("custom/miner").unwrap().output.as_deref(), Some("json"));
        assert_eq!(cfg.bar.monitor.len(), 2);
        let mut t = crate::theme::Theme::builtin();
        t.sections = cfg.style.clone();
        let s = BarStyle::of(&t);
        let d = BarStyle::default();
        assert_eq!((s.height, s.margin.trbl(), s.cut), (d.height, d.margin.trbl(), d.cut));
    }

    /// Every ```toml example in docs/customization/bar.md parses without warnings.
    #[test]
    fn doc_examples() {
        let doc = include_str!("../../docs/customization/bar.md");
        let mut n = 0;
        for block in doc.split("```toml\n").skip(1) {
            let text = block.split("```").next().unwrap();
            let (cfg, warnings) = crate::config::Config::parse(text).unwrap_or_else(|e| panic!("{e}\n---\n{text}"));
            assert!(warnings.is_empty(), "{warnings:?}\n---\n{text}");
            let (_, sw) = BarStyle::parse(cfg.style.get("bar"));
            assert!(sw.is_empty(), "{sw:?}\n---\n{text}");
            // all modules are known, all actions parse
            for name in cfg.bar.used_modules() {
                let (_, mc) = crate::shell::modules::effective(&name, &cfg.bar).unwrap_or_else(|| panic!("{name}"));
                for a in [&mc.on_click, &mc.on_right_click, &mc.on_middle_click, &mc.on_scroll_up, &mc.on_scroll_down]
                    .into_iter()
                    .flatten()
                    .filter(|a| !a.trim().is_empty() && a.trim() != "none")
                {
                    let a = a.replace("{index}", "1");
                    assert_ne!(crate::shell::modules::action(&a, 2), crate::shell::modules::Action::None, "{a}");
                }
            }
            n += 1;
        }
        assert!(n >= 10, "{n}");
    }

    #[test]
    fn style_section() {
        let mut t = crate::theme::Theme::builtin();
        t.sections = toml::from_str(
            "[bar]\nposition = \"bottom\"\nheight = 24\nmargin = 0\n[bar.module.clock]\ncolor = \"warn\"",
        )
        .unwrap();
        let s = BarStyle::of(&t);
        assert!(s.bottom());
        assert_eq!(s.strip(), 24.0);
        assert_eq!(s.module["clock"].color, Some("warn".into()));
        assert_eq!(s.cut, 9.0);
        // broken fields fall back to defaults, the rest of the style survives
        t.sections = toml::from_str(
            "[bar]\nheight = \"huge\"\ncut = 4\n[bar.module.clock]\ncolor = 1\nlabel = \"T\"\n[bar.module.cpu]\ncolor = \"warn\"",
        )
        .unwrap();
        let s = BarStyle::of(&t);
        assert_eq!((s.height, s.cut), (30.0, 4.0));
        assert_eq!((s.module["clock"].color.clone(), s.module["clock"].label.as_deref()), (None, Some("T")));
        assert_eq!(s.module["cpu"].color, Some("warn".into()));
        assert_eq!(BarStyle::of(&crate::theme::Theme::builtin()).height, 30.0);
    }
}
