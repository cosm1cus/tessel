//! Launcher look: the style from the theme (the theme's `[launcher]` section + `[style.launcher]` from the config)
//! and drawing of the shared parts: panel, input line, tabs, list rows, footer hint.
//! tessel-dmenu draws with the same code.
//!
//! The default style values reproduce the pre-theme launcher look pixel for pixel.

use std::collections::HashMap;
use std::sync::Mutex;

use serde::Deserialize;
use windows::Win32::Foundation::GENERIC_READ;
use windows::Win32::Graphics::Imaging::*;
use windows::core::{Interface, PCWSTR};

use crate::shell::gfx::{Align, Canvas, Color, Font, Gfx, Paint, RectF};
use crate::shell::ornament;
use crate::theme::{ColorRef, Fill, FontSpec, Theme};

/// Launcher style. Sizes are px at 100% scale.
#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct LauncherStyle {
    pub width: f32,
    /// How many list rows are visible.
    pub rows: usize,
    pub row_height: f32,
    /// Height of the input line.
    pub head_height: f32,
    pub tabs_height: f32,
    pub footer_height: f32,
    /// Offset from the top of the monitor, as a fraction of its height.
    pub top: f32,
    /// The same for the "Start" tab.
    pub start_top: f32,
    /// Panel fill (vertical gradient).
    pub panel: Fill,
    pub border: ColorRef,
    pub border_width: f32,
    /// Panel corner cut, px; unset means the theme's `cut` size (14).
    pub cut: Option<f32>,
    /// > 0: rounded corners instead of cut ones.
    pub radius: f32,
    /// Input line prompt symbol, the ↵ arrow glyph, the caret.
    pub accent: ColorRef,
    /// Line under the input line (horizontal gradient).
    pub head_line: Fill,
    pub text: ColorRef,
    pub text_selected: ColorRef,
    /// Subtitles under the names.
    pub dim: ColorRef,
    /// Hints, counter, empty input line.
    pub hint: ColorRef,
    pub separator: ColorRef,
    /// Status messages (indexing, script error).
    pub status: ColorRef,
    /// Highlight of the selected row (horizontal gradient).
    pub selection: Fill,
    pub selection_bar: ColorRef,
    pub selection_bar_width: f32,
    /// Active tab (vertical gradient).
    pub tab_active: Fill,
    pub tab_underline: ColorRef,
    pub tab_text: ColorRef,
    pub tab_text_active: ColorRef,
    pub tab_icon: ColorRef,
    pub tab_icon_active: ColorRef,
    /// Glyph colors by item kind: calc, run, web, folder, file, entry, script, app.
    pub glyph_colors: HashMap<String, ColorRef>,
    pub font_prompt: FontSpec,
    pub font_query: FontSpec,
    pub font_title: FontSpec,
    pub font_subtitle: FontSpec,
    pub font_tab: FontSpec,
    pub font_tab_icon: FontSpec,
    pub font_footer: FontSpec,
    pub font_counter: FontSpec,
    pub font_glyph: FontSpec,
    pub icon_size: f32,
    pub show_icons: bool,
    pub show_subtitles: bool,
    /// Subtitles not worth a line (e.g. ["app"]): those rows show the name alone, centered.
    pub hide_subtitles: Vec<String>,
    pub show_footer: bool,
    pub show_tabs: bool,
    pub show_counter: bool,
    /// Input line prompt symbol; per-tab overrides go in `prompts` (folders: "/").
    pub prompt: String,
    pub prompts: HashMap<String, String>,
    /// Fade-in: starting opacity (0..255) and the step per 12 ms; fade_step = 0 means instant.
    pub fade_from: u8,
    pub fade_step: u8,
    // ---- Start tab ----
    pub start_height: f32,
    pub start_columns: usize,
    pub start_cell_height: f32,
    pub start_row_height: f32,
    pub start_icon: f32,
    pub start_list_icon: f32,
    pub start_selection: Fill,
    pub start_selection_border: ColorRef,
    pub start_scrollbar: ColorRef,
    pub font_start_name: FontSpec,
    pub font_start_item: FontSpec,
    pub font_start_header: FontSpec,
    pub font_start_letter: FontSpec,
    // ---- theme ornaments ----
    /// XMB wave on the panel background.
    pub wave: Option<ornament::Wave>,
    /// Frame with diamonds inside the panel.
    pub frame: Option<ornament::Frame>,
    /// Glow behind the selected row's icon (PSP style).
    pub selection_glow: Option<ColorRef>,
    /// Mark on the right of the selected row instead of "↵".
    pub selection_mark: Option<String>,
}

