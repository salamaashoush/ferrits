//! Native Linux ELF CRT / library-path discovery and in-process LLD driver.
//!
//! Discovers `crt1.o`/`Scrt1.o`, `crti.o`, `crtn.o`, `crtbegin.o`/`crtend.o`,
//! dynamic linker, and GCC/system library search paths directly from the
//! filesystem (zero `clang` dependency), then invokes `lld::elf::link`
//! in-process.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use crate::{LtoMode, OptLevel};

/// Discovered native Linux ELF toolchain paths for direct LLD invocation.
#[derive(Clone, Debug)]
pub struct HostElfEnv {
    pub emulation: &'static str,
    pub dynamic_linker: PathBuf,
    pub crt1: PathBuf,
    pub scrt1: PathBuf,
    pub crti: PathBuf,
    pub crtn: PathBuf,
    pub crtbegin: PathBuf,
    pub crtbegin_s: PathBuf,
    pub crtend: PathBuf,
    pub crtend_s: PathBuf,
    pub lib_dirs: Vec<PathBuf>,
    pub has_static_libstdcxx: bool,
}

/// Complete specification for linking a Linux ELF executable via LLD.
pub struct ElfLinkSpec<'a> {
    /// Target triple for cross-linking (`None` = host native Linux ELF).
    pub target_triple: Option<&'a str>,
    pub output: &'a Path,
    pub objects: &'a [PathBuf],
    pub extra_inputs: &'a [String],
    pub runtime: &'a [PathBuf],
    pub system_libs: &'a [String],
    pub ldflags_user: &'a [String],
    pub opt: OptLevel,
    pub lto: LtoMode,
    pub thinlto_cache_dir: Option<&'a Path>,
    pub pie: bool,
    pub gc_sections: bool,
    pub icf_safe: bool,
    pub strip_all: bool,
    pub o3_extra_tuning: bool,
}

fn parse_version_tuple(name: &str) -> Vec<u32> {
    name.split('.').map(|p| p.parse::<u32>().unwrap_or(0)).collect()
}

fn find_gcc_lib_dir(arch_triples: &[&str]) -> Option<PathBuf> {
    let mut best: Option<(Vec<u32>, PathBuf)> = None;
    for root in ["/usr/lib/gcc", "/usr/lib64/gcc"] {
        let root_p = Path::new(root);
        if !root_p.is_dir() {
            continue;
        }
        for triple in arch_triples {
            let tdir = root_p.join(triple);
            let Ok(entries) = std::fs::read_dir(&tdir) else { continue };
            for entry in entries.flatten() {
                let p = entry.path();
                if !p.join("crtbegin.o").is_file() {
                    continue;
                }
                let ver = parse_version_tuple(&entry.file_name().to_string_lossy());
                if best.as_ref().is_none_or(|(bv, _)| ver > *bv) {
                    best = Some((ver, p));
                }
            }
        }
    }
    best.map(|(_, p)| p)
}

