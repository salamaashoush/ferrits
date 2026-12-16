//! The runtime and the program as objects: compiled once per distinct set of
//! flags, keyed on everything that reaches the compiler, and reused after that.

use std::path::{Path, PathBuf};

use super::pack::{runtime_dir, vendor_include};
use super::sysroot;
use super::units::{runtime_units, Component, Unit, ICU_DATA_UNIT};
use crate::cache::{
    bound_size, cache_root, lock_steal, sweep_paced, sweep_stale, touch, Heartbeat, ARCHIVE_BUDGET,
    ARCHIVE_STALE, MODULE_STALE,
};
use crate::fail;
use crate::icu;
use crate::toolchain::Toolchain;

/// What the runtime is held to.
///
/// `-Wcast-align` and `-Wcast-qual` are the two
/// that matter most here: the count living in the eight bytes before a pointer
/// is the load-bearing pun in the whole layout, and both of them watch it.
pub const C_WARNINGS: &[&str] = &[
    "-Wall",
    "-Wextra",
    "-Wpedantic",
    "-Wcast-align",
    "-Wcast-qual",
    "-Wdouble-promotion",
    "-Wsign-conversion",
    "-Wshadow",
    "-Wstrict-prototypes",
    "-Wvla",
    "-Wformat=2",
    // Calling through a function pointer of a different type is undefined even
    // where every ABI passes the arguments the same way, and it is what a
    // control-flow integrity check looks for.
    "-Wcast-function-type-strict",
    "-Wmissing-variable-declarations",
    "-Wmissing-noreturn",
    // Nothing in the runtime may warn. The suppression that used to sit here
    // was hiding `ucontext`, which is now a hand-written switch.
    "-Werror",
];

/// What `-std=c23` takes away and the runtime needs back.
///
/// Pinning the standard sets `__STRICT_ANSI__`, and libc then hides
/// `clock_gettime` behind a feature macro, so the runtime did not compile on
/// Linux at all. `_POSIX_C_SOURCE` asks for POSIX 2008, which is most of what
/// it uses, and the Darwin escape keeps kqueue visible once that narrows the
/// namespace; it is an unknown macro on Linux. POSIX alone is still not
/// enough, because glibc guards `realpath` behind `__USE_XOPEN_EXTENDED`,
/// which POSIX 2008 does not set, so `_DEFAULT_SOURCE` is the Linux
/// counterpart of the Darwin escape.
///
/// One list rather than three: these used to be literals in the build path,
/// matched again by string where the C++ path drops them, and absent from
/// the ABI check entirely. That last omission is why the ABI check could not
/// compile `poll.c` on glibc while every other gate was green.
pub const C_FEATURE_MACROS: &[&str] = &[
    "-D_POSIX_C_SOURCE=200809L",
    "-D_DARWIN_C_SOURCE",
    "-D_DEFAULT_SOURCE",
    // The XSI half, which POSIX 2008 does not imply: `posix_openpt`,
    // `grantpt`, `unlockpt` and `ptsname` are all behind it, and `pty.c` is
    // four undeclared identifiers without it. Here rather than at the top of
    // that one file for the reason the list exists at all -- a feature macro
    // the build path knows and the ABI check does not is how `poll.c` came to
    // compile in one and not the other.
    "-D_XOPEN_SOURCE=700",
];

/// What `process.version` and `process.versions` answer, from the one place
/// this project's version is written.
///
/// A literal in `rt.h` would be a second
/// copy of it, and `object_cache` hashes the flags, so changing the version
/// rebuilds the unit that reads it.
pub fn version_define() -> String {
    format!("-DTSLLVM_VERSION=\"{}\"", env!("CARGO_PKG_VERSION"))
}

/// The node this compiler answers `process.versions.node` with.
///
/// A compatibility claim rather than a boast: the version whose API surface a
/// program may expect here, which is how such a program asks whether that
/// surface is present rather than whose binary is running. It is a floor a
/// cross-runtime library reads to pick its node branch, and answering
/// `undefined`, which this used to, sent every one of them into the browser
/// branch, which is the surface supported least here.
///
/// It sits above bun's and deno's own claim, which is still `26.3.0`: this
/// compiler's node surface has moved past that, so the claim moves with it
/// rather than being pinned to whatever the other two report. A floor check
/// against it still passes for anything `26.3` or older.
///
/// It is the version `mise.toml` pins for `just conformance`, so the surface
/// claimed is the one every fixture is compared against. The toolchain reads
/// the pin and the compiler reads this, so moving one means moving the other.
pub const NODE_COMPAT: &str = "26.10.0";

pub fn node_version_define() -> String {
    format!("-DTSLLVM_NODE_VERSION=\"{NODE_COMPAT}\"")
}

/// Everything that reaches the C and does not depend on a flag the caller
/// passed.
///
/// Every caller must agree about this exactly, because it is most of the
/// cache key: a difference here fills a directory nothing will ever look in.
pub fn base_cflags(opt: &str) -> Vec<String> {
    let mut cflags: Vec<String> = vec![
        opt.to_string(),
        // The runtime is compiled with the C standard pinned and every warning
        // that has ever caught something here turned on. Without `-std` it was
        // whatever the toolchain happened to default to, so a compiler upgrade
        // could change the language under it.
        "-std=c23".into(),
    ];
    cflags.extend(C_FEATURE_MACROS.iter().map(|s| (*s).to_string()));
    cflags.push(version_define());
    cflags.push(node_version_define());
    cflags.extend(C_WARNINGS.iter().map(|s| (*s).to_string()));
    // C has no exceptions, so clang marks every function in the runtime
    // `nounwind`. Under LTO that is fatal rather than untidy: `ts_throw`
    // inlines into its caller, the caller inherits the claim, and LLVM deletes
    // the unwind edge of every `invoke` reaching it, which deletes the cleanup
    // pads and the releases in them. The throw then reports itself uncaught.
    // This says what is true, that an exception passes through the runtime.
    cflags.push("-fexceptions".into());
    cflags.push("-fno-math-errno".into());
    // A section per function and per object, so `--gc-sections` can strip what
    // a program does not reach.
    //
    // Under LTO this changes nothing: the whole runtime is one module by then
    // and the optimiser has already dropped it. Without LTO it is the whole
    // difference, because the linker takes an archive member whole: a hello
    // world was 1,885,672 bytes in a default build and 17,824 in a release
    // one, and every byte of the gap was BoringSSL arriving behind one symbol
    // in `crypto.c`. BoringSSL has carried these flags since it was vendored,
    // for the same reason and with the same number beside it.
    cflags.push("-ffunction-sections".into());
    cflags.push("-fdata-sections".into());
    cflags
}