fn font(family: &str, size: f32, weight: u32) -> FontSpec {
    FontSpec { family: family.into(), size, weight, italic: false }
}

fn stops(v: &[(f32, &str)]) -> Fill {
    Fill::Stops(v.iter().map(|(p, c)| (*p, ColorRef::new(c))).collect())
}

impl Default for LauncherStyle {
    fn default() -> Self {
        LauncherStyle {
            width: 680.0,
            rows: 8,
            row_height: 48.0,
            head_height: 60.0,
            tabs_height: 34.0,
            footer_height: 30.0,
            top: 0.2,
            start_top: 0.12,
            panel: Fill::Even(vec!["panel_top".into(), "panel_bottom".into()]),
            border: "line2".into(),
            border_width: 1.0,
            cut: None,
            radius: 0.0,
            accent: "accent".into(),
            head_line: "grad:accent".into(),
            text: "ink".into(),
            text_selected: "white".into(),
            dim: "ink_dim".into(),
            hint: "ink_faint".into(),
            separator: "line".into(),
            status: "warn".into(),
            selection: stops(&[(0.0, "accent@0.16"), (1.0, "accent@0.02")]),
            selection_bar: "accent".into(),
            selection_bar_width: 3.0,
            tab_active: stops(&[(0.0, "accent@0.16"), (1.0, "accent@0.05")]),
            tab_underline: "accent".into(),
            tab_text: "ink_dim".into(),
            tab_text_active: "white".into(),
            tab_icon: "ink_faint".into(),
            tab_icon_active: "accent".into(),
            glyph_colors: HashMap::new(),
            font_prompt: font("display", 15.0, 400),
            font_query: font("sans", 19.0, 500),
            font_title: font("sans", 14.5, 500),
            font_subtitle: font("mono", 9.5, 400),
            font_tab: font("sans", 12.5, 600),
            font_tab_icon: font("icons", 13.0, 400),
            font_footer: font("mono", 9.0, 500),
            font_counter: font("mono", 9.5, 500),
            font_glyph: font("icons", 18.0, 400),
            icon_size: 30.0,
            show_icons: true,
            show_subtitles: true,
            hide_subtitles: vec![],
            show_footer: true,
            show_tabs: true,
            show_counter: true,
            prompt: "❯".into(),
            prompts: HashMap::new(),
            fade_from: 60,
            fade_step: 65,
            start_height: 560.0,
            start_columns: 6,
            start_cell_height: 86.0,
            start_row_height: 40.0,
            start_icon: 36.0,
            start_list_icon: 26.0,
            start_selection: stops(&[(0.0, "accent@0.18"), (1.0, "accent@0.05")]),
            start_selection_border: "accent@0.6".into(),
            start_scrollbar: "accent@0.5".into(),
            font_start_name: font("sans", 11.5, 500),
            font_start_item: font("sans", 13.5, 500),
            font_start_header: font("mono", 9.5, 600),
            font_start_letter: font("display", 10.0, 400),
            wave: None,
            frame: None,
            selection_glow: None,
            selection_mark: None,
        }
    }
}

impl LauncherStyle {
    /// Style from the current theme (a snapshot; read it at draw time so hot reload just works).
    pub fn current() -> (LauncherStyle, std::sync::Arc<Theme>) {
        let th = crate::theme::current();
        let mut st: LauncherStyle = th.section("launcher");
        st.sanitize();
        (st, th)
    }

    /// Clamp nonsensical values to limits that keep the window usable.
    pub fn sanitize(&mut self) {
        let d = LauncherStyle::default();
        let fix = |v: &mut f32, lo: f32, hi: f32, def: f32| {
            *v = if v.is_finite() { v.clamp(lo, hi) } else { def };
        };
        fix(&mut self.width, 240.0, 4000.0, d.width);
        fix(&mut self.row_height, 16.0, 200.0, d.row_height);
        fix(&mut self.head_height, 24.0, 200.0, d.head_height);
        fix(&mut self.tabs_height, 12.0, 120.0, d.tabs_height);
        fix(&mut self.footer_height, 12.0, 120.0, d.footer_height);
        fix(&mut self.top, 0.0, 0.9, d.top);
        fix(&mut self.start_top, 0.0, 0.9, d.start_top);
        fix(&mut self.border_width, 0.0, 20.0, d.border_width);
        fix(&mut self.radius, 0.0, 200.0, d.radius);
        fix(&mut self.selection_bar_width, 0.0, 40.0, d.selection_bar_width);
        fix(&mut self.icon_size, 8.0, 128.0, d.icon_size);
        fix(&mut self.start_height, 120.0, 3000.0, d.start_height);
        fix(&mut self.start_cell_height, 40.0, 400.0, d.start_cell_height);
        fix(&mut self.start_row_height, 16.0, 200.0, d.start_row_height);
        fix(&mut self.start_icon, 8.0, 128.0, d.start_icon);
        fix(&mut self.start_list_icon, 8.0, 128.0, d.start_list_icon);
        if let Some(c) = self.cut.as_mut() {
            fix(c, 0.0, 200.0, 14.0);
        }
        self.rows = self.rows.clamp(1, 40);
        self.start_columns = self.start_columns.clamp(1, 16);
    }
}

