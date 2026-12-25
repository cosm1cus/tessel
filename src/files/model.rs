//! State of tessel-files without any I/O: tabs, cursor, selection, modes, keys → effects.
//! The window (app.rs) feeds it key presses and folder listings and carries out the effects
//! (read a folder, open a file, copy, move to the Recycle Bin…).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

use windows::Win32::UI::Input::KeyboardAndMouse::*;

use super::archive;
use super::find;
use super::sftp;
use super::entry::{self, Entry, Sort, SortBy};
use super::keys::{Action, Key, Keymap, Lookup, Press, token};
use crate::shell::textedit::{Edit, Outcome};

/// A read folder, sorted.
#[derive(Clone, Debug, Default)]
pub struct Listing {
    pub entries: Vec<Entry>,
    pub error: Option<String>,
}

/// Preview of a file.
#[derive(Clone, Debug, PartialEq)]
pub enum Peek {
    Text(Vec<String>),
    Binary,
    Error(String),
    /// A picture (thumbnail) the window keeps.
    Image,
}

/// Work for the window: I/O and the outside world.
#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    List(PathBuf),
    Peek(PathBuf),
    Open(PathBuf),
    OpenWith(PathBuf),
    Terminal { dir: PathBuf, admin: bool },
    Properties(PathBuf),
    /// Put files on the system clipboard (Explorer can paste them too).
    Yank { paths: Vec<PathBuf>, cut: bool },
    Unyank,
    /// Paste the files from the system clipboard into `dst`.
    Paste { dst: PathBuf, force: bool },
    Trash(Vec<PathBuf>),
    Delete(Vec<PathBuf>),
    Rename { from: PathBuf, to: PathBuf },
    Create { path: PathBuf, dir: bool },
    CopyText(String),
    Undo,
    SaveMarks,
    Exec(String),
    /// Reload the config and the theme.
    Refresh,
    /// Unpack archives / copy entries out of an archive into `dst`.
    Extract { paths: Vec<PathBuf>, dst: PathBuf },
    /// Pack `paths` into the new archive `dst`.
    Compress { paths: Vec<PathBuf>, dst: PathBuf },
    /// Write the names to a file and open it in the editor.
    BulkRename(Vec<PathBuf>),
    /// The names were edited: read them back and rename.
    BulkApply(Vec<PathBuf>),
}

#[derive(Clone, Debug, PartialEq)]
pub enum InputKind {
    Search,
    Filter,
    Rename(PathBuf),
    Create,
    Command,
    /// The name of a new archive for these entries.
    Compress(Vec<PathBuf>),
    /// File search: in this folder, or on all drives (None).
    Find(Option<PathBuf>),
}

#[derive(Clone, Debug)]
pub struct Input {
    pub kind: InputKind,
    pub text: String,
    pub edit: Edit,
    /// Cursor before a search (Esc returns to it).
    origin: usize,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Confirm {
    /// Move to the Recycle Bin: y / Enter.
    Trash(Vec<PathBuf>),
    /// Delete permanently: y / Enter.
    Delete(Vec<PathBuf>),
    /// Names are being edited in an editor: Enter applies, Esc cancels.
    BulkRename(Vec<PathBuf>),
}

#[derive(Clone, Debug)]
pub enum Mode {
    Normal,
    Input(Input),
    Confirm(Confirm),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Await {
    Mark,
    Jump,
}

#[derive(Clone, Debug, Default)]
pub struct Tab {
    pub cwd: PathBuf,
    /// Indices into the folder's entries that are shown (hidden files and the filter applied).
    pub shown: Vec<usize>,
    /// Index into `shown`.
    pub cursor: usize,
    /// First visible row.
    pub top: usize,
    pub filter: String,
    /// Visual mode: (anchor in `shown`, select = true / unselect = false).
    pub visual: Option<(usize, bool)>,
    pub selected: BTreeSet<PathBuf>,
    back: Vec<PathBuf>,
    fwd: Vec<PathBuf>,
    /// Put the cursor on this name once the listing is there.
    want: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Yank {
    pub paths: Vec<PathBuf>,
    pub cut: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Status {
    pub text: String,
    pub error: bool,
}

pub struct Model {
    pub tabs: Vec<Tab>,
    pub cur: usize,
    pub cache: HashMap<PathBuf, Listing>,
    pending: HashSet<PathBuf>,
    pub peeks: HashMap<PathBuf, Peek>,
    peeking: HashSet<PathBuf>,
    pub sort: Sort,
    pub show_hidden: bool,
    pub preview: bool,
    /// Ask before moving to the Recycle Bin (`[files] confirm_trash`). Permanent delete always asks.
    pub confirm_trash: bool,
    /// This PC (drives, SFTP hosts) stays loaded: for the places panel and the free space in the status line.
    pub keep_drives: bool,
    /// Columns after the name (`[files] columns`) and full dates in them (`dates = "full"`).
    pub columns: Vec<String>,
    pub full_dates: bool,
    pub mode: Mode,
    /// Keys typed so far of a longer sequence ("g" of "gg").
    pub seq: Vec<String>,
    awaiting: Option<Await>,
    pub keymap: Keymap,
    pub status: Option<Status>,
    /// What is on the clipboard (ours or Explorer's), for marking the files.
    pub yank: Option<Yank>,
    pub marks: BTreeMap<char, PathBuf>,
    /// Named places for `go-*`: home, downloads, desktop, documents, pictures, config, temp.
    pub places: HashMap<String, PathBuf>,
    /// Visible rows of the current column.
    pub rows: usize,
    pub help: bool,
    pub quit: bool,
    search: String,
    /// Last hovered name per folder, so coming back restores the cursor.
    memo: HashMap<PathBuf, String>,
    effects: Vec<Effect>,
}

/// Search results stay in relevance order under the default sort (by name, ascending).
fn sort_listing(p: &Path, v: &mut [Entry], s: Sort) {
    if !(find::is_find(p) && s == Sort::default()) {
        entry::sort(v, s);
    }
}

/// Case-insensitive substring match, also in the other keyboard layout and transliterated.
pub fn matches(name: &str, q: &str) -> bool {
    let q = q.trim().to_lowercase();
    if q.is_empty() {
        return true;
    }
    let n = name.to_lowercase();
    n.contains(&q) || crate::shell::fuzzy::variants(&q).iter().any(|v| n.contains(v.as_str()))
}

/// Lexical normalization: `C:\a\..\b` → `C:\b`, `.` dropped.
pub fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if out.file_name().is_some() {
                    out.pop();
                }
            }
            c => out.push(c.as_os_str()),
        }
    }
    out
}

fn fix_scroll(t: &mut Tab, rows: usize) {
    let rows = rows.max(1);
    let so = 3.min(rows.saturating_sub(1) / 2);
    if t.cursor < t.top + so {
        t.top = t.cursor.saturating_sub(so);
    }
    if t.cursor + so >= t.top + rows {
        t.top = (t.cursor + so + 1).saturating_sub(rows);
    }
    t.top = t.top.min(t.shown.len().saturating_sub(rows));
}

impl Model {
    pub fn new(start: PathBuf, select: Option<String>, keymap: Keymap) -> Model {
        let mut m = Model {
            tabs: vec![Tab { cwd: start, want: select, ..Default::default() }],
            cur: 0,
            cache: HashMap::new(),
            pending: HashSet::new(),
            peeks: HashMap::new(),
            peeking: HashSet::new(),
            sort: Sort::default(),
            show_hidden: false,
            preview: true,
            confirm_trash: true,
            keep_drives: false,
            columns: vec![],
            full_dates: false,
            mode: Mode::Normal,
            seq: vec![],
            awaiting: None,
            keymap,
            status: None,
            yank: None,
            marks: BTreeMap::new(),
            places: HashMap::new(),
            rows: 20,
            help: false,
            quit: false,
            search: String::new(),
            memo: HashMap::new(),
            effects: vec![],
        };
        m.request();
        m
    }

    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    pub fn tab(&self) -> &Tab {
        &self.tabs[self.cur]
    }

    pub fn cwd(&self) -> &Path {
        &self.tab().cwd
    }

    pub fn listing(&self, p: &Path) -> Option<&Listing> {
        self.cache.get(p)
    }

    fn hovered_in(&self, ti: usize) -> Option<&Entry> {
        let t = &self.tabs[ti];
        let l = self.cache.get(&t.cwd)?;
        t.shown.get(t.cursor).and_then(|&i| l.entries.get(i))
    }

    pub fn hovered(&self) -> Option<&Entry> {
        self.hovered_in(self.cur)
    }

    pub fn hovered_path(&self) -> Option<PathBuf> {
        self.hovered().map(|e| entry::child(self.cwd(), &e.name))
    }

    /// Whether `p` is inside an archive (or is an archive entered as a folder): every change there is refused.
    pub fn in_archive(&self, p: &Path) -> bool {
        archive::split(p).is_some()
    }

    /// An archive file that can be opened as a folder from here (archives inside archives cannot).
    pub fn is_archive_here(&self, e: &Entry) -> bool {
        !e.dir && archive::is_archive_name(&e.name) && !self.in_archive(self.cwd()) && !sftp::is_remote(self.cwd())
    }

    /// The folder that holds the archive `p` is in.
    fn archive_home(&self, p: &Path) -> Option<PathBuf> {
        archive::split(p).and_then(|(a, _)| entry::parent(&a))
    }

