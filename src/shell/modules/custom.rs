//! Власні модулі бару (`custom/<назва>`): скрипти у прихованій консолі.
//!
//! Режим "interval": запуск раз на `interval` с (з `timeout`), весь вивід — одне оновлення.
//! Режим "stream": процес живе постійно, кожен рядок — оновлення; якщо завершився —
//! перезапуск із наростаючою паузою. Кожен процес — у своєму Job Object з
//! KILL_ON_JOB_CLOSE: зупинка модуля чи вихід оболонки вбиває все дерево процесів.

use std::io::{BufRead, BufReader, Read};
use std::os::windows::io::AsRawHandle;
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::*;
use windows::Win32::Globalization::{CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS, MultiByteToWideChar};
use windows::Win32::System::JobObjects::*;
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::core::PCWSTR;

use super::{Ctl, Output};
use crate::log;

/// Job Object для дерева процесів скрипта.
pub struct Job(HANDLE);

// SAFETY: дескриптор ядра можна використовувати з будь-якого потоку.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    /// `kill_on_close` — закриття дескриптора (і вихід оболонки) вбиває всі процеси Job.
    pub fn new(kill_on_close: bool) -> Option<Job> {
        unsafe {
            let h = CreateJobObjectW(None, PCWSTR::null()).ok()?;
            if kill_on_close {
                let mut info = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
                info.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
                let _ = SetInformationJobObject(
                    h,
                    JobObjectExtendedLimitInformation,
                    &info as *const _ as *const _,
                    std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
                );
            }
            Some(Job(h))
        }
    }

    fn assign(&self, c: &Child) {
        unsafe {
            if let Err(e) = AssignProcessToJobObject(self.0, HANDLE(c.as_raw_handle())) {
                log::warn(format!("бар: процес скрипта не вдалося додати в Job: {e}"));
            }
        }
    }

    /// Вбити всі процеси.
    pub fn kill(&self) {
        unsafe {
            let _ = TerminateJobObject(self.0, 1);
        }
    }
}

impl Drop for Job {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// Налаштування запуску скрипта.
#[derive(Clone, Debug)]
pub struct Spec {
    pub name: String,
    pub exec: String,
    pub stream: bool,
    pub json: bool,
    /// None — запустити один раз (і після кліків).
    pub interval: Option<Duration>,
    pub timeout: Duration,
    pub restart_max: Duration,
}

/// `cmd.exe /D /S /C "<exec>"` без вікна, у папці конфігу.
fn command(exec: &str, name: &str) -> Command {
    let comspec = std::env::var("ComSpec").unwrap_or_else(|_| r"C:\Windows\System32\cmd.exe".into());
    let mut c = Command::new(comspec);
    c.raw_arg(format!("/D /S /C \"{exec}\""));
    c.creation_flags(CREATE_NO_WINDOW.0);
    c.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    c.env("TESSEL_MODULE", name);
    if let Some(dir) = crate::config::config_path().parent().filter(|d| d.is_dir()) {
        c.current_dir(dir);
    }
    c
}

/// Байти виводу → текст: UTF-8, а якщо ні — кодова сторінка консолі (OEM).
pub fn decode(b: &[u8]) -> String {
    let b = b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b);
    if let Ok(s) = std::str::from_utf8(b) {
        return s.to_string();
    }
    unsafe {
        let n = MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, None);
        if n <= 0 {
            return String::from_utf8_lossy(b).into_owned();
        }
        let mut w = vec![0u16; n as usize];
        MultiByteToWideChar(CP_OEMCP, MULTI_BYTE_TO_WIDE_CHAR_FLAGS(0), b, Some(&mut w));
        String::from_utf16_lossy(&w)
    }
}

