//! Look of tessel-files: the theme's `[files]` section (+ `[style.files]` from the config), resolved
//! into colors and fonts for one frame. Defaults are built from theme tokens, so every theme works.

use serde::Deserialize;

use crate::shell::gfx::{Color, Font};
use crate::shell::launcher::style::intern;
use crate::shell::ornament;
use crate::theme::{ColorRef, Fill, FontSpec, Theme};

#[derive(Deserialize, Clone, Debug)]
#[serde(default)]
pub struct FilesStyle {
    /// Opaque color under everything (the window is a normal one, not a transparent overlay).
    pub base: ColorRef,
    /// Window background (vertical gradient) on top of `base`.
    pub background: Fill,
    pub header: Fill,
    pub header_height: f32,
    pub status: Fill,
    pub status_height: f32,
    pub separator: ColorRef,
    pub text: ColorRef,
    pub dim: ColorRef,
    pub faint: ColorRef,
    /// Name colors by kind.
    pub dir: ColorRef,
    pub link: ColorRef,
    pub exec: ColorRef,
    pub archive: ColorRef,
    pub media: ColorRef,
    /// Opacity of hidden files.
    pub hidden_alpha: f32,
    /// The cursor row (horizontal gradient) in the current column and in the side columns.
    pub cursor: Fill,
    pub cursor_inactive: Fill,
    pub cursor_bar: ColorRef,
    pub cursor_bar_width: f32,
    pub cursor_text: ColorRef,
    /// Glow behind the cursor row's icon (PSP style).
    pub cursor_glow: Option<ColorRef>,
    /// Selected entries: a mark on the left and a tint.
    pub marked: ColorRef,
    /// Names of copied / cut entries.
    pub copied: ColorRef,
    pub cut: ColorRef,
    pub path: ColorRef,
    pub path_current: ColorRef,
    pub tab_active: Fill,
    pub tab_text: ColorRef,
    pub tab_text_active: ColorRef,
    pub tab_underline: ColorRef,
    /// The mode label in the status line.
    pub mode_normal: ColorRef,
    pub mode_visual: ColorRef,
    pub mode_input: ColorRef,
    pub mode_confirm: ColorRef,
    pub mode_text: ColorRef,
    pub error: ColorRef,
    pub info: ColorRef,
    pub row_height: f32,
    pub padding: f32,
    pub icon_size: f32,
    pub radius: f32,
    /// Widths of the parent / current / preview columns (relative).
    pub columns: [f32; 3],
    pub show_icons: bool,
    pub font_list: FontSpec,
    pub font_path: FontSpec,
    pub font_tab: FontSpec,
    pub font_status: FontSpec,
    pub font_mode: FontSpec,
    pub font_info: FontSpec,
    pub font_preview: FontSpec,
    pub font_input: FontSpec,
    /// XMB wave behind the columns.
    pub wave: Option<ornament::Wave>,
    /// The window buttons of the own title bar (`[files] titlebar = "custom"`): glyphs, hover fill,
    /// the close button's hover fill, width of one button.
    pub caption_glyph: ColorRef,
    pub caption_hover: ColorRef,
    pub caption_close: ColorRef,
    pub caption_button_width: f32,
    /// The places panel (`[files] sidebar`): its background, width, section headings.
    pub sidebar: Fill,
    pub sidebar_width: f32,
    pub sidebar_heading: ColorRef,
    /// Drive usage bars (sidebar, This PC preview); `meter_full` above 90 %.
    pub meter: ColorRef,
    pub meter_track: ColorRef,
    pub meter_full: ColorRef,
    /// The git branch in the status line.
    pub git: ColorRef,
}

fn font(family: &str, size: f32, weight: u32) -> FontSpec {
    FontSpec { family: family.into(), size, weight, italic: false }
}

fn stops(v: &[(f32, &str)]) -> Fill {
    Fill::Stops(v.iter().map(|(p, c)| (*p, ColorRef::new(c))).collect())
}

