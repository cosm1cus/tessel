//! Key sequences and actions of tessel-files: vim-style keys ("gg", "<C-d>", ",m"), the default
//! keymap (close to yazi) and overrides from `[files.keys]` in the config.

use std::collections::HashMap;

/// A key press. Letters keep their case (Shift is already folded in), other keys are named.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Up,
    Down,
    Left,
    Right,
    Enter,
    Esc,
    Back,
    Tab,
    Home,
    End,
    PageUp,
    PageDown,
    Del,
    F(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Press {
    pub key: Key,
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

impl Press {
    pub fn ch(c: char) -> Press {
        Press { key: Key::Char(c), ctrl: false, shift: c.is_uppercase(), alt: false }
    }
    pub fn key(key: Key) -> Press {
        Press { key, ctrl: false, shift: false, alt: false }
    }
    pub fn ctrl(c: char) -> Press {
        Press { key: Key::Char(c), ctrl: true, shift: false, alt: false }
    }
}

const NAMED: &[(Key, &str)] = &[
    (Key::Up, "Up"),
    (Key::Down, "Down"),
    (Key::Left, "Left"),
    (Key::Right, "Right"),
    (Key::Enter, "Enter"),
    (Key::Esc, "Esc"),
    (Key::Back, "BS"),
    (Key::Tab, "Tab"),
    (Key::Home, "Home"),
    (Key::End, "End"),
    (Key::PageUp, "PageUp"),
    (Key::PageDown, "PageDown"),
    (Key::Del, "Del"),
    (Key::Char(' '), "Space"),
];

/// Other spellings accepted in the config.
const ALIASES: &[(&str, &str)] = &[("cr", "Enter"), ("return", "Enter"), ("escape", "Esc"), ("backspace", "BS"), ("delete", "Del"), ("pgup", "PageUp"), ("pgdn", "PageDown"), ("lt", "<")];

fn bracket(ctrl: bool, alt: bool, shift: bool, name: &str) -> String {
    format!("<{}{}{}{name}>", if ctrl { "C-" } else { "" }, if alt { "A-" } else { "" }, if shift { "S-" } else { "" })
}

/// Canonical token of a press: "j", "G", ":", "<C-d>", "<Space>", "<S-Tab>", "<A-Left>".
pub fn token(p: &Press) -> String {
    if let Key::Char(c) = p.key
        && c != ' '
    {
        if !p.ctrl && !p.alt {
            return c.to_string();
        }
        let shift = c.is_uppercase();
        return bracket(p.ctrl, p.alt, shift, &c.to_lowercase().to_string());
    }
    let name = match p.key {
        Key::F(n) => format!("F{n}"),
        k => NAMED.iter().find(|(x, _)| *x == k).map(|(_, n)| n.to_string()).unwrap_or_default(),
    };
    bracket(p.ctrl, p.alt, p.shift, &name)
}

/// "gg" → ["g", "g"], "<C-d>" → ["<C-d>"], "<c-S-x>j" → ["<C-S-x>", "j"].
pub fn parse_seq(s: &str) -> Result<Vec<String>, String> {
    let mut out = vec![];
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        if c == '<'
            && let Some(end) = rest[1..].find('>')
            && end > 0
        {
            out.push(parse_bracket(&rest[1..1 + end]).ok_or_else(|| format!("unknown key <{}> in \"{s}\"", &rest[1..1 + end]))?);
            rest = &rest[end + 2..];
            continue;
        }
        out.push(if c == ' ' { "<Space>".into() } else { c.to_string() });
        rest = &rest[c.len_utf8()..];
    }
    if out.is_empty() {
        return Err("empty key sequence".into());
    }
    Ok(out)
}

fn parse_bracket(inner: &str) -> Option<String> {
    let parts: Vec<&str> = inner.split('-').collect();
    let (mods, name) = if inner.ends_with("--") {
        (&parts[..parts.len() - 2], "-")
    } else {
        (&parts[..parts.len() - 1], *parts.last()?)
    };
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    for m in mods {
        match m.to_ascii_lowercase().as_str() {
            "c" => ctrl = true,
            "a" | "m" => alt = true,
            "s" => shift = true,
            _ => return None,
        }
    }
    let mut chars = name.chars();
    if let (Some(c), None) = (chars.next(), chars.clone().next()) {
        if c.is_uppercase() {
            shift = true;
        }
        let low = c.to_lowercase().to_string();
        return Some(if !ctrl && !alt {
            if shift && c.is_alphabetic() { c.to_uppercase().to_string() } else { c.to_string() }
        } else {
            bracket(ctrl, alt, shift && c.is_alphabetic(), &low)
        });
    }
    let lname = name.to_ascii_lowercase();
    let lname = ALIASES.iter().find(|(a, _)| *a == lname).map(|(_, n)| n.to_ascii_lowercase()).unwrap_or(lname);
    if lname == "<" {
        return Some("<".into());
    }
    let canon = NAMED.iter().map(|(_, n)| n.to_string()).find(|n| n.to_ascii_lowercase() == lname).or_else(|| {
        let n = lname.strip_prefix('f')?.parse::<u8>().ok().filter(|n| (1..=24).contains(n))?;
        Some(format!("F{n}"))
    })?;
    Some(bracket(ctrl, alt, shift, &canon))
}

/// What a key does.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Action {
    Down,
    Up,
    HalfDown,
    HalfUp,
    PageDown,
    PageUp,
    Top,
    Bottom,
    Parent,
    Enter,
    Open,
    OpenWith,
    Back,
    Forward,
    ToggleSelect,
    Visual,
    VisualUnset,
    SelectAll,
    InvertSelect,
    Escape,
    Copy,
    Cut,
    Paste,
    PasteForce,
    Unyank,
    Trash,
    Delete,
    Create,
    Rename,
    /// Rename many entries at once in a text editor.
    BulkRename,
    FindAll,
    FindHere,
    Reveal,
    /// Unpack archives / copy entries out of an archive.
    Extract,
    /// Pack the targets into a new archive.
    Compress,
    Undo,
    Search,
    SearchNext,
    SearchPrev,
    Filter,
    ToggleHidden,
    SortBy(super::entry::SortBy, bool),
    CopyPath,
    CopyDir,
    CopyName,
    CopyStem,
    Go(String),
    NewTab,
    CloseTab,
    Quit,
    NextTab,
    PrevTab,
    Tab(usize),
    Command,
    Terminal,
    TerminalAdmin,
    Properties,
    Help,
    Refresh,
    MarkSet,
    MarkJump,
    /// `cd <path>` from the config.
    Cd(String),
    /// `exec <command>` from the config ({path}, {dir}, {name}, {paths}).
    Exec(String),
    Nothing,
}

