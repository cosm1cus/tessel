//! Launcher settings: `[launcher]` in config.toml (entries, tabs, prefixes, keys).
//! The look lives separately, in the theme style `[style.launcher]` (src/shell/launcher/style.rs).
//!
//! Only data and pure logic here (parsing, validation, prefixes, templates, glob), so it
//! can be unit-tested without any windows.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use serde::Deserialize;

/// Built-in tabs.
pub const APPS: &str = "apps";
pub const FOLDERS: &str = "folders";
pub const START: &str = "start";
pub const CLIPBOARD: &str = "clipboard";
pub const EMOJI: &str = "emoji";
const BUILTIN: &[&str] = &[APPS, FOLDERS, START, CLIPBOARD, EMOJI];

/// Launcher behaviour.
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct LauncherCfg {
    /// Tab the launcher opens on.
    pub default_tab: String,
    /// Tab order and set; empty — apps, folders, start, all custom tabs, clipboard, emoji.
    pub tabs: Vec<String>,
    /// Which sources to show in the Apps tab.
    pub sources: SourcesCfg,
    /// Maximum number of results to show.
    pub max_results: usize,
    /// Web search URL template, `{q}` is the query.
    pub web_search: String,
    /// Search engine name shown in the label.
    pub web_name: String,
    /// Built-in prefixes (">", "?", "/", "=", ";", ":"); an empty string disables one.
    pub builtin_prefixes: BuiltinPrefixes,
    /// Actions for Enter / Ctrl+Enter / Shift+Enter / Ctrl+Shift+Enter, per item kind.
    pub actions: HashMap<String, KeyActions>,
    /// Custom entries: `[[launcher.entry]]`.
    pub entry: Vec<EntryCfg>,
    /// Custom prefixes: `[[launcher.prefix]]`.
    pub prefix: Vec<PrefixCfg>,
    /// Custom tabs: `[[launcher.tab]]`.
    pub tab: Vec<TabCfg>,
    /// Folder index in the core: exclusions and drives.
    pub folders: FoldersCfg,
    /// The "Clipboard" tab.
    pub clipboard: ClipboardCfg,
    /// The "Emoji" tab.
    pub emoji: EmojiCfg,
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
            clipboard: ClipboardCfg::default(),
            emoji: EmojiCfg::default(),
        }
    }
}

/// Clipboard history (src/shell/clipboard.rs).
#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct ClipboardCfg {
    /// Record what is copied and show the tab.
    pub enabled: bool,
    /// How many entries to keep.
    pub max_items: usize,
    /// Longer texts are not kept.
    pub max_text_kb: usize,
    /// Keep pictures too.
    pub images: bool,
    /// Memory for the whole history: the oldest entries go first.
    pub memory_mb: usize,
    /// Programs whose copies are not kept: exe names, `*` and `?` work.
    pub exclude: Vec<String>,
    /// What to press to paste.
    pub paste_keys: String,
}

