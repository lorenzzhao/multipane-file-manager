//! Windows only: puts the icon and the manifest (`windows/mpfm.rc`) into mpfm.exe with `windres`
//! (part of MinGW binutils, installed with the MSYS2 toolchain). Does nothing on other systems.

use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=windows");
    println!("cargo:rerun-if-changed=build.rs");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("gnu") {
        println!("cargo:warning=icon and manifest are only embedded for the GNU toolchain");
        return;
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("mpfm_resources.o");
    let status = Command::new("windres")
        .current_dir("windows")
        .args(["--input", "mpfm.rc", "--output-format", "coff", "--output"])
        .arg(&out)
        .status();
    match status {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", out.display()),
        Ok(s) => panic!("windres failed ({s}): cannot embed the program icon and manifest"),
        Err(e) => panic!("cannot run windres ({e}): install the MinGW toolchain (mingw-w64-ucrt-x86_64-toolchain)"),
    }
}