/// The runtime, compiled once per distinct set of flags and reused after that.
///
/// Two thirds of every build used to be recompiling four thousand lines of C
/// that had not changed, which the test suites pay several hundred times over.
/// Under `-flto` an object is a bitcode wrapper, so the optimiser is handed
/// exactly what it was handed when the sources went in directly and the output
/// is byte for byte the same.
///
/// The key is the whole correctness argument. It covers the compiler binary,
/// every flag that reaches the C, and the bytes of every runtime source and
/// header. Miss one of those and a build links a stale runtime against fresh
/// IR, which is a wrong answer rather than a slow build.
/// Deterministic identity for a standard host runtime archive that can be
/// served from a prebuilt sysroot or prebuilt cache without invoking `clang`.
pub struct PrebuiltRuntime<'a> {
    pub opt: &'a str,
    pub lto: crate::options::Lto,
    pub rc_check: bool,
    pub stats: bool,
    pub canvas: bool,
    pub fips_module: bool,
    pub sanitize: bool,
    pub custom_cflags: bool,
}

/// Writes a deterministic static archive (`.a`) in-process via LLVM's
/// `writeArchive` when available, falling back to `ar` / `llvm-ar` otherwise.
fn create_archive(archive: &Path, objects: &[PathBuf], tc: &Toolchain) {
    if llvm_backend::available() {
        let is_darwin = match tc.target.as_deref() {
            Some(t) => t.contains("apple") || t.contains("darwin") || t.contains("macos"),
            None => cfg!(target_os = "macos"),
        };
        let kind = if is_darwin {
            llvm_backend::ArchiveKind::Darwin
        } else {
            llvm_backend::ArchiveKind::Gnu
        };
        if let Err(e) = llvm_backend::write_archive(archive, objects, kind) {
            fail(&format!("LLVM failed to write archive {}: {e}", archive.display()));
        }
        return;
    }
    let status = tc.archiver().arg("rcs").arg(archive).args(objects).status();
    match status {
        Ok(s) if s.success() => {}
        Ok(_) => fail("ar failed to archive the runtime"),
        Err(e) => fail(&format!("could not run ar: {e}")),
    }
}

/// Resolves all modular runtime archives (for tests or full sysroot builds).
pub fn runtime_objects(
    cflags: &[String],
    opt_level: &str,
    sanitize: bool,
    sanitize_flags: &[&str],
    fips_module: bool,
    canvas: bool,
    prebuilt: Option<&PrebuiltRuntime<'_>>,
    tc: &Toolchain,
) -> Vec<PathBuf> {
    runtime_objects_for(
        cflags,
        opt_level,
        sanitize,
        sanitize_flags,
        fips_module,
        canvas,
        prebuilt,
        &Component::ALL,
        None,
        tc,
    )
}

/// Resolves and (on cache miss) builds ONLY the modular runtime component
/// archives in `components`.
///
/// Each component is checked against the `rustc`-style sysroot first (zero
/// external `clang`/`ar`/`nasm` on hit), then the per-component archive cache,
/// and only on a miss compiles the units belonging to that component alone.
#[expect(clippy::too_many_arguments)]
pub fn runtime_objects_for(
    cflags: &[String],
    opt_level: &str,
    sanitize: bool,
    sanitize_flags: &[&str],
    fips_module: bool,
    canvas: bool,
    prebuilt: Option<&PrebuiltRuntime<'_>>,
    components: &[Component],
    extra_sysroot_out: Option<&Path>,
    tc: &Toolchain,
) -> Vec<PathBuf> {
    let phase = std::env::var_os("TSLLVM_PHASES").is_some();
    let mut resolved: Vec<(Component, Option<PathBuf>)> = components
        .iter()
        .copied()
        .map(|comp| {
            let hit = prebuilt.and_then(|p| sysroot::find_component_archive(comp, p, tc));
            if let (Some(archive), Some(p), Some(out)) = (&hit, prebuilt, extra_sysroot_out) {
                sysroot::publish_component_archive(archive, comp, p, tc, Some(out));
            }
            (comp, hit)
        })
        .collect();

    let needs_build = resolved.iter().any(|(_, hit)| hit.is_none());
    let all_units = if needs_build {
        Some(runtime_units(cflags, opt_level, sanitize, sanitize_flags, fips_module, canvas, tc))
    } else {
        None
    };

    let mut out_archives: Vec<(Component, PathBuf)> = Vec::with_capacity(resolved.len());
    for (comp, hit) in &mut resolved {
        if let Some(path) = hit.take() {
            out_archives.push((*comp, path));
            continue;
        }
        let units = all_units.as_ref().expect("computed when any component misses");
        let comp_units: Vec<&Unit> = units.iter().filter(|u| u.component() == *comp).collect();
        if comp_units.is_empty() {
            continue;
        }
        let archive = build_component_archive(*comp, &comp_units, prebuilt, extra_sysroot_out, tc);
        out_archives.push((*comp, archive));
    }

    if phase {
        let names: Vec<&str> = out_archives.iter().map(|(c, _)| c.name()).collect();
        eprintln!("  runtime components: [{}]", names.join(", "));
    }

    // `net` and `tls` mutually reference each other (`http.c` <-> `tls.c`).
    // Repeating `net` after `tls` guarantees single-pass linkers (GNU ld,
    // wasm-ld, ld64) resolve every symbol without `--start-group`.
    let mut result: Vec<PathBuf> = Vec::with_capacity(out_archives.len() + 1);
    let mut net_path: Option<PathBuf> = None;
    for (comp, path) in out_archives {
        if comp == Component::Net {
            net_path = Some(path.clone());
        }
        result.push(path);
        if comp == Component::Tls
            && let Some(ref np) = net_path
        {
            result.push(np.clone());
        }
    }
    result
}

