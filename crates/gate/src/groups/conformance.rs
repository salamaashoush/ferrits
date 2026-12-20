//! The contract: a program behaves here the way it behaves under node.
//!
//! Output, both streams in write order, and the exit status, byte for byte
//! and number for number. What `just conformance` held between
//! them, as one group: the plain build of every example, the `--strict-f64`
//! build of the ones representation selection can move, the extensions
//! against their references, the programs whose observable is the exit
//! status, and the ones written to diverge.

use std::path::Path;

use crate::build::{self, RunSpec, diff_head};
use crate::ctx::Ctx;
use crate::oracle;
use crate::program::{Program, main_files, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "conformance";

/// Every program the conformance comparison covers: the examples, and the
/// fixtures under `tests/` an engine can run.
pub fn programs(ctx: &Ctx) -> Vec<Program> {
    let tests = ctx.root.join("tests");
    let mut files = ts_files(&ctx.root.join("examples"));
    files.extend(ts_files(&tests.join("conformance")));
    files.extend(main_files(&tests.join("wasm")));
    files.extend(ts_files(&tests.join("extensions")).into_iter().filter(|p| p.to_string_lossy().ends_with(".reference.ts")));
    files.extend(main_files(&tests.join("modules")));
    files.iter().map(|p| Program::load(&ctx.root, p)).collect()
}

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let mut out = Vec::new();
    for p in programs(ctx) {
        let name = p.name.clone();
        out.push(Check::new(GROUP, name, move |ctx| against_node(ctx, &p, &[])));
    }
    // Representation selection is the one thing `--strict-f64` turns off,
    // and the top-level examples and the module programs are where it acts.
    let ex = ctx.root.join("examples");
    let tests = ctx.root.join("tests");
    let mut strict = ts_files(&ex);
    strict.extend(main_files(&tests.join("modules")));
    for path in strict {
        let p = Program::load(&ctx.root, &path);
        let name = format!("{} --strict-f64", p.name);
        out.push(Check::new(GROUP, name, move |ctx| against_node(ctx, &p, &["--strict-f64"])));
    }
    // `--fast-math` may reorder floating point, so only integer-exact
    // programs are held to identical output there.
    for stem in ["control", "hello"] {
        let path = ex.join(format!("{stem}.ts"));
        if !path.is_file() {
            continue;
        }
        let p = Program::load(&ctx.root, &path);
        let name = format!("{} --fast-math", p.name);
        out.push(Check::new(GROUP, name, move |ctx| against_node(ctx, &p, &["--fast-math"])));
    }
    for path in ts_files(&tests.join("timing")) {
        let p = Program::load(&ctx.root, &path);
        out.push(Check::new(GROUP, p.name.clone(), move |ctx| timing(ctx, &p)));
    }
    for path in ts_files(&tests.join("extensions")) {
        if path.to_string_lossy().ends_with(".reference.ts") {
            continue;
        }
        let p = Program::load(&ctx.root, &path);
        out.push(Check::new(GROUP, p.name.clone(), move |ctx| extension(ctx, &p)));
    }
    // A multi-file one is a directory holding `main.ts`, the way a worker's
    // program is under `tests/modules/`.
    let mut exits = ts_files(&tests.join("exit_status"));
    exits.extend(main_files(&tests.join("exit_status")));
    for path in exits {
        let p = Program::load(&ctx.root, &path);
        out.push(Check::new(GROUP, p.name.clone(), move |ctx| exit_status(ctx, &p)));
    }
    for path in ts_files(&tests.join("divergent")) {
        let p = Program::load(&ctx.root, &path);
        out.push(Check::new(GROUP, p.name.clone(), move |ctx| divergent(ctx, &p)));
    }
    out.push(Check::new(GROUP, "a running program's output is readable before it exits", still_running));
    out
}

/// Whether node can be compared against on this file, and why not.
fn node_note(ctx: &Ctx, p: &Program) -> Option<String> {
    if !ctx.node.enums && p.header.has_enum {
        return Some(format!("node {} strips types and cannot run an enum", ctx.node.tool.version));
    }
    p.header.engine_lacks.iter().find(|(e, _)| e == "node").map(|(_, what)| format!("node has no {what}"))
}

