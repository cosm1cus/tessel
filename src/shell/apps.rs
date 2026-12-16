//! App list for the launcher and dock: the shell's "Apps" folder (shell:AppsFolder) —
//! it holds both classic Start menu shortcuts and UWP apps. Read on a background thread.
//! Launch history — %LOCALAPPDATA%\tessel\launcher-history.json.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use windows::Win32::System::Com::*;
use windows::Win32::UI::Shell::*;

use crate::log;

#[derive(Clone, Debug)]
pub struct App {
    pub name: String,
    /// Parsing name in AppsFolder: AUMID for UWP, a path or {GUID}\path for classic apps.
    pub id: String,
}

impl App {
    /// Path used to launch the app and to get its icon.
    pub fn target(&self) -> String {
        format!("shell:AppsFolder\\{}", self.id)
    }
}

#[derive(Default)]
struct Catalog {
    apps: Vec<App>,
    loaded: Option<Instant>,
    loading: bool,
}

static CATALOG: Mutex<Catalog> = Mutex::new(Catalog { apps: Vec::new(), loaded: None, loading: false });

/// Current list (may be empty until it has loaded).
pub fn list() -> Vec<App> {
    CATALOG.lock().unwrap().apps.clone()
}

/// Reload in the background if the list is older than 60 s. `done` is called from the background thread.
pub fn refresh(done: impl FnOnce() + Send + 'static) {
    {
        let mut c = CATALOG.lock().unwrap();
        if c.loading || c.loaded.is_some_and(|t| t.elapsed().as_secs() < 60) {
            return;
        }
        c.loading = true;
    }
    std::thread::spawn(move || {
        let t = Instant::now();
        let apps = unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let r = enumerate();
            CoUninitialize();
            r
        };
        let n = apps.len();
        {
            let mut c = CATALOG.lock().unwrap();
            if !apps.is_empty() {
                c.apps = apps;
            }
            c.loaded = Some(Instant::now());
            c.loading = false;
        }
        log::info(format!("launcher: {n} apps in {} ms", t.elapsed().as_millis()));
        done();
    });
}

fn junk(name: &str) -> bool {
    let n = name.to_lowercase();
    ["uninstall", "деінстал", "видалити", "удалить", "readme", "release notes", "documentation", "help", "website"]
        .iter()
        .any(|w| n.contains(w))
}

unsafe fn enumerate() -> Vec<App> {
    let mut out = vec![];
    unsafe {
        let Ok(folder) = SHGetKnownFolderItem::<IShellItem>(&FOLDERID_AppsFolder, KF_FLAG_DEFAULT, None) else {
            return out;
        };
        let Ok(items) = folder.BindToHandler::<_, IEnumShellItems>(None, &BHID_EnumItems) else { return out };
        loop {
            let mut buf = [None];
            let mut n = 0;
            if items.Next(&mut buf, Some(&mut n)).is_err() || n == 0 {
                break;
            }
            let Some(item) = buf[0].take() else { break };
            let name = item.GetDisplayName(SIGDN_NORMALDISPLAY).ok().and_then(|p| {
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as _));
                s
            });
            let id = item.GetDisplayName(SIGDN_PARENTRELATIVEPARSING).ok().and_then(|p| {
                let s = p.to_string().ok();
                CoTaskMemFree(Some(p.0 as _));
                s
            });
            if let (Some(name), Some(id)) = (name, id) {
                let low = id.to_lowercase();
                if junk(&name) || low.ends_with(".url") || low.ends_with(".txt") || low.ends_with(".chm") || low.ends_with(".pdf") || low.starts_with("http")
                {
                    continue;
                }
                out.push(App { name, id });
            }
        }
    }
    out.sort_by_key(|a| a.name.to_lowercase());
    out.dedup_by(|a, b| a.name.eq_ignore_ascii_case(&b.name));
    out
}

// ---------- history ----------

#[derive(Default, Serialize, Deserialize, Clone)]
pub struct History {
    /// key → (launch count, last launch, seconds since 1970)
    pub runs: HashMap<String, (u32, u64)>,
}

const HISTORY_MAX: usize = 1000;

fn history_path() -> std::path::PathBuf {
    crate::log::data_dir().join("launcher-history.json")
}

pub fn load_history() -> Arc<Mutex<History>> {
    let h = std::fs::read_to_string(history_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    Arc::new(Mutex::new(h))
}

pub fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

impl History {
    pub fn record(&mut self, key: &str) {
        let e = self.runs.entry(key.to_string()).or_insert((0, 0));
        e.0 += 1;
        e.1 = now_secs();
        self.prune(now_secs());
        if let Ok(s) = serde_json::to_string(self) {
            let p = history_path();
            let tmp = p.with_extension("tmp");
            if std::fs::write(&tmp, s).is_ok() {
                let _ = std::fs::rename(&tmp, &p);
            }
        }
    }

    /// The history is for ranking, not a record of what was opened: entries unused for a year go,
    /// and at most `HISTORY_MAX` of the most recent stay.
    fn prune(&mut self, now: u64) {
        const YEAR: u64 = 365 * 24 * 3600;
        self.runs.retain(|_, (_, last)| now.saturating_sub(*last) < YEAR);
        if self.runs.len() > HISTORY_MAX {
            let mut lasts: Vec<u64> = self.runs.values().map(|(_, l)| *l).collect();
            lasts.sort_unstable_by(|a, b| b.cmp(a));
            let cut = lasts[HISTORY_MAX - 1];
            self.runs.retain(|_, (_, l)| *l >= cut);
        }
    }

    /// Score bonus: frequently and recently launched apps rank higher.
    pub fn bonus(&self, key: &str) -> i32 {
        let Some((n, last)) = self.runs.get(key) else { return 0 };
        let age_h = now_secs().saturating_sub(*last) / 3600;
        let freq = ((*n as f32).ln_1p() * 12.0) as i32;
        let recent = if age_h < 1 {
            20
        } else if age_h < 24 {
            12
        } else if age_h < 24 * 7 {
            5
        } else {
            0
        };
        freq + recent
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_is_pruned() {
        let mut h = History::default();
        let now = 2_000_000_000u64;
        h.runs.insert("old".into(), (5, now - 400 * 24 * 3600));
        for i in 0..(HISTORY_MAX + 50) {
            h.runs.insert(format!("app{i}"), (1, now - i as u64));
        }
        h.prune(now);
        assert!(!h.runs.contains_key("old"));
        assert_eq!(h.runs.len(), HISTORY_MAX);
        assert!(h.runs.contains_key("app0") && !h.runs.contains_key(&format!("app{}", HISTORY_MAX + 10)));
    }
}
