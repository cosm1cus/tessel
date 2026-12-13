//! Admin rights for the core: without them the keyboard hook does not see elevated windows and the
//! drive index cannot read the MFT.
//!
//! A tessel.exe started without them starts again elevated and exits:
//! 1. through the scheduled task `Tessel` (tools\install.ps1 makes it: "run with highest privileges"
//!    at logon), when the task runs this very exe: no UAC prompt;
//! 2. otherwise through the "runas" verb: the UAC prompt.
//!
//! `--no-elevate` keeps it as it is (run.cmd).

use std::os::windows::process::CommandExt;
use std::path::Path;
use std::process::Command;

use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::PCWSTR;

/// The scheduled task tools\install.ps1 creates.
pub const TASK: &str = "Tessel";
const NO_WINDOW: u32 = 0x0800_0000;

/// Start this exe again with admin rights (Ok: it is starting, this process should exit).
pub fn relaunch(args: &[String]) -> Result<&'static str, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    if args.is_empty() && task_runs(&exe) && run_task() {
        return Ok("through the scheduled task");
    }
    let mut params: Vec<String> = args.iter().map(|a| quote(a)).collect();
    params.push("--no-elevate".into());
    let (verb, file, params) = (crate::win::wide("runas"), crate::win::wide(&exe.display().to_string()), crate::win::wide(&params.join(" ")));
    let mut sei = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC,
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    // a refused UAC prompt is an error (ERROR_CANCELLED): go on without the rights then
    unsafe { ShellExecuteExW(&mut sei) }.map(|_| "through the UAC prompt").map_err(|e| e.message())
}

fn quote(a: &str) -> String {
    if a.is_empty() || a.contains([' ', '\t', '"']) { format!("\"{}\"", a.replace('"', "\\\"")) } else { a.to_string() }
}

/// Does the scheduled task exist and start this exe?
fn task_runs(exe: &Path) -> bool {
    let Ok(out) = Command::new("schtasks.exe").args(["/query", "/tn", TASK, "/xml"]).creation_flags(NO_WINDOW).output() else {
        return false;
    };
    out.status.success() && task_command(&out.stdout).is_some_and(|c| Path::new(&c) == exe || c.eq_ignore_ascii_case(&exe.display().to_string()))
}

/// `<Command>` of the task XML (schtasks writes it as UTF-16 or as the console code page).
fn task_command(xml: &[u8]) -> Option<String> {
    let text = if xml.len() >= 2 && (xml[..2] == [0xFF, 0xFE] || xml[1] == 0) {
        let (words, _) = xml.as_chunks::<2>();
        String::from_utf16_lossy(&words.iter().map(|w| u16::from_le_bytes(*w)).collect::<Vec<_>>())
    } else {
        String::from_utf8_lossy(xml).into_owned()
    };
    let start = text.find("<Command>")? + "<Command>".len();
    let end = start + text[start..].find("</Command>")?;
    Some(text[start..end].trim().trim_matches('"').to_string())
}

fn run_task() -> bool {
    Command::new("schtasks.exe")
        .args(["/run", "/tn", TASK])
        .creation_flags(NO_WINDOW)
        .output()
        .is_ok_and(|o| o.status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_xml() {
        let xml = "<?xml version=\"1.0\"?><Task><Actions><Exec><Command>\"C:\\Program Files\\Tessel\\tessel.exe\"</Command></Exec></Actions></Task>";
        assert_eq!(task_command(xml.as_bytes()).as_deref(), Some("C:\\Program Files\\Tessel\\tessel.exe"));
        let mut utf16 = vec![0xFF, 0xFE];
        utf16.extend(xml.encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(task_command(&utf16).as_deref(), Some("C:\\Program Files\\Tessel\\tessel.exe"));
        assert_eq!(task_command(b"<Task/>"), None);
        assert_eq!(quote("a b"), "\"a b\"");
        assert_eq!(quote("--check"), "--check");
    }
}