fn build_component_archive(
    comp: Component,
    comp_units: &[&Unit],
    prebuilt: Option<&PrebuiltRuntime<'_>>,
    extra_sysroot_out: Option<&Path>,
    tc: &Toolchain,
) -> PathBuf {
    let tag = comp.name();
    let archive_name = comp.archive_name();
    let (vendor_units, own_units): (Vec<&Unit>, Vec<&Unit>) =
        comp_units.iter().copied().partition(|u| u.vendored);
    let v_tag = format!("v-{tag}");
    let p_tag = format!("p-{tag}");
    let vendor_dir = (!vendor_units.is_empty())
        .then(|| object_key(&vendor_units, &v_tag, env!("TSLLVM_VENDOR_KEY"), tc));
    let own_dir = (!own_units.is_empty())
        .then(|| object_key(&own_units, &p_tag, env!("TSLLVM_NATIVE_KEY"), tc));

    let v_name = vendor_dir
        .as_ref()
        .and_then(|d| d.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "none".into());
    let p_name = own_dir
        .as_ref()
        .and_then(|d| d.file_name())
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "none".into());
    let stem = format!("c-{tag}-{v_name}-{p_name}");
    let cache = cache_root().join("archives").join(stem);
    let archive = cache.join(&archive_name);

    if archive.is_file() {
        touch(&cache);
        if let Some(p) = prebuilt {
            sysroot::publish_component_archive(&archive, comp, p, tc, extra_sysroot_out);
        }
        return archive;
    }

    let archives = cache_root().join("archives");
    sweep_stale(&archives, ARCHIVE_STALE);
    bound_size(&archives, ARCHIVE_BUDGET);

    let vendor_dir = vendor_dir.map(|d| object_cache(d, &vendor_units, tc));
    let own_dir = own_dir.map(|d| object_cache(d, &own_units, tc));

    let staging = cache.with_extension(format!("{}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&staging) {
        fail(&format!("creating {}: {e}", staging.display()));
    }
    let objects: Vec<PathBuf> = comp_units
        .iter()
        .map(|u| {
            if u.vendored {
                vendor_dir.as_ref().expect("vendor dir").join(&u.obj)
            } else {
                own_dir.as_ref().expect("own dir").join(&u.obj)
            }
        })
        .collect();
    let staged_archive = staging.join(&archive_name);
    create_archive(&staged_archive, &objects, tc);
    let _ = std::fs::create_dir_all(cache.parent().unwrap_or(&cache));
    if std::fs::rename(&staging, &cache).is_err() && !archive.is_file() {
        if let Some(p) = prebuilt {
            sysroot::publish_component_archive(&staged_archive, comp, p, tc, extra_sysroot_out);
        }
        return staged_archive;
    }
    if let Some(p) = prebuilt {
        sysroot::publish_component_archive(&archive, comp, p, tc, extra_sysroot_out);
    }
    archive
}

/// The program's own module, assembled once per distinct module.
///
/// This compiler is whole program on purpose: escape analysis, the
/// representation fixpoint and devirtualisation each need every call site, so
/// there is no per-file object to cache and this is not one. What it is keyed
/// on is the module the emitter produced, which is the only thing the assembly
/// depends on. Editing a comment, a type annotation, a piece of formatting or
/// a body nothing reaches leaves that module identical, and the whole-program
/// cache above it does not: that one is keyed on every source the loader
/// reached, so any of those rebuilds and relinks.
///
/// It is worth having because assembling is where a build's time goes.
/// Measured on a twenty-file suite against `node:test`, 250 ms of a 300 ms
/// build; the link that follows is 34.
///
/// Content addressed, so there is no lock. Two builds racing on one key write
/// the same bytes and the rename settles which copy stays; what a lock would
/// save is one duplicated assembly, and what it would cost is every build in
/// every worktree waiting out a directory some cancelled run left behind.
/// Each piece of the module as an object, assembled at once and each kept
/// under a key of its own.
///
/// The key being one piece rather than the whole module is worth more than it
/// sounds: a piece whose text did not change is a piece already on disk, so an
/// edit reaching one of eight reassembles one of eight.
pub fn program_objects(
    dir: &Path,
    chunks: &[String],
    flags: &[String],
    tc: &Toolchain,
) -> Vec<PathBuf> {
    let cache = cache_root().join("modules");
    // Whatever a previous run abandoned, and whatever nobody has wanted for an
    // hour. One object is up to a few megabytes and a session compiles
    // hundreds of distinct modules, so this is bounded by age the way the
    // runtime's objects are.
    sweep_paced(&cache, MODULE_STALE);
    if let Err(e) = std::fs::create_dir_all(&cache) {
        fail(&format!("creating {}: {e}", cache.display()));
    }

    let mut objects: Vec<PathBuf> = Vec::with_capacity(chunks.len());
    let mut running: Vec<(usize, PathBuf, std::process::Child)> = Vec::new();
    for (i, text) in chunks.iter().enumerate() {
        let key = module_key(text, flags, tc);
        let object = cache.join(format!("{key}.o"));
        objects.push(object.clone());
        if object.is_file() {
            touch(&object);
            continue;
        }
        let ll = dir.join(format!("out{i}.ll"));
        if let Err(e) = std::fs::write(&ll, text) {
            fail(&format!("writing {}: {e}", ll.display()));
        }
        let staging = cache.join(format!("{key}.{}.o", std::process::id()));
        match tc
            .command(false)
            .args(flags)
            .arg("-c")
            .arg(&ll)
            .arg("-o")
            .arg(&staging)
            .spawn()
        {
            Ok(child) => running.push((i, staging, child)),
            Err(e) => fail(&format!("could not run clang: {e}")),
        }
    }
    for (i, staging, mut child) in running {
        match child.wait() {
            Ok(s) if s.success() => {}
            Ok(_) => fail("clang failed to assemble the module"),
            Err(e) => fail(&format!("could not wait for clang: {e}")),
        }
        // Another build may have won the race, in which case its object is as
        // good as this one: the key is the content. A rename that fails leaves
        // this copy where the sweep will find it, and the link uses it as it
        // stands.
        if std::fs::rename(&staging, &objects[i]).is_err() && !objects[i].is_file() {
            objects[i] = staging;
        }
    }
    objects
}

