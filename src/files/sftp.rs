//! SFTP servers as folders: `sftp:rpi\~\docs` is the folder `docs` in the home folder on the host `rpi`,
//! `sftp:rpi\etc` is `/etc` there, `sftp:rpi` is `/`.
//!
//! The connection is Windows' own OpenSSH client: `ssh -s <host> sftp` starts the server's SFTP subsystem
//! and this module speaks SFTP (version 3) over its stdin / stdout, as sshfs does. So everything in
//! `~/.ssh/config` works as in a terminal (host aliases, users, ports, keys, ssh-agent, ProxyJump), and the
//! host key is checked against known_hosts. ssh runs in batch mode: no password or passphrase prompts.
//!
//! At most two connections per host: one for listings and previews, one for operations, so a long copy
//! does not freeze browsing. A file opened from a server is a local copy; saving it sends it back.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{BufReader, BufWriter, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Component, Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime};

use serde::Deserialize;

use super::entry::{self, Entry};

pub const PREFIX: &str = "sftp:";
/// The first component of a path in the home folder.
const HOME: &str = "~";
/// The most entries one folder may list (a broken or hostile server could send them forever).
const MAX_ENTRIES: usize = 500_000;
/// The deepest folder a copy from a server goes into.
const MAX_DEPTH: usize = 64;

// ---------- config ----------

/// `[files.sftp]` in config.toml.
#[derive(Deserialize, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct SftpCfg {
    /// The OpenSSH client.
    pub ssh: String,
    /// Extra ssh arguments, put before Tessel's own (["-o", "ConnectTimeout=5"]): ssh takes the first value
    /// of an option, so these win.
    pub args: Vec<String>,
    /// Hosts shown in This PC besides the ones of ~/.ssh/config ("me@example.com").
    pub hosts: Vec<String>,
    /// Show the `Host` entries of ~/.ssh/config in This PC.
    pub ssh_config_hosts: bool,
    /// `!` / :term in a server folder: {host}, {path} (quoted for the remote shell, relative to home).
    pub terminal: String,
}

impl Default for SftpCfg {
    fn default() -> Self {
        SftpCfg {
            ssh: "ssh.exe".into(),
            args: vec![],
            hosts: vec![],
            ssh_config_hosts: true,
            terminal: "wt.exe ssh -t {host} \"cd {path} && exec $SHELL -l\"".into(),
        }
    }
}

static CFG: Mutex<Option<SftpCfg>> = Mutex::new(None);

pub fn configure(c: &SftpCfg) {
    *CFG.lock().unwrap() = Some(c.clone());
}

fn cfg() -> SftpCfg {
    CFG.lock().unwrap().clone().unwrap_or_default()
}

// ---------- paths ----------

fn first(p: &Path) -> Option<&str> {
    match p.components().next()? {
        Component::Normal(s) => s.to_str(),
        _ => None,
    }
}

/// Whether `p` is on a server (cheap: no allocation).
pub fn is_remote(p: &Path) -> bool {
    first(p).is_some_and(|f| f.len() > PREFIX.len() && f.starts_with(PREFIX))
}

/// Host and remote path of a server path: "/etc", "docs" (relative paths are in the home folder), "." for home.
pub fn split(p: &Path) -> Option<(String, String)> {
    let host = first(p)?.strip_prefix(PREFIX).filter(|h| !h.is_empty())?.to_string();
    let rest: Vec<String> = p
        .components()
        .skip(1)
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let remote = match rest.split_first() {
        Some((h, tail)) if h == HOME => {
            if tail.is_empty() {
                ".".into()
            } else {
                tail.join("/")
            }
        }
        _ => format!("/{}", rest.join("/")),
    };
    Some((host, remote))
}

/// `/` on a host.
pub fn root(host: &str) -> PathBuf {
    PathBuf::from(format!("{PREFIX}{host}"))
}

/// The home folder on a host.
pub fn home(host: &str) -> PathBuf {
    root(host).join(HOME)
}

/// The home folder itself (`sftp:rpi\~`).
pub fn is_home(p: &Path) -> bool {
    is_remote(p) && p.components().count() == 2 && p.file_name().is_some_and(|n| n == HOME)
}

/// A host entry of This PC (`sftp:rpi`) → its home folder.
pub fn host_entry(name: &str) -> Option<PathBuf> {
    let p = Path::new(name);
    (is_remote(p) && p.components().count() == 1).then(|| home(name.strip_prefix(PREFIX).unwrap_or(name)))
}

fn from_remote(host: &str, abs: &str) -> PathBuf {
    let mut p = root(host);
    for c in abs.split('/').filter(|c| !c.is_empty()) {
        p.push(c);
    }
    p
}

/// A typed path: "sftp://host/etc", "sftp:host/etc", "sftp:host" and "sftp:host/~/docs" (the home folder).
pub fn parse(s: &str) -> Option<PathBuf> {
    let s = s.trim().trim_matches('"');
    let low = s.to_ascii_lowercase();
    let rest = if low.starts_with("sftp://") {
        &s[7..]
    } else if low.starts_with(PREFIX) {
        &s[PREFIX.len()..]
    } else {
        return None;
    };
    let (host, path) = match rest.find(['/', '\\']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    if host.is_empty() || host.starts_with('-') {
        return None;
    }
    let parts: Vec<&str> = path.split(['/', '\\']).filter(|c| !c.is_empty() && *c != ".").collect();
    let (mut out, parts) = match parts.split_first() {
        // "sftp:rpi": home; "sftp://rpi/": the root
        None if path.is_empty() => (home(host), &[][..]),
        None => (root(host), &[][..]),
        Some((h, tail)) if *h == HOME => (home(host), tail),
        _ => (root(host), &parts[..]),
    };
    for c in parts {
        if *c == ".." {
            if out.components().count() > 1 {
                out.pop();
            }
        } else {
            out.push(c);
        }
    }
    Some(out)
}

/// Shown in place of the path: "rpi:~/docs", "rpi:/etc".
pub fn label(p: &Path) -> Option<String> {
    let (h, r) = split(p)?;
    Some(match r.as_str() {
        "." => format!("{h}:~"),
        r if r.starts_with('/') => format!("{h}:{r}"),
        r => format!("{h}:~/{r}"),
    })
}

static HOMES: Mutex<Option<HashMap<String, String>>> = Mutex::new(None);

/// `sftp:rpi\~\x` → `sftp:rpi\home\me\x` once the home folder of the host is known (after a connection).
pub fn absolute(p: &Path) -> Option<PathBuf> {
    let (host, r) = split(p)?;
    if r.starts_with('/') {
        return Some(p.to_path_buf());
    }
    let home = HOMES.lock().unwrap().as_ref()?.get(&host)?.clone();
    Some(from_remote(&host, &if r == "." { home } else { format!("{}/{r}", home.trim_end_matches('/')) }))
}

/// `name` in the remote folder `dir`.
pub fn join(dir: &str, name: &str) -> String {
    if dir == "." {
        name.to_string()
    } else if dir.ends_with('/') {
        format!("{dir}{name}")
    } else {
        format!("{dir}/{name}")
    }
}

/// The remote path quoted for a POSIX shell.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// The terminal command for a server folder (`[files.sftp] terminal`).
/// None for a path a command line cannot carry safely: a server name may contain `"` (which ends
/// the quoted ssh command), `;` (Windows Terminal starts a new tab there) or control characters.
pub fn terminal_cmd(p: &Path) -> Option<String> {
    let (host, r) = split(p)?;
    if r.contains(['"', ';', '%', '`']) || r.chars().any(char::is_control) {
        return None;
    }
    Some(cfg().terminal.replace("{host}", &host).replace("{path}", &shell_quote(&r)))
}

// ---------- hosts in This PC ----------

/// Host aliases of ~/.ssh/config (patterns with * ? ! are skipped).
fn ssh_config_hosts() -> Vec<String> {
    let Some(home) = std::env::var_os("USERPROFILE") else { return vec![] };
    let Ok(text) = std::fs::read_to_string(PathBuf::from(home).join(".ssh").join("config")) else { return vec![] };
    hosts_of(&text)
}

fn hosts_of(text: &str) -> Vec<String> {
    let mut out = vec![];
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let mut it = line.split(|c: char| c.is_whitespace() || c == '=').filter(|t| !t.is_empty());
        if !it.next().is_some_and(|k| k.eq_ignore_ascii_case("host")) {
            continue;
        }
        out.extend(it.filter(|h| !h.contains(['*', '?', '!']) && !h.starts_with('-')).map(str::to_string));
    }
    out
}