    /// Show the results of a file search (a virtual folder, see `find`).
    pub fn find_files(&mut self, q: &str, scope: Option<PathBuf>) {
        if q.trim().is_empty() {
            return;
        }
        let p = find::new(q, scope);
        self.cd(p, None, true);
        self.request();
    }

    /// The folder `F` searches: the searched one in the results, none on This PC.
    fn find_scope(&self) -> Option<PathBuf> {
        match find::get(self.cwd()) {
            Some((_, scope)) => scope,
            None => Some(self.cwd().to_path_buf()).filter(|p| !p.as_os_str().is_empty()),
        }
    }

    fn read_only(&mut self) {
        self.set_status("archives are read-only here: y copies out (then p), E extracts", true);
    }

    /// Entries of the current folder as shown.
    pub fn shown(&self) -> Vec<&Entry> {
        let t = self.tab();
        match self.cache.get(&t.cwd) {
            Some(l) => t.shown.iter().filter_map(|&i| l.entries.get(i)).collect(),
            None => vec![],
        }
    }

    /// Entries of another folder as the side columns show them (hidden files respected, no filter).
    pub fn visible(&self, p: &Path) -> Option<Vec<&Entry>> {
        let l = self.cache.get(p)?;
        Some(l.entries.iter().filter(|e| self.show_hidden || !e.hidden).collect())
    }

    /// Remembered hovered name of a folder (for the preview column).
    pub fn memo(&self, p: &Path) -> Option<&str> {
        self.memo.get(p).map(String::as_str)
    }

    pub fn set_status(&mut self, text: impl Into<String>, error: bool) {
        self.status = Some(Status { text: text.into(), error });
    }

    pub fn clear_status(&mut self) {
        self.status = None;
    }

    pub fn set_rows(&mut self, rows: usize) {
        self.rows = rows.max(1);
        for t in &mut self.tabs {
            fix_scroll(t, self.rows);
        }
    }

    // ---------- listings ----------

    /// Ask for whatever the screen needs and is not loaded yet.
    fn request(&mut self) {
        let mut need: Vec<PathBuf> = self.tabs.iter().map(|t| t.cwd.clone()).collect();
        if self.keep_drives {
            need.push(PathBuf::new());
        }
        let cwd = self.cwd().to_path_buf();
        if let Some(p) = entry::parent(&cwd) {
            need.push(p);
        }
        let mut peek = None;
        if let Some(e) = self.hovered() {
            let p = entry::child(&cwd, &e.name);
            if e.dir || self.is_archive_here(e) {
                need.push(p);
            } else if self.preview {
                peek = Some(p);
            }
        }
        for p in &need {
            if !self.cache.contains_key(p) && self.pending.insert(p.clone()) {
                self.effects.push(Effect::List(p.clone()));
            }
        }
        if let Some(p) = peek
            && !self.peeks.contains_key(&p)
            && self.peeking.insert(p.clone())
        {
            self.effects.push(Effect::Peek(p));
        }
        if self.cache.len() > 160 {
            self.cache.retain(|k, _| need.contains(k));
        }
        if self.peeks.len() > 48 {
            let h = self.hovered_path();
            self.peeks.retain(|k, _| Some(k) == h.as_ref());
        }
    }

    fn hovered_name(&self, ti: usize) -> Option<String> {
        self.hovered_in(ti).map(|e| e.name.clone())
    }

    /// A folder was read (or failed to).
    pub fn listed(&mut self, path: PathBuf, res: Result<Vec<Entry>, String>) {
        self.pending.remove(&path);
        for ti in 0..self.tabs.len() {
            if self.tabs[ti].cwd == path && self.tabs[ti].want.is_none() {
                self.tabs[ti].want = self.hovered_name(ti);
            }
        }
        let l = match res {
            Ok(mut v) => {
                sort_listing(&path, &mut v, self.sort);
                Listing { entries: v, error: None }
            }
            Err(e) => Listing { entries: vec![], error: Some(e) },
        };
        self.cache.insert(path.clone(), l);
        for ti in 0..self.tabs.len() {
            if self.tabs[ti].cwd == path {
                self.refresh_tab(ti);
            }
        }
        self.request();
    }

    pub fn peeked(&mut self, path: PathBuf, p: Peek) {
        self.peeking.remove(&path);
        self.peeks.insert(path, p);
    }

    /// Read a folder again (it changed); the old listing stays on screen until then.
    pub fn reload(&mut self, path: &Path) {
        if self.pending.insert(path.to_path_buf()) {
            self.effects.push(Effect::List(path.to_path_buf()));
        }
    }

    /// Folders to watch for changes: the current one of every tab, its parent and the previewed one.
    pub fn watched(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = self.tabs.iter().map(|t| t.cwd.clone()).collect();
        if let Some(p) = entry::parent(self.cwd()) {
            v.push(p);
        }
        if let Some(e) = self.hovered().filter(|e| e.dir || self.is_archive_here(e)) {
            v.push(entry::child(self.cwd(), &e.name));
        }
        v.sort();
        v.dedup();
        v
    }

    /// Rebuild the shown entries of a tab, keeping the cursor on the same name.
    fn refresh_tab(&mut self, ti: usize) {
        let hidden = self.show_hidden;
        let rows = self.rows;
        let t = &mut self.tabs[ti];
        let Some(l) = self.cache.get(&t.cwd) else { return };
        let want = t.want.take();
        t.shown = (0..l.entries.len())
            .filter(|&i| {
                let e = &l.entries[i];
                (hidden || !e.hidden) && (t.filter.is_empty() || matches(&e.name, &t.filter))
            })
            .collect();
        if let Some(w) = want
            && let Some(pos) = t.shown.iter().position(|&i| l.entries[i].name == w)
        {
            t.cursor = pos;
        }
        t.cursor = t.cursor.min(t.shown.len().saturating_sub(1));
        if let Some((a, s)) = t.visual {
            t.visual = Some((a.min(t.shown.len().saturating_sub(1)), s));
        }
        fix_scroll(t, rows);
    }

    fn rebuild(&mut self, ti: usize) {
        if self.tabs[ti].want.is_none() {
            self.tabs[ti].want = self.hovered_name(ti);
        }
        self.refresh_tab(ti);
    }

    // ---------- navigation ----------

    fn cd(&mut self, to: PathBuf, want: Option<String>, history: bool) {
        let ci = self.cur;
        if to == self.tabs[ci].cwd {
            if want.is_some() {
                self.tabs[ci].want = want;
                self.refresh_tab(ci);
            }
            return;
        }
        if let Some(n) = self.hovered_name(ci) {
            self.memo.insert(self.tabs[ci].cwd.clone(), n);
        }
        self.commit_visual();
        let memo = self.memo.get(&to).cloned();
        let t = &mut self.tabs[ci];
        if history {
            t.back.push(t.cwd.clone());
            t.fwd.clear();
            if t.back.len() > 200 {
                t.back.remove(0);
            }
        }
        t.cwd = to;
        t.filter.clear();
        t.cursor = 0;
        t.top = 0;
        t.shown.clear();
        t.want = want.or(memo);
        self.refresh_tab(ci);
    }

    fn move_cursor(&mut self, d: isize) {
        let rows = self.rows;
        let t = &mut self.tabs[self.cur];
        if t.shown.is_empty() {
            return;
        }
        let n = t.shown.len() as isize;
        t.cursor = (t.cursor as isize + d).clamp(0, n - 1) as usize;
        fix_scroll(t, rows);
    }

    fn go_parent(&mut self) {
        let cwd = self.cwd().to_path_buf();
        if let Some(p) = entry::parent(&cwd) {
            self.cd(p, Some(entry::name_of(&cwd)), true);
        }
    }

    /// Enter the hovered folder (and an archive, with `archives`); open a file (`open_files`).
    fn enter(&mut self, open_files: bool, archives: bool) {
        let Some(e) = self.hovered().cloned() else { return };
        let p = entry::child(self.cwd(), &e.name);
        if e.dir || (archives && self.is_archive_here(&e)) {
            self.cd(p, None, true);
        } else if open_files {
            self.effects.push(Effect::Open(p));
        }
    }

    fn history(&mut self, forward: bool) {
        let ci = self.cur;
        let t = &mut self.tabs[ci];
        let Some(to) = (if forward { t.fwd.pop() } else { t.back.pop() }) else { return };
        let from = t.cwd.clone();
        if forward { t.back.push(from) } else { t.fwd.push(from) }
        self.cd(to, None, false);
    }

    /// `~`, `%VAR%`, relative paths and `..` → an absolute path.
    pub fn expand_path(&self, s: &str) -> PathBuf {
        if let Some(p) = sftp::parse(s) {
            return p;
        }
        let s = s.trim().trim_matches('"');
        let s = match (s.strip_prefix('~'), self.places.get("home")) {
            (Some(r), Some(h)) if r.is_empty() || r.starts_with(['\\', '/']) => format!("{}{r}", h.display()),
            _ => crate::shell::launcher_cfg::expand(s),
        };
        let s = s.replace('/', "\\");
        let p = PathBuf::from(&s);
        let p = if p.is_absolute() || s.starts_with("\\\\") {
            p
        } else if s.len() == 2 && s.ends_with(':') {
            PathBuf::from(format!("{s}\\"))
        } else {
            self.cwd().join(p)
        };
        normalize(&p)
    }