/// (name in the config, action, description for the help screen).
fn simple() -> Vec<(&'static str, Action, &'static str)> {
    use super::entry::SortBy as S;
    use Action::*;
    vec![
        ("down", Down, "move down"),
        ("up", Up, "move up"),
        ("half-down", HalfDown, "half a page down"),
        ("half-up", HalfUp, "half a page up"),
        ("page-down", PageDown, "page down"),
        ("page-up", PageUp, "page up"),
        ("top", Top, "first entry"),
        ("bottom", Bottom, "last entry"),
        ("parent", Parent, "parent folder"),
        ("enter", Enter, "enter folder / open file"),
        ("open", Open, "open"),
        ("open-with", OpenWith, "open with…"),
        ("back", Back, "back in history"),
        ("forward", Forward, "forward in history"),
        ("toggle-select", ToggleSelect, "select / unselect"),
        ("visual", Visual, "visual selection"),
        ("visual-unset", VisualUnset, "visual unselection"),
        ("select-all", SelectAll, "select all"),
        ("invert-select", InvertSelect, "invert selection"),
        ("escape", Escape, "cancel selection / filter"),
        ("copy", Copy, "copy (yank)"),
        ("cut", Cut, "cut"),
        ("paste", Paste, "paste"),
        ("paste-force", PasteForce, "paste, overwriting"),
        ("unyank", Unyank, "cancel copy / cut"),
        ("trash", Trash, "move to Recycle Bin"),
        ("delete", Delete, "delete permanently"),
        ("create", Create, "create (end with \\ for a folder)"),
        ("rename", Rename, "rename (with a selection: all of it in an editor)"),
        ("bulk-rename", BulkRename, "rename the selection in a text editor"),
        ("find", FindAll, "search files on all drives"),
        ("find-here", FindHere, "search files in this folder and below"),
        ("reveal", Reveal, "go to the folder of the hovered entry (search results)"),
        ("extract", Extract, "unpack archives here / copy out of an archive"),
        ("compress", Compress, "pack into a new archive (.zip, .7z, .tar.gz…)"),
        ("undo", Undo, "undo the last operation"),
        ("search", Search, "find"),
        ("search-next", SearchNext, "next match"),
        ("search-prev", SearchPrev, "previous match"),
        ("filter", Filter, "filter"),
        ("toggle-hidden", ToggleHidden, "show / hide hidden files"),
        ("sort-name", SortBy(S::Name, false), "sort by name"),
        ("sort-name-rev", SortBy(S::Name, true), "sort by name, reversed"),
        ("sort-modified", SortBy(S::Modified, false), "sort by date, newest first"),
        ("sort-modified-rev", SortBy(S::Modified, true), "sort by date, oldest first"),
        ("sort-size", SortBy(S::Size, false), "sort by size, largest first"),
        ("sort-size-rev", SortBy(S::Size, true), "sort by size, smallest first"),
        ("sort-ext", SortBy(S::Ext, false), "sort by extension"),
        ("sort-ext-rev", SortBy(S::Ext, true), "sort by extension, reversed"),
        ("copy-path", CopyPath, "copy the path"),
        ("copy-dir", CopyDir, "copy the folder path"),
        ("copy-name", CopyName, "copy the name"),
        ("copy-stem", CopyStem, "copy the name without extension"),
        ("go-home", Go("home".into()), "go to home"),
        ("go-downloads", Go("downloads".into()), "go to Downloads"),
        ("go-desktop", Go("desktop".into()), "go to Desktop"),
        ("go-documents", Go("documents".into()), "go to Documents"),
        ("go-pictures", Go("pictures".into()), "go to Pictures"),
        ("go-config", Go("config".into()), "go to the Tessel config"),
        ("go-temp", Go("temp".into()), "go to Temp"),
        ("go-drives", Go("drives".into()), "go to This PC"),
        ("new-tab", NewTab, "new tab"),
        ("close-tab", CloseTab, "close tab (quit on the last)"),
        ("quit", Quit, "quit"),
        ("next-tab", NextTab, "next tab"),
        ("prev-tab", PrevTab, "previous tab"),
        ("command", Command, "command line"),
        ("terminal", Terminal, "terminal here"),
        ("terminal-admin", TerminalAdmin, "terminal here as administrator"),
        ("properties", Properties, "properties"),
        ("help", Help, "this help"),
        ("refresh", Refresh, "refresh, reload theme"),
        ("mark", MarkSet, "set bookmark m<letter>"),
        ("jump", MarkJump, "go to bookmark '<letter>"),
        ("nothing", Nothing, "unbind the key"),
    ]
}

