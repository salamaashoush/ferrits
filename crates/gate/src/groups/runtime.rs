//! The C tests for the runtime's memory operations, and the units they link.
//!
//! The units and their flags come from the compiler's own `runtime_units`,
//! read off the library rather than copied. Each unit is
//! compiled once, in parallel, into an object cached on its source and
//! flags, and every test links against those; the script this replaces
//! compiled the vendored units one at a time and then every runtime unit
//! again for each of the eight tests, which was 108 seconds of a gate that
//! had nothing else that slow in it.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use tsllvm::runtime::objects::{base_cflags, runtime_objects};
use tsllvm::runtime::pack::{runtime_dir, vendor_include};
use tsllvm::runtime::units::runtime_units;
use tsllvm::toolchain::Toolchain;

use crate::build;
use crate::cache::{Key, hash_bytes, hash_file};
use crate::ctx::Ctx;
use crate::proc::{Capture, Stdin, command};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "runtime";

/// The defines the tests are built with: every count checked and every
/// allocation counted.
pub const TEST_DEFINES: &[&str] = &["-DTS_STATS", "-DTS_RC_CHECK"];

pub struct Unit {
    pub src: PathBuf,
    pub name: String,
    pub obj: String,
    pub flags: Vec<String>,
    pub cxx: bool,
    pub asm: bool,
    pub kind: &'static str,
}

pub struct Plan {
    pub runtime_dir: PathBuf,
    pub include: Vec<String>,
    pub cc: Vec<String>,
    pub cxx: Vec<String>,
    pub units: Vec<Unit>,
}

/// What the tests link: every object, and the archive the rest resolves
/// from.
struct Objects {
    /// Objects for the link, in plan order: the runtime's own units minus
    /// the graphics ones, the vendored ones minus raylib, and the C++.
    link: Vec<PathBuf>,
    /// The modular runtime archives, from which the linker takes ICU,
    /// BoringSSL, and any non-linked runtime objects as needed.
    archives: Vec<PathBuf>,
    /// The first unit that did not compile, if one did not.
    failure: Option<String>,
    plan_include: Vec<String>,
    cc: Vec<String>,
    /// The flags the runtime's own units took, which a test takes too.
    runtime_flags: Vec<String>,
}

static OBJECTS: OnceLock<Result<Objects, String>> = OnceLock::new();

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let mut out = vec![Check::new(GROUP, "every unit compiles", |ctx| match objects(ctx) {
        Ok(o) => match &o.failure {
            None => Outcome::Pass(String::new()),
            Some(f) => Outcome::Fail(f.clone()),
        },
        Err(e) => Outcome::Fail(e.clone()),
    })];
    let tests = ctx.root.join("runtime/tests");
    if let Ok(entries) = std::fs::read_dir(&tests) {
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.to_string_lossy().ends_with("_test.c"))
            .collect();
        files.sort();
        for t in files {
            let name = t.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            out.push(Check::new(GROUP, name, move |ctx| test(ctx, &t)));
        }
    }
    out.push(Check::new(GROUP, "the other platform's half of poll.c compiles", other_platform));
    out
}

/// The units the compiler would compile at `-O2` with the defines given,
/// each with its flags, and what compiles them.
pub fn plan(defines: &[&str]) -> Plan {
    plan_with(Toolchain::select(None), defines)
}

/// The same plan for a Linux machine of this one's architecture, which is
/// what the container half compiles: the units' flags follow the target, and
/// a Mac's would hand Linux the Darwin feature macros and dav1d's Mach-O
/// symbol prefix. The container brings its own clang, so this names it
/// rather than asking for zig.
pub fn linux_plan(defines: &[&str]) -> Plan {
    let target = format!("{}-linux-gnu", std::env::consts::ARCH);
    let tc = Toolchain { cc: vec!["clang".into()], cxx: vec!["clang++".into()], ar: vec!["ar".into()], target: Some(target), wasm: None };
    plan_with(tc, defines)
}

fn plan_with(tc: Toolchain, defines: &[&str]) -> Plan {
    let mut cflags = base_cflags("-O2");
    cflags.extend(defines.iter().map(|d| (*d).to_string()));
    let units = runtime_units(&cflags, "-O2", false, &[], false, false, &tc)
        .into_iter()
        .map(|u| Unit { kind: u.kind(), src: u.src, name: u.name, obj: u.obj, flags: u.flags, cxx: u.cxx, asm: u.asm })
        .collect();
    Plan { runtime_dir: runtime_dir(), include: vendor_include(), cc: tc.cc, cxx: tc.cxx, units }
}