fn find_first_file(dirs: &[PathBuf], name: &str) -> Option<PathBuf> {
    for d in dirs {
        let p = d.join(name);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

fn discover_host_elf_env() -> Option<HostElfEnv> {
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
    #[cfg(target_os = "linux")]
    {
        let (emulation, dyn_linkers, arch_triples, candidate_sys_dirs): (
            &'static str,
            &[&str],
            &[&str],
            &[&str],
        ) = if cfg!(target_arch = "x86_64") {
            (
                "elf_x86_64",
                &[
                    "/lib64/ld-linux-x86-64.so.2",
                    "/lib/x86_64-linux-gnu/ld-linux-x86-64.so.2",
                    "/lib/ld-musl-x86_64.so.1",
                ],
                &[
                    "x86_64-pc-linux-gnu",
                    "x86_64-linux-gnu",
                    "x86_64-redhat-linux",
                    "x86_64-alpine-linux-musl",
                ],
                &["/usr/lib64", "/usr/lib/x86_64-linux-gnu", "/usr/lib", "/lib64", "/lib/x86_64-linux-gnu", "/lib"],
            )
        } else if cfg!(target_arch = "aarch64") {
            (
                "aarch64linux",
                &[
                    "/lib/ld-linux-aarch64.so.1",
                    "/lib/aarch64-linux-gnu/ld-linux-aarch64.so.1",
                    "/lib/ld-musl-aarch64.so.1",
                ],
                &[
                    "aarch64-unknown-linux-gnu",
                    "aarch64-linux-gnu",
                    "aarch64-redhat-linux",
                    "aarch64-alpine-linux-musl",
                ],
                &["/usr/lib64", "/usr/lib/aarch64-linux-gnu", "/usr/lib", "/lib64", "/lib/aarch64-linux-gnu", "/lib"],
            )
        } else {
            return None;
        };

        let dynamic_linker = dyn_linkers.iter().map(PathBuf::from).find(|p| p.exists())?;
        let mut sys_dirs: Vec<PathBuf> = Vec::new();
        if let Ok(lp) = std::env::var("LIBRARY_PATH") {
            for part in lp.split(':').filter(|s| !s.is_empty()) {
                let p = PathBuf::from(part);
                if p.is_dir() && !sys_dirs.contains(&p) {
                    sys_dirs.push(p);
                }
            }
        }
        for d in candidate_sys_dirs {
            let p = PathBuf::from(d);
            if p.is_dir() && !sys_dirs.contains(&p) {
                sys_dirs.push(p);
            }
        }

        let crt1 = find_first_file(&sys_dirs, "crt1.o")?;
        let scrt1 = find_first_file(&sys_dirs, "Scrt1.o").unwrap_or_else(|| crt1.clone());
        let crti = find_first_file(&sys_dirs, "crti.o")?;
        let crtn = find_first_file(&sys_dirs, "crtn.o")?;

        let gcc_dir = find_gcc_lib_dir(arch_triples);
        let mut crt_dirs: Vec<PathBuf> = Vec::new();
        if let Some(ref gd) = gcc_dir {
            crt_dirs.push(gd.clone());
        }
        crt_dirs.extend(sys_dirs.iter().cloned());

        let crtbegin = find_first_file(&crt_dirs, "crtbegin.o")?;
        let crtbegin_s = find_first_file(&crt_dirs, "crtbeginS.o").unwrap_or_else(|| crtbegin.clone());
        let crtend = find_first_file(&crt_dirs, "crtend.o")?;
        let crtend_s = find_first_file(&crt_dirs, "crtendS.o").unwrap_or_else(|| crtend.clone());

        let mut lib_dirs: Vec<PathBuf> = Vec::new();
        if let Some(gd) = gcc_dir {
            lib_dirs.push(gd);
        }
        for d in sys_dirs {
            if !lib_dirs.contains(&d) {
                lib_dirs.push(d);
            }
        }
        let has_static_libstdcxx = find_first_file(&lib_dirs, "libstdc++.a").is_some();

        Some(HostElfEnv {
            emulation,
            dynamic_linker,
            crt1,
            scrt1,
            crti,
            crtn,
            crtbegin,
            crtbegin_s,
            crtend,
            crtend_s,
            lib_dirs,
            has_static_libstdcxx,
        })
    }
}

/// Returns the cached host Linux ELF CRT / library environment, if available.
pub fn host_elf_env() -> Option<&'static HostElfEnv> {
    static ENV: OnceLock<Option<HostElfEnv>> = OnceLock::new();
    ENV.get_or_init(discover_host_elf_env).as_ref()
}

/// Discovers a cross-compilation Linux ELF sysroot for `triple` (e.g.
/// `aarch64-linux-musl`, `aarch64-linux-gnu`, `x86_64-linux-musl`) from
/// `$FERRITS_SYSROOT/<triple>`, `<exe>/sysroot/<triple>`, or `/usr/<triple>`.
pub fn discover_cross_elf_env(triple: &str) -> Option<HostElfEnv> {
    let arch = triple.split('-').next()?;
    let is_musl = triple.contains("musl");
    let (emulation, dyn_linker, gnu_triples): (&'static str, &'static str, &[&str]) = match arch {
        "x86_64" => (
            "elf_x86_64",
            if is_musl { "/lib/ld-musl-x86_64.so.1" } else { "/lib64/ld-linux-x86-64.so.2" },
            &["x86_64-linux-gnu", "x86_64-pc-linux-gnu", "x86_64-linux-musl"],
        ),
        "aarch64" => (
            "aarch64linux",
            if is_musl { "/lib/ld-musl-aarch64.so.1" } else { "/lib/ld-linux-aarch64.so.1" },
            &["aarch64-linux-gnu", "aarch64-unknown-linux-gnu", "aarch64-linux-musl"],
        ),
        _ => return None,
    };

    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(sr) = std::env::var("FERRITS_SYSROOT") {
        roots.push(PathBuf::from(&sr).join(triple));
    }
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        roots.push(dir.join("sysroot").join(triple));
        roots.push(dir.join("../lib/ferrits/sysroot").join(triple));
    }
    roots.push(PathBuf::from(format!("/usr/{triple}")));

    let mut sys_dirs: Vec<PathBuf> = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        for sub in ["lib", "lib64", "usr/lib", "usr/lib64"] {
            let p = root.join(sub);
            if p.is_dir() && !sys_dirs.contains(&p) {
                sys_dirs.push(p);
            }
        }
        if !sys_dirs.contains(&root) {
            sys_dirs.push(root);
        }
    }
    if sys_dirs.is_empty() {
        return None;
    }

    let crt1 = find_first_file(&sys_dirs, "crt1.o")?;
    let scrt1 = find_first_file(&sys_dirs, "Scrt1.o")
        .or_else(|| find_first_file(&sys_dirs, "rcrt1.o"))
        .unwrap_or_else(|| crt1.clone());
    let crti = find_first_file(&sys_dirs, "crti.o")?;
    let crtn = find_first_file(&sys_dirs, "crtn.o")?;

    let gcc_dir = find_gcc_lib_dir(gnu_triples);
    let mut crt_dirs = sys_dirs.clone();
    if let Some(ref gd) = gcc_dir {
        crt_dirs.push(gd.clone());
    }
    let crtbegin = find_first_file(&crt_dirs, "crtbegin.o")
        .or_else(|| find_first_file(&crt_dirs, "crtbeginT.o"))?;
    let crtbegin_s = find_first_file(&crt_dirs, "crtbeginS.o").unwrap_or_else(|| crtbegin.clone());
    let crtend = find_first_file(&crt_dirs, "crtend.o")?;
    let crtend_s = find_first_file(&crt_dirs, "crtendS.o").unwrap_or_else(|| crtend.clone());

    let mut lib_dirs = sys_dirs;
    if let Some(gd) = gcc_dir
        && !lib_dirs.contains(&gd)
    {
        lib_dirs.push(gd);
    }
    let has_static_libstdcxx = find_first_file(&lib_dirs, "libstdc++.a").is_some();

    Some(HostElfEnv {
        emulation,
        dynamic_linker: PathBuf::from(dyn_linker),
        crt1,
        scrt1,
        crti,
        crtn,
        crtbegin,
        crtbegin_s,
        crtend,
        crtend_s,
        lib_dirs,
        has_static_libstdcxx,
    })
}