impl Action {
    pub fn parse(s: &str) -> Option<Action> {
        let s = s.trim();
        if let Some(p) = s.strip_prefix("cd ") {
            return Some(Action::Cd(p.trim().to_string()));
        }
        if let Some(c) = s.strip_prefix("exec ") {
            return Some(Action::Exec(c.trim().to_string()));
        }
        if let Some(n) = s.strip_prefix("tab-").and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=9).contains(n)) {
            return Some(Action::Tab(n - 1));
        }
        simple().into_iter().find(|(n, _, _)| *n == s).map(|(_, a, _)| a)
    }

    pub fn describe(&self) -> String {
        match self {
            Action::Cd(p) => format!("go to {p}"),
            Action::Exec(c) => format!("run {c}"),
            Action::Tab(n) => format!("tab {}", n + 1),
            a => simple().into_iter().find(|(_, x, _)| x == a).map(|(_, _, d)| d.to_string()).unwrap_or_default(),
        }
    }
}

/// The default keymap: (sequence, action name).
pub const DEFAULT_KEYS: &[(&str, &str)] = &[
    ("j", "down"),
    ("<Down>", "down"),
    ("k", "up"),
    ("<Up>", "up"),
    ("<C-d>", "half-down"),
    ("<C-u>", "half-up"),
    ("<C-f>", "page-down"),
    ("<PageDown>", "page-down"),
    ("<C-b>", "page-up"),
    ("<PageUp>", "page-up"),
    ("gg", "top"),
    ("<Home>", "top"),
    ("G", "bottom"),
    ("<End>", "bottom"),
    ("h", "parent"),
    ("<Left>", "parent"),
    ("<BS>", "parent"),
    ("l", "enter"),
    ("<Right>", "enter"),
    ("<Enter>", "open"),
    ("o", "open"),
    ("O", "open-with"),
    ("H", "back"),
    ("L", "forward"),
    ("<A-Left>", "back"),
    ("<A-Right>", "forward"),
    ("<Space>", "toggle-select"),
    ("v", "visual"),
    ("V", "visual-unset"),
    ("<C-a>", "select-all"),
    ("<C-r>", "invert-select"),
    ("<Esc>", "escape"),
    ("y", "copy"),
    ("<C-c>", "copy"),
    ("x", "cut"),
    ("<C-x>", "cut"),
    ("p", "paste"),
    ("<C-v>", "paste"),
    ("P", "paste-force"),
    ("Y", "unyank"),
    ("X", "unyank"),
    // two keys, as vim's dd: a single stray d must not throw files away (and it asks anyway)
    ("dd", "trash"),
    ("<Del>", "trash"),
    ("D", "delete"),
    ("<S-Del>", "delete"),
    ("a", "create"),
    ("r", "rename"),
    ("<F2>", "rename"),
    ("R", "bulk-rename"),
    ("E", "extract"),
    ("Z", "compress"),
    ("S", "find"),
    ("F", "find-here"),
    ("gf", "reveal"),
    ("<C-o>", "back"),
    ("<C-i>", "forward"),
    ("u", "undo"),
    ("<C-z>", "undo"),
    ("/", "search"),
    ("n", "search-next"),
    ("N", "search-prev"),
    ("f", "filter"),
    (".", "toggle-hidden"),
    (",n", "sort-name"),
    (",N", "sort-name-rev"),
    (",m", "sort-modified"),
    (",M", "sort-modified-rev"),
    (",s", "sort-size"),
    (",S", "sort-size-rev"),
    (",e", "sort-ext"),
    (",E", "sort-ext-rev"),
    ("cc", "copy-path"),
    ("cd", "copy-dir"),
    ("cf", "copy-name"),
    ("cn", "copy-stem"),
    ("gh", "go-home"),
    ("~", "go-home"),
    ("gd", "go-downloads"),
    ("gD", "go-desktop"),
    ("go", "go-documents"),
    ("gp", "go-pictures"),
    ("gc", "go-config"),
    ("gT", "prev-tab"),
    ("gt", "next-tab"),
    ("g/", "go-drives"),
    ("t", "new-tab"),
    ("<C-t>", "new-tab"),
    ("q", "close-tab"),
    ("<C-w>", "close-tab"),
    ("Q", "quit"),
    ("]", "next-tab"),
    ("[", "prev-tab"),
    ("<C-Tab>", "next-tab"),
    ("<C-S-Tab>", "prev-tab"),
    ("1", "tab-1"),
    ("2", "tab-2"),
    ("3", "tab-3"),
    ("4", "tab-4"),
    ("5", "tab-5"),
    ("6", "tab-6"),
    ("7", "tab-7"),
    ("8", "tab-8"),
    ("9", "tab-9"),
    (":", "command"),
    ("<C-l>", "command"),
    ("!", "terminal"),
    ("g!", "terminal-admin"),
    ("<A-Enter>", "properties"),
    ("?", "help"),
    ("<F1>", "help"),
    ("<F5>", "refresh"),
    ("<C-S-r>", "refresh"),
    ("m", "mark"),
    ("'", "jump"),
];

