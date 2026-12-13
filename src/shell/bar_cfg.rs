//! Налаштування бару: `[bar]` у config.toml (модулі, розкладка, монітори) і стиль бару
//! (секція `[bar]` теми + `[style.bar]` з конфігу).
//!
//! `[bar]` розбирається поблажливо: зламаний модуль чи поле — попередження в лозі і типове
//! значення саме для нього, решта конфігу живе далі.

use std::collections::HashMap;
use std::sync::Arc;

use serde::{Deserialize, Deserializer};

use crate::monitors::MonitorInfo;
use crate::theme::{ColorRef, Fill, FontSpec};

/// Типова розкладка (як було до модулів).
pub const LEFT: &[&str] = &["logo", "workspaces", "scratchpad"];
pub const CENTER: &[&str] = &["title"];
pub const RIGHT: &[&str] = &["tray", "cpu", "mem", "battery", "net", "volume", "kbd", "clock", "barcode"];

/// Бар оболонки (tessel-shell).
#[derive(Debug, Clone)]
pub struct BarCfg {
    pub enabled: bool,
    /// Іконки трею в барі.
    pub tray: bool,
    /// Скільки іконок трею показувати, решта — під «⌃».
    pub tray_max: usize,
    /// На яких моніторах бар: порожньо — на всіх; інакше "primary", "2", "DISPLAY2"…
    pub monitors: Vec<String>,
    pub left: Vec<String>,
    pub center: Vec<String>,
    pub right: Vec<String>,
    /// Перевизначення для окремих моніторів (у порядку з конфігу).
    pub monitor: Vec<MonitorLayout>,
    /// `[bar.module.<назва>]`.
    pub module: HashMap<String, Arc<ModCfg>>,
    /// Що не розібралось (Config::parse додає до своїх попереджень).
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

/// `[bar.monitor."2"]` або `[[bar.monitor]] match = "DISPLAY2"`.
#[derive(Debug, Clone, Default)]
pub struct MonitorLayout {
    /// "primary", "secondary", номер (1…), ім'я пристрою ("DISPLAY2") або "all".
    pub matches: String,
    pub enabled: Option<bool>,
    pub left: Option<Vec<String>>,
    pub center: Option<Vec<String>>,
    pub right: Option<Vec<String>>,
}

/// Модулі для одного бару.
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
            warn.push(format!("[{ctx}] {key}: {} — беру типове", e.to_string().trim()));
            None
        }
    }
}

fn names(t: &toml::Table, key: &str, ctx: &str, warn: &mut Vec<String>) -> Option<Vec<String>> {
    get::<Vec<String>>(t, key, ctx, warn)
}

/// Лишити в таблиці лише ключі, що розбираються в `T` (кожен зламаний — попередження,
/// поле береться типове). Ключі як у waybar (`on-click`) читаються як `on_click`.
/// `state` / `module` — таблиці виглядів: чистяться по одному, щоб помилка в одному стані
/// не губила решту. `ignored(x)` — ключ нічого не змінив, тобто невідомий (одруківка).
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
                warn.push(format!("[{ctx}]: невідомий ключ «{raw}» — пропускаю"))
            }
            Ok(_) => {
                good.insert(k, v);
            }
            Err(e) => warn.push(format!("[{ctx}] {raw}: {} — беру типове", e.to_string().trim())),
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
            Some(_) => w.push("[bar] monitors: потрібно \"all\", \"primary\" або список моніторів".into()),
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
                        _ => w.push(format!("[bar.monitor] «{k}»: очікую таблицю")),
                    }
                }
            }
            Some(toml::Value::Array(a)) => {
                for v in a {
                    match v {
                        toml::Value::Table(mt) => c.monitor.push(mon(String::new(), mt, &mut w)),
                        _ => w.push("[[bar.monitor]]: очікую таблицю".into()),
                    }
                }
            }
            Some(_) => w.push("[bar] monitor: очікую таблицю моніторів".into()),
            None => {}
        }
        match t.get("module") {
            Some(toml::Value::Table(m)) => {
                for (k, v) in m {
                    let toml::Value::Table(mt) = v else {
                        w.push(format!("[bar.module.\"{k}\"]: очікую таблицю — модуль із типовими налаштуваннями"));
                        continue;
                    };
                    let good = clean::<ModCfg>(mt, &format!("bar.module.\"{k}\""), &mut w, |m| *m == ModCfg::default());
                    match toml::Value::Table(good).try_into::<ModCfg>() {
                        Ok(mc) => {
                            c.module.insert(k.clone(), Arc::new(mc));
                        }
                        Err(e) => w.push(format!(
                            "[bar.module.\"{k}\"]: {} — модуль із типовими налаштуваннями",
                            e.to_string().trim()
                        )),
                    }
                }
            }
            Some(_) => w.push("[bar] module: очікую таблицю модулів".into()),
            None => {}
        }
        for k in t.keys() {
            if !["enabled", "tray", "tray_max", "monitors", "left", "center", "right", "monitor", "module"]
                .contains(&k.as_str())
            {
                w.push(format!("[bar]: невідомий ключ «{k}» (стиль бару — у [style.bar])"));
            }
        }
        c.warnings = w;
        c
    }

    /// Розкладка для монітора або None — бару на ньому немає.
    pub fn layout_for(&self, mon: &MonitorInfo) -> Option<Layout> {
        let all = crate::monitors::enumerate();
        let index = all.iter().position(|m| m.device == mon.device).map(|i| i + 1).unwrap_or(0);
        self.layout_at(mon, index)
    }

    /// Те саме з відомим номером монітора (1…, порядок `monitors::enumerate`).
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

    /// Налаштування модуля з конфігу (може не бути).
    pub fn module_cfg(&self, name: &str) -> Option<Arc<ModCfg>> {
        self.module.get(name).cloned()
    }

    /// Усі назви модулів, що десь показуються.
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

