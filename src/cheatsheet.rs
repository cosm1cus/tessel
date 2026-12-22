//! What the key cheatsheet shows: the bindings of the current config, grouped and
//! folded ("Alt + H J K L" for the four directions, "Alt + 1…9" for numbered commands).
//! Drawing is in `shell::cheatsheet`; this part is plain data so it can be tested.

use std::collections::HashMap;

use crate::config::{Command, Config, GroupCmd, Key, MonTarget, Mods, combo_label, key_label, key_by_name};
use crate::layout::Dir;

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub keys: String,
    pub what: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub title: String,
    pub rows: Vec<Row>,
}

const GROUPS: [&str; 5] = ["Windows", "Workspaces", "Layout", "Apps", "Tessel"];

/// (group, order inside the group).
fn place(c: &Command) -> (usize, u32) {
    match c {
        Command::Focus(_) => (0, 0),
        Command::FocusWindow(_) => (0, 1),
        Command::Move(_) => (0, 2),
        Command::Resize(_) => (0, 3),
        Command::MoveToMonitor(_) => (0, 4),
        Command::ToggleFloat => (0, 5),
        Command::Fullscreen => (0, 6),
        Command::Close => (0, 7),
        Command::Group(GroupCmd::Toggle) => (0, 8),
        Command::Group(GroupCmd::Next | GroupCmd::Prev) => (0, 9),
        Command::Group(GroupCmd::InOut) => (0, 10),
        Command::Group(GroupCmd::Tab(_)) => (0, 11),
        Command::Group(GroupCmd::Into(_)) => (0, 12),
        Command::Group(GroupCmd::Out) => (0, 13),
        Command::Workspace(_) => (1, 0),
        Command::WorkspacePrev => (1, 1),
        Command::WorkspaceNext => (1, 2),
        Command::MoveToWorkspace(_) => (1, 3),
        Command::MoveWorkspaceToMonitor(_) => (1, 4),
        Command::Scratchpad => (1, 5),
        Command::MoveToScratchpad => (1, 6),
        Command::Layout(_) => (2, 0),
        Command::ToggleSplit => (2, 1),
        Command::MasterRatio { .. } => (2, 2),
        Command::MasterCount { .. } => (2, 3),
        Command::Submap(_) => (2, 4),
        Command::Launcher(_) => (3, 0),
        Command::Cheatsheet => (3, 1),
        Command::Popup(_) => (3, 2),
        Command::Exec(_) => (3, 2),
        Command::ExecShell(_) => (3, 3),
        Command::Notify(_) => (3, 4),
        Command::Reload => (4, 0),
        Command::Pause => (4, 1),
        Command::Quit => (4, 2),
    }
}

/// A command that takes a direction: its description without it, and the direction.
fn directional(c: &Command) -> Option<(&'static str, Dir)> {
    Some(match c {
        Command::Focus(d) => ("focus", *d),
        Command::Move(d) => ("move window", *d),
        Command::Resize(d) => ("resize", *d),
        Command::MoveWorkspaceToMonitor(d) => ("move workspace to monitor", *d),
        Command::MoveToMonitor(MonTarget::Dir(d)) => ("move window to monitor", *d),
        Command::Group(GroupCmd::Into(d)) => ("into the group", *d),
        _ => return None,
    })
}

/// A command that takes a number 1…9: its description without it, and the number.
fn numbered(c: &Command) -> Option<(&'static str, usize)> {
    Some(match c {
        Command::Workspace(n) => ("workspace", *n),
        Command::MoveToWorkspace(n) => ("move window to workspace", *n),
        Command::MoveToMonitor(MonTarget::Index(n)) => ("move window to monitor", *n),
        Command::Group(GroupCmd::Tab(n)) => ("group tab", *n),
        _ => return None,
    })
}

fn mods_prefix(m: Mods) -> String {
    let s = combo_label(m, Key { scan: 0x39, extended: false });
    s.strip_suffix("Space").unwrap_or(&s).to_string()
}