/// Effective cgroup v2 memory limit in bytes on Linux, if finite.
/// Checks both `/sys/fs/cgroup/memory.max` (namespaced containers) and the
/// process's own cgroup hierarchy from `/proc/self/cgroup` (e.g. `systemd-run
/// -p MemoryMax=4G`), returning the tightest finite limit.
#[cfg(target_os = "linux")]
fn cgroup_memory_limit() -> Option<u64> {
    let parse_max = |path: &Path| -> Option<u64> {
        let raw = std::fs::read_to_string(path).ok()?;
        let s = raw.trim();
        if s.is_empty() || s == "max" {
            return None;
        }
        s.parse::<u64>().ok()
    };
    let root = Path::new("/sys/fs/cgroup");
    let mut best = parse_max(&root.join("memory.max"));
    if let Ok(cg) = std::fs::read_to_string("/proc/self/cgroup") {
        for line in cg.lines() {
            if let Some(rel) = line.strip_prefix("0::") {
                let rel = rel.trim().trim_start_matches('/');
                let mut cur = if rel.is_empty() { root.to_path_buf() } else { root.join(rel) };
                while cur.starts_with(root) && cur != root {
                    if let Some(limit) = parse_max(&cur.join("memory.max")) {
                        best = Some(best.map_or(limit, |b| b.min(limit)));
                    }
                    if !cur.pop() {
                        break;
                    }
                }
            }
        }
    }
    best
}

#[cfg(not(target_os = "linux"))]
fn cgroup_memory_limit() -> Option<u64> {
    None
}

