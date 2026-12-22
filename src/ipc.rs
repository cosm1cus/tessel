//! Core ↔ shell (bar, dock, launcher) communication over a named pipe.
//! The protocol is JSON lines. The core broadcasts its state after every change; the shell sends commands.
//! Only the current user can access the pipe; the Medium integrity label lets a regular
//! (non-elevated) shell process write to the pipe of an elevated core.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use windows::Win32::Foundation::*;
use windows::Win32::Security::Authorization::*;
use windows::Win32::Security::*;
use windows::Win32::Storage::FileSystem::*;
use windows::Win32::System::IO::*;
use windows::Win32::System::Pipes::*;
use windows::Win32::System::Threading::*;
use windows::core::{PCWSTR, PWSTR};

use crate::geom::Rect;
use crate::win::wide;

pub const PIPE: &str = r"\\.\pipe\tessel-ipc";

// ---------- protocol ----------

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WinState {
    pub hwnd: isize,
    pub exe: String,
    pub floating: bool,
    pub minimized: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct WsState {
    /// 1…9
    pub n: usize,
    pub windows: Vec<WinState>,
    pub focus: Option<isize>,
    pub fullscreen: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct MonState {
    pub device: String,
    /// The monitor's model ("DELL U2720Q"), empty if unknown.
    #[serde(default)]
    pub name: String,
    pub rect: Rect,
    /// Workspace shown on the monitor (1…9).
    pub ws: usize,
    pub focused: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub monitors: Vec<MonState>,
    pub workspaces: Vec<WsState>,
    /// Active managed window.
    pub focused: Option<isize>,
    pub paused: bool,
    pub game: bool,
    /// Windows in the scratchpad and whether it is currently shown.
    #[serde(default)]
    pub scratch: Vec<isize>,
    #[serde(default)]
    pub scratch_shown: bool,
    /// Active key submap (`submap <name>`); None means the default mode.
    #[serde(default)]
    pub submap: Option<String>,
    /// Window groups.
    #[serde(default)]
    pub groups: Vec<GroupState>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct GroupState {
    pub id: u32,
    /// 1…9
    pub ws: usize,
    /// Windows left to right (minimized ones are not tabs).
    pub tabs: Vec<isize>,
    /// The visible one.
    pub active: isize,
    /// Where the shell draws the tabs; None: the group is not on screen or has no strip.
    pub strip: Option<Rect>,
}

/// A found folder (folder search in the launcher).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FolderHit {
    pub path: String,
    pub score: i32,
    /// A folder (file search returns both).
    #[serde(default)]
    pub dir: bool,
}

/// Core → shell.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "kebab-case")]
pub enum Event {
    /// Reply to FindFolders. `status` is non-empty while the index is being built or is unavailable.
    Folders { id: u64, hits: Vec<FolderHit>, status: String },
    /// Reply to FindFiles.
    Files { id: u64, hits: Vec<FolderHit>, status: String },
    State(State),
    /// Show / hide the launcher (Ctrl+Space); with `tab`, open it on that tab.
    Launcher {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        tab: Option<String>,
    },
    /// Show / hide the key cheatsheet (Alt+/).
    Cheatsheet,
    /// Show / hide a bar popup ("calendar", "sound", "network", "cpu", "memory", "gpu", "notifications").
    Popup { name: String },
    /// The core is shutting down; the shell should exit too.
    Quit,
    // ---- hook events: only for clients that sent Request::Subscribe ----
    /// The core has started.
    Startup,
    /// Monitor `monitor` (1…) now shows workspace `ws` (1…9).
    Workspace { ws: usize, monitor: usize },
    /// Focus moved to a managed window.
    Focus { hwnd: isize, exe: String, title: String },
    /// The core started managing a new window.
    Open { hwnd: isize, exe: String, title: String },
    /// A window closed / is no longer managed.
    Close { hwnd: isize },
    /// Monitors changed.
    Monitors,
    /// Game mode turned on / off.
    Game { on: bool },
    /// Pause turned on / off.
    Pause { on: bool },
    /// Active key submap (None means it was exited).
    Submap { name: Option<String> },
    /// Reply to Request::Call (sent only to the client that asked).
    Reply {
        id: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// Shell → core.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "kebab-case")]
pub enum Request {
    Hello { pid: u32 },
    /// Any config command: "workspace 3", "exec wt.exe"…
    /// `monitor` (1…): run as if this monitor were active (a click in the bar on it).
    Command {
        cmd: String,
        #[serde(default)]
        monitor: Option<usize>,
    },
    /// Show a window: switch to its workspace, restore it from minimized, focus it.
    Focus { hwnd: isize },
    /// Close a managed window (middle click on a tab).
    Close { hwnd: isize },
    /// The shell is about to start a program from this screen point (launcher, dock, bar):
    /// its windows should open on the monitor under it.
    Launching { x: i32, y: i32 },
    /// Find folders by name (NTFS index in the core).
    FindFolders { id: u64, query: String },
    /// Find files and folders (tessel-files). Answered with Event::Files to this client only.
    FindFiles {
        id: u64,
        query: String,
        /// Only under this folder; None: every indexed drive.
        #[serde(default)]
        scope: Option<String>,
        #[serde(default)]
        limit: usize,
        /// Who asked; filled in by the server.
        #[serde(skip)]
        client: u64,
    },
    /// Receive hook events (workspace, focus…). An empty list means all of them.
    /// Handled in the IPC thread, never reaches the WM.
    Subscribe {
        #[serde(default)]
        events: Vec<String>,
    },
    /// A config command answered with Event::Reply { id } (tessel-msg).
    Call {
        id: u64,
        cmd: String,
        /// Who asked; filled in by the server.
        #[serde(skip)]
        client: u64,
    },
}

// ---------- pipe with overlapped I/O ----------

/// One end of the pipe. Reads and writes may run from different threads at the same time
/// (each operation has its own OVERLAPPED and event).
pub struct Conn {
    h: HANDLE,
}

unsafe impl Send for Conn {}
unsafe impl Sync for Conn {}

impl Drop for Conn {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.h);
        }
    }
}

impl Conn {
    fn io(&self, read: bool, buf: &mut [u8]) -> Option<usize> {
        unsafe {
            let ev = CreateEventW(None, true, false, PCWSTR::null()).ok()?;
            let mut ov = OVERLAPPED { hEvent: ev, ..Default::default() };
            let mut n = 0u32;
            let r = if read {
                ReadFile(self.h, Some(buf), None, Some(&mut ov))
            } else {
                WriteFile(self.h, Some(buf), None, Some(&mut ov))
            };
            let ok = match r {
                Ok(()) => GetOverlappedResult(self.h, &ov, &mut n, true).is_ok(),
                Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                    GetOverlappedResult(self.h, &ov, &mut n, true).is_ok()
                }
                Err(e) if e.code() == ERROR_MORE_DATA.to_hresult() => {
                    GetOverlappedResult(self.h, &ov, &mut n, true).is_ok() || n > 0
                }
                Err(_) => false,
            };
            let _ = CloseHandle(ev);
            (ok && (n > 0 || !read)).then_some(n as usize)
        }
    }

    pub fn write_line(&self, line: &str) -> bool {
        let mut data = Vec::with_capacity(line.len() + 1);
        data.extend_from_slice(line.as_bytes());
        data.push(b'\n');
        let mut off = 0;
        while off < data.len() {
            match self.io(false, &mut data[off..]) {
                Some(n) if n > 0 => off += n,
                _ => return false,
            }
        }
        true
    }

    /// Reads lines while the pipe is alive; passes every complete line to `f`.
    pub fn read_lines(&self, mut f: impl FnMut(&str)) {
        self.read_until(|l| {
            f(l);
            false
        });
    }

    /// Reads lines until `f` returns true or the pipe closes.
    pub fn read_until(&self, mut f: impl FnMut(&str) -> bool) {
        let mut acc: Vec<u8> = vec![];
        let mut buf = vec![0u8; 64 * 1024];
        while let Some(n) = self.io(true, &mut buf) {
            acc.extend_from_slice(&buf[..n]);
            while let Some(p) = acc.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = acc.drain(..=p).collect();
                if let Ok(s) = std::str::from_utf8(&line[..line.len() - 1]) {
                    let s = s.trim();
                    if !s.is_empty() && f(s) {
                        return;
                    }
                }
            }
            if acc.len() > MAX_LINE {
                crate::log::warn(format!("IPC: a line longer than {} MB, closing the connection", MAX_LINE >> 20));
                return;
            }
        }
    }

    /// Client: connect, waiting up to `wait` while the pipe is busy or the core is still starting.
    pub fn connect_wait(wait: Duration) -> Option<Conn> {
        let deadline = Instant::now() + wait;
        let name = wide(PIPE);
        loop {
            let r = unsafe {
                CreateFileW(
                    PCWSTR(name.as_ptr()),
                    (GENERIC_READ | GENERIC_WRITE).0,
                    FILE_SHARE_NONE,
                    None,
                    OPEN_EXISTING,
                    // a server that is not the core cannot act as this client
                    FILE_FLAG_OVERLAPPED | SECURITY_SQOS_PRESENT | SECURITY_IDENTIFICATION,
                    None,
                )
            };
            let e = match r {
                Ok(h) => return Some(Conn { h }),
                Err(e) => e,
            };
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return None;
            }
            if e.code() == ERROR_PIPE_BUSY.to_hresult() {
                // server is between two pipe instances: wait for the next one
                unsafe {
                    let _ = WaitNamedPipeW(PCWSTR(name.as_ptr()), left.as_millis().clamp(1, 1000) as u32);
                }
            } else {
                std::thread::sleep(left.min(Duration::from_millis(100)));
            }
        }
    }

    /// Client: connect to the core.
    pub fn connect() -> Option<Conn> {
        unsafe {
            let name = wide(PIPE);
            let h = CreateFileW(
                PCWSTR(name.as_ptr()),
                (GENERIC_READ | GENERIC_WRITE).0,
                FILE_SHARE_NONE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_OVERLAPPED,
                None,
            )
            .ok()?;
            Some(Conn { h })
        }
    }
}