/// Rows of one key table, folded and sorted.
fn rows(bindings: &HashMap<(Mods, Key), Command>) -> Vec<((usize, u32), Row)> {
    let mut list: Vec<(Mods, Key, &Command)> = bindings.iter().map(|((m, k), c)| (*m, *k, c)).collect();
    // a stable order: by command, then the simplest modifiers first, then the key
    let mods_rank = |m: &Mods| (m.win as u8 + m.ctrl as u8 + m.alt as u8 + m.shift as u8, m.win, m.ctrl, m.shift);
    list.sort_by(|a, b| {
        (place(a.2), a.2.describe(), mods_rank(&a.0), key_label(a.1)).cmp(&(place(b.2), b.2.describe(), mods_rank(&b.0), key_label(b.1)))
    });
    let mut used = vec![false; list.len()];
    let mut out: Vec<((usize, u32), Row)> = vec![];

    // the four directions under the same modifiers → one row ("H J K L")
    for i in 0..list.len() {
        let Some((stem, _)) = directional(list[i].2) else { continue };
        if used[i] {
            continue;
        }
        let mut found: [Option<usize>; 4] = [None; 4];
        for (j, (m, _, c)) in list.iter().enumerate() {
            if used[j] || *m != list[i].0 {
                continue;
            }
            if let Some((s, d)) = directional(c)
                && s == stem
            {
                let slot = match d {
                    Dir::Left => 0,
                    Dir::Down => 1,
                    Dir::Up => 2,
                    Dir::Right => 3,
                };
                found[slot].get_or_insert(j);
            }
        }
        if let [Some(a), Some(b), Some(c), Some(d)] = found {
            let keys: Vec<String> = [a, b, c, d].iter().map(|j| key_label(list[*j].1)).collect();
            for j in [a, b, c, d] {
                used[j] = true;
            }
            let row = Row { keys: format!("{}{}", mods_prefix(list[i].0), keys.join(" ")), what: format!("{stem} ← ↓ ↑ →") };
            out.push((place(list[i].2), row));
        }
    }

    // numbered commands on the matching digit keys, 1…n under the same modifiers → "1…n"
    for i in 0..list.len() {
        let Some((stem, _)) = numbered(list[i].2) else { continue };
        if used[i] {
            continue;
        }
        let digit = |n: usize| key_by_name(&n.to_string());
        let mut by_n: HashMap<usize, usize> = HashMap::new();
        for (j, (m, k, c)) in list.iter().enumerate() {
            if used[j] || *m != list[i].0 {
                continue;
            }
            if let Some((s, n)) = numbered(c)
                && s == stem
                && digit(n) == Some(*k)
            {
                by_n.entry(n).or_insert(j);
            }
        }
        let top = (1..=9).take_while(|n| by_n.contains_key(n)).last().unwrap_or(0);
        if top >= 3 {
            for n in 1..=top {
                used[by_n[&n]] = true;
            }
            let row = Row { keys: format!("{}1…{top}", mods_prefix(list[i].0)), what: format!("{stem} 1…{top}") };
            out.push((place(list[i].2), row));
        }
    }

    for (j, (m, k, c)) in list.iter().enumerate() {
        if !used[j] {
            out.push((place(c), Row { keys: combo_label(*m, *k), what: c.describe() }));
        }
    }

    // the same action on several keys → one row ("Alt + Q · Alt + Shift + Q")
    out.sort_by_key(|x| x.0);
    let mut merged: Vec<((usize, u32), Row)> = vec![];
    for (p, r) in out {
        match merged.iter_mut().find(|(q, x)| q.0 == p.0 && x.what == r.what) {
            Some((_, x)) => x.keys = format!("{} · {}", x.keys, r.keys),
            None => merged.push((p, r)),
        }
    }
    merged
}

