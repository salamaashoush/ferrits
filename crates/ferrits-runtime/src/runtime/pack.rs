//! `runtime/`, packed into this binary by `build.rs` and unpacked once per
//! pack key into the cache, which is where every build reads it from.

use std::path::{Path, PathBuf};

use super::units::{
    BORINGSSL_ASM, BORINGSSL_UNITS, ICU_UNITS, RUNTIME_UNITS, VENDOR_CXX_UNITS, VENDOR_UNITS,
};
use crate::cache::{
    bound_count, cache_root, lock_steal, sweep_stale, touch, Heartbeat, ARCHIVE_STALE, RUNTIME_TREES,
};
use crate::fail;

/// `runtime/`, packed by `build.rs` and carried inside this binary.
static RUNTIME_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/runtime.pack"));

/// Content hash of the packed runtime sources.
///
/// Exposed as a function (not a `pub const`) so editing `runtime/*.c` does not
/// change `ferrits-runtime`'s `.rmeta` fingerprint or force downstream compiler
/// crates to recompile.
pub fn pack_key() -> &'static str {
    env!("FERRITS_PACK_KEY")
}

/// Where the runtime's sources are, which is wherever this binary put them.
///
/// Always the unpacked copy, never the tree beside the source. That is one
/// code path rather than two, so what a shipped binary does is what every gate
/// here exercises; and it is not stale, because `build.rs` reruns on any
/// change under `runtime/` and a changed pack unpacks under a new key.
pub fn runtime_dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(src) = super::sysroot::find_src_dir() {
            return src;
        }
        let dir = cache_root().join("runtime").join(env!("FERRITS_PACK_KEY"));
        // A marker written last, so a half-written directory is never mistaken for
        // a finished one.
        let done = dir.join(".unpacked");
        if done.is_file() {
            touch(&dir);
            return dir;
        }
        if RUNTIME_PACK.is_empty() {
            fail(
                "this ferrits binary was built for an external sysroot (FERRITS_PACK_RUNTIME=0) \
                 and no matching `<sysroot>/src` directory was found; set `FERRITS_SYSROOT`",
            );
        }
        unpack_runtime(&dir, &done)
    })
    .clone()
}

