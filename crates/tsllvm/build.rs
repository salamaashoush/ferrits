//! Packs `runtime/` and `lib/` into the compiler binary, and writes the
//! registries that make a surface one file.
//!
//! Without this the compiler is not something you can hand anybody: it reaches
//! for `CARGO_MANIFEST_DIR/runtime` at every compile, which is an absolute
//! path into the tree it was built from and exists on no other machine. What
//! it needs there is 18 MB across 764 files, most of it a vendored TLS stack.
//!
//! The shape is the sources rather than a prebuilt archive, and both were
//! measured. The archive is smaller compressed (2,119,495 bytes against
//! 3,302,014) and needs no compiling at all, but it is LTO bitcode, so it is
//! tied to the clang that produced it and answers only the flags it was built
//! with. The sources are compiled by whatever clang is on the machine and
//! answer `-O0`, `--sanitize`, `--lto off` and `--fips-module` too. With the
//! object cache on disk the compile is paid once per machine rather than once
//! per session, which is what makes the slower shape the better one.
//!
//! The registries are the other half. A surface is a file under `src/api/`,
//! its helpers a file under `src/rt/`, and its control-flow lowerings a file
//! under `src/build/lower/`; each directory used to need the file *and* a
//! `mod` line *and* a line in a table, and a file added without its lines
//! was a surface that silently was not there. `registry` reads the
//! directory and writes the lines, so the file is the whole of the change.
use std::io::Write;