/// Чи підходить монітор під шаблон ("primary", "2", "DISPLAY2", "all").
pub fn monitor_matches(pat: &str, mon: &MonitorInfo, index: usize) -> bool {
    let p = pat.trim();
    let strip = |s: &str| s.trim_start_matches(r"\\.\").to_string();
    match p.to_ascii_lowercase().as_str() {
        "" | "all" | "*" => true,
        "primary" => mon.primary,
        "secondary" => !mon.primary,
        n if n.parse::<usize>().is_ok() => n.parse::<usize>().ok() == Some(index),
        _ => strip(p).eq_ignore_ascii_case(&strip(&mon.device)),
    }
}

/// Одне число або пара `[ліво, право]`.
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

/// Відступи як у CSS: 1, 2 або 4 числа (верх, право, низ, ліво).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Edges {
    One(f32),
    Many(Vec<f32>),
}

impl Edges {
    /// (верх, право, низ, ліво)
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

/// Вигляд модуля (або його стану). Усі поля необов'язкові: накладаються шарами
/// (типове для типу модуля → тема → конфіг → стани).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Look {
    /// Рядок з `{заповнювачами}`; для годинника — strftime ("%H:%M").
    pub format: Option<String>,
    /// Підпис перед значенням ("CPU").
    pub label: Option<String>,
    /// Іконка: гліф ("\uE774"), назва ("wifi"), "U+E774" або шлях до PNG.
    pub icon: Option<String>,
    /// Пріоритет, коли бракує місця (менше — важливіше; лише правий бік).
    pub priority: Option<u8>,
    /// Сховати модуль (корисно в станах: `state.paused.hidden = true`).
    pub hidden: Option<bool>,
    /// Колір значення.
    pub color: Option<ColorRef>,
    /// Другий колір (логотип: низ ромба).
    pub color2: Option<ColorRef>,
    /// Заливка тексту градієнтом ("grad:chrome"); інакше — `color`.
    pub fill: Option<Fill>,
    pub label_color: Option<ColorRef>,
    pub icon_color: Option<ColorRef>,
    /// Тло модуля.
    pub bg: Option<Fill>,
    /// Тло під мишею.
    pub hover: Option<ColorRef>,
    /// Лінії: бічні в заголовку, роздільник, обведення логотипа.
    pub border: Option<ColorRef>,
    /// HUD-кутики навколо модуля.
    pub brackets: Option<ColorRef>,
    pub brackets_size: Option<f32>,
    /// Внутрішній ромб логотипа.
    pub inner: Option<ColorRef>,
    /// Крапка під непорожнім воркспейсом.
    pub dot: Option<ColorRef>,
    pub dot_alpha: Option<f32>,
    /// Шкала (cpu, mem…): заливка, доріжка, розмір.
    pub meter_fill: Option<Fill>,
    pub meter_track: Option<ColorRef>,
    pub meter_width: Option<f32>,
    pub meter_height: Option<f32>,
    pub font: Option<FontSpec>,
    pub label_font: Option<FontSpec>,
    pub icon_font: Option<FontSpec>,
    /// Внутрішні відступи: число або [ліво, право].
    pub padding: Option<Pair>,
    /// Відстань до сусідів: число або [ліво, право].
    pub margin: Option<Pair>,
    /// Відступ від верху і низу панелі.
    pub inset: Option<f32>,
    /// Зсув тексту по вертикалі.
    pub offset_y: Option<f32>,
    pub min_width: Option<f32>,
    /// Найбільша ширина (px); для заголовка ≤ 1 — частка ширини панелі.
    pub max_width: Option<f32>,
    pub icon_size: Option<f32>,
    /// Проміжок між елементами всередині (воркспейси, трей).
    pub spacing: Option<f32>,
    /// М'яке світіння за модулем / клітинкою (як підсвітка вибраної іконки на PSP).
    pub glow: Option<ColorRef>,
    /// Розмір світіння відносно блоку (1 — по його межах).
    pub glow_size: Option<f32>,
    /// Вигляд у станах: `[bar.module.cpu.state.critical]`.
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
    /// Накласти `top` поверх (задані поля `top` перемагають; шрифти — по полях).
    pub fn over(&mut self, top: &Look) {
        over!(self, top; format, label, icon, priority, hidden, color, color2, fill, label_color, icon_color, bg, hover,
            border, brackets, brackets_size, inner, dot, dot_alpha, meter_fill, meter_track, meter_width, meter_height,
            padding, margin, inset, offset_y, min_width, max_width, icon_size, spacing, glow, glow_size);
        font_over(&mut self.font, &top.font);
        font_over(&mut self.label_font, &top.label_font);
        font_over(&mut self.icon_font, &top.icon_font);
        for (k, v) in &top.state {
            self.state.entry(k.clone()).or_default().over(v);
        }
    }