/// Entries of This PC after the drives.
pub fn hosts() -> Vec<Entry> {
    let c = cfg();
    let mut names = c.hosts.clone();
    if c.ssh_config_hosts {
        names.extend(ssh_config_hosts());
    }
    let mut seen = HashSet::new();
    names
        .into_iter()
        .filter(|h| !h.trim().is_empty() && !h.starts_with('-') && seen.insert(h.to_lowercase()))
        .map(|h| Entry { name: format!("{PREFIX}{h}"), dir: true, note: "SSH host · sftp".into(), ..Default::default() })
        .collect()
}

// ---------- protocol ----------

const INIT: u8 = 1;
const VERSION: u8 = 2;
const OPEN: u8 = 3;
const CLOSE: u8 = 4;
const READ: u8 = 5;
const WRITE: u8 = 6;
const LSTAT: u8 = 7;
const SETSTAT: u8 = 9;
const OPENDIR: u8 = 11;
const READDIR: u8 = 12;
const REMOVE: u8 = 13;
const MKDIR: u8 = 14;
const RMDIR: u8 = 15;
const REALPATH: u8 = 16;
const STAT: u8 = 17;
const RENAME: u8 = 18;
const STATUS: u8 = 101;
const HANDLE: u8 = 102;
const DATA: u8 = 103;
const NAME: u8 = 104;
const ATTRS: u8 = 105;

const FX_OK: u32 = 0;
const FX_EOF: u32 = 1;

const ATTR_SIZE: u32 = 0x1;
const ATTR_UIDGID: u32 = 0x2;
const ATTR_PERM: u32 = 0x4;
const ATTR_TIME: u32 = 0x8;
const ATTR_EXT: u32 = 0x8000_0000;

const OPEN_READ: u32 = 0x1;
const OPEN_WRITE: u32 = 0x2;
const OPEN_CREAT: u32 = 0x8;
const OPEN_TRUNC: u32 = 0x10;
const OPEN_EXCL: u32 = 0x20;

/// Bytes per READ / WRITE request, and how many are in flight at once: the transfer does not wait a
/// round trip per chunk.
const CHUNK: u32 = 32 * 1024;
const WINDOW: usize = 32;

#[derive(Debug)]
pub enum Fail {
    /// The connection broke (ssh exited, a malformed packet).
    Gone(String),
    /// The server answered with an error status.
    Server(u32, String),
    /// A local file could not be read or written.
    Local(String),
}

impl Fail {
    pub fn text(&self) -> String {
        match self {
            Fail::Gone(e) => format!("connection lost: {e}"),
            Fail::Server(code, msg) => {
                let known = match code {
                    1 => "end of file",
                    2 => "no such file or folder",
                    3 => "permission denied",
                    4 => "failed",
                    8 => "not supported by the server",
                    _ => "",
                };
                match (msg.trim(), known) {
                    ("", "") => format!("error {code}"),
                    ("", k) => k.to_string(),
                    (m, _) => m.to_lowercase(),
                }
            }
            Fail::Local(e) => e.clone(),
        }
    }
}

fn gone(e: std::io::Error) -> Fail {
    Fail::Gone(entry::short_error(&e))
}

fn local(e: std::io::Error) -> Fail {
    Fail::Local(entry::short_error(&e))
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Attrs {
    pub size: Option<u64>,
    pub perm: Option<u32>,
    pub atime: Option<u32>,
    pub mtime: Option<u32>,
}

impl Attrs {
    pub fn is_dir(&self) -> bool {
        self.perm.is_some_and(|p| p & 0o170000 == 0o040000)
    }

    pub fn is_link(&self) -> bool {
        self.perm.is_some_and(|p| p & 0o170000 == 0o120000)
    }
}

fn put_u32(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_be_bytes());
}

fn put_u64(v: &mut Vec<u8>, x: u64) {
    v.extend_from_slice(&x.to_be_bytes());
}

fn put_str(v: &mut Vec<u8>, s: &[u8]) {
    put_u32(v, s.len() as u32);
    v.extend_from_slice(s);
}

fn put_attrs(v: &mut Vec<u8>, a: &Attrs) {
    let mut flags = 0;
    if a.size.is_some() {
        flags |= ATTR_SIZE;
    }
    if a.perm.is_some() {
        flags |= ATTR_PERM;
    }
    if a.mtime.is_some() {
        flags |= ATTR_TIME;
    }
    put_u32(v, flags);
    if let Some(s) = a.size {
        put_u64(v, s);
    }
    if let Some(p) = a.perm {
        put_u32(v, p);
    }
    if let Some(m) = a.mtime {
        put_u32(v, a.atime.unwrap_or(m));
        put_u32(v, m);
    }
}

/// Reads the fields of a packet body.
struct Rd<'a> {
    b: &'a [u8],
    i: usize,
}

impl<'a> Rd<'a> {
    fn new(b: &'a [u8]) -> Self {
        Rd { b, i: 0 }
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], Fail> {
        let s = self.b.get(self.i..self.i + n).ok_or_else(|| Fail::Gone("short packet".into()))?;
        self.i += n;
        Ok(s)
    }

    fn u32(&mut self) -> Result<u32, Fail> {
        Ok(u32::from_be_bytes(self.take(4)?.try_into().unwrap()))
    }

    fn u64(&mut self) -> Result<u64, Fail> {
        Ok(u64::from_be_bytes(self.take(8)?.try_into().unwrap()))
    }

    fn bytes(&mut self) -> Result<&'a [u8], Fail> {
        let n = self.u32()? as usize;
        self.take(n)
    }

    fn string(&mut self) -> Result<String, Fail> {
        Ok(String::from_utf8_lossy(self.bytes()?).into_owned())
    }

    fn attrs(&mut self) -> Result<Attrs, Fail> {
        let f = self.u32()?;
        let mut a = Attrs::default();
        if f & ATTR_SIZE != 0 {
            a.size = Some(self.u64()?);
        }
        if f & ATTR_UIDGID != 0 {
            self.u32()?;
            self.u32()?;
        }
        if f & ATTR_PERM != 0 {
            a.perm = Some(self.u32()?);
        }
        if f & ATTR_TIME != 0 {
            a.atime = Some(self.u32()?);
            a.mtime = Some(self.u32()?);
        }
        if f & ATTR_EXT != 0 {
            for _ in 0..self.u32()? {
                self.bytes()?;
                self.bytes()?;
            }
        }
        Ok(a)
    }
}

/// An error status → Err, OK → Ok.
fn status(t: u8, b: &[u8]) -> Result<(), Fail> {
    if t != STATUS {
        return Err(Fail::Gone(format!("unexpected reply {t}")));
    }
    let mut r = Rd::new(b);
    let code = r.u32()?;
    if code == FX_OK {
        return Ok(());
    }
    let msg = r.string().unwrap_or_default();
    Err(Fail::Server(code, msg))
}

/// One SFTP session over a byte stream (ssh's stdin / stdout, or a pipe in tests).
pub struct Sftp {
    w: Box<dyn Write + Send>,
    r: Box<dyn Read + Send>,
    next: u32,
    child: Option<Child>,
}

