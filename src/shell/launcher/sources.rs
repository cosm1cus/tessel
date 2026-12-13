//! Джерела власних вкладок лаунчера, які не можна читати в потоці інтерфейсу:
//! вміст тек (`dirs = [...]`) і скрипти (як script mode у rofi).
//!
//! Усе працює у фонових потоках; результат складається в `DONE`, а інтерфейс будиться
//! через `post_wake` і забирає його в `take()`.
//!
//! Скрипт друкує по рядку на елемент: `текст\tпідпис\tіконка\tдані` (усе після тексту —
//! необов'язкове) або JSON `{"text": …, "sub": …, "icon": …, "data": …, "exec": …}`.
//! Коли рядок вибрано, скрипт запускається знову з TESSEL_SELECTION / TESSEL_DATA у
//! середовищі; новий вивід — новий список, порожній — лаунчер закривається.

use std::io::Read;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{HANDLE, WAIT_TIMEOUT};
use windows::Win32::Globalization::{CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
use windows::Win32::System::Threading::WaitForSingleObject;

use super::{Item, Kind};
use crate::log;
use crate::shell::launcher_cfg::{self as lcfg, TabCfg};

/// Більше елементів з тек не беремо (пам'ять і швидкість фільтра).
const MAX_ITEMS: usize = 5000;
/// Більше виводу скрипту не читаємо.
const MAX_OUTPUT: usize = 4 << 20;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;

/// Результат фонової роботи для вкладки `tab`.
pub struct Done {
    pub tab: String,
    pub ticket: u64,
    pub result: Result<Vec<Item>, String>,
    /// Порожній результат означає «закрити лаунчер» (скрипт після вибору нічого не вивів).
    pub close_on_empty: bool,
}

static DONE: Mutex<Vec<Done>> = Mutex::new(Vec::new());

fn finish(d: Done) {
    DONE.lock().unwrap().push(d);
    crate::shell::post_wake();
}

/// Забрати готові результати.
pub fn take() -> Vec<Done> {
    std::mem::take(&mut *DONE.lock().unwrap())
}

// ---------- теки ----------

/// Прочитати вміст тек вкладки у фоні.
pub fn spawn_dirs(cfg: TabCfg, tab: String, ticket: u64) {
    std::thread::spawn(move || {
        let t = Instant::now();
        let items = scan_dirs(&cfg);
        log::debug(format!("лаунчер: вкладка «{tab}» — {} шт. за {} мс", items.len(), t.elapsed().as_millis()));
        finish(Done { tab, ticket, result: Ok(items), close_on_empty: false });
    });
}

pub fn scan_dirs(cfg: &TabCfg) -> Vec<Item> {
    let mut out = vec![];
    let ex: Vec<String> = cfg.exclude.iter().map(|e| e.trim().to_lowercase()).filter(|e| !e.is_empty()).collect();
    for root in &cfg.dirs {
        let root = lcfg::expand(root);
        if !Path::new(&root).is_dir() {
            log::warn(format!("лаунчер: вкладка «{}»: теки «{root}» немає", cfg.name));
            continue;
        }
        walk(Path::new(&root), cfg.depth.max(1), cfg, &ex, &mut out);
    }
    out
}

fn walk(dir: &Path, depth: usize, cfg: &TabCfg, ex: &[String], out: &mut Vec<Item>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        if out.len() >= MAX_ITEMS {
            return;
        }
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(md) = e.metadata() else { continue };
        let attrs = md.file_attributes();
        if !cfg.hidden && attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0 {
            continue;
        }
        if ex.iter().any(|x| lcfg::glob(x, &name)) {
            continue;
        }
        let path = e.path().to_string_lossy().to_string();
        let is_dir = md.is_dir();
        let shown = if is_dir { cfg.shows_dirs() } else { cfg.shows_files() };
        if shown && lcfg::glob_any(&cfg.pattern, &name) {
            let sub = dir.to_string_lossy().to_string();
            let kind = if is_dir { Kind::Folder(path.clone()) } else { Kind::File(path.clone()) };
            out.push(Item::new(name, sub, kind));
        }
        // у посилання (junction, symlink) не заходимо — там бувають петлі
        if is_dir && depth > 1 && attrs & FILE_ATTRIBUTE_REPARSE_POINT == 0 {
            walk(&e.path(), depth - 1, cfg, ex, out);
        }
    }
}

