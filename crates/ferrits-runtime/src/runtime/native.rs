//! Compilation, `-MD -MF` content-addressed caching, ABI verification, and
//! static archiving for declarative `[native]` packages.

use std::collections::{BTreeSet, HashMap};
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::{Mutex, OnceLock};

use ferrits_support::native_config::{DefineVal, ResolvedNativeGroup};

use super::pack::{sdk_include_dir, sdl_include_dir};
use crate::cache::{
    bound_size, cache_root, lock_steal, sweep_stale, touch, Heartbeat, ARCHIVE_BUDGET,
    ARCHIVE_STALE,
};
use crate::fail;
use crate::options::Lto;
use crate::toolchain::Toolchain;

/// Compilation options shared across all native packages in a single build.
pub struct NativeBuildOpts<'a> {
    pub opt: &'a str,
    pub lto: Lto,
    pub rc_check: bool,
    pub stats: bool,
    pub sanitize: bool,
    pub sanitize_flags: &'a [&'a str],
    pub cflags_user: &'a [String],
    pub tc: &'a Toolchain,
}

/// Linkable outputs produced by building all active `[native]` groups.
pub struct NativeBuildResult {
    /// Content-addressed static archives (`.a`) in consumer-before-provider order.
    pub archives: Vec<PathBuf>,
    /// Link flags (`-L`, `-l`, `-framework`, `pkg-config --libs`, `ldflags`) from packages.
    pub link_flags: Vec<String>,
    /// True if any active group requested `capabilities = ["window"]`.
    pub needs_window: bool,
    /// True if any group emitted LLVM bitcode with a toolchain whose LLVM major
    /// version differs from our in-process `llvm-backend` (requiring fallback
    /// from in-process LLD to `tc.command(false)`).
    pub bitcode_version_mismatch: bool,
    /// All resolved source files and local headers referenced by built groups.
    pub watched_files: Vec<PathBuf>,
}

/// One C symbol signature extracted from a native `.d.ts` binding file, checked
/// against `abi-headers` with `clang -fsyntax-only`.
pub struct AbiProbeFn {
    pub symbol: String,
    pub c_ret: String,
    /// Acceptable C parameter type spellings for each C ABI parameter.
    /// Most parameters have 1 exact spelling (e.g. `["int32_t"]`); `Slice(T)`
    /// and `RawPtr` allow both `T *` and `const T *`.
    pub c_params: Vec<Vec<String>>,
    pub ts_file: String,
    pub ts_line: u32,
}

/// Probes and caches the LLVM major version of the C compiler behind `tc`.
pub fn toolchain_llvm_major(tc: &Toolchain) -> Option<u32> {
    static CACHE: OnceLock<Mutex<HashMap<Vec<String>, Option<u32>>>> = OnceLock::new();
    let map = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = map.lock()
        && let Some(&cached) = guard.get(&tc.cc)
    {
        return cached;
    }
    let out = tc.command(false).arg("--version").output().ok()?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let major = parse_clang_major(&text);
    if let Ok(mut guard) = map.lock() {
        guard.insert(tc.cc.clone(), major);
    }
    major
}

fn parse_clang_major(version_text: &str) -> Option<u32> {
    // Matches "clang version 22.1.0", "Apple clang version 16.0.0",
    // "Debian clang version 19.1.7", etc.
    for line in version_text.lines() {
        if let Some(pos) = line.find("clang version ") {
            let rest = &line[pos + "clang version ".len()..];
            let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
            if let Ok(n) = digits.parse::<u32>() {
                return Some(n);
            }
        }
    }
    None
}

/// Returns true when compiling native LTO bitcode with `tc` would produce
/// bitcode from a different LLVM major version than in-process `llvm_backend`.
pub fn has_bitcode_version_mismatch(tc: &Toolchain) -> bool {
    if !llvm_backend::available() {
        return false;
    }
    let Some(backend_major) = llvm_backend::llvm_version()
        .split('.')
        .next()
        .and_then(|s| s.parse::<u32>().ok())
    else {
        return false;
    };
    match toolchain_llvm_major(tc) {
        Some(tc_major) => tc_major != backend_major,
        None => true,
    }
}