fn unpack_runtime(dir: &Path, done: &Path) -> PathBuf {
    // The same lock the object cache takes, for the same reason: the gates run
    // many builds at once and the first one on a new machine would otherwise
    // have all of them writing the same 764 files over each other.
    let lock = dir.with_extension("lock");
    let _ = std::fs::create_dir_all(dir.parent().unwrap_or(dir));
    // The key is the packed runtime's, so every edit to `runtime/` or `lib/`
    // leaves a tree of its own behind: 1,049 of them at 26 MB was 27 GB.
    // Swept here because this is the only path that adds one, on the same
    // age as the archives made from it and to a count as well, since age
    // alone is what let it reach a thousand.
    if let Some(root) = dir.parent() {
        sweep_stale(root, ARCHIVE_STALE);
        bound_count(root, RUNTIME_TREES);
    }
    let mut held = std::fs::create_dir(&lock).ok().map(|()| Heartbeat::start(&lock));
    if held.is_none() {
        // For as long as the holder keeps saying it is there. One that has
        // gone quiet has gone, and its lock is taken over rather than waited
        // out; see `Heartbeat`.
        loop {
            if done.is_file() {
                return dir.to_path_buf();
            }
            if !lock.is_dir() {
                break;
            }
            if let Some(h) = lock_steal(&lock) {
                held = Some(h);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    if done.is_file() {
        drop(held);
        let _ = std::fs::remove_dir_all(&lock);
        return dir.to_path_buf();
    }

    let raw_len: usize = env!("FERRITS_PACK_RAW_LEN").parse().unwrap_or(0);
    let Ok(raw) = miniz_oxide::inflate::decompress_to_vec_with_limit(RUNTIME_PACK, raw_len.max(1))
    else {
        let _ = std::fs::remove_dir_all(&lock);
        fail("the runtime packed into this binary did not decompress");
    };

    // Into a staging directory and then renamed, so nothing ever reads a
    // partly written tree even if this process dies in the middle.
    let staging = dir.with_extension(format!("{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let mut at = 0usize;
    while at + 4 <= raw.len() {
        let n = read_u32(&raw, &mut at) as usize;
        if at + n > raw.len() {
            break;
        }
        let name = String::from_utf8_lossy(&raw[at..at + n]).into_owned();
        at += n;
        if at + 4 > raw.len() {
            break;
        }
        let len = read_u32(&raw, &mut at) as usize;
        if at + len > raw.len() {
            break;
        }
        let path = staging.join(&name);
        if let Some(parent) = path.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            let _ = std::fs::remove_dir_all(&lock);
            fail(&format!("creating {}: {e}", parent.display()));
        }
        if let Err(e) = std::fs::write(&path, &raw[at..at + len]) {
            let _ = std::fs::remove_dir_all(&lock);
            fail(&format!("writing {}: {e}", path.display()));
        }
        at += len;
    }
    let _ = std::fs::write(staging.join(".unpacked"), b"");
    // Another process may have won; its copy is this copy, the key is the
    // content.
    if std::fs::rename(&staging, dir).is_err() && !done.is_file() {
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_dir_all(&lock);
        fail("could not put the unpacked runtime in place");
    }
    let _ = std::fs::remove_dir_all(&staging);
    drop(held);
    let _ = std::fs::remove_dir_all(&lock);
    dir.to_path_buf()
}

fn read_u32(b: &[u8], at: &mut usize) -> u32 {
    let mut n = [0u8; 4];
    n.copy_from_slice(&b[*at..*at + 4]);
    *at += 4;
    u32::from_le_bytes(n)
}

pub fn locate_runtime() -> Vec<PathBuf> {
    let dir = runtime_dir();
    RUNTIME_UNITS.iter().map(|u| dir.join(u)).collect()
}

pub fn locate_vendor_cxx() -> Vec<PathBuf> {
    let dir = runtime_dir();
    VENDOR_CXX_UNITS.iter().map(|u| dir.join(u)).collect()
}

pub fn locate_vendor() -> Vec<PathBuf> {
    let dir = runtime_dir();
    VENDOR_UNITS.iter().map(|u| dir.join(u)).collect()
}

pub fn locate_icu() -> Vec<PathBuf> {
    let dir = runtime_dir();
    ICU_UNITS.iter().map(|u| dir.join(u)).collect()
}

pub fn locate_boringssl() -> Vec<PathBuf> {
    let dir = runtime_dir();
    BORINGSSL_UNITS.iter().map(|u| dir.join(u)).collect()
}

pub fn locate_boringssl_asm() -> Vec<PathBuf> {
    let dir = runtime_dir();
    BORINGSSL_ASM.iter().map(|u| dir.join(u)).collect()
}

/// Where the vendored headers are, for the units that include them.
pub fn vendor_include() -> Vec<String> {
    let dir = runtime_dir();
    vec![
        format!("-I{}", dir.join("vendor/picohttpparser").display()),
        format!("-I{}", dir.join("vendor/ada").display()),
        format!("-I{}", dir.join("vendor/boringssl/include").display()),
        format!("-I{}", dir.join("vendor/boringssl").display()),
        format!("-I{}", dir.join("vendor/zlib-ng").display()),
        format!("-I{}", dir.join("vendor/nghttp2").display()),
        format!("-I{}", dir.join("vendor/nghttp2/includes").display()),
        format!("-I{}", dir.join("vendor/ngtcp2/includes").display()),
        format!("-I{}", dir.join("vendor/nghttp3/includes").display()),
        format!("-I{}", dir.join("vendor/termbox2").display()),
        format!("-I{}", dir.join("vendor/sdl3/include").display()),
        format!("-I{}", dir.join("vendor/sqlite").display()),
        // libopus's public headers, which `audio_decode.c` includes; its
        // private ones stay on its own units' path.
        format!("-I{}", dir.join("vendor/opus/include").display()),
        format!("-I{}", dir.join("vendor/libyuv/include").display()),
        format!("-I{}", dir.join("vendor/skcms").display()),
        // As a system header: its inline helpers are libregexp's code and
        // not this project's, so this project's warnings do not apply.
        format!("-isystem{}", dir.join("vendor/libregexp").display()),
        format!("-I{}", dir.join("vendor/libjpeg-turbo/src").display()),
        // libvpx's, libaom's and dav1d's public headers, which the codec
        // units include; their private ones stay on their own units' path.
        format!("-I{}", dir.join("vendor/libvpx").display()),
        format!("-I{}", dir.join("vendor/libaom").display()),
        format!("-I{}", dir.join("vendor/openh264/codec/api").display()),
        // libva's headers, which `vaapi.c` compiles against wherever it is
        // built; the library itself is opened at run time.
        format!("-I{}", dir.join("vendor/libva").display()),
        format!("-I{}", dir.join("vendor/dav1d/include").display()),
        // ICU's two libraries, ahead of the machine's headers rather than
        // beside them: a box with `libicu-dev` on it has `unicode/uloc.h` on
        // the default search path too, and `intl.c` compiled against those
        // while linking these is a version skew nothing would report.
        format!("-I{}", dir.join("vendor/icu/common").display()),
        format!("-I{}", dir.join("vendor/icu/i18n").display()),
        // Where `icudata.S` finds the package it includes. The assembler
        // resolves `.incbin` against the include path, and the file keeps the
        // name ICU gave it because `icupkg` derives an item's expected prefix
        // from the filename and fails on every call otherwise.
        format!("-I{}", dir.join("vendor/icu/data").display()),
    ]
}

/// Public C/C++ SDK include directory (`<ferrits.h>`, `<ferrits/window.h>`).
pub fn sdk_include_dir() -> PathBuf {
    runtime_dir().join("include")
}

/// Bundled SDL3 header directory, exposed to native packages requesting the
/// `"window"` host capability.
pub fn sdl_include_dir() -> PathBuf {
    runtime_dir().join("vendor/sdl3/include")
}
