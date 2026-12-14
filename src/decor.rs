//! Window decoration: DWM (corners, title bar, border, Mica), the overlay border, animation curves.
//!
//! - `dwm`: a window's DWM attributes and what they were before us (journal);
//! - `overlay`: the overlay border around the focused window;
//! - `curve`: animation curves (cubic-bezier).
//!
//! This module only holds the `[decor]` config and turns it (together with the theme) into concrete values.
//! A color can be a theme token (`"accent"`, `"accent@0.5"`), `"#rrggbb"`,
//! `"default"` (system) or `"none"` (no color; for the border: no border).

pub mod curve;
pub mod dwm;
pub mod overlay;

use std::collections::HashMap;

use serde::Deserialize;

use crate::anim::Spec;
use crate::theme::{ColorRef, Fill, Theme};
use curve::Curve;

/// Window corner shape (DWMWA_WINDOW_CORNER_PREFERENCE).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Corners {
    /// Let the system decide.
    Default,
    Round,
    RoundSmall,
    Square,
}

impl Corners {
    pub fn value(self) -> u32 {
        match self {
            Corners::Default => 0,
            Corners::Square => 1,
            Corners::Round => 2,
            Corners::RoundSmall => 3,
        }
    }
}

/// System window backdrop (DWMWA_SYSTEMBACKDROP_TYPE, Windows 11 22H2+).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Backdrop {
    Auto,
    None,
    Mica,
    Acrylic,
    /// Mica Alt (as in Explorer tabs).
    Tabbed,
}

impl Backdrop {
    pub fn value(self) -> u32 {
        match self {
            Backdrop::Auto => 0,
            Backdrop::None => 1,
            Backdrop::Mica => 2,
            Backdrop::Acrylic => 3,
            Backdrop::Tabbed => 4,
        }
    }
}

/// Window decoration. The same struct is the override in a rule: `[[rules]] decor = { corners = "square" }`.
/// An unset field is left alone (stays as the app has it).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct WinDecor {
    pub corners: Option<Corners>,
    /// Dark title bar (DWMWA_USE_IMMERSIVE_DARK_MODE).
    pub dark_title: Option<bool>,
    /// Title bar color (DWMWA_CAPTION_COLOR).
    pub caption_color: Option<ColorRef>,
    /// Title bar text color (DWMWA_TEXT_COLOR).
    pub text_color: Option<ColorRef>,
    /// Title bar color of unfocused windows (unset: `caption_color`): tells the focused one apart.
    pub caption_color_inactive: Option<ColorRef>,
    /// Title bar text color of unfocused windows (unset: `text_color`).
    pub text_color_inactive: Option<ColorRef>,
    /// DWM border color of the focused window (instead of `[border] color`).
    pub active_border: Option<ColorRef>,
    /// DWM border color of unfocused windows.
    pub inactive_border: Option<ColorRef>,
    pub backdrop: Option<Backdrop>,
}

impl WinDecor {
    /// Fields of `o` on top of `self`.
    pub fn or(&self, o: &WinDecor) -> WinDecor {
        WinDecor {
            corners: o.corners.or(self.corners),
            dark_title: o.dark_title.or(self.dark_title),
            caption_color: o.caption_color.clone().or_else(|| self.caption_color.clone()),
            text_color: o.text_color.clone().or_else(|| self.text_color.clone()),
            caption_color_inactive: o.caption_color_inactive.clone().or_else(|| self.caption_color_inactive.clone()),
            text_color_inactive: o.text_color_inactive.clone().or_else(|| self.text_color_inactive.clone()),
            active_border: o.active_border.clone().or_else(|| self.active_border.clone()),
            inactive_border: o.inactive_border.clone().or_else(|| self.inactive_border.clone()),
            backdrop: o.backdrop.or(self.backdrop),
        }
    }

    /// DWM attributes (without the border: the core manages it separately because it depends on focus).
    pub fn attrs(&self, t: &Theme) -> dwm::Attrs {
        self.attrs_for(t, true)
    }

    /// The same for a focused or an unfocused window (the `*_inactive` title bar colors).
    pub fn attrs_for(&self, t: &Theme, focused: bool) -> dwm::Attrs {
        let caption = if focused { None } else { self.caption_color_inactive.as_ref() }.or(self.caption_color.as_ref());
        let text = if focused { None } else { self.text_color_inactive.as_ref() }.or(self.text_color.as_ref());
        dwm::Attrs {
            corners: self.corners.map(Corners::value),
            dark: self.dark_title.map(|d| d as u32),
            caption: caption.map(|c| colorref(t, c)),
            text: text.map(|c| colorref(t, c)),
            backdrop: self.backdrop.map(Backdrop::value),
            border: None,
        }
    }
}

