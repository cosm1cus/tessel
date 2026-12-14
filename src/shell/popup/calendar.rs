//! The clock's popup: a month with today marked, ISO week numbers, the wheel or ← → turn months.
//! The first day of the week comes from the Windows region settings.

use windows::Win32::Globalization::{GetLocaleInfoEx, LOCALE_IFIRSTDAYOFWEEK};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::core::PCWSTR;

use super::{Content, Ctx, Reply, Ui};
use crate::shell::gfx::{Align, RectF};
use crate::shell::modules::{self, Tm};

const PREV: u32 = 1;
const NEXT: u32 = 2;
const TODAY: u32 = 3;
const SETTINGS: u32 = 4;

/// Days since 1970-01-01 (proleptic Gregorian).
pub fn days_from_civil(y: i32, m: u32, d: u32) -> i64 {
    let y = if m <= 2 { y - 1 } else { y } as i64;
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m as i64 + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d as i64 - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// (year, month, day) of a day number from `days_from_civil`.
pub fn civil_from_days(z: i64) -> (i32, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let y = (yoe + era * 400) as i32 + if m <= 2 { 1 } else { 0 };
    (y, m, d)
}

/// 0 = Monday … 6 = Sunday.
pub fn weekday_mon0(days: i64) -> u32 {
    // 1970-01-01 was a Thursday
    (days + 3).rem_euclid(7) as u32
}

pub fn days_in_month(y: i32, m: u32) -> u32 {
    days_from_civil(if m == 12 { y + 1 } else { y }, if m == 12 { 1 } else { m + 1 }, 1) as u32
        - days_from_civil(y, m, 1) as u32
}

/// ISO 8601 week number.
pub fn iso_week(days: i64) -> u32 {
    let thursday = days - weekday_mon0(days) as i64 + 3;
    let (y, _, _) = civil_from_days(thursday);
    ((thursday - days_from_civil(y, 1, 1)) / 7 + 1) as u32
}

/// The first day of the week from the region settings: 0 = Monday … 6 = Sunday.
fn first_weekday() -> u32 {
    let mut buf = [0u16; 4];
    let n = unsafe { GetLocaleInfoEx(PCWSTR::null(), LOCALE_IFIRSTDAYOFWEEK, Some(&mut buf)) };
    if n >= 2 { (buf[0].wrapping_sub(b'0' as u16) as u32).min(6) } else { 0 }
}

pub struct Calendar {
    en: bool,
    /// The month shown.
    year: i32,
    month: u32,
    first: u32,
}

impl Calendar {
    pub fn new(lang: &str) -> Calendar {
        let t = Tm::now();
        Calendar { en: !lang.eq_ignore_ascii_case("uk"), year: t.year as i32, month: t.month as u32, first: first_weekday() }
    }

    fn turn(&mut self, by: i32) {
        let m = self.year * 12 + self.month as i32 - 1 + by;
        self.year = m.div_euclid(12);
        self.month = m.rem_euclid(12) as u32 + 1;
    }

    fn today(&mut self) {
        let t = Tm::now();
        (self.year, self.month) = (t.year as i32, t.month as u32);
    }

    fn day_name(&self, mon0: u32) -> String {
        // the tables start on Sunday
        let i = ((mon0 + 1) % 7) as usize;
        let s = if self.en { modules::DAYS_EN[i] } else { modules::DAYS_UK[i] };
        let mut c = s.chars();
        let first: String = c.next().into_iter().collect();
        first + &c.next().map(|c| c.to_lowercase().to_string()).unwrap_or_default()
    }

    fn month_name(&self, m: u32) -> &'static str {
        let i = (m.clamp(1, 12) - 1) as usize;
        if self.en { modules::MONTHS_EN_LONG[i] } else { modules::MONTHS_UK_LONG[i] }
    }
}

impl Content for Calendar {
    fn width(&self) -> f32 {
        316.0
    }

