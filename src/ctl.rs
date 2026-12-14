//! tessel-msg: argument parsing and views of the core state (pure logic; the process is src/bin/msg.rs).

use serde_json::{Value, json};

use crate::ipc::State;

/// tessel-msg exit codes.
pub const EXIT_OK: u8 = 0;
/// The core replied with an error (unknown command, no window…).
pub const EXIT_FAILED: u8 = 1;
/// Invalid arguments.
pub const EXIT_USAGE: u8 = 2;
/// The core is not running or did not reply.
pub const EXIT_NO_CORE: u8 = 3;

pub const HELP: &str = "\
tessel-msg: control Tessel from the console and scripts.

Usage:
  tessel-msg [--compact] <command> [args…]

Core commands (the same as in the config's [keys]):
  tessel-msg workspace 3            switch to workspace 3
  tessel-msg focus-window firefox   focus an app's window (again: the next one)
  tessel-msg focus-window 0x1a2b    focus a window by HWND
  tessel-msg move-to-monitor 2      move the focused window to monitor 2 (or left/right/up/down)
  tessel-msg exec-shell \"echo hi > %TEMP%\\t.txt\"   run via cmd /c without a window
  tessel-msg notify Build done      show an on-screen notification
  tessel-msg submap resize          enter a key submap (submap reset: leave it)
  Prints \"ok\" and exits with code 0, or prints an error and exits with code 1.

State queries (JSON, indented by default; --compact: one line):
  tessel-msg state                  full core state
  tessel-msg workspaces             workspaces 1–9: monitor, window count, focus
  tessel-msg monitors               monitors: device, rectangle, workspace
  tessel-msg windows                managed windows with titles (and the scratchpad)
  tessel-msg focused                focused window or null

Events:
  tessel-msg subscribe [event…]     print events as JSON lines until stopped (Ctrl+C)
    Events: startup workspace focus open close monitors game pause submap quit
           (no arguments: all of these), plus state, launcher, cheatsheet and popup on request only;
           all: everything.

Other:
  -h, --help     this help
  --version      version
  --             everything after is a core command (if it matches a query name)

Exit codes: 0 = success, 1 = the core returned an error, 2 = invalid arguments,
3 = the core is not running or did not reply.
Non-Latin characters in JSON are escaped (\\uXXXX), so the output is safe to read with any code page.";

/// Events that `subscribe` shows without arguments.
pub const DEFAULT_EVENTS: &[&str] =
    &["startup", "workspace", "focus", "open", "close", "monitors", "game", "pause", "submap", "quit"];
/// Events that can be named explicitly (besides all the default ones).
const EXTRA_EVENTS: &[&str] = &["state", "launcher", "cheatsheet", "popup"];

#[derive(Debug, Clone, PartialEq)]
pub enum Mode {
    Help,
    Version,
    Command(String),
    State,
    Workspaces,
    Monitors,
    Windows,
    Focused,
    /// Empty list: DEFAULT_EVENTS; ["all"]: everything.
    Subscribe(Vec<String>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Opts {
    pub compact: bool,
    pub mode: Mode,
}

pub fn parse_args(args: &[String]) -> Result<Opts, String> {
    let mut compact = false;
    let mut i = 0;
    let mut force_cmd = false;
    while i < args.len() {
        match args[i].as_str() {
            "--compact" | "-c" => compact = true,
            "-h" | "--help" | "help" | "/?" => return Ok(Opts { compact, mode: Mode::Help }),
            "--version" | "-V" => return Ok(Opts { compact, mode: Mode::Version }),
            "--" => {
                force_cmd = true;
                i += 1;
                break;
            }
            a if a.starts_with("--") => return Err(format!("unknown option \"{a}\"")),
            _ => break,
        }
        i += 1;
    }
    let rest = &args[i..];
    let Some(head) = rest.first() else {
        return Err("no command given".into());
    };
    let no_args =
        |m: Mode| if rest.len() == 1 { Ok(m) } else { Err(format!("\"{head}\" takes no arguments")) };
    let mode = match head.as_str() {
        _ if force_cmd => Mode::Command(rest.join(" ")),
        "state" => no_args(Mode::State)?,
        "workspaces" => no_args(Mode::Workspaces)?,
        "monitors" => no_args(Mode::Monitors)?,
        "windows" => no_args(Mode::Windows)?,
        "focused" => no_args(Mode::Focused)?,
        "subscribe" => {
            let evs: Vec<String> = rest[1..].iter().map(|e| e.trim().to_lowercase()).collect();
            if let Some(bad) = evs
                .iter()
                .find(|e| *e != "all" && !DEFAULT_EVENTS.contains(&e.as_str()) && !EXTRA_EVENTS.contains(&e.as_str()))
            {
                return Err(format!("unknown event \"{bad}\""));
            }
            Mode::Subscribe(evs)
        }
        _ => Mode::Command(rest.join(" ")),
    };
    Ok(Opts { compact, mode })
}

/// Whether to print an event with the "t" field = `t` under the filter `filter`.
pub fn event_wanted(filter: &[String], t: &str) -> bool {
    match t {
        // replies and folder search are internal, not events
        "reply" | "folders" => false,
        _ if filter.iter().any(|f| f == "all") => true,
        _ if filter.is_empty() => DEFAULT_EVENTS.contains(&t),
        _ => filter.iter().any(|f| f == t),
    }
}

/// Escapes every non-ASCII character as \uXXXX (valid JSON, independent of the console code page).
pub fn ascii_json(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_ascii() {
            out.push(c);
        } else {
            let mut buf = [0u16; 2];
            for u in c.encode_utf16(&mut buf) {
                out.push_str(&format!("\\u{u:04x}"));
            }
        }
    }
    out
}

pub fn render(v: &impl serde::Serialize, compact: bool) -> String {
    let s = if compact { serde_json::to_string(v) } else { serde_json::to_string_pretty(v) };
    ascii_json(&s.unwrap_or_else(|_| "null".into()))
}

pub fn workspaces_view(s: &State) -> Value {
    let list: Vec<Value> = s
        .workspaces
        .iter()
        .map(|w| {
            let mon = s.monitors.iter().position(|m| m.ws == w.n);
            json!({
                "n": w.n,
                "monitor": mon.map(|i| i + 1),
                "visible": mon.is_some(),
                "focused": mon.map(|i| s.monitors[i].focused).unwrap_or(false),
                "windows": w.windows.len(),
                "focus": w.focus,
                "fullscreen": w.fullscreen,
            })
        })
        .collect();
    Value::Array(list)
}

pub fn monitors_view(s: &State) -> Value {
    let list: Vec<Value> = s
        .monitors
        .iter()
        .enumerate()
        .map(|(i, m)| json!({"n": i + 1, "device": m.device, "rect": m.rect, "ws": m.ws, "focused": m.focused}))
        .collect();
    Value::Array(list)
}

/// `title` / `exe`: look up a window's title and exe (in the process via Win32, in tests a stub).
pub fn windows_view(s: &State, title: &dyn Fn(isize) -> String, exe: &dyn Fn(isize) -> String) -> Value {
    let mut list: Vec<Value> = vec![];
    for w in &s.workspaces {
        for x in &w.windows {
            list.push(json!({
                "hwnd": x.hwnd,
                "exe": x.exe,
                "title": title(x.hwnd),
                "ws": w.n,
                "floating": x.floating,
                "minimized": x.minimized,
                "focused": s.focused == Some(x.hwnd),
                "scratch": false,
            }));
        }
    }
    for &h in &s.scratch {
        list.push(json!({
            "hwnd": h,
            "exe": exe(h),
            "title": title(h),
            "ws": null,
            "floating": true,
            "minimized": false,
            "focused": false,
            "scratch": true,
        }));
    }
    Value::Array(list)
}

pub fn focused_view(s: &State, title: &dyn Fn(isize) -> String, exe: &dyn Fn(isize) -> String) -> Value {
    let Some(f) = s.focused else { return Value::Null };
    match windows_view(s, title, exe) {
        Value::Array(v) => v.into_iter().find(|w| w["hwnd"] == json!(f)).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ipc::{MonState, WinState, WsState};

    fn args(s: &str) -> Vec<String> {
        s.split_whitespace().map(String::from).collect()
    }

    #[test]
    fn parses_args() {
        let p = |s: &str| parse_args(&args(s));
        assert_eq!(p("workspace 3").unwrap().mode, Mode::Command("workspace 3".into()));
        assert_eq!(p("--compact state").unwrap(), Opts { compact: true, mode: Mode::State });
        assert_eq!(p("windows").unwrap().mode, Mode::Windows);
        assert_eq!(p("subscribe").unwrap().mode, Mode::Subscribe(vec![]));
        assert_eq!(
            p("subscribe Focus workspace").unwrap().mode,
            Mode::Subscribe(vec!["focus".into(), "workspace".into()])
        );
        assert!(p("subscribe nope").is_err());
        assert!(p("state now").is_err());
        assert!(p("").is_err());
        assert!(p("--nope state").is_err());
        assert_eq!(p("-- state").unwrap().mode, Mode::Command("state".into()));
        assert_eq!(p("--help").unwrap().mode, Mode::Help);
        assert_eq!(p("notify Привіт світ").unwrap().mode, Mode::Command("notify Привіт світ".into()));
    }

    #[test]
    fn filters_events() {
        assert!(event_wanted(&[], "focus"));
        assert!(!event_wanted(&[], "state"));
        assert!(!event_wanted(&[], "reply"));
        assert!(event_wanted(&["state".into()], "state"));
        assert!(!event_wanted(&["state".into()], "focus"));
        assert!(event_wanted(&["all".into()], "launcher"));
        assert!(!event_wanted(&["all".into()], "folders"));
    }

    #[test]
    fn escapes_non_ascii() {
        let out = ascii_json("{\"t\":\"Пї 😀\"}");
        assert!(out.is_ascii());
        let bs = char::from(92);
        let want = format!("{bs}u041f{bs}u0457 {bs}ud83d{bs}ude00");
        assert!(out.contains(&want), "{out}");
        let v: Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["t"], "Пї 😀");
    }

    #[test]
    fn views() {
        let s = State {
            monitors: vec![
                MonState { device: "D1".into(), ws: 2, focused: true, ..Default::default() },
                MonState { device: "D2".into(), ws: 5, focused: false, ..Default::default() },
            ],
            workspaces: (1..=9)
                .map(|n| WsState {
                    n,
                    windows: if n == 2 {
                        vec![WinState { hwnd: 10, exe: "a.exe".into(), ..Default::default() }]
                    } else {
                        vec![]
                    },
                    ..Default::default()
                })
                .collect(),
            focused: Some(10),
            scratch: vec![77],
            ..Default::default()
        };
        let ws = workspaces_view(&s);
        assert_eq!(ws[1]["monitor"], 1);
        assert_eq!(ws[1]["focused"], true);
        assert_eq!(ws[1]["windows"], 1);
        assert_eq!(ws[4]["monitor"], 2);
        assert_eq!(ws[0]["monitor"], Value::Null);
        let m = monitors_view(&s);
        assert_eq!(m[1]["n"], 2);
        assert_eq!(m[1]["ws"], 5);
        let t = |h: isize| format!("t{h}");
        let e = |_: isize| "s.exe".to_string();
        let w = windows_view(&s, &t, &e);
        assert_eq!(w.as_array().unwrap().len(), 2);
        assert_eq!(w[0]["title"], "t10");
        assert_eq!(w[1]["scratch"], true);
        assert_eq!(w[1]["exe"], "s.exe");
        assert_eq!(focused_view(&s, &t, &e)["hwnd"], 10);
        let none = State { focused: None, ..s };
        assert_eq!(focused_view(&none, &t, &e), Value::Null);
    }
}