/// Border mode for the focused window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BorderMode {
    /// DWM border color (like `[border]`).
    #[default]
    Dwm,
    /// Overlay border: width, radius, gradient.
    Overlay,
}

/// `[decor.border]`: the overlay border. The same is read from the theme's `[border]` section
/// (config values take priority).
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct OverlayCfg {
    /// Unset: from the theme's `[border]` section, and if not set there either, "dwm".
    pub mode: Option<BorderMode>,
    /// Width, px at 100%. Default 2.
    pub width: Option<f32>,
    /// Corner radius, px at 100%. Default 8 (as for Windows 11 windows).
    pub radius: Option<f32>,
    /// Focused window border fill: a color, `["accent3", "accent"]`, `[[0.0, "a"], [1.0, "b"]]`, `"grad:accent"`.
    pub active: Option<Fill>,
    /// DWM border color of unfocused windows (the overlay is drawn only around the focused window).
    pub inactive: Option<ColorRef>,
    /// Gradient direction, degrees. Default 45.
    pub angle: Option<f32>,
    /// Slowly rotate the gradient.
    pub rotate: Option<bool>,
    /// Seconds per full rotation. Default 6.
    pub rotate_period: Option<f32>,
}

/// Window open animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OpenStyle {
    #[default]
    None,
    /// Fades in from transparent.
    Fade,
    /// Grows from a smaller size and fades in.
    Pop,
}

/// Workspace switch animation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WsStyle {
    #[default]
    None,
    /// Windows of the new workspace fade in.
    Fade,
    /// Windows slide in from the side (the side where the workspace number lies) and fade in.
    Slide,
    /// The same, but from the top / bottom.
    #[serde(alias = "slide_vert", alias = "slide-vert")]
    Slidevert,
}

/// `[decor.animations] move = { … }`: moving tiles.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct MoveAnim {
    pub curve: Option<String>,
    /// Duration, ms; unset means `[effects] animation_ms`.
    pub ms: Option<u32>,
}

/// `[decor.animations] open = { … }`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct OpenAnim {
    pub style: OpenStyle,
    pub ms: u32,
    pub curve: Option<String>,
    /// The size a window grows from for "pop" (fraction of the final size).
    pub scale: f32,
}

impl Default for OpenAnim {
    fn default() -> Self {
        OpenAnim { style: OpenStyle::None, ms: 160, curve: None, scale: 0.85 }
    }
}

/// `[decor.animations] workspace = { … }`.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct WsAnim {
    pub style: WsStyle,
    pub ms: u32,
    pub curve: Option<String>,
    /// Where windows slide in from for "slide": fraction of the monitor width (height).
    pub distance: f32,
}

impl Default for WsAnim {
    fn default() -> Self {
        WsAnim { style: WsStyle::None, ms: 220, curve: None, distance: 0.2 }
    }
}

/// `[decor.animations]`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct AnimCfg {
    /// Named curves: `smooth = [0.05, 0.9, 0.1, 1.05]` (x1, y1, x2, y2).
    pub curves: HashMap<String, Vec<f32>>,
    pub r#move: MoveAnim,
    pub open: OpenAnim,
    pub workspace: WsAnim,
}

impl AnimCfg {
    /// Curve by name; an unknown one falls back to the old curve (`DecorCfg::check` warns about it).
    pub fn curve(&self, name: Option<&str>) -> Curve {
        name.map(|n| Curve::named(n, &self.curves).unwrap_or_default()).unwrap_or_default()
    }

    pub fn move_spec(&self, animation_ms: u32) -> Spec {
        Spec { ms: self.r#move.ms.unwrap_or(animation_ms).min(1000), curve: self.curve(self.r#move.curve.as_deref()) }
    }

    pub fn open_spec(&self) -> Spec {
        let ms = if self.open.style == OpenStyle::None { 0 } else { self.open.ms.min(2000) };
        Spec { ms, curve: self.curve(self.open.curve.as_deref()) }
    }

    pub fn ws_spec(&self) -> Spec {
        let ms = if self.workspace.style == WsStyle::None { 0 } else { self.workspace.ms.min(2000) };
        Spec { ms, curve: self.curve(self.workspace.curve.as_deref()) }
    }
}

/// `[decor]` in config.toml.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(default)]
pub struct DecorCfg {
    pub corners: Option<Corners>,
    pub dark_title: Option<bool>,
    pub caption_color: Option<ColorRef>,
    pub text_color: Option<ColorRef>,
    pub caption_color_inactive: Option<ColorRef>,
    pub text_color_inactive: Option<ColorRef>,
    pub active_border: Option<ColorRef>,
    pub inactive_border: Option<ColorRef>,
    pub backdrop: Option<Backdrop>,
    pub border: OverlayCfg,
    pub animations: AnimCfg,
}

impl DecorCfg {
    /// Parse `[decor]`. A broken section does not break the whole config: a warning + defaults.
    pub fn from_value(v: Option<toml::Value>, warnings: &mut Vec<String>) -> DecorCfg {
        let Some(v) = v else { return DecorCfg::default() };
        match v.try_into::<DecorCfg>() {
            Ok(d) => {
                warnings.extend(d.check());
                d
            }
            Err(e) => {
                warnings.push(format!("[decor]: {e}; section skipped, decoration unchanged"));
                DecorCfg::default()
            }
        }
    }

