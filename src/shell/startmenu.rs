//! Apps pinned to the Start menu. Windows 11 stores them in an encrypted start2.bin,
//! so we use the documented route — `Export-StartLayout` (JSON) — and repeat it
//! only when start2.bin has changed.

use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use super::apps;
use crate::log;

#[derive(Clone, Debug, PartialEq)]
pub struct Pin {
    pub name: String,
    /// What to launch: shell:AppsFolder\… or a path to a .lnk.
    pub target: String,
}

#[derive(Clone, Debug)]
enum Raw {
    Packaged(String),
    Link(PathBuf),
}

static RAW: Mutex<Vec<Raw>> = Mutex::new(vec![]);
static BUSY: AtomicBool = AtomicBool::new(false);

fn json_path() -> PathBuf {
    crate::log::data_dir().join("start-layout.json")
}

fn start2_bin() -> Option<PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(PathBuf::from(base).join(r"Packages\Microsoft.Windows.StartMenuExperienceHost_cw5n1h2txyewy\LocalState\start2.bin"))
}

fn mtime(p: &std::path::Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

fn expand(s: &str) -> String {
    let mut out = s.to_string();
    for var in ["APPDATA", "ALLUSERSPROFILE", "PROGRAMDATA", "USERPROFILE", "LOCALAPPDATA"] {
        if let Ok(v) = std::env::var(var) {
            out = out.replace(&format!("%{var}%"), &v);
        }
    }
    out
}

fn parse(text: &str) -> Vec<Raw> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(text) else { return vec![] };
    v["pinnedList"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|e| {
            if let Some(id) = e["packagedAppId"].as_str() {
                Some(Raw::Packaged(id.to_string()))
            } else {
                e["desktopAppLink"].as_str().map(|p| Raw::Link(PathBuf::from(expand(p))))
            }
        })
        .collect()
}

/// Read the cache and, if the pinned apps changed, re-export them in the background. `done` — when updated.
pub fn refresh(done: impl FnOnce() + Send + 'static) {
    let json = json_path();
    if RAW.lock().unwrap().is_empty()
        && let Ok(t) = std::fs::read_to_string(&json)
    {
        *RAW.lock().unwrap() = parse(&t);
    }
    let stale = match (start2_bin().and_then(|p| mtime(&p)), mtime(&json)) {
        (Some(bin), Some(js)) => bin > js,
        (_, None) => true,
        (None, Some(_)) => false,
    };
    if !stale || BUSY.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::spawn(move || {
        let t = std::time::Instant::now();
        let ok = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command", &format!("Export-StartLayout -Path '{}'", json.display().to_string().replace('\'', "''"))])
            .creation_flags(0x0800_0000) // CREATE_NO_WINDOW
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if ok && let Ok(t) = std::fs::read_to_string(&json) {
            *RAW.lock().unwrap() = parse(&t);
        } else {
            log::warn("Start: Export-StartLayout failed");
        }
        log::info(format!("Start: {} pinned in {} ms", RAW.lock().unwrap().len(), t.elapsed().as_millis()));
        BUSY.store(false, Ordering::SeqCst);
        done();
    });
}

/// Pinned apps, with names from the app catalog.
pub fn pins() -> Vec<Pin> {
    let catalog = apps::list();
    RAW.lock()
        .unwrap()
        .iter()
        .filter_map(|r| match r {
            Raw::Packaged(id) => {
                let name = catalog.iter().find(|a| a.id.eq_ignore_ascii_case(id)).map(|a| a.name.clone())?;
                Some(Pin { name, target: format!("shell:AppsFolder\\{id}") })
            }
            Raw::Link(p) => {
                if !p.exists() {
                    return None;
                }
                let name = p.file_stem()?.to_string_lossy().to_string();
                Some(Pin { name, target: p.to_string_lossy().to_string() })
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_export() {
        let r = parse(
            r#"{"pinnedList":[{"packagedAppId":"Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"},
            {"desktopAppLink":"%APPDATA%\\Microsoft\\Windows\\Start Menu\\Programs\\File Explorer.lnk"}]}"#,
        );
        assert_eq!(r.len(), 2);
        assert!(matches!(&r[0], Raw::Packaged(id) if id.ends_with("!App")));
        assert!(matches!(&r[1], Raw::Link(p) if !p.to_string_lossy().contains('%')));
    }
}