    // ---------- selection ----------

    fn visual_range(&self) -> Option<(usize, usize, bool)> {
        let t = self.tab();
        let (a, s) = t.visual?;
        Some((a.min(t.cursor), a.max(t.cursor), s))
    }

    /// Whether the entry at `idx` of the current folder is selected (visual range included).
    pub fn is_selected(&self, idx: usize, path: &Path) -> bool {
        let base = self.tab().selected.contains(path);
        match self.visual_range() {
            Some((a, b, s)) if (a..=b).contains(&idx) => s,
            _ => base,
        }
    }

    /// Whether a path anywhere is selected (side columns: no visual range there).
    pub fn is_selected_path(&self, path: &Path) -> bool {
        self.tab().selected.contains(path)
    }

    /// The clipboard state of a path: Some(cut).
    pub fn yanked(&self, path: &Path) -> Option<bool> {
        self.yank.as_ref().filter(|y| y.paths.iter().any(|p| p == path)).map(|y| y.cut)
    }

    fn path_at(&self, idx: usize) -> Option<PathBuf> {
        let t = self.tab();
        let l = self.cache.get(&t.cwd)?;
        t.shown.get(idx).and_then(|&i| l.entries.get(i)).map(|e| entry::child(&t.cwd, &e.name))
    }

    fn commit_visual(&mut self) {
        let Some((a, b, s)) = self.visual_range() else { return };
        let paths: Vec<PathBuf> = (a..=b).filter_map(|i| self.path_at(i)).collect();
        let t = &mut self.tabs[self.cur];
        for p in paths {
            if s {
                t.selected.insert(p);
            } else {
                t.selected.remove(&p);
            }
        }
        t.visual = None;
    }

    /// What an operation applies to: the selection, otherwise the hovered entry.
    pub fn targets(&mut self) -> Vec<PathBuf> {
        self.commit_visual();
        let t = self.tab();
        if !t.selected.is_empty() {
            return t.selected.iter().cloned().collect();
        }
        self.hovered_path().into_iter().collect()
    }

    /// What a mouse drag that starts on row `idx` carries: the selection if the row is part
    /// of it, otherwise that row alone. Places that are not real files (This PC) are left out.
    pub fn drag_paths(&mut self, idx: usize) -> Vec<PathBuf> {
        self.commit_visual();
        let t = self.tab();
        let Some(e) = self.cache.get(&t.cwd).and_then(|l| t.shown.get(idx).and_then(|&i| l.entries.get(i))) else {
            return vec![];
        };
        let row = entry::child(self.cwd(), &e.name);
        let t = self.tab();
        let paths: Vec<PathBuf> = if t.selected.contains(&row) { t.selected.iter().cloned().collect() } else { vec![row] };
        paths.into_iter().filter(|p| entry::parent(p).is_some_and(|x| !x.as_os_str().is_empty())).collect()
    }

    fn clear_selection(&mut self) {
        let t = &mut self.tabs[self.cur];
        t.selected.clear();
        t.visual = None;
    }

    // ---------- keys ----------

    pub fn in_input(&self) -> bool {
        matches!(self.mode, Mode::Input(_))
    }

    /// A key in normal mode (or an answer to a confirmation).
    pub fn press(&mut self, p: Press) {
        if self.help {
            self.help = false;
            return;
        }
        match &self.mode {
            Mode::Input(_) => return,
            Mode::Confirm(Confirm::BulkRename(paths)) => {
                let paths = paths.clone();
                match p.key {
                    Key::Enter => {
                        self.mode = Mode::Normal;
                        self.effects.push(Effect::BulkApply(paths));
                        self.clear_selection();
                    }
                    Key::Esc | Key::Char('q') | Key::Char('n') => {
                        self.mode = Mode::Normal;
                        self.set_status("bulk rename cancelled", false);
                    }
                    _ => {}
                }
                return;
            }
            Mode::Confirm(c) => {
                let c = c.clone();
                self.mode = Mode::Normal;
                if matches!(p.key, Key::Char('y') | Key::Char('Y') | Key::Enter) {
                    match c {
                        Confirm::Trash(paths) => {
                            self.effects.push(Effect::Trash(paths));
                            self.clear_selection();
                        }
                        Confirm::Delete(paths) => {
                            self.effects.push(Effect::Delete(paths));
                            self.clear_selection();
                        }
                        Confirm::BulkRename(_) => {}
                    }
                } else {
                    self.set_status("cancelled", false);
                }
                return;
            }
            Mode::Normal => {}
        }
        if let Some(aw) = self.awaiting.take() {
            self.clear_status();
            match p.key {
                Key::Char(c) if !p.ctrl && !p.alt && c != ' ' => self.mark(aw, c),
                _ => self.set_status("cancelled", false),
            }
            return;
        }
        let tok = token(&p);
        if tok == "<Esc>" && !self.seq.is_empty() {
            self.seq.clear();
            return;
        }
        self.seq.push(tok);
        match self.keymap.lookup(&self.seq) {
            Lookup::Action(a) => {
                let a = a.clone();
                self.seq.clear();
                self.act(a);
            }
            Lookup::Prefix => {}
            Lookup::None => self.seq.clear(),
        }
    }

    fn mark(&mut self, aw: Await, c: char) {
        match aw {
            Await::Mark => {
                if self.cwd().as_os_str().is_empty() {
                    return self.set_status("This PC cannot be bookmarked", true);
                }
                self.marks.insert(c, self.cwd().to_path_buf());
                self.effects.push(Effect::SaveMarks);
                self.set_status(format!("bookmark '{c} → {}", self.cwd().display()), false);
            }
            Await::Jump if c == '\'' => self.history(false),
            Await::Jump => match self.marks.get(&c).cloned() {
                Some(p) => self.cd(p, None, true),
                None => self.set_status(format!("no bookmark '{c}"), true),
            },
        }
        self.request();
    }