    fn draw(&mut self, ui: &mut Ui, _ctx: &Ctx) {
        let t = Tm::now();
        let wd = ((t.wday as usize) + 6) % 7;
        let today_name = if self.en { modules::DAYS_EN_LONG[(wd + 1) % 7] } else { modules::DAYS_UK_LONG[(wd + 1) % 7] };
        let mo = (t.month.clamp(1, 12) - 1) as usize;
        let date = if self.en {
            format!("{today_name}, {} {}", t.day, modules::MONTHS_EN_LONG[mo])
        } else {
            let mut ch = today_name.chars();
            let s: String = ch.next().map(|c| c.to_uppercase().collect::<String>() + ch.as_str()).unwrap_or_default();
            format!("{s}, {} {}", t.day, modules::MONTHS_UK_GEN[mo])
        };
        ui.title(&date, Some((SETTINGS, if self.en { "Settings" } else { "Налаштування" })));

        // ‹ December 2026 ›
        let hf = Ui::sized(&ui.lk.f_title, 1.1);
        let h = ui.g.measure("Ag", &hf).1 + ui.px(10.0);
        let (x, y, w) = (ui.x, ui.y, ui.w);
        let head = format!("{} {}", self.month_name(self.month), self.year);
        let shown_today = self.year == t.year as i32 && self.month == t.month as u32;
        ui.text_at(&head, &hf, RectF::new(x, y, w, h), ui.lk.text, Align::Center);
        let aw = h * 1.2;
        for (id, glyph, ax) in [(PREV, "‹", x), (NEXT, "›", x + w - aw)] {
            let r = RectF::new(ax, y, aw, h);
            if ui.hovered(r) {
                let sel = ui.lk.selection.first().map(|s| s.1).unwrap_or(ui.lk.sep);
                ui.fill(r, ui.px(4.0), sel);
            }
            let col = if ui.hovered(r) { ui.lk.accent } else { ui.lk.dim };
            ui.text_at(glyph, &Ui::sized(&hf, 1.3), r, col, Align::Center);
            ui.hits.push((r, id));
        }
        ui.y += h + ui.px(6.0);

        // the grid: a week-number column, then seven days
        let cols = 8.0;
        let cw = w / cols;
        let ch = cw * 0.86;
        let small = ui.lk.f_footer;
        let day_f = ui.lk.f_sub;
        let gy = ui.y;
        ui.text_at(if self.en { "wk" } else { "тж" }, &small, RectF::new(x, gy, cw, ch), ui.lk.hint, Align::Center);
        for c in 0..7u32 {
            let mon0 = (self.first + c) % 7;
            let col = if mon0 >= 5 { ui.lk.accent.alpha(0.8) } else { ui.lk.dim };
            let r = RectF::new(x + cw * (c + 1) as f32, gy, cw, ch);
            ui.text_at(&self.day_name(mon0), &small, r, col, Align::Center);
        }
        let start = days_from_civil(self.year, self.month, 1);
        let lead = (weekday_mon0(start) + 7 - self.first) % 7;
        let first_cell = start - lead as i64;
        let today = days_from_civil(t.year as i32, t.month as u32, t.day as u32);
        let weeks = (lead + days_in_month(self.year, self.month)).div_ceil(7);
        for row in 0..weeks {
            let ry = gy + ch * (row + 1) as f32;
            let week_start = first_cell + row as i64 * 7;
            // the week number of the row's Thursday-holding week (its Monday's week)
            let monday = week_start + ((7 - weekday_mon0(week_start)) % 7) as i64;
            ui.text_at(&iso_week(monday).to_string(), &small, RectF::new(x, ry, cw, ch), ui.lk.hint, Align::Center);
            for c in 0..7 {
                let d = week_start + c;
                let (_, m, day) = civil_from_days(d);
                let r = RectF::new(x + cw * (c + 1) as f32, ry, cw, ch);
                let ours = m == self.month;
                if d == today {
                    let rr = ch.min(cw) * 0.42;
                    if let Some(cv) = ui.c.as_mut() {
                        cv.ellipse(r.x + r.w / 2.0, r.y + r.h / 2.0, rr, ui.col.today);
                    }
                }
                let col = if d == today {
                    ui.col.today_text
                } else if !ours {
                    ui.lk.hint.alpha(0.6)
                } else if weekday_mon0(d) >= 5 {
                    ui.lk.accent.alpha(0.85)
                } else {
                    ui.lk.text
                };
                ui.text_at(&day.to_string(), &day_f, r, col, Align::Center);
            }
        }
        ui.y = gy + ch * (weeks + 1) as f32 + ui.px(6.0);
        if !shown_today {
            ui.buttons(&[(TODAY, if self.en { "Back to today" } else { "До сьогодні" })]);
        } else {
            ui.note(if self.en { "wheel or ← → turns the months" } else { "колесо або ← → гортають місяці" });
        }
    }

    fn click(&mut self, id: u32, _ctx: &mut Ctx) -> Reply {
        match id {
            PREV => self.turn(-1),
            NEXT => self.turn(1),
            TODAY => self.today(),
            SETTINGS => {
                super::open("ms-settings:dateandtime");
                return Reply::Close;
            }
            _ => return Reply::None,
        }
        Reply::Redraw
    }

    fn wheel(&mut self, _id: Option<u32>, up: bool, _ctx: &mut Ctx) -> bool {
        self.turn(if up { -1 } else { 1 });
        true
    }

    fn key(&mut self, vk: VIRTUAL_KEY, _ctx: &mut Ctx) -> bool {
        match vk {
            VK_LEFT | VK_PRIOR | VK_UP => self.turn(-1),
            VK_RIGHT | VK_NEXT | VK_DOWN => self.turn(1),
            VK_HOME | VK_T => self.today(),
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_round_trip() {
        for (y, m, d) in [(1970, 1, 1), (2000, 2, 29), (2024, 12, 31), (2026, 12, 14), (1999, 3, 1)] {
            assert_eq!(civil_from_days(days_from_civil(y, m, d)), (y, m, d));
        }
        assert_eq!(weekday_mon0(days_from_civil(2026, 12, 14)), 0, "14 Dec 2026 is a Monday");
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 12), 31);
    }

    #[test]
    fn iso_weeks() {
        assert_eq!(iso_week(days_from_civil(2026, 12, 14)), 51);
        assert_eq!(iso_week(days_from_civil(2021, 1, 3)), 53, "the Sunday belongs to 2020's week 53");
        assert_eq!(iso_week(days_from_civil(2024, 12, 30)), 1, "the Monday belongs to 2025's week 1");
        assert_eq!(iso_week(days_from_civil(2026, 1, 1)), 1);
    }

    #[test]
    fn months_turn_over_years() {
        let mut c = Calendar { en: true, year: 2026, month: 12, first: 0 };
        c.turn(1);
        assert_eq!((c.year, c.month), (2027, 1));
        c.turn(-13);
        assert_eq!((c.year, c.month), (2025, 12));
    }
}