/// The cheatsheet of a config: one section per group of global keys, then one per submap.
pub fn build(cfg: &Config) -> Vec<Section> {
    let all = rows(&cfg.bindings);
    let mut out: Vec<Section> = GROUPS
        .iter()
        .enumerate()
        .map(|(g, title)| Section { title: title.to_string(), rows: all.iter().filter(|(p, _)| p.0 == g).map(|(_, r)| r.clone()).collect() })
        .filter(|s| !s.rows.is_empty())
        .collect();
    let mut names: Vec<&String> = cfg.submaps.keys().collect();
    names.sort();
    for name in names {
        let enter: Vec<String> = all.iter().filter(|(_, r)| r.what == format!("{name} mode")).map(|(_, r)| r.keys.clone()).collect();
        let title = if enter.is_empty() { format!("{name} mode") } else { format!("{name} mode ({})", enter.join(" · ")) };
        let map = &cfg.submaps[name];
        let mut rows: Vec<Row> = self::rows(map).into_iter().map(|(_, r)| r).collect();
        // Esc leaves a submap unless it is bound to something else there
        let esc = key_by_name("esc").map(|k| (Mods::default(), k));
        if esc.is_some_and(|e| !map.contains_key(&e)) {
            rows.push(Row { keys: "Esc".into(), what: "leave the mode".into() });
        }
        out.push(Section { title, rows });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find<'a>(s: &'a [Section], keys: &str) -> Option<&'a Row> {
        s.iter().flat_map(|x| x.rows.iter()).find(|r| r.keys == keys)
    }

    #[test]
    fn folds_the_default_config() {
        let (c, _) = Config::parse(crate::config::DEFAULT).unwrap();
        let s = build(&c);
        assert_eq!(s[0].title, "Windows");
        assert_eq!(find(&s, "Alt + H J K L").map(|r| r.what.as_str()), Some("focus ← ↓ ↑ →"));
        assert_eq!(find(&s, "Alt + Shift + H J K L").map(|r| r.what.as_str()), Some("move window ← ↓ ↑ →"));
        assert_eq!(find(&s, "Alt + 1…9").map(|r| r.what.as_str()), Some("workspace 1…9"));
        assert_eq!(find(&s, "Alt + Shift + 1…9").map(|r| r.what.as_str()), Some("move window to workspace 1…9"));
        assert_eq!(find(&s, "Alt + Q · Alt + Shift + Q").map(|r| r.what.as_str()), Some("close window"));
        assert_eq!(find(&s, "Ctrl + Space").map(|r| r.what.as_str()), Some("launcher"));
        assert_eq!(find(&s, "Alt + /").map(|r| r.what.as_str()), Some("this cheatsheet"));
        let resize = s.iter().find(|x| x.title.starts_with("resize mode")).expect("the resize submap");
        assert_eq!(resize.title, "resize mode (Alt + R)");
        assert!(resize.rows.iter().any(|r| r.keys == "H J K L" && r.what == "resize ← ↓ ↑ →"));
        assert_eq!(resize.rows.last().map(|r| r.keys.as_str()), Some("Esc"));
        assert_eq!(find(&s, "Alt + Shift + G").map(|r| r.what.as_str()), Some("window out of the group / into it"));
        let (c, _) = Config::parse("[keys]\n\"alt+m\" = \"submap group\"\n[keys.submap.group]\n\"h\" = \"group left\"\n\"l\" = \"group right\"").unwrap();
        let s = build(&c);
        let group = s.iter().find(|x| x.title.starts_with("group mode")).expect("the group submap");
        assert_eq!(group.title, "group mode (Alt + M)");
        assert!(group.rows.iter().any(|r| r.what.starts_with("into the group")), "{:?}", group.rows);
        // nothing is lost: every global binding shows up somewhere
        let shown: usize = s.iter().filter(|x| !x.title.contains("mode")).flat_map(|x| x.rows.iter()).map(|r| {
            let parts = r.keys.split(" · ").count();
            if r.keys.contains('…') { 9 } else if r.what.contains('←') { 4 * parts } else { parts }
        }).sum();
        assert_eq!(shown, c.bindings.len());
    }

    #[test]
    fn partial_sets_stay_separate() {
        let (c, _) = Config::parse("[keys]\n\"alt+h\" = \"focus left\"\n\"alt+l\" = \"focus right\"\n\"alt+1\" = \"workspace 1\"\n\"alt+2\" = \"workspace 2\"\n").unwrap();
        let s = build(&c);
        assert_eq!(find(&s, "Alt + H").map(|r| r.what.as_str()), Some("focus left"));
        assert_eq!(find(&s, "Alt + L").map(|r| r.what.as_str()), Some("focus right"));
        assert_eq!(find(&s, "Alt + 2").map(|r| r.what.as_str()), Some("workspace 2"));
    }
}
