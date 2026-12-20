//! Writes the registries that make a surface one file.
//!
//! A surface is a file under `src/api/`, its helpers a file under `src/rt/`,
//! and its control-flow lowerings a file under `src/build/lower/`; each
//! directory used to need the file *and* a `mod` line *and* a line in a table,
//! and a file added without its lines was a surface that silently was not
//! there. `registry` reads the directory and writes the lines, so the file is
//! the whole of the change.

fn main() {
    registry("src/api", "api_registry.rs", Some("Member"));
    registry("src/rt", "rt_registry.rs", Some("Rt"));
    registry("src/build/lower", "lower_registry.rs", None);
}

/// The `mod` line for every file under `dir`, and where `table` names an
/// element type, a `TABLES` of every file's `MEMBERS`.
fn registry(dir: &str, file: &str, table: Option<&str>) {
    use std::fmt::Write as _;
    let root = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let dir_abs = root.join(dir);
    println!("cargo:rerun-if-changed={dir}");
    let mut out = String::from("// Written by build.rs from the directory listing; not a file to edit.\n");
    let mut tables: Vec<String> = Vec::new();
    let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(&dir_abs)
        .unwrap_or_else(|e| panic!("reading {}: {e}", dir_abs.display()))
        .flatten()
        .map(|e| e.path())
        .collect();
    entries.sort();
    for p in entries {
        let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
        if p.is_dir() {
            let modrs = p.join("mod.rs");
            if !modrs.is_file() {
                continue;
            }
            println!("cargo:rerun-if-changed={}", modrs.display());
            let _ = writeln!(out, "#[path = {:?}]\npub mod {name};", modrs.display().to_string());
            let mut inner: Vec<std::path::PathBuf> =
                std::fs::read_dir(&p).expect("a directory").flatten().map(|e| e.path()).collect();
            inner.sort();
            for f in inner {
                let sub = f.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
                if f.extension().and_then(|e| e.to_str()) != Some("rs") || sub == "mod" {
                    continue;
                }
                println!("cargo:rerun-if-changed={}", f.display());
                if declares_table(&f) {
                    tables.push(format!("{name}::{sub}::MEMBERS"));
                }
            }
            continue;
        }
        if p.extension().and_then(|e| e.to_str()) != Some("rs") || name == "mod" {
            continue;
        }
        println!("cargo:rerun-if-changed={}", p.display());
        let _ = writeln!(out, "#[path = {:?}]\npub mod {name};", p.display().to_string());
        if declares_table(&p) {
            tables.push(format!("{name}::MEMBERS"));
        }
    }
    if let Some(ty) = table {
        let _ = writeln!(out, "\n/// One table per surface, read off the directory.\nstatic TABLES: &[&[{ty}]] = &[");
        for t in &tables {
            let _ = writeln!(out, "    {t},");
        }
        out.push_str("];\n");
    }
    let path = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join(file);
    std::fs::write(&path, out).unwrap_or_else(|e| panic!("writing {}: {e}", path.display()));
}

/// Whether a file declares a `MEMBERS` table, by the two spellings one has:
/// the `members!` macro, or the static written out.
fn declares_table(path: &std::path::Path) -> bool {
    let text = std::fs::read_to_string(path).unwrap_or_default();
    text.lines().any(|l| l.starts_with("members! {") || l.contains("static MEMBERS:"))
}