// ---------- скрипти ----------

/// Що вибрано в списку скрипту (для повторного запуску).
#[derive(Clone, Debug, Default)]
pub struct Selection {
    pub text: String,
    pub data: String,
    /// 0 — перший запуск, 1 — вибрано рядок, 2 — введено свій текст (як ROFI_RETV).
    pub retv: u8,
}

/// Запустити скрипт вкладки у фоні. `sel` — None для першого запуску.
pub fn spawn_script(cfg: TabCfg, tab: String, ticket: u64, sel: Option<Selection>, query: String) {
    std::thread::spawn(move || {
        let close_on_empty = sel.is_some();
        let result = run_script(&cfg, sel.as_ref(), &query).map(|out| parse_output(&out).into_iter().map(Row::into_item).collect());
        if let Err(e) = &result {
            log::warn(format!("лаунчер: скрипт вкладки «{tab}»: {e}"));
        }
        finish(Done { tab, ticket, result, close_on_empty });
    });
}

/// Команда для рядка `script`: .ps1 — через PowerShell, .cmd / .bat — через cmd, інше — як є.
fn script_command(script: &str) -> Command {
    let (file, args) = crate::launch::split_command(script);
    let file = lcfg::expand(&file);
    let low = file.to_lowercase();
    let mut c;
    if low.ends_with(".ps1") {
        c = Command::new("powershell.exe");
        c.raw_arg(format!("-NoProfile -NonInteractive -ExecutionPolicy Bypass -File \"{file}\" {args}"));
    } else if low.ends_with(".cmd") || low.ends_with(".bat") {
        c = Command::new("cmd.exe");
        c.raw_arg(format!("/D /S /C \"\"{file}\" {args}\""));
    } else {
        c = Command::new(&file);
        if !args.is_empty() {
            c.raw_arg(&args);
        }
    }
    c
}

/// Виконати скрипт і повернути його вивід (текстом).
pub fn run_script(cfg: &TabCfg, sel: Option<&Selection>, query: &str) -> Result<String, String> {
    let mut cmd = script_command(&cfg.script);
    let cwd = if cfg.cwd.trim().is_empty() { std::env::var("USERPROFILE").unwrap_or_default() } else { lcfg::expand(&cfg.cwd) };
    if Path::new(&cwd).is_dir() {
        cmd.current_dir(&cwd);
    }
    let sel = sel.cloned().unwrap_or_default();
    cmd.env("TESSEL_SELECTION", &sel.text)
        .env("TESSEL_DATA", &sel.data)
        .env("TESSEL_RETV", sel.retv.to_string())
        .env("TESSEL_QUERY", query)
        .env("TESSEL_TAB", cfg.name.trim())
        .env("PYTHONIOENCODING", "utf-8")
        .env("PYTHONUTF8", "1");
    let timeout = Duration::from_millis(cfg.timeout_ms.clamp(100, 600_000));
    let (out, err, code) = exec(cmd, timeout)?;
    if code != Some(0) {
        let e = err.trim();
        log::warn(format!("лаунчер: скрипт «{}» завершився з кодом {code:?}{}", cfg.script, if e.is_empty() { String::new() } else { format!(": {}", e.chars().take(400).collect::<String>()) }));
    }
    Ok(out)
}