/// Glyph color by item kind (as before: calculator and commands use accent, search accent2, folders amber).
fn default_glyph_color(kind: &str) -> &'static str {
    match kind {
        "calc" | "run" | "entry" | "script" | "clip" => "accent",
        "web" => "accent2",
        "folder" => "warn",
        _ => "ink_dim",
    }
}

/// Font names from the config → `&'static str` for `gfx::Font` (each name is leaked once per process).
pub fn intern(s: &str) -> &'static str {
    static NAMES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut g = NAMES.lock().unwrap();
    if let Some(n) = g.iter().find(|n| **n == s) {
        return n;
    }
    let n: &'static str = Box::leak(s.to_string().into_boxed_str());
    g.push(n);
    n
}

fn gfont(th: &Theme, spec: &FontSpec, base: &str, s: f32) -> Font {
    let f = th.font_or(spec, base);
    let mut out = Font::new(intern(&f.family), f.size * s, f.weight as i32);
    out.italic = f.italic;
    out
}

fn gstops(th: &Theme, f: &Fill) -> Vec<(f32, Color)> {
    th.fill(f).into_iter().map(|(p, c)| (p, c.into())).collect()
}

/// Fill from a list of stops: a single color means a solid fill.
pub fn paint(stops: &[(f32, Color)], vertical: bool) -> Paint<'_> {
    match stops {
        [] => Paint::Solid(Color(0.0, 0.0, 0.0, 0.0)),
        [(_, c)] => Paint::Solid(*c),
        _ if vertical => Paint::VGrad(stops),
        _ => Paint::HGrad(stops),
    }
}

/// Style resolved for one frame: colors, scaled fonts, sizes in logical px.
pub struct Look {
    pub s: f32,
    pub width: f32,
    pub rows: usize,
    pub row: f32,
    pub head: f32,
    /// 0 if the tabs are hidden.
    pub tabs: f32,
    /// 0 if the footer hint is hidden.
    pub foot: f32,
    pub cut: f32,
    pub radius: f32,
    pub border_w: f32,
    pub icon: f32,
    pub bar_w: f32,
    pub show_icons: bool,
    pub show_subtitles: bool,
    pub hide_subtitles: Vec<String>,
    pub show_counter: bool,
    pub panel: Vec<(f32, Color)>,
    pub head_line: Vec<(f32, Color)>,
    pub selection: Vec<(f32, Color)>,
    pub tab_on: Vec<(f32, Color)>,
    pub border: Color,
    pub accent: Color,
    pub text: Color,
    pub text_sel: Color,
    pub dim: Color,
    pub hint: Color,
    pub sep: Color,
    pub status: Color,
    pub bar: Color,
    pub tab_underline: Color,
    pub tab_text: Color,
    pub tab_text_on: Color,
    pub tab_icon: Color,
    pub tab_icon_on: Color,
    glyph_colors: HashMap<String, Color>,
    pub f_prompt: Font,
    pub f_query: Font,
    pub f_title: Font,
    pub f_sub: Font,
    pub f_tab: Font,
    pub f_tab_icon: Font,
    pub f_footer: Font,
    pub f_counter: Font,
    pub f_glyph: Font,
    pub f_emoji: Font,
    pub f_enter: Font,
    // Start
    pub start_body: f32,
    pub start_cols: usize,
    pub start_cell: f32,
    pub start_row: f32,
    pub start_icon: f32,
    pub start_list_icon: f32,
    pub start_sel: Vec<(f32, Color)>,
    pub start_sel_border: Color,
    pub start_scroll: Color,
    pub f_start_name: Font,
    pub f_start_item: Font,
    pub f_start_header: Font,
    pub f_start_letter: Font,
    pub wave: Option<ornament::WaveR>,
    pub frame: Option<ornament::FrameR>,
    pub sel_glow: Option<Color>,
    pub mark: String,
}