/// Розібрати вивід. Текст: 1-й рядок — текст, 2-й — підказка, 3-й — клас (як у waybar).
/// JSON: {"text", "tooltip", "class" (рядок або список), "color", "icon", "percentage", "alt"}.
pub fn parse(out: &str, json: bool) -> Result<Output, String> {
    let out = out.trim_matches(|c| c == '\r' || c == '\n' || c == '\u{feff}');
    if !json {
        let mut l = out.lines().map(|l| l.trim_end_matches('\r'));
        let text = l.next().unwrap_or("").to_string();
        let tooltip = l.next().unwrap_or("").to_string();
        let classes = l.next().map(|c| c.split_whitespace().map(String::from).collect()).unwrap_or_default();
        return Ok(Output { text, tooltip, classes, ..Default::default() });
    }
    if out.trim().is_empty() {
        return Ok(Output::default());
    }
    let v: serde_json::Value = serde_json::from_str(out.trim()).map_err(|e| format!("не JSON: {e}"))?;
    let str_of = |k: &str| match v.get(k) {
        Some(serde_json::Value::String(s)) => Some(s.clone()),
        Some(serde_json::Value::Number(n)) => Some(n.to_string()),
        Some(serde_json::Value::Bool(b)) => Some(b.to_string()),
        _ => None,
    };
    let classes = match v.get("class") {
        Some(serde_json::Value::String(s)) => s.split_whitespace().map(String::from).collect(),
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(|x| x.as_str().map(String::from)).collect(),
        _ => vec![],
    };
    let percentage = match v.get("percentage") {
        Some(serde_json::Value::Number(n)) => n.as_f64().map(|f| f as f32),
        Some(serde_json::Value::String(s)) => s.trim().trim_end_matches('%').parse().ok(),
        _ => None,
    };
    Ok(Output {
        text: str_of("text").unwrap_or_default(),
        tooltip: str_of("tooltip").unwrap_or_default(),
        classes,
        color: str_of("color").filter(|s| !s.is_empty()),
        icon: str_of("icon").filter(|s| !s.is_empty()),
        percentage,
        alt: str_of("alt").unwrap_or_default(),
    })
}

/// Записати результат у сховище (з позначкою помилки, якщо вивід не розібрався).
fn publish(name: &str, r: Result<Output, String>, last_err: &mut String) {
    let o = match r {
        Ok(o) => {
            last_err.clear();
            o
        }
        Err(e) => {
            if *last_err != e {
                log::warn(format!("бар: модуль «{name}»: {e}"));
                *last_err = e;
            }
            Output {
                text: "⚠".into(), tooltip: last_err.clone(), classes: vec!["error".into()], ..Default::default()
            }
        }
    };
    let name = name.to_string();
    super::update(move |s| {
        if s.custom.get(&name) == Some(&o) {
            return false;
        }
        s.custom.insert(name, o);
        true
    });
}

/// Один запуск з тайм-аутом; повертає вивід (None — не вдалось / тайм-аут / зупинка).
fn run_once(spec: &Spec, ctl: &Ctl) -> Option<String> {
    let job = Job::new(true).map(Arc::new);
    let mut child = match command(&spec.exec, &spec.name).spawn() {
        Ok(c) => c,
        Err(e) => {
            log::warn(format!("бар: модуль «{}»: не запустився «{}»: {e}", spec.name, spec.exec));
            return None;
        }
    };
    if let Some(j) = &job {
        j.assign(&child);
    }
    ctl.set_job(job.clone());
    let mut out = child.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    let _ = std::thread::Builder::new().name("bar-read".into()).spawn(move || {
        let mut buf = vec![];
        let _ = (&mut out).take(1 << 20).read_to_end(&mut buf);
        let _ = tx.send(buf);
    });
    let res = rx.recv_timeout(spec.timeout);
    if res.is_err() && !ctl.stopped() {
        log::warn(format!("бар: модуль «{}»: скрипт довше {:?} — зупиняю", spec.name, spec.timeout));
    }
    if let Some(j) = &job {
        j.kill();
    }
    let _ = child.kill();
    let _ = child.wait();
    ctl.set_job(None);
    res.ok().map(|b| decode(&b))
}

/// Потік власного модуля.
pub fn worker(spec: Spec, ctl: Arc<Ctl>) {
    let mut last_err = String::new();
    if !spec.stream {
        while !ctl.stopped() {
            if let Some(out) = run_once(&spec, &ctl) {
                if ctl.stopped() {
                    break;
                }
                publish(&spec.name, parse(&out, spec.json), &mut last_err);
            }
            // без interval — чекаємо лише на поштовх (клік)
            let wait = spec.interval.unwrap_or(Duration::from_secs(86_400 * 365));
            if !ctl.wait(wait) {
                break;
            }
        }
        return;
    }
    let mut backoff = Duration::from_secs(1);
    while !ctl.stopped() {
        let started = Instant::now();
        let job = Job::new(true).map(Arc::new);
        match command(&spec.exec, &spec.name).spawn() {
            Ok(mut child) => {
                if let Some(j) = &job {
                    j.assign(&child);
                }
                ctl.set_job(job.clone());
                if let Some(out) = child.stdout.take() {
                    let mut r = BufReader::new(out);
                    let mut line = vec![];
                    loop {
                        line.clear();
                        match r.read_until(b'\n', &mut line) {
                            Ok(0) | Err(_) => break,
                            Ok(_) => {
                                if ctl.stopped() {
                                    break;
                                }
                                let text = decode(&line);
                                if text.trim().is_empty() {
                                    continue;
                                }
                                // у потоці рядок — це лише текст (або цілий JSON)
                                let r = if spec.json {
                                    parse(&text, true)
                                } else {
                                    Ok(Output { text: text.trim_end().to_string(), ..Default::default() })
                                };
                                publish(&spec.name, r, &mut last_err);
                            }
                        }
                    }
                }
                if let Some(j) = &job {
                    j.kill();
                }
                let _ = child.kill();
                let _ = child.wait();
                ctl.set_job(None);
            }
            Err(e) => log::warn(format!("бар: модуль «{}»: не запустився «{}»: {e}", spec.name, spec.exec)),
        }
        if ctl.stopped() {
            break;
        }
        if started.elapsed() > Duration::from_secs(30) {
            backoff = Duration::from_secs(1);
        }
        log::warn(format!("бар: модуль «{}»: скрипт завершився — перезапуск через {:?}", spec.name, backoff));
        if !ctl.wait(backoff) {
            break;
        }
        backoff = (backoff * 2).min(spec.restart_max);
    }
}

