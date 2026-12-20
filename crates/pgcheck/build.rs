//! postgres's own parser, compiled into the compiler.
//!
//! It has to be postgres's own for the reason `sqlcheck` links the same sqlite
//! a program links: an answer from a different parser is not an answer about
//! the server the program will talk to. `libpg_query` is that parser extracted
//! and is vendorable in the way libpq is not, having no `configure` step and a
//! `pg_config.h` checked in.
//!
//! Measured on this machine: 56 translation units, 102,031 lines of C and
//! 94,682 of headers, 6 seconds at `-O2` serially and 1 with eight jobs, where
//! sqlite's one amalgamation is 14. The objects are kept in `OUT_DIR` and
//! reused, so a change to anything else does not pay it again.
//!
//! **It is under `crates/pgcheck/` and not `runtime/vendor/`, and that is not
//! tidiness.** `build.rs` packs every `.c` and `.h` under `runtime/` into the
//! compiler binary, because that is what a program links; this is what the
//! *compiler* links, and 9.5 MB of postgres headers inside every binary and
//! every unpacked runtime would be nine megabytes nothing reads.
use std::process::Command;

/// The units, listed rather than globbed. `src/include` holds `.c` files too
/// and none of them is a translation unit: they are the generated tables
/// `pg_query_outfuncs_json.c` includes into itself, and compiling one on its
/// own is a screenful of errors about a function that has no body yet.
fn units(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = vec![
        root.join("src/pg_query.c"),
        root.join("src/pg_query_parse.c"),
        root.join("src/pg_query_outfuncs_json.c"),
    ];
    let mut postgres: Vec<std::path::PathBuf> = std::fs::read_dir(root.join("src/postgres"))
        .expect("libpg_query's postgres sources")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("c"))
        .collect();
    postgres.sort();
    out.extend(postgres);
    out
}

fn main() {
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    let out = std::path::Path::new(&out);
    let root = std::path::Path::new("vendor/libpg_query");

    println!("cargo:rerun-if-changed=pgcheck.c");
    println!("cargo:rerun-if-changed=vendor/libpg_query");
    println!("cargo:rerun-if-env-changed=FERRITS_CLANG");

    let cc = std::env::var("FERRITS_CLANG").unwrap_or_else(|_| "clang".into());
    let includes = [
        root.to_path_buf(),
        root.join("src/include"),
        root.join("src/postgres/include"),
    ];

    let mut objects = Vec::new();
    for src in units(root) {
        let name = src.file_stem().and_then(|s| s.to_str()).expect("a unit name");
        let obj = out.join(format!("pgq_{name}.o"));
        if newer(&src, &obj) {
            // `-w` for the reason `src/main.rs` compiles sqlite that way: this
            // project's warning set is not something postgres was written
            // against. `-fwrapv` and `-fno-strict-aliasing` are postgres's own
            // and it does not build correctly without them.
            compile(&cc, &src, &obj, &includes, &["-w", "-fwrapv", "-fno-strict-aliasing"]);
        }
        objects.push(obj);
    }
    let shim = out.join("pgcheck.o");
    compile(&cc, std::path::Path::new("pgcheck.c"), &shim, &includes, &[]);
    objects.push(shim);

    let lib = out.join("libtsipgcheck.a");
    let _ = std::fs::remove_file(&lib);
    let ar = std::env::var("AR").unwrap_or_else(|_| "ar".into());
    let ok = Command::new(&ar)
        .arg("crs")
        .arg(&lib)
        .args(&objects)
        .status()
        .unwrap_or_else(|e| panic!("running {ar}: {e}"));
    assert!(ok.success(), "{ar} failed on the libpg_query objects");

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=tsipgcheck");
    println!("cargo:rustc-link-lib=dylib=m");
}

fn compile(
    cc: &str,
    src: &std::path::Path,
    obj: &std::path::Path,
    includes: &[std::path::PathBuf],
    extra: &[&str],
) {
    let mut cmd = Command::new(cc);
    cmd.args(["-O2", "-g0", "-fPIC", "-c"]);
    for i in includes {
        cmd.arg("-I").arg(i);
    }
    cmd.args(extra).arg(src).arg("-o").arg(obj);
    let status = cmd.status().unwrap_or_else(|e| panic!("running {cc}: {e}"));
    assert!(status.success(), "{cc} failed on {}", src.display());
}

/// Whether the source is newer than the object, which is also true where the
/// object is not there at all.
fn newer(src: &std::path::Path, obj: &std::path::Path) -> bool {
    let Ok(o) = std::fs::metadata(obj).and_then(|m| m.modified()) else { return true };
    let Ok(s) = std::fs::metadata(src).and_then(|m| m.modified()) else { return true };
    s > o
}