/// The ordinary comparison: build, run, hold to node's output and status.
fn against_node(ctx: &Ctx, p: &Program, flags: &[&str]) -> Outcome {
    if let Some((line, name)) = &p.header.unknown {
        return Outcome::Fail(format!("line {line}: `{name}:` is not a directive this gate knows"));
    }
    if let Some(why) = &p.header.not_in_conformance {
        return Outcome::Skip(why.clone());
    }
    let ef = p.engine_file().to_path_buf();
    let input = p.header.stdin.as_deref();
    let beside = p.path.parent().unwrap_or(&ctx.root);
    let args: Vec<String> = p.header.args.iter().map(|a| beside.join(a).display().to_string()).collect();
    let native = p.header.engines_only.is_none();
    let mine = if native {
        let art = match build::build(ctx, p, flags) {
            Ok(a) => a,
            Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 3))),
        };
        let out = build::run(ctx, p, &art, &RunSpec { args: &args, stdin: input, timeout: ctx.timeout, ..RunSpec::default() });
        if out.timed_out {
            return Outcome::Fail(format!("timed out after {}s", ctx.timeout.as_secs()));
        }
        Some(out)
    } else {
        None
    };
    if let Some(note) = node_note(ctx, p) {
        return Outcome::Pass(format!("not compared: {note}"));
    }
    let theirs = oracle::node(ctx, p, &ef, input, &args);
    if theirs.timed_out {
        return Outcome::Fail(format!("node timed out after {}s on {}", ctx.timeout.as_secs(), ctx.rel(&ef)));
    }
    let Some(mine) = mine else {
        return Outcome::Pass(format!("node ran it; {}", p.header.engines_only.clone().unwrap_or_default()));
    };
    match compare(ctx, &mine, &theirs, &ef) {
        Outcome::Fail(_) => {
            let again = oracle::node_again(ctx, p, &ef, input, &args);
            match compare(ctx, &mine, &again, &ef) {
                Outcome::Pass(_) if again.stdout != theirs.stdout || again.shell_status() != theirs.shell_status() => {
                    Outcome::Pass("node's first answer differed from its second; matched the second".into())
                }
                other => other,
            }
        }
        other => other,
    }
}

fn compare(ctx: &Ctx, mine: &crate::proc::Output, theirs: &crate::proc::Output, ef: &Path) -> Outcome {
    if mine.stdout != theirs.stdout {
        return Outcome::Fail(format!("output differs from node on {}\n{}", ctx.rel(ef), build::show_diff(&mine.stdout, &theirs.stdout, "node", 8)));
    }
    if mine.shell_status() != theirs.shell_status() {
        return Outcome::Fail(format!("exit {} where node exits {}", mine.shell_status(), theirs.shell_status()));
    }
    Outcome::Pass(String::new())
}

/// Programs that print a timing on the first line: everything after it must
/// still match, and the timing itself differs by construction.
fn timing(ctx: &Ctx, p: &Program) -> Outcome {
    let art = match build::build(ctx, p, &[]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 3))),
    };
    let mine = build::run(ctx, p, &art, &RunSpec { timeout: ctx.timeout, ..RunSpec::default() });
    let theirs = oracle::node(ctx, p, p.engine_file(), None, &[]);
    let a = after_first_line(&mine.stdout);
    let b = after_first_line(&theirs.stdout);
    if a != b {
        return Outcome::Fail(format!("output after the timing line differs from node\n{}", diff_head(a, b, 6)));
    }
    Outcome::Pass("result compared, timing ignored".into())
}

pub fn after_first_line(b: &[u8]) -> &[u8] {
    match b.iter().position(|&c| c == b'\n') {
        Some(i) => &b[i + 1..],
        None => &[],
    }
}

/// A construct JavaScript does not have, checked against the same program
/// written by hand beside it: ferrits runs the extension, node runs the
/// reference, and output and exit status must agree.
fn extension(ctx: &Ctx, p: &Program) -> Outcome {
    let Some(reference) = p.reference.clone() else {
        return Outcome::Fail("has no .reference.ts to check it against".into());
    };
    let art = match build::build(ctx, p, &[]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 3))),
    };
    let mine = build::run(ctx, p, &art, &RunSpec { timeout: ctx.timeout, ..RunSpec::default() });
    if mine.timed_out {
        return Outcome::Fail(format!("timed out after {}s", ctx.timeout.as_secs()));
    }
    let mut theirs = oracle::node(ctx, p, &reference, None, &[]);
    if mine.stdout != theirs.stdout || mine.shell_status() != theirs.shell_status() {
        theirs = oracle::node_again(ctx, p, &reference, None, &[]);
    }
    // The exit status as well as the output: a deadlocked scope is a program
    // whose whole observable is the status, and its reference is a plain
    // unsettled `await`, which node exits 13 on.
    if mine.shell_status() != theirs.shell_status() {
        return Outcome::Fail(format!("exit {}, the engine exits {} on {}", mine.shell_status(), theirs.shell_status(), ctx.rel(&reference)));
    }
    if mine.stdout != theirs.stdout {
        return Outcome::Fail(format!("output differs from node on {}\n{}", ctx.rel(&reference), diff_head(&mine.stdout, &theirs.stdout, 6)));
    }
    Outcome::Pass(format!("exit {} and output, vs the reference under node", mine.shell_status()))
}

