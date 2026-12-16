//! Fuzzy search for the launcher, plus a calculator.
//! "vsc" finds Visual Studio Code, "тел" finds Telegram, and "сркщьу" (typed in the
//! Ukrainian keyboard layout instead of the English one) finds Chrome.

/// Score of `query` matching `name` (higher is better), None — no match.
pub fn score(query: &str, name: &str) -> Option<i32> {
    let q: Vec<char> = query.to_lowercase().chars().filter(|c| !c.is_whitespace()).collect();
    if q.is_empty() {
        return Some(0);
    }
    let n: Vec<char> = name.to_lowercase().chars().collect();
    let best = match_chars(&q, &n);
    // the same key sequence in the other keyboard layout
    let swapped: Vec<char> = q.iter().map(|c| swap_layout(*c)).collect();
    let alt = if swapped != q { match_chars(&swapped, &n).map(|s| s - 5) } else { None };
    // Cyrillic phonetically: "тел" → "tel" (Telegram), "хром" → "khrom"/"hrom" (Chrome)
    let tr: Vec<char> = q
        .iter()
        .flat_map(|c| {
            let t = translit(*c);
            if t.is_empty() { vec![*c] } else { t.chars().collect() }
        })
        .collect();
    let tr_score = if tr != q { match_chars(&tr, &n).map(|s| s - 8) } else { None };
    [best, alt, tr_score].into_iter().flatten().max()
}

/// The same query typed in the other keyboard layout, and Cyrillic transliterated to Latin (for folder search).
pub fn variants(q: &str) -> Vec<String> {
    let low = q.to_lowercase();
    let swapped: String = low.chars().map(swap_layout).collect();
    let tr: String = low.chars().map(|c| if translit(c).is_empty() { c.to_string() } else { translit(c).to_string() }).collect();
    let mut out = vec![];
    for v in [swapped, tr] {
        if v != low && !out.contains(&v) {
            out.push(v);
        }
    }
    out
}

fn translit(c: char) -> &'static str {
    match c {
        'а' => "a",
        'б' => "b",
        'в' => "v",
        'г' | 'ґ' => "g",
        'д' => "d",
        'е' | 'є' | 'э' => "e",
        'ж' => "zh",
        'з' => "z",
        'и' | 'і' | 'ї' | 'й' | 'ы' => "i",
        'к' => "k",
        'л' => "l",
        'м' => "m",
        'н' => "n",
        'о' => "o",
        'п' => "p",
        'р' => "r",
        'с' => "s",
        'т' => "t",
        'у' => "u",
        'ф' => "f",
        'х' => "h",
        'ц' => "c",
        'ч' => "ch",
        'ш' => "sh",
        'щ' => "sch",
        'ю' => "yu",
        'я' => "ya",
        _ => "",
    }
}

fn is_boundary(n: &[char], i: usize) -> bool {
    i == 0 || !n[i - 1].is_alphanumeric() || (n[i - 1].is_lowercase() && n[i].is_uppercase())
}

fn match_chars(q: &[char], n: &[char]) -> Option<i32> {
    // greedy search that prefers word starts: first try starting from each word start
    let mut best: Option<i32> = None;
    let starts: Vec<usize> = (0..n.len()).filter(|&i| n[i] == q[0]).collect();
    for &st in starts.iter().take(8) {
        let mut score = 0i32;
        let mut qi = 0;
        let mut last: Option<usize> = None;
        let mut i = st;
        while i < n.len() && qi < q.len() {
            if n[i] == q[qi] {
                score += 10;
                if is_boundary(n, i) {
                    score += 20;
                }
                if let Some(l) = last {
                    if l + 1 == i {
                        score += 15;
                    } else {
                        score -= ((i - l - 1) as i32).min(10);
                    }
                }
                last = Some(i);
                qi += 1;
            }
            i += 1;
        }
        if qi == q.len() {
            if st == 0 {
                score += 30;
            }
            score -= (n.len() as i32 - q.len() as i32).max(0) / 4; // shorter names rank slightly higher
            // letters scattered across the name ("note" in "NVIDIA Control Panel") — not a match
            // (a contiguous run of 3+ letters always matches: "хром" → "hrom" in "Chrome")
            let solid = q.len() >= 3 && n.windows(q.len()).any(|w| w == q);
            if score >= 22 * q.len() as i32 || solid {
                best = Some(best.map_or(score, |b: i32| b.max(score)));
            }
        }
    }
    best
}

/// A key in the Ukrainian keyboard layout → the same key in the English one, and vice versa.
fn swap_layout(c: char) -> char {
    const UA: &str = "йцукенгшщзхїфівапролджєячсмитьбю.ґ";
    const EN: &str = "qwertyuiop[]asdfghjkl;'zxcvbnm,./`";
    if let Some(i) = UA.chars().position(|x| x == c) {
        return EN.chars().nth(i).unwrap_or(c);
    }
    if let Some(i) = EN.chars().position(|x| x == c) {
        return UA.chars().nth(i).unwrap_or(c);
    }
    match c {
        'ы' => 's',
        'э' => '\'',
        'ъ' => ']',
        'ё' => '`',
        _ => c,
    }
}