impl Default for FilesStyle {
    fn default() -> Self {
        FilesStyle {
            base: "black".into(),
            background: Fill::Even(vec!["panel_top".into(), "panel_bottom".into()]),
            header: "white@0.025".into(),
            header_height: 34.0,
            status: "white@0.035".into(),
            status_height: 28.0,
            separator: "line".into(),
            text: "ink".into(),
            dim: "ink_dim".into(),
            faint: "ink_faint".into(),
            dir: "accent2".into(),
            link: "accent".into(),
            exec: "warn".into(),
            archive: "crit".into(),
            media: "accent3".into(),
            hidden_alpha: 0.5,
            cursor: stops(&[(0.0, "accent@0.18"), (1.0, "accent@0.04")]),
            cursor_inactive: "white@0.05".into(),
            cursor_bar: "accent".into(),
            cursor_bar_width: 2.0,
            cursor_text: "white".into(),
            cursor_glow: None,
            marked: "accent3".into(),
            copied: "accent".into(),
            cut: "crit".into(),
            path: "ink_dim".into(),
            path_current: "white".into(),
            tab_active: stops(&[(0.0, "accent@0.16"), (1.0, "accent@0.04")]),
            tab_text: "ink_faint".into(),
            tab_text_active: "white".into(),
            tab_underline: "accent".into(),
            mode_normal: "accent".into(),
            mode_visual: "accent3".into(),
            mode_input: "accent2".into(),
            mode_confirm: "crit".into(),
            mode_text: "black".into(),
            error: "crit".into(),
            info: "ink_dim".into(),
            row_height: 24.0,
            padding: 10.0,
            icon_size: 16.0,
            radius: 4.0,
            columns: [1.0, 4.0, 3.0],
            show_icons: true,
            font_list: font("sans", 13.0, 400),
            font_path: font("sans", 12.5, 500),
            font_tab: font("sans", 12.0, 500),
            font_status: font("mono", 10.5, 400),
            font_mode: font("display", 8.0, 400),
            font_info: font("mono", 10.0, 400),
            font_preview: font("mono", 11.0, 400),
            font_input: font("sans", 13.0, 400),
            wave: None,
            caption_glyph: "ink_dim".into(),
            caption_hover: "white@0.07".into(),
            caption_close: "crit".into(),
            caption_button_width: 46.0,
            sidebar: "white@0.018".into(),
            sidebar_width: 184.0,
            sidebar_heading: "ink_faint".into(),
            meter: "accent".into(),
            meter_track: "white@0.08".into(),
            meter_full: "crit".into(),
            git: "accent3".into(),
        }
    }
}

impl FilesStyle {
    pub fn current() -> (FilesStyle, std::sync::Arc<Theme>) {
        let th = crate::theme::current();
        let mut st: FilesStyle = th.section("files");
        st.sanitize();
        (st, th)
    }

    pub fn sanitize(&mut self) {
        let d = FilesStyle::default();
        let fix = |v: &mut f32, lo: f32, hi: f32, def: f32| *v = if v.is_finite() { v.clamp(lo, hi) } else { def };
        fix(&mut self.header_height, 16.0, 120.0, d.header_height);
        fix(&mut self.status_height, 16.0, 120.0, d.status_height);
        fix(&mut self.row_height, 14.0, 120.0, d.row_height);
        fix(&mut self.padding, 0.0, 80.0, d.padding);
        fix(&mut self.icon_size, 8.0, 64.0, d.icon_size);
        fix(&mut self.radius, 0.0, 40.0, d.radius);
        fix(&mut self.cursor_bar_width, 0.0, 20.0, d.cursor_bar_width);
        fix(&mut self.hidden_alpha, 0.05, 1.0, d.hidden_alpha);
        fix(&mut self.caption_button_width, 24.0, 120.0, d.caption_button_width);
        fix(&mut self.sidebar_width, 80.0, 600.0, d.sidebar_width);
        for c in &mut self.columns {
            fix(c, 0.0, 100.0, 1.0);
        }
        if self.columns[1] <= 0.0 {
            self.columns[1] = 1.0;
        }
    }
}

/// Name color group of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Text,
    Exec,
    Archive,
    Media,
}

