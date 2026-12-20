//! nasm, built from `runtime/vendor/nasm` the way Chromium builds its own:
//! once per set of sources, with the machine's clang, into the cache.
//!
//! The codecs' x86 kernels are written in its syntax, which neither clang's
//! assembler nor GNU as reads, and a machine with nasm installed is the
//! exception. Chromium carries the source for the same reason and builds it as
//! a host tool before anything that needs it.

use std::path::PathBuf;
use std::sync::OnceLock;

use super::objects::{object_cache, object_key};
use super::pack::runtime_dir;
use super::units::{Unit, NASM_UNITS};
use crate::cache::cache_root;
use crate::fail;
use crate::toolchain::Toolchain;

/// The assembler, built on the first call in a process that needs it and
/// answered from the cache on every one after.
pub fn binary() -> PathBuf {
    static NASM: OnceLock<PathBuf> = OnceLock::new();
    NASM.get_or_init(build).clone()
}

/// nasm's translation units with the flags Chromium's `BUILD.gn` gives
/// them, which the container gate builds the same assembler from.
pub fn units() -> Vec<Unit> {
    let dir = runtime_dir().join("vendor/nasm");
    let mut flags: Vec<String> = ["-O2", "-DHAVE_CONFIG_H", "-w"].map(String::from).to_vec();
    for sub in [".", "asm", "disasm", "include", "output", "x86", "zlib"] {
        flags.push(format!("-I{}", dir.join(sub).display()));
    }
    NASM_UNITS.iter().map(|name| Unit::new(&dir.join(name), &format!("vendor/nasm/{name}"), &flags)).collect()
}

fn build() -> PathBuf {
    // The machine's own clang whatever the program is for: nasm runs here,
    // and the target is a flag it is given.
    let tc = Toolchain::select(None);
    let units = units();
    let refs: Vec<&Unit> = units.iter().collect();
    let key = object_key(&refs, "n", env!("FERRITS_VENDOR_KEY"), &tc);
    let home = cache_root()
        .join("tools")
        .join(key.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let exe = home.join("nasm");
    if exe.is_file() {
        return exe;
    }
    let objects = object_cache(key, &refs, &tc);
    let staging = home.with_extension(format!("{}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&staging) {
        fail(&format!("creating {}: {e}", staging.display()));
    }
    let status = tc
        .command(false)
        .args(units.iter().map(|u| objects.join(&u.obj)))
        .arg("-o")
        .arg(staging.join("nasm"))
        .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(_) => fail("clang failed to link nasm"),
        Err(e) => fail(&format!("could not run clang: {e}")),
    }
    let _ = std::fs::create_dir_all(home.parent().unwrap_or(&home));
    // Another build may have won the race with the same bytes.
    if std::fs::rename(&staging, &home).is_err() && !exe.is_file() {
        return staging.join("nasm");
    }
    exe
}