// ---------- server (core) ----------

struct Client {
    id: u64,
    tx: SyncSender<Arc<str>>,
    /// Hook event subscription: None = none, Some(empty) = all, otherwise only these names.
    events: Option<Vec<String>>,
}

static CLIENTS: Mutex<Vec<Client>> = Mutex::new(Vec::new());
/// The longest line either side accepts (a found-files reply is the largest, well under this).
const MAX_LINE: usize = 4 * 1024 * 1024;
/// More clients than this are turned away (the shell and a few scripts are normal).
const MAX_CLIENTS: usize = 32;
/// Lines waiting for a client that does not read; beyond this it is dropped.
const QUEUE: usize = 512;
static LAST_STATE: Mutex<Option<Arc<str>>> = Mutex::new(None);
static NEXT_CLIENT: AtomicU64 = AtomicU64::new(1);
/// How many clients are subscribed to hook events (so nothing is serialized without subscribers).
static SUBSCRIBERS: AtomicUsize = AtomicUsize::new(0);

/// SDDL: full access for SYSTEM and the current user, Medium label: lower-integrity processes (a
/// sandboxed browser tab) can neither write nor read (see the module docs).
fn security_attributes() -> Option<(SECURITY_ATTRIBUTES, PSECURITY_DESCRIPTOR)> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).ok()?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        let r = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr() as _), len, &mut len);
        let _ = CloseHandle(token);
        r.ok()?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut sid_str = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut sid_str).ok()?;
        let sid = sid_str.to_string().ok()?;
        let _ = LocalFree(Some(HLOCAL(sid_str.0 as _)));
        let sddl = wide(&format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})S:(ML;;NWNR;;;ME)"));
        let mut sd = PSECURITY_DESCRIPTOR::default();
        ConvertStringSecurityDescriptorToSecurityDescriptorW(PCWSTR(sddl.as_ptr()), SDDL_REVISION_1, &mut sd, None)
            .ok()?;
        let sa = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: sd.0,
            bInheritHandle: false.into(),
        };
        Some((sa, sd))
    }
}