impl Default for ClipboardCfg {
    fn default() -> Self {
        ClipboardCfg {
            enabled: true,
            max_items: 100,
            max_text_kb: 1024,
            images: true,
            memory_mb: 64,
            exclude: ["KeePass.exe", "KeePassXC.exe", "1Password.exe", "Bitwarden.exe"].map(String::from).to_vec(),
            paste_keys: "ctrl+v".into(),
        }
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct EmojiCfg {
    pub enabled: bool,
    /// How it gets into the window: "type" (as if from a keyboard; the clipboard stays as it was) or
    /// "paste" (through the clipboard).
    pub insert: String,
    /// Your own ones: `[[launcher.emoji.extra]]`.
    pub extra: Vec<ExtraEmoji>,
}

impl Default for EmojiCfg {
    fn default() -> Self {
        EmojiCfg { enabled: true, insert: "type".into(), extra: vec![] }
    }
}

/// An emoji, a symbol or a piece of text; or more search words for a built-in emoji.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct ExtraEmoji {
    pub text: String,
    pub name: String,
    pub keywords: Vec<String>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(default)]
pub struct SourcesCfg {
    /// Apps from the Start menu.
    pub apps: bool,
    /// Open windows (when there is a query).
    pub windows: bool,
    /// Calculator without a prefix (with the `=` prefix it always works).
    pub calc: bool,
    /// The trailing "Search the web: …" row.
    pub web: bool,
    /// Custom entries `[[launcher.entry]]`.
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
    /// `> command` — run.
    pub run: String,
    /// `? text` — search the web.
    pub web: String,
    /// `/` — switch to folder search.
    pub folders: String,
    /// `= expression` — calculator.
    pub calc: String,
    /// `;` — switch to the clipboard history.
    pub clipboard: String,
    /// `:` — switch to emoji.
    pub emoji: String,
}

impl Default for BuiltinPrefixes {
    fn default() -> Self {
        BuiltinPrefixes { run: ">".into(), web: "?".into(), folders: "/".into(), calc: "=".into(), clipboard: ";".into(), emoji: ":".into() }
    }
}

/// Actions for the four Enter combinations; empty — the default action for this kind.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct KeyActions {
    pub enter: String,
    pub ctrl_enter: String,
    pub shift_enter: String,
    pub ctrl_shift_enter: String,
}

/// Custom launcher entry.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct EntryCfg {
    pub name: String,
    /// What to launch: a command, a path to a file / folder / shortcut, or a URL.
    pub exec: String,
    /// Arguments (if exec is a path with spaces, better put the arguments here).
    pub args: String,
    /// Icon: a path (exe, ico, png…) or a glyph (`"\uE8B7"`).
    pub icon: String,
    /// Extra search keywords.
    pub keywords: Vec<String>,
    /// Always run as administrator.
    pub admin: bool,
    /// Which tab to show it in; empty — Apps.
    pub tab: String,
    /// Subtitle under the name; empty — exec.
    pub sub: String,
}

/// Custom prefix: exactly one of url / exec / tab.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct PrefixCfg {
    pub key: String,
    /// URL with `{q}` (the query is URL-encoded).
    pub url: String,
    /// Command with `{q}` (the query is inserted as is).
    pub exec: String,
    /// Switch to the tab and search the rest of the query there.
    pub tab: String,
    /// Title in the result row; empty — key.
    pub title: String,
    pub icon: String,
}

/// What a prefix does.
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

