//! Embeds the Inno Setup installer and brands the setup executable.
//! `packaging/release.ps1` compiles the embedded installer first and names it
//! in `SNAPLAUNCHER_INNER_SETUP`; without it, such as in tests, the setup
//! window still builds and says that it has nothing to install.
use std::{env, path::PathBuf, process::Command};

const INNER: &str = "SNAPLAUNCHER_INNER_SETUP";

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        compile_resources();
    }
    println!("cargo::rerun-if-env-changed={INNER}");
    let copy = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("inner-setup.exe");
    match env::var_os(INNER).filter(|path| !path.is_empty()) {
        Some(path) => {
            println!("cargo::rerun-if-changed={}", PathBuf::from(&path).display());
            std::fs::copy(&path, &copy).expect("could not read the installer to embed");
        }
        None => std::fs::write(&copy, []).unwrap(),
    }
    if env::var("TARGET").unwrap().ends_with("-msvc") {
        // Setup is often run from a downloads folder. Never load a DLL from there.
        println!("cargo::rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
    }
}

/// The SnapLauncher icon, and what Explorer shows about the setup file.
fn compile_resources() {
    let version = env::var("CARGO_PKG_VERSION").unwrap();
    let numbers = version.replace('.', ",");
    let icon = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap())
        .join("../../packaging/SnapLauncher.ico");
    let icon = icon.display().to_string().replace('\\', "/");
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    let script = out.join("setup.rc");
    let text = format!(
        r#"101 ICON "{icon}"
1 VERSIONINFO
FILEVERSION {numbers},0
PRODUCTVERSION {numbers},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904b0"
    BEGIN
      VALUE "CompanyName", "Cog Works"
      VALUE "FileDescription", "SnapLauncher Setup"
      VALUE "FileVersion", "{version}.0"
      VALUE "ProductName", "SnapLauncher"
      VALUE "ProductVersion", "{version}"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#
    );
    std::fs::write(&script, text).unwrap();
    println!("cargo::rerun-if-changed=../../packaging/SnapLauncher.ico");
    let target = env::var("TARGET").unwrap();
    let (mut command, object) = if target.ends_with("-msvc") {
        let object = out.join("setup.res");
        let command =
            find_msvc_tools::find(&target, "rc.exe").unwrap_or_else(|| Command::new("rc.exe"));
        (command, object)
    } else {
        let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap();
        let arch = if arch == "x86" { "i686" } else { &arch };
        let object = out.join("setup.o");
        let mut command = Command::new(format!("{arch}-w64-mingw32-windres"));
        command.args(["-O", "coff", "-o"]).arg(&object).arg(&script);
        (command, object)
    };
    if target.ends_with("-msvc") {
        command.args(["/nologo", "/fo"]).arg(&object).arg(&script);
    }
    let status = command
        .status()
        .expect("could not start the Windows SDK or MinGW resource compiler");
    assert!(
        status.success(),
        "failed to compile the SnapLauncher setup resources"
    );
    println!("cargo::rustc-link-arg-bins={}", object.display());
}