/// Start the server. Every client request is passed to `on_request`.
pub fn start_server(on_request: impl Fn(Request) + Send + Sync + 'static) {
    let on_request = Arc::new(on_request);
    std::thread::Builder::new()
        .name("ipc".into())
        .spawn(move || {
            let Some((sa, _sd)) = security_attributes() else {
                crate::log::error("IPC: failed to create the security descriptor, the bar will not connect");
                return;
            };
            let name = wide(PIPE);
            // The first instance must be ours: if another process created the pipe first it could
            // pose as the core to the shell and tessel-msg.
            let mut first = true;
            loop {
                let flags = if first { FILE_FLAG_FIRST_PIPE_INSTANCE } else { FILE_FLAGS_AND_ATTRIBUTES(0) };
                let h = unsafe {
                    CreateNamedPipeW(
                        PCWSTR(name.as_ptr()),
                        PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED | flags,
                        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                        PIPE_UNLIMITED_INSTANCES,
                        64 * 1024,
                        64 * 1024,
                        0,
                        Some(&sa),
                    )
                };
                if h.is_invalid() {
                    let e = windows::core::Error::from_thread();
                    if first && e.code() == windows::Win32::Foundation::E_ACCESSDENIED {
                        crate::log::error("IPC: another process already owns the pipe \\.\\pipe\\tessel-ipc; the bar and tessel-msg will not connect");
                        return;
                    }
                    crate::log::error(format!("IPC: CreateNamedPipe: {e:?}"));
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    continue;
                }
                if !wait_client(h) {
                    unsafe {
                        let _ = CloseHandle(h);
                    }
                    continue;
                }
                first = false;
                if CLIENTS.lock().unwrap().len() >= MAX_CLIENTS {
                    crate::log::warn(format!("IPC: more than {MAX_CLIENTS} clients, turning one away"));
                    unsafe {
                        let _ = DisconnectNamedPipe(h);
                        let _ = CloseHandle(h);
                    }
                    continue;
                }
                let conn = Arc::new(Conn { h });
                let (tx, rx) = sync_channel::<Arc<str>>(QUEUE);
                if let Some(s) = LAST_STATE.lock().unwrap().clone() {
                    let _ = tx.try_send(s);
                }
                let id = NEXT_CLIENT.fetch_add(1, Ordering::Relaxed);
                CLIENTS.lock().unwrap().push(Client { id, tx, events: None });
                let w = conn.clone();
                std::thread::spawn(move || writer(w, rx));
                let f = on_request.clone();
                std::thread::spawn(move || {
                    conn.read_lines(|line| match serde_json::from_str::<Request>(line) {
                        Ok(Request::Subscribe { events }) => subscribe(id, events),
                        Ok(Request::Call { id: rid, cmd, .. }) => f(Request::Call { id: rid, cmd, client: id }),
                        Ok(Request::FindFiles { id: rid, query, scope, limit, .. }) => {
                            f(Request::FindFiles { id: rid, query, scope, limit, client: id })
                        }
                        Ok(r) => f(r),
                        Err(e) => {
                            let head: String = line.chars().take(200).collect();
                            crate::log::warn(format!("IPC: unrecognized request ({} bytes) \"{head}\": {e}", line.len()))
                        }
                    });
                    remove_client(id);
                    unsafe {
                        let _ = DisconnectNamedPipe(conn.h);
                    }
                });
            }
        })
        .expect("IPC thread");
}