// ---------- calculator ----------

/// Evaluate an expression: + - * / % ^, parentheses, decimals (comma too). None — not an expression.
pub fn calc(expr: &str) -> Option<f64> {
    let e = expr.trim().trim_start_matches('=').replace(',', ".").replace('×', "*").replace('÷', "/");
    // the parser is recursive: a pasted "((((…" must not overflow the stack
    if e.len() > 256 {
        return None;
    }
    if !e.chars().any(|c| "+-*/%^".contains(c)) || !e.chars().any(|c| c.is_ascii_digit()) {
        return None;
    }
    if e.chars().any(|c| !(c.is_ascii_digit() || " .+-*/%^()".contains(c))) {
        return None;
    }
    let toks: Vec<char> = e.chars().filter(|c| !c.is_whitespace()).collect();
    let mut p = Parser { t: &toks, i: 0 };
    let v = p.expr()?;
    (p.i == toks.len() && v.is_finite()).then_some(v)
}

struct Parser<'a> {
    t: &'a [char],
    i: usize,
}

impl Parser<'_> {
    fn peek(&self) -> Option<char> {
        self.t.get(self.i).copied()
    }
    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        while let Some(c) = self.peek() {
            match c {
                '+' => {
                    self.i += 1;
                    v += self.term()?;
                }
                '-' => {
                    self.i += 1;
                    v -= self.term()?;
                }
                _ => break,
            }
        }
        Some(v)
    }
    fn term(&mut self) -> Option<f64> {
        let mut v = self.power()?;
        while let Some(c) = self.peek() {
            match c {
                '*' => {
                    self.i += 1;
                    v *= self.power()?;
                }
                '/' => {
                    self.i += 1;
                    v /= self.power()?;
                }
                '%' => {
                    self.i += 1;
                    v %= self.power()?;
                }
                _ => break,
            }
        }
        Some(v)
    }
    fn power(&mut self) -> Option<f64> {
        let b = self.unary()?;
        if self.peek() == Some('^') {
            self.i += 1;
            let e = self.power()?;
            return Some(b.powf(e));
        }
        Some(b)
    }
    fn unary(&mut self) -> Option<f64> {
        match self.peek()? {
            '-' => {
                self.i += 1;
                Some(-self.unary()?)
            }
            '+' => {
                self.i += 1;
                self.unary()
            }
            '(' => {
                self.i += 1;
                let v = self.expr()?;
                (self.peek() == Some(')')).then(|| self.i += 1)?;
                Some(v)
            }
            _ => {
                let st = self.i;
                while self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.') {
                    self.i += 1;
                }
                self.t[st..self.i].iter().collect::<String>().parse().ok()
            }
        }
    }
}

/// 4 → "4", 0.1+0.2 → "0.3", 1e20 → "100000000000000000000"
pub fn fmt_num(v: f64) -> String {
    if v.fract() == 0.0 && v.abs() < 1e21 {
        return format!("{v:.0}");
    }
    let s = format!("{v:.10}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calc_input_is_bounded() {
        assert_eq!(calc("(1+2)*3"), Some(9.0));
        assert_eq!(calc(&format!("{}1+1{}", "(".repeat(100_000), ")".repeat(100_000))), None);
    }

    #[test]
    fn fuzzy_prefers_word_starts_and_prefix() {
        let vsc = score("vsc", "Visual Studio Code").unwrap();
        let other = score("vsc", "Advanced settings console").unwrap_or(-100);
        assert!(vsc > other, "{vsc} vs {other}");
        assert!(score("chr", "Chrome").unwrap() > score("chr", "Character Map").unwrap());
        assert!(score("xyz", "Chrome").is_none());
        assert!(score("note", "Notepad").is_some());
        assert!(score("note", "Sticky Notes").is_some());
        assert!(score("note", "NVIDIA Control Panel").is_none());
        assert!(score("note", "Install Additional Tools for Node.js").is_none());
        assert!(score("vsc", "Visual Studio Code").is_some());
        assert!(score("n", "Notepad").is_some());
        assert!(score("n", "Spotify Connect").is_none());
        assert_eq!(score("", "Chrome"), Some(0));
    }

    #[test]
    fn fuzzy_wrong_layout() {
        // "срк" = "chr" typed in the Ukrainian keyboard layout
        assert!(score("срк", "Chrome").is_some());
        assert!(score("еуд", "Telegram").is_some());
        assert!(score("тел", "Telegram").is_some());
        assert!(score("хром", "Chrome").is_some());
    }

    #[test]
    fn calculator() {
        assert_eq!(calc("2+2"), Some(4.0));
        assert_eq!(calc("= 2 * (3 + 4)"), Some(14.0));
        assert_eq!(calc("2^10"), Some(1024.0));
        assert_eq!(calc("1,5*2"), Some(3.0));
        assert_eq!(calc("-3+5"), Some(2.0));
        assert_eq!(calc("chrome"), None);
        assert_eq!(calc("42"), None);
        assert_eq!(calc("2+"), None);
        assert_eq!(fmt_num(0.1 + 0.2), "0.3");
        assert_eq!(fmt_num(4.0), "4");
    }
}