impl Drop for Sftp {
    fn drop(&mut self) {
        if let Some(c) = &mut self.child {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

impl Sftp {
    pub fn start(w: Box<dyn Write + Send>, r: Box<dyn Read + Send>) -> Result<Sftp, Fail> {
        let mut s = Sftp { w, r, next: 1, child: None };
        let mut p = vec![];
        put_u32(&mut p, 5);
        p.push(INIT);
        put_u32(&mut p, 3);
        s.w.write_all(&p).and_then(|_| s.w.flush()).map_err(gone)?;
        let (t, _) = s.packet()?;
        if t != VERSION {
            return Err(Fail::Gone(format!("not an SFTP server (reply {t})")));
        }
        Ok(s)
    }

    /// One packet: (type, body after the type).
    fn packet(&mut self) -> Result<(u8, Vec<u8>), Fail> {
        let mut h = [0u8; 4];
        self.r.read_exact(&mut h).map_err(gone)?;
        let n = u32::from_be_bytes(h) as usize;
        if n == 0 || n > 1 << 24 {
            return Err(Fail::Gone(format!("bad packet length {n}")));
        }
        let mut b = vec![0u8; n];
        self.r.read_exact(&mut b).map_err(gone)?;
        let t = b[0];
        b.remove(0);
        Ok((t, b))
    }

    fn send(&mut self, t: u8, body: &[u8]) -> Result<u32, Fail> {
        let id = self.next;
        self.next = self.next.wrapping_add(1).max(1);
        let mut p = Vec::with_capacity(9 + body.len());
        put_u32(&mut p, (5 + body.len()) as u32);
        p.push(t);
        put_u32(&mut p, id);
        p.extend_from_slice(body);
        self.w.write_all(&p).and_then(|_| self.w.flush()).map_err(gone)?;
        Ok(id)
    }

    /// A reply: (type, request id, the rest).
    fn reply(&mut self) -> Result<(u8, u32, Vec<u8>), Fail> {
        let (t, b) = self.packet()?;
        if b.len() < 4 {
            return Err(Fail::Gone("short reply".into()));
        }
        let id = u32::from_be_bytes(b[..4].try_into().unwrap());
        Ok((t, id, b[4..].to_vec()))
    }

    /// A request and its reply (replies to requests abandoned by an earlier error are skipped).
    fn call(&mut self, t: u8, body: &[u8]) -> Result<(u8, Vec<u8>), Fail> {
        let id = self.send(t, body)?;
        loop {
            let (rt, rid, b) = self.reply()?;
            if rid == id {
                return Ok((rt, b));
            }
        }
    }

    fn path_call(&mut self, t: u8, path: &str) -> Result<(u8, Vec<u8>), Fail> {
        let mut b = vec![];
        put_str(&mut b, path.as_bytes());
        self.call(t, &b)
    }

    fn handle_reply(t: u8, b: &[u8]) -> Result<Vec<u8>, Fail> {
        if t == HANDLE {
            return Ok(Rd::new(b).bytes()?.to_vec());
        }
        status(t, b)?;
        Err(Fail::Gone("no handle in the reply".into()))
    }

    pub fn realpath(&mut self, path: &str) -> Result<String, Fail> {
        let (t, b) = self.path_call(REALPATH, path)?;
        if t != NAME {
            status(t, &b)?;
            return Err(Fail::Gone("no name in the reply".into()));
        }
        let mut r = Rd::new(&b);
        if r.u32()? == 0 {
            return Err(Fail::Gone("empty name list".into()));
        }
        r.string()
    }

    /// Attributes; `follow`: of the target of a symbolic link.
    pub fn stat(&mut self, path: &str, follow: bool) -> Result<Attrs, Fail> {
        let (t, b) = self.path_call(if follow { STAT } else { LSTAT }, path)?;
        if t == ATTRS {
            return Rd::new(&b).attrs();
        }
        status(t, &b)?;
        Err(Fail::Gone("no attributes in the reply".into()))
    }

    pub fn exists(&mut self, path: &str) -> Result<bool, Fail> {
        match self.stat(path, false) {
            Ok(_) => Ok(true),
            Err(Fail::Server(2, _)) => Ok(false),
            Err(e) => Err(e),
        }
    }

    fn close(&mut self, h: &[u8]) -> Result<(), Fail> {
        let mut b = vec![];
        put_str(&mut b, h);
        let (t, r) = self.call(CLOSE, &b)?;
        status(t, &r)
    }

    /// Folder entries with their attributes (of the links themselves), without "." and "..".
    pub fn list(&mut self, path: &str) -> Result<Vec<(String, Attrs)>, Fail> {
        let (t, b) = self.path_call(OPENDIR, path)?;
        let h = Self::handle_reply(t, &b)?;
        let mut hb = vec![];
        put_str(&mut hb, &h);
        let mut out = vec![];
        let res = loop {
            let (t, b) = match self.call(READDIR, &hb) {
                Ok(x) => x,
                Err(e) => break Err(e),
            };
            if t == NAME {
                let mut r = Rd::new(&b);
                let n = r.u32()?;
                for _ in 0..n {
                    let name = r.string()?;
                    r.bytes()?; // the `ls -l` line
                    let a = r.attrs()?;
                    // A server could send "C:\\x" or "\\\\evil\\share": joined to a folder that becomes a
                    // local or network path, and every later step (preview, open, delete) would act
                    // there. Only plain names are kept.
                    if entry::plain_name(&name) {
                        out.push((name, a));
                    }
                }
                if out.len() > MAX_ENTRIES {
                    break Err(Fail::Gone(format!("more than {MAX_ENTRIES} entries in one folder")));
                }
                continue;
            }
            match status(t, &b) {
                Err(Fail::Server(FX_EOF, _)) => break Ok(()),
                Err(e) => break Err(e),
                Ok(()) => break Ok(()),
            }
        };
        let _ = self.close(&h);
        res.map(|_| out)
    }

    fn simple(&mut self, t: u8, path: &str) -> Result<(), Fail> {
        let (rt, b) = self.path_call(t, path)?;
        status(rt, &b)
    }

    pub fn remove(&mut self, path: &str) -> Result<(), Fail> {
        self.simple(REMOVE, path)
    }

    pub fn rmdir(&mut self, path: &str) -> Result<(), Fail> {
        self.simple(RMDIR, path)
    }

    pub fn mkdir(&mut self, path: &str) -> Result<(), Fail> {
        let mut b = vec![];
        put_str(&mut b, path.as_bytes());
        put_attrs(&mut b, &Attrs::default());
        let (t, r) = self.call(MKDIR, &b)?;
        status(t, &r)
    }

    /// Fails if `to` exists (SFTP v3).
    pub fn rename(&mut self, from: &str, to: &str) -> Result<(), Fail> {
        let mut b = vec![];
        put_str(&mut b, from.as_bytes());
        put_str(&mut b, to.as_bytes());
        let (t, r) = self.call(RENAME, &b)?;
        status(t, &r)
    }

    pub fn set_mtime(&mut self, path: &str, mtime: u32) -> Result<(), Fail> {
        let mut b = vec![];
        put_str(&mut b, path.as_bytes());
        put_attrs(&mut b, &Attrs { atime: Some(mtime), mtime: Some(mtime), ..Default::default() });
        let (t, r) = self.call(SETSTAT, &b)?;
        status(t, &r)
    }

    fn open(&mut self, path: &str, flags: u32, a: &Attrs) -> Result<Vec<u8>, Fail> {
        let mut b = vec![];
        put_str(&mut b, path.as_bytes());
        put_u32(&mut b, flags);
        put_attrs(&mut b, a);
        let (t, r) = self.call(OPEN, &b)?;
        Self::handle_reply(t, &r)
    }

    /// A new empty file; fails if it exists.
    pub fn create_file(&mut self, path: &str) -> Result<(), Fail> {
        let h = self.open(path, OPEN_WRITE | OPEN_CREAT | OPEN_EXCL, &Attrs::default())?;
        self.close(&h)
    }

    /// The file (at most `limit` bytes) into `out`, with WINDOW requests in flight. Returns the byte count.
    pub fn download(&mut self, path: &str, out: &mut dyn Write, limit: Option<u64>) -> Result<u64, Fail> {
        let h = self.open(path, OPEN_READ, &Attrs::default())?;
        let r = self.read_all(&h, out, limit.unwrap_or(u64::MAX));
        let c = self.close(&h);
        let n = r?;
        c.map(|_| n)
    }

    fn read_req(&mut self, h: &[u8], off: u64, len: u32) -> Result<u32, Fail> {
        let mut b = vec![];
        put_str(&mut b, h);
        put_u64(&mut b, off);
        put_u32(&mut b, len);
        self.send(READ, &b)
    }

    fn read_all(&mut self, h: &[u8], out: &mut dyn Write, limit: u64) -> Result<u64, Fail> {
        let mut next = 0u64; // the next offset to ask for
        let mut written = 0u64;
        let mut pending: HashMap<u32, (u64, u32)> = HashMap::new();
        let mut ready: BTreeMap<u64, Vec<u8>> = BTreeMap::new();
        let mut eof = false;
        loop {
            while !eof && pending.len() < WINDOW && next < limit {
                let len = (CHUNK as u64).min(limit - next) as u32;
                let id = self.read_req(h, next, len)?;
                pending.insert(id, (next, len));
                next += len as u64;
            }
            if pending.is_empty() {
                break;
            }
            let (t, id, b) = self.reply()?;
            let Some((off, len)) = pending.remove(&id) else { continue };
            if t == DATA {
                let data = Rd::new(&b).bytes()?.to_vec();
                let n = data.len() as u64;
                if n > len as u64 {
                    return Err(Fail::Gone("the server sent more data than asked for".into()));
                }
                if n == 0 {
                    eof = true;
                    continue;
                }
                if n < len as u64 {
                    // a short read: ask for the rest of this chunk
                    let rest = len - n as u32;
                    let id = self.read_req(h, off + n, rest)?;
                    pending.insert(id, (off + n, rest));
                }
                ready.insert(off, data);
            } else {
                match status(t, &b) {
                    Err(Fail::Server(FX_EOF, _)) => eof = true,
                    Err(e) => return Err(e),
                    Ok(()) => return Err(Fail::Gone("no data in the reply".into())),
                }
            }
            while let Some(d) = ready.remove(&written) {
                out.write_all(&d).map_err(local)?;
                written += d.len() as u64;
            }
        }
        Ok(written)
    }

    /// `input` into a new (or truncated) file, with WINDOW requests in flight. Returns the byte count.
    pub fn upload(&mut self, input: &mut dyn Read, path: &str, perm: Option<u32>) -> Result<u64, Fail> {
        let h = self.open(path, OPEN_WRITE | OPEN_CREAT | OPEN_TRUNC, &Attrs { perm, ..Default::default() })?;
        let r = self.write_all(&h, input);
        let c = self.close(&h);
        let n = r?;
        c.map(|_| n)
    }

    fn write_all(&mut self, h: &[u8], input: &mut dyn Read) -> Result<u64, Fail> {
        let mut off = 0u64;
        let mut pending: HashSet<u32> = HashSet::new();
        let mut buf = vec![0u8; CHUNK as usize];
        let mut eof = false;
        loop {
            while !eof && pending.len() < WINDOW {
                let n = read_full(input, &mut buf).map_err(local)?;
                if n == 0 {
                    eof = true;
                    break;
                }
                let mut b = Vec::with_capacity(n + 64);
                put_str(&mut b, h);
                put_u64(&mut b, off);
                put_str(&mut b, &buf[..n]);
                pending.insert(self.send(WRITE, &b)?);
                off += n as u64;
            }
            if pending.is_empty() {
                break;
            }
            let (t, id, b) = self.reply()?;
            if pending.remove(&id) {
                status(t, &b)?;
            }
        }
        Ok(off)
    }
}

/// Fill `buf` as far as the input goes.
fn read_full(r: &mut dyn Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match r.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

// ---------- connections ----------

/// Which connection of a host: browsing must not wait for a long copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Lane {
    Browse,
    Work,
}

type Slot = Arc<Mutex<Option<Sftp>>>;

fn pool() -> &'static Mutex<HashMap<(String, Lane), Slot>> {
    static P: OnceLock<Mutex<HashMap<(String, Lane), Slot>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(HashMap::new()))
}

/// What ssh said when it gave up, in plain words.
fn friendly(host: &str, lines: &[String]) -> String {
    let all = lines.join("\n");
    let last = lines.iter().rev().map(|l| l.trim()).find(|l| !l.is_empty());
    if all.contains("IDENTIFICATION HAS CHANGED") {
        format!("{host}: the host key has CHANGED since the last connection: check it with `ssh {host}` in a terminal")
    } else if all.contains("Host key verification failed") || all.contains("No ED25519 host key is known") || all.contains("host key is known") {
        format!("{host}: the host key is not known yet: connect once with `ssh {host}` in a terminal to check and accept it")
    } else if all.contains("Permission denied") || all.contains("Too many authentication failures") {
        format!("{host}: the server did not accept the key (sftp signs in with keys from ~/.ssh/config or ssh-agent; there is no password prompt)")
    } else if all.contains("Could not resolve hostname") {
        format!("{host}: unknown host")
    } else if all.contains("timed out") {
        format!("{host}: no answer (timed out)")
    } else if all.contains("subsystem request failed") {
        format!("{host}: the server has no SFTP")
    } else {
        match last {
            Some(l) => format!("{host}: {l}"),
            None => format!("{host}: the connection closed"),
        }
    }
}

fn connect(host: &str) -> Result<Sftp, String> {
    if host.starts_with('-') || host.trim().is_empty() {
        return Err(format!("\"{host}\": not a host name"));
    }
    let c = cfg();
    let mut cmd = Command::new(&c.ssh);
    cmd.args(&c.args)
        .args(["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=15", "-o", "ServerAliveCountMax=3"])
        .args(["-s", host, "sftp"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let mut child = cmd.spawn().map_err(|e| format!("{}: {}", c.ssh, entry::short_error(&e)))?;
    let err_lines: Arc<Mutex<Vec<String>>> = Arc::default();
    let stderr = child.stderr.take();
    let lines = err_lines.clone();
    let reader = std::thread::spawn(move || {
        let Some(e) = stderr else { return };
        let mut text = String::new();
        let _ = BufReader::new(e).read_to_string(&mut text);
        let mut l = lines.lock().unwrap();
        l.extend(text.lines().map(str::to_string));
    });
    let (Some(w), Some(r)) = (child.stdin.take(), child.stdout.take()) else { return Err("ssh: no pipes".into()) };
    match Sftp::start(Box::new(BufWriter::with_capacity(64 * 1024, w)), Box::new(BufReader::with_capacity(256 * 1024, r))) {
        Ok(mut s) => {
            s.child = Some(child);
            if let Ok(h) = s.realpath(".") {
                HOMES.lock().unwrap().get_or_insert_with(HashMap::new).insert(host.to_string(), h);
            }
            // stderr keeps draining in the background (banners, warnings)
            drop(reader);
            Ok(s)
        }
        Err(e) => {
            let _ = child.kill();
            let _ = child.wait();
            let _ = reader.join();
            let lines = err_lines.lock().unwrap().clone();
            Err(if lines.iter().all(|l| l.trim().is_empty()) { format!("{host}: {}", e.text()) } else { friendly(host, &lines) })
        }
    }
}

/// Run `f` on a connection to `host` (connecting if needed; once more after a broken connection).
pub fn with<T>(host: &str, lane: Lane, mut f: impl FnMut(&mut Sftp) -> Result<T, Fail>) -> Result<T, String> {
    let slot = pool().lock().unwrap().entry((host.to_string(), lane)).or_default().clone();
    let mut g = slot.lock().unwrap_or_else(|e| e.into_inner());
    for attempt in 0..2 {
        if g.is_none() {
            *g = Some(connect(host)?);
        }
        let Some(s) = g.as_mut() else { continue };
        match f(s) {
            Ok(v) => return Ok(v),
            Err(Fail::Gone(e)) => {
                *g = None;
                if attempt == 1 {
                    return Err(format!("{host}: connection lost ({e})"));
                }
            }
            Err(e) => return Err(e.text()),
        }
    }
    Err(format!("{host}: no connection"))
}

// ---------- what the file manager uses ----------

/// A home or root folder: never moved, renamed or deleted from here.
fn is_top(remote: &str) -> bool {
    remote == "." || remote == "/" || remote.is_empty()
}

fn ticks(mtime: Option<u32>) -> u64 {
    mtime.map(|t| (t as u64 + 11_644_473_600) * 10_000_000).unwrap_or(0)
}

/// A server folder (run in a worker thread).
pub fn read_dir(p: &Path) -> Result<Vec<Entry>, String> {
    let (host, remote) = split(p).ok_or("not a server path")?;
    with(&host, Lane::Browse, |s| {
        let items = s.list(&remote)?;
        let mut out = Vec::with_capacity(items.len());
        for (name, a) in items {
            let link = a.is_link();
            let (mut dir, mut size) = (a.is_dir(), a.size.unwrap_or(0));
            if link && let Ok(t) = s.stat(&join(&remote, &name), true) {
                dir = t.is_dir();
                size = t.size.unwrap_or(size);
            }
            out.push(Entry {
                hidden: name.starts_with('.'),
                size: if dir { 0 } else { size },
                modified: ticks(a.mtime),
                dir,
                link,
                name,
                note: String::new(),
                free: 0,
            });
        }
        Ok(out)
    })
}

/// The beginning of a file, for the preview.
pub fn cat(p: &Path, max: usize) -> Result<Vec<u8>, String> {
    let (host, remote) = split(p).ok_or("not a server path")?;
    with(&host, Lane::Browse, |s| {
        let mut v = Vec::with_capacity(max.min(1 << 20));
        s.download(&remote, &mut v, Some(max as u64))?;
        Ok(v)
    })
}

/// Whether a server path exists (for paste names).
pub fn exists(p: &Path) -> bool {
    split(p).is_some_and(|(h, r)| with(&h, Lane::Work, |s| s.exists(&r)).unwrap_or(false))
}

fn set_local_mtime(path: &Path, mtime: Option<u32>) {
    if let (Some(m), Ok(f)) = (mtime, std::fs::File::options().write(true).open(path)) {
        let _ = f.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(m as u64));
    }
}

fn get_file(s: &mut Sftp, remote: &str, local_path: &Path, a: &Attrs) -> Result<(), Fail> {
    let f = std::fs::File::create(local_path).map_err(local)?;
    let mut w = BufWriter::with_capacity(256 * 1024, f);
    s.download(remote, &mut w, None)?;
    w.flush().map_err(local)?;
    drop(w);
    set_local_mtime(local_path, a.mtime);
    Ok(())
}

/// A remote file or folder (with everything inside) to `local_path`. Returns the file count.
fn get_tree(s: &mut Sftp, remote: &str, local_path: &Path, a: &Attrs) -> Result<usize, Fail> {
    get_tree_at(s, remote, local_path, a, 0)
}

fn get_tree_at(s: &mut Sftp, remote: &str, local_path: &Path, a: &Attrs, depth: usize) -> Result<usize, Fail> {
    if depth > MAX_DEPTH {
        return Err(Fail::Gone(format!("folders nested deeper than {MAX_DEPTH} levels")));
    }
    if !a.is_dir() {
        get_file(s, remote, local_path, a)?;
        return Ok(1);
    }
    std::fs::create_dir_all(local_path).map_err(local)?;
    let mut n = 0;
    for (name, ca) in s.list(remote)? {
        let child = join(remote, &name);
        let ca = if ca.is_link() {
            // links inside a copied folder: files are copied, folders are not followed (no loops)
            match s.stat(&child, true) {
                Ok(t) if !t.is_dir() => t,
                _ => continue,
            }
        } else {
            ca
        };
        n += get_tree_at(s, &child, &local_path.join(local_name(&name)), &ca, depth + 1)?;
    }
    Ok(n)
}

/// A local file or folder (with everything inside) to `remote`. Returns the file count.
fn put_tree(s: &mut Sftp, local_path: &Path, remote: &str) -> Result<usize, Fail> {
    let md = std::fs::metadata(local_path).map_err(local)?;
    let mtime = md.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs() as u32);
    if !md.is_dir() {
        let mut f = BufReader::with_capacity(256 * 1024, std::fs::File::open(local_path).map_err(local)?);
        s.upload(&mut f, remote, None)?;
        if let Some(m) = mtime {
            let _ = s.set_mtime(remote, m);
        }
        return Ok(1);
    }
    match s.mkdir(remote) {
        Ok(()) => {}
        // merging into an existing folder (paste-force)
        Err(Fail::Server(..)) if s.stat(remote, true).is_ok_and(|a| a.is_dir()) => {}
        Err(e) => return Err(e),
    }
    let mut n = 0;
    for de in std::fs::read_dir(local_path).map_err(local)?.flatten() {
        n += put_tree(s, &de.path(), &join(remote, &de.file_name().to_string_lossy()))?;
    }
    Ok(n)
}

/// Remove a remote file or folder with everything inside (links are removed, not followed).
fn remove_tree(s: &mut Sftp, remote: &str) -> Result<(), Fail> {
    let a = s.stat(remote, false)?;
    if a.is_dir() {
        for (name, _) in s.list(remote)? {
            remove_tree(s, &join(remote, &name))?;
        }
        s.rmdir(remote)
    } else {
        s.remove(remote)
    }
}

/// A remote name as a Windows file name.
fn local_name(name: &str) -> String {
    let n: String = name.chars().map(|c| if "<>:\"/\\|?*".contains(c) || (c as u32) < 32 { '_' } else { c }).collect();
    let n = n.trim_end_matches(['.', ' ']).to_string();
    if n.is_empty() {
        return "_".into();
    }
    // CON, NUL, COM1… (with any extension) are devices on Windows, not files
    let stem = n.split('.').next().unwrap_or("").trim_end().to_ascii_uppercase();
    let device = matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$")
        || (stem.len() == 4 && (stem.starts_with("COM") || stem.starts_with("LPT")) && stem.as_bytes()[3].is_ascii_digit());
    if device { format!("_{n}") } else { n }
}

fn count(n: usize) -> String {
    super::model::plural(n, "item", "items")
}

fn parents(paths: &[PathBuf]) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = paths.iter().filter_map(|p| entry::parent(p)).collect();
    v.sort();
    v.dedup();
    v
}

