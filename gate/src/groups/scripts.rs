//! The checks that are one command each: the ABI table, clippy, and the
//! scripts under `benchmarks/` whose setup is their own (a `.node` addon
//! built with clang, a postgres program checked without a server, the
//! pixel-free half of the graphics gate, the runtime in a Linux container).
//! Each is a check like any other, so it runs alongside the rest rather
//! than after them.

use std::time::Duration;

use crate::ctx::Ctx;
use crate::proc::{Capture, Stdin, command};
use crate::sched::{Check, Outcome};

pub const ABI: &str = "abi";
pub const CLIPPY: &str = "clippy";
pub const VALUES: &str = "values";
pub const NAPI: &str = "napi";
pub const PG: &str = "pg";
pub const GFX: &str = "gfx";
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
    // The scripts build the compiler themselves with `cargo build`, which
    // is already done; the variable stops nothing, but a quiet cargo is a
    // quiet log.
    let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, timeout);
    let text = out.stdout_str();
    if out.timed_out {
        return Outcome::Fail(format!("timed out after {}s\n{}", timeout.as_secs(), tail(&text, 6)));
    }
    if out.ok() {
        let last = text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
        Outcome::Pass(last)
    } else {
        let fails: Vec<&str> = text.lines().filter(|l| l.starts_with("FAIL")).take(6).collect();
        let shown = if fails.is_empty() { tail(&text, 8) } else { fails.join("\n") };
        Outcome::Fail(format!("exit {}\n{shown}", out.shell_status()))
    }
}

pub fn abi(ctx: &Ctx) -> Vec<Check> {
    let _ = ctx;
    vec![Check::new(ABI, "the runtime's C surface against what declares it", |ctx| {
        let mut cmd = ctx.tsllvm_bare();
        cmd.arg("abi-check");
        let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(300));
        if out.ok() {
            Outcome::Pass(out.stdout_str().lines().last().unwrap_or("").to_string())
        } else {
            Outcome::Fail(tail(&out.stdout_str(), 8))
        }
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
/// identities and every example type-checked. `just gfx` opens the windows.
pub fn gfx(ctx: &Ctx) -> Vec<Check> {
    let _ = ctx;
    vec![Check::new(GFX, "the pixel-free half of the graphics gate", |ctx| script(ctx, "benchmarks/gfx/golden.sh", &["--no-pixels"], Duration::from_secs(900)))]
}

/// The runtime compiled and run on Linux in a container, skipped where the
/// host already is that.
pub fn linux(ctx: &Ctx) -> Vec<Check> {
    let _ = ctx;
    vec![Check::new(LINUX, "the runtime on linux in a container", |ctx| {
        let out = script(ctx, "runtime/tests/linux/run.sh", &[], Duration::from_secs(1800));
        match out {
            Outcome::Pass(note) if note.contains("skipped") => Outcome::Skip(note),
            other => other,
        }
    })]
}
