//! File search as a virtual folder (`find:<n>`).
//!
//! Its entries are named by their full path, and `entry::child` of an absolute path is that path, so
//! open, copy, cut, trash, rename and the preview work on the results as in any folder.
//! The NTFS index of the core (`[launcher.folders]`, admin rights) answers in milliseconds. Without it,
//! a folder search walks the folder (slower, with a time limit); a search of every drive needs the index.

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use super::entry::{self, Entry};
use crate::ipc::{Conn, Event, FolderHit, Request};

/// How many results a search shows.
pub const LIMIT: usize = 500;
const PREFIX: &str = "find:";

/// Searches of this process: (query, folder or None for every drive); the index is the id in the path.
static SEARCHES: Mutex<Vec<(String, Option<PathBuf>)>> = Mutex::new(Vec::new());

/// A new search; its results are listed by reading the returned path.
pub fn new(query: &str, scope: Option<PathBuf>) -> PathBuf {
    let mut s = SEARCHES.lock().unwrap();
    s.push((query.trim().to_string(), scope.filter(|p| !p.as_os_str().is_empty())));
    PathBuf::from(format!("{PREFIX}{}", s.len() - 1))
}

pub fn is_find(p: &Path) -> bool {
    get(p).is_some()
}

/// Query and folder of a search path.
pub fn get(p: &Path) -> Option<(String, Option<PathBuf>)> {
    let id: usize = p.to_str()?.strip_prefix(PREFIX)?.parse().ok()?;
    SEARCHES.lock().unwrap().get(id).cloned()
}

/// Shown in place of the path: `"query" in D:\x` or `"query" on all drives`.
pub fn label(p: &Path) -> Option<String> {
    let (q, scope) = get(p)?;
    Some(match scope {
        Some(s) => format!("\"{q}\" in {}", s.display()),
        None => format!("\"{q}\" on all drives"),
    })
}

/// The results (run in a worker thread).
pub fn read_dir(p: &Path) -> Result<Vec<Entry>, String> {
    let (q, scope) = get(p).ok_or("search results are gone")?;
    if scope.as_deref().is_some_and(super::archive::is_virtual) {
        return Err("search does not look inside archives".into());
    }
    if scope.as_deref().is_some_and(super::sftp::is_remote) {
        return Err("search does not look on servers".into());
    }
    let (hits, why) = match ask(&q, scope.as_deref()) {
        Ok((hits, status)) if status.is_empty() || !hits.is_empty() => (hits, None),
        Ok((_, status)) => (vec![], Some(status)),
        Err(e) => (vec![], Some(e)),
    };
    let hits = match (why, &scope) {
        (None, _) => hits,
        (Some(_), Some(dir)) => walk(dir, &q, LIMIT, Duration::from_secs(15)),
        (Some(why), None) => return Err(format!("{why}. F searches the current folder without the index")),
    };
    Ok(hits.into_iter().filter_map(stat).collect())
}

/// The entry of a found path (it may be gone already).
fn stat(h: FolderHit) -> Option<Entry> {
    let md = std::fs::symlink_metadata(&h.path).ok()?;
    use std::os::windows::fs::MetadataExt;
    let attrs = md.file_attributes();
    Some(Entry {
        dir: md.is_dir() || (h.dir && attrs & 0x10 != 0),
        size: if md.is_dir() { 0 } else { md.len() },
        modified: md.last_write_time(),
        hidden: attrs & 0x6 != 0,
        link: attrs & 0x400 != 0,
        name: h.path,
        note: String::new(),
        free: 0,
    })
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Ask the core's index. Err: Tessel is not running or did not answer.
fn ask(q: &str, scope: Option<&Path>) -> Result<(Vec<FolderHit>, String), String> {
    let conn = Conn::connect_wait(Duration::from_millis(400)).ok_or("Tessel is not running, so there is no drive index")?;
    let id = (std::process::id() as u64) << 32 | NEXT_ID.fetch_add(1, Ordering::Relaxed);
    let req = Request::FindFiles {
        id,
        query: q.to_string(),
        scope: scope.map(|s| s.display().to_string()),
        limit: LIMIT,
        client: 0,
    };
    let line = serde_json::to_string(&req).map_err(|e| e.to_string())?;
    if !conn.write_line(&line) {
        return Err("the drive index did not take the request".into());
    }
    // the reply comes on another thread: a stuck core must not hold a worker forever
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        conn.read_until(|line| match serde_json::from_str::<Event>(line) {
            Ok(Event::Files { id: got, hits, status }) if got == id => {
                let _ = tx.send((hits, status));
                true
            }
            _ => false,
        });
    });
    rx.recv_timeout(Duration::from_secs(10)).map_err(|_| "the drive index did not answer".to_string())
}