/// Sequence → action.
#[derive(Clone, Debug, Default)]
pub struct Keymap {
    pub map: HashMap<Vec<String>, Action>,
}

impl Keymap {
    /// The default keymap with `overrides` (sequence → action from the config) on top.
    /// Returns warnings for sequences and actions that do not parse.
    pub fn build(overrides: &HashMap<String, String>) -> (Keymap, Vec<String>) {
        let mut map = HashMap::new();
        for (k, a) in DEFAULT_KEYS {
            map.insert(parse_seq(k).expect("default key"), Action::parse(a).expect("default action"));
        }
        let mut warns = vec![];
        let mut keys: Vec<_> = overrides.iter().collect();
        keys.sort();
        for (k, a) in keys {
            match (parse_seq(k), Action::parse(a)) {
                (Ok(seq), Some(Action::Nothing)) => {
                    map.remove(&seq);
                }
                (Ok(seq), Some(act)) => {
                    map.insert(seq, act);
                }
                (Err(e), _) => warns.push(format!("[files.keys]: {e}")),
                (_, None) => warns.push(format!("[files.keys]: \"{k}\" = \"{a}\": unknown action")),
            }
        }
        (Keymap { map }, warns)
    }

    /// Exact match, or whether `seq` is the beginning of a longer sequence.
    pub fn lookup(&self, seq: &[String]) -> Lookup<'_> {
        if let Some(a) = self.map.get(seq) {
            return Lookup::Action(a);
        }
        if self.map.keys().any(|k| k.len() > seq.len() && k.starts_with(seq)) { Lookup::Prefix } else { Lookup::None }
    }

    /// Help lines: (keys, description), grouped by action in a stable order.
    pub fn help(&self) -> Vec<(String, String)> {
        let mut by: Vec<(String, Vec<String>)> = vec![];
        let mut entries: Vec<(&Vec<String>, &Action)> = self.map.iter().collect();
        entries.sort_by_key(|(k, _)| (k.len(), k.join("")));
        let order: Vec<String> = simple().iter().map(|(_, a, _)| a.describe()).collect();
        for (k, a) in entries {
            if *a == Action::Nothing {
                continue;
            }
            let d = a.describe();
            let keys = k.join("");
            match by.iter_mut().find(|(x, _)| *x == d) {
                Some((_, v)) => v.push(keys),
                None => by.push((d, vec![keys])),
            }
        }
        by.sort_by_key(|(d, _)| order.iter().position(|o| o == d).unwrap_or(usize::MAX));
        // tabs 1…9 collapse into one line
        let mut out: Vec<(String, String)> = vec![];
        let mut tabs = vec![];
        for (d, keys) in by {
            if d.starts_with("tab ") && d[4..].parse::<usize>().is_ok() {
                tabs.extend(keys);
                continue;
            }
            out.push((keys.join("  "), d));
        }
        if !tabs.is_empty() {
            tabs.sort();
            let label = if tabs.len() > 2 { format!("{}…{}", tabs[0], tabs[tabs.len() - 1]) } else { tabs.join("  ") };
            out.push((label, "go to tab N".into()));
        }
        out
    }
}

