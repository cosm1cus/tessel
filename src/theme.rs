//! Themes: tokens (colors, gradients, fonts, sizes) and component styles.
//!
//! Any color in a style is a `ColorRef`: a theme token name (`"accent"`),
//! a token with opacity (`"accent@0.5"`) or a literal value (`"#7fe9ff"`, `"#7fe9ff80"`).
//! Components (bar, launcher, OSD, border…) read their styles via `Theme::section::<T>("bar")`:
//! that is the `[bar]` section of the theme file with `[style.bar]` from config.toml merged on top.
//!
//! The theme is shared per process: `theme::current()` returns a snapshot (Arc), `theme::set()` replaces it.
//!
//! Theme files: `themes\<name>.toml` next to config.toml. Format: `[colors]`, `[gradients]`,
//! `[fonts]`, `[sizes]` and component sections; `extends = "other"` inherits another theme.
//! Every theme without `extends` inherits "neon". Reference: docs/customization/theme.md.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Once, RwLock};

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use crate::config::deep_merge;

/// RGBA color, components 0…1.
#[derive(Clone, Copy, Debug, PartialEq, Default, Serialize, Deserialize)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn hex(rgb: u32, a: f32) -> Rgba {
        Rgba { r: ((rgb >> 16) & 0xff) as f32 / 255.0, g: ((rgb >> 8) & 0xff) as f32 / 255.0, b: (rgb & 0xff) as f32 / 255.0, a }
    }

    pub fn alpha(self, a: f32) -> Rgba {
        Rgba { a: self.a * a, ..self }
    }

    /// `#rgb`, `#rrggbb`, `#rrggbbaa` (with or without `#`).
    pub fn parse(s: &str) -> Option<Rgba> {
        let h = s.trim().trim_start_matches('#');
        if !h.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let v = u32::from_str_radix(h, 16).ok()?;
        match h.len() {
            3 => {
                let (r, g, b) = ((v >> 8) & 0xf, (v >> 4) & 0xf, v & 0xf);
                Some(Rgba::hex((r * 17) << 16 | (g * 17) << 8 | (b * 17), 1.0))
            }
            6 => Some(Rgba::hex(v, 1.0)),
            8 => Some(Rgba::hex(v >> 8, (v & 0xff) as f32 / 255.0)),
            _ => None,
        }
    }

    /// COLORREF (0x00bbggrr) for GDI / DWM.
    pub fn colorref(self) -> u32 {
        let c = |x: f32| (x.clamp(0.0, 1.0) * 255.0).round() as u32;
        c(self.r) | (c(self.g) << 8) | (c(self.b) << 16)
    }
}

/// A color in the config: a token (`"accent"`), a token with alpha (`"accent@0.5"`) or `"#rrggbb[aa]"`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ColorRef(pub String);

impl ColorRef {
    pub fn new(s: &str) -> ColorRef {
        ColorRef(s.to_string())
    }
}

impl From<&str> for ColorRef {
    fn from(s: &str) -> ColorRef {
        ColorRef(s.to_string())
    }
}

/// Fill: a single color, evenly spaced colors (`["accent3", "accent"]`) or colors with positions
/// (`[[0.0, "accent3"], [1.0, "accent"]]`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Fill {
    Solid(ColorRef),
    Even(Vec<ColorRef>),
    Stops(Vec<(f32, ColorRef)>),
}

impl From<&str> for Fill {
    fn from(s: &str) -> Fill {
        Fill::Solid(ColorRef::new(s))
    }
}

/// Font. Empty fields are taken from the theme's base font (see `Theme::font_or`).
#[derive(Clone, Debug, PartialEq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct FontSpec {
    /// Family name or a theme font token: "sans", "mono", "display", "icons".
    pub family: String,
    /// Size in px at 100% scale; 0 = from the base font.
    pub size: f32,
    /// 100…900; 0 = from the base font.
    pub weight: u32,
    pub italic: bool,
}

/// Theme: tokens and raw component sections.
#[derive(Clone, Debug)]
pub struct Theme {
    pub name: String,
    pub colors: HashMap<String, Rgba>,
    /// Named gradients (`"chrome"` = metallic text).
    pub gradients: HashMap<String, Vec<(f32, Rgba)>>,
    /// Font tokens: sans, mono, display, icons.
    pub fonts: HashMap<String, FontSpec>,
    /// Numeric tokens: radius, line, gap…
    pub sizes: HashMap<String, f32>,
    /// Component sections ([bar], [launcher], [osd], [border]…) with `[style.*]` from the config already merged in.
    pub sections: toml::Table,
    /// Files the theme is built from (including ones that do not exist yet but would be picked up), for hot reload.
    pub files: Vec<PathBuf>,
}

/// Colors of the built-in "neon" theme (match the old `bar::pal` palette).
const NEON: &[(&str, u32, f32)] = &[
    ("bg", 0x05070d, 0.92),
    ("bg2", 0x0c101c, 0.94),
    ("line", 0x96beff, 0.18),
    ("line2", 0x96beff, 0.32),
    ("ink", 0xe3eaf6, 1.0),
    ("ink_dim", 0x8592ab, 1.0),
    ("ink_faint", 0x465169, 1.0),
    ("accent", 0x7fe9ff, 1.0),
    ("accent2", 0x4f7dff, 1.0),
    ("accent3", 0x9b6bff, 1.0),
    ("warn", 0xffb547, 1.0),
    ("crit", 0xff3d9a, 1.0),
    ("white", 0xffffff, 1.0),
    ("black", 0x000000, 1.0),
    ("panel_top", 0x0c101c, 0.99),
    ("panel_bottom", 0x05070d, 0.99),
];

