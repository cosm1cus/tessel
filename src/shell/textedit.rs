//! Input line with cursor and selection (launcher, dmenu): arrows, Home/End, Shift — select,
//! Ctrl — by word, Ctrl+A/C/X/V, Backspace/Delete (with Ctrl — a word).
//!
//! Positions are byte indices into the UTF-8 string, always on a char boundary.

use windows::Win32::UI::Input::KeyboardAndMouse::*;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Edit {
    /// Cursor.
    pub cur: usize,
    /// The other end of the selection (None — nothing selected).
    pub anchor: Option<usize>,
}

/// What a key did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Not our key.
    Ignored,
    /// Cursor or selection changed — repaint only.
    Moved,
    /// Text changed — refilter.
    Changed,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

fn prev_boundary(s: &str, i: usize) -> usize {
    s[..i].char_indices().next_back().map(|(j, _)| j).unwrap_or(0)
}

fn next_boundary(s: &str, i: usize) -> usize {
    s[i..].chars().next().map(|c| i + c.len_utf8()).unwrap_or(s.len())
}

/// Start of the word to the left (Ctrl+←, Ctrl+Backspace): skip separators, then the word.
pub fn word_left(s: &str, i: usize) -> usize {
    let mut j = i;
    let before = |j: usize| s[..j].chars().next_back();
    while before(j).is_some_and(|c| !is_word(c)) {
        j = prev_boundary(s, j);
    }
    while before(j).is_some_and(is_word) {
        j = prev_boundary(s, j);
    }
    j
}

/// End of the word to the right (Ctrl+→, Ctrl+Delete): skip separators, then the word.
pub fn word_right(s: &str, i: usize) -> usize {
    let mut j = i;
    let at = |j: usize| s[j..].chars().next();
    while at(j).is_some_and(|c| !is_word(c)) {
        j = next_boundary(s, j);
    }
    while at(j).is_some_and(is_word) {
        j = next_boundary(s, j);
    }
    j
}

impl Edit {
    /// Cursor to the end, no selection (after the text was replaced entirely).
    pub fn reset(&mut self, s: &str) {
        self.cur = s.len();
        self.anchor = None;
    }

    /// Clamp positions to the string bounds if the text was changed from outside.
    pub fn clamp(&mut self, s: &str) {
        fn fix(s: &str, i: usize) -> usize {
            if i > s.len() || !s.is_char_boundary(i) { s.len() } else { i }
        }
        self.cur = fix(s, self.cur);
        self.anchor = self.anchor.map(|a| fix(s, a)).filter(|a| *a != self.cur);
    }

    /// Selection (from, to), if it is non-empty.
    pub fn selection(&self) -> Option<(usize, usize)> {
        let a = self.anchor?;
        (a != self.cur).then(|| (a.min(self.cur), a.max(self.cur)))
    }