/// Every header a unit could include, as one hash: a header changes the
/// objects of each unit that includes it and nothing here tracks which.
fn headers_hash(dir: &Path) -> u64 {
    let mut acc = Vec::new();
    let mut files = Vec::new();
    walk(dir, &mut files);
    files.sort();
    for f in files {
        if let Some(h) = hash_file(&f) {
            acc.extend_from_slice(&h.to_le_bytes());
        }
    }
    hash_bytes(&acc)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if matches!(p.extension().and_then(|x| x.to_str()), Some("h" | "hpp" | "hh" | "inc" | "inl")) {
            out.push(p);
        }
    }
}

/// The runtime components at the shipping level, as the archives a `--release`
/// build links, built here if no build has yet.
fn archives() -> Vec<PathBuf> {
    let tc = Toolchain::select(None);
    let mut cflags = base_cflags("-O3");
    cflags.push("-flto".into());
    runtime_objects(&cflags, "-O3", false, &[], false, false, None, &tc)
}

fn objects(ctx: &Ctx) -> &'static Result<Objects, String> {
    OBJECTS.get_or_init(|| compile_all(ctx))
}

fn compile_all(ctx: &Ctx) -> Result<Objects, String> {
    let plan = plan(TEST_DEFINES);
    let archives = archives();
    let headers = headers_hash(&plan.runtime_dir);
    // What the tests need: the runtime's own units (the graphics ones and the
    // audio device are compiled and not linked, needing SDL), the vendored C
    // (raylib likewise) and the C++. ICU and BoringSSL come from the archive.
    let wanted: Vec<&Unit> = plan
        .units
        .iter()
        .filter(|u| matches!(u.kind, "runtime" | "vendor" | "cxx" | "asm"))
        .collect();
    let linkable = |u: &Unit| -> bool {
        !(u.name.starts_with("gfx") || u.name.starts_with("window_") || u.name.starts_with("webgpu")
            || u.name == "audio_device.c"
            || u.name.starts_with("vendor/raylib/") || u.name.starts_with("vendor/raygui/"))
    };
    let results: Mutex<Vec<Option<Result<PathBuf, String>>>> = Mutex::new(std::iter::repeat_with(|| None).take(wanted.len()).collect());
    let next = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..ctx.jobs.max(1) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if i >= wanted.len() {
                        break;
                    }
                    let r = compile_unit(ctx, &plan, wanted[i], headers);
                    if let Ok(mut v) = results.lock() {
                        v[i] = Some(r);
                    }
                }
            });
        }
    });
    let results = results.into_inner().unwrap_or_default();
    let mut link = Vec::new();
    let mut failure = None;
    for (u, r) in wanted.iter().zip(results) {
        match r {
            Some(Ok(obj)) => {
                if linkable(u) {
                    link.push(obj);
                }
            }
            Some(Err(e)) => {
                if failure.is_none() {
                    failure = Some(format!("{}\n{}", u.name, build::head(&e, 3)));
                }
            }
            None => failure = Some(format!("{}: not compiled", u.name)),
        }
    }
    let runtime_flags = plan.units.iter().find(|u| u.kind == "runtime").map(|u| u.flags.clone()).unwrap_or_default();
    Ok(Objects { link, archives, failure, plan_include: plan.include.clone(), cc: plan.cc.clone(), runtime_flags })
}

fn compile_unit(ctx: &Ctx, plan: &Plan, u: &Unit, headers: u64) -> Result<PathBuf, String> {
    let Some(src_hash) = hash_file(&u.src) else { return Err(format!("cannot read {}", u.src.display())) };
    let driver = if u.cxx { &plan.cxx } else { &plan.cc };
    let key = Key::of(&("obj", &ctx.clang.version, driver, &u.flags, &plan.include, src_hash, headers));
    if ctx.use_cache
        && let Some(p) = ctx.cache.find("obj", key)
    {
        return Ok(p);
    }
    let out = ctx.scratch.path(&u.obj);
    let mut cmd = if u.asm {
        // The assembler the compiler builds, from the runtime's root by the
        // unit's name, as the compiler runs it.
        let mut cmd = command(tsllvm::runtime::nasm::binary());
        cmd.current_dir(&plan.runtime_dir).args(&u.flags).arg("-o").arg(&out).arg(&u.name);
        cmd
    } else {
        let Some((prog, rest)) = driver.split_first() else { return Err("the plan names no compiler".into()) };
        let mut cmd = command(prog);
        cmd.args(rest).args(&u.flags).args(&plan.include).arg("-c").arg(&u.src).arg("-o").arg(&out);
        cmd
    };
    let r = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(600));
    if !r.ok() {
        return Err(r.stdout_str());
    }
    Ok(if ctx.use_cache { ctx.cache.keep("obj", key, &out) } else { out })
}