impl Look {
    pub fn new(st: &LauncherStyle, th: &Theme, s: f32) -> Look {
        let col = |c: &ColorRef| -> Color { th.resolve(c).into() };
        let mut glyph_colors = HashMap::new();
        for k in ["calc", "run", "web", "folder", "file", "entry", "script", "app", "clip", "emoji"] {
            let c = st.glyph_colors.get(k).cloned().unwrap_or_else(|| ColorRef::new(default_glyph_color(k)));
            glyph_colors.insert(k.to_string(), col(&c));
        }
        Look {
            s,
            width: st.width,
            rows: st.rows,
            row: st.row_height,
            head: st.head_height,
            tabs: if st.show_tabs { st.tabs_height } else { 0.0 },
            foot: if st.show_footer { st.footer_height } else { 0.0 },
            cut: st.cut.unwrap_or_else(|| th.size("cut", 14.0)),
            radius: st.radius,
            border_w: st.border_width,
            icon: st.icon_size,
            bar_w: st.selection_bar_width,
            show_icons: st.show_icons,
            show_subtitles: st.show_subtitles,
            hide_subtitles: st.hide_subtitles.clone(),
            show_counter: st.show_counter,
            panel: gstops(th, &st.panel),
            head_line: gstops(th, &st.head_line),
            selection: gstops(th, &st.selection),
            tab_on: gstops(th, &st.tab_active),
            border: col(&st.border),
            accent: col(&st.accent),
            text: col(&st.text),
            text_sel: col(&st.text_selected),
            dim: col(&st.dim),
            hint: col(&st.hint),
            sep: col(&st.separator),
            status: col(&st.status),
            bar: col(&st.selection_bar),
            tab_underline: col(&st.tab_underline),
            tab_text: col(&st.tab_text),
            tab_text_on: col(&st.tab_text_active),
            tab_icon: col(&st.tab_icon),
            tab_icon_on: col(&st.tab_icon_active),
            glyph_colors,
            f_prompt: gfont(th, &st.font_prompt, "display", s),
            f_query: gfont(th, &st.font_query, "sans", s),
            f_title: gfont(th, &st.font_title, "sans", s),
            f_sub: gfont(th, &st.font_subtitle, "mono", s),
            f_tab: gfont(th, &st.font_tab, "sans", s),
            f_tab_icon: gfont(th, &st.font_tab_icon, "icons", s),
            f_footer: gfont(th, &st.font_footer, "mono", s),
            f_counter: gfont(th, &st.font_counter, "mono", s),
            f_glyph: gfont(th, &st.font_glyph, "icons", s),
            f_emoji: Font::new("Segoe UI Emoji", st.icon_size * 0.78 * s, 400),
            f_enter: gfont(th, &font("mono", 12.0, 500), "mono", s),
            start_body: st.start_height,
            start_cols: st.start_columns,
            start_cell: st.start_cell_height,
            start_row: st.start_row_height,
            start_icon: st.start_icon,
            start_list_icon: st.start_list_icon,
            start_sel: gstops(th, &st.start_selection),
            start_sel_border: col(&st.start_selection_border),
            start_scroll: col(&st.start_scrollbar),
            f_start_name: gfont(th, &st.font_start_name, "sans", s),
            f_start_item: gfont(th, &st.font_start_item, "sans", s),
            f_start_header: gfont(th, &st.font_start_header, "mono", s),
            f_start_letter: gfont(th, &st.font_start_letter, "display", s),
            wave: st.wave.as_ref().map(|w| w.resolve(th)),
            frame: st.frame.as_ref().map(|f| f.resolve(th)),
            sel_glow: st.selection_glow.as_ref().map(col),
            mark: st.selection_mark.clone().unwrap_or_else(|| "↵".into()),
        }
    }

    pub fn px(&self, v: f32) -> f32 {
        v * self.s
    }

    pub fn glyph_color(&self, kind: &str) -> Color {
        self.glyph_colors.get(kind).copied().unwrap_or(self.dim)
    }

    /// Top of the list area, logical px.
    pub fn body_y(&self) -> f32 {
        self.head + self.tabs + 6.0
    }

    /// Window size (physical px) for a list area of height `body` (logical px).
    pub fn window_size(&self, body: f32) -> (i32, i32) {
        let foot = if self.foot > 0.0 { self.foot + 2.0 } else { 0.0 };
        (self.px(self.width).round() as i32, self.px(self.body_y() + body + 6.0 + foot).round() as i32)
    }
}

/// Top and bottom parts of the panel.
pub struct Chrome<'a> {
    pub prompt: &'a str,
    pub query: &'a str,
    pub placeholder: &'a str,
    pub caret: bool,
    /// Caret (byte index into `query`).
    pub cursor: usize,
    /// Selection (from, to), byte indices.
    pub selection: Option<(usize, usize)>,
    pub counter: &'a str,
    /// (name, glyph, active)
    pub tabs: &'a [(String, String, bool)],
    pub tabs_hint: &'a str,
    pub footer: &'a str,
    /// The footer hint is a status message (different color).
    pub footer_status: bool,
}