/// Дія "shell …": виконати приховано і дочекатися (до 10 хв), вивід ігнорується.
/// Job без KILL_ON_JOB_CLOSE: запущені командою програми (`start …`) живуть далі;
/// дерево вбивається лише на тайм-аут.
pub fn run_detached(cmd: &str) {
    let mut c = command(cmd, "shell");
    c.stdout(Stdio::null());
    let job = Job::new(false);
    match c.spawn() {
        Ok(mut child) => {
            if let Some(j) = &job {
                j.assign(&child);
            }
            let (tx, rx) = std::sync::mpsc::channel();
            let _ = std::thread::Builder::new().name("bar-shell-wait".into()).spawn(move || {
                let _ = tx.send(child.wait());
            });
            if rx.recv_timeout(Duration::from_secs(600)).is_err() {
                log::warn(format!("бар: «{cmd}» працює понад 10 хв — зупиняю"));
                if let Some(j) = &job {
                    j.kill();
                }
            }
        }
        Err(e) => log::warn(format!("бар: не запустилось «{cmd}»: {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_text_and_json() {
        let o = parse("42%\r\nCPU у майнері\r\nwarning hot\r\n", false).unwrap();
        assert_eq!((o.text.as_str(), o.tooltip.as_str()), ("42%", "CPU у майнері"));
        assert_eq!(o.classes, vec!["warning", "hot"]);
        let o = parse(r##"{"text": "61 MH/s", "tooltip": "2 GPU", "class": ["ok"], "percentage": 61, "icon": "flash", "color": "#ff0"}"##, true).unwrap();
        assert_eq!(o.text, "61 MH/s");
        assert_eq!(o.percentage, Some(61.0));
        assert_eq!(o.classes, vec!["ok"]);
        assert_eq!(o.icon.as_deref(), Some("flash"));
        assert_eq!(o.color.as_deref(), Some("#ff0"));
        let o = parse(r#"{"text": 5, "class": "a b", "percentage": "30%"}"#, true).unwrap();
        assert_eq!((o.text.as_str(), o.classes.len(), o.percentage), ("5", 2, Some(30.0)));
        assert!(parse("oops", true).is_err());
        assert_eq!(parse("", true).unwrap(), Output::default());
    }

    #[test]
    fn decode_bytes() {
        assert_eq!(decode("Привіт".as_bytes()), "Привіт");
        assert_eq!(decode(&[0xEF, 0xBB, 0xBF, b'o', b'k']), "ok");
        // не UTF-8 — не панікує
        assert!(!decode(&[0xAF, 0xE0, 0xA8]).is_empty());
    }

    #[test]
    fn runs_hidden_script_with_timeout() {
        let ctl = Ctl::new();
        let spec = Spec {
            name: "test".into(),
            exec: "echo hello& echo tip".into(),
            stream: false,
            json: false,
            interval: None,
            timeout: Duration::from_secs(10),
            restart_max: Duration::from_secs(5),
        };
        let out = run_once(&spec, &ctl).unwrap();
        let o = parse(&out, false).unwrap();
        assert_eq!((o.text.trim(), o.tooltip.trim()), ("hello", "tip"));
        let slow = Spec { exec: "ping -n 30 127.0.0.1 >nul".into(), timeout: Duration::from_millis(300), ..spec };
        let t = Instant::now();
        assert!(run_once(&slow, &ctl).is_none());
        assert!(t.elapsed() < Duration::from_secs(10));
    }
}