    /// Вигляд з урахуванням станів (у порядку класів: пізніші перемагають), без вкладених станів.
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

/// `[bar.module.<назва>]`: поведінка модуля + його вигляд (поля `Look` прямо тут).
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct ModCfg {
    /// Тип, якщо назва інша ("clock#utc" і так годинник; "my-clock" з type = "clock").
    #[serde(rename = "type")]
    pub kind: Option<String>,
    /// Підказка (з заповнювачами) — показується в центрі бару під мишею.
    pub tooltip: Option<String>,
    /// Секунди між оновленнями (скрипти, диск, GPU, медіа).
    pub interval: Option<f32>,
    pub on_click: Option<String>,
    pub on_right_click: Option<String>,
    pub on_middle_click: Option<String>,
    pub on_scroll_up: Option<String>,
    pub on_scroll_down: Option<String>,
    /// Пороги станів: { warning = 70, critical = 90 } (для батареї — «не більше»).
    pub states: Option<HashMap<String, f32>>,
    /// Показувати шкалу (відсоток).
    pub meter: Option<bool>,
    /// Ховати на моніторах, вужчих за це (px при 100%).
    pub min_monitor_width: Option<f32>,
    // годинник
    pub format_date: Option<String>,
    /// Мова назв днів і місяців: "uk" або "en".
    pub lang: Option<String>,
    // воркспейси
    pub names: Option<HashMap<String, String>>,
    pub icons: Option<HashMap<String, String>>,
    pub show_empty: Option<bool>,
    /// Іконки за рівнем (гучність, батарея…): від найменшого до найбільшого.
    pub format_icons: Option<Vec<String>>,
    /// Крок гучності колесом, %.
    pub step: Option<i32>,
    // диск / GPU
    pub path: Option<String>,
    pub device: Option<u32>,
    // медіа
    pub hide_paused: Option<bool>,
    // власні модулі (custom/<назва>)
    pub exec: Option<String>,
    /// "interval" (типово) або "stream".
    pub mode: Option<String>,
    /// "text" (типово) або "json".
    #[serde(rename = "return")]
    pub output: Option<String>,
    /// Найдовший запуск скрипта, с.
    pub timeout: Option<f32>,
    /// Найдовша пауза між перезапусками stream-скрипта, с.
    pub restart_max: Option<f32>,
    #[serde(flatten)]
    pub look: Look,
}

impl ModCfg {
    /// Накласти `top` поверх.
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

/// Стиль бару: секція `[bar]` теми + `[style.bar]` з конфігу.
/// Типові значення — поточний вигляд піксель у піксель.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BarStyle {
    /// "top" або "bottom".
    pub position: String,
    /// Висота панелі, px при 100%.
    pub height: f32,
    /// Відступи панелі від країв смуги (верх, право, низ, ліво); смуга = висота + верх + низ.
    pub margin: Edges,
    /// Резервувати місце (AppBar), щоб вікна не залазили під бар.
    pub exclusive: bool,
    pub background: Fill,
    pub border: ColorRef,
    pub border_width: f32,
    /// Зрізані кути (лівий верхній і правий нижній); 0 — без зрізів.
    pub cut: f32,
    /// Заокруглення (якщо > 0 — замість зрізів).
    pub radius: f32,
    /// Світлова лінія вздовж краю панелі.
    pub accent: Fill,
    pub accent_height: f32,
    /// Звідки починається лінія (частка ширини).
    pub accent_start: f32,
    pub accent_alpha: f32,
    /// Яскравість лінії на моніторі без фокусу.
    pub accent_alpha_unfocused: f32,
    /// "bottom", "top" або "none".
    pub accent_edge: String,
    /// Відступи всередині панелі: [ліво, право].
    pub padding: Pair,
    /// Проміжок між лівою групою і центром.
    pub section_gap: f32,
    /// Найменша відстань від центру до бічних груп.
    pub center_gap: f32,
    /// Скільки місця лишати заголовку, коли модулям справа тісно (широкий / вузький монітор).
    pub title_space: f32,
    pub title_space_narrow: f32,
    /// Монітор «широкий» від цієї ширини (px при 100%).
    pub wide: f32,
    /// Заголовок вужчий за це — не показується.
    pub title_min: f32,
    /// Тло модуля під мишею (типове для всіх).
    pub hover: ColorRef,
    /// Вигляд модулів за назвою або типом: `[bar.module.cpu]`.
    pub module: HashMap<String, Look>,
    /// Спільний вигляд станів для всіх модулів: `[bar.state.critical]`.
    pub state: HashMap<String, Look>,
    /// XMB-хвиля на тлі панелі: `wave = { count = 2, color = "accent@0.1" }`.
    pub wave: Option<crate::shell::ornament::Wave>,
    /// Рамка з ромбами всередині панелі: `frame = { corner = 3 }`.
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
    /// Стиль бару з теми (секція `[bar]` уже з накладеним `[style.bar]`). Поблажливо:
    /// зламане поле — попередження в лозі (один раз) і типове значення саме для нього.
    pub fn of(t: &crate::theme::Theme) -> BarStyle {
        let (s, w) = BarStyle::parse(t.sections.get("bar"));
        static SEEN: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        let mut seen = SEEN.lock().unwrap_or_else(|e| e.into_inner());
        for m in w {
            if !seen.contains(&m) {
                crate::log::warn(format!("тема «{}»: {m}", t.name));
                seen.push(m);
            }
        }
        s
    }

