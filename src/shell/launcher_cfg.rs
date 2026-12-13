//! Налаштування лаунчера: `[launcher]` у config.toml (записи, вкладки, префікси, клавіші).
//! Вигляд — окремо, у стилі теми `[style.launcher]` (src/shell/launcher/style.rs).
//!
//! Тут лише дані й чиста логіка (розбір, перевірка, префікси, шаблони, glob) — щоб її
//! можна було перевірити тестами без вікон.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::Deserialize;

/// Вбудовані вкладки.
pub const APPS: &str = "apps";
pub const FOLDERS: &str = "folders";
pub const START: &str = "start";

/// Поведінка лаунчера.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct LauncherCfg {
    /// Вкладка, з якої відкривається лаунчер.
    pub default_tab: String,
    /// Порядок і набір вкладок; порожній — apps, folders, start і всі власні вкладки.
    pub tabs: Vec<String>,
    /// Які джерела показувати у вкладці «Програми».
    pub sources: SourcesCfg,
    /// Скільки результатів показувати щонайбільше.
    pub max_results: usize,
    /// Шаблон пошуку в інтернеті, `{q}` — запит.
    pub web_search: String,
    /// Назва пошуковика в підписі.
    pub web_name: String,
    /// Вбудовані префікси (">", "?", "/", "="); порожній рядок — вимкнути.
    pub builtin_prefixes: BuiltinPrefixes,
    /// Дії на Enter / Ctrl+Enter / Shift+Enter / Ctrl+Shift+Enter за видом елемента.
    pub actions: HashMap<String, KeyActions>,
    /// Власні записи: `[[launcher.entry]]`.
    pub entry: Vec<EntryCfg>,
    /// Власні префікси: `[[launcher.prefix]]`.
    pub prefix: Vec<PrefixCfg>,
    /// Власні вкладки: `[[launcher.tab]]`.
    pub tab: Vec<TabCfg>,
    /// Індекс папок у ядрі: виключення і диски.
    pub folders: FoldersCfg,
}