    /// Carry out an action.
    pub fn act(&mut self, a: Action) {
        let rows = self.rows as isize;
        let here = !self.cwd().as_os_str().is_empty();
        if find::is_find(self.cwd())
            && matches!(
                a,
                Action::Paste | Action::PasteForce | Action::Create | Action::BulkRename | Action::Compress | Action::Extract
            )
        {
            return self.set_status("search results: open, copy, cut, rename and delete work here; gf goes to the folder", true);
        }
        if sftp::is_remote(self.cwd()) && matches!(a, Action::BulkRename | Action::Compress | Action::Extract | Action::FindHere) {
            return self.set_status("on a server: bulk rename, packing, unpacking and file search are not available", true);
        }
        if self.in_archive(self.cwd())
            && matches!(
                a,
                Action::Cut | Action::Paste | Action::PasteForce | Action::Trash | Action::Delete | Action::Create | Action::Rename | Action::BulkRename | Action::Compress
            )
        {
            return self.read_only();
        }
        match a {
            Action::Down => self.move_cursor(1),
            Action::Up => self.move_cursor(-1),
            Action::HalfDown => self.move_cursor((rows / 2).max(1)),
            Action::HalfUp => self.move_cursor(-(rows / 2).max(1)),
            Action::PageDown => self.move_cursor(rows.max(1)),
            Action::PageUp => self.move_cursor(-rows.max(1)),
            Action::Top => self.move_cursor(isize::MIN / 2),
            Action::Bottom => self.move_cursor(isize::MAX / 2),
            Action::Parent => self.go_parent(),
            Action::Enter => self.enter(true, true),
            Action::Open => self.enter(true, false),
            Action::OpenWith => {
                if let Some(p) = self.hovered().filter(|e| !e.dir).map(|e| entry::child(self.cwd(), &e.name)) {
                    self.effects.push(Effect::OpenWith(p));
                }
            }
            Action::Back => self.history(false),
            Action::Forward => self.history(true),
            Action::ToggleSelect => {
                if let Some(p) = self.hovered_path() {
                    let t = &mut self.tabs[self.cur];
                    if !t.selected.remove(&p) {
                        t.selected.insert(p);
                    }
                    self.move_cursor(1);
                }
            }
            Action::Visual | Action::VisualUnset => {
                let want = a == Action::Visual;
                match self.tab().visual {
                    Some((_, s)) if s == want => self.commit_visual(),
                    _ => {
                        self.commit_visual();
                        let c = self.tab().cursor;
                        self.tabs[self.cur].visual = Some((c, want));
                    }
                }
            }
            Action::SelectAll => {
                let paths: Vec<PathBuf> = (0..self.tab().shown.len()).filter_map(|i| self.path_at(i)).collect();
                self.tabs[self.cur].selected.extend(paths);
            }
            Action::InvertSelect => {
                self.commit_visual();
                let paths: Vec<PathBuf> = (0..self.tab().shown.len()).filter_map(|i| self.path_at(i)).collect();
                let t = &mut self.tabs[self.cur];
                for p in paths {
                    if !t.selected.remove(&p) {
                        t.selected.insert(p);
                    }
                }
            }
            Action::Escape => {
                let t = &self.tabs[self.cur];
                if t.visual.is_some() {
                    self.commit_visual();
                } else if !t.filter.is_empty() {
                    self.tabs[self.cur].filter.clear();
                    self.rebuild(self.cur);
                } else if !t.selected.is_empty() {
                    self.tabs[self.cur].selected.clear();
                }
                self.clear_status();
            }
            Action::Copy | Action::Cut => {
                let cut = a == Action::Cut;
                let paths: Vec<PathBuf> = self.targets().into_iter().filter(|p| entry::parent(p).is_some_and(|x| !x.as_os_str().is_empty())).collect();
                if paths.is_empty() {
                    return self.set_status("nothing to copy", true);
                }
                let n = paths.len();
                self.yank = Some(Yank { paths: paths.clone(), cut });
                self.effects.push(Effect::Yank { paths, cut });
                self.clear_selection();
                self.set_status(format!("{} {}", plural(n, "item", "items"), if cut { "cut" } else { "copied" }), false);
            }
            Action::Paste | Action::PasteForce => {
                if !here {
                    return self.set_status("cannot paste into This PC", true);
                }
                self.effects.push(Effect::Paste { dst: self.cwd().to_path_buf(), force: a == Action::PasteForce });
            }
            Action::Unyank => {
                if self.yank.take().is_some() {
                    self.effects.push(Effect::Unyank);
                }
            }
            Action::Trash | Action::Delete => {
                let paths: Vec<PathBuf> = self
                    .targets()
                    .into_iter()
                    .filter(|p| entry::parent(p).is_some_and(|x| !x.as_os_str().is_empty()) && !sftp::is_home(p))
                    .collect();
                if paths.is_empty() {
                    return self.set_status("nothing to delete", true);
                }
                // a server has no Recycle Bin: dd there deletes for good, so it always asks as D does
                if a == Action::Delete || paths.iter().any(|p| sftp::is_remote(p)) {
                    self.mode = Mode::Confirm(Confirm::Delete(paths));
                } else if self.confirm_trash {
                    self.mode = Mode::Confirm(Confirm::Trash(paths));
                } else {
                    self.effects.push(Effect::Trash(paths));
                    self.clear_selection();
                }
            }
            Action::Create => {
                if !here {
                    return self.set_status("cannot create files in This PC", true);
                }
                self.start_input(InputKind::Create, String::new(), None);
            }
            Action::Rename if self.tab().selected.len() > 1 || self.tab().visual.is_some() => self.act(Action::BulkRename),
            Action::FindAll | Action::FindHere => {
                let scope = if a == Action::FindHere { self.find_scope() } else { None };
                if scope.as_deref().is_some_and(|p| self.in_archive(p)) {
                    return self.set_status("search does not look inside archives", true);
                }
                let q = find::get(self.cwd()).map(|(q, _)| q).unwrap_or_default();
                self.start_input(InputKind::Find(scope), q, None);
            }
            Action::Reveal => {
                if let Some(p) = self.hovered_path()
                    && let Some(dir) = entry::parent(&p)
                {
                    self.cd(dir, Some(entry::name_of(&p)), true);
                }
            }
            Action::BulkRename => {
                if !here {
                    return self.set_status("drives cannot be renamed here", true);
                }
                let paths = self.targets();
                if paths.is_empty() {
                    return;
                }
                self.mode = Mode::Confirm(Confirm::BulkRename(paths.clone()));
                self.effects.push(Effect::BulkRename(paths));
            }
            Action::Extract => {
                let paths = self.targets();
                if paths.is_empty() {
                    return;
                }
                let cwd = self.cwd().to_path_buf();
                if self.in_archive(&cwd) {
                    let Some(dst) = self.archive_home(&cwd) else { return };
                    self.set_status(format!("extracting into {}…", dst.display()), false);
                    self.effects.push(Effect::Extract { paths, dst });
                } else {
                    let archives: Vec<PathBuf> = paths.into_iter().filter(|p| archive::is_archive_name(&entry::name_of(p))).collect();
                    if archives.is_empty() {
                        return self.set_status("nothing to extract: select archives (zip, 7z, rar, tar…)", true);
                    }
                    self.clear_selection();
                    self.effects.push(Effect::Extract { paths: archives, dst: cwd });
                }
            }
            Action::Compress => {
                if !here {
                    return self.set_status("cannot create files in This PC", true);
                }
                let paths = self.targets();
                if paths.is_empty() {
                    return;
                }
                let base = if paths.len() == 1 {
                    let n = entry::name_of(&paths[0]);
                    let is_dir = self.hovered().is_some_and(|e| e.dir && e.name == n);
                    n[..entry::stem_len(&n, is_dir)].to_string()
                } else {
                    entry::name_of(self.cwd())
                };
                let text = format!("{base}.zip");
                let edit = Edit { cur: text.len(), anchor: Some(base.len() + 1) };
                self.start_input(InputKind::Compress(paths), text, Some(edit));
            }
            Action::Rename => {
                if !here {
                    return self.set_status("drives cannot be renamed here", true);
                }
                if let Some(e) = self.hovered().cloned() {
                    let path = entry::child(self.cwd(), &e.name);
                    let name = entry::name_of(&path);
                    let stem = entry::stem_len(&name, e.dir);
                    self.start_input(InputKind::Rename(path), name, Some(Edit { cur: stem, anchor: Some(0) }));
                }
            }
            Action::Undo => self.effects.push(Effect::Undo),
            Action::Search => self.start_input(InputKind::Search, String::new(), None),
            Action::SearchNext | Action::SearchPrev => {
                let q = self.search.clone();
                if q.is_empty() {
                    return self.set_status("no search yet: press /", true);
                }
                let d = if a == Action::SearchNext { 1 } else { -1 };
                let start = self.tab().cursor;
                if !self.find(&q, start, d, false) {
                    self.set_status(format!("not found: {q}"), true);
                }
            }
            Action::Filter => {
                let f = self.tab().filter.clone();
                self.start_input(InputKind::Filter, f, None);
            }
            Action::ToggleHidden => {
                self.show_hidden = !self.show_hidden;
                for ti in 0..self.tabs.len() {
                    self.rebuild(ti);
                }
                self.set_status(if self.show_hidden { "hidden files shown" } else { "hidden files hidden" }, false);
            }
            Action::SortBy(by, rev) => self.set_sort(Sort { by, reverse: rev }),
            Action::CopyPath | Action::CopyDir | Action::CopyName | Action::CopyStem => {
                let text = match a {
                    Action::CopyDir => self.cwd().display().to_string(),
                    _ => {
                        let t = self.targets();
                        t.iter()
                            .map(|p| match a {
                                Action::CopyName => entry::name_of(p),
                                Action::CopyStem => {
                                    let n = entry::name_of(p);
                                    let is_dir = self.hovered().is_some_and(|e| e.dir && entry::name_of(p) == e.name);
                                    n[..entry::stem_len(&n, is_dir)].to_string()
                                }
                                _ => p.display().to_string(),
                            })
                            .collect::<Vec<_>>()
                            .join("\r\n")
                    }
                };
                if !text.is_empty() {
                    self.set_status(format!("copied: {}", text.lines().next().unwrap_or("")), false);
                    self.effects.push(Effect::CopyText(text));
                }
            }
            Action::Go(place) => {
                if place == "drives" {
                    self.cd(PathBuf::new(), None, true);
                } else if let Some(p) = self.places.get(&place).cloned() {
                    self.cd(p, None, true);
                } else {
                    self.set_status(format!("unknown place \"{place}\""), true);
                }
            }
            Action::NewTab => self.new_tab(None),
            Action::CloseTab => {
                if self.tabs.len() == 1 {
                    self.quit = true;
                } else {
                    self.tabs.remove(self.cur);
                    self.cur = self.cur.min(self.tabs.len() - 1);
                }
            }
            Action::Quit => self.quit = true,
            Action::NextTab => self.cur = (self.cur + 1) % self.tabs.len(),
            Action::PrevTab => self.cur = (self.cur + self.tabs.len() - 1) % self.tabs.len(),
            Action::Tab(n) => {
                if n < self.tabs.len() {
                    self.cur = n;
                }
            }
            Action::Command => self.start_input(InputKind::Command, String::new(), None),
            Action::Terminal | Action::TerminalAdmin => {
                let dir = if here { self.cwd().to_path_buf() } else { self.places.get("home").cloned().unwrap_or_default() };
                self.effects.push(Effect::Terminal { dir, admin: a == Action::TerminalAdmin });
            }
            Action::Properties => {
                if let Some(p) = self.hovered_path() {
                    self.effects.push(Effect::Properties(p));
                }
            }
            Action::Help => self.help = true,
            Action::Refresh => {
                let w = self.watched();
                for p in w {
                    self.reload(&p);
                }
                self.peeks.clear();
                self.effects.push(Effect::Refresh);
            }
            Action::MarkSet => {
                self.awaiting = Some(Await::Mark);
                self.set_status("bookmark: press a letter", false);
            }
            Action::MarkJump => {
                self.awaiting = Some(Await::Jump);
                let list: Vec<String> = self.marks.iter().map(|(k, v)| format!("'{k} {}", entry::name_of(v))).collect();
                self.set_status(if list.is_empty() { "no bookmarks yet (m<letter> sets one)".to_string() } else { list.join("   ") }, false);
            }
            Action::Cd(p) => {
                let p = self.expand_path(&p);
                self.cd(p, None, true);
            }
            Action::Exec(cmd) => {
                let cmd = self.fill(&cmd);
                self.effects.push(Effect::Exec(cmd));
            }
            Action::Nothing => {}
        }
        self.request();
    }