/// The launcher's panel: fill, border, corners and the theme's ornaments (also used by the cheatsheet).
pub fn draw_panel(c: &mut Canvas, lk: &Look, panel: RectF) {
    let px = |v: f32| lk.px(v);
    let border = (lk.border_w > 0.0).then_some((px(lk.border_w), lk.border));
    if lk.radius > 0.0 {
        let r = panel.inset(1.0, 1.0);
        c.fill_round(r, px(lk.radius), paint(&lk.panel, true));
        if let Some((w, col)) = border {
            c.stroke_round(r, px(lk.radius), w, Paint::Solid(col));
        }
    } else {
        let cut = px(lk.cut);
        let (x0, y0, x1, y1) = (panel.x + 1.0, panel.y + 1.0, panel.right() - 1.0, panel.bottom() - 1.0);
        c.polygon(&[(x0 + cut, y0), (x1, y0), (x1, y1 - cut), (x1 - cut, y1), (x0, y1), (x0, y0 + cut)], Some(paint(&lk.panel, true)), border);
    }
    if let Some(w) = &lk.wave {
        c.push_clip(panel.inset(px(2.0), px(2.0)));
        ornament::wave(c, w, panel, lk.s);
        c.pop_clip();
    }
    if let Some(f) = &lk.frame {
        ornament::frame(c, f, panel, lk.s);
    }
}

/// Panel, input line, tabs, footer hint. `panel_h` is the height of the list area (logical px).
/// Returns the tab rectangles (for clicks).
pub fn draw_chrome(c: &mut Canvas, lk: &Look, wf: f32, panel_h: f32, ch: &Chrome) -> Vec<RectF> {
    let px = |v: f32| lk.px(v);
    let body_y = lk.body_y();
    let panel = RectF::new(0.0, 0.0, wf, px(body_y + panel_h + 6.0 + lk.foot));
    draw_panel(c, lk, panel);
    // input line
    let (pw, _) = if ch.prompt.chars().count() > 1 { c.g.measure(ch.prompt, &lk.f_prompt) } else { (0.0, 0.0) };
    let pr = RectF::new(px(18.0), px(8.0), px(24.0).max(pw + px(4.0)), px(lk.head - 16.0));
    c.text(ch.prompt, &lk.f_prompt, pr, Paint::Solid(lk.accent), Align::Left);
    let qx = px(46.0).max(px(18.0) + pw + px(12.0));
    let qr = RectF::new(qx, px(8.0), wf - qx - px(24.0), px(lk.head - 16.0));
    // text width up to byte index i
    let upto = |c: &mut Canvas, i: usize| {
        let i = i.min(ch.query.len());
        if i == 0 || !ch.query.is_char_boundary(i) { 0.0 } else { c.g.measure(&ch.query[..i], &lk.f_query).0 }
    };
    if let Some((a, b)) = ch.selection {
        let (xa, xb) = (upto(c, a), upto(c, b));
        let x = (qr.x + xa + px(1.0)).min(qr.right());
        let w = (xb - xa).max(px(2.0)).min(qr.right() - x);
        c.fill(RectF::new(x, px(lk.head / 2.0 - 13.0), w, px(26.0)), Paint::Solid(lk.accent.alpha(0.28)));
    }
    if ch.query.is_empty() {
        c.text(ch.placeholder, &lk.f_query, qr, Paint::Solid(lk.hint), Align::Left);
    } else {
        c.text(ch.query, &lk.f_query, qr, Paint::Solid(lk.text), Align::Left);
    }
    if ch.caret {
        let tw = upto(c, ch.cursor);
        let cx = (qr.x + tw + px(2.0)).min(qr.right());
        c.fill(RectF::new(cx, px(lk.head / 2.0 - 11.0), px(2.0), px(22.0)), Paint::Solid(lk.accent));
    }
    if lk.show_counter {
        c.text(ch.counter, &lk.f_counter, RectF::new(wf - px(60.0), px(8.0), px(44.0), px(lk.head - 16.0)), Paint::Solid(lk.hint), Align::Right);
    }
    c.fill(RectF::new(px(14.0), px(lk.head - 2.0), wf - px(28.0), px(1.5)), paint(&lk.head_line, false));
    // tabs
    let mut rects = vec![];
    if lk.tabs > 0.0 && !ch.tabs.is_empty() {
        let mut tx = px(14.0);
        for (label, glyph, on) in ch.tabs {
            let (lw, _) = c.g.measure(label, &lk.f_tab);
            let r = RectF::new(tx, px(lk.head + 5.0), lw + px(40.0), px(lk.tabs - 8.0));
            if *on {
                c.fill(r, paint(&lk.tab_on, true));
                c.fill(RectF::new(r.x, r.bottom() - px(2.0), r.w, px(2.0)), Paint::Solid(lk.tab_underline));
            }
            let gc = if *on { lk.tab_icon_on } else { lk.tab_icon };
            c.text(glyph, &lk.f_tab_icon, RectF::new(r.x + px(10.0), r.y, px(16.0), r.h), Paint::Solid(gc), Align::Center);
            let tc = if *on { lk.tab_text_on } else { lk.tab_text };
            c.text(label, &lk.f_tab, RectF::new(r.x + px(30.0), r.y, lw + px(8.0), r.h), Paint::Solid(tc), Align::Left);
            rects.push(r);
            tx = r.right() + px(6.0);
        }
        if tx < wf - px(120.0) {
            c.text(ch.tabs_hint, &lk.f_counter, RectF::new(wf - px(120.0), px(lk.head + 5.0), px(104.0), px(lk.tabs - 8.0)), Paint::Solid(lk.hint), Align::Right);
        }
    }
    // footer hint
    if lk.foot > 0.0 {
        let fy = px(body_y + panel_h + 4.0);
        c.line(px(14.0), fy, wf - px(14.0), fy, px(1.0), lk.sep);
        let col = if ch.footer_status { lk.status } else { lk.hint };
        c.text(ch.footer, &lk.f_footer, RectF::new(px(18.0), fy + px(2.0), wf - px(36.0), px(lk.foot - 4.0)), Paint::Solid(col), Align::Left);
    }
    rects
}

