//! The checks that are one command each: the ABI table, clippy, and the
//! scripts under `benchmarks/` whose setup is their own (a `.node` addon
//! built with clang, a postgres program checked without a server, the
//! pixel-free half of the graphics gate, the runtime in a Linux container).
//! Each is a check like any other, so it runs alongside the rest rather
//! than after them.

use std::fmt::Write as _;
use std::time::Duration;

use crate::ctx::Ctx;
use crate::proc::{Capture, Stdin, command};
use crate::sched::{Check, Outcome};

pub const ABI: &str = "abi";
pub const CLIPPY: &str = "clippy";
pub const UNIT: &str = "unit";
pub const VALUES: &str = "values";
pub const NAPI: &str = "napi";
pub const PG: &str = "pg";
pub const RAYLIB: &str = "raylib";
pub const LINUX: &str = "linux";

fn tail(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

/// Runs a script from the repository root and holds it to exit 0; the last
/// lines of what it said are the message either way.
fn script(ctx: &Ctx, path: &str, args: &[&str], timeout: Duration) -> Outcome {
    let mut cmd = command(ctx.root.join(path));
    cmd.current_dir(&ctx.root).args(args);
    script_output(ctx, &mut cmd, timeout)
}

fn script_output(ctx: &Ctx, cmd: &mut std::process::Command, timeout: Duration) -> Outcome {
    let out = ctx.run_for(cmd, Stdin::Null, Capture::Merged, timeout);
    let text = out.stdout_str();
    if out.timed_out {
        return Outcome::Fail(format!("timed out after {}s\n{}", timeout.as_secs(), tail(&text, 6)));
    }
    if out.ok() {
        let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
        Outcome::Pass(last)
    } else {
        // Each failure with the lines a script prints under it, which are
        // its reason: a unit's first compiler errors, a diff's first lines.
        let mut fails: Vec<&str> = Vec::new();
        let (mut failures, mut under) = (0, 0);
        for line in text.lines() {
            if line.starts_with("FAIL") {
                failures += 1;
                if failures > 6 {
                    break;
                }
                fails.push(line);
                under = 0;
            } else if failures > 0 && under < 3 && !line.starts_with("ok ") {
                fails.push(line);
                under += 1;
            } else {
                under = 3;
            }
        }
        let shown = if fails.is_empty() { tail(&text, 8) } else { fails.join("\n") };
        Outcome::Fail(format!("exit {}\n{shown}", out.shell_status()))
    }
}

pub fn abi(ctx: &Ctx) -> Vec<Check> {
    let _ = ctx;
    vec![Check::new(ABI, "the runtime's C surface against what declares it", |_| match ferrits::abi::check() {
        Ok(a) => Outcome::Pass(format!(
            "{} helpers, {} layouts, {} records and {} events agree with the table, and {} members agree with them",
            a.helpers, a.layouts, a.records, a.events, a.members
        )),
        Err(problems) => Outcome::Fail(problems.iter().take(8).map(String::as_str).collect::<Vec<_>>().join("\n")),
    })]
}

/// `unsafe_code` is forbidden and every clippy lint denied, both in
/// `Cargo.toml`, so this fails rather than warns.
pub fn clippy(ctx: &Ctx) -> Vec<Check> {
    let _ = ctx;
    vec![Check::new(CLIPPY, "cargo clippy --release --all-targets --workspace", |ctx| {
        let mut cmd = command("cargo");
        cmd.current_dir(&ctx.root).args(["clippy", "--release", "--all-targets", "--workspace", "--quiet"]);
        let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(1800));
        if out.ok() {
            Outcome::Pass(String::new())
        } else {
            let text = out.stdout_str();
            let errors: Vec<&str> = text.lines().skip_while(|l| !l.starts_with("error")).take(12).collect();
            Outcome::Fail(if errors.is_empty() { tail(&text, 12) } else { errors.join("\n") })
        }
    })]
}

/// Every `#[test]` in the workspace: the command line's parse, the emitter's
/// and the regex compiler's own, and the two C crates' bindings.
pub fn unit(ctx: &Ctx) -> Vec<Check> {
    let _ = ctx;
    vec![Check::new(UNIT, "cargo test --workspace", |ctx| {
        let mut cmd = command("cargo");
        cmd.current_dir(&ctx.root).args(["test", "--workspace", "--quiet"]);
        let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(1800));
        if out.ok() {
            Outcome::Pass(String::new())
        } else {
            let text = out.stdout_str();
            let failures: Vec<&str> = text.lines().skip_while(|l| !l.starts_with("failures:") && !l.starts_with("error")).take(16).collect();
            Outcome::Fail(if failures.is_empty() { tail(&text, 12) } else { failures.join("\n") })
        }
    })]
}