impl Default for LauncherCfg {
    fn default() -> Self {
        LauncherCfg {
            default_tab: APPS.into(),
            tabs: vec![],
            sources: SourcesCfg::default(),
            max_results: 60,
            web_search: "https://www.google.com/search?q={q}".into(),
            web_name: "Google".into(),
            builtin_prefixes: BuiltinPrefixes::default(),
            actions: HashMap::new(),
            entry: vec![],
            prefix: vec![],
            tab: vec![],
            folders: FoldersCfg::default(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SourcesCfg {
    /// Програми з меню «Пуск».
    pub apps: bool,
    /// Відкриті вікна (коли є запит).
    pub windows: bool,
    /// Калькулятор без префікса (з префіксом «=» працює завжди).
    pub calc: bool,
    /// Останній рядок «Шукати в інтернеті: …».
    pub web: bool,
    /// Власні записи `[[launcher.entry]]`.
    pub entries: bool,
}

impl Default for SourcesCfg {
    fn default() -> Self {
        SourcesCfg { apps: true, windows: true, calc: true, web: true, entries: true }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct BuiltinPrefixes {
    /// «> команда» — виконати.
    pub run: String,
    /// «? текст» — шукати в інтернеті.
    pub web: String,
    /// «/» — перейти до пошуку папок.
    pub folders: String,
    /// «= вираз» — калькулятор.
    pub calc: String,
}

impl Default for BuiltinPrefixes {
    fn default() -> Self {
        BuiltinPrefixes { run: ">".into(), web: "?".into(), folders: "/".into(), calc: "=".into() }
    }
}

/// Дії для однієї з чотирьох комбінацій з Enter; порожньо — типова дія для цього виду.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct KeyActions {
    pub enter: String,
    pub ctrl_enter: String,
    pub shift_enter: String,
    pub ctrl_shift_enter: String,
}

/// Власний запис лаунчера.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct EntryCfg {
    pub name: String,
    /// Що запускати: команда, шлях до файлу / папки / ярлика або URL.
    pub exec: String,
    /// Аргументи (якщо exec — шлях з пробілами, аргументи краще писати тут).
    pub args: String,
    /// Іконка: шлях (exe, ico, png…) або гліф (`"\uE8B7"`).
    pub icon: String,
    /// Додаткові слова для пошуку.
    pub keywords: Vec<String>,
    /// Завжди від адміністратора.
    pub admin: bool,
    /// У якій вкладці показувати; порожньо — «Програми».
    pub tab: String,
    /// Підпис під назвою; порожньо — exec.
    pub sub: String,
}

/// Власний префікс: рівно одне з url / exec / tab.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct PrefixCfg {
    pub key: String,
    /// URL з `{q}` (запит кодується для URL).
    pub url: String,
    /// Команда з `{q}` (запит підставляється як є).
    pub exec: String,
    /// Перейти на вкладку і шукати там решту запиту.
    pub tab: String,
    /// Назва в рядку результату; порожньо — key.
    pub title: String,
    pub icon: String,
}

/// Що робить префікс.
#[derive(Debug, Clone, PartialEq)]
pub enum PrefixKind {
    Url(String),
    Exec(String),
    Tab(String),
}

impl PrefixCfg {
    pub fn kind(&self) -> Option<PrefixKind> {
        let set = [&self.url, &self.exec, &self.tab].iter().filter(|s| !s.trim().is_empty()).count();
        if self.key.trim().is_empty() || set != 1 {
            return None;
        }
        Some(if !self.url.trim().is_empty() {
            PrefixKind::Url(self.url.trim().into())
        } else if !self.exec.trim().is_empty() {
            PrefixKind::Exec(self.exec.trim().into())
        } else {
            PrefixKind::Tab(self.tab.trim().into())
        })
    }

    pub fn title(&self) -> &str {
        if self.title.trim().is_empty() { self.key.trim() } else { self.title.trim() }
    }
}

/// Власна вкладка (або перевизначення назви / іконки вбудованої: name = "apps" | "folders" | "start").
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct TabCfg {
    /// Ідентифікатор (на нього посилаються tabs, default_tab, entry.tab, prefix.tab).
    pub name: String,
    /// Підпис на вкладці; порожньо — name.
    pub title: String,
    /// Гліф вкладки (`"\uE8B7"`).
    pub icon: String,
    /// Символ перед рядком вводу.
    pub prompt: String,
    /// Підказка в порожньому рядку вводу.
    pub placeholder: String,
    /// Підказка внизу.
    pub footer: String,
    /// Дії для елементів цієї вкладки (поверх `[launcher.actions]`).
    pub actions: HashMap<String, KeyActions>,
    // ---- джерело «теки» ----
    /// Теки, вміст яких показувати (%VAR% і ~ розкриваються).
    pub dirs: Vec<String>,
    /// Глибина: 1 — лише безпосередній вміст.
    pub depth: usize,
    /// "dirs" | "files" | "all".
    pub show: String,
    /// Шаблон імені: "*.md", кілька — через «;» ("*.ps1;*.cmd").
    pub pattern: String,
    /// Імена (або шаблони) тек і файлів, які пропускати.
    pub exclude: Vec<String>,
    /// Показувати приховані й системні.
    pub hidden: bool,
    // ---- джерело «записи» ----
    pub entries: Vec<EntryCfg>,
    // ---- джерело «скрипт» (як rofi script mode) ----
    /// Команда; друкує рядки «текст\tпідпис\tіконка\tдані» або JSON-рядки.
    pub script: String,
    /// Скільки чекати на скрипт, мс.
    pub timeout_ms: u64,
    /// Робоча тека скрипту; порожньо — профіль користувача.
    pub cwd: String,
}

impl Default for TabCfg {
    fn default() -> Self {
        TabCfg {
            name: String::new(),
            title: String::new(),
            icon: String::new(),
            prompt: String::new(),
            placeholder: String::new(),
            footer: String::new(),
            actions: HashMap::new(),
            dirs: vec![],
            depth: 1,
            show: "dirs".into(),
            pattern: String::new(),
            exclude: vec![],
            hidden: false,
            entries: vec![],
            script: String::new(),
            timeout_ms: 5000,
            cwd: String::new(),
        }
    }
}

/// Звідки вкладка бере елементи.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TabSource {
    Script,
    Dirs,
    Entries,
}

impl TabCfg {
    pub fn id(&self) -> String {
        self.name.trim().to_lowercase()
    }

    pub fn source(&self) -> TabSource {
        if !self.script.trim().is_empty() {
            TabSource::Script
        } else if !self.dirs.is_empty() {
            TabSource::Dirs
        } else {
            TabSource::Entries
        }
    }

    pub fn shows_dirs(&self) -> bool {
        !self.show.eq_ignore_ascii_case("files")
    }

    pub fn shows_files(&self) -> bool {
        self.show.eq_ignore_ascii_case("files") || self.show.eq_ignore_ascii_case("all")
    }
}

/// Індекс папок (читає ядро).
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct FoldersCfg {
    /// Не показувати: імена тек ("node_modules", "*.tmp") або шляхи ("D:\\Games").
    pub exclude: Vec<String>,
    /// Лише ці диски ("C", "D"); порожньо — усі NTFS.
    pub drives: Vec<String>,
}

impl FoldersCfg {
    /// Літери дисків з `drives` (великі), порожньо — усі.
    pub fn drive_letters(&self) -> Vec<char> {
        self.drives
            .iter()
            .filter_map(|d| d.trim().chars().next())
            .filter(|c| c.is_ascii_alphabetic())
            .map(|c| c.to_ascii_uppercase())
            .collect()
    }

    /// Виключення в нижньому регістрі (для `excluded`).
    pub fn exclude_lower(&self) -> Vec<String> {
        self.exclude.iter().map(|e| e.trim().trim_end_matches('\\').to_lowercase()).filter(|e| !e.is_empty()).collect()
    }
}

/// Чи шлях підпадає під виключення. `ex` — у нижньому регістрі (див. `FoldersCfg::exclude_lower`).
/// Ім'я ("node_modules", "*.tmp") — будь-яка частина шляху; шлях ("d:\games") — сама тека і все в ній.
pub fn excluded(path: &str, ex: &[String]) -> bool {
    if ex.is_empty() {
        return false;
    }
    let low = path.to_lowercase();
    ex.iter().any(|e| {
        if e.contains('\\') || e.contains(':') {
            low == *e || (low.starts_with(e.as_str()) && low[e.len()..].starts_with('\\'))
        } else {
            low.split('\\').any(|part| glob(e, part))
        }
    })
}

/// Шаблон з `*` і `?` (без урахування регістру); кілька шаблонів — через «;».
pub fn glob_any(patterns: &str, name: &str) -> bool {
    let ps: Vec<&str> = patterns.split(';').map(str::trim).filter(|p| !p.is_empty()).collect();
    ps.is_empty() || ps.iter().any(|p| glob(p, name))
}

/// Один шаблон з `*` і `?` (без урахування регістру).
pub fn glob(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    // класичний жадібний алгоритм з поверненням до останньої «*»
    let (mut pi, mut ni) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ni < n.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == n[ni]) {
            pi += 1;
            ni += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ni));
            pi += 1;
        } else if let Some((sp, sn)) = star {
            pi = sp + 1;
            ni = sn + 1;
            star = Some((sp, sn + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

// ---------- префікси ----------

/// Якщо запит починається з ключа — решта запиту (без пробілів на початку).
/// Ключ із символу («>», «/», «!g») спрацьовує одразу, з літер («yt») — лише після пробілу,
/// щоб «ytmusic» шукався як звичайно.
pub fn strip_key<'a>(q: &'a str, key: &str) -> Option<&'a str> {
    let key = key.trim();
    let last = key.chars().last()?;
    let head = q.get(..key.len())?;
    if !head.eq_ignore_ascii_case(key) && head.to_lowercase() != key.to_lowercase() {
        return None;
    }
    let rest = &q[key.len()..];
    if last.is_alphanumeric() && !rest.starts_with(char::is_whitespace) {
        return None;
    }
    Some(rest.trim_start())
}

/// Підставити `{q}` у шаблон; якщо `{q}` немає — дописати в кінець.
pub fn fill_query(template: &str, q: &str) -> String {
    if template.contains("{q}") {
        template.replace("{q}", q)
    } else if q.is_empty() {
        template.to_string()
    } else {
        format!("{template}{q}")
    }
}

pub fn url_encode(s: &str) -> String {
    let mut out = String::new();
    for b in s.as_bytes() {
        match *b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => out.push(*b as char),
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// URL пошуку: шаблон із запитом, закодованим для URL.
pub fn web_url(template: &str, q: &str) -> String {
    fill_query(template, &url_encode(q))
}

/// `%VAR%` і `~` на початку → значення.
pub fn expand(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s.trim();
    if let Some(r) = rest.strip_prefix('~')
        && (r.is_empty() || r.starts_with(['\\', '/']))
        && let Ok(home) = std::env::var("USERPROFILE")
    {
        out.push_str(&home);
        rest = r;
    }
    while let Some(i) = rest.find('%') {
        let after = &rest[i + 1..];
        match after.find('%') {
            Some(j) if j > 0 && after[..j].chars().all(|c| c.is_alphanumeric() || c == '_' || c == '(' || c == ')') => {
                out.push_str(&rest[..i]);
                match std::env::var(&after[..j]) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => out.push_str(&rest[i..i + j + 2]),
                }
                rest = &after[j + 1..];
            }
            _ => {
                out.push_str(&rest[..=i]);
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// Схоже на шлях до файлу (а не гліф і не команда без шляху).
pub fn path_like(s: &str) -> bool {
    let s = s.trim();
    s.contains('\\') || s.contains('/') || s.as_bytes().get(1) == Some(&b':') || s.starts_with('%') || s.starts_with('~')
}

// ---------- дії ----------

/// Комбінація з Enter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combo {
    Enter,
    Ctrl,
    Shift,
    CtrlShift,
}

impl Combo {
    pub fn of(ctrl: bool, shift: bool) -> Combo {
        match (ctrl, shift) {
            (false, false) => Combo::Enter,
            (true, false) => Combo::Ctrl,
            (false, true) => Combo::Shift,
            (true, true) => Combo::CtrlShift,
        }
    }
}

/// Дія над елементом.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Запустити / відкрити / перейти до вікна / вибрати рядок скрипту.
    Open,
    /// Від адміністратора.
    Admin,
    /// Копіювати (шлях, результат, назву).
    Copy,
    /// Термінал у теці елемента.
    Terminal,
    /// Показати в Провіднику.
    Reveal,
    /// Нічого.
    Nothing,
    /// Команда з підстановками {path} {name} {q} {data}.
    Exec(String),
}

impl Action {
    pub fn parse(s: &str) -> Option<Action> {
        let t = s.trim();
        if let Some(cmd) = t.strip_prefix("exec:") {
            return (!cmd.trim().is_empty()).then(|| Action::Exec(cmd.trim().to_string()));
        }
        Some(match t.to_lowercase().as_str() {
            "open" | "run" | "focus" | "select" => Action::Open,
            "admin" | "runas" => Action::Admin,
            "copy" => Action::Copy,
            "terminal" => Action::Terminal,
            "reveal" | "folder" => Action::Reveal,
            "none" => Action::Nothing,
            _ => return None,
        })
    }
}

/// Види елементів, для яких можна задати дії.
pub const KINDS: &[&str] = &["app", "window", "calc", "run", "web", "folder", "file", "entry", "script"];

/// Типова дія: так, як лаунчер працював завжди.
pub fn default_action(kind: &str, combo: Combo) -> Action {
    use Action::*;
    match (kind, combo) {
        ("app" | "run" | "entry", Combo::CtrlShift) => Admin,
        ("calc", _) => Copy,
        ("folder", Combo::Ctrl | Combo::CtrlShift) => Terminal,
        ("folder" | "file", Combo::Shift) => Copy,
        ("file", Combo::Ctrl) => Reveal,
        ("file", Combo::CtrlShift) => Admin,
        _ => Open,
    }
}

fn pick(map: &HashMap<String, KeyActions>, kind: &str, combo: Combo) -> Option<Action> {
    let a = map.get(kind)?;
    let s = match combo {
        Combo::Enter => &a.enter,
        Combo::Ctrl => &a.ctrl_enter,
        Combo::Shift => &a.shift_enter,
        Combo::CtrlShift => &a.ctrl_shift_enter,
    };
    Action::parse(s)
}

impl LauncherCfg {
    /// Дія для виду елемента і комбінації (з `[launcher.actions.<вид>]` або типова).
    pub fn action(&self, kind: &str, combo: Combo) -> Action {
        pick(&self.actions, kind, combo).unwrap_or_else(|| default_action(kind, combo))
    }

    /// Те саме у вкладці `tab`: спершу `actions` цієї вкладки.
    pub fn action_in(&self, tab: &str, kind: &str, combo: Combo) -> Action {
        self.tab_cfg(tab).and_then(|t| pick(&t.actions, kind, combo)).unwrap_or_else(|| self.action(kind, combo))
    }

    /// Чи є вкладка з таким id (вбудована чи власна).
    pub fn has_tab(&self, id: &str) -> bool {
        let id = id.trim().to_lowercase();
        [APPS, FOLDERS, START].contains(&id.as_str()) || self.tab.iter().any(|t| t.id() == id)
    }

    /// Вкладки по порядку (id). Невідомі в `tabs` пропускаються; порожньо — щонайменше apps.
    pub fn tab_order(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        if self.tabs.is_empty() {
            out.extend([APPS, FOLDERS, START].map(String::from));
            for t in &self.tab {
                let id = t.id();
                if !id.is_empty() && !out.contains(&id) {
                    out.push(id);
                }
            }
        } else {
            for t in &self.tabs {
                let id = t.trim().to_lowercase();
                if self.has_tab(&id) && !out.contains(&id) {
                    out.push(id);
                }
            }
        }
        if out.is_empty() {
            out.push(APPS.into());
        }
        out
    }

    /// Власна вкладка за id.
    pub fn tab_cfg(&self, id: &str) -> Option<&TabCfg> {
        self.tab.iter().find(|t| t.id() == id)
    }

    /// Записи для вкладки (id): глобальні з `tab = id` (порожній tab = apps) і вбудовані у вкладку.
    pub fn entries_for(&self, id: &str) -> Vec<EntryCfg> {
        let mut out: Vec<EntryCfg> = self
            .entry
            .iter()
            .filter(|e| {
                let t = e.tab.trim().to_lowercase();
                if t.is_empty() { id == APPS } else { t == id }
            })
            .cloned()
            .collect();
        if let Some(t) = self.tab_cfg(id) {
            out.extend(t.entries.iter().cloned());
        }
        out.retain(|e| !e.name.trim().is_empty() && !e.exec.trim().is_empty());
        out
    }

    /// Префікси з валідним видом, довші ключі першими.
    pub fn prefixes(&self) -> Vec<(PrefixCfg, PrefixKind)> {
        let mut v: Vec<(PrefixCfg, PrefixKind)> = self.prefix.iter().filter_map(|p| p.kind().map(|k| (p.clone(), k))).collect();
        v.sort_by_key(|(p, _)| std::cmp::Reverse(p.key.trim().len()));
        v
    }

    /// Попередження про помилки в налаштуваннях (у лог).
    pub fn validate(&self) -> Vec<String> {
        let mut w = vec![];
        let ids: Vec<String> = self.tab.iter().map(|t| t.id()).collect();
        for t in &self.tab {
            let id = t.id();
            if id.is_empty() {
                w.push("[[launcher.tab]]: вкладка без name — пропущено".to_string());
                continue;
            }
            if ids.iter().filter(|x| **x == id).count() > 1 {
                w.push(format!("[[launcher.tab]] «{id}»: дві вкладки з такою назвою — береться перша"));
            }
            let sources = [!t.script.trim().is_empty(), !t.dirs.is_empty(), !t.entries.is_empty()].iter().filter(|x| **x).count();
            if sources > 1 {
                w.push(format!("[[launcher.tab]] «{id}»: кілька джерел (script / dirs / entries) — пріоритет script, потім dirs"));
            }
            let builtin = [APPS, FOLDERS, START].contains(&id.as_str());
            if builtin && sources > 0 {
                w.push(format!("[[launcher.tab]] «{id}»: це вбудована вкладка, її джерело змінити не можна (лише title / icon / prompt…)"));
            }
            if !["dirs", "files", "all"].contains(&t.show.to_lowercase().as_str()) {
                w.push(format!("[[launcher.tab]] «{id}»: show = «{}» — потрібно \"dirs\", \"files\" або \"all\"", t.show));
            }
        }
        for t in &self.tabs {
            if !self.has_tab(t) {
                w.push(format!("[launcher] tabs: невідома вкладка «{t}»"));
            }
        }
        if !self.default_tab.trim().is_empty() && !self.has_tab(&self.default_tab) {
            w.push(format!("[launcher] default_tab: невідома вкладка «{}»", self.default_tab));
        }
        for e in self.entry.iter().chain(self.tab.iter().flat_map(|t| t.entries.iter())) {
            if e.name.trim().is_empty() || e.exec.trim().is_empty() {
                w.push(format!("[[launcher.entry]] «{}»: потрібні name і exec — пропущено", e.name));
            }
            if !e.tab.trim().is_empty() && !self.has_tab(&e.tab) {
                w.push(format!("[[launcher.entry]] «{}»: невідома вкладка «{}»", e.name, e.tab));
            }
        }
        for p in &self.prefix {
            match p.kind() {
                None => w.push(format!("[[launcher.prefix]] «{}»: потрібні key і рівно одне з url / exec / tab — пропущено", p.key)),
                Some(PrefixKind::Tab(t)) if !self.has_tab(&t) => {
                    w.push(format!("[[launcher.prefix]] «{}»: невідома вкладка «{t}»", p.key))
                }
                _ => {}
            }
        }
        let all = std::iter::once(("launcher".to_string(), &self.actions)).chain(self.tab.iter().map(|t| (format!("launcher.tab «{}»", t.id()), &t.actions)));
        for (place, map) in all {
            for (kind, a) in map {
                if !KINDS.contains(&kind.as_str()) {
                    w.push(format!("[{place}] actions: невідомий вид «{kind}» (є: {})", KINDS.join(", ")));
                }
                for s in [&a.enter, &a.ctrl_enter, &a.shift_enter, &a.ctrl_shift_enter] {
                    if !s.trim().is_empty() && Action::parse(s).is_none() {
                        w.push(format!("[{place}] actions.{kind}: невідома дія «{s}» — open, admin, copy, terminal, reveal, none, exec:…"));
                    }
                }
            }
        }
        w
    }
}

// ---------- завантаження ----------

/// Конфіг користувача без створення файлу: немає — типовий, зламаний — типовий і помилка.
pub fn read_config() -> (crate::config::Config, Vec<String>) {
    use crate::config::{Config, DEFAULT};
    let path = crate::config::config_path();
    let text = std::fs::read_to_string(&path).unwrap_or_else(|_| DEFAULT.to_string());
    match Config::parse(&text) {
        Ok(r) => r,
        Err(e) => {
            let (c, mut w) = Config::parse(DEFAULT).expect("типовий конфіг валідний");
            w.insert(0, format!("{}: {e} — використано типовий конфіг", path.display()));
            (c, w)
        }
    }
}

struct Cache {
    stamp: Option<SystemTime>,
    loaded: bool,
    cfg: Arc<LauncherCfg>,
}

static CACHE: Mutex<Option<Cache>> = Mutex::new(None);

/// `[launcher]` з конфігу; файл перечитується, лише коли змінився. Попередження — у лог.
pub fn current() -> Arc<LauncherCfg> {
    let stamp = std::fs::metadata(crate::config::config_path()).and_then(|m| m.modified()).ok();
    let mut g = CACHE.lock().unwrap();
    if let Some(c) = g.as_ref()
        && c.loaded
        && c.stamp == stamp
    {
        return c.cfg.clone();
    }
    let (cfg, _) = read_config();
    for w in cfg.launcher.validate() {
        crate::log::warn(format!("лаунчер: {w}"));
    }
    let cfg = Arc::new(cfg.launcher);
    *g = Some(Cache { stamp, loaded: true, cfg: cfg.clone() });
    cfg
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(s: &str) -> LauncherCfg {
        #[derive(Deserialize)]
        struct W {
            launcher: LauncherCfg,
        }
        toml::from_str::<W>(s).unwrap().launcher
    }

    #[test]
    fn defaults_keep_current_behaviour() {
        let c = LauncherCfg::default();
        assert_eq!(c.tab_order(), vec!["apps", "folders", "start"]);
        assert_eq!(c.max_results, 60);
        assert_eq!(c.action("app", Combo::Enter), Action::Open);
        assert_eq!(c.action("app", Combo::Ctrl), Action::Open);
        assert_eq!(c.action("app", Combo::CtrlShift), Action::Admin);
        assert_eq!(c.action("calc", Combo::Shift), Action::Copy);
        assert_eq!(c.action("folder", Combo::Enter), Action::Open);
        assert_eq!(c.action("folder", Combo::Ctrl), Action::Terminal);
        assert_eq!(c.action("folder", Combo::Shift), Action::Copy);
        assert_eq!(c.action("folder", Combo::CtrlShift), Action::Terminal);
        assert_eq!(c.action("web", Combo::CtrlShift), Action::Open);
        assert_eq!(web_url(&c.web_search, "a b&c"), "https://www.google.com/search?q=a+b%26c");
        assert!(c.validate().is_empty());
        // порожня секція = типова
        let e = parse("[launcher]");
        assert_eq!(e.tab_order(), c.tab_order());
        assert_eq!(e.builtin_prefixes.run, ">");
    }

    #[test]
    fn full_config_parses() {
        let c = parse(
            r#"
            [launcher]
            default_tab = "projects"
            tabs = ["apps", "projects", "Folders", "nope"]
            max_results = 30
            web_search = "https://duckduckgo.com/?q={q}"
            [launcher.sources]
            windows = false
            [launcher.builtin_prefixes]
            folders = ""
            [launcher.actions.folder]
            enter = "exec:code \"{path}\""
            shift_enter = "bogus"
            [launcher.folders]
            exclude = ["node_modules", "D:\\Games\\"]
            drives = ["c", "D:", ""]
            [[launcher.entry]]
            name = "Tessel"
            exec = "D:\\tessel"
            keywords = ["wm"]
            [[launcher.entry]]
            name = "У проєктах"
            exec = "x"
            tab = "projects"
            [[launcher.prefix]]
            key = "yt"
            url = "https://www.youtube.com/results?search_query={q}"
            [[launcher.prefix]]
            key = "p"
            tab = "projects"
            [[launcher.prefix]]
            key = "bad"
            [[launcher.tab]]
            name = "Projects"
            dirs = ["~\\src"]
            depth = 2
            actions = { folder = { enter = "exec:code {path}" } }
            [[launcher.tab]]
            name = "apps"
            title = "Apps"
            "#,
        );
        assert_eq!(c.tab_order(), vec!["apps", "projects", "folders"]);
        assert!(!c.sources.windows && c.sources.calc);
        assert_eq!(c.builtin_prefixes.folders, "");
        assert_eq!(c.action("folder", Combo::Enter), Action::Exec("code \"{path}\"".into()));
        assert_eq!(c.action("folder", Combo::Shift), Action::Copy); // зламана дія → типова
        assert_eq!(c.folders.drive_letters(), vec!['C', 'D']);
        assert_eq!(c.entries_for(APPS).len(), 1);
        assert_eq!(c.entries_for("projects").len(), 1);
        assert_eq!(c.tab_cfg("projects").unwrap().source(), TabSource::Dirs);
        assert_eq!(c.action_in("projects", "folder", Combo::Enter), Action::Exec("code {path}".into()));
        assert_eq!(c.action_in("projects", "folder", Combo::Ctrl), Action::Terminal);
        assert_eq!(c.action_in("folders", "folder", Combo::Enter), Action::Exec("code \"{path}\"".into()));
        let p = c.prefixes();
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].1, PrefixKind::Url("https://www.youtube.com/results?search_query={q}".into()));
        let w = c.validate();
        assert!(w.iter().any(|x| x.contains("«nope»")), "{w:?}");
        assert!(w.iter().any(|x| x.contains("«bad»")), "{w:?}");
        assert!(w.iter().any(|x| x.contains("bogus")), "{w:?}");
        assert_eq!(w.len(), 3, "{w:?}");
    }

    #[test]
    fn config_part_is_valid() {
        // config/parts/launcher.toml уже в типовому конфігу — має розбиратися без попереджень
        let (c, w) = crate::config::Config::parse(crate::config::DEFAULT).unwrap();
        assert!(w.is_empty(), "{w:?}");
        assert!(c.launcher.validate().is_empty(), "{:?}", c.launcher.validate());
        assert_eq!(c.launcher.tab_order(), LauncherCfg::default().tab_order());
        assert_eq!(c.launcher.web_search, LauncherCfg::default().web_search);
    }

    #[test]
    fn prefixes() {
        assert_eq!(strip_key(">notepad", ">"), Some("notepad"));
        assert_eq!(strip_key("> notepad", ">"), Some("notepad"));
        assert_eq!(strip_key("/", "/"), Some(""));
        assert_eq!(strip_key("yt cats", "yt"), Some("cats"));
        assert_eq!(strip_key("YT cats", "yt"), Some("cats"));
        assert_eq!(strip_key("yt ", "yt"), Some(""));
        assert_eq!(strip_key("yt", "yt"), None);
        assert_eq!(strip_key("ytmusic", "yt"), None);
        assert_eq!(strip_key("ю тест", "ю"), Some("тест"));
        assert_eq!(strip_key("abc", ""), None);
        assert_eq!(strip_key("!g x", "!g"), Some("x"));
        assert_eq!(fill_query("cmd /k echo {q}", "hi"), "cmd /k echo hi");
        assert_eq!(fill_query("https://x/?q=", "hi"), "https://x/?q=hi");
    }

    #[test]
    fn globs_and_exclusions() {
        assert!(glob("*.md", "README.MD"));
        assert!(glob("a?c", "abc"));
        assert!(!glob("*.md", "x.mdx"));
        assert!(glob("*", ""));
        assert!(glob("node_modules", "Node_Modules"));
        assert!(glob("*a*b*", "xxaxxbxx"));
        assert!(glob_any("", "anything"));
        assert!(glob_any("*.ps1; *.cmd", "x.cmd"));
        assert!(!glob_any("*.ps1;*.cmd", "x.bat"));
        let f = FoldersCfg { exclude: vec!["node_modules".into(), "D:\\Games\\".into(), "*.tmp".into()], drives: vec![] };
        let ex = f.exclude_lower();
        assert!(excluded("C:\\x\\node_modules\\y", &ex));
        assert!(excluded("D:\\Games", &ex));
        assert!(excluded("d:\\games\\steam", &ex));
        assert!(!excluded("D:\\GamesOld", &ex));
        assert!(excluded("C:\\a\\b.tmp", &ex));
        assert!(!excluded("C:\\src", &ex));
        assert!(!excluded("C:\\src", &[]));
    }

    #[test]
    fn actions_parse() {
        assert_eq!(Action::parse("Copy"), Some(Action::Copy));
        assert_eq!(Action::parse("exec:"), None);
        assert_eq!(Action::parse("exec: code {path}"), Some(Action::Exec("code {path}".into())));
        assert_eq!(Action::parse("fly"), None);
        assert_eq!(Combo::of(true, true), Combo::CtrlShift);
    }

    #[test]
    fn expands_vars() {
        // SAFETY: тест у межах одного потоку, змінна унікальна
        unsafe { std::env::set_var("TESSEL_T_X", "C:\\x") };
        assert_eq!(expand("%TESSEL_T_X%\\y"), "C:\\x\\y");
        assert_eq!(expand("100% sure"), "100% sure");
        assert_eq!(expand("%NOPE_NOT_SET_42%"), "%NOPE_NOT_SET_42%");
        assert!(path_like("C:\\a.exe") && path_like("~\\a") && !path_like("\u{E8B7}") && !path_like("notepad"));
    }
}