    /// Warnings about values that parsed but make no sense.
    pub fn check(&self) -> Vec<String> {
        let a = &self.animations;
        let mut w = vec![];
        for (name, p) in &a.curves {
            if let Err(e) = Curve::from_points(name, p) {
                w.push(format!("[decor.animations] curves: {e}"));
            }
        }
        for (what, c) in [("move", &a.r#move.curve), ("open", &a.open.curve), ("workspace", &a.workspace.curve)] {
            if let Some(c) = c
                && let Err(e) = Curve::named(c, &a.curves)
            {
                w.push(format!("[decor.animations] {what}: {e}; using the default"));
            }
        }
        if !(0.0..=1.0).contains(&a.workspace.distance) {
            w.push("[decor.animations] workspace.distance must be within 0…1".into());
        }
        if !(0.1..=1.0).contains(&a.open.scale) {
            w.push("[decor.animations] open.scale must be within 0.1…1".into());
        }
        w
    }

    /// Decoration from `[decor]`; missing fields come from the theme's `[decor]` section.
    pub fn base(&self, t: &Theme) -> WinDecor {
        let own = WinDecor {
            corners: self.corners,
            dark_title: self.dark_title,
            caption_color: self.caption_color.clone(),
            text_color: self.text_color.clone(),
            caption_color_inactive: self.caption_color_inactive.clone(),
            text_color_inactive: self.text_color_inactive.clone(),
            active_border: self.active_border.clone(),
            inactive_border: self.inactive_border.clone(),
            backdrop: self.backdrop,
        };
        if t.sections.contains_key("decor") { t.section::<WinDecor>("decor").or(&own) } else { own }
    }

    /// Decoration of a specific window: base + the rule's override.
    pub fn for_window(&self, t: &Theme, rule: Option<&WinDecor>) -> WinDecor {
        let base = self.base(t);
        match rule {
            Some(r) => base.or(r),
            None => base,
        }
    }

    /// The theme's `[border]` section under the config's `[decor.border]`.
    fn overlay_cfg(&self, t: &Theme) -> OverlayCfg {
        let th: OverlayCfg = if t.sections.contains_key("border") { t.section("border") } else { OverlayCfg::default() };
        let o = &self.border;
        OverlayCfg {
            mode: o.mode.or(th.mode),
            width: o.width.or(th.width),
            radius: o.radius.or(th.radius),
            active: o.active.clone().or(th.active),
            inactive: o.inactive.clone().or(th.inactive),
            angle: o.angle.or(th.angle),
            rotate: o.rotate.or(th.rotate),
            rotate_period: o.rotate_period.or(th.rotate_period),
        }
    }

    /// Border mode: the config's `[decor.border] mode`, else the theme's `[border] mode`, else DWM.
    pub fn border_mode(&self, t: &Theme) -> BorderMode {
        self.overlay_cfg(t).mode.unwrap_or_default()
    }

    /// DWM border color of unfocused windows in overlay mode (`[decor.border] inactive`).
    pub fn overlay_inactive(&self, t: &Theme) -> Option<ColorRef> {
        self.overlay_cfg(t).inactive
    }

    /// Overlay border style. `active` from the window's rule (a color) replaces the fill.
    pub fn overlay_style(&self, t: &Theme, active: Option<&ColorRef>) -> overlay::Style {
        let o = self.overlay_cfg(t);
        let fill = match active {
            Some(c) => Fill::Solid(c.clone()),
            None => o.active.unwrap_or_else(|| Fill::Even(vec!["accent".into(), "accent3".into()])),
        };
        let rotate = o.rotate.unwrap_or(false);
        let period = o.rotate_period.unwrap_or(6.0).clamp(0.5, 600.0);
        overlay::Style {
            width: o.width.unwrap_or(2.0).clamp(1.0, 32.0),
            radius: o.radius.unwrap_or(8.0).clamp(0.0, 64.0),
            stops: t.fill(&fill),
            angle: o.angle.unwrap_or(45.0),
            rotate_ms: if rotate { (period * 1000.0) as u32 } else { 0 },
        }
    }
}

/// Color as COLORREF for DWM: token / "#rrggbb" / "default" / "none".
pub fn colorref(t: &Theme, c: &ColorRef) -> u32 {
    match c.0.trim().to_lowercase().as_str() {
        "default" => dwm::COLOR_DEFAULT,
        "none" => dwm::COLOR_NONE,
        _ => t.resolve(c).colorref(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> (DecorCfg, Vec<String>) {
        let v: toml::Table = toml::from_str(s).unwrap();
        let mut w = vec![];
        let d = DecorCfg::from_value(v.get("decor").cloned(), &mut w);
        (d, w)
    }

    #[test]
    fn empty_decor_changes_nothing() {
        let (d, w) = parse("");
        assert!(w.is_empty());
        let t = Theme::builtin();
        assert!(d.for_window(&t, None).attrs(&t).is_empty());
        assert_eq!(d.border_mode(&Theme::builtin()), BorderMode::Dwm);
        assert_eq!(d.animations.move_spec(180), Spec { ms: 180, curve: Curve::Default });
        assert_eq!(d.animations.open_spec().ms, 0);
        assert_eq!(d.animations.ws_spec().ms, 0);
    }

    #[test]
    fn full_decor_parses() {
        let (d, w) = parse(
            r##"
            [decor]
            corners = "round_small"
            dark_title = true
            caption_color = "bg2"
            text_color = "#ffffff"
            inactive_border = "line2"
            backdrop = "mica"
            [decor.border]
            mode = "overlay"
            width = 3
            active = ["accent3", "accent"]
            rotate = true
            [decor.animations]
            curves = { smooth = [0.05, 0.9, 0.1, 1.05] }
            move = { curve = "smooth", ms = 250 }
            open = { style = "pop" }
            workspace = { style = "slide", curve = "ease-out" }
            "##,
        );
        assert!(w.is_empty(), "{w:?}");
        let t = Theme::builtin();
        let a = d.for_window(&t, None).attrs(&t);
        assert_eq!(a.corners, Some(3));
        assert_eq!(a.dark, Some(1));
        assert_eq!(a.caption, Some(t.color("bg2").colorref()));
        assert_eq!(a.text, Some(0xffffff));
        assert_eq!(a.backdrop, Some(2));
        let s = d.overlay_style(&t, None);
        assert_eq!((s.width, s.radius, s.rotate_ms), (3.0, 8.0, 6000));
        assert_eq!(s.stops.len(), 2);
        let m = d.animations.move_spec(180);
        assert_eq!(m.ms, 250);
        assert_eq!(m.curve, Curve::Bezier(0.05, 0.9, 0.1, 1.05));
        assert_eq!(d.animations.open_spec().ms, 160);
        assert_eq!(d.animations.workspace.style, WsStyle::Slide);
        assert_eq!(d.animations.ws_spec().curve, Curve::Bezier(0.0, 0.0, 0.58, 1.0));
    }

    #[test]
    fn rule_overrides_and_special_colors() {
        let (d, _) = parse("[decor]\ncorners = \"round\"\ndark_title = true");
        let t = Theme::builtin();
        let r = WinDecor { corners: Some(Corners::Square), caption_color: Some("default".into()), ..Default::default() };
        let a = d.for_window(&t, Some(&r)).attrs(&t);
        assert_eq!((a.corners, a.dark, a.caption), (Some(1), Some(1), Some(dwm::COLOR_DEFAULT)));
        assert_eq!(colorref(&t, &"none".into()), dwm::COLOR_NONE);
        assert_eq!(colorref(&t, &"accent".into()), 0xffe97f);
    }

    #[test]
    fn theme_sections_fill_gaps() {
        let mut t = Theme::builtin();
        t.sections = toml::from_str("[decor]\ncaption_color = \"bg\"\ncorners = \"square\"\n[border]\nwidth = 5").unwrap();
        let (d, _) = parse("[decor]\ncorners = \"round\"");
        let a = d.for_window(&t, None).attrs(&t);
        // the config overrides the theme, missing values come from the theme
        assert_eq!(a.corners, Some(2));
        assert_eq!(a.caption, Some(t.color("bg").colorref()));
        assert_eq!(d.overlay_style(&t, None).width, 5.0);
    }

    #[test]
    fn broken_decor_falls_back() {
        let (d, w) = parse("[decor]\ncorners = \"wavy\"");
        assert_eq!(w.len(), 1);
        assert!(d.corners.is_none());
        let (_, w) = parse("[decor.animations]\ncurves = { bad = [1, 2] }\nmove = { curve = \"nope\" }");
        assert_eq!(w.len(), 2, "{w:?}");
    }
}
