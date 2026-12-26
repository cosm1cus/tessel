//! The notifications popup: Windows' notification center in the Tessel theme. Notifications are
//! grouped by app, newest first; a click opens the app (and dismisses the notification), the ✕
//! dismisses one, "Clear all" every one. The buttons inside a notification ("Reply", "Mark as read")
//! belong to Windows' own center (right click on the module): an app cannot press them.

use windows::Win32::UI::WindowsAndMessaging::*;

use super::super::gfx::{Align, Paint, RectF};
use super::super::icons::{self, Icons};
use super::super::launcher::style::paint;
use super::super::modules::{self, Note, Notes, notify};
use super::{Content, Ctx, Reply, Ui};

const CLEAR_ALL: u32 = 1;
const SETTINGS: u32 = 2;
const PRIVACY: u32 = 3;
/// + index in the list: the card (opens the app).
const OPEN: u32 = 1000;
/// + index: its ✕.
const DISMISS: u32 = 3000;
/// + group index: the ✕ of an app's group.
const CLEAR_APP: u32 = 5000;
/// Lines of a notification's text at most.
const BODY_LINES: usize = 3;

pub struct Notifications {
    notes: Notes,
    icons: Icons,
    scroll: f32,
    /// The height of everything (from the measuring pass).
    full: f32,
}

impl Notifications {
    #[allow(clippy::new_without_default)] // opening it marks notifications as seen: not a plain default
    pub fn new() -> Self {
        // what arrived since the last look keeps its mark while the popup is open
        let notes = modules::store().notes;
        notify::mark_seen();
        // the list is read only now: in the background the bar knows just the count
        notify::set_open(true);
        Notifications { notes, icons: Icons::default(), scroll: 0.0, full: 0.0 }
    }

    /// Apps in the order of their newest notification, with the indices of theirs.
    fn groups(&self) -> Vec<(String, String, Vec<usize>)> {
        let mut out: Vec<(String, String, Vec<usize>)> = vec![];
        for (i, n) in self.notes.list.iter().enumerate() {
            match out.iter_mut().find(|g| g.1 == n.aumid && g.0 == n.app) {
                Some(g) => g.2.push(i),
                None => out.push((n.app.clone(), n.aumid.clone(), vec![i])),
            }
        }
        out
    }

    fn dismiss(&mut self, ids: Vec<u32>) {
        self.notes.list.retain(|n| !ids.contains(&n.id));
        notify::dismiss(ids);
    }
}

impl Drop for Notifications {
    fn drop(&mut self) {
        notify::set_open(false);
    }
}

/// "now", "5 min", "3 h", "yesterday", "4 d".
pub fn ago(then: i64, now: i64) -> String {
    let s = (now - then).max(0) / 10_000_000;
    match s {
        0..60 => "now".into(),
        60..3600 => format!("{} min", s / 60),
        3600..86400 => format!("{} h", s / 3600),
        86400..172800 => "yesterday".into(),
        _ => format!("{} d", s / 86400),
    }
}

