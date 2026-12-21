//! Native macOS Mach-O SDK discovery and in-process `ld64.lld` driver.
//!
//! Discovers the active macOS SDK (`SDKROOT`, Command Line Tools, or Xcode)
//! without invoking `clang`, then calls `lld::macho::link` in-process so
//! macOS users can link compiled TypeScript binaries with zero `clang`.

use std::path::{Path, PathBuf};
#[cfg(target_os = "macos")]
use std::process::Command;
use std::sync::OnceLock;

use crate::{LtoMode, OptLevel};

/// Discovered native macOS Mach-O linking environment.
#[derive(Clone, Debug)]
pub struct HostMachOEnv {
    pub arch: &'static str,
    pub sdk_root: PathBuf,
    pub min_version: &'static str,
}

/// Complete specification for linking a macOS Mach-O executable via `ld64.lld`.
pub struct MachOLinkSpec<'a> {
    pub output: &'a Path,
    pub objects: &'a [PathBuf],
    pub extra_inputs: &'a [String],
    pub runtime: &'a [PathBuf],
    pub system_libs: &'a [String],
    pub ldflags_user: &'a [String],
    pub opt: OptLevel,
    pub lto: LtoMode,
    pub thinlto_cache_dir: Option<&'a Path>,
    pub dead_strip: bool,
    pub icf_safe: bool,
    pub strip_all: bool,
    pub o3_extra_tuning: bool,
}

#[cfg(target_os = "macos")]
fn is_valid_sdk(path: &Path) -> bool {
    path.join("usr/lib/libSystem.tbd").is_file() || path.join("usr/lib/libSystem.dylib").is_file()
}

fn discover_host_macho_env() -> Option<HostMachOEnv> {
    #[cfg(not(target_os = "macos"))]
    {
        None
    }
    #[cfg(target_os = "macos")]
    {
        let (arch, min_version) = if cfg!(target_arch = "aarch64") {
            ("arm64", "11.0")
        } else if cfg!(target_arch = "x86_64") {
            ("x86_64", "11.0")
        } else {
            return None;
        };

        if let Ok(env) = std::env::var("SDKROOT")
            && !env.is_empty()
        {
            let p = PathBuf::from(env);
            if is_valid_sdk(&p) {
                return Some(HostMachOEnv { arch, sdk_root: p, min_version });
            }
        }

        // Try `/usr/bin/xcrun` first so SDK discovery works even under
        // minimal `PATH` environments (`env -i PATH=/nonexistent`).
        for xcrun in ["/usr/bin/xcrun", "xcrun"] {
            if let Ok(out) = Command::new(xcrun).args(["--sdk", "macosx", "--show-sdk-path"]).output()
                && out.status.success()
            {
                let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
                if is_valid_sdk(&p) {
                    return Some(HostMachOEnv { arch, sdk_root: p, min_version });
                }
            }
        }

        let static_candidates = [
            "/Library/Developer/CommandLineTools/SDKs/MacOSX.sdk",
            "/Applications/Xcode.app/Contents/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk",
        ];
        for cand in static_candidates {
            let p = PathBuf::from(cand);
            if is_valid_sdk(&p) {
                return Some(HostMachOEnv { arch, sdk_root: p, min_version });
            }
        }

        // GitHub Actions and multi-Xcode macOS hosts install versioned
        // `/Applications/Xcode_*.app` bundles.
        if let Ok(entries) = std::fs::read_dir("/Applications") {
            let mut xcodes: Vec<PathBuf> = entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("Xcode") && n.ends_with(".app"))
                })
                .collect();
            xcodes.sort();
            for app in xcodes.into_iter().rev() {
                let p = app.join("Contents/Developer/Platforms/MacOSX.platform/Developer/SDKs/MacOSX.sdk");
                if is_valid_sdk(&p) {
                    return Some(HostMachOEnv { arch, sdk_root: p, min_version });
                }
            }
        }
        None
    }
}

/// Returns the cached host macOS Mach-O environment, if discoverable.
pub fn host_macho_env() -> Option<&'static HostMachOEnv> {
    static ENV: OnceLock<Option<HostMachOEnv>> = OnceLock::new();
    ENV.get_or_init(discover_host_macho_env).as_ref()
}