/// Compiles each module shard directly in-process via `llvm-backend`.
///
/// Parallelised across worker threads with zero temporary `.ll` files and zero
/// `clang` subprocesses, reusing the same content-addressed object cache.
/// Takes ownership of `chunks` so each shard's IR text is freed as soon as LLVM
/// finishes compiling it.
pub fn program_objects_llvm(
    chunks: Vec<String>,
    opts: &llvm_backend::CodegenOpts,
) -> Vec<PathBuf> {
    llvm_backend::init();
    let cache = cache_root().join("modules");
    sweep_paced(&cache, MODULE_STALE);
    if let Err(e) = std::fs::create_dir_all(&cache) {
        fail(&format!("creating {}: {e}", cache.display()));
    }

    let mut objects: Vec<PathBuf> = Vec::with_capacity(chunks.len());
    let mut pending: Vec<(usize, String, PathBuf)> = Vec::new();
    for (i, text) in chunks.into_iter().enumerate() {
        let key = module_key_llvm(&text, opts);
        let object = cache.join(format!("{key}.o"));
        objects.push(object.clone());
        if object.is_file() {
            touch(&object);
            drop(text);
            continue;
        }
        let staging = cache.join(format!("{key}.{}.o", std::process::id()));
        pending.push((i, text, staging));
    }

    let phase = std::env::var_os("TSLLVM_PHASES").is_some();
    let mut stats_all: Vec<llvm_backend::CompileStats> = Vec::with_capacity(pending.len());
    if pending.len() == 1 {
        let (i, mut text, staging) = pending.remove(0);
        let sz = text.len();
        // Append an explicit NUL terminator so `tsllvm_compile_ir` can wrap the
        // buffer zero-copy while satisfying `LLLexer`'s NUL-terminator invariant.
        text.push('\0');
        let res = llvm_backend::compile_ir_timed(&text, &staging, opts);
        drop(text);
        if sz >= 8 * 1024 * 1024 {
            llvm_backend::elf_link::trim_heap();
        }
        match res {
            Ok(st) => stats_all.push(st),
            Err(e) => fail(&format!("LLVM failed to assemble the module: {e}")),
        }
        if std::fs::rename(&staging, &objects[i]).is_err() && !objects[i].is_file() {
            objects[i] = staging;
        }
    } else if !pending.is_empty() {
        // Schedule the largest shards first (LPT) so straggler CGUs start at t=0,
        // bounded by a dynamic in-flight IR byte budget so mega-shards do not
        // expand concurrently in LLVM and spike RSS.
        const DEFAULT_BYTE_BUDGET: usize = 160 * 1024 * 1024;
        const CGROUP_CAP_THRESHOLD: u64 = 6 * 1024 * 1024 * 1024;
        const LARGE_IR_THRESHOLD: usize = 20 * 1024 * 1024;
        const TRIM_THRESHOLD: usize = 8 * 1024 * 1024;
        type QueueState = (std::collections::VecDeque<(usize, String, PathBuf)>, usize);
        struct ActiveBudget<'a> {
            state: &'a std::sync::Mutex<QueueState>,
            cv: &'a std::sync::Condvar,
            sz: usize,
        }
        impl Drop for ActiveBudget<'_> {
            fn drop(&mut self) {
                let mut guard = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.1 = guard.1.saturating_sub(self.sz);
                drop(guard);
                self.cv.notify_all();
            }
        }

        let total_ir_bytes: usize = pending.iter().map(|(_, text, _)| text.len()).sum();
        let (byte_budget, worker_cap) = match cgroup_memory_limit() {
            Some(limit) if limit <= CGROUP_CAP_THRESHOLD => {
                // Scale proportionally (`4 GiB` -> `64 MiB`), floored at `16 MiB`.
                let budget = usize::try_from(limit / 64)
                    .unwrap_or(DEFAULT_BYTE_BUDGET)
                    .clamp(16 * 1024 * 1024, DEFAULT_BYTE_BUDGET);
                let cap = if total_ir_bytes > LARGE_IR_THRESHOLD { 4 } else { 8 };
                (budget, cap)
            }
            _ => (DEFAULT_BYTE_BUDGET, 8),
        };

        pending.sort_unstable_by_key(|a| std::cmp::Reverse(a.1.len()));
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        let max_workers = cores.min(pending.len()).clamp(1, worker_cap);
        let state = std::sync::Mutex::new((std::collections::VecDeque::from(pending), 0usize));
        let cv = std::sync::Condvar::new();
        let state_ref = &state;
        let cv_ref = &cv;
        let results: Vec<(usize, PathBuf, Result<llvm_backend::CompileStats, String>)> =
            std::thread::scope(|s| {
                let handles: Vec<_> = std::iter::repeat_with(|| {
                        s.spawn(move || {
                            let mut local = Vec::new();
                            loop {
                                let item = {
                                    let mut guard = state_ref
                                        .lock()
                                        .unwrap_or_else(std::sync::PoisonError::into_inner);
                                    loop {
                                        let Some(front) = guard.0.front() else {
                                            break None;
                                        };
                                        let sz = front.1.len();
                                        if guard.1 == 0 || guard.1.saturating_add(sz) <= byte_budget {
                                            let Some(popped) = guard.0.pop_front() else {
                                                break None;
                                            };
                                            guard.1 = guard.1.saturating_add(sz);
                                            break Some((popped, sz));
                                        }
                                        guard = cv_ref
                                            .wait(guard)
                                            .unwrap_or_else(std::sync::PoisonError::into_inner);
                                    }
                                };
                                let Some(((i, mut text, staging), sz)) = item else { break };
                                let budget = ActiveBudget { state: state_ref, cv: cv_ref, sz };
                                text.push('\0');
                                let res = llvm_backend::compile_ir_timed(&text, &staging, opts);
                                drop(text);
                                if sz >= TRIM_THRESHOLD {
                                    llvm_backend::elf_link::trim_heap();
                                }
                                drop(budget);
                                local.push((i, staging, res));
                            }
                            local
                        })
                    })
                    .take(max_workers)
                    .collect();
                let mut out = Vec::new();
                for h in handles {
                    let group = h
                        .join()
                        .unwrap_or_else(|_| fail("LLVM codegen worker thread panicked"));
                    out.extend(group);
                }
                out
            });
        for (i, staging, res) in results {
            match res {
                Ok(st) => stats_all.push(st),
                Err(e) => {
                    let _ = std::fs::remove_file(&staging);
                    fail(&format!("LLVM failed to assemble the module: {e}"));
                }
            }
            if std::fs::rename(&staging, &objects[i]).is_err() && !objects[i].is_file() {
                objects[i] = staging;
            }
        }
    }
    if phase && !stats_all.is_empty() {
        let sum_parse: u64 = stats_all.iter().map(|s| s.parse_us).sum();
        let sum_opt: u64 = stats_all.iter().map(|s| s.opt_us).sum();
        let sum_emit: u64 = stats_all.iter().map(|s| s.emit_us).sum();
        let max_parse: u64 = stats_all.iter().map(|s| s.parse_us).max().unwrap_or(0);
        let max_opt: u64 = stats_all.iter().map(|s| s.opt_us).max().unwrap_or(0);
        let max_emit: u64 = stats_all.iter().map(|s| s.emit_us).max().unwrap_or(0);
        eprintln!(
            "  codegen breakdown ({} compiled, cpu_sum / max_shard): parse={}/{} ms, opt={}/{} ms, emit={}/{} ms",
            stats_all.len(),
            sum_parse / 1000,
            max_parse / 1000,
            sum_opt / 1000,
            max_opt / 1000,
            sum_emit / 1000,
            max_emit / 1000,
        );
    }
    objects
}

fn module_key_llvm(text: &str, opts: &llvm_backend::CodegenOpts) -> String {
    use std::hash::{Hash, Hasher};

    let mut h = std::collections::hash_map::DefaultHasher::new();
    "llvm-backend-v1".hash(&mut h);
    llvm_backend::llvm_version().hash(&mut h);
    opts.triple.hash(&mut h);
    opts.cpu.hash(&mut h);
    opts.features.hash(&mut h);
    opts.opt.hash(&mut h);
    opts.lto.hash(&mut h);
    opts.pic.hash(&mut h);
    opts.function_sections.hash(&mut h);
    opts.data_sections.hash(&mut h);
    opts.o3_extra_tuning.hash(&mut h);
    text.len().hash(&mut h);
    text.hash(&mut h);
    format!("l-{:016x}", h.finish())
}

/// How many pieces to divide a module into.
///
/// One below a size where dividing pays for itself: each piece re-reads the
/// type definitions and the `declare` lines, which is a few milliseconds it
/// would otherwise not spend, and a module small enough is over before that
/// matters. Above it, one piece per core up to eight, which measured 5.7x on
/// the suite's module where sixteen measured 7.0 and asked half again as much
/// of the machine.
pub fn shard_count(ir: &str) -> usize {
    const FLOOR: usize = 256 * 1024;
    if ir.len() < FLOOR {
        return 1;
    }
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    (ir.len() / (FLOOR / 2)).min(cores).clamp(1, 8)
}

/// Shard count for in-process `llvm-backend` threads.
///
/// In-process workers share address space with zero subprocess spawn overhead
/// and therefore scale cleanly past 8 on large modules (`upm`, `tsc-ts`).
pub fn shard_count_llvm(ir: &str) -> usize {
    const FLOOR: usize = 256 * 1024;
    if ir.len() < FLOOR {
        return 1;
    }
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let max_shards = if ir.len() >= 32 * 1024 * 1024 {
        32
    } else if ir.len() >= 8 * 1024 * 1024 {
        24
    } else if ir.len() >= 2 * 1024 * 1024 {
        16
    } else {
        8
    };
    (ir.len() / (FLOOR / 2)).min(cores).clamp(1, max_shards)
}