/// What a paste involving a server did; `trash_local`: cut local files that went to a server and now go
/// to the Recycle Bin (done by the caller, which owns the shell operations).
pub struct Pasted {
    pub result: super::ops::OpResult,
    pub trash_local: Vec<PathBuf>,
}

/// Copy / move between the PC and servers, or on a server. `plan`: (source, name in `dst`).
pub fn paste(plan: &[(PathBuf, String)], dst: &Path, cut: bool) -> Pasted {
    use super::ops::{OpResult, Undo};
    let mut touched = vec![dst.to_path_buf()];
    if cut {
        touched.extend(parents(&plan.iter().map(|(s, _)| s.clone()).collect::<Vec<_>>()));
    }
    let to_remote = split(dst);
    let mut done = 0;
    let mut local_made = vec![];
    let mut trash_local = vec![];
    let mut errors = vec![];
    for (src, name) in plan {
        let from_remote = split(src);
        if cut && from_remote.as_ref().is_some_and(|(_, r)| is_top(r)) {
            errors.push(format!("{}: will not move a home or root folder", entry::name_of(src)));
            continue;
        }
        let r: Result<(), String> = match (&from_remote, &to_remote) {
            // PC → server
            (None, Some((h, d))) => with(h, Lane::Work, |s| put_tree(s, src, &join(d, name)).map(|_| ())).map(|_| {
                if cut {
                    trash_local.push(src.clone());
                }
            }),
            // server → PC
            (Some((h, r)), None) => {
                let target = dst.join(local_name(name));
                with(h, Lane::Work, |s| {
                    let a = s.stat(r, true)?;
                    get_tree(s, r, &target, &a)?;
                    if cut {
                        remove_tree(s, r)?;
                    }
                    Ok(())
                })
                .map(|_| {
                    if !cut {
                        local_made.push(target.clone());
                    }
                })
            }
            // moving on the same server: a rename
            (Some((h, r)), Some((dh, d))) if cut && h == dh => with(h, Lane::Work, |s| s.rename(r, &join(d, name))),
            // server → server (or a copy on one server): through a temporary folder
            (Some((h, r)), Some((dh, d))) => {
                let tmp = std::env::temp_dir().join("tessel-files").join(format!("sftp-copy-{}", std::process::id()));
                let _ = std::fs::remove_dir_all(&tmp);
                let item = tmp.join(local_name(name));
                let r1 = std::fs::create_dir_all(&tmp)
                    .map_err(|e| entry::short_error(&e))
                    .and_then(|_| with(h, Lane::Work, |s| s.stat(r, true).and_then(|a| get_tree(s, r, &item, &a))))
                    .and_then(|_| with(dh, Lane::Work, |s| put_tree(s, &item, &join(d, name))))
                    .and_then(|_| if cut { with(h, Lane::Work, |s| remove_tree(s, r)) } else { Ok(()) });
                let _ = std::fs::remove_dir_all(&tmp);
                r1
            }
            (None, None) => Err("not a server path".into()),
        };
        match r {
            Ok(()) => done += 1,
            Err(e) => errors.push(format!("{}: {e}", entry::name_of(src))),
        }
    }
    let verb = match (cut, plan.first().map(|(s, _)| is_remote(s)), to_remote.is_some()) {
        (true, _, _) => "moved",
        (false, Some(false), true) => "uploaded",
        (false, Some(true), false) => "downloaded",
        _ => "copied",
    };
    let mut message = format!("{} {verb}", count(done));
    if !errors.is_empty() {
        message = if done == 0 { errors.join("; ") } else { format!("{message}; {}", errors.join("; ")) };
    }
    // copies on the PC can be undone (to the Recycle Bin); a server has no Recycle Bin
    let undo = if !local_made.is_empty() && !cut { Some(Undo::Copied(local_made)) } else if done > 0 { Some(Undo::Server) } else { None };
    Pasted { result: OpResult { message, error: !errors.is_empty(), undo, touched, moved_cut: cut && done > 0 }, trash_local }
}