/// Builds all active `ResolvedNativeGroup`s into content-addressed static
/// archives and collects link flags and watched headers.
pub fn build_native_groups(
    groups: &[ResolvedNativeGroup],
    opts: &NativeBuildOpts<'_>,
) -> NativeBuildResult {
    let mut result = NativeBuildResult {
        archives: Vec::new(),
        link_flags: Vec::new(),
        needs_window: false,
        bitcode_version_mismatch: false,
        watched_files: Vec::new(),
    };
    if groups.is_empty() {
        return result;
    }

    let phase = std::env::var_os("FERRITS_PHASES").is_some();
    let t0 = std::time::Instant::now();
    let tc = opts.tc;
    let native_root = cache_root().join("native");
    let units_dir = native_root.join("units");
    let deps_dir = native_root.join("deps");
    let archives_dir = native_root.join("archives");
    for d in [&units_dir, &deps_dir, &archives_dir] {
        if let Err(e) = std::fs::create_dir_all(d) {
            fail(&format!("creating {}: {e}", d.display()));
        }
    }
    sweep_stale(&archives_dir, ARCHIVE_STALE);
    bound_size(&archives_dir, ARCHIVE_BUDGET);

    let bc_mismatch = opts.lto != Lto::Off && has_bitcode_version_mismatch(tc);
    let sdk_inc = sdk_include_dir();

    for group in groups {
        if let Some(msg) = &group.unsupported {
            fail(&format!("native package `{}`: {msg}", group.package_name));
        }

        let want_window = group.capabilities.contains("window");
        if want_window {
            if let Some(w) = &tc.wasm {
                if !w.browser {
                    fail(&format!(
                        "--target {}: native package `{}` requires capability `window`, which is not available on WASI",
                        w.name(),
                        group.package_name
                    ));
                }
            } else if tc.cross() {
                fail(&format!(
                    "--target {}: native package `{}` requires capability `window`, which needs a target SDL3 SDK",
                    tc.target.as_deref().unwrap_or("unknown"),
                    group.package_name
                ));
            } else {
                result.needs_window = true;
            }
        }

        let (pkg_cflags, pkg_libs) = resolve_pkg_config(group, tc);
        let group_lto = group.lto && opts.lto != Lto::Off;
        if group_lto && bc_mismatch {
            result.bitcode_version_mismatch = true;
        }

        if !group.sources.is_empty() {
            let (archive, watched) = build_group_archive(
                group,
                opts,
                &sdk_inc,
                want_window,
                &pkg_cflags,
                &units_dir,
                &deps_dir,
                &archives_dir,
            );
            result.archives.push(archive);
            result.watched_files.extend(watched);
        }

        // Collect link flags for this group.
        for dir in &group.lib_dirs {
            let abs = group.package_root.join(dir);
            result.link_flags.push(format!("-L{}", abs.display()));
        }
        for lib in &group.libs {
            if lib.starts_with('-') {
                result.link_flags.push(lib.clone());
            } else {
                result.link_flags.push(format!("-l{lib}"));
            }
        }
        if tc.wasm.is_none() && (!tc.cross() && cfg!(target_os = "macos") || tc.target.as_deref().is_some_and(|t| t.contains("darwin") || t.contains("macos"))) {
            for fw in &group.frameworks {
                result.link_flags.push("-framework".into());
                result.link_flags.push(fw.clone());
            }
        }
        result.link_flags.extend(pkg_libs);
        result.link_flags.extend(group.ldflags.iter().cloned());
    }

    result.watched_files.sort();
    result.watched_files.dedup();
    if phase {
        eprintln!(
            "  native packages ({} groups, {} archives): {} ms",
            groups.len(),
            result.archives.len(),
            t0.elapsed().as_millis()
        );
    }
    result
}

/// Runs compile-time C↔TS ABI verification for a native group that declared
/// `abi-headers`, using `clang -fsyntax-only` and content-addressed caching.
pub fn verify_native_abi(
    group: &ResolvedNativeGroup,
    probes: &[AbiProbeFn],
    opts: &NativeBuildOpts<'_>,
) {
    if group.abi_headers.is_empty() || probes.is_empty() {
        return;
    }
    let tc = opts.tc;
    let sdk_inc = sdk_include_dir();
    let want_window = group.capabilities.contains("window") && tc.wasm.is_none() && !tc.cross();
    let (pkg_cflags, _) = resolve_pkg_config(group, tc);

    let probe_src = generate_abi_probe_c(group, probes);
    let mut flags = common_preprocessor_flags(group, opts, &sdk_inc, want_window, &pkg_cflags);
    // Use C11+ so `_Generic`, `<stdint.h>`, `<stdbool.h>` are always available.
    if !group.cflags.iter().any(|f| f.starts_with("-std=")) {
        flags.push(format!("-std={}", group.c_std));
    }
    flags.extend(group.cflags.iter().cloned());
    flags.push("-fsyntax-only".into());
    flags.push("-Werror=incompatible-function-pointer-types".into());
    flags.push("-Werror=incompatible-pointer-types".into());
    flags.push("-Werror=implicit-function-declaration".into());
    flags.push("-Werror=int-conversion".into());

    let abi_dir = cache_root().join("native").join("abi");
    if let Err(e) = std::fs::create_dir_all(&abi_dir) {
        fail(&format!("creating {}: {e}", abi_dir.display()));
    }

    let mut bh = std::collections::hash_map::DefaultHasher::new();
    "native-abi-v1".hash(&mut bh);
    tc.hash_into(&mut bh);
    hash_normalized_flags(&flags, &group.package_root, &sdk_inc, &mut bh);
    probe_src.hash(&mut bh);
    let base_key = format!("{:016x}", bh.finish());
    let dep_file = abi_dir.join(format!("{base_key}.d"));

    if let Some(full_key) = depfile_full_key(
        &base_key,
        probe_src.as_bytes(),
        &dep_file,
        &group.package_root,
        &sdk_inc,
        &mut Vec::new(),
    ) {
        let ok_marker = abi_dir.join(format!("{full_key}.ok"));
        if ok_marker.is_file() {
            touch(&ok_marker);
            return;
        }
    }

    let pid = std::process::id();
    let probe_path = abi_dir.join(format!("probe-{base_key}-{pid}.c"));
    let staging_d = abi_dir.join(format!("probe-{base_key}-{pid}.d"));
    if let Err(e) = std::fs::write(&probe_path, &probe_src) {
        fail(&format!("writing ABI probe {}: {e}", probe_path.display()));
    }

    let output = tc
        .command(false)
        .args(&flags)
        .arg("-MD")
        .arg("-MF")
        .arg(&staging_d)
        .arg("-MT")
        .arg("abi")
        .arg(&probe_path)
        .output();

    let _ = std::fs::remove_file(&probe_path);
    match output {
        Ok(out) if out.status.success() => {
            if let Some(full_key) = depfile_full_key(
                &base_key,
                probe_src.as_bytes(),
                &staging_d,
                &group.package_root,
                &sdk_inc,
                &mut Vec::new(),
            ) {
                let _ = std::fs::rename(&staging_d, &dep_file);
                let ok_marker = abi_dir.join(format!("{full_key}.ok"));
                let _ = std::fs::write(&ok_marker, b"ok\n");
            } else {
                let _ = std::fs::remove_file(&staging_d);
            }
        }
        Ok(out) => {
            let _ = std::fs::remove_file(&staging_d);
            let stderr = String::from_utf8_lossy(&out.stderr);
            fail(&format!(
                "ABI mismatch between TypeScript native bindings and C headers in package `{}`:\n{}",
                group.package_name,
                stderr.trim()
            ));
        }
        Err(e) => {
            let _ = std::fs::remove_file(&staging_d);
            fail(&format!("could not run C compiler for ABI verification: {e}"));
        }
    }
}