/// Programs whose observable is the exit status. The failure these catch is
/// a spin, so a timeout here is the bug rather than a slow machine.
fn exit_status(ctx: &Ctx, p: &Program) -> Outcome {
    let art = match build::build(ctx, p, &[]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 3))),
    };
    let mine = build::run(ctx, p, &art, &RunSpec { timeout: ctx.timeout, ..RunSpec::default() });
    if mine.timed_out {
        return Outcome::Fail("timed out: nothing can settle it and it never exited".into());
    }
    let theirs = oracle::node(ctx, p, p.engine_file(), None, &[]);
    if mine.shell_status() != theirs.shell_status() {
        return Outcome::Fail(format!("exit {}, node exits {}", mine.shell_status(), theirs.shell_status()));
    }
    // Node's report carries a source excerpt and a stack this compiler does
    // not build. A file that says so is checked on exit status and on having
    // printed something.
    if p.header.output_diverges {
        if mine.stdout.is_empty() {
            return Outcome::Fail(format!("exit {} as node, but printed nothing", mine.shell_status()));
        }
        return Outcome::Pass(format!("exit {} as node, output diverges as documented", mine.shell_status()));
    }
    if mine.stdout != theirs.stdout {
        return Outcome::Fail(format!("output differs from node\n{}", diff_head(&mine.stdout, &theirs.stdout, 4)));
    }
    Outcome::Pass(format!("exit {}, as node", mine.shell_status()))
}

/// Programs that are *expected* to differ, each with the reason at the top.
/// Most are integer representation above 2^53 and must still reproduce the
/// JavaScript answer under `--strict-f64`; one that says `irreconcilable`
/// has no flag that does.
fn divergent(ctx: &Ctx, p: &Program) -> Outcome {
    let theirs = oracle::node(ctx, p, p.engine_file(), None, &[]);
    let mine = match build::build(ctx, p, &[]) {
        Ok(art) => build::run(ctx, p, &art, &RunSpec { timeout: ctx.timeout, ..RunSpec::default() }).stdout,
        Err(_) => Vec::new(),
    };
    if mine == theirs.stdout {
        return Outcome::Fail("expected to diverge in default mode, but matched".into());
    }
    if p.header.irreconcilable {
        return Outcome::Pass("diverges as documented, and no flag reconciles it".into());
    }
    let art = match build::build(ctx, p, &["--strict-f64"]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile --strict-f64: {}", build::head(&e, 3))),
    };
    let strict = build::run(ctx, p, &art, &RunSpec { timeout: ctx.timeout, ..RunSpec::default() });
    if strict.stdout != theirs.stdout {
        return Outcome::Fail(format!("--strict-f64 differs from node\n{}", diff_head(&strict.stdout, &theirs.stdout, 6)));
    }
    Outcome::Pass("diverges as documented; --strict-f64 matches".into())
}

/// What a program has printed has to be on the other side before it exits.
/// libc block-buffers anything that is not a terminal, so a server that
/// wrote its port and then served for an hour showed nothing for that hour.
/// Every other program here exits promptly, and exiting flushes; this one
/// reads the output of a program that is still running and then kills it.
fn still_running(ctx: &Ctx) -> Outcome {
    let dir = ctx.scratch.dir("running");
    let src = dir.join("still_running.ts");
    let text = "import { listen } from \"node:net/promises\";\nconsole.log(\"first\");\nconsole.log(\"second\");\nconst l = await listen(0);\nawait l.accept();\n";
    if let Err(e) = std::fs::write(&src, text) {
        return Outcome::Fail(format!("writing {}: {e}", src.display()));
    }
    let p = Program::load(&ctx.root, &src);
    let art = match build::build(ctx, &p, &[]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 3))),
    };
    let out_path = dir.join("out");
    let Ok(out_file) = std::fs::File::create(&out_path) else {
        return Outcome::Fail("could not create the capture file".into());
    };
    let Ok(dup) = out_file.try_clone() else {
        return Outcome::Fail("could not clone the capture file".into());
    };
    let mut cmd = std::process::Command::new(&art.exe);
    cmd.stdout(out_file).stderr(dup).stdin(std::process::Stdio::null());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Outcome::Fail(format!("could not start it: {e}")),
    };
    // Long enough that a flushed line has certainly arrived and short enough
    // that a wedged one has not turned into a slow suite.
    std::thread::sleep(std::time::Duration::from_secs(2));
    let gone = matches!(child.try_wait(), Ok(Some(_)));
    let got = std::fs::read(&out_path).unwrap_or_default();
    let _ = child.kill();
    let _ = child.wait();
    if gone {
        return Outcome::Fail("it exited, so this proves nothing".into());
    }
    if got == b"first\nsecond\n" {
        Outcome::Pass(String::new())
    } else {
        Outcome::Fail(format!("read {:?}, wanted both lines", String::from_utf8_lossy(&got)))
    }
}