/// Translates clang-style linker flags (such as `-Wl,--foo,bar`, `-L...`, `-l...`)
/// into direct `ld.lld` arguments. Returns `None` if an unrecognized compiler-driver
/// flag requires falling back to `clang`.
pub fn translate_driver_flag(flag: &str, out: &mut Vec<String>) -> bool {
    if let Some(rest) = flag.strip_prefix("-Wl,") {
        for part in rest.split(',') {
            if !part.is_empty() {
                out.push(part.to_string());
            }
        }
        return true;
    }
    if flag.starts_with("-L")
        || flag.starts_with("-l")
        || flag.starts_with("--")
        || flag == "-s"
        || flag == "-rpath"
        || flag == "-z"
        || flag == "-static"
        || flag == "-shared"
        || !flag.starts_with('-')
    {
        out.push(flag.to_string());
        return true;
    }
    false
}

fn hot_runtime_object_rank(path: &Path) -> Option<usize> {
    match path.file_name().and_then(|n| n.to_str()) {
        Some("core.o" | "core.c.o") => Some(0),
        Some("cycle.o" | "cycle.c.o") => Some(1),
        Some("collections.o" | "collections.c.o") => Some(2),
        Some("async.o" | "async.c.o") => Some(3),
        Some("text.o" | "text.c.o") => Some(4),
        _ => None,
    }
}

