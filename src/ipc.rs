//! Зв'язок ядра з оболонкою (бар, док, лаунчер) через іменований канал.
//! Протокол — рядки JSON. Ядро розсилає стан після кожної зміни, оболонка шле команди.
//! Канал доступний лише поточному користувачу; мітка цілісності Medium дозволяє
//! звичайному (не адмінському) процесу оболонки писати в канал адмінського ядра.

use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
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

// ---------- протокол ----------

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
    pub rect: Rect,
    /// Воркспейс, який показує монітор (1…9).
    pub ws: usize,
    pub focused: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub monitors: Vec<MonState>,
    pub workspaces: Vec<WsState>,
    /// Активне кероване вікно.
    pub focused: Option<isize>,
    pub paused: bool,
    pub game: bool,
    /// Вікна в scratchpad і чи він зараз показаний.
    #[serde(default)]
    pub scratch: Vec<isize>,
    #[serde(default)]
    pub scratch_shown: bool,
    /// Активна підмапа клавіш (`submap <назва>`), None — звичайний режим.
    #[serde(default)]
    pub submap: Option<String>,
}

/// Знайдена папка (пошук папок у лаунчері).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct FolderHit {
    pub path: String,
    pub score: i32,
}

/// Ядро → оболонка.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "kebab-case")]
pub enum Event {
    /// Відповідь на FindFolders. `status` — непорожній, поки індекс будується або недоступний.
    Folders { id: u64, hits: Vec<FolderHit>, status: String },
    State(State),
    /// Показати / сховати лаунчер (Alt+Space).
    Launcher,
    /// Ядро завершується — оболонці теж час.
    Quit,
    // ---- події хуків: лише клієнтам, що надіслали Request::Subscribe ----
    /// Ядро запустилось.
    Startup,
    /// На моніторі `monitor` (1…) показано воркспейс `ws` (1…9).
    Workspace { ws: usize, monitor: usize },
    /// Фокус перейшов на кероване вікно.
    Focus { hwnd: isize, exe: String, title: String },
    /// Ядро почало керувати новим вікном.
    Open { hwnd: isize, exe: String, title: String },
    /// Вікно закрилось / більше не кероване.
    Close { hwnd: isize },
    /// Змінились монітори.
    Monitors,
    /// Режим гри увімкнувся / вимкнувся.
    Game { on: bool },
    /// Пауза увімкнулась / вимкнулась.
    Pause { on: bool },
    /// Активна підмапа клавіш (None — вийшли).
    Submap { name: Option<String> },
    /// Відповідь на Request::Call (лише тому клієнту, що питав).
    Reply {
        id: u64,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
}

/// Оболонка → ядро.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "kebab-case")]
pub enum Request {
    Hello { pid: u32 },
    /// Будь-яка команда з конфігу: "workspace 3", "exec wt.exe"…
    /// `monitor` (1…) — виконати так, ніби активний цей монітор (клік у барі на ньому).
    Command {
        cmd: String,
        #[serde(default)]
        monitor: Option<usize>,
    },
    /// Показати вікно: перейти на його воркспейс, розгорнути з мінімізації, дати фокус.
    Focus { hwnd: isize },
    /// Знайти папки за назвою (індекс NTFS у ядрі).
    FindFolders { id: u64, query: String },
    /// Отримувати події хуків (workspace, focus…). Порожній список — усі.
    /// Обробляється в потоці IPC, до WM не доходить.
    Subscribe {
        #[serde(default)]
        events: Vec<String>,
    },
    /// Команда з конфігу з відповіддю Event::Reply { id } (tessel-msg).
    Call {
        id: u64,
        cmd: String,
        /// Хто питав — заповнює сервер.
        #[serde(skip)]
        client: u64,
    },
}

// ---------- канал з перекриваним вводом-виводом ----------

/// Один кінець каналу. Читання і запис можуть іти з різних потоків одночасно
/// (кожна операція має свій OVERLAPPED і подію).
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

    /// Читає рядки, поки канал живий; кожен повний рядок віддає в `f`.
    pub fn read_lines(&self, mut f: impl FnMut(&str)) {
        let mut acc: Vec<u8> = vec![];
        let mut buf = vec![0u8; 64 * 1024];
        while let Some(n) = self.io(true, &mut buf) {
            acc.extend_from_slice(&buf[..n]);
            while let Some(p) = acc.iter().position(|b| *b == b'\n') {
                let line: Vec<u8> = acc.drain(..=p).collect();
                if let Ok(s) = std::str::from_utf8(&line[..line.len() - 1]) {
                    let s = s.trim();
                    if !s.is_empty() {
                        f(s);
                    }
                }
            }
            if acc.len() > 16 * 1024 * 1024 {
                acc.clear(); // зламаний клієнт — не їсти пам'ять
            }
        }
    }

    /// Клієнт: під'єднатися, чекаючи до `wait`, поки канал зайнятий або ядро ще стартує.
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
                    FILE_FLAG_OVERLAPPED,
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
                // сервер між двома екземплярами каналу — чекаємо наступний
                unsafe {
                    let _ = WaitNamedPipeW(PCWSTR(name.as_ptr()), left.as_millis().clamp(1, 1000) as u32);
                }
            } else {
                std::thread::sleep(left.min(Duration::from_millis(100)));
            }
        }
    }

    /// Клієнт: під'єднатися до ядра.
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