    /// {path}, {dir}, {name}, {paths} in a command.
    fn fill(&mut self, tpl: &str) -> String {
        let path = self.hovered_path().map(|p| p.display().to_string()).unwrap_or_default();
        let name = self.hovered().map(|e| e.name.clone()).unwrap_or_default();
        let dir = self.cwd().display().to_string();
        let paths = if tpl.contains("{paths}") {
            self.targets().iter().map(|p| format!("\"{}\"", p.display())).collect::<Vec<_>>().join(" ")
        } else {
            String::new()
        };
        tpl.replace("{paths}", &paths).replace("{path}", &path).replace("{dir}", &dir).replace("{name}", &name)
    }

    fn new_tab(&mut self, at: Option<PathBuf>) {
        if self.tabs.len() >= 9 {
            return self.set_status("at most 9 tabs", true);
        }
        let (cwd, want) = match at {
            Some(p) => (p, None),
            None => (self.cwd().to_path_buf(), self.hovered().map(|e| e.name.clone())),
        };
        self.tabs.insert(self.cur + 1, Tab { cwd, want, ..Default::default() });
        self.cur += 1;
        self.refresh_tab(self.cur);
    }

    fn set_sort(&mut self, s: Sort) {
        for ti in 0..self.tabs.len() {
            if self.tabs[ti].want.is_none() {
                self.tabs[ti].want = self.hovered_name(ti);
            }
        }
        self.sort = s;
        for (p, l) in self.cache.iter_mut() {
            sort_listing(p, &mut l.entries, s);
        }
        for ti in 0..self.tabs.len() {
            self.refresh_tab(ti);
        }
        let dir = match (s.by, s.reverse) {
            (SortBy::Name | SortBy::Ext, false) | (SortBy::Modified | SortBy::Size, true) => "↑",
            _ => "↓",
        };
        self.set_status(format!("sorted by {} {dir}", s.by.label()), false);
    }

    /// Move the cursor to the next match of `q` from `start` in direction `d`.
    fn find(&mut self, q: &str, start: usize, d: isize, include_start: bool) -> bool {
        let names: Vec<String> = self.shown().iter().map(|e| e.name.clone()).collect();
        let n = names.len() as isize;
        for k in 0..n {
            let step = if include_start { k } else { k + 1 };
            let i = (start as isize + d * step).rem_euclid(n.max(1)) as usize;
            if matches(&names[i], q) {
                self.tabs[self.cur].cursor = i;
                let rows = self.rows;
                fix_scroll(&mut self.tabs[self.cur], rows);
                return true;
            }
        }
        false
    }

    // ---------- input line ----------

    fn start_input(&mut self, kind: InputKind, text: String, edit: Option<Edit>) {
        let mut e = Edit::default();
        e.reset(&text);
        let edit = edit.unwrap_or(e);
        let origin = self.tab().cursor;
        self.mode = Mode::Input(Input { kind, text, edit, origin });
    }

    /// Prompt, text and cursor of the input line.
    pub fn input(&self) -> Option<(&'static str, &Input)> {
        let Mode::Input(i) = &self.mode else { return None };
        let label = match i.kind {
            InputKind::Search => "find:",
            InputKind::Filter => "filter:",
            InputKind::Rename(_) => "rename:",
            InputKind::Create => "create:",
            InputKind::Command => ":",
            InputKind::Compress(_) => "pack into:",
            InputKind::Find(None) => "search drives:",
            InputKind::Find(Some(_)) => "search here:",
        };
        Some((label, i))
    }

    /// Editing keys of the input line (WM_KEYDOWN); text comes through `input_char`.
    pub fn input_key(&mut self, vk: VIRTUAL_KEY, ctrl: bool, shift: bool, get: impl FnOnce() -> Option<String>, set: impl FnOnce(&str)) {
        let Mode::Input(inp) = &mut self.mode else { return };
        let kind = inp.kind.clone();
        match vk {
            VK_RETURN => self.submit(),
            VK_ESCAPE => self.cancel_input(),
            VK_UP | VK_DOWN if kind == InputKind::Filter => {
                self.move_cursor(if vk == VK_DOWN { 1 } else { -1 });
                self.request();
            }
            VK_UP | VK_DOWN if kind == InputKind::Search => {
                let q = inp.text.clone();
                let start = self.tab().cursor;
                self.find(&q, start, if vk == VK_DOWN { 1 } else { -1 }, false);
                self.request();
            }
            _ => {
                if inp.edit.key(&mut inp.text, vk, ctrl, shift, get, set) == Outcome::Changed {
                    self.input_changed();
                }
            }
        }
    }

    /// A typed character of the input line (WM_CHAR). Backspace on an empty line leaves it.
    pub fn input_char(&mut self, c: char) {
        let Mode::Input(inp) = &mut self.mode else { return };
        match c {
            '\u{8}' | '\u{7f}' => {
                if inp.text.is_empty() {
                    return self.cancel_input();
                }
                inp.edit.backspace(&mut inp.text, c == '\u{7f}');
            }
            c if (c as u32) < 32 => return,
            c => inp.edit.insert(&mut inp.text, c.encode_utf8(&mut [0; 4])),
        }
        self.input_changed();
    }

    fn input_changed(&mut self) {
        let Mode::Input(inp) = &self.mode else { return };
        let (kind, text, origin) = (inp.kind.clone(), inp.text.clone(), inp.origin);
        match kind {
            InputKind::Search => {
                if !text.is_empty() && !self.find(&text, origin, 1, true) {
                    self.tabs[self.cur].cursor = origin;
                }
            }
            InputKind::Filter => {
                self.tabs[self.cur].filter = text;
                self.rebuild(self.cur);
            }
            _ => {}
        }
        self.request();
    }

    fn cancel_input(&mut self) {
        let Mode::Input(inp) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
        match inp.kind {
            InputKind::Search => {
                self.tabs[self.cur].cursor = inp.origin;
                let rows = self.rows;
                fix_scroll(&mut self.tabs[self.cur], rows);
            }
            InputKind::Filter => {
                self.tabs[self.cur].filter.clear();
                self.rebuild(self.cur);
            }
            _ => {}
        }
        self.request();
    }

    fn submit(&mut self) {
        let Mode::Input(inp) = std::mem::replace(&mut self.mode, Mode::Normal) else { return };
        let text = inp.text.trim().to_string();
        match inp.kind {
            InputKind::Search => {
                if !text.is_empty() {
                    self.search = text;
                }
            }
            InputKind::Filter => {
                if !text.is_empty() {
                    self.set_status(format!("filter: {text}  (Esc clears)"), false);
                }
            }
            InputKind::Rename(from) => {
                let old = entry::name_of(&from);
                if text.is_empty() || text == old {
                    return;
                }
                if let Err(e) = entry::valid_name(&text).and_then(|_| if text.contains(['\\', '/']) { Err("a name cannot contain \\ or /".into()) } else { Ok(()) }) {
                    return self.set_status(e, true);
                }
                let to = from.parent().map(|p| p.join(&text)).unwrap_or_else(|| PathBuf::from(&text));
                self.tabs[self.cur].want = Some(text);
                self.effects.push(Effect::Rename { from, to });
            }
            InputKind::Create => self.create(&text),
            InputKind::Command => self.command(&text),
            InputKind::Compress(paths) => self.compress(paths, &text),
            InputKind::Find(scope) => self.find_files(&text, scope),
        }
        self.request();
    }

    fn create(&mut self, text: &str) {
        if text.is_empty() {
            return;
        }
        let dir = text.ends_with(['\\', '/']);
        let rel = text.trim_end_matches(['\\', '/']).replace('/', "\\");
        for part in rel.split('\\') {
            if let Err(e) = entry::valid_name(part) {
                return self.set_status(e, true);
            }
        }
        let first = rel.split('\\').next().unwrap_or("").to_string();
        self.tabs[self.cur].want = Some(first);
        self.effects.push(Effect::Create { path: self.cwd().join(&rel), dir });
    }

    fn compress(&mut self, paths: Vec<PathBuf>, text: &str) {
        if text.is_empty() {
            return;
        }
        if let Err(e) = entry::valid_name(text) {
            return self.set_status(e, true);
        }
        let lower = text.to_lowercase();
        let name = if archive::CREATE_EXTS.iter().any(|e| lower.ends_with(&format!(".{e}"))) { text.to_string() } else { format!("{text}.zip") };
        self.tabs[self.cur].want = Some(name.clone());
        self.clear_selection();
        self.set_status(format!("packing {}…", name), false);
        self.effects.push(Effect::Compress { paths, dst: self.cwd().join(name) });
    }