/// Links a native or cross-target Linux ELF executable directly in-process via LLD (`ld.lld`).
pub fn link_elf_executable(spec: &ElfLinkSpec<'_>) -> Result<(), String> {
    let cross_env;
    let env: &HostElfEnv = if let Some(triple) = spec.target_triple {
        cross_env = discover_cross_elf_env(triple).ok_or_else(|| {
            format!("could not discover Linux ELF sysroot CRT objects for target `{triple}`")
        })?;
        &cross_env
    } else {
        host_elf_env()
            .ok_or_else(|| "could not discover Linux ELF CRT objects for direct LLD link".to_string())?
    };
    let mut args: Vec<String> = Vec::with_capacity(64 + spec.objects.len() + spec.runtime.len());
    args.push("--hash-style=gnu".into());
    args.push("--build-id".into());
    args.push("--eh-frame-hdr".into());
    args.push("-m".into());
    args.push(env.emulation.into());
    args.push("-dynamic-linker".into());
    args.push(env.dynamic_linker.to_string_lossy().into_owned());
    if spec.pie {
        args.push("-pie".into());
    }
    args.push("-o".into());
    args.push(spec.output.to_string_lossy().into_owned());

    // Start CRT objects.
    args.push((if spec.pie { &env.scrt1 } else { &env.crt1 }).to_string_lossy().into_owned());
    args.push(env.crti.to_string_lossy().into_owned());
    args.push((if spec.pie { &env.crtbegin_s } else { &env.crtbegin }).to_string_lossy().into_owned());

    for dir in &env.lib_dirs {
        args.push(format!("-L{}", dir.display()));
    }

    // LTO optimization level, parallel FatLTO partitioning, and ThinLTO jobs/cache.
    if spec.lto != LtoMode::Off {
        let lto_o = match spec.opt {
            OptLevel::O0 => "--lto-O0",
            OptLevel::O1 => "--lto-O1",
            OptLevel::O2 | OptLevel::Os | OptLevel::Oz => "--lto-O2",
            OptLevel::O3 => "--lto-O3",
        };
        args.push(lto_o.into());
        let total_obj_bytes: u64 = spec
            .objects
            .iter()
            .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len()))
            .sum();
        if spec.lto == LtoMode::Fat {
            // Parallelise FatLTO backend codegen for large programs while
            // keeping tiny binaries (e.g. examples/hello.ts) on the default
            // single partition for minimum size and zero cross-partition overhead.
            let user_set_partitions = spec
                .ldflags_user
                .iter()
                .any(|f| f.contains("lto-partitions"));
            if !user_set_partitions && total_obj_bytes > 1_000_000 {
                let cores =
                    std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
                let max_partitions = cores.min(16);
                if max_partitions > 1 {
                    let partitions =
                        ((total_obj_bytes / 1_000_000) as usize).clamp(2, max_partitions);
                    args.push(format!("--lto-partitions={partitions}"));
                }
            }
        }
        if spec.lto == LtoMode::Thin {
            // Cap concurrent ThinLTO backend codegen threads so large bitcode
            // modules do not spawn one LLVM backend per hardware core and spike RSS.
            let user_set_jobs = spec
                .ldflags_user
                .iter()
                .any(|f| f.contains("thinlto-jobs"));
            if !user_set_jobs {
                let cores =
                    std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
                let jobs = if total_obj_bytes > 32 * 1024 * 1024 {
                    cores.clamp(1, 4)
                } else if total_obj_bytes > 8 * 1024 * 1024 {
                    cores.clamp(1, 6)
                } else {
                    cores.clamp(1, 8)
                };
                args.push(format!("--thinlto-jobs={jobs}"));
            }
            if let Some(cache) = spec.thinlto_cache_dir {
                args.push(format!("--thinlto-cache-dir={}", cache.display()));
                args.push("--thinlto-cache-policy=cache_size_bytes=4g".into());
            }
        }
    }

    // Hot loose runtime C objects (when `--gc-sections` is active) go right
    // before Tier 0 program objects so hot runtime + Tier 0 share one
    // contiguous `.text` prefix; static archives (`.a`) always remain after
    // all objects for standard ELF symbol resolution.
    let mut deferred_runtime: Vec<&PathBuf> = Vec::with_capacity(spec.runtime.len());
    if spec.gc_sections {
        let mut hot_runtime: Vec<(usize, usize, &PathBuf)> = Vec::new();
        for (idx, r) in spec.runtime.iter().enumerate() {
            if let Some(rank) = hot_runtime_object_rank(r) {
                hot_runtime.push((rank, idx, r));
            } else {
                deferred_runtime.push(r);
            }
        }
        hot_runtime.sort_unstable_by_key(|&(rank, idx, _)| (rank, idx));
        for (_, _, r) in hot_runtime {
            args.push(r.to_string_lossy().into_owned());
        }
    } else {
        deferred_runtime.extend(spec.runtime.iter());
    }

    // Program objects, addons/canvas, and runtime archive(s).
    for o in spec.objects {
        args.push(o.to_string_lossy().into_owned());
    }
    for extra in spec.extra_inputs {
        if !translate_driver_flag(extra, &mut args) {
            return Err(format!("unsupported direct-LLD link input flag: {extra}"));
        }
    }
    for r in deferred_runtime {
        args.push(r.to_string_lossy().into_owned());
    }

    args.push("-lm".into());
    for lib in spec.system_libs {
        if !translate_driver_flag(lib, &mut args) {
            return Err(format!("unsupported direct-LLD system lib flag: {lib}"));
        }
    }

    if env.has_static_libstdcxx {
        args.push("-Bstatic".into());
        args.push("-lstdc++".into());
        args.push("-Bdynamic".into());
    } else {
        args.push("-lstdc++".into());
    }

    if spec.gc_sections {
        args.push("--gc-sections".into());
        args.push("--as-needed".into());
        args.push("-z".into());
        args.push("noseparate-code".into());
        args.push("-z".into());
        args.push("keep-text-section-prefix".into());
    }
    if spec.icf_safe {
        args.push("--icf=safe".into());
    }
    if spec.strip_all {
        args.push("--strip-all".into());
    }

    for flag in spec.ldflags_user {
        if !translate_driver_flag(flag, &mut args) {
            return Err(format!("unsupported direct-LLD user flag: {flag}"));
        }
    }

    // Standard libgcc / libc link group + closing CRT objects.
    args.extend(
        [
            "-lgcc",
            "--as-needed",
            "-lgcc_s",
            "--no-as-needed",
            "-lc",
            "-lgcc",
            "--as-needed",
            "-lgcc_s",
            "--no-as-needed",
        ]
        .into_iter()
        .map(str::to_string),
    );
    args.push((if spec.pie { &env.crtend_s } else { &env.crtend }).to_string_lossy().into_owned());
    args.push(env.crtn.to_string_lossy().into_owned());

    crate::link_elf(&args, spec.o3_extra_tuning)
}

/// Returns freed heap pages from glibc arenas back to the OS.
///
/// No-op on non-glibc targets.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
pub fn trim_heap() {
    unsafe extern "C" {
        fn malloc_trim(pad: usize) -> std::ffi::c_int;
    }
    // SAFETY: `malloc_trim(0)` is a thread-safe glibc hint that releases free
    // pages at the top of arenas back to the kernel without invalidating any
    // live allocations.
    unsafe {
        let _ = malloc_trim(0);
    }
}

/// Returns freed heap pages back to the OS (no-op on non-glibc targets).
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
pub fn trim_heap() {}