pub fn kind_of(ext: &str) -> Kind {
    match ext {
        "exe" | "msi" | "bat" | "cmd" | "ps1" | "com" | "sh" | "appx" | "msix" | "vbs" | "reg" | "scr" => Kind::Exec,
        "zip" | "7z" | "rar" | "tar" | "gz" | "tgz" | "xz" | "zst" | "bz2" | "cab" | "iso" | "img" | "lz4" | "lzma" | "wim" => Kind::Archive,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "heic" | "avif" | "jxl" | "tif" | "tiff" | "psd" | "mp4" | "mkv"
        | "mov" | "avi" | "webm" | "wmv" | "mp3" | "flac" | "wav" | "ogg" | "m4a" | "opus" | "aac" => Kind::Media,
        _ => Kind::Text,
    }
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

/// The style resolved for one frame (colors, fonts scaled to the monitor, sizes in physical px).
pub struct Look {
    pub s: f32,
    pub base: Color,
    pub background: Vec<(f32, Color)>,
    pub header: Vec<(f32, Color)>,
    pub status: Vec<(f32, Color)>,
    pub cursor: Vec<(f32, Color)>,
    pub cursor_inactive: Vec<(f32, Color)>,
    pub tab_active: Vec<(f32, Color)>,
    pub sep: Color,
    pub text: Color,
    pub dim: Color,
    pub faint: Color,
    pub dir: Color,
    pub link: Color,
    pub exec: Color,
    pub archive: Color,
    pub media: Color,
    pub hidden_alpha: f32,
    pub bar: Color,
    pub bar_w: f32,
    pub cursor_text: Color,
    pub glow: Option<Color>,
    pub marked: Color,
    pub copied: Color,
    pub cut: Color,
    pub path: Color,
    pub path_current: Color,
    pub tab_text: Color,
    pub tab_text_on: Color,
    pub tab_underline: Color,
    pub mode_normal: Color,
    pub mode_visual: Color,
    pub mode_input: Color,
    pub mode_confirm: Color,
    pub mode_text: Color,
    pub error: Color,
    pub info: Color,
    pub head_h: f32,
    pub status_h: f32,
    pub row: f32,
    pub pad: f32,
    pub icon: f32,
    pub radius: f32,
    pub columns: [f32; 3],
    pub show_icons: bool,
    pub f_list: Font,
    pub f_path: Font,
    pub f_tab: Font,
    pub f_status: Font,
    pub f_mode: Font,
    pub f_info: Font,
    pub f_preview: Font,
    pub f_input: Font,
    pub wave: Option<ornament::WaveR>,
    pub cap_glyph: Color,
    pub cap_hover: Color,
    pub cap_close: Color,
    pub cap_w: f32,
    pub sidebar: Vec<(f32, Color)>,
    pub side_w: f32,
    pub side_head: Color,
    pub meter: Color,
    pub meter_track: Color,
    pub meter_full: Color,
    pub git: Color,
}

impl Look {
    pub fn new(st: &FilesStyle, th: &Theme, s: f32) -> Look {
        let col = |c: &ColorRef| -> Color { th.resolve(c).into() };
        let mut base = col(&st.base);
        base.3 = 1.0;
        Look {
            s,
            base,
            background: gstops(th, &st.background),
            header: gstops(th, &st.header),
            status: gstops(th, &st.status),
            cursor: gstops(th, &st.cursor),
            cursor_inactive: gstops(th, &st.cursor_inactive),
            tab_active: gstops(th, &st.tab_active),
            sep: col(&st.separator),
            text: col(&st.text),
            dim: col(&st.dim),
            faint: col(&st.faint),
            dir: col(&st.dir),
            link: col(&st.link),
            exec: col(&st.exec),
            archive: col(&st.archive),
            media: col(&st.media),
            hidden_alpha: st.hidden_alpha,
            bar: col(&st.cursor_bar),
            bar_w: st.cursor_bar_width * s,
            cursor_text: col(&st.cursor_text),
            glow: st.cursor_glow.as_ref().map(col),
            marked: col(&st.marked),
            copied: col(&st.copied),
            cut: col(&st.cut),
            path: col(&st.path),
            path_current: col(&st.path_current),
            tab_text: col(&st.tab_text),
            tab_text_on: col(&st.tab_text_active),
            tab_underline: col(&st.tab_underline),
            mode_normal: col(&st.mode_normal),
            mode_visual: col(&st.mode_visual),
            mode_input: col(&st.mode_input),
            mode_confirm: col(&st.mode_confirm),
            mode_text: col(&st.mode_text),
            error: col(&st.error),
            info: col(&st.info),
            head_h: st.header_height * s,
            status_h: st.status_height * s,
            row: st.row_height * s,
            pad: st.padding * s,
            icon: st.icon_size * s,
            radius: st.radius * s,
            columns: st.columns,
            show_icons: st.show_icons,
            f_list: gfont(th, &st.font_list, "sans", s),
            f_path: gfont(th, &st.font_path, "sans", s),
            f_tab: gfont(th, &st.font_tab, "sans", s),
            f_status: gfont(th, &st.font_status, "mono", s),
            f_mode: gfont(th, &st.font_mode, "display", s),
            f_info: gfont(th, &st.font_info, "mono", s),
            f_preview: gfont(th, &st.font_preview, "mono", s),
            f_input: gfont(th, &st.font_input, "sans", s),
            wave: st.wave.as_ref().map(|w| w.resolve(th)),
            cap_glyph: col(&st.caption_glyph),
            cap_hover: col(&st.caption_hover),
            cap_close: col(&st.caption_close),
            cap_w: st.caption_button_width * s,
            sidebar: gstops(th, &st.sidebar),
            side_w: st.sidebar_width * s,
            side_head: col(&st.sidebar_heading),
            meter: col(&st.meter),
            meter_track: col(&st.meter_track),
            meter_full: col(&st.meter_full),
            git: col(&st.git),
        }
    }

    /// Name color of an entry.
    pub fn name_color(&self, dir: bool, link: bool, ext: &str) -> Color {
        if link {
            return self.link;
        }
        if dir {
            return self.dir;
        }
        match kind_of(ext) {
            Kind::Exec => self.exec,
            Kind::Archive => self.archive,
            Kind::Media => self.media,
            Kind::Text => self.text,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn style_from_every_shipped_theme() {
        let st = FilesStyle::default();
        let th = Theme::builtin();
        let lk = Look::new(&st, &th, 1.5);
        assert_eq!(lk.row, 36.0);
        assert_eq!(lk.base.3, 1.0);
        assert_eq!(kind_of("7z"), Kind::Archive);
        assert_eq!(kind_of("rs"), Kind::Text);
        let mut bad = FilesStyle { row_height: f32::NAN, columns: [1.0, 0.0, -3.0], ..Default::default() };
        bad.sanitize();
        assert_eq!(bad.row_height, 24.0);
        assert_eq!(bad.columns, [1.0, 1.0, 0.0]);
    }
}
