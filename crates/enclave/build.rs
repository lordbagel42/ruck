//! Compiles the Swift part. It needs what a Rust build on a Mac needs anyway: Apple's tools.

use std::path::Path;
use std::process::Command;

fn main() {
    println!("cargo::rerun-if-changed=src/enclave.swift");
    println!("cargo::rerun-if-changed=build.rs");
    println!("cargo::rerun-if-env-changed=MACOSX_DEPLOYMENT_TARGET");
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") != "macos" {
        return;
    }
    let arch = match var("CARGO_CFG_TARGET_ARCH").as_str() {
        "aarch64" => "arm64".to_owned(),
        other => other.to_owned(),
    };
    let oldest = std::env::var("MACOSX_DEPLOYMENT_TARGET").unwrap_or_else(|_| "13.0".to_owned());
    let out = var("OUT_DIR");
    let done = Command::new("xcrun")
        .args([
            "swiftc",
            "-O",
            "-parse-as-library",
            "-emit-library",
            "-static",
        ])
        .args(["-module-name", "enclave", "src/enclave.swift"])
        .args(["-target", &format!("{arch}-apple-macos{oldest}")])
        .arg("-o")
        .arg(Path::new(&out).join("libenclave.a"))
        .status();
    if !done.is_ok_and(|status| status.success()) {
        println!("cargo::error=swiftc failed. Install Apple's command line tools.");
        return;
    }
    println!("cargo::rustc-link-search=native={out}");
    println!("cargo::rustc-link-lib=static=enclave");
    println!("cargo::rustc-link-lib=framework=CryptoKit");
    // Swift itself is a part of macOS. The linker needs the lists of what is in it.
    let path = |words: &[&str]| {
        let out = Command::new("xcrun").args(words).output().ok()?;
        Some(String::from_utf8(out.stdout).ok()?.trim().to_owned())
    };
    if let Some(sdk) = path(&["--show-sdk-path"]) {
        println!("cargo::rustc-link-search=native={sdk}/usr/lib/swift");
    }
    if let Some(swiftc) = path(&["--find", "swiftc"])
        && let Some(tools) = Path::new(&swiftc).ancestors().nth(2)
    {
        let tools = tools.join("lib/swift/macosx");
        println!("cargo::rustc-link-search=native={}", tools.display());
    }
}