    /// `:` commands.
    fn command(&mut self, text: &str) {
        let (cmd, arg) = match text.split_once(char::is_whitespace) {
            Some((c, a)) => (c, a.trim()),
            None => (text, ""),
        };
        if let Some(rest) = text.strip_prefix('!') {
            let cmd = self.fill(rest.trim());
            self.effects.push(Effect::Exec(cmd));
            return;
        }
        match cmd {
            "" => {}
            "q" | "q!" | "quit" | "qa" | "wq" | "x" => self.quit = true,
            "cd" | "e" | "edit" => {
                let p = if arg.is_empty() { self.places.get("home").cloned().unwrap_or_default() } else { self.expand_path(arg) };
                self.cd(p, None, true);
            }
            "mkdir" | "md" if !arg.is_empty() => self.create(&format!("{arg}\\")),
            "touch" | "new" if !arg.is_empty() => self.create(arg),
            "tab" | "tabnew" | "tabe" => {
                let p = (!arg.is_empty()).then(|| self.expand_path(arg));
                self.new_tab(p);
            }
            "hidden" => self.act(Action::ToggleHidden),
            "sort" => {
                let mut it = arg.split_whitespace();
                let by = match it.next().unwrap_or("name") {
                    "name" | "n" => SortBy::Name,
                    "modified" | "date" | "time" | "m" => SortBy::Modified,
                    "size" | "s" => SortBy::Size,
                    "ext" | "extension" | "e" => SortBy::Ext,
                    other => return self.set_status(format!("sort: unknown key \"{other}\" (name, modified, size, ext)"), true),
                };
                let rev = it.next().is_some_and(|r| matches!(r, "rev" | "reverse" | "-r" | "desc"));
                self.set_sort(Sort { by, reverse: rev });
            }
            "term" | "terminal" => self.act(Action::Terminal),
            "sudo" => self.act(Action::TerminalAdmin),
            "open" => self.act(Action::Open),
            "props" | "properties" => self.act(Action::Properties),
            "exec" | "run" if !arg.is_empty() => {
                let c = self.fill(arg);
                self.effects.push(Effect::Exec(c));
            }
            "help" | "h" => self.help = true,
            "undo" | "u" => self.effects.push(Effect::Undo),
            "extract" | "unpack" => self.act(Action::Extract),
            "zip" | "pack" | "compress" | "7z" | "tar" if arg.is_empty() => self.act(Action::Compress),
            "zip" | "pack" | "compress" | "7z" | "tar" => {
                if self.in_archive(self.cwd()) {
                    return self.read_only();
                }
                let paths = self.targets();
                let name = match cmd {
                    "7z" | "tar" if !arg.contains('.') => format!("{arg}.{}", if cmd == "7z" { "7z" } else { "tar.gz" }),
                    _ => arg.to_string(),
                };
                if !paths.is_empty() {
                    self.compress(paths, &name);
                }
            }
            "rename" | "bulk-rename" | "br" => self.act(Action::BulkRename),
            "find" | "search" | "locate" | "fd" if arg.is_empty() => self.act(Action::FindAll),
            "find" | "search" | "locate" | "fd" => self.find_files(arg, None),
            "findhere" | "fh" | "grep" if arg.is_empty() => self.act(Action::FindHere),
            "findhere" | "fh" | "grep" => {
                let scope = self.find_scope();
                self.find_files(arg, scope);
            }
            _ if crate::shell::launcher_cfg::path_like(text) => {
                let p = self.expand_path(text);
                self.cd(p, None, true);
            }
            _ => self.set_status(format!("unknown command \"{cmd}\" (:help lists the keys)"), true),
        }
    }

    // ---------- mouse ----------

    pub fn click_row(&mut self, idx: usize) {
        if idx < self.tab().shown.len() {
            self.tabs[self.cur].cursor = idx;
            let rows = self.rows;
            fix_scroll(&mut self.tabs[self.cur], rows);
            self.request();
        }
    }

    pub fn open_row(&mut self, idx: usize) {
        self.click_row(idx);
        self.act(Action::Enter);
    }

    /// A click on an entry of the parent column.
    pub fn click_parent(&mut self, name: &str, dir: bool) {
        let Some(par) = entry::parent(self.cwd()) else { return };
        if dir {
            self.cd(entry::child(&par, name), None, true);
        } else {
            self.cd(par, Some(name.to_string()), true);
        }
        self.request();
    }

    /// A click on a place of the places panel.
    pub fn click_place(&mut self, p: PathBuf) {
        if self.in_input() {
            return;
        }
        self.cd(p, None, true);
        self.request();
    }

    /// A click on an entry of the preview column (the hovered folder).
    pub fn click_preview(&mut self, name: &str) {
        let Some(e) = self.hovered().filter(|e| e.dir).cloned() else { return };
        let p = entry::child(self.cwd(), &e.name);
        self.cd(p, Some(name.to_string()), true);
        self.request();
    }

    pub fn scroll(&mut self, d: isize) {
        self.move_cursor(d);
        self.request();
    }

    pub fn switch_tab(&mut self, i: usize) {
        if i < self.tabs.len() {
            self.cur = i;
            self.request();
        }
    }

    /// After a paste of cut files: the clipboard is empty now.
    pub fn yank_done(&mut self) {
        self.yank = None;
    }

    /// Mode name for the status line.
    pub fn mode_label(&self) -> &'static str {
        match &self.mode {
            Mode::Normal => match self.tab().visual {
                Some((_, true)) => "VISUAL",
                Some((_, false)) => "UNSET",
                None => "NORMAL",
            },
            Mode::Input(i) => match i.kind {
                InputKind::Search => "FIND",
                InputKind::Filter => "FILTER",
                InputKind::Rename(_) => "RENAME",
                InputKind::Create => "CREATE",
                InputKind::Command => "COMMAND",
                InputKind::Compress(_) => "PACK",
                InputKind::Find(_) => "SEARCH",
            },
            Mode::Confirm(Confirm::BulkRename(_)) => "RENAME",
            Mode::Confirm(_) => "CONFIRM",
        }
    }

    /// "the folder" / "the file", from the listing it was picked in: a folder takes everything inside with it.
    fn kind_of(&self, p: &Path) -> &'static str {
        let dir = entry::parent(p)
            .and_then(|d| self.cache.get(&d))
            .and_then(|l| l.entries.iter().find(|e| e.name.eq_ignore_ascii_case(&entry::name_of(p))))
            .map(|e| e.dir);
        match dir {
            Some(true) => "the folder",
            Some(false) => "the file",
            None => "",
        }
    }

    /// Question for the confirmation mode.
    pub fn confirm_text(&self) -> Option<String> {
        match &self.mode {
            Mode::Confirm(Confirm::Trash(p)) => Some(match p.as_slice() {
                [one] => format!("Move {} \"{}\" to the Recycle Bin? y / n", self.kind_of(one), entry::name_of(one)),
                v => format!("Move {} to the Recycle Bin? y / n", plural(v.len(), "item", "items")),
            }),
            Mode::Confirm(Confirm::Delete(p)) => {
                let what = match p.as_slice() {
                    [one] => format!("{} \"{}\"", self.kind_of(one), entry::name_of(one)),
                    v => plural(v.len(), "item", "items"),
                };
                let server = if p.iter().any(|x| sftp::is_remote(x)) { " (a server has no Recycle Bin)" } else { "" };
                Some(format!("Delete {what} permanently{server}? y / n"))
            }
            Mode::Confirm(Confirm::BulkRename(p)) => Some(match &self.status {
                Some(st) if st.error => format!("{} · fix the file and press Enter again, Esc cancels", st.text),
                _ => format!("edit the {} in the editor and save it, then Enter here renames · Esc cancels", plural(p.len(), "name", "names")),
            }),
            _ => None,
        }
    }
}