impl Theme {
    /// The built-in "neon" theme: the current look of Tessel.
    pub fn builtin() -> Theme {
        let colors = NEON.iter().map(|(k, v, a)| (k.to_string(), Rgba::hex(*v, *a))).collect();
        let mut gradients = HashMap::new();
        gradients.insert(
            "chrome".into(),
            vec![
                (0.0, Rgba::hex(0xffffff, 1.0)),
                (0.34, Rgba::hex(0xd9e1ee, 1.0)),
                (0.5, Rgba::hex(0x7d889e, 1.0)),
                (0.66, Rgba::hex(0xeef3fa, 1.0)),
                (1.0, Rgba::hex(0xa5b0c4, 1.0)),
            ],
        );
        gradients.insert(
            "accent".into(),
            vec![
                (0.0, Rgba::hex(0x9b6bff, 0.0)),
                (0.3, Rgba::hex(0x9b6bff, 1.0)),
                (0.6, Rgba::hex(0x4f7dff, 1.0)),
                (0.85, Rgba::hex(0x7fe9ff, 1.0)),
                (1.0, Rgba::hex(0xffffff, 0.8)),
            ],
        );
        let font = |family: &str, size: f32, weight: u32| FontSpec { family: family.into(), size, weight, italic: false };
        let mut fonts = HashMap::new();
        fonts.insert("sans".into(), font("Geist", 13.0, 500));
        fonts.insert("mono".into(), font("Geist Mono", 11.0, 500));
        fonts.insert("display".into(), font("Michroma", 10.0, 400));
        fonts.insert("icons".into(), font("Segoe Fluent Icons", 14.0, 400));
        let sizes = [("radius", 0.0), ("cut", 14.0), ("line", 1.0), ("gap", 8.0)].iter().map(|(k, v)| (k.to_string(), *v)).collect();
        Theme { name: BUILTIN.into(), colors, gradients, fonts, sizes, sections: toml::Table::new(), files: vec![] }
    }

    /// Token color; an unknown token is bright pink so the mistake is visible.
    pub fn color(&self, token: &str) -> Rgba {
        self.colors.get(token).copied().unwrap_or(Rgba::hex(0xff00ff, 1.0))
    }

    /// `"accent"`, `"accent@0.5"`, `"#7fe9ff"`, `"#7fe9ff80"`.
    pub fn resolve(&self, c: &ColorRef) -> Rgba {
        let s = c.0.trim();
        let (base, alpha) = match s.rsplit_once('@') {
            Some((b, a)) => (b.trim(), a.trim().parse::<f32>().unwrap_or(1.0)),
            None => (s, 1.0),
        };
        let col = if base.starts_with('#') { Rgba::parse(base).unwrap_or(Rgba::hex(0xff00ff, 1.0)) } else { self.color(base) };
        col.alpha(alpha)
    }

    /// Fill -> list of (position, color). A named theme gradient can be used as `Fill::Solid("grad:chrome")`.
    pub fn fill(&self, f: &Fill) -> Vec<(f32, Rgba)> {
        match f {
            Fill::Solid(c) => match c.0.strip_prefix("grad:") {
                Some(name) => self.gradients.get(name.trim()).cloned().unwrap_or_else(|| vec![(0.0, self.color("crit"))]),
                None => vec![(0.0, self.resolve(c))],
            },
            Fill::Even(cs) if cs.len() == 1 => vec![(0.0, self.resolve(&cs[0]))],
            Fill::Even(cs) => {
                let n = (cs.len().max(2) - 1) as f32;
                cs.iter().enumerate().map(|(i, c)| (i as f32 / n, self.resolve(c))).collect()
            }
            Fill::Stops(st) => st.iter().map(|(p, c)| (p.clamp(0.0, 1.0), self.resolve(c))).collect(),
        }
    }

    /// Font token ("sans", "mono", "display", "icons"); unknown means "sans".
    pub fn font(&self, token: &str) -> FontSpec {
        self.fonts.get(token).or_else(|| self.fonts.get("sans")).cloned().unwrap_or_default()
    }

    /// Font from a style: empty fields come from the `base` token. `family` may be a token.
    pub fn font_or(&self, spec: &FontSpec, base: &str) -> FontSpec {
        let b = if !spec.family.is_empty() && self.fonts.contains_key(&spec.family) { self.font(&spec.family) } else { self.font(base) };
        FontSpec {
            family: if spec.family.is_empty() || self.fonts.contains_key(&spec.family) { b.family } else { spec.family.clone() },
            size: if spec.size > 0.0 { spec.size } else { b.size },
            weight: if spec.weight > 0 { spec.weight } else { b.weight },
            italic: spec.italic || b.italic,
        }
    }

    pub fn size(&self, token: &str, default: f32) -> f32 {
        self.sizes.get(token).copied().unwrap_or(default)
    }

    /// Component style: the theme's `[name]` section (with `[style.name]` from the config merged in).
    /// Missing fields come from `T::default()`; a broken section is default too (with a warning in the log).
    pub fn section<T: DeserializeOwned + Default>(&self, name: &str) -> T {
        match self.sections.get(name) {
            Some(v) => v.clone().try_into().unwrap_or_else(|e| {
                crate::log::warn(format!("theme \"{}\": section [{name}] failed to parse: {e}", self.name));
                T::default()
            }),
            None => T::default(),
        }
    }

