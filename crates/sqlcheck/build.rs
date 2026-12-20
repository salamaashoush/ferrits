//! The same sqlite a program links, compiled into the compiler.
//!
//! It has to be the same one: an answer from a different build is not an
//! answer about the program that will run, which is the objection to
//! `libsqlite3-sys` with `bundled` before any other. So this compiles
//! `runtime/vendor/sqlite/sqlite3.c` with `sqlite_defines.rs`, which is the
//! list `src/main.rs` compiles the program's copy with.
//!
//! Measured on this machine: that translation unit is 269,668 lines of sqlite
//! 3.53.4 and takes 14.0 seconds to compile at `-O2`, so the object is kept
//! and reused. Cargo reruns this build script when anything under `runtime`
//! changes, and nearly all of those changes are not sqlite's; without the
//! check below, editing `runtime/sqlite.c` would pay the fourteen seconds
//! again.
use std::process::Command;

const DEFINES: &[&str] = &include!("../../sqlite_defines.rs");

fn main() {
    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    let out = std::path::Path::new(&out);
    let sqlite = std::path::Path::new("../../runtime/vendor/sqlite");

    println!("cargo:rerun-if-changed=sqlcheck.c");
    println!("cargo:rerun-if-changed=../../sqlite_defines.rs");
    println!("cargo:rerun-if-changed=../../runtime/vendor/sqlite/sqlite3.c");
    println!("cargo:rerun-if-changed=../../runtime/vendor/sqlite/sqlite3.h");
    println!("cargo:rerun-if-env-changed=FERRITS_CLANG");

    let cc = std::env::var("FERRITS_CLANG").unwrap_or_else(|_| "clang".into());
    let amalgamation = out.join("sqlite3.o");
    if newer(&sqlite.join("sqlite3.c"), &amalgamation)
        || newer(std::path::Path::new("../../sqlite_defines.rs"), &amalgamation)
    {
        // `-w` for the reason `src/main.rs` compiles it that way: this
        // project's warning set is not something somebody else's parser
        // generator was written against.
        compile(&cc, &sqlite.join("sqlite3.c"), &amalgamation, sqlite, &["-w"]);
    }
    let shim = out.join("sqlcheck.o");
    compile(&cc, std::path::Path::new("sqlcheck.c"), &shim, sqlite, &[]);

    let lib = out.join("libtsisqlcheck.a");
    let _ = std::fs::remove_file(&lib);
    let ar = std::env::var("AR").unwrap_or_else(|_| "ar".into());
    let ok = Command::new(&ar)
        .arg("crs")
        .arg(&lib)
        .arg(&amalgamation)
        .arg(&shim)
        .status()
        .unwrap_or_else(|e| panic!("running {ar}: {e}"));
    assert!(ok.success(), "{ar} failed on the sqlite objects");

    println!("cargo:rustc-link-search=native={}", out.display());
    println!("cargo:rustc-link-lib=static=tsisqlcheck");
    // What sqlite asks of the platform. `pthread` is `SQLITE_THREADSAFE=2`'s.
    for l in ["m", "dl", "pthread"] {
        println!("cargo:rustc-link-lib=dylib={l}");
    }
}

fn compile(cc: &str, src: &std::path::Path, obj: &std::path::Path, include: &std::path::Path, extra: &[&str]) {
    let mut cmd = Command::new(cc);
    cmd.args(["-O2", "-fPIC", "-c"])
        .arg("-I")
        .arg(include)
        .args(DEFINES)
        .args(extra)
        .arg(src)
        .arg("-o")
        .arg(obj);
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
