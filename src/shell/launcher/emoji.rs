//! The "Emoji" tab: the built-in list (assets/emoji.txt) plus `[[launcher.emoji.extra]]`.

use std::sync::OnceLock;

use super::{Item, Kind};
use crate::shell::fuzzy;
use crate::shell::launcher_cfg::EmojiCfg;

static LIST: &str = include_str!("../../../assets/emoji.txt");
/// Glyph of an extra entry that is a word or a line of text rather than one symbol.
const TEXT_GLYPH: &str = "\u{E8D2}";

#[derive(Debug, Clone, Copy)]
struct Emoji {
    text: &'static str,
    name: &'static str,
    keywords: &'static str,
    /// From the first part of the list.
    popular: bool,
}

fn builtin() -> &'static [Emoji] {
    static E: OnceLock<Vec<Emoji>> = OnceLock::new();
    E.get_or_init(|| {
        let mut popular = true;
        let mut out = vec![];
        for l in LIST.lines().filter(|l| !l.is_empty() && !l.starts_with("# ")) {
            if l == "---" {
                popular = false;
                continue;
            }
            let mut f = l.split('\t');
            if let (Some(text), Some(name)) = (f.next(), f.next()) {
                out.push(Emoji { text, name, keywords: f.next().unwrap_or(""), popular });
            }
        }
        out
    })
}

/// One symbol (an emoji may be several characters joined together), drawn as the row's icon.
fn symbol(s: &str) -> bool {
    s.chars().count() <= 8 && !s.chars().any(|c| c.is_alphanumeric() && c.is_ascii()) && s.chars().next().is_some_and(|c| c as u32 >= 0x2000)
}

fn item(text: &str, name: &str) -> Item {
    let one = symbol(text);
    let first = text.lines().next().unwrap_or("");
    let (title, sub) = match (one, name.is_empty()) {
        (true, true) => (text, ""),
        (true, false) => (name, ""),
        (false, _) => (first, name),
    };
    let mut it = Item::new(title, sub, Kind::Emoji(text.to_string()));
    it.icon = if one { text.to_string() } else { TEXT_GLYPH.to_string() };
    it
}

/// Match of the name or of one of the extra words. `popular` lifts an entry only if the query is in it in
/// one piece (`typed`: the query, also as typed in the other layout): "fire" must not put "face with
/// rolling eyes" (its letters in that order) above "heart on fire".
fn score<'a>(q: &str, typed: &[String], name: &str, words: impl Iterator<Item = &'a str> + Clone, popular: bool) -> Option<i32> {
    let holds = |w: &str| {
        let w = w.to_lowercase();
        typed.iter().any(|t| w.contains(t.as_str()))
    };
    let lift = if popular && (holds(name) || words.clone().any(holds)) { 40 } else { 0 };
    // a whole word ("cat" in "cat face") beats a part of one ("cat" in "location")
    let whole = |w: &str| if w.eq_ignore_ascii_case(q) { 40 } else { 0 };
    let by_name = fuzzy::score(q, name).map(|s| s + name.split([' ', ':', '-']).map(whole).max().unwrap_or(0));
    words.filter_map(|w| fuzzy::score(q, w).map(|s| s - 5 + whole(w))).chain(by_name).max().map(|s| s + lift)
}

