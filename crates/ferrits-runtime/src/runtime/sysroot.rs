//! `rustc`-style sysroot layout and modular prebuilt runtime archive discovery.
//!
//! Layout under `<sysroot>`:
//! ```text
//! <sysroot>/
//!   src/                                   # optional runtime/ + lib/ sources
//!   data/icudt78l.dat                      # shared little-endian ICU data
//!   targets/<target-tag>/lib/<mode-tag>/
//!     libferrits_core.a
//!     libferrits_net.a
//!     libferrits_tls.a
//!     libferrits_sqlite.a
//!     libferrits_icu.a
//!     libferrits_wasm.a
//!     libferrits_gfx.a
//!     libferrits_media.a
//! ```
//!
//! Search order:
//! 1. `FERRITS_SYSROOT`
//! 2. `<exe_dir>/../lib/ferrits`
//! 3. `<exe_dir>/sysroot`
//! 4. `<cache_root>/sysroot`

use std::path::{Path, PathBuf};

use super::objects::PrebuiltRuntime;
use super::units::Component;
use crate::cache::{cache_root, touch};
use crate::toolchain::Toolchain;

/// Returns all candidate sysroot roots in lookup priority order.
pub fn search_paths() -> Vec<PathBuf> {
    let mut roots = Vec::with_capacity(4);
    if let Ok(env) = std::env::var("FERRITS_SYSROOT")
        && !env.is_empty()
    {
        roots.push(PathBuf::from(env));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        roots.push(dir.join("../lib/ferrits"));
        roots.push(dir.join("sysroot"));
    }
    roots.push(cache_root().join("sysroot"));
    roots
}

/// Returns the primary writable sysroot directory (`FERRITS_SYSROOT` if set,
/// otherwise `<cache_root>/sysroot`).
pub fn default_sysroot() -> PathBuf {
    if let Ok(env) = std::env::var("FERRITS_SYSROOT")
        && !env.is_empty()
    {
        return PathBuf::from(env);
    }
    cache_root().join("sysroot")
}