/// Permanent delete on a server (there is no Recycle Bin).
pub fn delete(paths: &[PathBuf]) -> super::ops::OpResult {
    use super::ops::{OpResult, Undo};
    let mut done = 0;
    let mut errors = vec![];
    for p in paths {
        let Some((h, r)) = split(p) else { continue };
        if is_top(&r) {
            errors.push(format!("{}: will not delete a home or root folder", entry::name_of(p)));
            continue;
        }
        match with(&h, Lane::Work, |s| remove_tree(s, &r)) {
            Ok(()) => done += 1,
            Err(e) => errors.push(format!("{}: {e}", entry::name_of(p))),
        }
    }
    let message = if errors.is_empty() { format!("{} deleted permanently", count(done)) } else { errors.join("; ") };
    OpResult { message, error: !errors.is_empty(), undo: (done > 0).then_some(Undo::Server), touched: parents(paths), moved_cut: false }
}

pub fn rename(from: &Path, to: &Path) -> super::ops::OpResult {
    use super::ops::{OpResult, Undo};
    let touched = parents(&[from.to_path_buf()]);
    let (Some((h, f)), Some((th, t))) = (split(from), split(to)) else {
        return OpResult { message: "rename stays on the server".into(), error: true, touched, ..Default::default() };
    };
    if h != th {
        return OpResult { message: "rename stays on the server".into(), error: true, touched, ..Default::default() };
    }
    if is_top(&f) {
        return OpResult { message: "will not rename a home or root folder".into(), error: true, touched, ..Default::default() };
    }
    let r = with(&h, Lane::Work, |s| {
        if f != t && s.exists(&t)? {
            return Err(Fail::Local(format!("\"{}\" already exists", entry::name_of(to))));
        }
        s.rename(&f, &t)
    });
    match r {
        Ok(()) => OpResult {
            message: format!("renamed to {}", entry::name_of(to)),
            undo: Some(Undo::Renamed { from: from.to_path_buf(), to: to.to_path_buf() }),
            touched,
            ..Default::default()
        },
        Err(e) => OpResult { message: e, error: true, touched, ..Default::default() },
    }
}