/// Rows for the query, the best first. `bonus` is the history's score of a key ("emoji:🔥"): without a
/// query the ones used most come first, then the popular ones, then the rest.
pub fn items(cfg: &EmojiCfg, q: &str, max: usize, bonus: impl Fn(&str) -> i32) -> Vec<Item> {
    let mut out: Vec<(i32, Item)> = vec![];
    let typed: Vec<String> = std::iter::once(q.trim().to_lowercase()).chain(fuzzy::variants(q.trim())).collect();
    let mut push = |match_score: Option<i32>, text: &str, name: &str| {
        let Some(s) = match_score else { return };
        let b = bonus(&key(text));
        let s = if q.is_empty() { b * 10 } else { s + b };
        out.push((s, item(text, name)));
    };
    let list = builtin();
    let same = |a: &str, b: &str| a.trim_end_matches('\u{FE0F}') == b.trim_end_matches('\u{FE0F}');
    for x in cfg.extra.iter().filter(|x| !x.text.trim().is_empty()) {
        // more words for a built-in one: those are added below
        if !list.iter().any(|e| same(e.text, &x.text)) {
            push(score(q, &typed, &x.name, x.keywords.iter().map(String::as_str), true), &x.text, x.name.trim());
        }
    }
    for e in list {
        let extra = cfg.extra.iter().find(|x| same(e.text, &x.text));
        let mine = extra.map(|x| x.keywords.as_slice()).unwrap_or_default().iter().map(String::as_str);
        let name = extra.map(|x| x.name.trim()).filter(|n| !n.is_empty()).unwrap_or(e.name);
        push(score(q, &typed, name, e.keywords.split(' ').filter(|w| !w.is_empty()).chain(mine), e.popular), e.text, name);
    }
    // stable: equal ones stay in the list's order
    out.sort_by_key(|x| std::cmp::Reverse(x.0));
    if !q.is_empty() {
        out.truncate(max);
    }
    out.into_iter().map(|(_, i)| i).collect()
}

/// Key in the launch history.
pub fn key(text: &str) -> String {
    format!("emoji:{text}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shell::launcher_cfg::ExtraEmoji;

    fn find(cfg: &EmojiCfg, q: &str) -> Vec<String> {
        items(cfg, q, 60, |_| 0)
            .into_iter()
            .map(|i| match i.kind {
                Kind::Emoji(t) => t,
                _ => unreachable!(),
            })
            .collect()
    }

    #[test]
    fn list_is_sound() {
        let l = builtin();
        assert!(l.len() > 1800, "{}", l.len());
        assert!((150..300).contains(&l.iter().filter(|e| e.popular).count()));
        let mut seen = std::collections::HashSet::new();
        for e in l {
            assert!(!e.name.trim().is_empty() && seen.insert(e.text), "{e:?}");
        }
    }

    #[test]
    fn search() {
        let c = EmojiCfg::default();
        for (q, want) in [
            ("fire", "🔥"),
            ("lol", "😂"),
            ("thumbs up", "👍"),
            ("rocket", "🚀"),
            ("shrug", "🤷"),
            ("ukraine", "🇺🇦"),
            ("check", "✅"),
            ("cat", "🐱"),
            ("heart", "❤️"),
            ("ащч", "🦊"), // "fox" typed in the Ukrainian layout
        ] {
            let r = find(&c, q);
            assert!(r.iter().take(4).any(|x| x == want), "{q}: {:?}", &r[..r.len().min(6)]);
        }
        // scattered letters of a popular one do not beat the word itself
        let r = find(&c, "fire");
        let at = |x: &str| r.iter().position(|e| e == x).unwrap_or(usize::MAX);
        assert!(at("❤️‍🔥") < at("🙄") && at("❤️‍🔥") < at("🤨"), "{:?}", &r[..8]);
        assert_eq!(find(&c, "")[0], "😂");
        // used ones come first without a query
        let r = items(&c, "", 60, |k| if k == "emoji:🦀" { 30 } else { 0 });
        assert_eq!(r[0].icon, "🦀");
        assert!(find(&c, "qqqqzzzz").is_empty());
    }

    #[test]
    fn extra_entries() {
        let c = EmojiCfg {
            extra: vec![
                ExtraEmoji { text: "¯\\_(ツ)_/¯".into(), name: "shrug text".into(), keywords: vec!["dunno".into()] },
                ExtraEmoji { text: "🔥".into(), name: String::new(), keywords: vec!["вогонь".into()] },
                ExtraEmoji::default(),
            ],
            ..Default::default()
        };
        assert_eq!(find(&c, "вогонь")[0], "🔥");
        assert_eq!(find(&c, "").iter().filter(|x| *x == "🔥").count(), 1);
        let r = items(&c, "shrug text", 60, |_| 0);
        assert_eq!((r[0].title.as_str(), r[0].sub.as_str(), r[0].icon.as_str()), ("¯\\_(ツ)_/¯", "shrug text", TEXT_GLYPH));
        assert_eq!(items(&c, "fire", 60, |_| 0)[0].title, "fire");
        assert!(symbol("→") && symbol("👨‍👩‍👧‍👦") && !symbol("abc") && !symbol("¯\\_(ツ)_/¯"));
    }
}