fn generate_abi_probe_c(group: &ResolvedNativeGroup, probes: &[AbiProbeFn]) -> String {
    use std::fmt::Write as _;
    let mut out = String::from(
        "#include <stdint.h>\n\
         #include <stddef.h>\n\
         #include <stdbool.h>\n\
         #include <ferrits.h>\n",
    );
    for hdr in &group.abi_headers {
        let abs = group.package_root.join(hdr);
        let escaped = escape_c_string(&abs.to_string_lossy());
        let _ = writeln!(out, "#include \"{escaped}\"");
    }
    out.push('\n');

    for (idx, p) in probes.iter().enumerate() {
        let ts_file = escape_c_string(&p.ts_file);
        let _ = writeln!(out, "#line {} \"{ts_file}\"", p.ts_line.max(1));

        // Count parameters with multiple acceptable C spellings (e.g. `T *` vs `const T *`).
        let multi_count = p.c_params.iter().filter(|alts| alts.len() > 1).count();
        if multi_count == 0 {
            let params_str = if p.c_params.is_empty() {
                "void".to_string()
            } else {
                p.c_params
                    .iter()
                    .map(|alts| alts[0].as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            let _ = writeln!(
                out,
                "static {ret} (*const __ferrits_abi_{idx})({params_str}) = &{sym};",
                ret = p.c_ret,
                sym = p.symbol
            );
        } else if multi_count <= 4 {
            // Enumerate all const/mut combinations (<= 16 arms) in C11 `_Generic`.
            let combos = expand_param_combos(&p.c_params);
            let _ = writeln!(out, "static int __ferrits_abi_{idx}(void) {{");
            let _ = writeln!(out, "  return _Generic(&{sym},", sym = p.symbol);
            for (ci, combo) in combos.iter().enumerate() {
                let comma = if ci + 1 < combos.len() { "," } else { "" };
                let params_str = combo.join(", ");
                let _ = writeln!(out, "    {ret} (*)({params_str}): 0{comma}", ret = p.c_ret);
            }
            out.push_str("  );\n}\n");
        } else {
            // Many pointer/slice params: verify call-site compatibility + exact return type.
            let _ = writeln!(out, "static void __ferrits_abi_{idx}(void) {{");
            let mut call_args = Vec::with_capacity(p.c_params.len());
            for (pi, alts) in p.c_params.iter().enumerate() {
                let _ = writeln!(out, "  {} a{pi} = 0;", alts[0]);
                call_args.push(format!("a{pi}"));
            }
            if p.c_ret == "void" {
                let _ = writeln!(out, "  {}({});", p.symbol, call_args.join(", "));
            } else {
                let _ = writeln!(
                    out,
                    "  (void)_Generic(({}({})), {}: 0);",
                    p.symbol,
                    call_args.join(", "),
                    p.c_ret
                );
            }
            out.push_str("}\n");
        }
    }
    out
}

fn expand_param_combos(params: &[Vec<String>]) -> Vec<Vec<String>> {
    let mut acc: Vec<Vec<String>> = vec![Vec::with_capacity(params.len())];
    for alts in params {
        let mut next = Vec::with_capacity(acc.len() * alts.len());
        for prefix in &acc {
            for alt in alts {
                let mut row = prefix.clone();
                row.push(alt.clone());
                next.push(row);
            }
        }
        acc = next;
    }
    acc
}

fn escape_c_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            _ => out.push(c),
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UnitKind {
    C,
    Cxx,
    AsmGas,
    AsmNasm,
}

fn classify_unit(path: &Path) -> UnitKind {
    match path.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "cc" | "cpp" | "cxx" | "C" | "mm" => UnitKind::Cxx,
        "s" | "S" => UnitKind::AsmGas,
        "asm" => UnitKind::AsmNasm,
        _ => UnitKind::C,
    }
}

struct PreparedUnit {
    rel: PathBuf,
    src: PathBuf,
    kind: UnitKind,
    flags: Vec<String>,
    base_key: String,
    src_bytes: Vec<u8>,
    dep_file: PathBuf,
    cached_obj: Option<(PathBuf, String)>,
}

fn build_group_archive(
    group: &ResolvedNativeGroup,
    opts: &NativeBuildOpts<'_>,
    sdk_inc: &Path,
    want_window: bool,
    pkg_cflags: &[String],
    units_dir: &Path,
    deps_dir: &Path,
    archives_dir: &Path,
) -> (PathBuf, Vec<PathBuf>) {
    let tc = opts.tc;
    let common_pp = common_preprocessor_flags(group, opts, sdk_inc, want_window, pkg_cflags);
    let mut watched: Vec<PathBuf> = Vec::new();
    let mut prepared: Vec<PreparedUnit> = Vec::with_capacity(group.sources.len());

    for rel in &group.sources {
        let src = group.package_root.join(rel);
        let src_bytes = match std::fs::read(&src) {
            Ok(b) => b,
            Err(e) => fail(&format!(
                "native package `{}`: reading source {}: {e}",
                group.package_name,
                src.display()
            )),
        };
        watched.push(src.clone());
        let kind = classify_unit(&src);
        let flags = unit_compile_flags(group, opts, &common_pp, kind, sdk_inc);

        let mut bh = std::collections::hash_map::DefaultHasher::new();
        "native-unit-v1".hash(&mut bh);
        tc.hash_into(&mut bh);
        rel.hash(&mut bh);
        (kind as u8).hash(&mut bh);
        hash_normalized_flags(&flags, &group.package_root, sdk_inc, &mut bh);
        let base_key = format!("{:016x}", bh.finish());
        let dep_file = deps_dir.join(format!("{base_key}.d"));

        let cached_obj = if kind == UnitKind::AsmNasm {
            let full_key = hash_bytes_key(&base_key, &src_bytes);
            let obj = units_dir.join(format!("{full_key}.o"));
            if obj.is_file() {
                touch(&obj);
                Some((obj, full_key))
            } else {
                None
            }
        } else {
            depfile_full_key(
                &base_key,
                &src_bytes,
                &dep_file,
                &group.package_root,
                sdk_inc,
                &mut watched,
            )
            .and_then(|full_key| {
                let obj = units_dir.join(format!("{full_key}.o"));
                if obj.is_file() {
                    touch(&obj);
                    Some((obj, full_key))
                } else {
                    None
                }
            })
        };

        prepared.push(PreparedUnit {
            rel: rel.clone(),
            src,
            kind,
            flags,
            base_key,
            src_bytes,
            dep_file,
            cached_obj,
        });
    }

    // Compile cache misses in LPT order (largest source files first) bounded by cores.
    let mut misses: Vec<usize> = prepared
        .iter()
        .enumerate()
        .filter_map(|(i, u)| u.cached_obj.is_none().then_some(i))
        .collect();

    if !misses.is_empty() {
        misses.sort_by_key(|&i| std::cmp::Reverse(prepared[i].src_bytes.len()));
        compile_missing_units(group, &mut prepared, &misses, units_dir, sdk_inc, tc, &mut watched);
    }

    // Assemble deterministic content-addressed static archive.
    let mut obj_paths: Vec<PathBuf> = Vec::with_capacity(prepared.len());
    let mut ah = std::collections::hash_map::DefaultHasher::new();
    "native-archive-v1".hash(&mut ah);
    group.name.hash(&mut ah);
    let is_darwin = is_darwin_target(tc);
    is_darwin.hash(&mut ah);
    for u in &prepared {
        let (obj, full_key) = u.cached_obj.as_ref().expect("compiled or cached");
        u.rel.hash(&mut ah);
        full_key.hash(&mut ah);
        obj_paths.push(obj.clone());
    }
    let archive_key = format!(
        "n-{}-{:016x}.a",
        sanitize_stem(&group.name),
        ah.finish()
    );
    let archive = archives_dir.join(&archive_key);
    if archive.is_file() {
        touch(&archive);
        return (archive, watched);
    }

    let staging = archives_dir.join(format!("{archive_key}.{}.part", std::process::id()));
    create_archive(&staging, &obj_paths, tc);
    if std::fs::rename(&staging, &archive).is_err() && !archive.is_file() {
        fail(&format!("moving native archive into {}", archive.display()));
    }
    let _ = std::fs::remove_file(&staging);
    (archive, watched)
}

fn compile_missing_units(
    group: &ResolvedNativeGroup,
    prepared: &mut [PreparedUnit],
    misses: &[usize],
    units_dir: &Path,
    sdk_inc: &Path,
    tc: &Toolchain,
    watched: &mut Vec<PathBuf>,
) {
    let jobs = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
    let pid = std::process::id();

    struct InFlight {
        idx: usize,
        child: Child,
        staging_o: PathBuf,
        staging_d: PathBuf,
        lock_dir: PathBuf,
        _heartbeat: Option<Heartbeat>,
    }

    let finish_one = |mut job: InFlight,
                      prepared: &mut [PreparedUnit],
                      units_dir: &Path,
                      sdk_inc: &Path,
                      watched: &mut Vec<PathBuf>| {
        let u = &mut prepared[job.idx];
        let status = job.child.wait();
        let ok = match status {
            Ok(s) if s.success() => true,
            Ok(_) => {
                let _ = std::fs::remove_file(&job.staging_o);
                let _ = std::fs::remove_file(&job.staging_d);
                drop(job._heartbeat.take());
                let _ = std::fs::remove_dir_all(&job.lock_dir);
                let tool = if u.kind == UnitKind::AsmNasm { "nasm" } else { "clang" };
                fail(&format!(
                    "native package `{}`: {tool} failed to compile {}",
                    group.package_name,
                    u.src.display()
                ));
            }
            Err(e) => {
                let _ = std::fs::remove_file(&job.staging_o);
                let _ = std::fs::remove_file(&job.staging_d);
                drop(job._heartbeat.take());
                let _ = std::fs::remove_dir_all(&job.lock_dir);
                fail(&format!("waiting for native compiler: {e}"));
            }
        };
        if ok {
            let full_key = if u.kind == UnitKind::AsmNasm {
                hash_bytes_key(&u.base_key, &u.src_bytes)
            } else {
                let k = depfile_full_key(
                    &u.base_key,
                    &u.src_bytes,
                    &job.staging_d,
                    &group.package_root,
                    sdk_inc,
                    watched,
                )
                .unwrap_or_else(|| hash_bytes_key(&u.base_key, &u.src_bytes));
                let _ = std::fs::rename(&job.staging_d, &u.dep_file);
                let _ = std::fs::remove_file(&job.staging_d);
                k
            };
            let final_o = units_dir.join(format!("{full_key}.o"));
            if std::fs::rename(&job.staging_o, &final_o).is_err() && !final_o.is_file() {
                drop(job._heartbeat.take());
                let _ = std::fs::remove_dir_all(&job.lock_dir);
                fail(&format!("moving compiled object into {}", final_o.display()));
            }
            let _ = std::fs::remove_file(&job.staging_o);
            drop(job._heartbeat.take());
            let _ = std::fs::remove_dir_all(&job.lock_dir);
            u.cached_obj = Some((final_o, full_key));
        }
    };

    let mut running: Vec<InFlight> = Vec::new();
    for &idx in misses {
        if running.len() >= jobs {
            let first = running.remove(0);
            finish_one(first, prepared, units_dir, sdk_inc, watched);
        }

        let u = &mut prepared[idx];
        let lock_dir = units_dir.join(format!("{}.lock", u.base_key));
        let mut heartbeat = std::fs::create_dir(&lock_dir)
            .ok()
            .map(|()| Heartbeat::start(&lock_dir));

        if heartbeat.is_none() {
            // Another process is compiling the same unit+flags; wait for it.
            loop {
                if let Some(full_key) = depfile_full_key(
                    &u.base_key,
                    &u.src_bytes,
                    &u.dep_file,
                    &group.package_root,
                    sdk_inc,
                    watched,
                ) {
                    let obj = units_dir.join(format!("{full_key}.o"));
                    if obj.is_file() {
                        u.cached_obj = Some((obj, full_key));
                        break;
                    }
                }
                if !lock_dir.is_dir() {
                    if let Some(full_key) = depfile_full_key(
                        &u.base_key,
                        &u.src_bytes,
                        &u.dep_file,
                        &group.package_root,
                        sdk_inc,
                        watched,
                    ) {
                        let obj = units_dir.join(format!("{full_key}.o"));
                        if obj.is_file() {
                            u.cached_obj = Some((obj, full_key));
                            break;
                        }
                    }
                    heartbeat = std::fs::create_dir(&lock_dir)
                        .ok()
                        .map(|()| Heartbeat::start(&lock_dir));
                    if heartbeat.is_some() {
                        break;
                    }
                }
                if let Some(h) = lock_steal(&lock_dir) {
                    heartbeat = Some(h);
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            if u.cached_obj.is_some() {
                continue;
            }
        }

        let staging_o = units_dir.join(format!("{}.{pid}.{idx}.o", u.base_key));
        let staging_d = units_dir.join(format!("{}.{pid}.{idx}.d", u.base_key));
        let mut cmd = match u.kind {
            UnitKind::AsmNasm => {
                let mut c = Command::new(super::nasm::binary());
                c.current_dir(&group.package_root)
                    .args(&u.flags)
                    .arg("-o")
                    .arg(&staging_o)
                    .arg(&u.rel);
                c
            }
            UnitKind::C | UnitKind::Cxx | UnitKind::AsmGas => {
                let mut c = tc.command(u.kind == UnitKind::Cxx);
                c.args(&u.flags)
                    .arg("-MD")
                    .arg("-MF")
                    .arg(&staging_d)
                    .arg("-MT")
                    .arg("obj")
                    .arg("-c")
                    .arg(&u.src)
                    .arg("-o")
                    .arg(&staging_o);
                c
            }
        };

        match cmd.spawn() {
            Ok(child) => running.push(InFlight {
                idx,
                child,
                staging_o,
                staging_d,
                lock_dir,
                _heartbeat: heartbeat,
            }),
            Err(e) => {
                drop(heartbeat);
                let _ = std::fs::remove_dir_all(&lock_dir);
                fail(&format!("could not spawn native compiler for {}: {e}", u.src.display()));
            }
        }
    }

    for job in running {
        finish_one(job, prepared, units_dir, sdk_inc, watched);
    }
}

fn common_preprocessor_flags(
    group: &ResolvedNativeGroup,
    opts: &NativeBuildOpts<'_>,
    sdk_inc: &Path,
    want_window: bool,
    pkg_cflags: &[String],
) -> Vec<String> {
    let mut flags: Vec<String> = Vec::new();
    flags.push(format!("-I{}", sdk_inc.display()));
    if want_window {
        let sdl_inc = sdl_include_dir();
        if sdl_inc.is_dir() {
            flags.push(format!("-I{}", sdl_inc.display()));
        }
        if cfg!(target_os = "macos")
            && let Some(hb) = macos_sdl_include_dir()
        {
            flags.push(format!("-I{}", hb.display()));
        }
    }
    for inc in &group.includes {
        flags.push(format!("-I{}", group.package_root.join(inc).display()));
    }
    for sys in &group.system_includes {
        flags.push("-isystem".into());
        flags.push(group.package_root.join(sys).display().to_string());
    }
    for (k, v) in &group.defines {
        match v {
            DefineVal::Flag => flags.push(format!("-D{k}")),
            DefineVal::Value(val) => flags.push(format!("-D{k}={val}")),
            DefineVal::Disabled => {}
        }
    }
    if matches!(opts.opt, "-O2" | "-O3" | "-Os" | "-Oz")
        && !group.defines.contains_key("NDEBUG")
        && !group.cflags.iter().any(|f| f == "-UNDEBUG")
        && !group.cxxflags.iter().any(|f| f == "-UNDEBUG")
    {
        flags.push("-DNDEBUG".into());
    }
    if opts.rc_check {
        flags.push("-DTS_RC_CHECK".into());
    }
    if opts.stats {
        flags.push("-DTS_STATS".into());
    }
    flags.extend(pkg_cflags.iter().cloned());
    flags
}

fn unit_compile_flags(
    group: &ResolvedNativeGroup,
    opts: &NativeBuildOpts<'_>,
    common_pp: &[String],
    kind: UnitKind,
    sdk_inc: &Path,
) -> Vec<String> {
    if kind == UnitKind::AsmNasm {
        return group.asflags.clone();
    }
    let tc = opts.tc;
    let mut flags: Vec<String> = Vec::with_capacity(common_pp.len() + 24);
    flags.push(opts.opt.to_string());
    flags.extend(tc.arch_flags(opts.cflags_user));
    match kind {
        UnitKind::C => {
            if !group.cflags.iter().any(|f| f.starts_with("-std=")) {
                flags.push(format!("-std={}", group.c_std));
            }
            if group.unwind {
                flags.push("-fexceptions".into());
            }
        }
        UnitKind::Cxx => {
            if !group.cxxflags.iter().any(|f| f.starts_with("-std=")) {
                flags.push(format!("-std={}", group.cxx_std));
            }
            if group.exceptions || group.unwind {
                flags.push("-fexceptions".into());
            } else {
                flags.push("-fno-exceptions".into());
            }
            if !group.rtti {
                flags.push("-fno-rtti".into());
            }
        }
        UnitKind::AsmGas => {}
        UnitKind::AsmNasm => unreachable!(),
    }
    if kind != UnitKind::AsmGas {
        if !group.visibility.is_empty() {
            flags.push(format!("-fvisibility={}", group.visibility));
        }
        flags.push("-fno-math-errno".into());
    }

    // Reproducible source paths inside debug info / __FILE__ macros.
    let pkg_prefix = format!(
        "-ffile-prefix-map={}=/ferrits-pkg/{}",
        group.package_root.display(),
        sanitize_stem(&group.package_name)
    );
    let sdk_prefix = format!("-ffile-prefix-map={}=/ferrits-sdk", sdk_inc.display());
    flags.push(pkg_prefix);
    flags.push(sdk_prefix);

    let use_sanitize = opts.sanitize && group.sanitize && kind != UnitKind::AsmGas;
    if use_sanitize {
        flags.extend(opts.sanitize_flags.iter().map(|s| (*s).to_string()));
    } else if kind != UnitKind::AsmGas {
        flags.push("-ffunction-sections".into());
        flags.push("-fdata-sections".into());
    }

    if group.lto && kind != UnitKind::AsmGas {
        match opts.lto {
            Lto::Off => {}
            Lto::Thin => flags.push("-flto=thin".into()),
            Lto::Fat => flags.push("-flto".into()),
        }
    }

    flags.extend(common_pp.iter().cloned());
    match kind {
        UnitKind::C => flags.extend(group.cflags.iter().cloned()),
        UnitKind::Cxx => flags.extend(group.cxxflags.iter().cloned()),
        UnitKind::AsmGas => flags.extend(group.asflags.iter().cloned()),
        UnitKind::AsmNasm => unreachable!(),
    }
    flags.extend(opts.cflags_user.iter().cloned());
    flags
}

fn macos_sdl_include_dir() -> Option<PathBuf> {
    std::env::var_os("HOMEBREW_PREFIX")
        .map(PathBuf::from)
        .into_iter()
        .chain(["/opt/homebrew", "/usr/local"].map(PathBuf::from))
        .map(|p| p.join("include"))
        .find(|d| d.join("SDL3/SDL.h").is_file())
}

fn resolve_pkg_config(group: &ResolvedNativeGroup, tc: &Toolchain) -> (Vec<String>, Vec<String>) {
    if group.pkg_config.is_empty() {
        return (Vec::new(), Vec::new());
    }
    if let Some(w) = &tc.wasm {
        fail(&format!(
            "--target {}: native package `{}` uses `pkg-config`, which is not supported on WebAssembly",
            w.name(),
            group.package_name
        ));
    }
    if tc.cross()
        && std::env::var_os("PKG_CONFIG_SYSROOT_DIR").is_none()
        && std::env::var_os("PKG_CONFIG_LIBDIR").is_none()
    {
        fail(&format!(
            "--target {}: native package `{}` uses `pkg-config`, which requires `PKG_CONFIG_SYSROOT_DIR` or `PKG_CONFIG_LIBDIR` for cross-compilation",
            tc.target.as_deref().unwrap_or("unknown"),
            group.package_name
        ));
    }
    let cflags = run_pkg_config(&group.package_name, "--cflags", &group.pkg_config);
    let libs = run_pkg_config(&group.package_name, "--libs", &group.pkg_config);
    (cflags, libs)
}

fn run_pkg_config(pkg_name: &str, mode: &str, deps: &[String]) -> Vec<String> {
    let out = Command::new("pkg-config")
        .arg(mode)
        .args(deps)
        .output();
    match out {
        Ok(o) if o.status.success() => {
            split_shell_tokens(&String::from_utf8_lossy(&o.stdout))
        }
        Ok(o) => {
            let err = String::from_utf8_lossy(&o.stderr);
            fail(&format!(
                "native package `{pkg_name}`: `pkg-config {mode} {}` failed: {}",
                deps.join(" "),
                err.trim()
            ));
        }
        Err(e) => fail(&format!(
            "native package `{pkg_name}`: could not run `pkg-config`: {e}"
        )),
    }
}

fn split_shell_tokens(input: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut cur = String::new();
    let mut chars = input.chars();
    let mut quote: Option<char> = None;
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            if c == q {
                quote = None;
            } else if c == '\\' && q == '"' {
                if let Some(next) = chars.next() {
                    cur.push(next);
                }
            } else {
                cur.push(c);
            }
        } else {
            match c {
                '\'' | '"' => quote = Some(c),
                '\\' => {
                    if let Some(next) = chars.next() {
                        cur.push(next);
                    }
                }
                c if c.is_whitespace() => {
                    if !cur.is_empty() {
                        tokens.push(std::mem::take(&mut cur));
                    }
                }
                _ => cur.push(c),
            }
        }
    }
    if !cur.is_empty() {
        tokens.push(cur);
    }
    tokens
}

fn hash_normalized_flags(
    flags: &[String],
    pkg_root: &Path,
    sdk_inc: &Path,
    h: &mut impl Hasher,
) {
    flags.len().hash(h);
    for f in flags {
        if f.starts_with("-ffile-prefix-map=") {
            0u8.hash(h);
        } else if let Some(path) = f.strip_prefix("-I") {
            let p = Path::new(path);
            if let Ok(rel) = p.strip_prefix(pkg_root) {
                1u8.hash(h);
                rel.hash(h);
            } else if let Ok(rel) = p.strip_prefix(sdk_inc) {
                2u8.hash(h);
                rel.hash(h);
            } else {
                3u8.hash(h);
                f.hash(h);
            }
        } else {
            3u8.hash(h);
            f.hash(h);
        }
    }
}

fn hash_bytes_key(base_key: &str, bytes: &[u8]) -> String {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    base_key.hash(&mut h);
    bytes.len().hash(&mut h);
    bytes.hash(&mut h);
    format!("{base_key}-{:016x}", h.finish())
}

/// Parses a clang Makefile depfile (`.d`) and hashes every included header:
/// - Headers inside `package_root` or `sdk_inc`: full file content hash (plus
///   recorded into `watched` for `--watch` / `ferrits test`).
/// - External/system headers: fast `(path, len, mtime)` metadata hash.
///
/// Returns `None` if the depfile does not exist or any prerequisite header is missing.
fn depfile_full_key(
    base_key: &str,
    src_bytes: &[u8],
    dep_file: &Path,
    package_root: &Path,
    sdk_inc: &Path,
    watched: &mut Vec<PathBuf>,
) -> Option<String> {
    let text = std::fs::read_to_string(dep_file).ok()?;
    let deps = parse_depfile(&text);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    base_key.hash(&mut h);
    src_bytes.len().hash(&mut h);
    src_bytes.hash(&mut h);

    // Canonicalize order so duplicate or reordered headers hash identically.
    let mut unique: BTreeSet<PathBuf> = BTreeSet::new();
    for dep in deps {
        unique.insert(dep);
    }

    for p in unique {
        if p.starts_with(package_root) || p.starts_with(sdk_inc) {
            let bytes = std::fs::read(&p).ok()?;
            1u8.hash(&mut h);
            if let Ok(rel) = p.strip_prefix(package_root) {
                rel.hash(&mut h);
                watched.push(p);
            } else if let Ok(rel) = p.strip_prefix(sdk_inc) {
                rel.hash(&mut h);
            } else {
                p.hash(&mut h);
            }
            bytes.len().hash(&mut h);
            bytes.hash(&mut h);
        } else {
            let meta = std::fs::metadata(&p).ok()?;
            2u8.hash(&mut h);
            p.hash(&mut h);
            meta.len().hash(&mut h);
            if let Ok(t) = meta.modified()
                && let Ok(d) = t.duration_since(std::time::UNIX_EPOCH)
            {
                d.as_nanos().hash(&mut h);
            }
        }
    }

    Some(format!("{base_key}-{:016x}", h.finish()))
}

/// Parses a GNU Make depfile generated by `clang -MD -MF` into prerequisite paths.
fn parse_depfile(text: &str) -> Vec<PathBuf> {
    // Join backslash-newline continuations first.
    let joined = text.replace("\\\r\n", " ").replace("\\\n", " ");
    let Some((_, rhs)) = joined.split_once(':') else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut chars = rhs.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\\' {
            if let Some(&next) = chars.peek()
                && (next == ' ' || next == '#' || next == '\\' || next == ':')
            {
                cur.push(chars.next().unwrap());
                continue;
            }
            cur.push(c);
        } else if c.is_whitespace() {
            if !cur.is_empty() {
                out.push(PathBuf::from(std::mem::take(&mut cur)));
            }
        } else {
            cur.push(c);
        }
    }
    if !cur.is_empty() {
        out.push(PathBuf::from(cur));
    }
    out
}