/// The warning set the runtime is held to, which the tests are built under
/// too so a test that casts away a `const` is a test that does not build.
/// The plan's flags carry it already; it is repeated so a test file is held
/// to it even if the plan's own set ever narrows.
const WARNINGS: &[&str] = &[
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
    "-Wcast-function-type-strict",
    "-Wmissing-variable-declarations",
    "-Wmissing-noreturn",
    "-Werror",
];

fn test(ctx: &Ctx, src: &Path) -> Outcome {
    let objs = match objects(ctx) {
        Ok(o) => o,
        Err(e) => return Outcome::Fail(e.clone()),
    };
    if let Some(f) = &objs.failure {
        return Outcome::Fail(format!("a unit did not compile: {}", f.lines().next().unwrap_or("")));
    }
    let name = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let exe = ctx.scratch.path(&name);
    let Some((prog, rest)) = objs.cc.split_first() else { return Outcome::Fail("no compiler in the plan".into()) };
    let mut cmd = command(prog);
    cmd.args(rest)
        .args(&objs.runtime_flags)
        // The archive is the one a `--release` build links, so its members are
        // bitcode; the link needs the same flag or the default linker answers
        // `file format not recognized` for every test at once.
        .arg("-flto")
        .args(WARNINGS)
        .args(&objs.plan_include)
        .arg(src)
        .args(&objs.link)
        .args(&objs.archives)
        .arg("-lm")
        .arg(if cfg!(target_os = "macos") { "-lc++" } else { "-lstdc++" })
        .arg("-o")
        .arg(&exe);
    let r = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(600));
    if !r.ok() {
        return Outcome::Fail(format!("compile\n{}", build::head(&r.stdout_str(), 3)));
    }
    let mut run = command(&exe);
    run.current_dir(&ctx.root);
    let out = ctx.run_for(&mut run, Stdin::Null, Capture::Merged, Duration::from_secs(300));
    let _ = std::fs::remove_file(&exe);
    if out.timed_out {
        return Outcome::Fail("timed out".into());
    }
    if !out.ok() {
        return Outcome::Fail(format!("exit {}\n{}", out.shell_status(), build::head(&out.stdout_str(), 6)));
    }
    Outcome::Pass(out.stdout_str().lines().last().unwrap_or("").to_string())
}

/// Everything here is developed on one platform, so the other's poll branch
/// and the feature macros it needs rot silently: on Linux the kqueue half is
/// compiled with the BSD stubs under `runtime/tests/otherplatform`, on the
/// BSDs the epoll half.
fn other_platform(ctx: &Ctx) -> Outcome {
    let objs = match objects(ctx) {
        Ok(o) => o,
        Err(e) => return Outcome::Fail(e.clone()),
    };
    let (other, undef): (&str, Vec<&str>) = if cfg!(any(target_os = "macos", target_os = "freebsd")) {
        ("epoll", vec!["-U__APPLE__", "-U__FreeBSD__", "-U__OpenBSD__", "-U__NetBSD__"])
    } else {
        ("kqueue", vec!["-D__FreeBSD__=1"])
    };
    let Some((prog, rest)) = objs.cc.split_first() else { return Outcome::Fail("no compiler in the plan".into()) };
    let mut cmd = command(prog);
    cmd.current_dir(&ctx.root)
        .args(rest)
        .arg("-fsyntax-only")
        .args(&objs.runtime_flags)
        .args(WARNINGS)
        .args(&undef)
        .arg("-Iruntime")
        .arg("-Iruntime/tests/otherplatform")
        .arg("runtime/poll.c");
    let r = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(120));
    if r.ok() {
        Outcome::Pass(format!("the {other} half of poll.c still compiles"))
    } else {
        Outcome::Fail(format!("the {other} half of poll.c\n{}", build::head(&r.stdout_str(), 4)))
    }
}