fn wait_client(h: HANDLE) -> bool {
    unsafe {
        let Ok(ev) = CreateEventW(None, true, false, PCWSTR::null()) else { return false };
        let mut ov = OVERLAPPED { hEvent: ev, ..Default::default() };
        let ok = match ConnectNamedPipe(h, Some(&mut ov)) {
            Ok(()) => true,
            Err(e) if e.code() == ERROR_PIPE_CONNECTED.to_hresult() => true,
            Err(e) if e.code() == ERROR_IO_PENDING.to_hresult() => {
                let mut n = 0;
                GetOverlappedResult(h, &ov, &mut n, true).is_ok()
            }
            Err(_) => false,
        };
        let _ = CloseHandle(ev);
        ok
    }
}

fn writer(conn: Arc<Conn>, rx: Receiver<Arc<str>>) {
    while let Ok(line) = rx.recv() {
        if !conn.write_line(&line) {
            break;
        }
    }
}

/// Broadcast an event to all clients (non-blocking).
pub fn broadcast(ev: &Event) {
    let Ok(s) = serde_json::to_string(ev) else { return };
    let s: Arc<str> = s.into();
    if matches!(ev, Event::State(_)) {
        *LAST_STATE.lock().unwrap() = Some(s.clone());
    }
    // a client that stopped reading (its queue is full) is dropped instead of growing without bound
    CLIENTS.lock().unwrap().retain(|c| {
        let ok = c.tx.try_send(s.clone()).is_ok();
        if !ok && c.events.is_some() {
            SUBSCRIBERS.fetch_sub(1, Ordering::SeqCst);
        }
        ok
    });
}