fn is_darwin_target(tc: &Toolchain) -> bool {
    match tc.target.as_deref() {
        Some(t) => t.contains("apple") || t.contains("darwin") || t.contains("macos"),
        None => cfg!(target_os = "macos"),
    }
}

fn create_archive(archive: &Path, objects: &[PathBuf], tc: &Toolchain) {
    if llvm_backend::available() {
        let kind = if is_darwin_target(tc) {
            llvm_backend::ArchiveKind::Darwin
        } else {
            llvm_backend::ArchiveKind::Gnu
        };
        if let Err(e) = llvm_backend::write_archive(archive, objects, kind) {
            fail(&format!("LLVM failed to write native archive {}: {e}", archive.display()));
        }
        return;
    }
    let status = tc.archiver().arg("rcs").arg(archive).args(objects).status();
    match status {
        Ok(s) if s.success() => {}
        Ok(_) => fail(&format!("ar failed to write native archive {}", archive.display())),
        Err(e) => fail(&format!("could not run ar: {e}")),
    }
}

fn sanitize_stem(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    if s.is_empty() { "pkg".into() } else { s }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_make_depfiles() {
        let d = "obj: /tmp/foo.c /tmp/my\\ dir/bar.h \\\n  /usr/include/stdint.h\n";
        let got = parse_depfile(d);
        assert_eq!(
            got,
            vec![
                PathBuf::from("/tmp/foo.c"),
                PathBuf::from("/tmp/my dir/bar.h"),
                PathBuf::from("/usr/include/stdint.h"),
            ]
        );
    }

    #[test]
    fn parses_clang_major_versions() {
        assert_eq!(parse_clang_major("clang version 22.1.0 (https://...)\nTarget: x86_64"), Some(22));
        assert_eq!(parse_clang_major("Apple clang version 16.0.0 (clang-1600.0.26.6)"), Some(16));
        assert_eq!(parse_clang_major("Debian clang version 19.1.7-1"), Some(19));
    }
}