    /// Like `section`, but returns the parse error instead of swallowing it (for `tessel --check`).
    pub fn try_section<T: DeserializeOwned + Default>(&self, name: &str) -> Result<T, String> {
        match self.sections.get(name) {
            Some(v) => v.clone().try_into().map_err(|e| format!("section [{name}]: {}", e.to_string().trim().replace('\n', " "))),
            None => Ok(T::default()),
        }
    }

    /// Like `resolve`, but an unknown token or a broken value is an error, not a pink color.
    pub fn try_resolve(&self, c: &ColorRef) -> Result<Rgba, String> {
        let s = c.0.trim();
        let (base, alpha) = match s.rsplit_once('@') {
            Some((b, a)) => {
                let a = a.trim().parse::<f32>().map_err(|_| format!("\"{s}\": opacity after @ must be a number"))?;
                (b.trim(), a)
            }
            None => (s, 1.0),
        };
        let col = if base.starts_with('#') {
            Rgba::parse(base).ok_or_else(|| format!("\"{s}\": a color must be #rgb, #rrggbb or #rrggbbaa"))?
        } else {
            *self.colors.get(base).ok_or_else(|| format!("\"{s}\": unknown color token \"{base}\""))?
        };
        Ok(col.alpha(alpha))
    }
}

static CURRENT: RwLock<Option<Arc<Theme>>> = RwLock::new(None);

/// Current theme (the built-in one until something is loaded).
pub fn current() -> Arc<Theme> {
    if let Some(t) = CURRENT.read().unwrap().as_ref() {
        return t.clone();
    }
    let t = Arc::new(Theme::builtin());
    *CURRENT.write().unwrap() = Some(t.clone());
    t
}

static GENERATION: AtomicU64 = AtomicU64::new(0);

pub fn set(t: Theme) {
    *CURRENT.write().unwrap() = Some(Arc::new(t));
    GENERATION.fetch_add(1, Ordering::Relaxed);
}

/// Theme change counter: components cache parsed styles until it changes.
pub fn generation() -> u64 {
    GENERATION.load(Ordering::Relaxed)
}

/// The built-in theme: the base for all others.
pub const BUILTIN: &str = "neon";

/// Shipped themes: copied into the themes directory if missing there, and available
/// even when the file was deleted. `neon.toml` matches the built-in theme bit for bit (there is a test).
pub const SHIPPED: &[(&str, &str)] = &[
    ("neon", include_str!("../config/themes/neon.toml")),
    ("nord", include_str!("../config/themes/nord.toml")),
    ("paper", include_str!("../config/themes/paper.toml")),
    ("nocturne", include_str!("../config/themes/nocturne.toml")),
];

/// The user's themes directory: `themes` next to config.toml.
pub fn themes_dir() -> PathBuf {
    let cfg = crate::config::config_path();
    cfg.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(".")).join("themes")
}

/// Copy shipped themes that are not there yet into `dir`. User files are never overwritten.
pub fn install_shipped(dir: &Path) {
    if let Err(e) = std::fs::create_dir_all(dir) {
        crate::log::warn(format!("theme: failed to create {}: {e}", dir.display()));
        return;
    }
    for (name, text) in SHIPPED {
        let p = dir.join(format!("{name}.toml"));
        if !p.exists()
            && let Err(e) = std::fs::write(&p, text)
        {
            crate::log::warn(format!("theme \"{name}\": failed to write {}: {e}", p.display()));
        }
    }
}

/// All available themes: shipped ones plus `*.toml` files from the themes directory (alphabetical).
pub fn list() -> Vec<String> {
    list_in(Some(&themes_dir()))
}

fn list_in(dir: Option<&Path>) -> Vec<String> {
    let mut v: Vec<String> = SHIPPED.iter().map(|(n, _)| n.to_string()).collect();
    if let Some(rd) = dir.and_then(|d| std::fs::read_dir(d).ok()) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("toml"))
                && let Some(stem) = p.file_stem().and_then(|s| s.to_str())
            {
                v.push(stem.to_string());
            }
        }
    }
    v.sort_by_key(|n| n.to_lowercase());
    v.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    v
}

/// Raw tables of the `extends` chain: from the theme itself to its most distant ancestor.
/// A theme without `extends` inherits "neon"; `extends = "none"` means built-in values only.
fn chain(name: &str, dir: Option<&Path>, files: &mut Vec<PathBuf>, warnings: &mut Vec<String>) -> Vec<toml::Table> {
    let mut out = vec![];
    let mut seen: HashSet<String> = HashSet::new();
    let mut cur = Some(name.trim().to_string());
    while let Some(n) = cur.take() {
        if n.is_empty() || n.eq_ignore_ascii_case("none") {
            break;
        }
        if !seen.insert(n.to_lowercase()) {
            warnings.push(format!("theme \"{n}\": cycle in extends, stopping inheritance here"));
            break;
        }
        if n.contains(['/', '\\', ':']) || n.contains("..") {
            warnings.push(format!("theme \"{n}\": expected a name, not a path (file <name>.toml in the themes directory)"));
            break;
        }
        let mut text = None;
        if let Some(dir) = dir {
            let p = dir.join(format!("{n}.toml"));
            match std::fs::read_to_string(&p) {
                Ok(t) => text = Some((t, p.display().to_string())),
                Err(e) if p.exists() => warnings.push(format!("theme \"{n}\": failed to read {}: {e}", p.display())),
                Err(_) => {}
            }
            files.push(p);
        }
        let shipped = || {
            let (_, t) = SHIPPED.iter().find(|(s, _)| s.eq_ignore_ascii_case(&n))?;
            Some((t.to_string(), "shipped".to_string()))
        };
        let Some((text, src)) = text.or_else(shipped) else {
            let place = dir.map(|d| format!(" ({}\\{n}.toml)", d.display())).unwrap_or_default();
            warnings.push(format!("theme \"{n}\" not found{place}, using the built-in \"{BUILTIN}\""));
            break;
        };
        let mut t: toml::Table = match toml::from_str(&text) {
            Ok(t) => t,
            Err(e) => {
                warnings.push(format!("theme \"{n}\" ({src}): TOML error: {e}"));
                break;
            }
        };
        t.remove("name");
        cur = match t.remove("extends") {
            Some(toml::Value::String(s)) => Some(s),
            Some(v) => {
                warnings.push(format!("theme \"{n}\": extends must be a string, not {v}"));
                None
            }
            None if !n.eq_ignore_ascii_case(BUILTIN) => Some(BUILTIN.to_string()),
            None => None,
        };
        out.push(t);
    }
    out
}