/// One list row.
pub struct RowView<'a> {
    pub title: &'a str,
    pub sub: &'a str,
    pub icon: Option<&'a IWICBitmapSource>,
    /// Glyph used when there is no icon.
    pub glyph: Option<(&'a str, Color)>,
    /// The glyph is an emoji: drawn in color with the emoji font.
    pub emoji: bool,
    pub selected: bool,
}

/// Rectangle of row `row` (0 is the first visible one), physical px.
pub fn row_rect(lk: &Look, row: usize) -> RectF {
    let px = |v: f32| lk.px(v);
    RectF::new(px(10.0), px(lk.body_y()) + row as f32 * px(lk.row), px(lk.width - 20.0), px(lk.row - 4.0))
}

pub fn draw_row(c: &mut Canvas, lk: &Look, r: RectF, v: &RowView) {
    let px = |v: f32| lk.px(v);
    if v.selected {
        c.fill(r, paint(&lk.selection, false));
        if lk.bar_w > 0.0 {
            c.fill(RectF::new(r.x, r.y, px(lk.bar_w), r.h), Paint::Solid(lk.bar));
        }
        c.text(&lk.mark, &lk.f_enter, RectF::new(r.right() - px(34.0), r.y, px(24.0), r.h), Paint::Solid(lk.accent), Align::Center);
    }
    let tx = if lk.show_icons {
        let ib = RectF::new(r.x + px(14.0), r.y + (r.h - px(lk.icon)) / 2.0, px(lk.icon), px(lk.icon));
        if v.selected
            && let Some(g) = lk.sel_glow
        {
            let d = px(lk.icon) * 2.4;
            c.glow(RectF::new(ib.x + ib.w / 2.0 - d / 2.0, ib.y + ib.h / 2.0 - d * 0.42, d, d * 0.84), g);
        }
        match (v.icon, v.glyph) {
            (Some(img), _) => c.image(img, ib, 1.0),
            (None, Some((g, col))) if v.emoji => {
                // the glyph is wider than the font size: give it room instead of an ellipsis
                let wide = RectF::new(ib.x - ib.w / 2.0, ib.y - ib.h / 4.0, ib.w * 2.0, ib.h * 1.5);
                c.text_color(g, &lk.f_emoji, wide, Paint::Solid(col), Align::Center);
            }
            (None, Some((g, col))) => c.text(g, &lk.f_glyph, ib, Paint::Solid(col), Align::Center),
            _ => {}
        }
        ib.right() + px(14.0)
    } else {
        r.x + px(18.0)
    };
    let tc = if v.selected { lk.text_sel } else { lk.text };
    let tw = r.right() - tx - px(44.0);
    if lk.hide_subtitles.iter().any(|h| h == v.sub) {
        c.text(v.title, &lk.f_title, RectF::new(tx, r.y, tw, r.h), Paint::Solid(tc), Align::Left);
    } else if lk.show_subtitles && !v.sub.is_empty() {
        let ty = r.y + (r.h - px(34.0)) / 2.0;
        c.text(v.title, &lk.f_title, RectF::new(tx, ty, tw, px(20.0)), Paint::Solid(tc), Align::Left);
        c.text(v.sub, &lk.f_sub, RectF::new(tx, ty + px(19.0), tw, px(14.0)), Paint::Solid(lk.dim), Align::Left);
    } else if lk.show_subtitles && !v.emoji {
        // without a subtitle, as before: the name stays where it is with a subtitle
        let ty = r.y + (r.h - px(34.0)) / 2.0;
        c.text(v.title, &lk.f_title, RectF::new(tx, ty, tw, px(20.0)), Paint::Solid(tc), Align::Left);
    } else {
        c.text(v.title, &lk.f_title, RectF::new(tx, r.y, tw, r.h), Paint::Solid(tc), Align::Left);
    }
}

