//! Launching apps. If the core runs as administrator, apps must still start
//! WITHOUT elevation — so we ask Explorer to launch them on its behalf
//! (IShellDispatch2::ShellExecute via the desktop window, Raymond Chen's technique).

use std::mem::ManuallyDrop;

use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::{GetShellWindow, SW_SHOWNORMAL};
use windows::core::{BSTR, Interface, PCWSTR};

use crate::win::wide;

/// Splits `"C:\Program Files\x.exe" -a b` into the file and its arguments.
pub fn split_command(cmd: &str) -> (String, String) {
    let cmd = cmd.trim();
    if let Some(rest) = cmd.strip_prefix('"')
        && let Some(end) = rest.find('"')
    {
        return (rest[..end].to_string(), rest[end + 1..].trim().to_string());
    }
    match cmd.split_once(char::is_whitespace) {
        Some((f, a)) => (f.to_string(), a.trim().to_string()),
        None => (cmd.to_string(), String::new()),
    }
}

fn var_i4(v: i32) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_I4,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { lVal: v },
            }),
        },
    }
}

fn var_str(s: &str) -> VARIANT {
    VARIANT {
        Anonymous: VARIANT_0 {
            Anonymous: ManuallyDrop::new(VARIANT_0_0 {
                vt: VT_BSTR,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: VARIANT_0_0_0 { bstrVal: ManuallyDrop::new(BSTR::from(s)) },
            }),
        },
    }
}

fn via_explorer(file: &str, args: &str) -> windows::core::Result<()> {
    unsafe {
        let windows: IShellWindows = CoCreateInstance(&ShellWindows, None, CLSCTX_LOCAL_SERVER)?;
        let loc = var_i4(CSIDL_DESKTOP as i32);
        let empty = VARIANT::default();
        let mut hwnd = 0i32;
        let disp = windows.FindWindowSW(&loc, &empty, SWC_DESKTOP, &mut hwnd, SWFO_NEEDDISPATCH)?;
        let sp: IServiceProvider = disp.cast()?;
        let browser: IShellBrowser = sp.QueryService(&SID_STopLevelBrowser)?;
        let view = browser.QueryActiveShellView()?;
        let bg: IDispatch = view.GetItemObject(SVGIO_BACKGROUND)?;
        let folder: IShellFolderViewDual = bg.cast()?;
        let app = folder.Application()?;
        let shell: IShellDispatch2 = app.cast()?;
        let mut vargs = var_str(args);
        let mut vdir = var_str("");
        let mut vop = var_str("");
        let vshow = var_i4(SW_SHOWNORMAL.0);
        let r = shell.ShellExecute(&BSTR::from(file), &vargs, &vdir, &vop, &vshow);
        let _ = VariantClear(&mut vargs);
        let _ = VariantClear(&mut vdir);
        let _ = VariantClear(&mut vop);
        r
    }
}

/// The user said no to the prompt for administrator rights.
const DECLINED: &str = "cancelled: no administrator rights";

fn direct(file: &str, args: &str) -> Result<(), String> {
    direct_in(file, args, None, None)
}

/// `admin`: with administrator rights, after the prompt of Windows over this window.
fn direct_in(file: &str, args: &str, dir: Option<&std::path::Path>, admin: Option<isize>) -> Result<(), String> {
    let verb = wide("runas");
    let f = wide(file);
    let a = wide(args);
    let d = dir.map(|d| wide(&d.display().to_string()));
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        hwnd: crate::win::hwnd(admin.unwrap_or(0)),
        lpVerb: if admin.is_some() { PCWSTR(verb.as_ptr()) } else { PCWSTR::null() },
        lpFile: PCWSTR(f.as_ptr()),
        lpParameters: if args.is_empty() { PCWSTR::null() } else { PCWSTR(a.as_ptr()) },
        lpDirectory: d.as_ref().map(|d| PCWSTR(d.as_ptr())).unwrap_or(PCWSTR::null()),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| {
        if e.code() == windows::Win32::Foundation::ERROR_CANCELLED.to_hresult() { DECLINED.to_string() } else { e.to_string() }
    })
}

/// Tessel's own programs ("tessel-files", "tessel-dmenu.exe") by their bare name: the folder of the
/// running exe is usually not in PATH, so they resolve to the file next to it. Anything else is kept.
pub fn resolve_own(file: &str) -> String {
    let lower = file.to_ascii_lowercase();
    if !lower.starts_with("tessel-") || file.contains(['\\', '/', ':']) {
        return file.to_string();
    }
    let name = if lower.ends_with(".exe") { file.to_string() } else { format!("{file}.exe") };
    match std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join(&name))) {
        Some(p) if p.exists() => p.display().to_string(),
        _ => file.to_string(),
    }
}

