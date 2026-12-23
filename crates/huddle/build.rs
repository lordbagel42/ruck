//! OpenH264 builds without nasm too, but then encodes 3 times slower and says nothing.

fn main() {
    println!("cargo::rerun-if-changed=build.rs");
    let arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let nasm = std::process::Command::new("nasm").arg("-v").output();
    if arch == "x86_64" && nasm.is_err() {
        println!("cargo::error=Install nasm, which the video codec of huddles needs.");
    }
}
