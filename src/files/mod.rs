//! tessel-files: a keyboard-first file manager in the Tessel look (yazi-like: three columns,
//! vim keys, tabs, a shared clipboard with Explorer, Recycle Bin and undo).
//!
//! A separate program (`tessel-files.exe`): a normal window that the tiling manager arranges like
//! any other app; it works without the Tessel core too. It reuses the shell's drawing (`gfx`),
//! the theme, fuzzy layout-aware search and the input line.
//!
//! - `archive` — archives as folders (7-Zip or tar.exe);
//! - `entry`  — folder entries, reading folders, sorting, sizes and dates;
//! - `keys`   — key sequences ("gg", "<C-d>") and the keymap;
//! - `model`  — all state and key handling without I/O (unit-tested);
//! - `ops`    — clipboard, copy / move / Recycle Bin through the shell, undo, previews;
//! - `worker` — background reading;
//! - `style`  — the theme's `[files]` section;
//! - `app`    — the window and drawing.

pub mod app;
pub mod archive;
pub mod entry;
pub mod find;
pub mod keys;
pub mod model;
pub mod ops;
pub mod sftp;
pub mod style;
pub mod worker;

use std::collections::{BTreeMap, HashMap};

use serde::Deserialize;

pub use app::run;

/// `[files]` in config.toml.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct FilesCfg {
    /// Start folder when none is given on the command line; empty means the home folder.
    pub start: String,
    pub show_hidden: bool,
    /// "name", "modified", "size" or "ext".
    pub sort: entry::SortBy,
    pub sort_reverse: bool,
    /// The third column: contents of the hovered folder / the beginning of the hovered file.
    pub preview: bool,
    /// Terminal for `!` and `:term`; {dir} is the current folder.
    pub terminal: String,
    /// Extra or changed keys: "sequence" = "action" ("gw" = "cd D:\\work", "<C-e>" = "down", "d" = "nothing").
    pub keys: HashMap<String, String>,
    /// Bookmarks: letter = folder ('<letter> goes there; m<letter> sets one at runtime).
    pub bookmarks: BTreeMap<String, String>,
    /// "custom": the header is the title bar, with window buttons in the theme's colors;
    /// "system": the standard Windows title bar above it.
    pub titlebar: String,
    /// Editor for bulk rename; {file} is the list of names.
    pub editor: String,
    /// Ask "y / n" before moving to the Recycle Bin (`dd`, Delete). Permanent delete always asks.
    pub confirm_trash: bool,
    /// SFTP servers as folders (`[files.sftp]`).
    pub sftp: sftp::SftpCfg,
}

impl Default for FilesCfg {
    fn default() -> Self {
        FilesCfg {
            start: String::new(),
            show_hidden: false,
            sort: entry::SortBy::Name,
            sort_reverse: false,
            preview: true,
            terminal: "wt.exe -d \"{dir}\"".into(),
            keys: HashMap::new(),
            bookmarks: BTreeMap::new(),
            titlebar: "custom".into(),
            editor: "notepad.exe \"{file}\"".into(),
            confirm_trash: true,
            sftp: sftp::SftpCfg::default(),
        }
    }
}

impl FilesCfg {
    pub fn custom_titlebar(&self) -> bool {
        self.titlebar != "system"
    }

    /// Problems for the log and `tessel --check`.
    pub fn validate(&self) -> Vec<String> {
        let (_, mut w) = keys::Keymap::build(&self.keys);
        if !matches!(self.titlebar.as_str(), "custom" | "system") {
            w.push(format!("[files] titlebar = \"{}\": use \"custom\" or \"system\"", self.titlebar));
        }
        for k in self.bookmarks.keys() {
            if k.chars().count() != 1 {
                w.push(format!("[files.bookmarks]: \"{k}\": a bookmark is a single character"));
            }
        }
        w
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_section() {
        let c: FilesCfg = toml::from_str(
            r#"
            show_hidden = true
            sort = "modified"
            [keys]
            "gw" = "cd D:\\work"
            "zz" = "bogus"
            [bookmarks]
            p = "D:\\04_Projects"
            pp = "x"
        "#,
        )
        .unwrap();
        assert!(c.show_hidden);
        assert_eq!(c.sort, entry::SortBy::Modified);
        assert!(c.preview, "missing fields keep their defaults");
        assert_eq!(c.validate().len(), 2);
        assert!(FilesCfg::default().validate().is_empty());
    }
}
