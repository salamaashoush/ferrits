//! Packs `runtime/` and `lib/` into the compiler binary.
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
//! answer `-O0`, `--sanitize`, `--no-lto` and `--fips-module` too. With the
//! object cache on disk the compile is paid once per machine rather than once
//! per session, which is what makes the slower shape the better one.
use std::io::Write;

fn main() {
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
        matches!(ext, "c" | "h" | "cc" | "cpp" | "S" | "inc" | "dat")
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
        f.extension().and_then(|e| e.to_str()) == Some("ts")
            || f.file_name().and_then(|n| n.to_str()) == Some("package.json")
    });
    lib_files.sort();

    // Name, then bytes, repeated. A tar reader is a dependency and a format
    // with permissions, owners and timestamps in it, none of which survive
    // being written back out anyway.
    let mut raw: Vec<u8> = Vec::new();
    let named = files
        .iter()
        .map(|f| (f, f.strip_prefix(root).expect("under runtime/").to_path_buf()))
        // Under `lib/` in the unpacked tree, which is where the loader looks:
        // the name keeps the directory rather than being made relative to it.
        .chain(lib_files.iter().map(|f| (f, f.strip_prefix("../..").expect("under the workspace").to_path_buf())));
    for (f, rel) in named {
        let rel = rel.to_string_lossy().into_owned();
        let data = std::fs::read(f).unwrap_or_else(|e| panic!("reading {}: {e}", f.display()));
        raw.extend_from_slice(&u32::try_from(rel.len()).expect("path length").to_le_bytes());
        raw.extend_from_slice(rel.as_bytes());
        raw.extend_from_slice(&u32::try_from(data.len()).expect("file length").to_le_bytes());
        raw.extend_from_slice(&data);
    }

    let packed = miniz_oxide::deflate::compress_to_vec(&raw, 9);
    let out = std::path::Path::new(&std::env::var("OUT_DIR").expect("OUT_DIR")).join("runtime.pack");
    let mut f = std::fs::File::create(&out).expect("creating the pack");
    f.write_all(&packed).expect("writing the pack");

    // The uncompressed length, so the extractor allocates once rather than
    // growing, and a content key so a new compiler extracts beside the old one
    // rather than over it.
    println!("cargo:rustc-env=TSLLVM_PACK_RAW_LEN={}", raw.len());
    println!("cargo:rustc-env=TSLLVM_PACK_KEY={:016x}", key(&packed));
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