pub fn clients() -> usize {
    CLIENTS.lock().unwrap().len()
}

fn subscribe(id: u64, events: Vec<String>) {
    let mut cl = CLIENTS.lock().unwrap();
    if let Some(c) = cl.iter_mut().find(|c| c.id == id) {
        if c.events.is_none() {
            SUBSCRIBERS.fetch_add(1, Ordering::SeqCst);
        }
        crate::log::debug(format!("IPC: client {id} subscribed to {events:?}"));
        c.events = Some(events.into_iter().map(|e| e.trim().to_lowercase()).collect());
    }
}

/// A client disconnected: drop it right away instead of waiting for the next broadcast.
fn remove_client(id: u64) {
    CLIENTS.lock().unwrap().retain(|c| {
        if c.id == id && c.events.is_some() {
            SUBSCRIBERS.fetch_sub(1, Ordering::SeqCst);
        }
        c.id != id
    });
}

fn wants(filter: &[String], name: &str) -> bool {
    filter.is_empty() || filter.iter().any(|f| f == name || f == "all")
}

/// Hook event `name`: only for subscribers (the shell does not get them until it subscribes).
pub fn broadcast_hook(name: &str, ev: &Event) {
    if SUBSCRIBERS.load(Ordering::SeqCst) == 0 {
        return;
    }
    let Ok(s) = serde_json::to_string(ev) else { return };
    let s: Arc<str> = s.into();
    for c in CLIENTS.lock().unwrap().iter() {
        if let Some(f) = &c.events
            && wants(f, name)
        {
            let _ = c.tx.try_send(s.clone());
        }
    }
}

/// Send an event to a single client (reply to Request::Call).
pub fn send_to(client: u64, ev: &Event) {
    let Ok(s) = serde_json::to_string(ev) else { return };
    if let Some(c) = CLIENTS.lock().unwrap().iter().find(|c| c.id == client) {
        let _ = c.tx.try_send(s.into());
    }
}

/// Last broadcast state (JSON of the `state` event).
pub fn last_state() -> Option<Arc<str>> {
    LAST_STATE.lock().unwrap().clone()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_roundtrip() {
        let e = Event::State(State { focused: Some(5), ..Default::default() });
        let s = serde_json::to_string(&e).unwrap();
        assert!(s.starts_with(r#"{"t":"state""#));
        let r: Request = serde_json::from_str(r#"{"t":"command","cmd":"workspace 2"}"#).unwrap();
        assert!(matches!(r, Request::Command { cmd, monitor: None } if cmd == "workspace 2"));
        let r: Request = serde_json::from_str(r#"{"t":"focus","hwnd":123}"#).unwrap();
        assert!(matches!(r, Request::Focus { hwnd: 123 }));
    }

    #[test]
    fn scripting_protocol() {
        // a client cannot spoof someone else's `client`
        let r: Request = serde_json::from_str(r#"{"t":"call","id":7,"cmd":"workspace 2","client":99}"#).unwrap();
        assert!(matches!(r, Request::Call { id: 7, client: 0, ref cmd } if cmd == "workspace 2"));
        let r: Request = serde_json::from_str(r#"{"t":"subscribe"}"#).unwrap();
        assert!(matches!(r, Request::Subscribe { ref events } if events.is_empty()));
        let s = serde_json::to_string(&Event::Reply { id: 3, ok: true, error: None }).unwrap();
        assert_eq!(s, r#"{"t":"reply","id":3,"ok":true}"#);
        let s = serde_json::to_string(&Event::Game { on: true }).unwrap();
        assert_eq!(s, r#"{"t":"game","on":true}"#);
        // an old state without the submap field still deserializes
        let st: State = serde_json::from_str(r#"{"monitors":[],"workspaces":[],"focused":null,"paused":false,"game":false}"#).unwrap();
        assert_eq!(st.submap, None);
        assert!(wants(&[], "focus"));
        assert!(wants(&["focus".into()], "focus"));
        assert!(!wants(&["focus".into()], "close"));
    }
}
