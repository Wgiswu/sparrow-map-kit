use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let sources_dir = manifest_dir.join("../../sources");
    println!("cargo:rerun-if-changed={}", sources_dir.display());

    let mut entries: Vec<(String, String)> = Vec::new();
    if let Ok(read_dir) = fs::read_dir(&sources_dir) {
        for entry in read_dir.flatten() {
            let path = entry.path();
            if path.extension().and_then(|s| s.to_str()) == Some("toml")
                && let Some(name) = path.file_name().and_then(|s| s.to_str()).map(str::to_owned)
            {
                let abs = fs::canonicalize(&path).unwrap_or(path);
                let escaped = abs.to_string_lossy().replace('\\', "/");
                entries.push((name, escaped));
            }
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));

    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR"));
    let mut code = String::from("pub static BUILTIN: &[(&str, &str)] = &[\n");
    for (name, path) in entries {
        let _ = writeln!(code, "    ({name:?}, include_str!({path:?})),");
    }
    code.push_str("];\n");

    fs::write(out_dir.join("builtin_sources.rs"), code).expect("write builtin_sources.rs");
}