/// Запустити процес без вікна, дочекатися (не довше `timeout`) і прочитати stdout / stderr.
pub fn exec(mut cmd: Command, timeout: Duration) -> Result<(String, String, Option<i32>), String> {
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).creation_flags(CREATE_NO_WINDOW);
    let mut child = cmd.spawn().map_err(|e| format!("не вдалося запустити: {e}"))?;
    let out_rx = reader(child.stdout.take());
    let err_rx = reader(child.stderr.take());
    let h = HANDLE(child.as_raw_handle());
    let w = unsafe { WaitForSingleObject(h, timeout.as_millis().min(u32::MAX as u128 - 1) as u32) };
    if w == WAIT_TIMEOUT {
        let _ = child.kill();
        let _ = child.wait();
        return Err(format!("не відповів за {:.1} с", timeout.as_secs_f32()));
    }
    let code = child.wait().ok().and_then(|s| s.code());
    Ok((decode(&collect(out_rx)), decode(&collect(err_rx)), code))
}

/// Читати потік у фоні шматками (щоб дочірній процес не блокувався на повному каналі).
fn reader<R: Read + Send + 'static>(r: Option<R>) -> Receiver<Vec<u8>> {
    let (tx, rx) = channel();
    if let Some(mut r) = r {
        std::thread::spawn(move || {
            let mut buf = [0u8; 8192];
            let mut total = 0;
            loop {
                match r.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        total += n;
                        // понад межу читаємо далі, але не зберігаємо
                        if total <= MAX_OUTPUT && tx.send(buf[..n].to_vec()).is_err() {
                            break;
                        }
                    }
                }
            }
        });
    }
    rx
}

/// Зібрати прочитане. Процес уже завершився; якщо канал тримає його нащадок
/// (скрипт запустив програму), чекаємо щонайбільше 300 мс.
fn collect(rx: Receiver<Vec<u8>>) -> Vec<u8> {
    let deadline = Instant::now() + Duration::from_millis(300);
    let mut out = vec![];
    // Timeout чи Disconnected — однаково кінець
    while let Ok(chunk) = rx.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        out.extend_from_slice(&chunk);
    }
    out
}

/// Байти виводу → текст: UTF-8 (з BOM чи без), інакше кодова сторінка консолі (OEM).
pub fn decode(b: &[u8]) -> String {
    decode_cp(b, CP_OEMCP)
}

/// Те саме з явною запасною кодовою сторінкою.
pub fn decode_cp(b: &[u8], cp: u32) -> String {
    let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b);
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    unsafe {
        let n = MultiByteToWideChar(cp, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, None);
        if n > 0 {
            let mut w = vec![0u16; n as usize];
            let n = MultiByteToWideChar(cp, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, Some(&mut w));
            if n > 0 {
                return String::from_utf16_lossy(&w[..n as usize]);
            }
        }
    }
    String::from_utf8_lossy(b).to_string()
}

/// Рядок виводу скрипту.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub text: String,
    pub sub: String,
    pub icon: String,
    pub data: String,
    /// Якщо задано — вибір рядка запускає цю команду замість повторного запуску скрипту.
    pub exec: String,
}

impl Row {
    fn into_item(self) -> Item {
        let mut it = Item::new(self.text, self.sub, Kind::Script { data: self.data, exec: self.exec });
        it.icon = self.icon;
        it
    }
}