/// What `a.add(b).scale(k)` asked the runtime for, which is nothing, and is
/// deterministic. Only meaningful at `--release`, where the allocation is
/// what LTO removes.
pub fn values(ctx: &Ctx) -> Vec<Check> {
    let _ = ctx;
    vec![Check::new(VALUES, "value-style code allocates nothing", |ctx| script(ctx, "benchmarks/values/run.sh", &[], Duration::from_secs(600)))]
}

/// A Node-API addon linked into a compiled program, byte-identical to node.
pub fn napi(ctx: &Ctx) -> Vec<Check> {
    let _ = ctx;
    vec![Check::new(NAPI, "an addon linked while compiling, byte-identical to node", |ctx| script(ctx, "benchmarks/napi/verify.sh", &[], Duration::from_secs(900)))]
}

/// What postgres refuses about a program, decided while compiling: every
/// refusal pinned to its message, every example still compiling, no server.
pub fn pg(ctx: &Ctx) -> Vec<Check> {
    let _ = ctx;
    vec![Check::new(PG, "every refusal by name, every sql example compiling", |ctx| script(ctx, "benchmarks/postgres/check.sh", &[], Duration::from_secs(600)))]
}

/// The pixel-free half of the graphics gate: the allocation claim, the maths
/// identities and every example type-checked. `just raylib` opens the windows.
pub fn raylib(ctx: &Ctx) -> Vec<Check> {
    let _ = ctx;
    vec![Check::new(RAYLIB, "the pixel-free half of the graphics gate", |ctx| script(ctx, "benchmarks/raylib/golden.sh", &["--no-pixels"], Duration::from_secs(900)))]
}

/// The runtime compiled and run on Linux in a container, skipped where the
/// host already is that.
///
/// The script gets the runtime's unit list from here, as a tab-separated
/// file: only `runtime/` is mounted into the container and the compiler is
/// a library on this side of it. Every unit comes with the flags the
/// compiler gives it, with the paths into the unpacked tree made relative
/// to the copy the container has, so the script keeps no flag set of its
/// own. The flags are a program's; the script adds the test defines itself
/// for the objects the C tests link, since a program linked against
/// `TS_STATS` prints its allocation totals on exit and answers differently.
pub fn linux(ctx: &Ctx) -> Vec<Check> {
    let _ = ctx;
    vec![Check::new(LINUX, "the runtime on linux in a container", |ctx| {
        let plan = super::runtime::linux_plan(&[]);
        let root = plan.runtime_dir.to_string_lossy().into_owned();
        let relative = |s: &str| s.replace(&root, "runtime");
        let mut doc = String::new();
        doc.push_str("include");
        for inc in &plan.include {
            doc.push('\t');
            doc.push_str(&relative(inc));
        }
        doc.push('\n');
        let _ = write!(doc, "meta\t{}", ferrits::runtime::units::ICU_DATA_UNIT);
        for d in super::runtime::TEST_DEFINES {
            doc.push('\t');
            doc.push_str(d);
        }
        doc.push('\n');
        // nasm's own sources first, which the container builds the assembler
        // the `asm` units need from, as the compiler does on this side.
        for u in ferrits::runtime::nasm::units() {
            let _ = write!(doc, "nasm\t{}", u.name);
            for f in &u.flags {
                doc.push('\t');
                doc.push_str(&relative(f));
            }
            doc.push('\n');
        }
        for u in &plan.units {
            let driver = if u.asm { "nasm" } else if u.cxx { "clang++" } else { "clang" };
            let _ = write!(doc, "unit\t{}\t{driver}\t{}\t{}", u.kind, u.name, u.obj);
            for f in &u.flags {
                doc.push('\t');
                doc.push_str(&relative(f));
            }
            doc.push('\n');
        }
        let path = ctx.scratch.path("linux-plan.tsv");
        if let Err(e) = std::fs::write(&path, doc) {
            return Outcome::Fail(format!("writing {}: {e}", path.display()));
        }
        let mut cmd = command(ctx.root.join("runtime/tests/linux/run.sh"));
        cmd.current_dir(&ctx.root).env("FERRITS_PLAN", &path);
        let out = script_output(ctx, &mut cmd, Duration::from_secs(1800));
        match out {
            Outcome::Pass(note) if note.contains("skipped") => Outcome::Skip(note),
            other => other,
        }
    })]
}