/// Returns an external `<sysroot>/data/icudt78l.dat` if one exists in the
/// discovered sysroot search paths.
pub fn find_icu_data() -> Option<PathBuf> {
    for root in search_paths() {
        let candidate = root.join("data/icudt78l.dat");
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Returns an external `<sysroot>/src` directory if one exists with matching
/// content keys (used when `ferrits` is distributed with an external sysroot
/// instead of an embedded `runtime.pack`).
pub fn find_src_dir() -> Option<PathBuf> {
    let want_key = env!("FERRITS_PACK_KEY");
    for root in search_paths() {
        let src = root.join("src");
        let marker = src.join(".pack_key");
        if src.is_dir()
            && std::fs::read_to_string(&marker)
                .map(|s| s.trim() == want_key)
                .unwrap_or(false)
        {
            return Some(src);
        }
    }
    None
}

/// Target directory name inside `<sysroot>/targets/<target-tag>/`.
pub fn target_tag(tc: &Toolchain) -> String {
    if let Some(w) = &tc.wasm {
        w.name().to_string()
    } else if let Some(t) = &tc.target {
        t.clone()
    } else {
        format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS)
    }
}

/// Relative path `<target-tag>/lib/<mode-tag>/<archive>` for one modular
/// component archive when the build flags match a standard prebuilt profile.
pub fn component_rel_path(
    comp: Component,
    prebuilt: &PrebuiltRuntime<'_>,
    tc: &Toolchain,
) -> Option<PathBuf> {
    if !llvm_backend::available()
        || std::env::var_os("FERRITS_USE_CLANG").is_some()
        || prebuilt.sanitize
        || prebuilt.stats
        || prebuilt.fips_module
        || prebuilt.custom_cflags
    {
        return None;
    }
    let lto_tag = match prebuilt.lto {
        crate::options::Lto::Off => "nolto",
        crate::options::Lto::Thin => "thinlto",
        crate::options::Lto::Fat => "fatlto",
    };
    let opt_tag = prebuilt.opt.trim_start_matches('-');
    let llvm_major = llvm_backend::llvm_version().split('.').next().unwrap_or("0");
    let rc_tag = if prebuilt.rc_check { "-rc" } else { "" };
    let canvas_tag = if prebuilt.canvas && comp == Component::Gfx { "-canvas" } else { "" };
    let mode = format!(
        "{opt_tag}-{lto_tag}{rc_tag}{canvas_tag}-llvm{llvm_major}-{}-{}",
        env!("FERRITS_VENDOR_KEY"),
        env!("FERRITS_NATIVE_KEY"),
    );
    Some(
        PathBuf::from("targets")
            .join(target_tag(tc))
            .join("lib")
            .join(mode)
            .join(comp.archive_name()),
    )
}

/// Searches all configured sysroot paths for a prebuilt modular archive.
pub fn find_component_archive(
    comp: Component,
    prebuilt: &PrebuiltRuntime<'_>,
    tc: &Toolchain,
) -> Option<PathBuf> {
    let rel = component_rel_path(comp, prebuilt, tc)?;
    for root in search_paths() {
        let candidate = root.join(&rel);
        if candidate.is_file() {
            touch(&candidate);
            return Some(candidate);
        }
    }
    None
}

/// Publishes a freshly built component archive into the writable sysroot cache
/// (and `FERRITS_PREBUILD_DIR` if set) using atomic rename.
pub fn publish_component_archive(
    archive: &Path,
    comp: Component,
    prebuilt: &PrebuiltRuntime<'_>,
    tc: &Toolchain,
    extra_out: Option<&Path>,
) {
    let Some(rel) = component_rel_path(comp, prebuilt, tc) else { return };
    let mut roots = vec![cache_root().join("sysroot")];
    if let Some(out) = extra_out {
        roots.push(out.to_path_buf());
    }
    if let Ok(out) = std::env::var("FERRITS_PREBUILD_DIR")
        && !out.is_empty()
    {
        roots.push(PathBuf::from(out));
    }
    for root in roots {
        let dest = root.join(&rel);
        if dest.is_file() {
            continue;
        }
        let Some(parent) = dest.parent() else { continue };
        if std::fs::create_dir_all(parent).is_err() {
            continue;
        }
        let staging = parent.join(format!(
            ".{}.{}",
            dest.file_name().unwrap_or_default().to_string_lossy(),
            std::process::id()
        ));
        let copied = std::fs::hard_link(archive, &staging)
            .or_else(|_| std::fs::copy(archive, &staging).map(|_| ()));
        if copied.is_ok() && std::fs::rename(&staging, &dest).is_err() {
            let _ = std::fs::remove_file(&staging);
        }
    }
}

/// Lists installed targets and modular component archives in the discovered
/// sysroot directories.
pub fn print_status() {
    println!("ferrits {} (llvm {})", env!("CARGO_PKG_VERSION"), llvm_backend::llvm_version());
    println!("default sysroot: {}", default_sysroot().display());
    println!("search paths:");
    for p in search_paths() {
        let state = if p.is_dir() { "present" } else { "absent" };
        println!("  {} ({state})", p.display());
    }
    for root in search_paths() {
        let targets_dir = root.join("targets");
        let Ok(targets) = std::fs::read_dir(&targets_dir) else { continue };
        let mut target_list: Vec<PathBuf> = targets.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        target_list.sort();
        for tdir in target_list {
            let tname = tdir.file_name().unwrap_or_default().to_string_lossy();
            let libdir = tdir.join("lib");
            let Ok(modes) = std::fs::read_dir(&libdir) else { continue };
            let mut mode_list: Vec<PathBuf> = modes.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            mode_list.sort();
            for mdir in mode_list {
                let mname = mdir.file_name().unwrap_or_default().to_string_lossy();
                let mut comps: Vec<String> = std::fs::read_dir(&mdir)
                    .ok()
                    .into_iter()
                    .flatten()
                    .flatten()
                    .filter_map(|e| {
                        let name = e.file_name().to_string_lossy().into_owned();
                        let comp = name.strip_prefix("libferrits_")?.strip_suffix(".a")?;
                        let kb = e.metadata().map(|m| m.len() / 1024).unwrap_or(0);
                        Some(format!("{comp} ({kb} KB)"))
                    })
                    .collect();
                comps.sort();
                if !comps.is_empty() {
                    println!("  [{tname}] {mname}: {}", comps.join(", "));
                }
            }
        }
    }
}