/// A new folder or empty file; missing folders on the way are created ("a\b.txt").
pub fn create(path: &Path, dir: bool) -> super::ops::OpResult {
    use super::ops::{OpResult, Undo};
    let touched = parents(&[path.to_path_buf()]);
    let Some((h, r)) = split(path) else { return OpResult { message: "not a server path".into(), error: true, touched, ..Default::default() } };
    let res = with(&h, Lane::Work, |s| {
        if s.exists(&r)? {
            return Err(Fail::Local(format!("\"{}\" already exists", entry::name_of(path))));
        }
        // the folders on the way that do not exist yet
        let mut missing = vec![];
        let mut cur = r.clone();
        while let Some(i) = cur.rfind('/') {
            cur.truncate(i);
            if cur.is_empty() || s.exists(&cur)? {
                break;
            }
            missing.push(cur.clone());
        }
        for d in missing.iter().rev() {
            s.mkdir(d)?;
        }
        if dir { s.mkdir(&r) } else { s.create_file(&r) }
    });
    match res {
        Ok(()) => OpResult { message: format!("created {}", entry::name_of(path)), undo: Some(Undo::Server), touched, ..Default::default() },
        Err(e) => OpResult { message: e, error: true, touched, ..Default::default() },
    }
}

// ---------- opening files ----------

/// Local copies being watched: path → the time it was last downloaded or uploaded.
fn watched() -> &'static Mutex<HashMap<PathBuf, SystemTime>> {
    static W: OnceLock<Mutex<HashMap<PathBuf, SystemTime>>> = OnceLock::new();
    W.get_or_init(|| Mutex::new(HashMap::new()))
}

fn mtime_of(p: &Path) -> Option<SystemTime> {
    std::fs::metadata(p).and_then(|m| m.modified()).ok()
}