/// Translates a single clang-style linker flag for `ld64.lld`.
/// Returns `false` if the flag requires an external driver.
pub fn translate_driver_flag(flag: &str, out: &mut Vec<String>) -> bool {
    if let Some(rest) = flag.strip_prefix("-Wl,") {
        for part in rest.split(',') {
            if !part.is_empty() {
                out.push(part.to_string());
            }
        }
        return true;
    }
    if flag.starts_with("-l") || flag.starts_with("-L") || flag.starts_with("-F") {
        out.push(flag.to_string());
        return true;
    }
    if matches!(
        flag,
        "-framework"
            | "-weak_framework"
            | "-rpath"
            | "-dead_strip"
            | "-export_dynamic"
            | "-all_load"
            | "-ObjC"
            | "-no_pie"
            | "-pie"
    ) {
        out.push(flag.to_string());
        return true;
    }
    if !flag.starts_with('-') {
        out.push(flag.to_string());
        return true;
    }
    false
}

/// Links a macOS Mach-O executable in-process using `ld64.lld`.
pub fn link_macho_executable(spec: &MachOLinkSpec<'_>) -> Result<(), String> {
    let env = host_macho_env().ok_or_else(|| "could not locate macOS SDK (libSystem.tbd)".to_string())?;
    let mut args: Vec<String> = Vec::with_capacity(64 + spec.objects.len() + spec.runtime.len());

    args.push("-arch".into());
    args.push(env.arch.into());
    args.push("-platform_version".into());
    args.push("macos".into());
    args.push(env.min_version.into());
    args.push(env.min_version.into());
    args.push("-syslibroot".into());
    args.push(env.sdk_root.display().to_string());
    args.push("-dynamic".into());

    if spec.dead_strip {
        args.push("-dead_strip".into());
        args.push("-dead_strip_dylibs".into());
    }
    if spec.icf_safe {
        args.push("--icf=safe".into());
    }
    if spec.strip_all {
        args.push("-S".into());
    }

    if spec.lto != LtoMode::Off {
        let opt_n = match spec.opt {
            OptLevel::O0 => "0",
            OptLevel::O1 => "1",
            OptLevel::O2 | OptLevel::Os | OptLevel::Oz => "2",
            OptLevel::O3 => "3",
        };
        args.push(format!("--lto-O{opt_n}"));
        if spec.lto == LtoMode::Thin
            && let Some(cache) = spec.thinlto_cache_dir
        {
            let _ = std::fs::create_dir_all(cache);
            args.push("-cache_path_lto".into());
            args.push(cache.display().to_string());
        }
        if spec.o3_extra_tuning {
            args.push("-mllvm".into());
            args.push("-unswitch-threshold=200".into());
            args.push("-mllvm".into());
            args.push("-force-ordered-reductions=true".into());
        }
    }

    args.push("-o".into());
    args.push(spec.output.display().to_string());

    for obj in spec.objects {
        args.push(obj.display().to_string());
    }
    for flag in spec.extra_inputs {
        if !translate_driver_flag(flag, &mut args) {
            return Err(format!("unsupported Mach-O linker input flag: {flag}"));
        }
    }
    for rt in spec.runtime {
        args.push(rt.display().to_string());
    }

    // Standard Homebrew library dirs so optional libs like SDL3 resolve cleanly.
    for dir in ["/opt/homebrew/lib", "/usr/local/lib"] {
        if Path::new(dir).is_dir() {
            args.push(format!("-L{dir}"));
        }
    }

    for flag in spec.system_libs {
        if !translate_driver_flag(flag, &mut args) {
            return Err(format!("unsupported Mach-O system library flag: {flag}"));
        }
    }
    for flag in spec.ldflags_user {
        if !translate_driver_flag(flag, &mut args) {
            return Err(format!("unsupported Mach-O user linker flag: {flag}"));
        }
    }

    args.push("-lc++".into());
    args.push("-lSystem".into());

    crate::link_macho(&args)
}