pub enum Lookup<'a> {
    Action(&'a Action),
    Prefix,
    None,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tokens() {
        assert_eq!(token(&Press::ch('j')), "j");
        assert_eq!(token(&Press::ch('G')), "G");
        assert_eq!(token(&Press::ctrl('d')), "<C-d>");
        assert_eq!(token(&Press { key: Key::Char('R'), ctrl: true, shift: true, alt: false }), "<C-S-r>");
        assert_eq!(token(&Press::ch(' ')), "<Space>");
        assert_eq!(token(&Press { key: Key::Tab, ctrl: true, shift: true, alt: false }), "<C-S-Tab>");
        assert_eq!(token(&Press { key: Key::Left, ctrl: false, shift: false, alt: true }), "<A-Left>");
        assert_eq!(token(&Press::key(Key::F(5))), "<F5>");
    }

    #[test]
    fn sequences() {
        assert_eq!(parse_seq("gg").unwrap(), ["g", "g"]);
        assert_eq!(parse_seq("<C-d>").unwrap(), ["<C-d>"]);
        assert_eq!(parse_seq("<c-D>").unwrap(), ["<C-S-d>"]);
        assert_eq!(parse_seq("<S-g>").unwrap(), ["G"]);
        assert_eq!(parse_seq("<space>x").unwrap(), ["<Space>", "x"]);
        assert_eq!(parse_seq("<cr>").unwrap(), ["<Enter>"]);
        assert_eq!(parse_seq("<s-del>").unwrap(), ["<S-Del>"]);
        assert_eq!(parse_seq("<f12>").unwrap(), ["<F12>"]);
        assert_eq!(parse_seq("<lt>").unwrap(), ["<"]);
        assert_eq!(parse_seq(",m").unwrap(), [",", "m"]);
        assert!(parse_seq("<bogus>").is_err());
        assert!(parse_seq("").is_err());
        // every token of a press parses back to itself
        for p in [Press::ctrl('d'), Press::ch(' '), Press { key: Key::Tab, ctrl: true, shift: true, alt: false }, Press::key(Key::F(2))] {
            assert_eq!(parse_seq(&token(&p)).unwrap(), [token(&p)]);
        }
    }

    #[test]
    fn keymap_overrides() {
        let mut o = HashMap::new();
        o.insert("<C-e>".to_string(), "down".to_string());
        o.insert("dd".to_string(), "nothing".to_string());
        o.insert("gw".to_string(), "cd D:\\work".to_string());
        o.insert("zz".to_string(), "bogus".to_string());
        let (k, w) = Keymap::build(&o);
        assert_eq!(w.len(), 1);
        assert!(matches!(k.lookup(&["<C-e>".into()]), Lookup::Action(Action::Down)));
        // dd unbound: d is no longer the start of anything
        assert!(matches!(k.lookup(&["d".into()]), Lookup::None));
        assert!(matches!(Keymap::build(&HashMap::new()).0.lookup(&["d".into()]), Lookup::Prefix));
        assert!(matches!(k.lookup(&["g".into()]), Lookup::Prefix));
        assert!(matches!(k.lookup(&["g".into(), "w".into()]), Lookup::Action(Action::Cd(p)) if p == "D:\\work"));
        assert!(k.help().iter().any(|(keys, d)| keys.contains("gg") && d == "first entry"));
        assert!(k.help().iter().any(|(keys, _)| keys == "1…9"));
    }
}