/// A server file → a local copy to open (`%TEMP%\tessel-files\sftp\<host>\<path>`).
pub fn local_copy(p: &Path) -> Result<PathBuf, String> {
    let (host, remote) = split(p).ok_or("not a server path")?;
    // one folder per remote path: "README" and "readme", or "a:b" and "a_b", must not share a
    // local copy (its edits would be sent back to the other file)
    let key = {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (&host, &remote).hash(&mut h);
        format!("{:016x}", h.finish())
    };
    let name = remote.rsplit('/').find(|c| !c.is_empty() && *c != ".").unwrap_or("file");
    let local_path = std::env::temp_dir().join("tessel-files").join("sftp").join(local_name(&host)).join(key).join(local_name(name));
    if let Some(d) = local_path.parent() {
        std::fs::create_dir_all(d).map_err(|e| entry::short_error(&e))?;
    }
    with(&host, Lane::Browse, |s| {
        let a = s.stat(&remote, true)?;
        if a.is_dir() {
            return Err(Fail::Local("a folder".into()));
        }
        get_file(s, &remote, &local_path, &a)
    })?;
    // from another machine: Windows treats it like a download (SmartScreen, Protected View)
    let _ = std::fs::write(format!("{}:Zone.Identifier", local_path.display()), "[ZoneTransfer]\r\nZoneId=3\r\n");
    if let Some(m) = mtime_of(&local_path) {
        watched().lock().unwrap().insert(local_path.clone(), m);
    }
    Ok(local_path)
}