// ---------- сервер (ядро) ----------

struct Client {
    id: u64,
    tx: Sender<Arc<str>>,
    /// Підписка на події хуків: None — немає, Some(порожньо) — усі, інакше — лише ці назви.
    events: Option<Vec<String>>,
}

static CLIENTS: Mutex<Vec<Client>> = Mutex::new(Vec::new());
static LAST_STATE: Mutex<Option<Arc<str>>> = Mutex::new(None);
static NEXT_CLIENT: AtomicU64 = AtomicU64::new(1);
/// Скільки клієнтів підписані на події хуків (щоб без підписників нічого не серіалізувати).
static SUBSCRIBERS: AtomicUsize = AtomicUsize::new(0);

/// SDDL: повний доступ системі й поточному користувачу, мітка Medium (див. опис модуля).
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
        let sddl = wide(&format!("D:P(A;;GA;;;SY)(A;;GA;;;{sid})S:(ML;;NW;;;ME)"));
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

/// Запустити сервер. Кожен запит клієнта віддається в `on_request`.
pub fn start_server(on_request: impl Fn(Request) + Send + Sync + 'static) {
    let on_request = Arc::new(on_request);
    std::thread::Builder::new()
        .name("ipc".into())
        .spawn(move || {
            let Some((sa, _sd)) = security_attributes() else {
                crate::log::error("IPC: не вдалося створити дескриптор безпеки — бар не під'єднається");
                return;
            };
            let name = wide(PIPE);
            loop {
                let h = unsafe {
                    CreateNamedPipeW(
                        PCWSTR(name.as_ptr()),
                        PIPE_ACCESS_DUPLEX | FILE_FLAG_OVERLAPPED,
                        PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                        PIPE_UNLIMITED_INSTANCES,
                        64 * 1024,
                        64 * 1024,
                        0,
                        Some(&sa),
                    )
                };
                if h.is_invalid() {
                    crate::log::error(format!("IPC: CreateNamedPipe: {:?}", windows::core::Error::from_thread()));
                    std::thread::sleep(std::time::Duration::from_secs(2));
                    continue;
                }
                if !wait_client(h) {
                    unsafe {
                        let _ = CloseHandle(h);
                    }
                    continue;
                }
                let conn = Arc::new(Conn { h });
                let (tx, rx) = channel::<Arc<str>>();
                if let Some(s) = LAST_STATE.lock().unwrap().clone() {
                    let _ = tx.send(s);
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
                        Ok(r) => f(r),
                        Err(e) => crate::log::warn(format!("IPC: незрозумілий запит «{line}»: {e}")),
                    });
                    remove_client(id);
                    unsafe {
                        let _ = DisconnectNamedPipe(conn.h);
                    }
                });
            }
        })
        .expect("потік IPC");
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

/// Розіслати подію всім клієнтам (не блокує).
pub fn broadcast(ev: &Event) {
    let Ok(s) = serde_json::to_string(ev) else { return };
    let s: Arc<str> = s.into();
    if matches!(ev, Event::State(_)) {
        *LAST_STATE.lock().unwrap() = Some(s.clone());
    }
    CLIENTS.lock().unwrap().retain(|c| c.tx.send(s.clone()).is_ok());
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
        crate::log::debug(format!("IPC: клієнт {id} підписався на {events:?}"));
        c.events = Some(events.into_iter().map(|e| e.trim().to_lowercase()).collect());
    }
}

/// Клієнт від'єднався: прибрати одразу, не чекаючи наступної розсилки.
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

/// Подія хука `name` — лише підписникам (оболонка їх не отримує, поки не підпишеться).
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
            let _ = c.tx.send(s.clone());
        }
    }
}

/// Надіслати подію одному клієнту (відповідь на Request::Call).
pub fn send_to(client: u64, ev: &Event) {
    let Ok(s) = serde_json::to_string(ev) else { return };
    if let Some(c) = CLIENTS.lock().unwrap().iter().find(|c| c.id == client) {
        let _ = c.tx.send(s.into());
    }
}

/// Останній розісланий стан (JSON події `state`).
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
        // клієнт не може підставити чужий client
        let r: Request = serde_json::from_str(r#"{"t":"call","id":7,"cmd":"workspace 2","client":99}"#).unwrap();
        assert!(matches!(r, Request::Call { id: 7, client: 0, ref cmd } if cmd == "workspace 2"));
        let r: Request = serde_json::from_str(r#"{"t":"subscribe"}"#).unwrap();
        assert!(matches!(r, Request::Subscribe { ref events } if events.is_empty()));
        let s = serde_json::to_string(&Event::Reply { id: 3, ok: true, error: None }).unwrap();
        assert_eq!(s, r#"{"t":"reply","id":3,"ok":true}"#);
        let s = serde_json::to_string(&Event::Game { on: true }).unwrap();
        assert_eq!(s, r#"{"t":"game","on":true}"#);
        // старий стан без поля submap читається
        let st: State = serde_json::from_str(r#"{"monitors":[],"workspaces":[],"focused":null,"paused":false,"game":false}"#).unwrap();
        assert_eq!(st.submap, None);
        assert!(wants(&[], "focus"));
        assert!(wants(&["focus".into()], "focus"));
        assert!(!wants(&["focus".into()], "close"));
    }
}
