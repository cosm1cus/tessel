//! The key cheatsheet (Alt+/): every binding of the current config on one screen, drawn
//! with the launcher's theme. Any key, a click or switching away closes it.

use windows::Win32::Foundation::*;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;
use windows::core::w;

use super::gfx::{self, Align, Gfx, Paint, RectF, Surface};
use super::launcher::style::{LauncherStyle, Look, draw_panel, paint};
use crate::cheatsheet::{Section, build};
use crate::config::Config;
use crate::ipc::State;
use crate::monitors::{self, MonitorInfo};
use crate::win;

pub struct Cheatsheet {
    hwnd: HWND,
    visible: bool,
    /// The window that was active before: it gets the focus back when a key closes the sheet.
    prev_fg: isize,
    fade: gfx::Fade,
}

unsafe extern "system" fn cheatsheet_proc(h: HWND, m: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if let Some(r) = super::cheatsheet_message(h, m, wp, lp) {
        return r;
    }
    unsafe { DefWindowProcW(h, m, wp, lp) }
}

/// One column of the sheet: its x, the width of its key column and its sections (y, index).
struct Column {
    x: f32,
    key_w: f32,
    sections: Vec<(f32, usize)>,
}

/// Where everything goes, in physical pixels.
struct Layout {
    w: f32,
    h: f32,
    title_h: f32,
    columns: Vec<Column>,
}

impl Cheatsheet {
    pub fn new() -> Option<Cheatsheet> {
        let hwnd = gfx::create_layered(w!("TesselCheatsheet"), "Tessel — keys", Some(cheatsheet_proc), true, false)?;
        Some(Cheatsheet { hwnd, visible: false, prev_fg: 0, fade: gfx::Fade::default() })
    }

    pub fn toggle(&mut self, g: &Gfx, cfg: &Config, st: &State) {
        if self.visible {
            self.hide(true);
        } else {
            self.show(g, cfg, st);
        }
    }