/// Token color from the raw `[colors]` table: a value may reference another token.
/// A reference to the token being defined (to itself or in a loop) takes the value from the base.
fn resolve_token(
    key: &str,
    raw: &toml::Table,
    base: &HashMap<String, Rgba>,
    done: &mut HashMap<String, Rgba>,
    stack: &mut Vec<String>,
    warnings: &mut Vec<String>,
) -> Option<Rgba> {
    if let Some(c) = done.get(key) {
        return Some(*c);
    }
    let Some(v) = raw.get(key) else { return base.get(key).copied() };
    let toml::Value::String(s) = v else {
        warnings.push(format!("[colors] {key}: expected a string, not {v}"));
        return base.get(key).copied();
    };
    let s = s.trim();
    let (b, alpha) = match s.rsplit_once('@') {
        Some((b, a)) => (b.trim(), a.trim().parse::<f32>().ok()),
        None => (s, Some(1.0)),
    };
    stack.push(key.to_string());
    let col = match alpha {
        None => Err("opacity after @ must be a number".to_string()),
        Some(a) if b.starts_with('#') => {
            Rgba::parse(b).map(|c| c.alpha(a)).ok_or_else(|| "a color must be #rgb, #rrggbb or #rrggbbaa".to_string())
        }
        Some(a) if stack.iter().any(|x| x == b) => {
            base.get(b).map(|c| c.alpha(a)).ok_or_else(|| format!("reference cycle through \"{b}\""))
        }
        Some(a) => resolve_token(b, raw, base, done, stack, warnings)
            .map(|c| c.alpha(a))
            .ok_or_else(|| format!("unknown token \"{b}\"")),
    };
    stack.pop();
    let c = col.unwrap_or_else(|e| {
        warnings.push(format!("[colors] {key} = «{s}»: {e}"));
        base.get(key).copied().unwrap_or(Rgba::hex(0xff00ff, 1.0))
    });
    done.insert(key.to_string(), c);
    Some(c)
}

/// Partial font override in `[fonts]`.
#[derive(Deserialize, Default)]
#[serde(default)]
struct FontPatch {
    family: Option<String>,
    size: Option<f32>,
    weight: Option<u32>,
    italic: Option<bool>,
}

/// Section table from the theme file (or an empty one with a warning).
fn take_table(raw: &mut toml::Table, key: &str, warnings: &mut Vec<String>) -> toml::Table {
    match raw.remove(key) {
        Some(toml::Value::Table(t)) => t,
        Some(v) => {
            warnings.push(format!("[{key}] must be a table, not {v}"));
            toml::Table::new()
        }
        None => toml::Table::new(),
    }
}

impl Theme {
    /// Like `fill`, but errors on an unknown token or gradient.
    pub fn try_fill(&self, f: &Fill) -> Result<Vec<(f32, Rgba)>, String> {
        match f {
            Fill::Solid(c) => match c.0.strip_prefix("grad:") {
                Some(name) => {
                    let name = name.trim();
                    self.gradients.get(name).cloned().ok_or_else(|| format!("unknown gradient \"{name}\""))
                }
                None => Ok(vec![(0.0, self.try_resolve(c)?)]),
            },
            Fill::Even(cs) if cs.is_empty() => Err("empty color list".into()),
            Fill::Stops(st) if st.is_empty() => Err("empty color list".into()),
            Fill::Even(cs) => {
                cs.iter().try_for_each(|c| self.try_resolve(c).map(|_| ()))?;
                Ok(self.fill(f))
            }
            Fill::Stops(st) => {
                st.iter().try_for_each(|(_, c)| self.try_resolve(c).map(|_| ()))?;
                Ok(self.fill(f))
            }
        }
    }

