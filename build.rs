//! Windows resources for the exes: the icon (assets/icons) and the version information Explorer shows.
//! Compiled with rc.exe of the Windows SDK; without the SDK the build goes on without them.

use std::path::{Path, PathBuf};
use std::process::Command;

const TOOLS: &[&str] = &["tessel", "tessel-guard", "tessel-shell", "tessel-dmenu", "tessel-e2e", "tessel-msg"];

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/icons");
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }
    let Some(rc) = find_rc() else {
        println!("cargo:warning=rc.exe (Windows SDK) not found: the exes are built without an icon");
        return;
    };
    let out = PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap());
    let icons = root.join("assets").join("icons");
    for (name, icon, what, bins) in [
        ("tessel", "tessel.ico", "Tessel tiling shell", TOOLS),
        ("files", "files.ico", "Tessel file manager", &["tessel-files"][..]),
    ] {
        let rc_file = out.join(format!("{name}.rc"));
        let res = out.join(format!("{name}.res"));
        std::fs::write(&rc_file, script(&icons.join(icon), what)).unwrap();
        let ok = Command::new(&rc).args(["/nologo", "/fo"]).arg(&res).arg(&rc_file).status().is_ok_and(|s| s.success());
        if !ok {
            println!("cargo:warning=rc.exe failed on {}: the exes are built without an icon", rc_file.display());
            return;
        }
        for b in bins {
            println!("cargo:rustc-link-arg-bin={b}={}", res.display());
        }
    }
}

fn script(icon: &Path, what: &str) -> String {
    let v = env!("CARGO_PKG_VERSION");
    let mut n: Vec<u32> = v.split('.').map(|p| p.parse().unwrap_or(0)).collect();
    n.resize(4, 0);
    let nums = n.iter().map(u32::to_string).collect::<Vec<_>>().join(",");
    let icon = icon.display().to_string().replace('\\', "\\\\");
    format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {nums}
PRODUCTVERSION {nums}
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "Tessel"
      VALUE "FileDescription", "{what}"
      VALUE "FileVersion", "{v}"
      VALUE "ProductName", "Tessel"
      VALUE "ProductVersion", "{v}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    )
}

/// rc.exe: in PATH (a developer prompt), else the newest Windows 10/11 SDK.
fn find_rc() -> Option<PathBuf> {
    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some("rc.exe".into());
    }
    let kits = PathBuf::from(std::env::var_os("ProgramFiles(x86)")?).join("Windows Kits").join("10").join("bin");
    let mut vers: Vec<PathBuf> = std::fs::read_dir(&kits).ok()?.flatten().map(|e| e.path()).filter(|p| p.join("x64").join("rc.exe").exists()).collect();
    vers.sort();
    vers.pop().map(|p| p.join("x64").join("rc.exe"))
}