/// Send the local copy of `remote` back whenever it is saved (until it is deleted). `tell`: a status line.
pub fn watch(local_path: PathBuf, remote: PathBuf, tell: impl Fn(String, bool) + Send + 'static) {
    static RUNNING: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);
    if !RUNNING.lock().unwrap().get_or_insert_with(HashSet::new).insert(local_path.clone()) {
        return;
    }
    std::thread::spawn(move || {
        let Some((host, r)) = split(&remote) else { return };
        let name = entry::name_of(&remote);
        loop {
            std::thread::sleep(Duration::from_millis(1000));
            let Some(now) = mtime_of(&local_path) else { break };
            let last = watched().lock().unwrap().get(&local_path).copied();
            if last == Some(now) {
                continue;
            }
            // editors write in steps: wait until the file stops changing
            std::thread::sleep(Duration::from_millis(400));
            if mtime_of(&local_path) != Some(now) {
                continue;
            }
            let Ok(f) = std::fs::File::open(&local_path) else { continue };
            let mut f = BufReader::new(f);
            match with(&host, Lane::Work, |s| s.upload(&mut f, &r, None)) {
                Ok(_) => tell(format!("saved {name} to {host}"), false),
                Err(e) => tell(format!("{name} was not saved to {host}: {e}"), true),
            }
            watched().lock().unwrap().insert(local_path.clone(), now);
        }
        RUNNING.lock().unwrap().get_or_insert_with(HashSet::new).remove(&local_path);
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_names_and_terminal_paths() {
        assert_eq!(local_name("CON"), "_CON");
        assert_eq!(local_name("nul.txt"), "_nul.txt");
        assert_eq!(local_name("com7.log"), "_com7.log");
        assert_eq!(local_name("console"), "console");
        assert_eq!(local_name(".."), "_");
        assert!(terminal_cmd(&PathBuf::from(r"sftp:h\~\a; calc")).is_none());
        assert!(terminal_cmd(&PathBuf::from("sftp:h\\~\\x\"y")).is_none());
    }

    #[test]
    fn paths() {
        let p = parse("sftp://rpi/var/log").unwrap();
        assert_eq!(p, PathBuf::from(r"sftp:rpi\var\log"));
        assert_eq!(split(&p), Some(("rpi".into(), "/var/log".into())));
        assert_eq!(label(&p).as_deref(), Some("rpi:/var/log"));
        let h = parse("sftp:rpi").unwrap();
        assert_eq!(h, home("rpi"));
        assert!(is_home(&h));
        assert_eq!(split(&h), Some(("rpi".into(), ".".into())));
        assert_eq!(split(&h.join("docs").join("a b.txt")), Some(("rpi".into(), "docs/a b.txt".into())));
        assert_eq!(label(&h.join("docs")).as_deref(), Some("rpi:~/docs"));
        assert_eq!(split(&root("me@host")), Some(("me@host".into(), "/".into())));
        assert_eq!(parse("sftp://rpi/"), Some(root("rpi")));
        assert_eq!(parse("SFTP://rpi/~/x/../y"), Some(home("rpi").join("y")));
        assert_eq!(parse("sftp://rpi/../.."), Some(root("rpi")));
        assert!(parse("sftp://-oProxyCommand=x/").is_none() && parse("D:\\x").is_none() && parse("sftp:").is_none());
        // a Windows path never looks remote; the drive-like prefix of the host is not a drive
        assert!(!is_remote(Path::new(r"C:\sftp:x")) && !is_remote(Path::new("sftp:")));
        assert_eq!(Path::new(r"sftp:rpi\etc").parent(), Some(Path::new("sftp:rpi")));
        assert_eq!(host_entry("sftp:rpi"), Some(home("rpi")));
        assert_eq!(host_entry(r"sftp:rpi\x"), None);
        assert_eq!(join(".", "a"), "a");
        assert_eq!(join("/", "a"), "/a");
        assert_eq!(join("/x", "a"), "/x/a");
        assert_eq!(shell_quote("it's"), r"'it'\''s'");
        assert_eq!(local_name("a:b?."), "a_b_");
        assert!(is_top(".") && is_top("/") && !is_top("/home/me"));
        // the home folder of a host entry is never moved or renamed
        let r = rename(&home("rpi"), &root("rpi").join("x"));
        assert!(r.error && r.message.contains("home or root"));
        let p = paste(&[(home("rpi"), "me".into())], Path::new(r"C:\nowhere"), true);
        assert!(p.result.error && p.result.message.contains("home or root"));
        assert!(delete(&[home("rpi"), root("rpi")]).message.contains("home or root"));
    }

    #[test]
    fn ssh_config_host_aliases() {
        let t = "Host rpi pi\n  HostName 1.2.3.4\n# Host commented\nHost *.lan !x\nhost=vps\nMatch all\n";
        assert_eq!(hosts_of(t), vec!["rpi", "pi", "vps"]);
    }

    #[test]
    fn ssh_errors_in_plain_words() {
        let l = |s: &str| s.lines().map(str::to_string).collect::<Vec<_>>();
        assert!(friendly("rpi", &l("me@rpi: Permission denied (publickey).")).contains("did not accept the key"));
        assert!(friendly("rpi", &l("Host key verification failed.")).contains("ssh rpi"));
        assert!(friendly("x", &l("ssh: Could not resolve hostname x: No such host is known.")).contains("unknown host"));
        assert_eq!(friendly("x", &l("something else\n")), "x: something else");
    }

    /// A tiny SFTP server over a local folder, enough to test the client end to end.
    fn serve(root: PathBuf, mut r: std::io::PipeReader, mut w: std::io::PipeWriter) {
        // handle → (path, the folder listing still to send, the open file)
        type Open = (PathBuf, Option<Vec<(String, std::fs::Metadata)>>, Option<std::fs::File>);
        let mut handles: HashMap<u32, Open> = HashMap::new();
        let mut next_h = 1u32;
        let at = |p: &str| root.join(p.trim_start_matches('/').replace('/', "\\"));
        let attrs = |m: &std::fs::Metadata| {
            let mtime = m.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok()).map(|d| d.as_secs() as u32);
            Attrs { size: Some(m.len()), perm: Some(if m.is_dir() { 0o040755 } else { 0o100644 }), atime: mtime, mtime }
        };
        loop {
            let mut h = [0u8; 4];
            if r.read_exact(&mut h).is_err() {
                return;
            }
            let mut b = vec![0u8; u32::from_be_bytes(h) as usize];
            r.read_exact(&mut b).unwrap();
            let t = b[0];
            let mut out = vec![];
            let send = |t: u8, body: &[u8], out: &mut Vec<u8>| {
                put_u32(out, (1 + body.len()) as u32);
                out.push(t);
                out.extend_from_slice(body);
            };
            if t == INIT {
                let mut body = vec![];
                put_u32(&mut body, 3);
                send(VERSION, &body, &mut out);
                w.write_all(&out).unwrap();
                continue;
            }
            let mut rd = Rd::new(&b[1..]);
            let id = rd.u32().unwrap();
            let mut reply = vec![];
            put_u32(&mut reply, id);
            let st = |reply: &mut Vec<u8>, code: u32| {
                put_u32(reply, code);
                put_str(reply, b"");
                put_str(reply, b"");
                STATUS
            };
            let rt = match t {
                REALPATH => {
                    rd.string().unwrap();
                    put_u32(&mut reply, 1);
                    put_str(&mut reply, b"/home/me");
                    put_str(&mut reply, b"");
                    put_attrs(&mut reply, &Attrs::default());
                    NAME
                }
                STAT | LSTAT => match std::fs::metadata(at(&rd.string().unwrap())) {
                    Ok(m) => {
                        put_attrs(&mut reply, &attrs(&m));
                        ATTRS
                    }
                    Err(_) => st(&mut reply, 2),
                },
                OPENDIR => {
                    let p = at(&rd.string().unwrap());
                    match std::fs::read_dir(&p) {
                        Ok(rdir) => {
                            let v = rdir.flatten().map(|d| (d.file_name().to_string_lossy().into_owned(), d.metadata().unwrap())).collect();
                            handles.insert(next_h, (p, Some(v), None));
                            put_str(&mut reply, &next_h.to_be_bytes());
                            next_h += 1;
                            HANDLE
                        }
                        Err(_) => st(&mut reply, 2),
                    }
                }
                READDIR => {
                    let hid = u32::from_be_bytes(rd.bytes().unwrap().try_into().unwrap());
                    let list = handles.get_mut(&hid).and_then(|h| h.1.take());
                    match list {
                        Some(v) if !v.is_empty() => {
                            put_u32(&mut reply, v.len() as u32);
                            for (n, m) in &v {
                                put_str(&mut reply, n.as_bytes());
                                put_str(&mut reply, b"");
                                put_attrs(&mut reply, &attrs(m));
                            }
                            handles.get_mut(&hid).unwrap().1 = Some(vec![]);
                            NAME
                        }
                        _ => st(&mut reply, FX_EOF),
                    }
                }
                OPEN => {
                    let p = at(&rd.string().unwrap());
                    let flags = rd.u32().unwrap();
                    let f = if flags & OPEN_WRITE != 0 {
                        if flags & OPEN_EXCL != 0 && p.exists() { None } else { std::fs::File::create(&p).ok() }
                    } else {
                        std::fs::File::open(&p).ok()
                    };
                    match f {
                        Some(f) => {
                            handles.insert(next_h, (p, None, Some(f)));
                            put_str(&mut reply, &next_h.to_be_bytes());
                            next_h += 1;
                            HANDLE
                        }
                        None => st(&mut reply, 4),
                    }
                }
                READ => {
                    use std::io::{Seek, SeekFrom};
                    let hid = u32::from_be_bytes(rd.bytes().unwrap().try_into().unwrap());
                    let off = rd.u64().unwrap();
                    // short reads on purpose: at most 10000 bytes per answer
                    let len = rd.u32().unwrap().min(10_000) as usize;
                    let f = handles.get_mut(&hid).unwrap().2.as_mut().unwrap();
                    f.seek(SeekFrom::Start(off)).unwrap();
                    let mut buf = vec![0u8; len];
                    let n = read_full(f, &mut buf).unwrap();
                    if n == 0 {
                        st(&mut reply, FX_EOF)
                    } else {
                        put_str(&mut reply, &buf[..n]);
                        DATA
                    }
                }
                WRITE => {
                    use std::io::{Seek, SeekFrom};
                    let hid = u32::from_be_bytes(rd.bytes().unwrap().try_into().unwrap());
                    let off = rd.u64().unwrap();
                    let data = rd.bytes().unwrap();
                    let f = handles.get_mut(&hid).unwrap().2.as_mut().unwrap();
                    f.seek(SeekFrom::Start(off)).unwrap();
                    f.write_all(data).unwrap();
                    st(&mut reply, 0)
                }
                CLOSE => {
                    let hid = u32::from_be_bytes(rd.bytes().unwrap().try_into().unwrap());
                    handles.remove(&hid);
                    st(&mut reply, 0)
                }
                MKDIR => {
                    let ok = std::fs::create_dir(at(&rd.string().unwrap())).is_ok();
                    st(&mut reply, if ok { 0 } else { 4 })
                }
                RMDIR => {
                    let ok = std::fs::remove_dir(at(&rd.string().unwrap())).is_ok();
                    st(&mut reply, if ok { 0 } else { 4 })
                }
                REMOVE => {
                    let ok = std::fs::remove_file(at(&rd.string().unwrap())).is_ok();
                    st(&mut reply, if ok { 0 } else { 2 })
                }
                RENAME => {
                    let (a, b2) = (at(&rd.string().unwrap()), at(&rd.string().unwrap()));
                    let ok = !b2.exists() && std::fs::rename(a, b2).is_ok();
                    st(&mut reply, if ok { 0 } else { 4 })
                }
                SETSTAT => st(&mut reply, 0),
                _ => st(&mut reply, 8),
            };
            send(rt, &reply, &mut out);
            w.write_all(&out).unwrap();
        }
    }

    #[test]
    fn client_against_a_local_server() {
        let dir = std::env::temp_dir().join(format!("tessel-sftp-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let srv = dir.join("server");
        std::fs::create_dir_all(srv.join("home").join("me")).unwrap();
        let big: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
        std::fs::write(srv.join("big.bin"), &big).unwrap();
        let (cr, sw) = std::io::pipe().unwrap();
        let (sr, cw) = std::io::pipe().unwrap();
        let root = srv.clone();
        std::thread::spawn(move || serve(root, sr, sw));
        let mut s = Sftp::start(Box::new(cw), Box::new(cr)).unwrap();
        assert_eq!(s.realpath(".").unwrap(), "/home/me");

        // a big file comes in whole, through short reads and many requests in flight
        let mut got = vec![];
        assert_eq!(s.download("/big.bin", &mut got, None).unwrap(), big.len() as u64);
        assert!(got == big);
        let mut head = vec![];
        s.download("/big.bin", &mut head, Some(1000)).unwrap();
        assert_eq!(head, big[..1000]);

        // up again, under another name
        s.upload(&mut &big[..], "/copy.bin", None).unwrap();
        assert!(std::fs::read(srv.join("copy.bin")).unwrap() == big);

        // folders: create, list, rename, remove with everything inside
        s.mkdir("/d").unwrap();
        s.create_file("/d/a.txt").unwrap();
        assert!(s.create_file("/d/a.txt").is_err(), "create_file does not overwrite");
        let names: Vec<String> = s.list("/").unwrap().into_iter().map(|(n, _)| n).collect();
        assert!(names.contains(&"d".to_string()) && names.contains(&"big.bin".to_string()));
        let d = s.list("/").unwrap().into_iter().find(|(n, _)| n == "d").unwrap().1;
        assert!(d.is_dir() && !d.is_link());
        s.rename("/d", "/e").unwrap();
        assert!(s.rename("/copy.bin", "/big.bin").is_err(), "rename does not overwrite");
        assert!(!s.exists("/d").unwrap() && s.exists("/e/a.txt").unwrap());
        put_tree(&mut s, &srv.join("e"), "/f").unwrap();
        assert!(srv.join("f").join("a.txt").is_file());
        let a = s.stat("/f", true).unwrap();
        let back = dir.join("back");
        get_tree(&mut s, "/f", &back, &a).unwrap();
        assert!(back.join("a.txt").is_file());
        remove_tree(&mut s, "/e").unwrap();
        assert!(!srv.join("e").exists());
        assert!(matches!(s.stat("/nope", false), Err(Fail::Server(2, _))));
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