    /// Build a theme on top of the built-in one: `layers` are the raw chain tables, from the most distant
    /// ancestor to the theme itself.
    fn from_layers(name: &str, layers: Vec<toml::Table>, warnings: &mut Vec<String>) -> Theme {
        let mut t = Theme::builtin();
        t.name = name.to_string();
        let mut w = vec![];

        // Colors go level by level: references to other tokens take the final values
        // (changing accent in a descendant also changes ancestor tokens that reference it), while
        // self-references take the parent level's value. Warnings come only from the last level
        // (it already holds all effective entries), to avoid duplicates.
        let mut raw = toml::Table::new();
        let mut colors = toml::Table::new();
        let mut parent = t.colors.clone();
        let mut color_warnings = vec![];
        for mut layer in layers {
            deep_merge(&mut colors, take_table(&mut layer, "colors", &mut w));
            let mut done = HashMap::new();
            color_warnings.clear();
            for k in colors.keys() {
                resolve_token(k, &colors, &parent, &mut done, &mut vec![], &mut color_warnings);
            }
            parent.extend(done);
            deep_merge(&mut raw, layer);
        }
        t.colors = parent;
        w.append(&mut color_warnings);

        for (k, v) in take_table(&mut raw, "gradients", &mut w) {
            match v.try_into::<Fill>().map_err(|e| e.to_string()).and_then(|f| t.try_fill(&f)) {
                Ok(stops) => {
                    t.gradients.insert(k, stops);
                }
                Err(e) => w.push(format!("[gradients] {k}: {e}")),
            }
        }

        for (k, v) in take_table(&mut raw, "fonts", &mut w) {
            let mut f = t.fonts.get(&k).cloned().unwrap_or_else(|| t.font("sans"));
            let patch = match v {
                toml::Value::String(family) => Ok(FontPatch { family: Some(family), ..Default::default() }),
                toml::Value::Table(tb) => {
                    for unknown in tb.keys().filter(|x| !["family", "size", "weight", "italic"].contains(&x.as_str())) {
                        w.push(format!("[fonts] {k}: unknown field \"{unknown}\" (valid: family, size, weight, italic)"));
                    }
                    toml::Value::Table(tb).try_into::<FontPatch>().map_err(|e| e.to_string())
                }
                v => Err(format!("expected a font name or {{ family, size, weight, italic }}, not {v}")),
            };
            match patch {
                Ok(p) => {
                    if let Some(fam) = p.family {
                        // family may be another theme font token
                        f.family = match t.fonts.get(&fam) {
                            Some(other) if fam != k => other.family.clone(),
                            _ => fam,
                        };
                    }
                    f.size = p.size.unwrap_or(f.size);
                    f.weight = p.weight.unwrap_or(f.weight);
                    f.italic = p.italic.unwrap_or(f.italic);
                    t.fonts.insert(k, f);
                }
                Err(e) => w.push(format!("[fonts] {k}: {e}")),
            }
        }

        for (k, v) in take_table(&mut raw, "sizes", &mut w) {
            match v {
                toml::Value::Integer(n) => {
                    t.sizes.insert(k, n as f32);
                }
                toml::Value::Float(x) => {
                    t.sizes.insert(k, x as f32);
                }
                v => w.push(format!("[sizes] {k}: expected a number, not {v}")),
            }
        }

        for (k, v) in raw {
            match v {
                toml::Value::Table(_) => {
                    t.sections.insert(k, v);
                }
                v => w.push(format!("unknown key \"{k}\" = {v} (component sections are tables [{k}])")),
            }
        }
        warnings.extend(w.into_iter().map(|x| format!("theme \"{name}\": {x}")));
        t
    }
}

/// Theme from the config, looked up in the themes directory `dir` (None = shipped themes only),
/// then `[style.*]` from the config deep-merged over the theme sections. Never fails:
/// anything broken becomes a warning plus built-in values.
pub fn load_from(cfg: &crate::config::Config, dir: Option<&Path>) -> (Theme, Vec<String>) {
    let mut warnings = vec![];
    let mut files = vec![];
    let mut tables = chain(&cfg.theme, dir, &mut files, &mut warnings);
    let name = if tables.is_empty() { BUILTIN } else { cfg.theme.trim() };
    tables.reverse();
    let mut t = Theme::from_layers(name, tables, &mut warnings);
    deep_merge(&mut t.sections, cfg.style.clone());
    t.files = files;
    (t, warnings)
}

static INSTALL: Once = Once::new();

/// Theme from the config, plus warnings. The first call copies shipped themes into the themes directory.
pub fn load_report(cfg: &crate::config::Config) -> (Theme, Vec<String>) {
    // in unit tests only shipped themes are used: the user's directory is left alone
    if cfg!(test) {
        return load_from(cfg, None);
    }
    let dir = themes_dir();
    INSTALL.call_once(|| install_shipped(&dir));
    load_from(cfg, Some(&dir))
}

/// Load the theme from the config: `theme = "name"` (theme file over the built-in one) + `[style.*]` on top.
/// Warnings go to the log; it never fails: anything broken is replaced by the built-in values.
pub fn load(cfg: &crate::config::Config) -> Result<Theme, String> {
    let (t, warnings) = load_report(cfg);
    for w in warnings {
        crate::log::warn(format!("theme: {w}"));
    }
    Ok(t)
}

/// Load and make current; on error the previous theme stays.
pub fn apply(cfg: &crate::config::Config) -> Result<(), String> {
    let t = load(cfg)?;
    set(t);
    Ok(())
}

/// Whether a string looks like a color reference: `#…`, `token@0.5` (and not, say, `user@host`).
fn looks_like_color(s: &str) -> bool {
    let s = s.trim();
    if s.starts_with('#') {
        return true;
    }
    match s.rsplit_once('@') {
        Some((b, a)) => {
            !b.is_empty()
                && b.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
                && a.starts_with(|c: char| c.is_ascii_digit() || c == '.')
        }
        None => false,
    }
}