#[path = "src/runtime/content_key.rs"]
mod content_key;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(tsllvm_has_llvm)");
    if std::env::var_os("DEP_TSLLVM_LLVM_HAS_LLVM").is_some() {
        println!("cargo:rustc-cfg=tsllvm_has_llvm");
    }
    registry("src/api", "api_registry.rs", Some("Member"));
    registry("src/rt", "rt_registry.rs", Some("Rt"));
    registry("src/build/lower", "lower_registry.rs", None);
    // Two directories up: the runtime and the libraries belong to the
    // workspace, not to this crate, since the gate's C tests and the
    // benchmarks read them too.
    println!("cargo:rerun-if-changed=../../runtime");
    println!("cargo:rerun-if-changed=../../lib");
    let root = std::path::Path::new("../../runtime");
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    collect(root, &mut files);
    // Only what compiling a program reaches for. `tests/` and `probes/` are
    // this project's own gates, they run from the source tree, and a compiler
    // has no business carrying shell scripts and a Dockerfile inside it.
    // `gen/sources.json` is BoringSSL's manifest, which is how the unit list is
    // regenerated and not something a build reads.
    files.retain(|f| {
        let rel = f.strip_prefix(root).unwrap_or(f);
        let top = rel.components().next().map(|c| c.as_os_str().to_string_lossy().into_owned());
        if matches!(top.as_deref(), Some("tests") | Some("probes")) {
            return false;
        }
        let ext = f.extension().and_then(|e| e.to_str()).unwrap_or("");
        let name = f.file_name().and_then(|e| e.to_str()).unwrap_or("");
        // The licences travel with it: what this binary emits is linked
        // against them, so their notices belong wherever it goes.
        // `dat` is ICU's data package, which is not a source and travels for
        // the same reason they do: `Intl` is ICU4C, the library reads its
        // locale data from `icudt78l.dat` and nothing else, and a compiler
        // that carried the code without it would answer every format with
        // `U_MISSING_RESOURCE_ERROR`. One little-endian package serves every
        // LE target, so unlike an object it is packed once rather than per
        // target.
        // `js` and `html` are the browser target's host, written beside a
        // module rather than compiled: the page is the runtime there.
        // `flac` is data a unit `#embed`s, the HRTF database Web Audio's
        // panner is built from, which travels as the file it is.
        // `asm` is nasm's syntax, which the codecs' x86 kernels are written
        // in and which the nasm built from `vendor/nasm` assembles.
        matches!(ext, "c" | "h" | "cc" | "cpp" | "S" | "inc" | "dat" | "js" | "html" | "flac" | "asm")
            || name.starts_with("LICENSE")
            || name == "NOTICE"
    });
    files.sort();

    // `lib/` is TypeScript rather than C, and travels the same way for the same
    // reason: a program that imports `tsllvm:tui/widgets` needs the source, and
    // reaching for `CARGO_MANIFEST_DIR/lib` is a path that exists on no other
    // machine. It is compiled with the program that imports it, which is the
    // whole point of writing the widget layer in TypeScript, so what ships is
    // the source and not an object.
    let lib = std::path::Path::new("../../lib");
    let mut lib_files: Vec<std::path::PathBuf> = Vec::new();
    collect(lib, &mut lib_files);
    // The sources, and each package's manifest: `exports` there is what the
    // compiler resolves a library specifier through.
    lib_files.retain(|f| {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
        f.extension().and_then(|e| e.to_str()) == Some("ts")
            || name == "package.json" || name == "NOTICE" || name.starts_with("LICENSE")
    });
    lib_files.sort();

    // Name, then bytes, repeated. A tar reader is a dependency and a format
    // with permissions, owners and timestamps in it, none of which survive
    // being written back out anyway.
    let mut raw: Vec<u8> = Vec::new();
    let mut content_keys = content_key::ContentKeys::default();
    let named = files
        .iter()
        .map(|f| (f, f.strip_prefix(root).expect("under runtime/").to_path_buf()))
        // Under `lib/` in the unpacked tree, which is where the loader looks:
        // the name keeps the directory rather than being made relative to it.
        .chain(lib_files.iter().map(|f| (f, f.strip_prefix("../..").expect("under the workspace").to_path_buf())));
    for (f, rel) in named {
        let rel = rel.to_string_lossy().into_owned();
        let data = std::fs::read(f).unwrap_or_else(|e| panic!("reading {}: {e}", f.display()));
        if f.starts_with(root) {
            content_keys.add_runtime_source(std::path::Path::new(&rel), &data);
        }
        raw.extend_from_slice(&u32::try_from(rel.len()).expect("path length").to_le_bytes());
        raw.extend_from_slice(rel.as_bytes());
        raw.extend_from_slice(&u32::try_from(data.len()).expect("file length").to_le_bytes());
        raw.extend_from_slice(&data);
    }

    println!("cargo:rerun-if-env-changed=TSLLVM_PACK_RUNTIME");
    let pack_runtime = std::env::var("TSLLVM_PACK_RUNTIME").map(|v| v != "0").unwrap_or(true);
    let pack_key = key(&raw);
    let packed = if pack_runtime {
        miniz_oxide::deflate::compress_to_vec(&raw, 9)
    } else {
        Vec::new()
    };
    let out = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("runtime.pack");
    let mut f = std::fs::File::create(&out).expect("creating the pack");
    f.write_all(&packed).expect("writing the pack");

    // The uncompressed length, so the extractor allocates once rather than
    // growing, and a content key so a new compiler extracts beside the old one
    // rather than over it.
    let (native_key, vendor_key) = content_keys.finish();
    println!("cargo:rustc-env=TSLLVM_NATIVE_KEY={native_key:016x}");
    println!("cargo:rustc-env=TSLLVM_VENDOR_KEY={vendor_key:016x}");
    println!("cargo:rustc-env=TSLLVM_PACK_RAW_LEN={}", raw.len());
    println!("cargo:rustc-env=TSLLVM_PACK_KEY={pack_key:016x}");
}

/// The `mod` line for every file under `dir`, and where `table` names an
/// element type, a `TABLES` of every file's `MEMBERS`.
///
/// A file is a module and a directory with a `mod.rs` is one too, its own
/// files reached through it: `raylib/core.rs` is `raylib::core::MEMBERS`. A file
/// declares a table by writing `members!` or `static MEMBERS`, which is read
/// off the text rather than assumed, because `record.rs` and `libs.rs` are
/// surfaces' helpers with no table of their own. Absolute paths, because a
/// `mod` inside an `include!` resolves against the generated file's
/// directory rather than the including module's.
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

fn key(bytes: &[u8]) -> u64 {
    // FNV-1a, because this needs a name and not a guarantee.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100_0000_01b3);
    }
    h
}

fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else if p.is_file() {
            out.push(p);
        }
    }
}
