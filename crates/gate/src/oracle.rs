//! What the reference engines and tsc say about a source file, remembered.
//!
//! Node's answer for a program depends on node, the program and its input,
//! and on nothing this repository changes between commits. So it is keyed on
//! exactly those and kept: a gate run pays for node once per program per
//! node version rather than once per run, which was most of what running
//! the conformance scripts cost.

use std::path::Path;
use std::time::Duration;

use crate::cache::{Key, decode_output, encode_output};
use crate::ctx::{Ctx, Stats, TSC_FLAGS, Tool};
use crate::proc::{Capture, Output, Stdin, command};
use crate::program::Program;

/// Node running the file, both streams in write order.
pub fn node(ctx: &Ctx, program: &Program, file: &Path, stdin: Option<&[u8]>, args: &[String]) -> Output {
    node_run(ctx, program, file, stdin, args, true)
}

/// Node again, past the cache, and the answer replaces what was kept. For a
/// comparison that failed: node under load now and then loses a worker's
/// last line or reorders two streams, and a kept answer of that kind would
/// fail every later run. A second answer that differs from the first is
/// node being node, and the check is decided on the fresh one.
pub fn node_again(ctx: &Ctx, program: &Program, file: &Path, stdin: Option<&[u8]>, args: &[String]) -> Output {
    node_run(ctx, program, file, stdin, args, false)
}

fn node_run(ctx: &Ctx, program: &Program, file: &Path, stdin: Option<&[u8]>, args: &[String], use_cached: bool) -> Output {
    let key = Key::of(&("node", ctx.execution_context, ctx.node.identity(), program.closure, file.to_path_buf(), stdin, args));
    if use_cached && let Some(o) = cached(ctx, key) {
        return o;
    }
    let mut cmd = command(&ctx.node.tool.path);
    cmd.current_dir(&ctx.root).args(ctx.node.args()).arg(file).args(args);
    let out = ctx.run(&mut cmd, stdin_of(stdin), Capture::Merged);
    keep(ctx, key, &out);
    out
}

/// Node with the arguments the caller chose rather than the gate's, for a
/// comparison that names its own flags.
pub fn node_with(ctx: &Ctx, closure: u64, node_args: &[String], file: &Path, args: &[String], timeout: Duration) -> Output {
    let key = Key::of(&("node-with", ctx.execution_context, ctx.node.identity(), closure, node_args, file.to_path_buf(), args));
    if let Some(o) = cached(ctx, key) {
        return o;
    }
    let mut cmd = command(&ctx.node.tool.path);
    cmd.current_dir(&ctx.root).args(node_args).arg(file).args(args);
    let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, timeout);
    keep(ctx, key, &out);
    out
}

/// Bun running the file, where bun is installed.
pub fn bun(ctx: &Ctx, program: &Program, file: &Path, stdin: Option<&[u8]>, args: &[String]) -> Option<Output> {
    let bun = ctx.bun.as_ref()?;
    let key = Key::of(&("bun", ctx.execution_context, &bun.version, program.closure, file.to_path_buf(), stdin, args));
    if let Some(o) = cached(ctx, key) {
        return Some(o);
    }
    let mut cmd = command(&bun.path);
    cmd.current_dir(&ctx.root).arg(file).args(args);
    let out = ctx.run(&mut cmd, stdin_of(stdin), Capture::Merged);
    keep(ctx, key, &out);
    Some(out)
}

/// Chrome running the file in a page, with the page's own Web Audio and
/// media: what a program using either is held to, since node has neither.
/// Which Chrome is `crate::chrome::oracle`'s answer, the Stable release. `script` is the runner, which strips the types with node's own
/// `stripTypeScriptTypes` and drives the page over the DevTools protocol.
/// Keyed on the Chrome binary itself, so an update asks again.
pub fn chrome(ctx: &Ctx, program: &Program, file: &Path, script: &Path) -> Option<Output> {
    let chrome = crate::chrome::oracle()?;
    let meta = std::fs::metadata(&chrome).ok()?;
    let stamp = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok());
    let runner = std::fs::read(script).ok()?;
    let key = Key::of(&(
        "chrome", ctx.execution_context, &chrome, meta.len(), stamp, runner,
        program.closure, file.to_path_buf(),
    ));
    if let Some(o) = cached(ctx, key) {
        return Some(o);
    }
    let mut cmd = command(&ctx.node.tool.path);
    cmd.current_dir(&ctx.root).arg(script).arg(file).env("FERRITS_CHROME", &chrome);
    let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(120));
    // The harness exits 0 whatever the page printed, so anything else is the
    // harness failing, and that is not an answer to keep for the next run.
    if out.status == Some(0) {
        keep(ctx, key, &out);
    }
    Some(out)
}