/// Runs the command in a separate thread (COM STA) without blocking the core.
pub fn spawn(cmd: String, elevated: bool) {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let (file, args) = split_command(&cmd);
        let file = resolve_own(&file);
        if elevated {
            // Never fall back to a direct launch here: it would run the program with the core's admin
            // rights (anyone who can kill Explorer and talk to the pipe would get them). Explorer may
            // be starting (logon) or restarting: wait for its desktop, then try again.
            let mut last = String::new();
            for attempt in 0..40 {
                if attempt > 0 {
                    std::thread::sleep(std::time::Duration::from_millis(500));
                }
                if unsafe { GetShellWindow() }.is_invalid() {
                    last = "Explorer's desktop is not running".into();
                    continue;
                }
                match via_explorer(&file, &args) {
                    Ok(()) => {
                        crate::log::info(format!("launched via Explorer: {cmd}"));
                        return;
                    }
                    Err(e) => last = e.to_string(),
                }
            }
            crate::log::error(format!("not launched (Tessel runs as administrator and starts programs only through Explorer, {last}): {cmd}"));
            return;
        }
        match direct(&file, &args) {
            Ok(()) => crate::log::info(format!("launched: {cmd}")),
            Err(e) => crate::log::error(format!("failed to launch \"{cmd}\": {e}")),
        }
    });
}

/// A bare program name ("wt.exe", "code") resolved through PATH to a full path. Windows would also
/// look in the current or working folder first, so a `wt.exe` planted in the folder being browsed
/// (a downloaded archive, a git clone) would run instead. Errors when only that folder has it.
pub fn resolve_program(file: &str, dir: Option<&std::path::Path>) -> Result<String, String> {
    if file.is_empty() || file.contains(['\\', '/', ':']) {
        return Ok(file.to_string());
    }
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
        .split(';')
        .filter(|e| !e.is_empty())
        .map(|e| e.to_ascii_lowercase())
        .collect();
    let has_ext = std::path::Path::new(file).extension().is_some_and(|e| exts.contains(&format!(".{}", e.to_string_lossy().to_ascii_lowercase())));
    let names: Vec<String> = if has_ext { vec![file.to_string()] } else { exts.iter().map(|e| format!("{file}{e}")).collect() };
    let path = std::env::var_os("PATH").unwrap_or_default();
    for d in std::env::split_paths(&path) {
        // a relative PATH entry ("." or "bin") would mean the current folder again
        if !d.is_absolute() {
            continue;
        }
        for n in &names {
            let p = d.join(n);
            if p.is_file() {
                return Ok(p.display().to_string());
            }
        }
    }
    if let Some(dir) = dir
        && names.iter().any(|n| dir.join(n).exists())
    {
        return Err(format!("{file} is not in PATH and there is one in this folder: not started (give its full path)"));
    }
    // App Paths and other shell lookups (no file of that name here to be confused with)
    Ok(file.to_string())
}

/// Runs a command as the current (non-elevated) user with `dir` as its working folder, without
/// changing this process's current folder. Bare program names are found through PATH only.
pub fn spawn_in(cmd: String, dir: Option<std::path::PathBuf>) -> std::thread::JoinHandle<Result<(), String>> {
    start_in(cmd, dir, None)
}

/// As `spawn_in`, but with administrator rights: Windows asks for them over the window `owner`.
pub fn spawn_admin(cmd: String, dir: Option<std::path::PathBuf>, owner: isize) -> std::thread::JoinHandle<Result<(), String>> {
    start_in(cmd, dir, Some(owner))
}

fn start_in(cmd: String, dir: Option<std::path::PathBuf>, admin: Option<isize>) -> std::thread::JoinHandle<Result<(), String>> {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let (file, args) = split_command(&cmd);
        let file = resolve_program(&resolve_own(&file), dir.as_deref())?;
        match direct_in(&file, &args, dir.as_deref(), admin) {
            Ok(()) => {
                crate::log::info(format!("launched{}: {cmd}", if admin.is_some() { " as administrator" } else { "" }));
                Ok(())
            }
            Err(e) if e == DECLINED => Err(e),
            Err(e) => {
                crate::log::error(format!("failed to launch \"{cmd}\": {e}"));
                Err(e)
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_only_from_path() {
        let dir = std::env::temp_dir().join(format!("tessel-plant-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("tessel-nowhere-xyz.exe"), b"").unwrap();
        // a program only the browsed folder has is refused; one in PATH resolves to its full path
        assert!(resolve_program("tessel-nowhere-xyz.exe", Some(&dir)).is_err());
        assert!(resolve_program("tessel-nowhere-xyz", Some(&dir)).is_err());
        let cmd = resolve_program("cmd", Some(&dir)).unwrap();
        assert!(cmd.to_lowercase().ends_with(r"\cmd.exe"), "{cmd}");
        assert_eq!(resolve_program(r"C:\x\y.exe", Some(&dir)).unwrap(), r"C:\x\y.exe");
        assert_eq!(resolve_program("https://example.com", Some(&dir)).unwrap(), "https://example.com");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn own_programs() {
        assert_eq!(resolve_own("wt.exe"), "wt.exe");
        assert_eq!(resolve_own("C:\\x\\tessel-files.exe"), "C:\\x\\tessel-files.exe");
        // the test exe lives in target\…\deps, where no tessel-files.exe is: the name stays
        assert_eq!(resolve_own("tessel-nonexistent"), "tessel-nonexistent");
    }

    #[test]
    fn split() {
        assert_eq!(split_command("wt.exe"), ("wt.exe".into(), "".into()));
        assert_eq!(split_command("wt.exe -p Yazi"), ("wt.exe".into(), "-p Yazi".into()));
        assert_eq!(
            split_command("\"C:\\Program Files\\App\\a.exe\" --x 1"),
            ("C:\\Program Files\\App\\a.exe".into(), "--x 1".into())
        );
    }
}