/// What one piece of a module is keyed on: the piece, the flags that reach the
/// assembly, and which compiler is doing it.
fn module_key(text: &str, flags: &[String], tc: &Toolchain) -> String {
    use std::hash::{Hash, Hasher};

    let mut h = std::collections::hash_map::DefaultHasher::new();
    // The same parts `object_key` covers and for the same reason: a toolchain
    // upgrade has to move the key, or a build links an object an older clang
    // produced.
    tc.hash_into(&mut h);
    flags.hash(&mut h);
    text.len().hash(&mut h);
    text.hash(&mut h);
    format!("m-{:016x}", h.finish())
}

/// Where a set of objects lives, by a key that is their contents.
///
/// The key covers the toolchain, semantic flags, unit names, and a content
/// identity computed while packing the compiler. Vendor objects depend on
/// vendor input; project objects also depend on vendor headers. TypeScript
/// libraries shipped in the same pack do not invalidate native objects.
/// Extraction paths are normalized together with the source paths seen by
/// the C compiler, so moving an unchanged partition preserves its identity.
///
/// Answering without building is what lets the caller ask for the archive
/// first. The archive's name is made of these two keys and nothing else, so it
/// is knowable before a single object exists, and the objects are only ever
/// wanted to make one.
pub(super) fn object_key(units: &[&Unit], tag: &str, content: &str, tc: &Toolchain) -> PathBuf {
    use std::hash::{Hash, Hasher};

    let mut h = std::collections::hash_map::DefaultHasher::new();
    tc.hash_into(&mut h);
    hash_units(units, &runtime_dir(), &mut h);
    content.hash(&mut h);
    cache_root().join("objects").join(format!("{tag}-{:016x}", h.finish()))
}

fn hash_units(units: &[&Unit], root: &Path, hash: &mut impl std::hash::Hasher) {
    use std::hash::Hash;
    let mapping = super::units::source_prefix_map(root);
    for unit in units {
        unit.name.hash(hash);
        unit.obj.hash(hash);
        unit.cxx.hash(hash);
        unit.flags.len().hash(hash);
        for flag in &unit.flags {
            if flag == &mapping {
                0u8.hash(hash);
            } else if let Some(path) = flag.strip_prefix("-I")
                && let Ok(relative) = Path::new(path).strip_prefix(root)
            {
                1u8.hash(hash);
                relative.hash(hash);
            } else {
                // Macro values and other arbitrary strings are semantic input,
                // even when they happen to contain the extraction directory.
                2u8.hash(hash);
                flag.hash(hash);
            }
        }
    }
}

fn object_cache_hit(cache: &Path, units: &[&Unit]) -> bool {
    if !units.iter().all(|u| cache.join(&u.obj).is_file()) { return false; }
    // A hit is about to be used by the archiver. The next partition may
    // miss and sweep this same parent before archiving starts.
    touch(cache);
    true
}

