//! The same source compiled twice is the same module.
//!
//! A pass that walks a hash map emits what it emits in whatever order the
//! map happened to be in, and the programs still behave the same, so no
//! other gate notices. What it costs is the ability to compare two builds at
//! all: a refactor cannot be checked against the compiler it replaced, and
//! a change meant to be free cannot be shown to be free. It is also what
//! makes this gate's own run cache mean anything.
//!
//! The script this replaces had been inert for six hundred commits: it put
//! `emit` after `--release`, the compiler took the word for a file, and it
//! hashed the same error message every time. Every emit here is checked to
//! have produced IR.

use std::path::PathBuf;

use crate::build;
use crate::cache::hash_bytes;
use crate::ctx::Ctx;
use crate::proc::{Capture, Stdin};
use crate::program::{Program, main_files, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "reproducible";

const MODES: &[&[&str]] = &[&[], &["--strict-f64"], &["--fast-math"], &["--unchecked-index"]];

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let tests = ctx.root.join("tests");
    let mut files = ts_files(&ctx.root.join("examples"));
    for sub in ["conformance", "extensions", "timing", "divergent"] {
        files.extend(ts_files(&tests.join(sub)));
    }
    files.extend(main_files(&tests.join("modules")));
    let mut out = Vec::new();
    for path in files {
        let p = Program::load(&ctx.root, &path);
        if p.header.engines_only.is_some() {
            continue;
        }
        for mode in MODES {
            let q = p.clone();
            let label = if mode.is_empty() { "default".to_string() } else { mode.join(" ") };
            out.push(Check::new(GROUP, format!("{} {label}", p.name), move |ctx| stable(ctx, &q, mode)));
        }
    }
    // The binaries, which the text comparison cannot see: `emit` answers the
    // whole module and the compiler divides it into pieces assembled and
    // cached separately, and a piece that lands somewhere different between
    // two runs produces the same module and a different object.
    for f in ["examples/hello.ts", "tests/conformance/url.ts", "examples/stdlib.ts", "benchmarks/tui/scenes/widgets.ts"] {
        let path = ctx.root.join(f);
        if !path.is_file() {
            continue;
        }
        let p = Program::load(&ctx.root, &path);
        out.push(Check::new(GROUP, format!("{} built twice, byte for byte", p.name), move |ctx| same_binary(ctx, &p)));
    }
    out
}

/// How many times each compilation is repeated: the shipping profile asks
/// three, the inner loop two, which is the fewest that can disagree.
fn runs(ctx: &Ctx) -> usize {
    if ctx.release() { 3 } else { 2 }
}

fn stable(ctx: &Ctx, p: &Program, mode: &[&str]) -> Outcome {
    let mut first: Option<(u64, u64)> = None;
    for i in 0..runs(ctx) {
        let ir = match build::emit(ctx, p, mode) {
            Ok(ir) => ir,
            // A program this mode's typing refuses has nothing to reproduce;
            // that it builds in its own mode is the conformance group's.
            Err(e) if i == 0 && !mode.is_empty() && e.contains("error:") => {
                return Outcome::Skip(format!("refused under {}: {}", mode.join(" "), build::head(&e, 1)));
            }
            Err(e) => return Outcome::Fail(format!("emit: {}", build::head(&e, 2))),
        };
        if !ir.contains("define ") {
            return Outcome::Fail("emit produced no IR".into());
        }
        let mir = match build::emit_mir(ctx, p, mode) {
            Ok(m) => m,
            Err(e) => return Outcome::Fail(format!("--emit-mir: {}", build::head(&e, 2))),
        };
        let h = (hash_bytes(ir.as_bytes()), hash_bytes(mir.as_bytes()));
        match first {
            None => first = Some(h),
            Some(f) if f != h => {
                let what = if f.0 != h.0 { "the IR" } else { "the MIR" };
                return Outcome::Fail(format!("{what} varies between run 1 and run {}", i + 1));
            }
            Some(_) => {}
        }
    }
    Outcome::Pass(format!("{} runs", runs(ctx)))
}

/// Where the compiler keeps its own caches, which the seeded copy below
/// borrows the runtime from. `FERRITS_CACHE_DIR` is the root itself; the
/// default is `~/.cache/ferrits`.
fn compiler_cache() -> PathBuf {
    if let Some(d) = std::env::var_os("FERRITS_CACHE_DIR") {
        return PathBuf::from(d);
    }
    if let Some(d) = std::env::var_os("XDG_CACHE_HOME").filter(|d| !d.is_empty()) {
        return PathBuf::from(d).join("ferrits");
    }
    if let Some(h) = std::env::var_os("HOME") {
        return PathBuf::from(h).join(".cache").join("ferrits");
    }
    std::env::temp_dir().join("ferrits")
}

/// Two builds from an empty *module* cache must be the same bytes.
///
/// The runtime archives are borrowed from the real cache by symlink rather
/// than rebuilt, because what is being asked is whether the program's own
/// objects are laid out the same way twice, and rebuilding four hundred
/// runtime units per program to ask it was most of what the old script
/// cost.
fn same_binary(ctx: &Ctx, p: &Program) -> Outcome {
    let dir = ctx.scratch.dir("repro");
    let cache = dir.join("cache");
    let inner = cache.clone();
    if let Err(e) = std::fs::create_dir_all(&inner) {
        return Outcome::Fail(format!("creating {}: {e}", inner.display()));
    }
    let real = compiler_cache();
    for sub in ["archives", "objects", "runtime"] {
        let target = real.join(sub);
        let _ = std::fs::create_dir_all(&target);
        #[cfg(unix)]
        if let Err(e) = std::os::unix::fs::symlink(&target, inner.join(sub)) {
            return Outcome::Fail(format!("linking {sub}: {e}"));
        }
    }
    let mut exes = Vec::new();
    for n in 0..2 {
        let _ = std::fs::remove_dir_all(inner.join("modules"));
        // One name in two directories: macOS's linker signs a binary under
        // its file name and hashes that into the UUID, so two names are two
        // binaries however the build went.
        let out = dir.join(format!("{n}")).join("exe");
        if let Err(e) = std::fs::create_dir_all(out.parent().unwrap_or(&dir)) {
            return Outcome::Fail(format!("creating {}: {e}", out.display()));
        }
        let mut cmd = ctx.ferrits(&[]);
        cmd.env("FERRITS_CACHE_DIR", &cache).arg(&p.path).arg("-o").arg(&out);
        let r = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, std::time::Duration::from_secs(600));
        if !r.ok() {
            return Outcome::Fail(format!("build {}: {}", n + 1, build::head(&r.stdout_str(), 2)));
        }
        exes.push(std::fs::read(&out).unwrap_or_default());
    }
    if exes[0] == exes[1] {
        Outcome::Pass(format!("{} bytes", exes[0].len()))
    } else {
        Outcome::Fail("produces a different binary on a second build".into())
    }
}