/// Розібрати вивід скрипту: рядки з табами або JSON-об'єкти. Порожні рядки пропускаються.
pub fn parse_output(out: &str) -> Vec<Row> {
    let mut rows = vec![];
    for line in out.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() {
            continue;
        }
        if rows.len() >= MAX_ITEMS {
            break;
        }
        if line.trim_start().starts_with('{')
            && let Ok(serde_json::Value::Object(o)) = serde_json::from_str::<serde_json::Value>(line)
        {
            let get = |keys: &[&str]| {
                keys.iter()
                    .find_map(|k| o.get(*k))
                    .map(|v| match v {
                        serde_json::Value::String(s) => s.clone(),
                        serde_json::Value::Null => String::new(),
                        other => other.to_string(),
                    })
                    .unwrap_or_default()
            };
            let text = get(&["text", "name", "title"]);
            if !text.is_empty() {
                rows.push(Row { text, sub: get(&["sub", "subtitle", "description"]), icon: get(&["icon"]), data: get(&["data"]), exec: get(&["exec"]) });
            }
            continue;
        }
        let mut parts = line.split('\t');
        let text = parts.next().unwrap_or_default().to_string();
        if text.trim().is_empty() {
            continue;
        }
        let mut next = || parts.next().unwrap_or_default().to_string();
        let (sub, icon, data) = (next(), next(), next());
        rows.push(Row { text, sub, icon, data, exec: String::new() });
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_script_output() {
        let r = parse_output("один\n\nдва\tпідпис\t\u{E8B7}\tid-2\r\n{\"text\":\"три\",\"data\":3,\"exec\":\"notepad\"}\n{\"sub\":\"без тексту\"}\n{зламаний json\n\t\n");
        assert_eq!(r.len(), 4, "{r:?}");
        assert_eq!(r[0], Row { text: "один".into(), ..Default::default() });
        assert_eq!(r[1], Row { text: "два".into(), sub: "підпис".into(), icon: "\u{E8B7}".into(), data: "id-2".into(), exec: String::new() });
        assert_eq!((r[2].text.as_str(), r[2].data.as_str(), r[2].exec.as_str()), ("три", "3", "notepad"));
        assert_eq!(r[3].text, "{зламаний json");
    }

    #[test]
    fn decodes_output() {
        assert_eq!(decode("тест".as_bytes()), "тест");
        assert_eq!(decode(b"\xEF\xBB\xBFabc"), "abc");
        // «тест» у CP866
        assert_eq!(decode_cp(&[0xE2, 0xA5, 0xE1, 0xE2], 866), "тест");
    }

    #[test]
    fn runs_scripts_with_selection_and_timeout() {
        let tab = |script: &str, timeout_ms: u64| TabCfg { name: "t".into(), script: script.into(), timeout_ms, ..Default::default() };
        let sel = Selection { text: "вибране".into(), data: "d1".into(), retv: 1 };
        let out = run_script(&tab("cmd.exe /D /C echo %TESSEL_RETV%:%TESSEL_DATA%", 10_000), Some(&sel), "").unwrap();
        assert_eq!(out.trim(), "1:d1");
        let out = run_script(&tab("cmd.exe /D /C echo a& echo b", 10_000), None, "").unwrap();
        assert_eq!(parse_output(&out).len(), 2);
        let t = Instant::now();
        let e = run_script(&tab("ping.exe -n 30 127.0.0.1", 400), None, "").unwrap_err();
        assert!(e.contains("не відповів"), "{e}");
        assert!(t.elapsed() < Duration::from_secs(5));
        assert!(run_script(&tab("no-such-program-tessel.exe", 1000), None, "").is_err());
    }

    #[test]
    fn scans_dirs() {
        let root = std::env::temp_dir().join(format!("tessel-launcher-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("a").join("deep")).unwrap();
        std::fs::create_dir_all(root.join("node_modules")).unwrap();
        std::fs::write(root.join("x.md"), "").unwrap();
        std::fs::write(root.join("a").join("y.txt"), "").unwrap();
        let mut cfg = TabCfg { name: "t".into(), dirs: vec![root.to_string_lossy().to_string()], exclude: vec!["node_modules".into()], ..Default::default() };
        let names = |cfg: &TabCfg| {
            let mut v: Vec<String> = scan_dirs(cfg).into_iter().map(|i| i.title).collect();
            v.sort();
            v
        };
        assert_eq!(names(&cfg), vec!["a"]);
        cfg.depth = 2;
        assert_eq!(names(&cfg), vec!["a", "deep"]);
        cfg.show = "files".into();
        assert_eq!(names(&cfg), vec!["x.md", "y.txt"]);
        cfg.pattern = "*.md".into();
        assert_eq!(names(&cfg), vec!["x.md"]);
        cfg.show = "all".into();
        cfg.pattern = String::new();
        assert_eq!(names(&cfg).len(), 4);
        let _ = std::fs::remove_dir_all(&root);
    }
}
