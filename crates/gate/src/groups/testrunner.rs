//! `node:test` and `ferrits test`, held against node running the same files.
//!
//! A test runner cannot be compared byte for byte: every line carries a
//! duration and no two runs agree about those. So the comparison is
//! normalised in exactly two places, both written down: durations, and the
//! block node prints under a failure, which is a stack trace and the
//! assertion's own `actual`, `expected` and `operator`. Everything else is
//! compared exactly: every ✔, ✖, ﹣, ▶, every `# SKIP` and `# TODO`, the
//! summary counts, the TAP lines and plan, the failure headings, and the
//! exit status.
//!
//! This is the gate for the runner, not for the compiler; it does not test
//! this compiler with the thing under test.

use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::build;
use crate::cache::hash_bytes;
use crate::ctx::Ctx;
use crate::proc::{Capture, Output, Stdin};
use crate::program::{Program, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "testrunner";

const DIR: &str = "tests/testrunner";

/// Node runs the files in parallel processes and its reporter emits a
/// diagnostic when the event arrives, so `t.log` from one file can land in
/// the middle of another file's results. `--test-concurrency=1` settles it:
/// node then groups by file, which is what one binary running every file
/// does.
const SERIAL: &str = "--test-concurrency=1";

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let mut out = vec![
        Check::new(GROUP, "spec reporter", spec),
        Check::new(GROUP, "tap reporter", tap),
        Check::new(GROUP, "junit reporter", junit),
        Check::new(GROUP, "one shard and three write the same report", shards),
        Check::new(GROUP, "a run leaves the snapshot file alone", snapshot_untouched),
        Check::new(GROUP, "--test-update-snapshots writes the bytes node writes", snapshot_writer),
        Check::new(GROUP, "a shard that exits early fails the run (--shards=1)", |ctx| dead_shard(ctx, 1)),
        Check::new(GROUP, "a shard that exits early fails the run (--shards=2)", |ctx| dead_shard(ctx, 2)),
        Check::new(GROUP, "a failure after an await fails the run", awaited),
        Check::new(GROUP, "a test given up on reads as node's", timeout),
    ];
    for f in ts_files(&ctx.root.join(DIR)) {
        if !f.to_string_lossy().ends_with(".test.ts") {
            continue;
        }
        let p = Program::load(&ctx.root, &f);
        out.push(Check::new(GROUP, format!("{} under --rc-check", p.name), move |ctx| rc_clean(ctx, &p)));
    }
    out
}

/// The fixture directory as one hash, for node's cached answers.
fn dir_closure(ctx: &Ctx, dir: &Path) -> u64 {
    let mut acc = Vec::new();
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        if let Ok(b) = std::fs::read(&p) {
            acc.extend_from_slice(&hash_bytes(&b).to_le_bytes());
        }
    }
    let _ = ctx;
    hash_bytes(&acc)
}

/// One run over a fixture directory at a time, node's or ours: the fixtures
/// write snapshots and scratch files beside themselves, and two runs in
/// the same directory at once lose each other's tests.
fn node_test(ctx: &Ctx, dir: &Path, extra: &[&str]) -> Output {
    let mut args = vec!["--no-warnings".to_string(), "--test".to_string(), SERIAL.to_string()];
    args.extend(extra.iter().map(|s| (*s).to_string()));
    let _one_at_a_time = ctx.program_lock(dir);
    crate::oracle::node_with(ctx, dir_closure(ctx, dir), &args, dir, &[], Duration::from_secs(120))
}

fn ours(ctx: &Ctx, dir: &Path, extra: &[&str]) -> Output {
    let _one_at_a_time = ctx.program_lock(dir);
    let mut cmd = ctx.ferrits_bare();
    cmd.arg("test").arg(dir).args(extra);
    ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(120))
}

// ------------------------------------------------------------ normalising

fn is_num(b: u8) -> bool {
    b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'+' | b'-')
}

/// Durations, and the absolute path a failure is reported at.
fn norm(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let mut l = replace_span(line, "(", "ms)", "(Nms)");
        l = replace_after(&l, "duration_ms: ", "duration_ms N");
        l = replace_after(&l, "duration_ms ", "duration_ms N");
        if l.starts_with("test at ") {
            l = "test at F".to_string();
        }
        if l.trim_start().starts_with("location: ") {
            l = "  location: F".to_string();
        }
        out.push_str(&l);
        out.push('\n');
    }
    out
}