/// Without the index: walk `dir` (no links followed), at most `limit` hits and `budget` time.
pub fn walk(dir: &Path, q: &str, limit: usize, budget: Duration) -> Vec<FolderHit> {
    let low = q.to_lowercase();
    // every word with its spellings in the other keyboard layout
    let toks: Vec<Vec<String>> = low
        .split_whitespace()
        .map(|t| std::iter::once(t.to_string()).chain(crate::shell::fuzzy::variants(t)).collect())
        .collect();
    let Some(variants) = toks.iter().max_by_key(|t| t[0].len()).cloned() else { return vec![] };
    let t = Instant::now();
    let mut out = vec![];
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        if t.elapsed() > budget || out.len() >= limit {
            break;
        }
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(ft) = e.file_type() else { continue };
            let name = e.file_name().to_string_lossy().to_lowercase();
            let path = e.path();
            if ft.is_dir() {
                stack.push(path.clone());
            }
            if variants.iter().any(|v| name.contains(v.as_str())) {
                let plow = path.to_string_lossy().to_lowercase();
                if toks.iter().all(|tk| tk.iter().any(|v| plow.contains(v.as_str()))) {
                    let score = if variants.contains(&name) {
                        100
                    } else if variants.iter().any(|v| name.starts_with(v.as_str())) {
                        80
                    } else {
                        40
                    };
                    out.push(FolderHit { path: path.display().to_string(), score, dir: ft.is_dir() });
                }
            }
        }
    }
    out.sort_by(|a, b| b.score.cmp(&a.score).then_with(|| a.path.len().cmp(&b.path.len())));
    out.truncate(limit);
    out
}

/// Name and folder of a result for the list: ("main.rs", "D:\x\src").
pub fn split_name(full: &str) -> (String, String) {
    let p = Path::new(full);
    (entry::name_of(p), p.parent().map(|d| d.display().to_string()).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_walk() {
        let p = new("  report ", Some(PathBuf::from("C:\\x")));
        assert!(is_find(&p) && !is_find(Path::new("C:\\find:1")) && !is_find(Path::new("find:999999")));
        assert_eq!(label(&p).unwrap(), "\"report\" in C:\\x");
        assert_eq!(label(&new("a", None)).unwrap(), "\"a\" on all drives");
        // the results are named by their full path, so a child of the search is the found file itself
        assert_eq!(entry::child(&p, "D:\\a\\b.txt"), PathBuf::from("D:\\a\\b.txt"));
        assert_eq!(split_name("D:\\a\\b.txt"), ("b.txt".into(), "D:\\a".into()));

        let dir = std::env::temp_dir().join(format!("tessel-find-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("deep").join("report")).unwrap();
        std::fs::write(dir.join("deep").join("Report 2026.txt"), b"x").unwrap();
        std::fs::write(dir.join("other.txt"), b"x").unwrap();
        let h = walk(&dir, "report", 10, Duration::from_secs(5));
        assert_eq!(h.len(), 2, "{h:?}");
        assert!(h[0].dir && h[0].path.ends_with("report"), "the exact name first: {h:?}");
        assert_eq!(walk(&dir, "кузщке", 10, Duration::from_secs(5)).len(), 2, "the other keyboard layout");
        assert!(walk(&dir, "deep report 2026", 10, Duration::from_secs(5)).len() == 1);
        if Conn::connect().is_none() {
            let rd = read_dir(&new("report", Some(dir.clone()))).unwrap();
            assert_eq!(rd.len(), 2, "without the core the folder is walked");
            assert!(rd.iter().any(|e| !e.dir && e.size == 1 && e.modified > 0));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