/// Words into at most `max` lines of `w` pixels (the last line keeps the rest, cut with "…" when drawn).
fn wrap(ui: &Ui, text: &str, f: &super::super::gfx::Font, w: f32, max: usize) -> Vec<String> {
    let mut lines: Vec<String> = vec![];
    let paras: Vec<&str> = text.lines().map(str::trim).filter(|l| !l.is_empty()).collect();
    for (pi, para) in paras.iter().enumerate() {
        let mut cur = String::new();
        let words: Vec<&str> = para.split_whitespace().collect();
        for (wi, word) in words.iter().enumerate() {
            let next = if cur.is_empty() { word.to_string() } else { format!("{cur} {word}") };
            if cur.is_empty() || ui.text_w(&next, f) <= w {
                cur = next;
                continue;
            }
            lines.push(std::mem::take(&mut cur));
            if lines.len() == max - 1 {
                // the last line: the rest of this paragraph and the next ones
                let mut rest = words[wi..].join(" ");
                for p in &paras[pi + 1..] {
                    rest.push(' ');
                    rest.push_str(p);
                }
                lines.push(rest);
                return lines;
            }
            cur = word.to_string();
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        if lines.len() >= max {
            if pi + 1 < paras.len()
                && let Some(l) = lines.last_mut()
            {
                l.push_str(" …");
            }
            lines.truncate(max);
            return lines;
        }
    }
    lines
}

/// Bring up the app a notification came from: its window if one is open, else start it.
fn open_app(aumid: &str) {
    if aumid.is_empty() {
        return;
    }
    let found = crate::win::top_level_windows().into_iter().find(|&id| {
        let h = crate::win::hwnd(id);
        let visible = unsafe { IsWindowVisible(h).as_bool() };
        let owned = unsafe { GetWindow(h, GW_OWNER) }.is_ok_and(|o| !o.is_invalid());
        if !visible || owned || unsafe { GetWindowTextLengthW(h) } == 0 {
            return false;
        }
        let exe = icons::process_path(id).unwrap_or_default().to_lowercase();
        super::super::dock::app_matches(aumid, icons::app_id(id).as_deref(), &exe)
    });
    match found {
        Some(h) => super::super::command(&format!("focus-window {h:#x}"), None),
        None => super::super::run_file(&format!("shell:AppsFolder\\{aumid}"), "", false),
    }
}

impl Content for Notifications {
    fn width(&self) -> f32 {
        380.0
    }

    fn draw(&mut self, ui: &mut Ui, _ctx: &Ctx) {
        let measuring = ui.c.is_none();
        let top = ui.y;
        if !measuring {
            let max = (self.full - ui.view_h).max(0.0);
            self.scroll = self.scroll.clamp(0.0, max);
            ui.y -= self.scroll;
        }
        let has = !self.notes.list.is_empty();
        ui.title("Notifications", has.then_some((CLEAR_ALL, "Clear all")));
        if self.notes.allowed == Some(false) {
            ui.note("Windows does not let Tessel read notifications.");
            ui.note("Allow it in Settings → Privacy → Notifications.");
            ui.gap(6.0);
            ui.buttons(&[(PRIVACY, "Open privacy settings")]);
        } else if !has {
            let f = Ui::sized(&ui.lk.f_title, 1.0);
            let h = ui.px(70.0);
            let r = RectF::new(ui.x, ui.y, ui.w, h);
            let col = ui.lk.hint;
            let reading = !self.notes.current && self.notes.count != Some(0);
            ui.text_at(if reading { "Reading…" } else { "No notifications" }, &f, r, col, Align::Center);
            ui.y += h;
        }
        let now = notify::now_ticks();
        let (tf, bf, sf, hf) = (ui.lk.f_title, ui.lk.f_sub, ui.lk.f_footer, ui.lk.f_tab);
        let line = |f: &super::super::gfx::Font| ui.g.measure("Ag", f).1;
        let (th, bh, hh) = (line(&tf), line(&bf), line(&hf));
        let groups = self.groups();
        for (gi, (app, aumid, idx)) in groups.iter().enumerate() {
            // the app: icon, name, ✕ for all of its notifications
            let icon = ui.px(16.0);
            let row = hh + ui.px(8.0);
            let (x, y, w) = (ui.x, ui.y, ui.w);
            let src = (!aumid.is_empty()).then(|| self.icons.for_path(ui.g, &format!("shell:AppsFolder\\{aumid}"), icon.round() as i32)).flatten();
            let mut tx = x;
            if let Some(src) = &src
                && let Some(c) = ui.c.as_mut()
            {
                c.image(src, RectF::new(x, y + (row - icon) / 2.0, icon, icon), 1.0);
                tx += icon + ui.px(8.0);
            }
            let xw = ui.px(22.0);
            let xr = RectF::new(x + w - xw, y, xw, row);
            let col = ui.lk.accent;
            ui.text_at(app, &hf, RectF::new(tx, y, w - (tx - x) - xw, row), col, Align::Left);
            let xc = if ui.hovered(xr) { ui.lk.text_sel } else { ui.lk.hint };
            ui.text_at("✕", &sf, xr, xc, Align::Center);
            ui.hits.push((xr, CLEAR_APP + gi as u32));
            ui.y += row + ui.px(2.0);
            for &i in idx {
                let n: &Note = &self.notes.list[i];
                let pad = ui.px(10.0);
                let inner = ui.w - 2.0 * pad;
                let time = ago(n.time, now);
                let tw = ui.text_w(&time, &sf) + ui.px(8.0);
                let body = if n.body.is_empty() { vec![] } else { wrap(ui, &n.body, &bf, inner, BODY_LINES) };
                let title = if n.title.is_empty() { n.app.clone() } else { n.title.clone() };
                let h = pad * 2.0 + th + body.len() as f32 * (bh + ui.px(1.0)) + if body.is_empty() { 0.0 } else { ui.px(3.0) };
                let card = RectF::new(ui.x, ui.y, ui.w, h);
                let hov = ui.hovered(card);
                let new = n.time > self.notes.seen;
                if let Some(c) = ui.c.as_mut() {
                    let fillc = if hov { paint(&ui.lk.selection, false) } else { Paint::Solid(ui.lk.sep.alpha(0.35)) };
                    c.fill_round(card, ui.lk.px(6.0), fillc);
                    if new {
                        let bar = RectF::new(card.x, card.y + ui.lk.px(6.0), ui.lk.px(2.5), card.h - ui.lk.px(12.0));
                        c.fill_round(bar, ui.lk.px(1.25), Paint::Solid(ui.lk.accent));
                    }
                }
                ui.hits.push((card, OPEN + i as u32));
                let (cx, mut cy) = (ui.x + pad, ui.y + pad);
                let tcol = if hov { ui.lk.text_sel } else { ui.lk.text };
                ui.text_at(&title, &tf, RectF::new(cx, cy, inner - tw, th), tcol, Align::Left);
                // the time, or the ✕ under the mouse
                let xr = RectF::new(cx + inner - tw, cy - ui.px(2.0), tw + ui.px(4.0), th + ui.px(4.0));
                if hov {
                    let xc = if ui.hovered(xr) { ui.lk.accent } else { ui.lk.dim };
                    ui.text_at("✕", &sf, xr, xc, Align::Right);
                    ui.hits.push((xr, DISMISS + i as u32));
                } else {
                    let hc = ui.lk.hint;
                    ui.text_at(&time, &sf, RectF::new(cx + inner - tw, cy, tw, th), hc, Align::Right);
                }
                cy += th + ui.px(3.0);
                let bc = ui.lk.dim;
                for l in &body {
                    ui.text_at(l, &bf, RectF::new(cx, cy, inner, bh), bc, Align::Left);
                    cy += bh + ui.px(1.0);
                }
                ui.y += h + ui.px(6.0);
            }
            ui.gap(6.0);
        }
        ui.sep();
        ui.buttons(&[(SETTINGS, "Notification settings")]);
        if measuring {
            // the window's height before it is limited to the screen (the top margin = the bottom one)
            self.full = ui.y + top;
        }
    }

    fn click(&mut self, id: u32, _ctx: &mut Ctx) -> Reply {
        match id {
            CLEAR_ALL => {
                let ids = self.notes.list.iter().map(|n| n.id).collect();
                self.dismiss(ids);
                Reply::Redraw
            }
            SETTINGS => {
                super::open("ms-settings:notifications");
                Reply::Close
            }
            PRIVACY => {
                super::open("ms-settings:privacy-notifications");
                Reply::Close
            }
            id if id >= CLEAR_APP => {
                let groups = self.groups();
                let Some((_, _, idx)) = groups.get((id - CLEAR_APP) as usize) else { return Reply::None };
                let ids = idx.iter().map(|&i| self.notes.list[i].id).collect();
                self.dismiss(ids);
                Reply::Redraw
            }
            id if id >= DISMISS => {
                let Some(n) = self.notes.list.get((id - DISMISS) as usize) else { return Reply::None };
                let ids = vec![n.id];
                self.dismiss(ids);
                Reply::Redraw
            }
            id if id >= OPEN => {
                let Some(n) = self.notes.list.get((id - OPEN) as usize).cloned() else { return Reply::None };
                self.dismiss(vec![n.id]);
                open_app(&n.aumid);
                Reply::Close
            }
            _ => Reply::None,
        }
    }

    fn wheel(&mut self, _id: Option<u32>, up: bool, _ctx: &mut Ctx) -> bool {
        self.scroll += if up { -60.0 } else { 60.0 };
        self.scroll = self.scroll.max(0.0);
        true
    }

    fn tick(&mut self, _ctx: &mut Ctx) {
        let fresh = modules::store().notes;
        if fresh.list != self.notes.list || fresh.allowed != self.notes.allowed || fresh.current != self.notes.current {
            let seen = self.notes.seen;
            self.notes = Notes { seen, ..fresh };
            notify::mark_seen();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times() {
        let s = 10_000_000i64;
        assert_eq!(ago(0, 30 * s), "now");
        assert_eq!(ago(0, 125 * s), "2 min");
        assert_eq!(ago(0, 7300 * s), "2 h");
        assert_eq!(ago(0, 90000 * s), "yesterday");
        assert_eq!(ago(0, 4 * 86400 * s), "4 d");
        assert_eq!(ago(10 * s, 0), "now");
    }
}