/// Message in an empty list.
pub fn draw_empty(c: &mut Canvas, lk: &Look, wf: f32, msg: &str) {
    let px = |v: f32| lk.px(v);
    c.text(msg, &lk.f_title, RectF::new(px(24.0), px(lk.body_y()), wf - px(48.0), px(lk.row)), Paint::Solid(lk.dim), Align::Left);
}

/// Image from a file (png, jpg, bmp, gif) for a custom entry's icon, scaled to `size`.
pub fn load_image(g: &Gfx, path: &str, size: u32) -> Option<IWICBitmapSource> {
    unsafe {
        let p = crate::win::wide(path);
        let dec = g.wic.CreateDecoderFromFilename(PCWSTR(p.as_ptr()), None, GENERIC_READ, WICDecodeMetadataCacheOnDemand).ok()?;
        let frame: IWICBitmapSource = dec.GetFrame(0).ok()?.cast().ok()?;
        let conv = g.wic.CreateFormatConverter().ok()?;
        conv.Initialize(&frame, &GUID_WICPixelFormat32bppPBGRA, WICBitmapDitherTypeNone, None, 0.0, WICBitmapPaletteTypeCustom).ok()?;
        let scaler = g.wic.CreateBitmapScaler().ok()?;
        scaler.Initialize(&conv, size.max(1), size.max(1), WICBitmapInterpolationModeFant).ok()?;
        let mem = g.wic.CreateBitmapFromSource(&scaler, WICBitmapCacheOnLoad).ok()?;
        mem.cast().ok()
    }
}