pub fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::files::keys::Keymap;

    fn p(s: &str) -> PathBuf {
        PathBuf::from(s)
    }

    fn model() -> Model {
        let (k, _) = Keymap::build(&HashMap::new());
        let mut m = Model::new(p("C:\\w"), None, k);
        m.places.insert("home".into(), p("C:\\Users\\me"));
        m.places.insert("downloads".into(), p("C:\\Users\\me\\Downloads"));
        let fx = vec![
            Entry::folder("src"),
            Entry::folder("docs"),
            Entry::file("b.txt", 20),
            Entry::file("a.md", 300),
            Entry { hidden: true, ..Entry::file(".secret", 1) },
        ];
        m.listed(p("C:\\w"), Ok(fx));
        m.listed(p("C:\\"), Ok(vec![Entry::folder("w"), Entry::folder("Windows")]));
        m.take_effects();
        m
    }

    #[test]
    fn server_folders() {
        let (k, _) = Keymap::build(&HashMap::new());
        let home = sftp::home("rpi");
        let mut m = Model::new(home.clone(), None, k);
        m.listed(home.clone(), Ok(vec![Entry::folder("docs"), Entry::file("notes.txt", 5)]));
        m.take_effects();
        // dd there deletes for good: it asks as D does, even without confirm_trash
        m.confirm_trash = false;
        keys(&mut m, "jdd");
        assert_eq!(m.mode_label(), "CONFIRM");
        assert!(m.confirm_text().is_some_and(|t| t.contains("permanently") && t.contains("no Recycle Bin")), "{:?}", m.confirm_text());
        keys(&mut m, "y");
        assert!(m.take_effects().contains(&Effect::Delete(vec![home.join("notes.txt")])));
        // things a server cannot do are refused with a message
        m.act(Action::BulkRename);
        assert!(m.status.as_ref().is_some_and(|s| s.error && s.text.contains("server")));
        // a typed server path
        assert_eq!(m.expand_path("sftp://rpi/var/log"), PathBuf::from(r"sftp:rpi\var\log"));
        // an archive on a server opens as a file (a local copy), not as a folder
        assert!(!m.is_archive_here(&Entry::file("backup.zip", 10)));
        let root = sftp::root("rpi");
        m.listed(root.clone(), Ok(vec![Entry::folder("etc")]));
        assert!(entry::parent(&root).is_some_and(|p| p.as_os_str().is_empty()), "the root's parent is This PC");
    }

    fn keys(m: &mut Model, s: &str) {
        for c in s.chars() {
            m.press(Press::ch(c));
        }
    }

    fn typing(m: &mut Model, s: &str) {
        for c in s.chars() {
            m.input_char(c);
        }
    }

    fn enter(m: &mut Model) {
        m.input_key(VK_RETURN, false, false, || None, |_| {});
    }

    fn hovered(m: &Model) -> String {
        m.hovered().map(|e| e.name.clone()).unwrap_or_default()
    }

    #[test]
    fn archives_are_read_only_folders() {
        let dir = std::env::temp_dir().join(format!("tessel-files-model-arch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pack.zip"), b"PK").unwrap();
        let (k, _) = Keymap::build(&HashMap::new());
        let mut m = Model::new(dir.clone(), None, k);
        m.listed(dir.clone(), Ok(vec![Entry::file("pack.zip", 2), Entry::file("zz.txt", 1)]));
        let zip = dir.join("pack.zip");
        assert!(m.take_effects().contains(&Effect::List(zip.clone())), "a hovered archive is listed for the preview");
        keys(&mut m, "l");
        assert_eq!(m.cwd(), zip.as_path());
        m.listed(zip.clone(), Ok(vec![Entry::file("in.txt", 5), Entry::folder("sub")]));
        m.take_effects();
        for k in ["D", "d", "x", "r", "a", "Z", "p"] {
            keys(&mut m, k);
            assert!(m.status.as_ref().is_some_and(|s| s.error && s.text.contains("read-only")), "{k} is refused");
            assert!(m.take_effects().iter().all(|e| matches!(e, Effect::List(_) | Effect::Peek(_))), "{k}: no changes");
            m.mode = Mode::Normal;
        }
        keys(&mut m, "G");
        m.take_effects();
        keys(&mut m, "E");
        assert_eq!(m.take_effects(), vec![Effect::Extract { paths: vec![zip.join("in.txt")], dst: dir.clone() }]);
        keys(&mut m, "y");
        assert!(matches!(m.take_effects().as_slice(), [Effect::Yank { cut: false, .. }]), "copying out is allowed");
        keys(&mut m, "h");
        assert_eq!(hovered(&m), "pack.zip");
        m.take_effects();
        keys(&mut m, "E");
        assert_eq!(m.take_effects(), vec![Effect::Extract { paths: vec![zip.clone()], dst: dir.clone() }]);
        keys(&mut m, "Z");
        assert_eq!(m.input().map(|(_, i)| i.text.clone()).as_deref(), Some("pack.zip"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn search_results() {
        let (k, _) = Keymap::build(&HashMap::new());
        let home = PathBuf::from("C:\\Users\\me");
        let mut m = Model::new(home.clone(), None, k);
        m.act(Action::FindHere);
        assert!(matches!(m.input(), Some(("search here:", _))));
        m.cancel_input();
        m.find_files("b", Some(home.clone()));
        let f = m.cwd().to_path_buf();
        assert!(find::is_find(&f));
        assert!(m.take_effects().iter().any(|e| matches!(e, Effect::List(p) if *p == f)));
        m.listed(f.clone(), Ok(vec![Entry::file("D:\\a\\zz.txt", 1), Entry::file("D:\\a\\b.txt", 2)]));
        assert_eq!(hovered(&m), "D:\\a\\zz.txt", "relevance order is kept");
        assert_eq!(m.hovered_path(), Some(PathBuf::from("D:\\a\\zz.txt")));
        m.act(Action::Paste);
        assert!(m.status.as_ref().is_some_and(|s| s.error && s.text.starts_with("search results")));
        m.act(Action::Rename);
        assert!(matches!(m.input(), Some(("rename:", i)) if i.text == "zz.txt"));
        m.cancel_input();
        // F in the results searches the same folder again, with the query to edit
        m.act(Action::FindHere);
        assert!(matches!(m.input(), Some(("search here:", i)) if i.text == "b" && matches!(&i.kind, InputKind::Find(Some(p)) if *p == home)));
        m.cancel_input();
        m.act(Action::Reveal);
        assert_eq!(m.cwd(), Path::new("D:\\a"));
        assert_eq!(m.tab().want.as_deref(), Some("zz.txt"));
        m.act(Action::Back);
        assert_eq!(m.cwd(), f.as_path());
        m.act(Action::Parent);
        assert_eq!(m.cwd(), home.as_path(), "the parent of the results is the searched folder");
        m.command("find report");
        assert_eq!(find::get(m.cwd()), Some(("report".into(), None)));
    }

    #[test]
    fn bulk_rename_mode() {
        let mut m = model();
        keys(&mut m, "jjvj");
        m.take_effects();
        keys(&mut m, "r");
        let both = vec![p("C:\\w\\a.md"), p("C:\\w\\b.txt")];
        assert_eq!(m.take_effects(), vec![Effect::BulkRename(both.clone())]);
        assert_eq!(m.mode_label(), "RENAME");
        keys(&mut m, "j");
        assert_eq!(m.mode_label(), "RENAME", "other keys wait");
        m.press(Press { key: Key::Enter, ctrl: false, shift: false, alt: false });
        assert_eq!(m.take_effects(), vec![Effect::BulkApply(both)]);
        assert_eq!(m.mode_label(), "NORMAL");
        keys(&mut m, "jR");
        assert!(matches!(m.take_effects().as_slice(), [Effect::BulkRename(v)] if v.len() == 1));
        m.press(Press { key: Key::Esc, ctrl: false, shift: false, alt: false });
        assert!(m.take_effects().is_empty());
        assert_eq!(m.mode_label(), "NORMAL");
    }

    #[test]
    fn startup_requests() {
        let (k, _) = Keymap::build(&HashMap::new());
        let mut m = Model::new(p("C:\\w"), Some("b.txt".into()), k);
        assert_eq!(m.take_effects(), vec![Effect::List(p("C:\\w")), Effect::List(p("C:\\"))]);
        m.listed(p("C:\\w"), Ok(vec![Entry::file("a", 1), Entry::file("b.txt", 1)]));
        assert_eq!(hovered(&m), "b.txt");
        assert_eq!(m.take_effects(), vec![Effect::Peek(p("C:\\w\\b.txt"))]);
    }

    #[test]
    fn navigation() {
        let mut m = model();
        // folders first, natural order; hidden file not shown
        let names: Vec<_> = m.shown().iter().map(|e| e.name.clone()).collect();
        assert_eq!(names, ["docs", "src", "a.md", "b.txt"]);
        assert_eq!(hovered(&m), "docs");
        keys(&mut m, "jj");
        assert_eq!(hovered(&m), "a.md");
        assert!(m.take_effects().contains(&Effect::Peek(p("C:\\w\\a.md"))));
        keys(&mut m, "l");
        assert_eq!(m.take_effects(), vec![Effect::Open(p("C:\\w\\a.md"))]);
        keys(&mut m, "G");
        assert_eq!(hovered(&m), "b.txt");
        keys(&mut m, "gg");
        assert_eq!(hovered(&m), "docs");
        keys(&mut m, "jl");
        assert_eq!(m.cwd(), Path::new("C:\\w\\src"));
        m.listed(p("C:\\w\\src"), Ok(vec![Entry::file("main.rs", 1)]));
        keys(&mut m, "h");
        assert_eq!(m.cwd(), Path::new("C:\\w"));
        assert_eq!(hovered(&m), "src", "the cursor comes back to the folder we left");
        keys(&mut m, "h");
        assert_eq!(m.cwd(), Path::new("C:\\"));
        assert_eq!(hovered(&m), "w");
        keys(&mut m, "H");
        assert_eq!(m.cwd(), Path::new("C:\\w"));
        keys(&mut m, "L");
        assert_eq!(m.cwd(), Path::new("C:\\"));
        keys(&mut m, "h");
        assert_eq!(m.cwd(), Path::new(""), "above a drive root is This PC");
        keys(&mut m, "gh");
        assert_eq!(m.cwd(), Path::new("C:\\Users\\me"));
        // an unknown second key drops the sequence
        keys(&mut m, "gzj");
        assert!(m.seq.is_empty());
    }

    #[test]
    fn drag_carries_the_row_or_its_selection() {
        let mut m = model();
        // rows: docs, src, a.md, …; select docs and src
        keys(&mut m, "  ");
        assert_eq!(m.tab().selected.len(), 2);
        let mut sel = m.drag_paths(1);
        sel.sort();
        assert_eq!(sel, vec![p("C:\\w\\docs"), p("C:\\w\\src")], "a selected row drags the whole selection");
        assert_eq!(m.drag_paths(2), vec![p("C:\\w\\a.md")], "a row outside the selection drags alone");
        assert!(m.drag_paths(99).is_empty(), "nothing below the last row");
        assert_eq!(m.tab().selected.len(), 2, "dragging keeps the selection");
    }

    #[test]
    fn selection_and_yank() {
        let mut m = model();
        keys(&mut m, " ");
        assert!(m.is_selected_path(Path::new("C:\\w\\docs")));
        assert_eq!(hovered(&m), "src");
        keys(&mut m, "vj");
        assert_eq!(m.mode_label(), "VISUAL");
        assert!(m.is_selected(2, Path::new("C:\\w\\a.md")));
        m.press(Press::key(Key::Esc));
        assert_eq!(m.mode_label(), "NORMAL");
        assert_eq!(m.tab().selected.len(), 3);
        m.take_effects();
        keys(&mut m, "y");
        let fx = m.take_effects();
        assert!(matches!(&fx[0], Effect::Yank { paths, cut: false } if paths.len() == 3));
        assert!(m.tab().selected.is_empty(), "yank clears the selection");
        assert_eq!(m.yanked(Path::new("C:\\w\\src")), Some(false));
        keys(&mut m, "p");
        assert_eq!(m.take_effects(), vec![Effect::Paste { dst: p("C:\\w"), force: false }]);
        keys(&mut m, "x");
        assert!(matches!(&m.take_effects()[0], Effect::Yank { paths, cut: true } if paths == &vec![p("C:\\w\\a.md")]));
        m.press(Press::ctrl('a'));
        assert_eq!(m.tab().selected.len(), 4);
        m.press(Press::ctrl('r'));
        assert!(m.tab().selected.is_empty());
    }

    #[test]
    fn search_and_filter() {
        let mut m = model();
        keys(&mut m, "/");
        assert!(m.in_input());
        typing(&mut m, "b.t");
        assert_eq!(hovered(&m), "b.txt");
        m.input_key(VK_ESCAPE, false, false, || None, |_| {});
        assert_eq!(hovered(&m), "docs", "Esc returns to where the search started");
        keys(&mut m, "/");
        typing(&mut m, "s");
        enter(&mut m);
        assert_eq!(hovered(&m), "docs");
        keys(&mut m, "n");
        assert_eq!(hovered(&m), "src");
        keys(&mut m, "N");
        assert_eq!(hovered(&m), "docs");
        // the wrong keyboard layout still finds it: "ікс" is "src" typed in the Ukrainian layout
        keys(&mut m, "/");
        typing(&mut m, "ікс");
        assert_eq!(hovered(&m), "src");
        enter(&mut m);
        keys(&mut m, "f");
        typing(&mut m, "md");
        assert_eq!(m.shown().len(), 1);
        enter(&mut m);
        assert_eq!(m.tab().filter, "md");
        m.press(Press::key(Key::Esc));
        assert_eq!(m.shown().len(), 4);
        keys(&mut m, ".");
        assert_eq!(m.shown().len(), 5);
    }

    #[test]
    fn rename_create_delete() {
        let mut m = model();
        keys(&mut m, "jjr");
        let (_, inp) = m.input().unwrap();
        assert_eq!(inp.text, "a.md");
        assert_eq!(inp.edit.selection(), Some((0, 1)), "the name without the extension is selected");
        m.take_effects();
        typing(&mut m, "readme");
        enter(&mut m);
        assert_eq!(m.take_effects(), vec![Effect::Rename { from: p("C:\\w\\a.md"), to: p("C:\\w\\readme.md") }]);
        keys(&mut m, "r");
        m.input_key(VK_END, false, false, || None, |_| {});
        typing(&mut m, ":");
        enter(&mut m);
        assert!(m.status.as_ref().is_some_and(|s| s.error));
        assert!(m.take_effects().is_empty());
        keys(&mut m, "a");
        typing(&mut m, "new\\");
        enter(&mut m);
        assert_eq!(m.take_effects(), vec![Effect::Create { path: p("C:\\w\\new"), dir: true }]);
        keys(&mut m, "a");
        typing(&mut m, "x/y.txt");
        enter(&mut m);
        assert_eq!(m.take_effects(), vec![Effect::Create { path: p("C:\\w\\x\\y.txt"), dir: false }]);
        keys(&mut m, "D");
        assert_eq!(m.mode_label(), "CONFIRM");
        keys(&mut m, "n");
        assert!(m.take_effects().is_empty());
        keys(&mut m, "Dy");
        assert_eq!(m.take_effects(), vec![Effect::Delete(vec![p("C:\\w\\a.md")])]);
        // a single d does nothing; dd asks first, n / Esc keep the file
        keys(&mut m, "d");
        assert!(m.take_effects().is_empty());
        assert_eq!(m.mode_label(), "NORMAL");
        keys(&mut m, "d");
        assert_eq!(m.mode_label(), "CONFIRM");
        assert!(m.confirm_text().is_some_and(|t| t.contains("Recycle Bin")));
        assert!(m.take_effects().is_empty());
        keys(&mut m, "n");
        assert!(m.take_effects().is_empty());
        keys(&mut m, "ddy");
        assert_eq!(m.take_effects(), vec![Effect::Trash(vec![p("C:\\w\\a.md")])]);
        // Del asks too; without confirm_trash it goes straight to the Recycle Bin
        m.confirm_trash = false;
        keys(&mut m, "dd");
        assert_eq!(m.take_effects(), vec![Effect::Trash(vec![p("C:\\w\\a.md")])]);
        keys(&mut m, "u");
        assert_eq!(m.take_effects(), vec![Effect::Undo]);
    }

    #[test]
    fn tabs_marks_commands() {
        let mut m = model();
        keys(&mut m, "jt");
        assert_eq!((m.tabs.len(), m.cur), (2, 1));
        assert_eq!(hovered(&m), "src");
        keys(&mut m, "l1");
        assert_eq!(m.cur, 0);
        assert_eq!(m.tabs[1].cwd, p("C:\\w\\src"));
        keys(&mut m, "]");
        assert_eq!(m.cur, 1);
        keys(&mut m, "q");
        assert_eq!(m.tabs.len(), 1);
        keys(&mut m, "ma");
        assert_eq!(m.marks.get(&'a'), Some(&p("C:\\w")));
        assert!(m.take_effects().contains(&Effect::SaveMarks));
        keys(&mut m, "gd");
        assert_eq!(m.cwd(), Path::new("C:\\Users\\me\\Downloads"));
        keys(&mut m, "'a");
        assert_eq!(m.cwd(), Path::new("C:\\w"));
        keys(&mut m, "''");
        assert_eq!(m.cwd(), Path::new("C:\\Users\\me\\Downloads"));
        keys(&mut m, ":");
        typing(&mut m, "cd ..\\w\\..\\..\\Public");
        enter(&mut m);
        assert_eq!(m.cwd(), Path::new("C:\\Users\\Public"));
        keys(&mut m, ":");
        typing(&mut m, "sort size");
        enter(&mut m);
        assert_eq!(m.sort.by, SortBy::Size);
        keys(&mut m, ":");
        typing(&mut m, "bogus");
        enter(&mut m);
        assert!(m.status.as_ref().is_some_and(|s| s.error));
        keys(&mut m, ":");
        typing(&mut m, "q");
        enter(&mut m);
        assert!(m.quit);
    }

    #[test]
    fn sort_keeps_cursor() {
        let mut m = model();
        keys(&mut m, "G");
        assert_eq!(hovered(&m), "b.txt");
        keys(&mut m, ",s");
        let names: Vec<_> = m.shown().iter().map(|e| e.name.clone()).collect();
        assert_eq!(names, ["docs", "src", "a.md", "b.txt"]);
        keys(&mut m, ",S");
        let names: Vec<_> = m.shown().iter().map(|e| e.name.clone()).collect();
        assert_eq!(names, ["src", "docs", "b.txt", "a.md"]);
        assert_eq!(hovered(&m), "b.txt");
    }

    #[test]
    fn relisting_keeps_cursor() {
        let mut m = model();
        keys(&mut m, "G");
        m.listed(p("C:\\w"), Ok(vec![Entry::file("0.txt", 1), Entry::file("b.txt", 1), Entry::folder("src")]));
        assert_eq!(hovered(&m), "b.txt");
        // the hovered file is gone: the cursor stays in range
        m.listed(p("C:\\w"), Ok(vec![Entry::file("0.txt", 1)]));
        assert_eq!(hovered(&m), "0.txt");
        m.listed(p("C:\\w"), Err("Access is denied".into()));
        assert!(m.hovered().is_none());
        assert_eq!(m.listing(Path::new("C:\\w")).unwrap().error.as_deref(), Some("Access is denied"));
    }

    #[test]
    fn terminals() {
        let mut m = model();
        keys(&mut m, "!");
        assert_eq!(m.take_effects().last(), Some(&Effect::Terminal { dir: p("C:\\w"), admin: false }));
        keys(&mut m, "g!");
        assert_eq!(m.take_effects().last(), Some(&Effect::Terminal { dir: p("C:\\w"), admin: true }));
    }

    #[test]
    fn exec_placeholders() {
        let mut m = model();
        keys(&mut m, "j");
        m.act(Action::Exec("code \"{path}\" --cwd {dir} {name}".into()));
        assert_eq!(m.take_effects().last(), Some(&Effect::Exec("code \"C:\\w\\src\" --cwd C:\\w src".into())));
    }

    #[test]
    fn scrolling() {
        let (k, _) = Keymap::build(&HashMap::new());
        let mut m = Model::new(p("C:\\big"), None, k);
        m.set_rows(10);
        m.listed(p("C:\\big"), Ok((0..100).map(|i| Entry::file(&format!("f{i:03}"), 1)).collect()));
        m.press(Press::ctrl('d'));
        assert_eq!(m.tab().cursor, 5);
        keys(&mut m, "G");
        assert_eq!((m.tab().cursor, m.tab().top), (99, 90));
        keys(&mut m, "gg");
        assert_eq!((m.tab().cursor, m.tab().top), (0, 0));
        for _ in 0..8 {
            keys(&mut m, "j");
        }
        assert_eq!(m.tab().top, 2, "3 rows of context below the cursor");
    }
}
