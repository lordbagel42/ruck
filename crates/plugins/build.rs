//! Compiles the `taut` module, so that the start of the app does not have to.

use std::path::Path;
use std::{env, fs};

fn main() {
    println!("cargo:rerun-if-changed=src/api.js");
    let source = fs::read_to_string("src/api.js").expect("api.js can be read");
    let code = rune_psychoscript::psychoscript::Runtime::make()
        .compile_module(&source, "taut.js")
        .unwrap_or_else(|error| panic!("taut.js: {}", error.message));
    let out = env::var_os("OUT_DIR").expect("cargo names a folder");
    fs::write(Path::new(&out).join("taut.psbc"), code.to_bytes())
        .expect("the build folder can be written");
}