/// Whether this is an image to load via WIC (rather than a file icon from the Windows shell).
pub fn is_image(path: &str) -> bool {
    let l = path.to_lowercase();
    [".png", ".jpg", ".jpeg", ".bmp", ".gif"].iter().any(|e| l.ends_with(e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::Rgba;

    #[test]
    fn defaults_match_old_palette() {
        let th = Theme::builtin();
        let lk = Look::new(&LauncherStyle::default(), &th, 1.0);
        let hex = |v: u32, a: f32| -> Color { Rgba::hex(v, a).into() };
        assert_eq!(lk.panel, vec![(0.0, hex(0x0c101c, 0.99)), (1.0, hex(0x05070d, 0.99))]);
        assert_eq!(lk.border, hex(0x96beff, 0.32));
        assert_eq!(lk.accent, hex(0x7fe9ff, 1.0));
        assert_eq!(lk.selection, vec![(0.0, hex(0x7fe9ff, 0.16)), (1.0, hex(0x7fe9ff, 0.02))]);
        assert_eq!(lk.head_line.len(), 5);
        assert_eq!(lk.head_line[0].1, hex(0x9b6bff, 0.0));
        assert_eq!(lk.glyph_color("web"), hex(0x4f7dff, 1.0));
        assert_eq!(lk.glyph_color("folder"), hex(0xffb547, 1.0));
        assert_eq!((lk.f_prompt.family, lk.f_prompt.size, lk.f_prompt.weight), ("Michroma", 15.0, 400));
        assert_eq!((lk.f_query.family, lk.f_query.size, lk.f_query.weight), ("Geist", 19.0, 500));
        assert_eq!((lk.f_sub.family, lk.f_sub.size, lk.f_sub.weight), ("Geist Mono", 9.5, 400));
        assert_eq!((lk.f_tab_icon.family, lk.f_tab_icon.size), ("Segoe Fluent Icons", 13.0));
        assert_eq!(lk.cut, 14.0);
        // window height as before: 60 + 34 + 6 + 8·48 + 6 + 30 + 2
        assert_eq!(lk.window_size(8.0 * 48.0), (680, 522));
        assert_eq!(lk.body_y(), 100.0);
    }

    #[test]
    fn style_from_theme_section() {
        let mut th = Theme::builtin();
        th.sections = toml::from_str(
            "[launcher]\nwidth = 900\nrows = 0\nselection = \"crit@0.3\"\nfont_title = { size = 18 }\nshow_tabs = false\nprompts = { apps = \">\" }\nbogus = 1",
        )
        .unwrap();
        let mut st: LauncherStyle = th.section("launcher");
        st.sanitize();
        assert_eq!((st.width, st.rows), (900.0, 1));
        let lk = Look::new(&st, &th, 1.5);
        assert_eq!(lk.selection, vec![(0.0, Color::from(Rgba::hex(0xff3d9a, 0.3)))]);
        assert_eq!((lk.f_title.family, lk.f_title.size, lk.f_title.weight), ("Geist", 27.0, 500));
        assert_eq!(lk.tabs, 0.0);
        assert_eq!(st.prompts.get("apps").map(String::as_str), Some(">"));
        // broken section: default style
        th.sections = toml::from_str("[launcher]\nwidth = \"wide\"").unwrap();
        let st: LauncherStyle = th.section("launcher");
        assert_eq!(st.width, 680.0);
        assert_eq!(intern("Geist"), intern(&String::from("Geist")));
    }

    /// The whole list drawn without a window: emoji come out in color, and all built-in tabs fit.
    /// `TESSEL_LOOK=<file>.png` also saves the picture.
    #[test]
    fn emoji_are_drawn_in_color() {
        use crate::shell::gfx::Surface;
        unsafe {
            let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
        }
        let g = Gfx::new().unwrap();
        let (st, th) = (LauncherStyle::default(), Theme::builtin());
        let lk = Look::new(&st, &th, 1.25);
        let rows = [("👍", "thumbs up"), ("❤️", "red heart"), ("👨‍👩‍👧‍👦", "family"), ("1️⃣", "keycap 1"), ("🇺🇦", "flag: Ukraine")];
        let (w, h) = lk.window_size(rows.len() as f32 * lk.row);
        let surf = Surface::new(&g, w, h).unwrap();
        let tabs: Vec<(String, String, bool)> = [("Apps", "\u{E71D}"), ("Folders", "\u{E8B7}"), ("Start", "\u{E80F}"), ("Clipboard", "\u{E77F}"), ("Emoji", "\u{E76E}")]
            .iter()
            .map(|(t, i)| (t.to_string(), i.to_string(), *t == "Emoji"))
            .collect();
        let mut rects = vec![];
        let px = surf.draw_offscreen(&g, |c| {
            let ch = Chrome {
                prompt: "❯",
                query: "",
                placeholder: "emoji name: fire, lol, thumbs up",
                caret: true,
                cursor: 0,
                selection: None,
                counter: "1862",
                tabs: &tabs,
                tabs_hint: "Ctrl+Tab",
                footer: "↵  insert     Shift+↵  copy     Ctrl+Tab  tab     Esc",
                footer_status: false,
            };
            rects = draw_chrome(c, &lk, w as f32, rows.len() as f32 * lk.row, &ch);
            for (i, (e, name)) in rows.iter().enumerate() {
                let v = RowView { title: name, sub: "", icon: None, glyph: Some((e, lk.glyph_color("emoji"))), emoji: true, selected: i == 0 };
                draw_row(c, &lk, row_rect(&lk, i), &v);
            }
        });
        if let Ok(p) = std::env::var("TESSEL_LOOK") {
            let mut e = png::Encoder::new(std::fs::File::create(p).unwrap(), w as u32, h as u32);
            e.set_color(png::ColorType::Rgba);
            let rgba: Vec<u8> = px.as_chunks::<4>().0.iter().flat_map(|p| [p[2], p[1], p[0], 255]).collect();
            e.write_header().unwrap().write_image_data(&rgba).unwrap();
        }
        assert!(rects.len() == 5 && rects.windows(2).all(|r| r[0].right() <= r[1].x + 0.5) && rects[4].right() < w as f32, "{rects:?}");
        // the thumb is yellow and the heart is red: impossible with a one-color glyph
        let count = |row: usize, f: fn(&[u8]) -> bool| {
            let r = row_rect(&lk, row);
            let (x0, x1) = (r.x as usize, (r.x + lk.px(lk.icon + 24.0)) as usize);
            (r.y as usize..r.bottom() as usize).flat_map(|y| (x0..x1).map(move |x| (y * w as usize + x) * 4)).filter(|i| f(&px[*i..*i + 4])).count()
        };
        assert!(count(0, |p| p[2] > 200 && p[1] > 150 && p[0] < 120) > 50, "no yellow");
        assert!(count(1, |p| p[2] > 180 && p[1] < 100 && p[0] < 120) > 50, "no red");
    }
}
