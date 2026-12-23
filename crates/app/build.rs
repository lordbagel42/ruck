//! Compiles the bundled plugins, so that the start of the app does not have to.

use std::path::{Path, PathBuf};
use std::{env, fs};

fn main() {
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins");
    println!("cargo:rerun-if-changed={}", folder.display());
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("cargo names a folder"));
    let mut files: Vec<PathBuf> = fs::read_dir(&folder)
        .expect("the folder can be read")
        .map(|entry| entry.expect("the folder can be read").path())
        .filter(|path| path.extension().is_some_and(|end| end == "tsx"))
        .collect();
    files.sort();
    let mut list = String::from("&[\n");
    for path in files {
        let id = path.file_stem().unwrap_or_default().to_string_lossy();
        let source = fs::read_to_string(&path).expect("the plugin can be read");
        let code = rune_psychoscript::precompile_module("init.tsx", &source);
        let code = code.unwrap_or_else(|error| panic!("{id}: {error}"));
        let code_path = out.join(format!("{id}.psbc"));
        fs::write(&code_path, code).expect("the build folder can be written");
        list += &format!(
            "Bundled {{ id: {id:?}, source: include_str!({path:?}), code: include_bytes!({code_path:?}) }},\n"
        );
    }
    fs::write(out.join("plugins.rs"), list + "]").expect("the build folder can be written");
}
