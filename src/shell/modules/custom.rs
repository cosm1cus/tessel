//! Custom bar modules (`custom/<name>`): scripts in a hidden console.
//!
//! "interval" mode: runs every `interval` s (with a `timeout`); the whole output is one update.
//! "stream" mode: the process runs continuously, each line is an update; if it exits —
//! restart with an increasing delay. Each process runs in its own Job Object with
//! KILL_ON_JOB_CLOSE: stopping the module or exiting the shell kills the whole process tree.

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

/// Job Object for the script's process tree.
pub struct Job(HANDLE);

// SAFETY: a kernel handle can be used from any thread.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    /// `kill_on_close` — closing the handle (and exiting the shell) kills all processes in the Job.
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
                log::warn(format!("bar: failed to add the script process to the Job: {e}"));
            }
        }
    }

    /// Kill all processes.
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

/// Script launch settings.
#[derive(Clone, Debug)]
pub struct Spec {
    pub name: String,
    pub exec: String,
    pub stream: bool,
    pub json: bool,
    /// None — run once (and again after clicks).
    pub interval: Option<Duration>,
    pub timeout: Duration,
    pub restart_max: Duration,
}

/// `cmd.exe /D /S /C "<exec>"` with no window, in the config folder.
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

/// Output bytes → text: UTF-8, or else the console code page (OEM).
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

/// Parse the output. Text: line 1 — text, line 2 — tooltip, line 3 — class (like waybar).
/// JSON: {"text", "tooltip", "class" (string or list), "color", "icon", "percentage", "alt"}.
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
    let v: serde_json::Value = serde_json::from_str(out.trim()).map_err(|e| format!("not JSON: {e}"))?;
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

/// Write the result into the store (marked as an error if the output couldn't be parsed).
fn publish(name: &str, r: Result<Output, String>, last_err: &mut String) {
    let o = match r {
        Ok(o) => {
            last_err.clear();
            o
        }
        Err(e) => {
            if *last_err != e {
                log::warn(format!("bar: module \"{name}\": {e}"));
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

/// One run with a timeout; returns the output (None — failed / timed out / stopped).
fn run_once(spec: &Spec, ctl: &Ctl) -> Option<String> {
    let job = Job::new(true).map(Arc::new);
    let mut child = match command(&spec.exec, &spec.name).spawn() {
        Ok(c) => c,
        Err(e) => {
            log::warn(format!("bar: module \"{}\": failed to start \"{}\": {e}", spec.name, spec.exec));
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
        log::warn(format!("bar: module \"{}\": script ran longer than {:?} — stopping it", spec.name, spec.timeout));
    }
    if let Some(j) = &job {
        j.kill();
    }
    let _ = child.kill();
    let _ = child.wait();
    ctl.set_job(None);
    res.ok().map(|b| decode(&b))
}

/// Thread of a custom module.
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
            // no interval — wait only for a nudge (click)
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
                                // in stream mode a line is just text (or a whole JSON object)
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
            Err(e) => log::warn(format!("bar: module \"{}\": failed to start \"{}\": {e}", spec.name, spec.exec)),
        }
        if ctl.stopped() {
            break;
        }
        if started.elapsed() > Duration::from_secs(30) {
            backoff = Duration::from_secs(1);
        }
        log::warn(format!("bar: module \"{}\": script exited — restarting in {:?}", spec.name, backoff));
        if !ctl.wait(backoff) {
            break;
        }
        backoff = (backoff * 2).min(spec.restart_max);
    }
}

/// "shell …" action: run hidden and wait (up to 10 min); output is ignored.
/// Job without KILL_ON_JOB_CLOSE: apps started by the command (`start …`) keep running;
/// the tree is killed only on timeout.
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
                log::warn(format!("bar: \"{cmd}\" has been running for over 10 min — stopping it"));
                if let Some(j) = &job {
                    j.kill();
                }
            }
        }
        Err(e) => log::warn(format!("bar: failed to start \"{cmd}\": {e}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_text_and_json() {
        let o = parse("42%\r\nCPU package temperature\r\nwarning hot\r\n", false).unwrap();
        assert_eq!((o.text.as_str(), o.tooltip.as_str()), ("42%", "CPU package temperature"));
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
        // not UTF-8 — doesn't panic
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