/// The objects themselves, compiled if they are not already there.
///
/// Reached only when the archive made of them is missing, which is what makes
/// the lock below rare: on a machine that has built this runtime once, every
/// later build answers from the archive and never comes here at all.
pub(super) fn object_cache(cache: PathBuf, units: &[&Unit], tc: &Toolchain) -> PathBuf {
    if object_cache_hit(&cache, units) {
        return cache;
    }
    // Whatever a previous run abandoned, on the way past, and whatever nobody
    // has wanted for an hour. A staging directory is `<key>.<pid>` beside the
    // cache it was going to become. Swept here rather than on the way in
    // because this is the only path that adds one, and an hour is right for
    // an intermediate: what outlives it is the archive.
    if let Some(objects) = cache.parent() {
        sweep_stale(objects, std::time::Duration::from_secs(3600));
    }

    // One builder at a time, across processes. See `Heartbeat` for why the
    // holder says so while it works.
    //
    // The bound below is per process, and the gates run many of these at
    // once: `just conformance`, `just conformance` and the `sanitize` recipe each compile
    // as many programs in parallel as the machine has cores. On a cold cache
    // every one of them misses, so every one of them compiles the whole
    // runtime, and bounding each at the core count still asks for the core
    // count squared. Whoever creates this directory does the work and the rest
    // wait for what it produces, which also removes the duplicated work.
    let lock = cache.with_extension("lock");
    let mut held = std::fs::create_dir(&lock).ok().map(|()| Heartbeat::start(&lock));
    if held.is_none() {
        // Someone else holds the same key. Wait for their answer rather than
        // racing them for the memory, for as long as they keep saying they are
        // there: a holder that has gone quiet is one that has gone, and taking
        // the lock over is what stops a cancelled run in one worktree from
        // stalling every build in the next.
        loop {
            if object_cache_hit(&cache, units) {
                return cache;
            }
            if !lock.is_dir() {
                // The holder finished between the check above and this one, so
                // look once more before deciding to do the work again. Without
                // the second look fifteen waiters all lose that race at once,
                // which is most of the duplicated compiling this exists to
                // remove.
                if object_cache_hit(&cache, units) {
                    return cache;
                }
                break;
            }
            if let Some(h) = lock_steal(&lock) {
                held = Some(h);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    let staging = cache.with_extension(format!("{}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&staging) {
        let _ = std::fs::remove_dir_all(&lock);
        fail(&format!("creating {}: {e}", staging.display()));
    }

    // Several at once rather than one after another, but never more than the
    // machine has cores for. These are independent translation units and
    // nothing about one is needed to compile the next, so doing them in turn
    // was one core's worth of work on a machine with many; doing all of them
    // at once is worse, and the bound is what this got wrong.
    //
    // It used to spawn every unit and then wait, which was fine at the 41
    // units this had before a TLS stack was vendored. BoringSSL makes it 449,
    // and the gates run 32 builds at a time, so a cold cache asked for about
    // fourteen thousand concurrent clang processes. What that does on a
    // 60 GB machine is exhaust memory, take the OOM killer through the
    // session, and stop the machine: it did, three times.
    //
    // The longest unit is started first so the short ones fill in behind it.
    let mut order: Vec<usize> = (0..units.len()).collect();
    order.sort_by_key(|&i| {
        std::fs::metadata(&units[i].src).map(|m| std::cmp::Reverse(m.len())).ok()
    });
    let jobs = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
    let mut running: Vec<(usize, std::process::Child)> = Vec::new();
    let done = |slot: (usize, std::process::Child)| {
        let (i, mut child) = slot;
        match child.wait() {
            Ok(s) if s.success() => {}
            Ok(_) => {
                let _ = std::fs::remove_dir_all(&lock);
                let what = if units[i].asm { "nasm failed to assemble" } else { "clang failed to compile" };
                fail(&format!("{what} {}", units[i].src.display()))
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&lock);
                fail(&format!("could not wait for clang: {e}"))
            }
        }
    };
    for &i in &order {
        // Oldest first, which is the one most likely to have finished. Waiting
        // on it rather than polling keeps this loop off the processor.
        if running.len() >= jobs {
            done(running.remove(0));
        }
        let u = units[i];
        if u.flags.iter().any(|f| f == super::units::FUSED) {
            if let Err(e) = compile_fused(tc, u, &staging.join(&u.obj)) {
                let _ = std::fs::remove_dir_all(&lock);
                fail(&format!("clang failed to compile {}: {e}", u.src.display()))
            }
            continue;
        }
        let mut cmd = if u.asm {
            // From the runtime's root and by the unit's name, which is the
            // path the object's file symbol records, so an object is the same
            // bytes whichever extraction of the runtime assembled it.
            let mut c = std::process::Command::new(super::nasm::binary());
            c.current_dir(runtime_dir()).args(&u.flags).arg("-o").arg(staging.join(&u.obj)).arg(&u.name);
            c
        } else {
            let mut c = tc.command(u.cxx);
            c.args(&u.flags).args(vendor_include()).arg("-c").arg(&u.src).arg("-o").arg(staging.join(&u.obj));
            c
        };
        match cmd.spawn() {
            Ok(child) => running.push((i, child)),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&lock);
                fail(&format!("could not run clang: {e}"))
            }
        }
    }
    for slot in running {
        done(slot);
    }
    let _ = std::fs::create_dir_all(cache.parent().unwrap_or(&cache));
    let renamed = std::fs::rename(&staging, &cache).is_ok();
    // Released after the rename, so a waiter sees a finished cache rather than
    // a half-populated staging directory.
    drop(held);
    let _ = std::fs::remove_dir_all(&lock);
    if !renamed && !cache.is_dir() {
        return staging;
    }
    cache
}

/// A unit whose contracted multiply-adds are made exact fused ones.
///
/// Through the IR, because nothing on the command line says it: clang marks a
/// multiply and an add it may fuse as `llvm.fmuladd`, and a backend with no
/// FMA, WebAssembly's, splits every one. `llvm.fma` may not be split, and
/// lowers to the C library's `fma`, which is exact. So the fused points are
/// clang's own, the ones AArch64 fuses in hardware.
fn compile_fused(tc: &Toolchain, u: &Unit, obj: &Path) -> Result<(), String> {
    let ll = obj.with_extension("ll");
    let status = tc
        .command(u.cxx)
        .args(&u.flags)
        .args(vendor_include())
        .args(["-S", "-emit-llvm"])
        .arg(&u.src)
        .arg("-o")
        .arg(&ll)
        .status()
        .map_err(|e| e.to_string())?;
    if !status.success() {
        return Err("to IR".into());
    }
    let ir = std::fs::read_to_string(&ll).map_err(|e| e.to_string())?;
    let fused = ir.replace("@llvm.fmuladd.f64", "@llvm.fma.f64").replace("@llvm.fmuladd.f32", "@llvm.fma.f32");
    std::fs::write(&ll, fused).map_err(|e| e.to_string())?;
    let status = tc
        .command(false)
        .args(u.flags.iter().filter(|f| !f.starts_with("-std=")))
        .args(["-Wno-override-module", "-c"])
        .arg(&ll)
        .arg("-o")
        .arg(obj)
        .status()
        .map_err(|e| e.to_string())?;
    let _ = std::fs::remove_file(&ll);
    if status.success() { Ok(()) } else { Err("from IR".into()) }
}

/// The program's own copy of ICU's data, sliced to what it reaches.
///
/// `None` where the program reaches no `Intl` at all, which is nearly all of
/// them: the object is 31.6 MB before slicing and nothing links it by
/// accident, the archive member holding the binding not being taken either.
///
/// The slice is written into the program's build directory under the name ICU
/// gave the package, because `icudata.S` includes it by that name and because
/// ICU derives an item's expected prefix from it. The assembly is the vendored
/// one, compiled here rather than in the shared archive: the code is the same
/// for every program and the data is not.
pub fn icu_data_object(
    dir: &Path,
    ir: &str,
    needs: &icu::Needs,
    asked: &IcuSlice,
    opt_level: &str,
    tc: &Toolchain,
) -> Option<PathBuf> {
    let surfaces = icu::Surfaces::of(ir);
    if !surfaces.any() {
        return None;
    }
    let source = runtime_dir().join("vendor/icu/data/icudt78l.dat");
    let bytes = std::fs::read(&source)
        .unwrap_or_else(|e| fail(&format!("reading {}: {e}", source.display())));
    let mut package = icu::Package::read(&bytes).unwrap_or_else(|e| fail(&e));
    let all: Vec<String> = package.items.iter().map(|i| i.name.clone()).collect();
    // What the call sites asked for, widened by what `--icu` named.
    let mut needs = needs.clone();
    let mut every = false;
    match asked {
        IcuSlice::Reached => {}
        // The world, which is what a program reading a tag out of a request
        // header wants and is the package ICU ships.
        IcuSlice::Full => every = true,
        IcuSlice::Named(tags) => {
            for t in tags {
                needs.saw(t);
            }
        }
    }
    let keep = if every {
        all.iter().cloned().collect()
    } else {
        // The root collation's rules as text, which only `getRules` reads and
        // no surface here has: a collator opens the compiled table. 243 KB of
        // every program that compares strings.
        package.drop_string("coll/root.res", "UCARules");
        package.closure(&icu::roots(&package, &needs, &surfaces, &all))
    };
    let sliced = package.write(&keep);
    if std::env::var_os("TSLLVM_ICU").is_some() {
        eprintln!(
            "icu: {} of {} items, {:.2} MB of {:.2}",
            keep.len(),
            all.len(),
            sliced.len() as f64 / 1_048_576.0,
            bytes.len() as f64 / 1_048_576.0
        );
        if std::env::var_os("TSLLVM_ICU_LIST").is_some() {
            for n in &keep {
                eprintln!("  {n}");
            }
        }
    }
    if let Some(keep_at) = std::env::var_os("TSLLVM_ICU_SAVE") {
        let _ = std::fs::write(PathBuf::from(keep_at), &sliced);
    }
    let obj = dir.join("icudata.o");
    if llvm_backend::available() && std::env::var_os("TSLLVM_USE_CLANG").is_none() {
        let triple = if let Some(w) = &tc.wasm {
            match (w.wasi, w.threads) {
                (crate::target::Wasi::P1, false) => "wasm32-unknown-wasip1".to_string(),
                (crate::target::Wasi::P1, true) => "wasm32-unknown-wasip1-threads".to_string(),
                (crate::target::Wasi::P2, _) => "wasm32-unknown-wasip2".to_string(),
                (crate::target::Wasi::P3, _) => "wasm32-unknown-wasip3".to_string(),
            }
        } else if let Some(t) = tc.target.as_deref() {
            let arch = t.split('-').next().unwrap_or("");
            if t.contains("-linux-musl") {
                format!("{arch}-unknown-linux-musl")
            } else if t.contains("-linux-gnu") {
                format!("{arch}-unknown-linux-gnu")
            } else {
                t.to_string()
            }
        } else {
            String::new()
        };
        if let Err(e) = llvm_backend::emit_data_object("icudt78_dat", &sliced, 16, &obj, &triple) {
            fail(&format!("could not emit ICU data object via LLVM: {e}"));
        }
        return Some(obj);
    }
    let data = dir.join("icudt78l.dat");
    std::fs::write(&data, &sliced)
        .unwrap_or_else(|e| fail(&format!("writing {}: {e}", data.display())));
    let asm = runtime_dir().join(ICU_DATA_UNIT);
    // The build directory first on the include path, so the `.incbin` finds
    // this program's package rather than the whole one beside the assembly.
    let status = tc
        .command(false)
        .arg(opt_level)
        .arg(format!("-I{}", dir.display()))
        .arg("-c")
        .arg(&asm)
        .arg("-o")
        .arg(&obj)
        .status();
    match status {
        Ok(s) if s.success() => Some(obj),
        _ => fail("could not assemble the ICU data for this program"),
    }
}

pub use crate::icu::IcuSlice;

#[cfg(test)]
mod tests {
    use super::*;
    use std::hash::Hasher;

    fn key(root: &str, extra: &str) -> u64 {
        let unit = Unit {
            src: Path::new(root).join("vendor/probe.c"),
            name: "vendor/probe.c".into(),
            obj: "vendor_probe.c.o".into(),
            flags: vec![format!("-I{root}/vendor"), super::super::units::source_prefix_map(Path::new(root)), extra.into()],
            vendored: true,
            cxx: false,
            asm: false,
        };
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        hash_units(&[&unit], Path::new(root), &mut hash);
        hash.finish()
    }

    #[test]
    fn runtime_object_key_ignores_extraction_location() {
        assert_eq!(key("/cache/runtime/one", "-O2"), key("/cache/runtime/two", "-O2"));
    }

    #[test]
    fn runtime_object_key_does_not_confuse_literal_paths_with_normalized_paths() {
        assert_ne!(key("/cache/runtime/one", "-I$runtime/vendor"), key("/cache/runtime/one", "-I/cache/runtime/one/vendor"));
    }

    #[test]
    fn runtime_object_key_preserves_semantic_flags() {
        assert_ne!(key("/cache/runtime/one", "-O1"), key("/cache/runtime/one", "-O2"));
        assert_ne!(key("/cache/runtime/one", "-I/external/a"), key("/cache/runtime/one", "-I/external/b"));
        assert_ne!(key("/cache/runtime/one", "-DNAME=/cache/runtime/one"), key("/cache/runtime/two", "-DNAME=/cache/runtime/two"));
    }
    #[test]
    fn reused_object_partition_survives_the_next_partition_sweep() {
        use std::time::{Duration, SystemTime, UNIX_EPOCH};
        let serial = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("tsllvm-object-hit-{}-{serial}", std::process::id()));
        let cache = root.join("vendor");
        std::fs::create_dir_all(&cache).unwrap();
        let unit = Unit {
            src: root.join("probe.c"), name: "probe.c".into(), obj: "probe.o".into(),
            flags: Vec::new(), vendored: true, cxx: false, asm: false,
        };
        std::fs::write(cache.join(&unit.obj), b"object").unwrap();
        let old = SystemTime::now() - Duration::from_secs(7200);
        std::fs::File::open(&cache).unwrap()
            .set_times(std::fs::FileTimes::new().set_modified(old)).unwrap();
        assert!(object_cache_hit(&cache, &[&unit]));
        // A project-cache miss sweeps the common parent after the vendor hit.
        sweep_stale(&root, Duration::from_secs(3600));
        let survived = cache.join(&unit.obj).is_file();
        std::fs::remove_dir_all(&root).unwrap();
        assert!(survived, "the project-cache sweep removed a reused vendor object");
    }

}