/// Custom tab (or an override of a built-in tab's title / icon: name = "apps" | "folders" | "start").
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct TabCfg {
    /// Identifier (referenced by tabs, default_tab, entry.tab, prefix.tab).
    pub name: String,
    /// Tab label; empty — name.
    pub title: String,
    /// Tab glyph (`"\uE8B7"`).
    pub icon: String,
    /// Symbol before the input line.
    pub prompt: String,
    /// Placeholder in the empty input line.
    pub placeholder: String,
    /// Footer hint.
    pub footer: String,
    /// Actions for this tab's items (on top of `[launcher.actions]`).
    pub actions: HashMap<String, KeyActions>,
    // ---- "dirs" source ----
    /// Folders whose contents to show (%VAR% and ~ are expanded).
    pub dirs: Vec<String>,
    /// Depth: 1 — direct contents only.
    pub depth: usize,
    /// "dirs" | "files" | "all".
    pub show: String,
    /// Name pattern: "*.md", several separated by `;` ("*.ps1;*.cmd").
    pub pattern: String,
    /// Names (or patterns) of folders and files to skip.
    pub exclude: Vec<String>,
    /// Show hidden and system items.
    pub hidden: bool,
    // ---- "entries" source ----
    pub entries: Vec<EntryCfg>,
    // ---- "script" source (like rofi script mode) ----
    /// Command; prints lines `text\tsubtitle\ticon\tdata` or JSON lines.
    pub script: String,
    /// How long to wait for the script, ms.
    pub timeout_ms: u64,
    /// Script working directory; empty — the user profile.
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

/// Where a tab gets its items from.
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

/// Folder index (read by the core).
#[derive(Debug, Clone, Deserialize, PartialEq)]
#[serde(default)]
pub struct FoldersCfg {
    /// Don't show: folder names ("node_modules", "*.tmp") or paths ("D:\\Games").
    pub exclude: Vec<String>,
    /// Only these drives ("C", "D"); empty — all NTFS drives.
    pub drives: Vec<String>,
    /// Index files too, not only folders (file search in tessel-files): about 40 bytes of memory per file.
    pub files: bool,
}

impl Default for FoldersCfg {
    fn default() -> Self {
        FoldersCfg { exclude: vec![], drives: vec![], files: true }
    }
}

impl FoldersCfg {
    /// Drive letters from `drives` (uppercase); empty — all.
    pub fn drive_letters(&self) -> Vec<char> {
        self.drives
            .iter()
            .filter_map(|d| d.trim().chars().next())
            .filter(|c| c.is_ascii_alphabetic())
            .map(|c| c.to_ascii_uppercase())
            .collect()
    }

    /// Exclusions in lowercase (for `excluded`).
    pub fn exclude_lower(&self) -> Vec<String> {
        self.exclude.iter().map(|e| e.trim().trim_end_matches('\\').to_lowercase()).filter(|e| !e.is_empty()).collect()
    }
}

/// Whether a path is excluded. `ex` is lowercase (see `FoldersCfg::exclude_lower`).
/// A name ("node_modules", "*.tmp") matches any path component; a path ("d:\games") matches the folder
/// itself and everything inside it.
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

/// Pattern with `*` and `?` (case-insensitive); several patterns separated by `;`.
pub fn glob_any(patterns: &str, name: &str) -> bool {
    let ps: Vec<&str> = patterns.split(';').map(str::trim).filter(|p| !p.is_empty()).collect();
    ps.is_empty() || ps.iter().any(|p| glob(p, name))
}

/// A single pattern with `*` and `?` (case-insensitive).
pub fn glob(pattern: &str, name: &str) -> bool {
    let p: Vec<char> = pattern.to_lowercase().chars().collect();
    let n: Vec<char> = name.to_lowercase().chars().collect();
    // classic greedy algorithm with backtracking to the last `*`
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

// ---------- prefixes ----------

/// If the query starts with the key — the rest of the query (leading whitespace trimmed).
/// A symbol key (`>`, `/`, `!g`) triggers immediately, a letter key (`yt`) only after a space,
/// so that `ytmusic` is searched as usual.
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

/// Substitutes `{q}` in the template; if there is no `{q}`, appends the query.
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

/// Search URL: the template with the URL-encoded query.
pub fn web_url(template: &str, q: &str) -> String {
    fill_query(template, &url_encode(q))
}

/// `%VAR%` and a leading `~` → their values.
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

/// Looks like a file path (not a glyph and not a bare command).
pub fn path_like(s: &str) -> bool {
    let s = s.trim();
    s.contains('\\') || s.contains('/') || s.as_bytes().get(1) == Some(&b':') || s.starts_with('%') || s.starts_with('~')
}

// ---------- actions ----------

/// Enter combination.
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

/// Action on an item.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Launch / open / switch to the window / select the script row.
    Open,
    /// As administrator.
    Admin,
    /// Copy (path, result, name).
    Copy,
    /// Terminal in the item's folder.
    Terminal,
    /// Reveal in Explorer.
    Reveal,
    /// Do nothing.
    Nothing,
    /// Put it into the window that was active before the launcher.
    Paste,
    /// Remove from the clipboard history.
    Forget,
    /// Command with {path} {name} {q} {data} substitutions.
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
            "paste" => Action::Paste,
            "forget" => Action::Forget,
            "none" => Action::Nothing,
            _ => return None,
        })
    }
}

