//! tessel-msg — console IPC client for the core: commands, state, event subscription.
//! Connects to the core's pipe as a plain client (no Hello), so it does not affect the shell.
//! Help: `tessel-msg --help`, docs/customization/scripting.md.

use std::io::Write;
use std::process::ExitCode;
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use tessel::ctl::{self, EXIT_FAILED, EXIT_NO_CORE, EXIT_OK, EXIT_USAGE, Mode};
use tessel::ipc::{Conn, Event, Request, State};

/// How long to wait for the core to open the pipe (it may have just started).
const CONNECT_WAIT: Duration = Duration::from_secs(1);
/// How long to wait for a command reply / the first state.
const REPLY_WAIT: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let opts = match ctl::parse_args(&args) {
        Ok(o) => o,
        Err(e) => {
            eprintln!("tessel-msg: {e}\nSee: tessel-msg --help");
            return ExitCode::from(EXIT_USAGE);
        }
    };
    let code = match opts.mode {
        Mode::Help => {
            println!("{}", ctl::HELP);
            EXIT_OK
        }
        Mode::Version => {
            println!("tessel-msg {}", env!("CARGO_PKG_VERSION"));
            EXIT_OK
        }
        Mode::Command(cmd) => run_command(&cmd),
        Mode::Subscribe(evs) => subscribe(evs),
        view => match fetch_state() {
            Ok(s) => {
                let title = |h: isize| tessel::win::title(h);
                let exe = |h: isize| tessel::win::exe_of_pid(tessel::win::pid(h));
                let v = match view {
                    Mode::Workspaces => ctl::workspaces_view(&s),
                    Mode::Monitors => ctl::monitors_view(&s),
                    Mode::Windows => ctl::windows_view(&s, &title, &exe),
                    Mode::Focused => ctl::focused_view(&s, &title, &exe),
                    _ => serde_json::to_value(&s).unwrap_or_default(),
                };
                print_line(&ctl::render(&v, opts.compact));
                EXIT_OK
            }
            Err(code) => code,
        },
    };
    ExitCode::from(code)
}

fn print_line(s: &str) -> bool {
    writeln!(std::io::stdout().lock(), "{s}").is_ok()
}

fn connect() -> Result<Arc<Conn>, u8> {
    match Conn::connect_wait(CONNECT_WAIT) {
        Some(c) => Ok(Arc::new(c)),
        None => {
            eprintln!("tessel-msg: the Tessel core is not running (no pipe {})", tessel::ipc::PIPE);
            Err(EXIT_NO_CORE)
        }
    }
}

/// Read lines from the pipe on a separate thread (so the main thread can wait with a timeout).
fn reader(c: &Arc<Conn>) -> Receiver<String> {
    let (tx, rx) = channel::<String>();
    let c = c.clone();
    std::thread::spawn(move || {
        c.read_lines(|l| {
            let _ = tx.send(l.to_string());
        })
    });
    rx
}

/// Wait for the first event for which `f` returns Some.
fn wait_for<T>(rx: &Receiver<String>, mut f: impl FnMut(Event) -> Option<T>) -> Result<T, u8> {
    let deadline = Instant::now() + REPLY_WAIT;
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        match rx.recv_timeout(left) {
            Ok(line) => {
                if let Ok(ev) = serde_json::from_str::<Event>(&line)
                    && let Some(t) = f(ev)
                {
                    return Ok(t);
                }
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {
                eprintln!("tessel-msg: the core did not reply within {} s", REPLY_WAIT.as_secs());
                return Err(EXIT_NO_CORE);
            }
            Err(_) => {
                eprintln!("tessel-msg: the core closed the connection");
                return Err(EXIT_NO_CORE);
            }
        }
    }
}

fn fetch_state() -> Result<State, u8> {
    let c = connect()?;
    let rx = reader(&c);
    // the core sends the latest state right after connecting
    wait_for(&rx, |e| match e {
        Event::State(s) => Some(s),
        _ => None,
    })
}

fn run_command(cmd: &str) -> u8 {
    let c = match connect() {
        Ok(c) => c,
        Err(code) => return code,
    };
    let rx = reader(&c);
    let id = std::process::id() as u64;
    let req = Request::Call { id, cmd: cmd.to_string(), client: 0 };
    let Ok(line) = serde_json::to_string(&req) else { return EXIT_USAGE };
    if !c.write_line(&line) {
        eprintln!("tessel-msg: failed to send the command");
        return EXIT_NO_CORE;
    }
    let reply = wait_for(&rx, |e| match e {
        Event::Reply { id: rid, ok, error } if rid == id => Some((ok, error)),
        _ => None,
    });
    match reply {
        Ok((true, _)) => {
            print_line("ok");
            EXIT_OK
        }
        Ok((false, e)) => {
            eprintln!("error: {}", e.unwrap_or_default());
            EXIT_FAILED
        }
        Err(code) => code,
    }
}

fn subscribe(filter: Vec<String>) -> u8 {
    let c = match connect() {
        Ok(c) => c,
        Err(code) => return code,
    };
    let req = Request::Subscribe { events: filter.clone() };
    let Ok(line) = serde_json::to_string(&req) else { return EXIT_USAGE };
    if !c.write_line(&line) {
        eprintln!("tessel-msg: failed to subscribe");
        return EXIT_NO_CORE;
    }
    let mut out = std::io::stdout().lock();
    c.read_lines(|l| {
        let t = serde_json::from_str::<serde_json::Value>(l)
            .ok()
            .and_then(|v| v.get("t").and_then(|t| t.as_str()).map(String::from))
            .unwrap_or_default();
        if ctl::event_wanted(&filter, &t) && writeln!(out, "{}", ctl::ascii_json(l)).is_err() {
            // the output reader went away (e.g. `| Select-Object -First 1`)
            std::process::exit(EXIT_OK as i32);
        }
    });
    // the core exited and closed the pipe
    EXIT_OK
}
