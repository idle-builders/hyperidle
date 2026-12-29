//! On Linux the system's ICU puts its major version in every symbol name (`ucol_open_76`), so
//! `sort` is told which ICU this build links against.
use std::{env, process::Command};

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    if !cfg!(feature = "sort") || env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("linux") {
        return;
    }
    println!("cargo::rerun-if-env-changed=PKG_CONFIG_PATH");
    println!("cargo::rerun-if-env-changed=PKG_CONFIG_LIBDIR");
    let query = |arg: &str| {
        Command::new("pkg-config")
            .args([arg, "icu-i18n"])
            .output()
            .ok()
            .filter(|out| out.status.success())
            .and_then(|out| String::from_utf8(out.stdout).ok())
            .expect("ICU not found: install libicu-dev and pkg-config")
    };
    let dir = query("--variable=pcfiledir");
    println!("cargo::rerun-if-changed={}/icu-i18n.pc", dir.trim());
    let version = query("--modversion");
    let major = version.trim().split('.').next().unwrap_or_default();
    println!("cargo::rustc-env=ICU_MAJOR={major}");
}