/// Item kinds that actions can be set for.
pub const KINDS: &[&str] = &["app", "window", "calc", "run", "web", "folder", "file", "entry", "script", "clip", "emoji"];

/// Default action: how the launcher has always behaved.
pub fn default_action(kind: &str, combo: Combo) -> Action {
    use Action::*;
    match (kind, combo) {
        ("app" | "run" | "entry", Combo::CtrlShift) => Admin,
        ("calc", _) => Copy,
        ("folder", Combo::Ctrl | Combo::CtrlShift) => Terminal,
        ("folder" | "file", Combo::Shift) => Copy,
        ("file", Combo::Ctrl) => Reveal,
        ("file", Combo::CtrlShift) => Admin,
        ("clip", Combo::CtrlShift) => Forget,
        ("clip" | "emoji", Combo::Shift) => Copy,
        ("clip" | "emoji", _) => Paste,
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
    /// Action for an item kind and combination (from `[launcher.actions.<kind>]` or the default).
    pub fn action(&self, kind: &str, combo: Combo) -> Action {
        pick(&self.actions, kind, combo).unwrap_or_else(|| default_action(kind, combo))
    }

    /// Same, within tab `tab`: that tab's `actions` come first.
    pub fn action_in(&self, tab: &str, kind: &str, combo: Combo) -> Action {
        self.tab_cfg(tab).and_then(|t| pick(&t.actions, kind, combo)).unwrap_or_else(|| self.action(kind, combo))
    }

    /// Whether copies are recorded: the history is on and its tab is shown.
    pub fn records_clipboard(&self) -> bool {
        self.tab_order().iter().any(|t| t == CLIPBOARD)
    }

    /// A built-in tab that is turned off in its own section.
    fn tab_off(&self, id: &str) -> bool {
        (id == CLIPBOARD && !self.clipboard.enabled) || (id == EMOJI && !self.emoji.enabled)
    }

    /// Whether a tab with this id exists (built-in or custom).
    pub fn has_tab(&self, id: &str) -> bool {
        let id = id.trim().to_lowercase();
        BUILTIN.contains(&id.as_str()) || self.tab.iter().any(|t| t.id() == id)
    }

    /// Tabs in order (ids). Unknown ones in `tabs` are skipped; if empty — at least apps.
    pub fn tab_order(&self) -> Vec<String> {
        let mut out: Vec<String> = vec![];
        if self.tabs.is_empty() {
            out.extend([APPS, FOLDERS, START].map(String::from));
            for t in &self.tab {
                let id = t.id();
                if !id.is_empty() && !BUILTIN.contains(&id.as_str()) && !out.contains(&id) {
                    out.push(id);
                }
            }
            // after the custom ones, so that Ctrl+4… keeps opening those
            out.extend([CLIPBOARD, EMOJI].map(String::from));
        } else {
            for t in &self.tabs {
                let id = t.trim().to_lowercase();
                if self.has_tab(&id) && !out.contains(&id) {
                    out.push(id);
                }
            }
        }
        out.retain(|t| !self.tab_off(t));
        if out.is_empty() {
            out.push(APPS.into());
        }
        out
    }

    /// Custom tab by id.
    pub fn tab_cfg(&self, id: &str) -> Option<&TabCfg> {
        self.tab.iter().find(|t| t.id() == id)
    }

    /// Entries for a tab (id): global ones with `tab = id` (empty tab = apps) plus those defined inside the tab.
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

    /// Prefixes with a valid kind, longer keys first.
    pub fn prefixes(&self) -> Vec<(PrefixCfg, PrefixKind)> {
        let mut v: Vec<(PrefixCfg, PrefixKind)> = self.prefix.iter().filter_map(|p| p.kind().map(|k| (p.clone(), k))).collect();
        v.sort_by_key(|(p, _)| std::cmp::Reverse(p.key.trim().len()));
        v
    }

    /// Warnings about settings errors (for the log).
    pub fn validate(&self) -> Vec<String> {
        let mut w = vec![];
        let ids: Vec<String> = self.tab.iter().map(|t| t.id()).collect();
        for t in &self.tab {
            let id = t.id();
            if id.is_empty() {
                w.push("[[launcher.tab]]: tab without name — skipped".to_string());
                continue;
            }
            if ids.iter().filter(|x| **x == id).count() > 1 {
                w.push(format!("[[launcher.tab]] \"{id}\": two tabs with this name — using the first"));
            }
            let sources = [!t.script.trim().is_empty(), !t.dirs.is_empty(), !t.entries.is_empty()].iter().filter(|x| **x).count();
            if sources > 1 {
                w.push(format!("[[launcher.tab]] \"{id}\": several sources (script / dirs / entries) — script wins, then dirs"));
            }
            let builtin = BUILTIN.contains(&id.as_str());
            if builtin && sources > 0 {
                w.push(format!("[[launcher.tab]] \"{id}\": built-in tab, its source can't be changed (only title / icon / prompt…)"));
            }
            if !["dirs", "files", "all"].contains(&t.show.to_lowercase().as_str()) {
                w.push(format!("[[launcher.tab]] \"{id}\": show = \"{}\" — expected \"dirs\", \"files\" or \"all\"", t.show));
            }
        }
        for t in &self.tabs {
            if !self.has_tab(t) {
                w.push(format!("[launcher] tabs: unknown tab \"{t}\""));
            }
        }
        if !self.default_tab.trim().is_empty() && !self.has_tab(&self.default_tab) {
            w.push(format!("[launcher] default_tab: unknown tab \"{}\"", self.default_tab));
        }
        for e in self.entry.iter().chain(self.tab.iter().flat_map(|t| t.entries.iter())) {
            if e.name.trim().is_empty() || e.exec.trim().is_empty() {
                w.push(format!("[[launcher.entry]] \"{}\": name and exec are required — skipped", e.name));
            }
            if !e.tab.trim().is_empty() && !self.has_tab(&e.tab) {
                w.push(format!("[[launcher.entry]] \"{}\": unknown tab \"{}\"", e.name, e.tab));
            }
        }
        for p in &self.prefix {
            match p.kind() {
                None => w.push(format!("[[launcher.prefix]] \"{}\": key and exactly one of url / exec / tab are required — skipped", p.key)),
                Some(PrefixKind::Tab(t)) if !self.has_tab(&t) => {
                    w.push(format!("[[launcher.prefix]] \"{}\": unknown tab \"{t}\"", p.key))
                }
                _ => {}
            }
        }
        if super::modules::keys(&self.clipboard.paste_keys).is_none() {
            w.push(format!("[launcher.clipboard] paste_keys: unknown keys \"{}\" — using \"ctrl+v\"", self.clipboard.paste_keys));
        }
        if !["type", "paste"].contains(&self.emoji.insert.trim().to_lowercase().as_str()) {
            w.push(format!("[launcher.emoji] insert = \"{}\" — expected \"type\" or \"paste\"", self.emoji.insert));
        }
        if self.emoji.extra.iter().any(|e| e.text.trim().is_empty()) {
            w.push("[[launcher.emoji.extra]]: text is required — skipped".to_string());
        }
        let all = std::iter::once(("launcher".to_string(), &self.actions)).chain(self.tab.iter().map(|t| (format!("launcher.tab \"{}\"", t.id()), &t.actions)));
        for (place, map) in all {
            for (kind, a) in map {
                if !KINDS.contains(&kind.as_str()) {
                    w.push(format!("[{place}] actions: unknown kind \"{kind}\" (valid: {})", KINDS.join(", ")));
                }
                for s in [&a.enter, &a.ctrl_enter, &a.shift_enter, &a.ctrl_shift_enter] {
                    if !s.trim().is_empty() && Action::parse(s).is_none() {
                        w.push(format!("[{place}] actions.{kind}: unknown action \"{s}\" — open, admin, copy, paste, forget, terminal, reveal, none, exec:…"));
                    }
                }
            }
        }
        w
    }
}

// ---------- loading ----------

/// User config without creating the file: missing — the default; broken — the default plus an error.
pub fn read_config() -> (crate::config::Config, Vec<String>) {
    use crate::config::{Config, DEFAULT};
    let path = crate::config::config_path();
    let (text, from_file) = match std::fs::read_to_string(&path) {
        Ok(t) => (t, true),
        Err(_) => (DEFAULT.to_string(), false),
    };
    // with the path, `include = [...]` resolves relative to the config like in the core
    match Config::parse_at(&text, from_file.then_some(path.as_path())) {
        Ok(r) => r,
        Err(e) => {
            let (c, mut w) = Config::parse(DEFAULT).expect("default config is valid");
            w.insert(0, format!("{}: {e} — using the default config", path.display()));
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

/// `[launcher]` from the config; the file is re-read only when it changes. Warnings go to the log.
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
        crate::log::warn(format!("launcher: {w}"));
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
        assert_eq!(c.tab_order(), vec!["apps", "folders", "start", "clipboard", "emoji"]);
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
        assert_eq!(c.action("clip", Combo::Enter), Action::Paste);
        assert_eq!(c.action("clip", Combo::Shift), Action::Copy);
        assert_eq!(c.action("clip", Combo::CtrlShift), Action::Forget);
        assert_eq!(c.action("emoji", Combo::Enter), Action::Paste);
        // an empty section = the default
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
            name = "In projects"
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
        assert_eq!(c.action("folder", Combo::Shift), Action::Copy); // broken action → the default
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
        assert!(w.iter().any(|x| x.contains("\"nope\"")), "{w:?}");
        assert!(w.iter().any(|x| x.contains("\"bad\"")), "{w:?}");
        assert!(w.iter().any(|x| x.contains("bogus")), "{w:?}");
        assert_eq!(w.len(), 3, "{w:?}");
    }

    #[test]
    fn clipboard_and_emoji_tabs() {
        // custom tabs keep their numbers; turning a tab off removes it and stops the recording
        let c = parse("[launcher]\n[[launcher.tab]]\nname = \"mine\"\n[launcher.clipboard]\nenabled = false");
        assert_eq!(c.tab_order(), vec!["apps", "folders", "start", "mine", "emoji"]);
        assert!(!c.records_clipboard() && LauncherCfg::default().records_clipboard());
        // a config that lists its tabs and has no "clipboard" there: nothing is recorded
        assert!(!parse("[launcher]\ntabs = [\"apps\", \"emoji\"]").records_clipboard());
        assert!(parse("[launcher]\ntabs = [\"apps\", \"Clipboard\"]").records_clipboard());
        let c = parse("[launcher.clipboard]\npaste_keys = \"ctrl+blah\"\n[launcher.emoji]\ninsert = \"x\"\nextra = [{ name = \"n\" }]");
        assert_eq!(c.validate().len(), 3, "{:?}", c.validate());
    }

    #[test]
    fn config_part_is_valid() {
        // config/parts/launcher.toml is already in the default config — it must parse without warnings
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
        let f = FoldersCfg { exclude: vec!["node_modules".into(), "D:\\Games\\".into(), "*.tmp".into()], drives: vec![], files: true };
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
        // SAFETY: single-threaded test, the variable name is unique
        unsafe { std::env::set_var("TESSEL_T_X", "C:\\x") };
        assert_eq!(expand("%TESSEL_T_X%\\y"), "C:\\x\\y");
        assert_eq!(expand("100% sure"), "100% sure");
        assert_eq!(expand("%NOPE_NOT_SET_42%"), "%NOPE_NOT_SET_42%");
        assert!(path_like("C:\\a.exe") && path_like("~\\a") && !path_like("\u{E8B7}") && !path_like("notepad"));
    }
}