/// Check colors and gradients in component sections (whatever looks like a color).
fn lint_value(path: &str, v: &toml::Value, t: &Theme, out: &mut Vec<String>) {
    match v {
        toml::Value::String(s) => {
            if let Some(g) = s.strip_prefix("grad:") {
                if !t.gradients.contains_key(g.trim()) {
                    out.push(format!("{path} = \"{s}\": unknown gradient \"{}\"", g.trim()));
                }
            } else if looks_like_color(s)
                && let Err(e) = t.try_resolve(&ColorRef::new(s))
            {
                out.push(format!("{path}: {e}"));
            }
        }
        toml::Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                lint_value(&format!("{path}[{i}]"), x, t, out);
            }
        }
        toml::Value::Table(tb) => {
            for (k, x) in tb {
                lint_value(&format!("{path}.{k}"), x, t, out);
            }
        }
        _ => {}
    }
}

/// `tessel --check`: check the config (with includes) and the theme without changing anything.
/// Returns report lines and an exit code: 0 = all good, 1 = warnings, 2 = errors.
pub fn check() -> (Vec<String>, i32) {
    check_at(&crate::config::config_path(), &themes_dir())
}

fn check_at(path: &Path, dir: &Path) -> (Vec<String>, i32) {
    use crate::config::{Config, DEFAULT};
    let mut out = vec![];
    let (mut warns, mut errors) = (0usize, 0usize);
    out.push(format!("Config: {}", path.display()));
    let parsed = match std::fs::read_to_string(path) {
        Err(_) if !path.exists() => {
            out.push("  file does not exist yet; a default one will be created on startup".into());
            Config::parse(DEFAULT).map(|(c, _)| c).ok()
        }
        Err(e) => {
            out.push(format!("  ERROR: failed to read: {e}"));
            errors += 1;
            None
        }
        Ok(text) => match Config::parse_at(&text, Some(path)) {
            Ok((c, w)) => {
                out.extend(w.iter().map(|x| format!("  warning: {x}")));
                warns += w.len();
                Some(c)
            }
            Err(e) => {
                out.push(format!("  ERROR: {e}"));
                out.push("  (with this config Tessel will start with the default one)".into());
                errors += 1;
                None
            }
        },
    };
    if let Some(cfg) = parsed {
        for f in cfg.files.iter().skip(1) {
            out.push(format!("  include: {}", f.display()));
        }
        out.push(format!("Theme: \"{}\" (themes directory: {})", cfg.theme, dir.display()));
        let (t, w) = load_from(&cfg, Some(dir));
        for f in t.files.iter().filter(|f| f.exists()) {
            out.push(format!("  file: {}", f.display()));
        }
        let mut lint = w;
        for (k, v) in &t.sections {
            lint_value(&format!("[{k}]"), v, &t, &mut lint);
        }
        if let Err(e) = t.try_section::<crate::osd::OsdStyle>("osd") {
            lint.push(e);
        }
        if let Err(e) = t.try_section::<crate::shell::dock::DockStyle>("dock") {
            lint.push(e);
        }
        if let Err(e) = t.try_section::<crate::shell::tabs::TabsStyle>("groups") {
            lint.push(e);
        }
        if let Err(e) = t.try_section::<crate::files::style::FilesStyle>("files") {
            lint.push(e);
        }
        out.extend(lint.iter().map(|x| format!("  warning: {x}")));
        warns += lint.len();
    }
    out.push(format!("Available themes: {}", list_in(Some(dir)).join(", ")));
    out.push(match (errors, warns) {
        (0, 0) => "All good.".to_string(),
        (0, w) => format!("Warnings: {w}."),
        (e, w) => format!("Errors: {e}, warnings: {w}."),
    });
    (out, if errors > 0 { 2 } else if warns > 0 { 1 } else { 0 })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors_and_refs() {
        let t = Theme::builtin();
        assert_eq!(Rgba::parse("#7fe9ff"), Some(Rgba::hex(0x7fe9ff, 1.0)));
        assert_eq!(Rgba::parse("fff"), Some(Rgba::hex(0xffffff, 1.0)));
        assert_eq!(Rgba::parse("#00000080").map(|c| (c.a * 255.0).round()), Some(128.0));
        assert_eq!(t.resolve(&"accent".into()), Rgba::hex(0x7fe9ff, 1.0));
        assert_eq!(t.resolve(&"accent@0.5".into()).a, 0.5);
        assert_eq!(t.resolve(&"#ff0000".into()), Rgba::hex(0xff0000, 1.0));
        assert_eq!(Rgba::hex(0x7fe9ff, 1.0).colorref(), 0xffe97f);
        let f = t.fill(&Fill::Even(vec!["accent3".into(), "accent".into()]));
        assert_eq!((f[0].0, f[1].0), (0.0, 1.0));
        assert_eq!(t.fill(&"grad:chrome".into()).len(), 5);
    }

    #[test]
    fn sections_and_fonts() {
        #[derive(Deserialize, Default, Debug)]
        #[serde(default)]
        struct S {
            height: f32,
            bg: Option<ColorRef>,
            font: FontSpec,
        }
        let mut t = Theme::builtin();
        t.sections = toml::from_str("[bar]\nheight = 32\nbg = \"bg2@0.5\"\nfont = { size = 15 }").unwrap();
        let s: S = t.section("bar");
        assert_eq!(s.height, 32.0);
        assert_eq!(s.bg, Some("bg2@0.5".into()));
        let f = t.font_or(&s.font, "mono");
        assert_eq!((f.family.as_str(), f.size, f.weight), ("Geist Mono", 15.0, 500));
        let missing: S = t.section("nope");
        assert_eq!(missing.height, 0.0);
    }

    /// Temporary themes directory for a test (removed at the end).
    struct TmpDir(PathBuf);

    impl TmpDir {
        fn new(tag: &str) -> TmpDir {
            let d = std::env::temp_dir().join(format!("tessel-theme-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            TmpDir(d)
        }
        fn write(&self, name: &str, text: &str) {
            std::fs::write(self.0.join(name), text).unwrap();
        }
    }

    impl Drop for TmpDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn cfg(text: &str) -> crate::config::Config {
        crate::config::Config::parse(text).unwrap().0
    }

    #[test]
    fn shipped_neon_equals_builtin() {
        let (t, w) = load_from(&cfg(""), None);
        assert!(w.is_empty(), "{w:?}");
        let b = Theme::builtin();
        assert_eq!(t.name, "neon");
        assert_eq!(t.colors, b.colors);
        assert_eq!(t.gradients, b.gradients);
        assert_eq!(t.fonts, b.fonts);
        assert_eq!(t.sizes, b.sizes);
        assert!(t.sections.is_empty(), "neon.toml has only commented-out sections");
    }

    #[test]
    fn shipped_themes_are_clean_and_different() {
        let neon = Theme::builtin();
        for (name, _) in SHIPPED {
            let (t, w) = load_from(&cfg(&format!("theme = \"{name}\"")), None);
            assert!(w.is_empty(), "{name}: {w:?}");
            assert_eq!(t.name, *name);
            if *name != "neon" {
                assert_ne!(t.color("accent"), neon.color("accent"), "{name}");
                assert_ne!(t.color("bg"), neon.color("bg"), "{name}");
                assert_ne!(t.gradients["accent"], neon.gradients["accent"], "{name}");
                // component styles parse without errors
                t.try_section::<crate::osd::OsdStyle>("osd").unwrap();
                t.try_section::<crate::shell::dock::DockStyle>("dock").unwrap();
                t.try_section::<crate::shell::bar_cfg::BarStyle>("bar").unwrap();
                t.try_section::<crate::shell::launcher::style::LauncherStyle>("launcher").unwrap();
                t.try_section::<crate::files::style::FilesStyle>("files").unwrap();
                t.try_section::<crate::shell::tabs::TabsStyle>("groups").unwrap();
                assert!(t.sections.contains_key("osd") && t.sections.contains_key("dock"));
            }
        }
    }

    #[test]
    fn theme_file_extends_and_style_merge() {
        let d = TmpDir::new("ext");
        d.write(
            "base.toml",
            "[colors]\naccent = \"#ff0000\"\nsurface = \"accent@0.5\"\n[sizes]\nradius = 4\n\
             [dock]\ncut = 4\nlabel_font = { size = 10 }\n",
        );
        d.write(
            "mine.toml",
            "extends = \"base\"\n[colors]\nink = \"surface\"\naccent2 = \"accent2@0.5\"\n\
             [fonts]\nmono = { size = 12 }\nsans = \"Inter\"\ndisplay = { family = \"mono\" }\n\
             [gradients]\nglow = [\"accent\", \"accent2\"]\n",
        );
        let c = cfg("theme = \"mine\"\n[style.dock]\nlabel_font = { weight = 700 }\nradius = 9\n");
        let (t, w) = load_from(&c, Some(&d.0));
        assert!(w.is_empty(), "{w:?}");
        assert_eq!(t.name, "mine");
        assert_eq!(t.color("accent"), Rgba::hex(0xff0000, 1.0));
        assert_eq!(t.color("surface"), Rgba::hex(0xff0000, 0.5));
        assert_eq!(t.color("ink"), Rgba::hex(0xff0000, 0.5));
        // self-reference: the value from the parent level
        assert_eq!(t.color("accent2"), Rgba::hex(0x4f7dff, 0.5));
        // unchanged: from neon
        assert_eq!(t.color("warn"), Rgba::hex(0xffb547, 1.0));
        assert_eq!(t.size("radius", 0.0), 4.0);
        assert_eq!(t.size("cut", 0.0), 14.0);
        assert_eq!((t.fonts["mono"].family.as_str(), t.fonts["mono"].size), ("Geist Mono", 12.0));
        assert_eq!((t.fonts["sans"].family.as_str(), t.fonts["sans"].size), ("Inter", 13.0));
        assert_eq!(t.fonts["display"].family, "Geist Mono");
        assert_eq!(t.gradients["glow"].len(), 2);
        // neon.toml gradients built from tokens follow the theme colors
        assert_eq!(t.gradients["accent"][3].1, Rgba::hex(0xff0000, 1.0));
        // [style.dock] deep-merged over the theme's [dock]
        let dock = t.sections["dock"].as_table().unwrap();
        assert_eq!(dock["cut"].as_integer(), Some(4));
        assert_eq!(dock["radius"].as_integer(), Some(9));
        let lf = dock["label_font"].as_table().unwrap();
        assert_eq!((lf["size"].as_integer(), lf["weight"].as_integer()), (Some(10), Some(700)));
        assert!(t.files.contains(&d.0.join("mine.toml")) && t.files.contains(&d.0.join("base.toml")));
        assert!(t.files.contains(&d.0.join("neon.toml")), "a missing neon.toml is watched too");
    }

    #[test]
    fn self_reference_takes_parent_value() {
        let d = TmpDir::new("parent");
        d.write("child.toml", "extends = \"nord\"\n[colors]\naccent = \"accent@0.5\"\n");
        let (t, w) = load_from(&cfg("theme = \"child\""), Some(&d.0));
        assert!(w.is_empty(), "{w:?}");
        // accent from nord (#88c0d0), not from neon
        assert_eq!(t.color("accent"), Rgba::hex(0x88c0d0, 0.5));
        // nord gradient built from the accent token follows the new value
        assert_eq!(t.gradients["accent"][2].1, Rgba::hex(0x88c0d0, 0.5));
    }

    #[test]
    fn broken_themes_fall_back() {
        let d = TmpDir::new("broken");
        d.write("a.toml", "extends = \"b\"\n[colors]\naccent = \"#00ff00\"\n");
        d.write("b.toml", "extends = \"a\"\n");
        d.write("bad.toml", "[colors\naccent = 1");
        d.write("typos.toml", "[colors]\naccent = \"#12345\"\nink = \"nope@0.5\"\nbg = \"accent@x\"\nfoo = 3\n[sizes]\ngap = \"wide\"\n");
        // cycle: a warning, but the theme works
        let (t, w) = load_from(&cfg("theme = \"a\""), Some(&d.0));
        assert!(w.iter().any(|x| x.contains("cycle")), "{w:?}");
        assert_eq!(t.color("accent"), Rgba::hex(0x00ff00, 1.0));
        // broken TOML and unknown theme: built-in one
        for name in ["bad", "nope", "../x"] {
            let (t, w) = load_from(&cfg(&format!("theme = \"{name}\"")), Some(&d.0));
            assert_eq!(w.len(), 1, "{name}: {w:?}");
            assert_eq!(t.name, "neon");
            assert_eq!(t.colors, Theme::builtin().colors);
        }
        // errors in values: warnings and values from the base
        let (t, w) = load_from(&cfg("theme = \"typos\""), Some(&d.0));
        assert_eq!(w.len(), 5, "{w:?}");
        assert_eq!(t.color("accent"), Rgba::hex(0x7fe9ff, 1.0));
        assert_eq!(t.color("ink"), Rgba::hex(0xe3eaf6, 1.0));
        assert_eq!(t.size("gap", 0.0), 8.0);
        // without a themes directory: shipped themes only
        let (_, w) = load_from(&cfg("theme = \"a\""), None);
        assert_eq!(w.len(), 1);
    }

    #[test]
    fn install_and_list() {
        let d = TmpDir::new("install");
        d.write("nord.toml", "# mine\n");
        d.write("custom.toml", "");
        d.write("notes.txt", "");
        install_shipped(&d.0);
        assert_eq!(std::fs::read_to_string(d.0.join("nord.toml")).unwrap(), "# mine\n", "the user's file is left alone");
        assert_eq!(std::fs::read_to_string(d.0.join("neon.toml")).unwrap(), SHIPPED[0].1);
        assert_eq!(list_in(Some(&d.0)), ["custom", "neon", "nocturne", "nord", "paper"]);
        assert_eq!(list_in(None), ["neon", "nocturne", "nord", "paper"]);
    }

    #[test]
    fn checks_and_lint() {
        let t = Theme::builtin();
        assert!(t.try_resolve(&"accent@0.5".into()).is_ok());
        assert!(t.try_resolve(&"nope".into()).is_err());
        assert!(t.try_resolve(&"#12".into()).is_err());
        assert!(t.try_resolve(&"accent@x".into()).is_err());
        assert!(t.try_fill(&"grad:chrome".into()).is_ok());
        assert!(t.try_fill(&"grad:nope".into()).is_err());
        assert!(t.try_fill(&Fill::Even(vec![])).is_err());
        let v: toml::Value = toml::from_str::<toml::Table>(
            "a = \"#zzz\"\nb = \"user@host x\"\nc = [\"accent\", \"nope@0.5\"]\nd = \"grad:x\"\ne = \"just text\"",
        )
        .unwrap()
        .into();
        let mut out = vec![];
        lint_value("[x]", &v, &t, &mut out);
        assert_eq!(out.len(), 3, "{out:?}");
        let bad: toml::Table = toml::from_str("[osd]\nopacity = \"high\"").unwrap();
        let mut t2 = Theme::builtin();
        t2.sections = bad;
        assert!(t2.try_section::<crate::osd::OsdStyle>("osd").is_err());
    }

    #[test]
    fn check_report() {
        let d = TmpDir::new("check");
        std::fs::create_dir_all(d.0.join("themes")).unwrap();
        let cfgp = d.0.join("config.toml");
        let themes = d.0.join("themes");
        // no file: defaults, all good
        let (out, code) = check_at(&cfgp, &themes);
        assert_eq!(code, 0, "{out:?}");
        d.write("config.toml", "include = [\"nope.toml\"]\ntheme = \"mine\"\n[style.dock]\nhover = \"acent@0.2\"\n");
        d.write("themes/mine.toml", "[osd]\nduration_ms = \"long\"\n");
        let (out, code) = check_at(&cfgp, &themes);
        assert_eq!(code, 1, "{out:?}");
        let text = out.join("\n");
        assert!(text.contains("nope.toml") && text.contains("acent") && text.contains("[osd]"), "{text}");
        assert!(text.contains("mine"), "{text}");
        d.write("config.toml", "[gaps]\ninner = \"x\"\n");
        assert_eq!(check_at(&cfgp, &themes).1, 2);
    }

    #[test]
    fn generation_changes_on_set() {
        let g = generation();
        set(Theme::builtin());
        assert!(generation() > g);
    }
}