    fn show(&mut self, g: &Gfx, cfg: &Config, st: &State) {
        let all = monitors::enumerate();
        let focused = st.monitors.iter().find(|m| m.focused).map(|m| m.device.clone());
        let Some(mon) = focused.and_then(|d| all.iter().find(|m| m.device == d).cloned()).or_else(|| all.first().cloned()) else {
            return;
        };
        let sections = build(cfg);
        self.prev_fg = win::foreground();
        let (st, _) = LauncherStyle::current();
        self.fade.start(self.hwnd, st.fade_from, st.fade_step);
        if !self.render(g, &mon, &sections) {
            return;
        }
        self.visible = true;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetForegroundWindow(self.hwnd);
            let _ = SetFocus(Some(self.hwnd));
        }
        win::focus(win::val(self.hwnd));
    }

    /// `restore`: give the focus back to the window that was active before.
    pub fn hide(&mut self, restore: bool) {
        if !self.visible {
            return;
        }
        self.visible = false;
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        if restore && self.prev_fg != 0 && win::exists(self.prev_fg) {
            win::focus(self.prev_fg);
        }
    }

    fn layout(g: &Gfx, lk: &Look, mon: &MonitorInfo, sections: &[Section]) -> Layout {
        let px = |v: f32| lk.px(v);
        let row_h = g.measure("Ag", &lk.f_title).1.max(g.measure("Ag", &lk.f_sub).1) + px(8.0);
        let head_h = g.measure("Ag", &lk.f_tab).1 + px(12.0);
        let gap = px(16.0);
        let sec_h: Vec<f32> = sections.iter().map(|s| head_h + s.rows.len() as f32 * row_h).collect();
        let key_w: Vec<f32> = sections.iter().map(|s| s.rows.iter().map(|r| g.measure(&r.keys, &lk.f_sub).0).fold(0.0, f32::max)).collect();
        let what_w: Vec<f32> = sections
            .iter()
            .map(|s| s.rows.iter().map(|r| g.measure(&r.what, &lk.f_title).0).chain([g.measure(&s.title, &lk.f_tab).0]).fold(0.0, f32::max))
            .collect();
        let title_h = g.measure("Ag", &lk.f_query).1 + px(28.0);
        let foot_h = if lk.foot > 0.0 { px(lk.foot) } else { px(28.0) };
        let (pad, col_gap, key_gap) = (px(24.0), px(36.0), px(20.0));
        let total: f32 = sec_h.iter().sum::<f32>() + gap * sections.len().saturating_sub(1) as f32;
        let (max_w, max_h) = (mon.rect.w as f32 * 0.94, mon.rect.h as f32 * 0.86);
        let mut best: Option<Layout> = None;
        for n in 1..=sections.len().clamp(1, 5) {
            // fill the columns in order, starting a new one once the current reaches its share
            let target = total / n as f32;
            let mut cols: Vec<Vec<usize>> = vec![vec![]];
            let mut cur = 0.0;
            for (i, h) in sec_h.iter().enumerate() {
                if cur > 0.0 && cur + h / 2.0 > target && cols.len() < n {
                    cols.push(vec![]);
                    cur = 0.0;
                }
                cols.last_mut().unwrap().push(i);
                cur += h + gap;
            }
            let mut x = pad;
            let mut height: f32 = 0.0;
            let mut columns = vec![];
            for c in &cols {
                let kw = c.iter().map(|&i| key_w[i]).fold(0.0, f32::max) + key_gap;
                let ww = c.iter().map(|&i| what_w[i]).fold(0.0, f32::max);
                let mut y = 0.0;
                let mut placed = vec![];
                for &i in c {
                    placed.push((y, i));
                    y += sec_h[i] + gap;
                }
                height = height.max(y - gap);
                columns.push(Column { x, key_w: kw, sections: placed });
                x += kw + ww + col_gap;
            }
            let l = Layout { w: x - col_gap + pad, h: title_h + height + px(10.0) + foot_h, title_h, columns };
            let fits = l.w <= max_w && l.h <= max_h;
            let wide_enough = l.w >= l.h * 1.2 || n == sections.len().clamp(1, 5);
            if fits && wide_enough {
                return l;
            }
            if l.w <= max_w || best.is_none() {
                best = Some(l);
            }
        }
        best.expect("at least one layout")
    }

    /// Draw the sheet centered on the monitor; false if there is nothing to draw.
    fn render(&mut self, g: &Gfx, mon: &MonitorInfo, sections: &[Section]) -> bool {
        if sections.is_empty() {
            return false;
        }
        let (st, th) = LauncherStyle::current();
        let lk = Look::new(&st, &th, mon.dpi as f32 / 96.0);
        let px = |v: f32| lk.px(v);
        let l = Self::layout(g, &lk, mon, sections);
        let (w, h) = (l.w.min(mon.rect.w as f32).ceil() as i32, l.h.min(mon.rect.h as f32).ceil() as i32);
        let Some(surf) = Surface::new(g, w, h) else { return false };
        let x = mon.rect.x + (mon.rect.w - w) / 2;
        let y = mon.rect.y + (mon.rect.h - h) / 2;
        let row_h = g.measure("Ag", &lk.f_title).1.max(g.measure("Ag", &lk.f_sub).1) + px(8.0);
        let head_h = g.measure("Ag", &lk.f_tab).1 + px(12.0);
        let (wf, hf) = (w as f32, h as f32);
        let foot_h = if lk.foot > 0.0 { px(lk.foot) } else { px(28.0) };
        surf.present_alpha(g, self.hwnd, x, y, self.fade.alpha, |c| {
            draw_panel(c, &lk, RectF::new(0.0, 0.0, wf, hf));
            c.text("Keys", &lk.f_query, RectF::new(px(24.0), px(10.0), wf - px(48.0), l.title_h - px(18.0)), Paint::Solid(lk.text), Align::Left);
            c.fill(RectF::new(px(18.0), l.title_h - px(8.0), wf - px(36.0), px(1.0)), paint(&lk.head_line, false));
            let top = l.title_h;
            c.push_clip(RectF::new(0.0, top, wf, hf - top - foot_h));
            for col in &l.columns {
                let (cx, kw) = (&col.x, &col.key_w);
                for (sy, i) in &col.sections {
                    let s = &sections[*i];
                    let mut yy = top + sy;
                    c.text(&s.title, &lk.f_tab, RectF::new(*cx, yy, wf, head_h - px(4.0)), Paint::Solid(lk.accent), Align::Left);
                    c.fill(RectF::new(*cx, yy + head_h - px(5.0), px(28.0), px(2.0)), Paint::Solid(lk.accent.alpha(0.6)));
                    yy += head_h;
                    for r in &s.rows {
                        c.text(&r.keys, &lk.f_sub, RectF::new(*cx, yy, *kw, row_h), Paint::Solid(lk.text_sel), Align::Left);
                        c.text(&r.what, &lk.f_title, RectF::new(cx + kw, yy, wf, row_h), Paint::Solid(lk.dim), Align::Left);
                        yy += row_h;
                    }
                }
            }
            c.pop_clip();
            let hint = "any key closes · the keys come from [keys] in config.toml";
            c.text(hint, &lk.f_footer, RectF::new(px(24.0), hf - foot_h, wf - px(48.0), foot_h - px(4.0)), Paint::Solid(lk.hint), Align::Left);
        });
        true
    }

    pub fn on_message(&mut self, m: u32, wp: WPARAM, _lp: LPARAM) -> Option<LRESULT> {
        match m {
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = VIRTUAL_KEY(wp.0 as u16);
                // modifiers, and the core's vkE8 "menu mask" sent with every Tessel hotkey
                // (Alt+/ again must toggle the sheet, not close and reopen it)
                let modifier = matches!(
                    vk,
                    VK_SHIFT | VK_CONTROL | VK_MENU | VK_LSHIFT | VK_RSHIFT | VK_LCONTROL | VK_RCONTROL | VK_LMENU | VK_RMENU | VK_LWIN | VK_RWIN
                ) || vk.0 == 0xE8;
                if !modifier {
                    self.hide(true);
                }
                Some(LRESULT(0))
            }
            WM_KEYUP | WM_SYSKEYUP | WM_CHAR | WM_SYSCHAR => Some(LRESULT(0)),
            WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN => {
                self.hide(true);
                Some(LRESULT(0))
            }
            WM_ACTIVATE => {
                if (wp.0 & 0xffff) as u32 == WA_INACTIVE {
                    self.hide(false);
                }
                Some(LRESULT(0))
            }
            WM_TIMER if wp.0 == gfx::Fade::TIMER => {
                self.fade.tick(self.hwnd);
                Some(LRESULT(0))
            }
            _ => None,
        }
    }
}