fn stdin_of(b: Option<&[u8]>) -> Stdin<'_> {
    match b {
        Some(b) => Stdin::Bytes(b),
        None => Stdin::Null,
    }
}

fn cached(ctx: &Ctx, key: Key) -> Option<Output> {
    if !ctx.use_cache {
        return None;
    }
    let hit = ctx.cache.get("oracle", key).and_then(|b| decode_output(&b));
    Stats::bump(if hit.is_some() { &ctx.stats.oracles_cached } else { &ctx.stats.oracles });
    hit
}

fn keep(ctx: &Ctx, key: Key, out: &Output) {
    if ctx.use_cache && !out.timed_out {
        ctx.cache.put("oracle", key, &encode_output(out));
    }
}

/// What tsc reported about the file, as the lines that name it.
///
/// A fixture that is *about* `tsconfig.json` is checked through one: the
/// flag list overrides `compilerOptions.types` and `typeRoots`, so tsc would
/// never see what the fixture tests. Such a fixture sets its own strictness,
/// and the flags are dropped rather than merged; tsc takes one or the other.
pub fn tsc_lines(ctx: &Ctx, tsc: &Tool, program: &Program, file: &Path) -> Vec<String> {
    let dir = file.parent().unwrap_or(&ctx.root);
    let project = dir.join("tsconfig.json");
    let via_project = project.is_file();
    let key = Key::of(&("tsc", &ctx.tsc_identity, program.closure, file.to_path_buf(), via_project, TSC_FLAGS));
    if ctx.use_cache
        && let Some(bytes) = ctx.cache.get("oracle", key)
    {
        Stats::bump(&ctx.stats.oracles_cached);
        return String::from_utf8_lossy(&bytes).lines().map(str::to_string).collect();
    }
    Stats::bump(&ctx.stats.oracles);
    let mut cmd = command(&tsc.path);
    cmd.current_dir(&ctx.root);
    if via_project {
        cmd.arg("-p").arg(dir).arg("--noEmit");
    } else {
        cmd.args(TSC_FLAGS).arg(file);
    }
    let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(300));
    let base = file.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let lines: Vec<String> = out.stdout_str().lines().filter(|l| l.contains(&base)).map(str::to_string).collect();
    if ctx.use_cache && !out.timed_out {
        ctx.cache.put("oracle", key, lines.join("\n").as_bytes());
    }
    lines
}

/// Holds a file to `tsc --strict`: clean, minus the codes it declares it
/// diverges on, each of which must still fire. A declared code that stops
/// firing is a failure too, so the list cannot rot into a suppression.
pub fn tsc_verdict(ctx: &Ctx, tsc: &Tool, program: &Program, file: &Path) -> Result<(), String> {
    let lines = tsc_lines(ctx, tsc, program, file);
    let mut problems = Vec::new();
    let mut rest: Vec<&String> = lines.iter().collect();
    for code in &program.header.tsc_diverges {
        let needle = format!("error {code}:");
        if !lines.iter().any(|l| l.contains(&needle)) {
            problems.push(format!("declares tsc-diverges {code} but tsc does not report it"));
        }
        rest.retain(|l| !l.contains(&needle));
    }
    let errors: Vec<&&String> = rest.iter().filter(|l| l.contains("error TS")).collect();
    if !errors.is_empty() {
        problems.push(format!("tsc --strict reports {} error(s) that ferrits accepted", errors.len()));
        for e in errors.iter().take(3) {
            problems.push(format!("  {e}"));
        }
    }
    if problems.is_empty() { Ok(()) } else { Err(problems.join("\n")) }
}