    pub fn selected<'a>(&self, s: &'a str) -> &'a str {
        self.selection().map(|(a, b)| &s[a..b]).unwrap_or("")
    }

    pub fn select_all(&mut self, s: &str) {
        self.anchor = Some(0);
        self.cur = s.len();
    }

    fn go(&mut self, to: usize, shift: bool) {
        if shift {
            if self.anchor.is_none() {
                self.anchor = Some(self.cur);
            }
        } else {
            self.anchor = None;
        }
        self.cur = to;
    }

    /// Delete the selection; true — there was something to delete.
    fn delete_selection(&mut self, s: &mut String) -> bool {
        match self.selection() {
            Some((a, b)) => {
                s.replace_range(a..b, "");
                self.cur = a;
                self.anchor = None;
                true
            }
            None => {
                self.anchor = None;
                false
            }
        }
    }

    /// Insert text at the cursor (replacing the selection).
    pub fn insert(&mut self, s: &mut String, text: &str) {
        self.clamp(s);
        self.delete_selection(s);
        s.insert_str(self.cur, text);
        self.cur += text.len();
    }

    /// Backspace (word — Ctrl+Backspace).
    pub fn backspace(&mut self, s: &mut String, word: bool) -> bool {
        self.clamp(s);
        if self.delete_selection(s) {
            return true;
        }
        if self.cur == 0 {
            return false;
        }
        let from = if word { word_left(s, self.cur) } else { prev_boundary(s, self.cur) };
        s.replace_range(from..self.cur, "");
        self.cur = from;
        true
    }

    /// Delete (word — Ctrl+Delete).
    pub fn delete(&mut self, s: &mut String, word: bool) -> bool {
        self.clamp(s);
        if self.delete_selection(s) {
            return true;
        }
        if self.cur >= s.len() {
            return false;
        }
        let to = if word { word_right(s, self.cur) } else { next_boundary(s, self.cur) };
        s.replace_range(self.cur..to, "");
        true
    }

    /// Editing keys from WM_KEYDOWN. Clipboard goes through `get` / `set`.
    pub fn key(
        &mut self,
        s: &mut String,
        vk: VIRTUAL_KEY,
        ctrl: bool,
        shift: bool,
        get: impl FnOnce() -> Option<String>,
        set: impl FnOnce(&str),
    ) -> Outcome {
        self.clamp(s);
        match vk {
            VK_LEFT => {
                let to = match (ctrl, self.selection()) {
                    (true, _) => word_left(s, self.cur),
                    // without Shift an arrow just collapses the selection to its left edge
                    (false, Some((a, _))) if !shift => a,
                    _ => prev_boundary(s, self.cur),
                };
                self.go(to, shift);
            }
            VK_RIGHT => {
                let to = match (ctrl, self.selection()) {
                    (true, _) => word_right(s, self.cur),
                    (false, Some((_, b))) if !shift => b,
                    _ => next_boundary(s, self.cur),
                };
                self.go(to, shift);
            }
            VK_HOME => self.go(0, shift),
            VK_END => self.go(s.len(), shift),
            VK_A if ctrl => self.select_all(s),
            VK_C | VK_INSERT if ctrl => {
                let t = self.selected(s);
                if !t.is_empty() {
                    set(t);
                }
                return Outcome::Moved;
            }
            VK_X if ctrl => {
                let t = self.selected(s).to_string();
                if t.is_empty() {
                    return Outcome::Moved;
                }
                set(&t);
                self.delete_selection(s);
                return Outcome::Changed;
            }
            VK_V if ctrl => {
                let Some(t) = get() else { return Outcome::Moved };
                // only the first clipboard line goes into the search line
                let line = t.lines().next().unwrap_or("").trim_end_matches('\r').to_string();
                self.insert(s, &line);
                return Outcome::Changed;
            }
            VK_DELETE => {
                return if self.delete(s, ctrl) { Outcome::Changed } else { Outcome::Moved };
            }
            _ => return Outcome::Ignored,
        }
        Outcome::Moved
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ed(s: &str, cur: usize) -> (String, Edit) {
        (s.to_string(), Edit { cur, anchor: None })
    }

    fn k(e: &mut Edit, s: &mut String, vk: VIRTUAL_KEY, ctrl: bool, shift: bool) -> Outcome {
        e.key(s, vk, ctrl, shift, || Some("вставка\nдругий".into()), |_| {})
    }

    #[test]
    fn move_and_insert_utf8() {
        let (mut s, mut e) = ed("привіт", 12);
        assert_eq!(k(&mut e, &mut s, VK_LEFT, false, false), Outcome::Moved);
        assert_eq!(e.cur, 10);
        e.insert(&mut s, "Х");
        assert_eq!(s, "привіХт");
        k(&mut e, &mut s, VK_HOME, false, false);
        e.insert(&mut s, ">");
        assert_eq!(s, ">привіХт");
        assert!(e.backspace(&mut s, false));
        assert_eq!((s.as_str(), e.cur), ("привіХт", 0));
        assert!(!e.backspace(&mut s, false));
        assert!(e.delete(&mut s, false));
        assert_eq!(s, "ривіХт");
    }

    #[test]
    fn selection_replace_and_clipboard() {
        let (mut s, mut e) = ed("hello world", 11);
        k(&mut e, &mut s, VK_A, true, false);
        assert_eq!(e.selected(&s), "hello world");
        e.insert(&mut s, "x");
        assert_eq!((s.as_str(), e.cur, e.anchor), ("x", 1, None));

        let (mut s, mut e) = ed("hello world", 11);
        k(&mut e, &mut s, VK_LEFT, true, true); // Ctrl+Shift+← — select a word
        assert_eq!(e.selected(&s), "world");
        let mut copied = String::new();
        assert_eq!(e.key(&mut s, VK_X, true, false, || None, |t| copied = t.to_string()), Outcome::Changed);
        assert_eq!((s.as_str(), copied.as_str()), ("hello ", "world"));
        assert_eq!(k(&mut e, &mut s, VK_V, true, false), Outcome::Changed);
        assert_eq!(s, "hello вставка");

        // ← without Shift collapses the selection to the left edge
        let (mut s, mut e) = ed("abc", 3);
        k(&mut e, &mut s, VK_HOME, false, true);
        assert_eq!(e.selection(), Some((0, 3)));
        k(&mut e, &mut s, VK_RIGHT, false, false);
        assert_eq!((e.cur, e.selection()), (3, None));
        // Backspace on a selection deletes only the selection
        k(&mut e, &mut s, VK_LEFT, false, true);
        assert!(e.backspace(&mut s, false));
        assert_eq!((s.as_str(), e.cur), ("ab", 2));
    }

    #[test]
    fn words() {
        let s = "D:\\Projects\\tessel src  ";
        assert_eq!(&s[word_left(s, s.len())..], "src  ");
        assert_eq!(word_left(s, 0), 0);
        assert_eq!(&s[..word_right(s, 0)], "D");
        let (mut t, mut e) = ed("foo bar.baz", 11);
        assert!(e.backspace(&mut t, true));
        assert_eq!(t, "foo bar.");
        k(&mut e, &mut t, VK_HOME, false, false);
        assert!(e.delete(&mut t, true));
        assert_eq!(t, " bar.");
    }

    #[test]
    fn clamp_after_external_change() {
        let mut e = Edit { cur: 10, anchor: Some(3) };
        e.clamp("abc");
        assert_eq!(e, Edit { cur: 3, anchor: None });
        let mut e = Edit { cur: 1, anchor: None };
        e.clamp("ї"); // mid-character
        assert_eq!(e.cur, 2);
    }
}
