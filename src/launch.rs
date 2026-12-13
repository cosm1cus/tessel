//! Launching apps. If the core runs as administrator, apps must still start
//! WITHOUT elevation — so we ask Explorer to launch them on its behalf
//! (IShellDispatch2::ShellExecute via the desktop window, Raymond Chen's technique).

use std::mem::ManuallyDrop;

use windows::Win32::System::Com::*;
use windows::Win32::System::Variant::*;
use windows::Win32::UI::Shell::*;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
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

fn direct(file: &str, args: &str) -> Result<(), String> {
    let f = wide(file);
    let a = wide(args);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpFile: PCWSTR(f.as_ptr()),
        lpParameters: if args.is_empty() { PCWSTR::null() } else { PCWSTR(a.as_ptr()) },
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    unsafe { ShellExecuteExW(&mut info) }.map_err(|e| e.to_string())
}

/// Runs the command in a separate thread (COM STA) without blocking the core.
pub fn spawn(cmd: String, elevated: bool) {
    std::thread::spawn(move || {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        }
        let (file, args) = split_command(&cmd);
        if elevated {
            match via_explorer(&file, &args) {
                Ok(()) => {
                    crate::log::info(format!("launched via Explorer: {cmd}"));
                    return;
                }
                Err(e) => crate::log::warn(format!("launch via Explorer failed ({e}), launching directly: {cmd}")),
            }
        }
        match direct(&file, &args) {
            Ok(()) => crate::log::info(format!("launched: {cmd}")),
            Err(e) => crate::log::error(format!("failed to launch \"{cmd}\": {e}")),
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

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