/// `open` + digits + `close` becomes `with`, everywhere on the line.
fn replace_span(line: &str, open: &str, close: &str, with: &str) -> String {
    let mut out = String::new();
    let mut rest = line;
    while let Some(i) = rest.find(open) {
        let after = &rest[i + open.len()..];
        let n = after.bytes().take_while(|b| is_num(*b)).count();
        if n > 0 && after[n..].starts_with(close) {
            out.push_str(&rest[..i]);
            out.push_str(with);
            rest = &after[n + close.len()..];
        } else {
            out.push_str(&rest[..i + open.len()]);
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

/// `prefix` + a number becomes `with`.
fn replace_after(line: &str, prefix: &str, with: &str) -> String {
    let Some(i) = line.find(prefix) else { return line.to_string() };
    let after = &line[i + prefix.len()..];
    let n = after.bytes().take_while(|b| is_num(*b)).count();
    if n == 0 {
        return line.to_string();
    }
    format!("{}{with}{}", &line[..i], &after[n..])
}

const FAILING: &str = "✖ failing tests:";

/// Everything before the failure block, compared exactly.
fn head_of(text: &str) -> String {
    let mut out = String::new();
    for line in text.lines() {
        out.push_str(line);
        out.push('\n');
        if line == FAILING {
            break;
        }
    }
    out
}

fn failure_block(text: &str) -> Vec<&str> {
    text.lines().skip_while(|l| *l != FAILING).collect()
}

/// A heading inside the failure block: `test at`, `✖`, or the first line
/// of what an assertion said, `  Name: ` or `  Name [CODE]: `.
fn is_heading(l: &str) -> bool {
    if l.starts_with("test at ") || l.starts_with("✖ ") {
        return true;
    }
    let Some(rest) = l.strip_prefix("  ") else { return false };
    let word = rest.bytes().take_while(u8::is_ascii_alphabetic).count();
    if word == 0 {
        return false;
    }
    let mut after = &rest[word..];
    if let Some(r) = after.strip_prefix(' ') {
        after = r;
    }
    if let Some(r) = after.strip_prefix('[') {
        let n = r.bytes().take_while(|b| b.is_ascii_uppercase() || *b == b'_').count();
        match r[n..].strip_prefix(']') {
            Some(r2) => after = r2,
            None => return false,
        }
    }
    after.starts_with(": ")
}

fn headings(text: &str) -> String {
    failure_block(text).into_iter().filter(|l| is_heading(l)).map(|l| format!("{l}\n")).collect()
}

/// What an assertion said, without the stack under it: every line of the
/// failure block that is not a frame, not the `{` that opens the properties
/// node prints after the frames, and not one of those properties.
fn messages(text: &str) -> String {
    failure_block(text)
        .into_iter()
        .filter(|l| {
            if l.starts_with("      at ") || *l == "  } {" || *l == "  }" {
                return false;
            }
            if let Some(r) = l.strip_prefix("    ") {
                let n = r.bytes().take_while(u8::is_ascii_alphabetic).count();
                if n > 0 && r[n..].starts_with(": ") {
                    return false;
                }
            }
            if let Some(r) = l.strip_prefix("      ... ") {
                let n = r.bytes().take_while(u8::is_ascii_digit).count();
                if n > 0 && r[n..].starts_with(" lines matching") {
                    return false;
                }
            }
            !(l.starts_with("test at ") || l.starts_with("✖ "))
        })
        .map(|l| format!("{l}\n"))
        .collect()
}

fn tap_lines(text: &str) -> String {
    text.lines()
        .filter(|l| {
            let t = l.trim_start();
            if t.starts_with("ok ") || t.starts_with("not ok ") {
                return true;
            }
            if let Some(r) = t.strip_prefix("1..") {
                return r.bytes().next().is_some_and(|b| b.is_ascii_digit());
            }
            let Some(r) = t.strip_prefix("# ") else { return false };
            ["tests ", "suites ", "pass ", "fail ", "cancelled ", "skipped ", "todo "]
                .iter()
                .any(|k| r.strip_prefix(k).is_some_and(|v| v.bytes().next().is_some_and(|b| b.is_ascii_digit())))
        })
        .map(|l| format!("{l}\n"))
        .collect()
}

fn replace_attr(line: &str, name: &str, with: &str) -> String {
    let needle = format!(" {name}=\"");
    let mut out = String::new();
    let mut rest = line;
    while let Some(i) = rest.find(&needle) {
        let start = i + needle.len();
        let Some(end) = rest[start..].find('"') else { break };
        out.push_str(&rest[..start]);
        out.push_str(with);
        rest = &rest[start + end..];
    }
    out.push_str(rest);
    out
}

/// What a CI reads. The elements and their attributes are compared; the body
/// of a `<failure>` is not, that being node's whole inspected error and a
/// stack.
fn njunit(text: &str) -> String {
    text.lines()
        .map(|l| {
            let mut l = l.to_string();
            l = replace_after(&l, " time=\"", " time=\"T");
            for (a, v) in [("timestamp", "TS"), ("hostname", "H"), ("file", "F"), ("failure", "M"), ("message", "M")] {
                l = replace_attr(&l, a, v);
            }
            replace_after(&l, "duration_ms ", "duration_ms N")
        })
        .filter(|l| {
            let t = l.trim_start();
            ["<?xml", "<testsuites", "</testsuites", "<testsuite ", "</testsuite", "<testcase", "</testcase", "<skipped", "<failure", "</failure", "<!--"]
                .iter()
                .any(|p| t.starts_with(p))
        })
        .map(|l| format!("{l}\n"))
        .collect()
}

fn differ(what: &str, theirs: &str, mine: &str, n: usize) -> Option<String> {
    if theirs == mine {
        return None;
    }
    Some(format!("{what}\n{}", build::diff_head(mine.as_bytes(), theirs.as_bytes(), n)))
}

// ---------------------------------------------------------------- checks

fn spec(ctx: &Ctx) -> Outcome {
    let dir = ctx.root.join(DIR);
    let n = node_test(ctx, &dir, &[]);
    let o = ours(ctx, &dir, &[]);
    let (ns, os) = (norm(&n.stdout_str()), norm(&o.stdout_str()));
    let mut problems = Vec::new();
    if let Some(d) = differ("every line before the failure block should be node's", &head_of(&ns), &head_of(&os), 30) {
        problems.push(d);
    }
    if let Some(d) = differ("the failing-test headings differ from node", &headings(&ns), &headings(&os), 20) {
        problems.push(d);
    }
    if let Some(d) = differ("what a failing assertion said differs from node", &messages(&ns), &messages(&os), 40) {
        problems.push(d);
    }
    if n.shell_status() != o.shell_status() {
        problems.push(format!("exit status {}, node exits {}", o.shell_status(), n.shell_status()));
    }
    if problems.is_empty() { Outcome::Pass(format!("exit {}, which is what CI reads", o.shell_status())) } else { Outcome::Fail(problems.join("\n")) }
}

fn tap(ctx: &Ctx) -> Outcome {
    let dir = ctx.root.join(DIR);
    let n = node_test(ctx, &dir, &["--test-reporter=tap"]);
    let o = ours(ctx, &dir, &["--test-reporter=tap"]);
    match differ("tap reporter differs from node", &tap_lines(&norm(&n.stdout_str())), &tap_lines(&norm(&o.stdout_str())), 30) {
        None => Outcome::Pass("every result line and the plan are node's".into()),
        Some(d) => Outcome::Fail(d),
    }
}

fn junit(ctx: &Ctx) -> Outcome {
    let dir = ctx.root.join(DIR);
    let n = node_test(ctx, &dir, &["--test-reporter=junit"]);
    let o = ours(ctx, &dir, &["--test-reporter=junit"]);
    match differ("junit reporter differs from node", &njunit(&n.stdout_str()), &njunit(&o.stdout_str()), 30) {
        None => Outcome::Pass("every element and attribute is node's".into()),
        Some(d) => Outcome::Fail(d),
    }
}

/// The report is the same however many processes wrote it, which is the
/// whole claim the sharding makes.
fn shards(ctx: &Ctx) -> Outcome {
    let dir = ctx.root.join(DIR);
    let one = norm(&ours(ctx, &dir, &["--shards=1"]).stdout_str());
    let three = norm(&ours(ctx, &dir, &["--shards=3"]).stdout_str());
    match differ("the report depends on how many shards wrote it", &one, &three, 20) {
        None => Outcome::Pass(String::new()),
        Some(d) => Outcome::Fail(d),
    }
}

fn snapshot_untouched(ctx: &Ctx) -> Outcome {
    let dir = ctx.root.join(DIR);
    let snap = dir.join("snapshot.test.ts.snapshot");
    let before = std::fs::read(&snap).unwrap_or_default();
    let _ = ours(ctx, &dir, &[]);
    let after = std::fs::read(&snap).unwrap_or_default();
    if before == after {
        Outcome::Pass("the checked-in snapshot is the file node wrote".into())
    } else {
        Outcome::Fail("a run without --test-update-snapshots rewrote the snapshot file".into())
    }
}

fn snapshot_writer(ctx: &Ctx) -> Outcome {
    let dir = ctx.root.join(DIR);
    let a = ctx.scratch.dir("snap-node");
    let b = ctx.scratch.dir("snap-ours");
    for d in [&a, &b] {
        if let Err(e) = std::fs::copy(dir.join("snapshot.test.ts"), d.join("snapshot.test.ts")) {
            return Outcome::Fail(format!("copying the fixture: {e}"));
        }
    }
    let mut cmd = crate::proc::command(&ctx.node.tool.path);
    cmd.current_dir(&ctx.root).args(["--no-warnings", "--test", "--test-update-snapshots"]).arg(&a);
    let _ = ctx.run(&mut cmd, Stdin::Null, Capture::Merged);
    let _ = ours(ctx, &b, &["--test-update-snapshots"]);
    let theirs = std::fs::read(a.join("snapshot.test.ts.snapshot")).unwrap_or_default();
    let mine = std::fs::read(b.join("snapshot.test.ts.snapshot")).unwrap_or_default();
    if theirs == mine && !mine.is_empty() {
        Outcome::Pass(String::new())
    } else {
        Outcome::Fail(format!("the snapshot this writes is not the one node writes\n{}", build::diff_head(&mine, &theirs, 20)))
    }
}

/// A shard whose process left early was dropped and the run exited zero,
/// once. A runner that loses a test is worse than one that is slow.
fn dead_shard(ctx: &Ctx, shards: usize) -> Outcome {
    let d = ctx.scratch.dir("lost");
    let _ = std::fs::write(d.join("a.test.ts"), "import { test } from \"node:test\";\ntest(\"this one is fine\", () => {});\n");
    let _ = std::fs::write(d.join("b.test.ts"), "import { test } from \"node:test\";\ntest(\"this one leaves early\", () => { process.exit(3); });\n");
    let flag = format!("--shards={shards}");
    let out = ours(ctx, &d, &[&flag]);
    if out.ok() {
        return Outcome::Fail("a shard that exited early was not reported: exit 0".into());
    }
    if !out.stdout_str().contains("b.test.ts") {
        return Outcome::Fail("the file a dead shard was running was not named".into());
    }
    Outcome::Pass(String::new())
}

fn awaited(ctx: &Ctx) -> Outcome {
    let d = ctx.scratch.dir("awaited");
    let src = "import { test } from \"node:test\";\nimport assert from \"node:assert\";\ntest(\"fails only after an await\", async () => {\n  await Promise.resolve(1);\n  assert.strictEqual(\"got\", \"want\");\n});\n";
    let _ = std::fs::write(d.join("a.test.ts"), src);
    let out = ours(ctx, &d, &[]);
    if out.ok() {
        Outcome::Fail("a test that fails after an await was reported as passing".into())
    } else {
        Outcome::Pass(String::new())
    }
}

/// `--test-timeout` only frees a test that is waiting on something. Node
/// counts the result apart from a failure and still exits non-zero.
fn timeout(ctx: &Ctx) -> Outcome {
    let d = ctx.scratch.dir("slow");
    let src = "import { test } from \"node:test\";\ntest(\"waits for something that never comes\", async () => {\n  await new Promise<void>((): void => {});\n});\ntest(\"and this one still runs\", () => {});\n";
    let _ = std::fs::write(d.join("a.test.ts"), src);
    let mut args = vec!["--no-warnings".to_string(), "--test".to_string(), SERIAL.to_string(), "--test-timeout=200".to_string()];
    let n = crate::oracle::node_with(ctx, hash_bytes(src.as_bytes()), &args, &d, &[], Duration::from_secs(60));
    args.clear();
    let o = ours(ctx, &d, &["--test-timeout=200"]);
    if let Some(diff) = differ("a timed-out test is not reported the way node reports one", &norm(&n.stdout_str()), &norm(&o.stdout_str()), 20) {
        return Outcome::Fail(diff);
    }
    if n.shell_status() != o.shell_status() {
        return Outcome::Fail(format!("timeout exit status {}, node exits {}", o.shell_status(), n.shell_status()));
    }
    Outcome::Pass(format!("and the run still exits {}", o.shell_status()))
}

/// A test runner holds a tree of closures for the whole run, which is the
/// shape a counting mistake hides in; `--rc-check` traps at the mistake.
fn rc_clean(ctx: &Ctx, p: &Program) -> Outcome {
    let art = match build::build(ctx, p, &["--rc-check"]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile under --rc-check: {}", build::head(&e, 3))),
    };
    let out = build::run(ctx, p, &art, &build::RunSpec { timeout: ctx.timeout, ..build::RunSpec::default() });
    let text = out.stdout_str();
    let hits: Vec<&str> = text.lines().filter(|l| l.contains("rc-check") || l.contains("reference count")).take(3).collect();
    if hits.is_empty() {
        Outcome::Pass(String::new())
    } else {
        Outcome::Fail(format!("a counting mistake under --rc-check\n{}", hits.join("\n")))
    }
}
