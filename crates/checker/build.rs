//! The default library is part of the checker: every `lib.*.d.ts` under
//! `libs/` is compiled in, named the way a `/// <reference lib="..." />`
//! names it.

use std::fmt::Write as _;

fn main() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("libs");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("libs/ is part of the crate")
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().to_string())
        .filter(|n| n.starts_with("lib.") && n.ends_with(".d.ts"))
        .collect();
    names.sort();
    let mut out = String::from("pub static LIBS: &[(&str, &str)] = &[\n");
    for n in names {
        // `lib.d.ts` is the ES5 default with the DOM, named `lib` here.
        let short = if n == "lib.d.ts" { "lib" } else { n.trim_start_matches("lib.").trim_end_matches(".d.ts") };
        writeln!(out, "    ({short:?}, include_str!({:?})),", dir.join(&n).display().to_string()).expect("writing to a string");
    }
    out.push_str("];\n");
    // The declarations of node's own modules and globals, `@types/node` and
    // the `undici-types` it imports, each by its path under `types/`.
    let types = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("types");
    println!("cargo:rerun-if-changed={}", types.display());
    let mut files = Vec::new();
    collect(&types, &types, &mut files);
    files.sort();
    out.push_str("pub static TYPES: &[(&str, &str)] = &[\n");
    for (rel, abs) in files {
        writeln!(out, "    ({rel:?}, include_str!({abs:?})),").expect("writing to a string");
    }
    out.push_str("];\n");
    let dest = std::path::Path::new(&std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("libs.rs");
    std::fs::write(dest, out).expect("OUT_DIR is writable");
}

fn collect(root: &std::path::Path, dir: &std::path::Path, out: &mut Vec<(String, String)>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.filter_map(|e| e.ok()) {
        let p = e.path();
        if p.is_dir() {
            collect(root, &p, out);
        } else if p.to_string_lossy().ends_with(".d.ts") {
            let rel = p.strip_prefix(root).expect("under the root").to_string_lossy().to_string();
            out.push((rel, p.display().to_string()));
        }
    }
}