    /// Розібрати секцію стилю: (стиль, попередження).
    pub fn parse(v: Option<&toml::Value>) -> (BarStyle, Vec<String>) {
        let mut w = vec![];
        let s = match v {
            None => BarStyle::default(),
            Some(toml::Value::Table(tb)) => toml::Value::Table(clean::<BarStyle>(tb, "style.bar", &mut w, |_| false))
                .try_into::<BarStyle>()
                .unwrap_or_else(|e| {
                    w.push(format!("[style.bar]: {} — стиль бару типовий", e.to_string().trim()));
                    BarStyle::default()
                }),
            Some(_) => {
                w.push("[style.bar]: очікую таблицю — стиль бару типовий".into());
                BarStyle::default()
            }
        };
        (s, w)
    }

    pub fn bottom(&self) -> bool {
        self.position.trim().eq_ignore_ascii_case("bottom")
    }

    /// Висота смуги бару (те, що резервується), px при 100%.
    pub fn strip(&self) -> f32 {
        let (t, _, b, _) = self.margin.trbl();
        (t.max(0.0) + self.height.max(8.0) + b.max(0.0)).min(400.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(device: &str, primary: bool) -> MonitorInfo {
        MonitorInfo { device: device.into(), rect: Default::default(), work: Default::default(), primary, dpi: 96 }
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
        // зламане поле не губить модуль: лише interval типовий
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
        assert!(c.warnings.iter().any(|w| w.contains("«nope»")) && c.warnings.iter().any(|w| w.contains("«colour»")));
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

    /// config/parts/bar.toml розбирається без попереджень — і як є, і з розкоментованими прикладами.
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

    /// Кожен приклад ```toml з docs/customization/bar.md розбирається без попереджень.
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
            // усі модулі відомі, усі дії розбираються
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
        // зламані поля — типові, решта стилю живе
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
