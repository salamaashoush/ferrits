//! `ferrits test`: every test found compiled into one binary, run in shards.
//!
//! Node spawns a process per test file and pays for an engine in each of them:
//! twenty files and forty tests is 80 ms here, of which `node -e ''` alone is
//! 11. Bun does not spawn and takes 14. This compiles every discovered file
//! into **one** binary, so there is no per-file process and no engine at all;
//! what the run costs is what a binary costs to start, which is under a
//! millisecond.
//!
//! The parallelism is the shards. One binary is run once per shard with
//! `--test-shard=i/n`, the files divide between them, and each shard writes
//! its own test lines, its counts and its failures; this file stitches the
//! three together so the summary lands where node puts it. Sharding is nearly
//! free precisely because the binary is not an engine: a shard that starts in
//! under a millisecond can be made per core without the spawn costing more
//! than the tests.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// What the command was asked for, once the flags have been read.
pub struct Plan {
    /// Every test file, in discovery order, which is the order the shards
    /// divide on.
    pub files: Vec<PathBuf>,
    /// Where the binary goes, keyed on what went into it.
    pub exe: PathBuf,
    /// How many processes to divide the files between.
    pub shards: usize,
    /// Which reporter, so the summary this file prints matches the lines the
    /// shards wrote.
    pub reporter: String,
    /// Everything else, forwarded to every shard as it was written.
    pub args: Vec<String>,
}

/// Node's own default pattern, as `lib/internal/test_runner/utils.js` spells
/// it: `**/{*.test,*-test,*_test,test-*,test,test/**/*}.?(c|m)[jt]s`.
///
/// Read off node rather than invented, because a project that runs under both
/// has to find the same files. The JavaScript half of it is matched too and
/// then refused by name: this compiler builds TypeScript, and a `.js` test
/// silently not running is the one outcome a runner may not have.
fn is_test_file(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    let Some((stem, ext)) = name.rsplit_once('.') else { return false };
    if !matches!(ext, "ts" | "cts" | "mts" | "js" | "cjs" | "mjs") {
        return false;
    }
    stem.ends_with(".test")
        || stem.ends_with("-test")
        || stem.ends_with("_test")
        || stem.starts_with("test-")
        || stem == "test"
        || in_test_dir(path)
}

/// Anything under a directory called `test`, which is the last branch of
/// node's pattern.
fn in_test_dir(path: &Path) -> bool {
    path.parent()
        .into_iter()
        .flat_map(|p| p.components())
        .any(|c| c.as_os_str() == "test")
}

/// Directories nothing walks into. `node_modules` is node's own exclusion;
/// the rest are build output, and a compiled test found in one would be a
/// second copy of a test that already ran.
fn skip_dir(name: &str) -> bool {
    matches!(name, "node_modules" | ".git" | "target" | "dist" | "build" | ".cache")
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut names: Vec<PathBuf> = entries.filter_map(|e| e.ok()).map(|e| e.path()).collect();
    names.sort();
    for p in names {
        let name = p.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
        if p.is_dir() {
            if !skip_dir(&name) {
                walk(&p, out);
            }
            continue;
        }
        if is_test_file(&p) {
            out.push(p);
        }
    }
}

/// The files a set of paths names: a file is itself and a directory is
/// everything under it that matches.
pub fn discover(paths: &[String]) -> Result<Vec<PathBuf>, String> {
    let roots: Vec<PathBuf> = if paths.is_empty() {
        vec![PathBuf::from(".")]
    } else {
        paths.iter().map(PathBuf::from).collect()
    };
    let mut out = Vec::new();
    for r in &roots {
        if r.is_dir() {
            walk(r, &mut out);
        } else if r.exists() {
            // Named outright, so the pattern does not get a say: a file the
            // command was pointed at is one it was asked to run.
            out.push(r.clone());
        } else {
            return Err(format!("{}: no such file or directory", r.display()));
        }
    }
    out.sort();
    out.dedup();
    let js: Vec<&PathBuf> = out
        .iter()
        .filter(|p| {
            matches!(p.extension().and_then(|e| e.to_str()), Some("js" | "cjs" | "mjs"))
        })
        .collect();
    if !js.is_empty() {
        return Err(format!(
            "this compiler builds TypeScript, and node's pattern also matched {}. \
             Point `ferrits test` at the TypeScript, or rename these",
            js.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join(", ")
        ));
    }
    Ok(out)
}

/// The entry that imports every discovered file, plus one wrapper each.
///
/// A wrapper rather than an import in the entry, because an `import` is
/// hoisted: a file's own body runs after everything it imported has finished,
/// so a wrapper that imports one test file and then calls `__file` names that
/// file exactly when what it registered is known and nothing else has run.
pub fn generate(files: &[PathBuf], dir: &Path) -> Result<PathBuf, String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))?;
    let mut entry = String::from(
        "// Generated by `ferrits test`. One import per discovered file, each\n\
         // through a wrapper that names it once it has registered.\n",
    );
    for (i, f) in files.iter().enumerate() {
        let abs = std::fs::canonicalize(f).unwrap_or_else(|_| f.clone());
        let wrapper = dir.join(format!("f{i}.ts"));
        let body = format!(
            "import \"{}\";\nimport {{ __file }} from \"node:test\";\n__file(\"{}\");\n",
            escape(&abs.to_string_lossy()),
            escape(&abs.to_string_lossy()),
        );
        std::fs::write(&wrapper, body)
            .map_err(|e| format!("writing {}: {e}", wrapper.display()))?;
        entry.push_str("import \"./f");
        entry.push_str(&i.to_string());
        entry.push_str(".ts\";\n");
    }
    let path = dir.join("entry.ts");
    std::fs::write(&path, entry).map_err(|e| format!("writing {}: {e}", path.display()))?;
    Ok(path)
}

fn escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// The lines a shard wrote, taken apart at the markers it puts in.
struct Shard {
    body: String,
    failures: String,
    tests: u64,
    suites: u64,
    pass: u64,
    fail: u64,
    skipped: u64,
    todo: u64,
    cancelled: u64,
    duration: f64,
    /// How many top-level subtests this shard reported, which is what its
    /// share of the run's TAP plan is.
    plan: u64,
    /// The last file this shard said it was starting, and whether it ever got
    /// to the end. A shard that died has the first and not the second.
    last_file: String,
    counted: bool,
    /// The exit status of a shard that did not finish, where there was one:
    /// `None` means a signal took it.
    died: Option<Option<i32>>,
    /// What each file this shard ran cost, in the order it ran them.
    times: Vec<(String, f64)>,
}

impl Shard {
    /// Nothing counted, which is what a run that did not finish leaves.
    fn empty() -> Shard {
        Shard {
            body: String::new(),
            failures: String::new(),
            tests: 1,
            suites: 0,
            pass: 0,
            fail: 1,
            skipped: 0,
            todo: 0,
            cancelled: 0,
            duration: 0.0,
            plan: 0,
            last_file: String::new(),
            counted: false,
            died: None,
            times: Vec::new(),
        }
    }
}

fn split(out: &str) -> Shard {
    let mut s = Shard {
        body: String::new(),
        failures: String::new(),
        tests: 0,
        suites: 0,
        pass: 0,
        fail: 0,
        skipped: 0,
        todo: 0,
        cancelled: 0,
        duration: 0.0,
        plan: 0,
        last_file: String::new(),
        counted: false,
        died: None,
        times: Vec::new(),
    };
    let mut in_failures = false;
    for line in out.split_inclusive('\n') {
        if line.starts_with("##ferrits-counts ") {
            let n: Vec<&str> = line.trim_end().split(' ').skip(1).collect();
            let get = |i: usize| n.get(i).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
            s.tests = get(0);
            s.suites = get(1);
            s.pass = get(2);
            s.fail = get(3);
            s.skipped = get(4);
            s.todo = get(5);
            s.duration = n.get(6).and_then(|v| v.parse::<f64>().ok()).unwrap_or(0.0);
            s.plan = get(7);
            s.cancelled = get(8);
            s.counted = true;
            continue;
        }
        if line.starts_with("##ferrits-failures") {
            in_failures = true;
            continue;
        }
        // Which file this shard reached. A shard that dies leaves the last one
        // it announced as the one to report, which is what node names when a
        // test file takes its process down.
        if let Some(rest) = line.strip_prefix("##ferrits-file ") {
            s.last_file = rest.trim_end().to_string();
            continue;
        }
        // What a file cost, kept so the next run can divide the work rather
        // than the file count.
        if let Some(rest) = line.strip_prefix("##ferrits-time ") {
            if let Some((ms, path)) = rest.trim_end().split_once(' ')
                && let Ok(v) = ms.parse::<f64>()
            {
                s.times.push((path.to_string(), v));
            }
            continue;
        }
        if in_failures {
            s.failures.push_str(line);
        } else {
            s.body.push_str(line);
        }
    }
    s
}

/// One shard, forwarded line by line as it is written.
///
/// Buffering the whole run before printing any of it is what the shards do,
/// because their lines have to be stitched in file order and a summary put
/// between them. With one shard there is nothing to stitch, so the lines go
/// out as they are written and a long suite shows its progress.
///
/// It still goes through the child protocol rather than handing the terminal
/// straight to the binary: that is what lets a shard that dies be reported.
/// `process.exit` inside a test used to leave nothing behind at all.
fn run_single(plan: &Plan) -> i32 {
    use std::io::{BufRead, BufReader, Write};
    let mut times = String::new();
    let mut child = match Command::new(&plan.exe)
        .args(&plan.args)
        // Named even at one, so a test asking `t.workerId` gets the answer it
        // gets under node's `--test`, which reports the worker it ran in
        // whether or not there was more than one.
        .arg("--test-shard=1/1")
        .arg("--test-shard-child")
        .stdout(std::process::Stdio::piped())
        .spawn()
    {
        Ok(c) => c,
        Err(e) => {
            eprintln!("ferrits: could not run {}: {e}", plan.exe.display());
            return 1;
        }
    };
    if plan.reporter == "junit" {
        println!("<?xml version=\"1.0\" encoding=\"utf-8\"?>");
        println!("<testsuites>");
    }
    let Some(out) = child.stdout.take() else { return 1 };
    let mut counts: Option<Shard> = None;
    let mut last_file = String::new();
    let mut failures = String::new();
    let mut in_failures = false;
    let stdout = std::io::stdout();
    let mut sink = stdout.lock();
    for line in BufReader::new(out).lines() {
        let Ok(line) = line else { break };
        if let Some(rest) = line.strip_prefix("##ferrits-file ") {
            last_file = rest.to_string();
            continue;
        }
        if let Some(rest) = line.strip_prefix("##ferrits-time ") {
            times.push_str(rest);
            times.push('\n');
            continue;
        }
        if line.starts_with("##ferrits-counts ") {
            counts = Some(split(&format!("{line}\n")));
            continue;
        }
        if line.starts_with("##ferrits-failures") {
            in_failures = true;
            continue;
        }
        if in_failures {
            failures.push_str(&line);
            failures.push('\n');
            continue;
        }
        let _ = writeln!(sink, "{line}");
        let _ = sink.flush();
    }
    let status = child.wait().ok().and_then(|s| s.code());
    if !times.is_empty() {
        write_whole(&timings_path(&plan.exe), &times);
    }
    let Some(c) = counts else {
        // Nothing came back, so the run did not finish. Reported the way node
        // reports a file whose process left before it did.
        let file = if last_file.is_empty() { "a test file" } else { &last_file };
        println!("✖ {file} (0ms)");
        summary(plan, &Shard::empty(), 0);
        println!();
        println!("✖ failing tests:");
        println!();
        println!("test at {file}");
        println!("✖ {file} (0ms)");
        println!("  'test failed'");
        match status {
            Some(n) => println!("  the shard running it exited {n}"),
            None => println!("  the shard running it was killed by a signal"),
        }
        return 1;
    };
    summary(plan, &c, c.plan);
    // The block under the summary is the spec reporter's. TAP carries its
    // failures inside each result and JUnit inside each `<testcase>`, so
    // printing it there would be a second copy outside the document.
    if !failures.is_empty() && plan.reporter == "spec" {
        println!();
        println!("✖ failing tests:");
        print!("{failures}");
    }
    i32::from(c.fail > 0 || c.cancelled > 0)
}

/// The comments node closes a JUnit document with, and the close itself.
fn junit_tail(t: &Shard) {
    println!("\t<!-- tests {} -->", t.tests);
    println!("\t<!-- suites {} -->", t.suites);
    println!("\t<!-- pass {} -->", t.pass);
    println!("\t<!-- fail {} -->", t.fail);
    println!("\t<!-- cancelled {} -->", t.cancelled);
    println!("\t<!-- skipped {} -->", t.skipped);
    println!("\t<!-- todo {} -->", t.todo);
    println!("\t<!-- duration_ms {} -->", ms(t.duration));
    println!("</testsuites>");
}

/// The counts, in whichever reporter's spelling.
fn summary(plan: &Plan, t: &Shard, tap_plan: u64) {
    if plan.reporter == "junit" {
        junit_tail(t);
        return;
    }
    if plan.reporter == "tap" {
        println!("1..{tap_plan}");
        println!("# tests {}", t.tests);
        println!("# suites {}", t.suites);
        println!("# pass {}", t.pass);
        println!("# fail {}", t.fail);
        println!("# cancelled {}", t.cancelled);
        println!("# skipped {}", t.skipped);
        println!("# todo {}", t.todo);
        println!("# duration_ms {}", ms(t.duration));
    } else if plan.reporter == "spec" {
        println!("ℹ tests {}", t.tests);
        println!("ℹ suites {}", t.suites);
        println!("ℹ pass {}", t.pass);
        println!("ℹ fail {}", t.fail);
        println!("ℹ cancelled {}", t.cancelled);
        println!("ℹ skipped {}", t.skipped);
        println!("ℹ todo {}", t.todo);
        println!("ℹ duration_ms {}", ms(t.duration));
    }
}

/// A shard's TAP body with its top-level numbering continued from the last.
///
/// Only the unindented lines: an indented `ok` belongs to a suite that
/// numbers its own children, and an indented `1..k` is that suite's plan.
fn renumber(body: &str, n: &mut u64) -> String {
    let mut out = String::new();
    for line in body.split_inclusive('\n') {
        if line.starts_with("1..") {
            continue;
        }
        if let Some(rest) = line.strip_prefix("ok ").or_else(|| line.strip_prefix("not ok ")) {
            let head = if line.starts_with("not ") { "not ok" } else { "ok" };
            if let Some((_, tail)) = rest.split_once(" - ") {
                *n += 1;
                out.push_str(head);
                out.push(' ');
                out.push_str(&n.to_string());
                out.push_str(" - ");
                out.push_str(tail);
                continue;
            }
        }
        out.push_str(line);
    }
    out
}

/// Node's own resolution for a duration: whole nanoseconds divided down, so
/// six decimal places at most. `lib/node/test/report.ts` rounds the same way.
fn ms(d: f64) -> String {
    let r = (d * 1e6).round() / 1e6;
    format!("{r}")
}

/// Run the binary, once per shard, and print what they wrote as one report.
pub fn run(plan: &Plan) -> i32 {
    if plan.shards <= 1 {
        return run_single(plan);
    }
    // Where the cuts fall, from what the last run measured. The first run has
    // nothing to go on and divides evenly, which is also what happens after a
    // file is added: an unmeasured one is assumed to cost the average.
    let costs = read_timings(&timings_path(&plan.exe), &plan.files);
    let ranges = blocks(&costs, plan.shards);
    let mut children = Vec::new();
    for (i, (lo, hi)) in ranges.iter().enumerate() {
        let mut cmd = Command::new(&plan.exe);
        cmd.args(&plan.args)
            .arg(format!("--test-shard={}/{}", i + 1, ranges.len()))
            .arg(format!("--test-shard-range={lo}:{hi}"))
            .arg("--test-shard-child")
            .stdout(std::process::Stdio::piped());
        let spawned = cmd.spawn();
        match spawned {
            Ok(c) => children.push(c),
            Err(e) => {
                eprintln!("ferrits: could not run {}: {e}", plan.exe.display());
                return 1;
            }
        }
    }
    let mut shards = Vec::new();
    for c in children {
        match c.wait_with_output() {
            Ok(o) => {
                let mut s = split(&String::from_utf8_lossy(&o.stdout));
                // A shard that never wrote its counts did not reach the end of
                // its run: it exited, was killed, or crashed. Node reports the
                // file as a failing test called by its path and exits
                // non-zero, and so must this. Dropping it instead is the one
                // outcome a runner may not have, because the tests that
                // vanished read exactly like tests that passed.
                if !s.counted {
                    s.died = Some(o.status.code());
                    s.tests += 1;
                    s.fail += 1;
                }
                shards.push(s);
            }
            Err(e) => {
                eprintln!("ferrits: a shard failed: {e}");
                return 1;
            }
        }
    }

    let mut total = Shard {
        body: String::new(),
        failures: String::new(),
        tests: 0,
        suites: 0,
        pass: 0,
        fail: 0,
        skipped: 0,
        todo: 0,
        cancelled: 0,
        duration: 0.0,
        plan: 0,
        last_file: String::new(),
        counted: false,
        died: None,
        times: Vec::new(),
    };
    let mut died: Vec<(String, Option<i32>)> = Vec::new();
    // TAP numbers a run's top-level subtests from one, and a shard only knows
    // about its own. A nested plan belongs to the suite that wrote it and
    // stays; the outer one is the whole run's and is written once, below.
    let tap = plan.reporter == "tap";
    if tap {
        println!("TAP version 13");
    }
    if plan.reporter == "junit" {
        println!("<?xml version=\"1.0\" encoding=\"utf-8\"?>");
        println!("<testsuites>");
    }
    let mut n = 0u64;
    for s in &shards {
        if tap {
            print!("{}", renumber(&s.body, &mut n));
        } else {
            print!("{}", s.body);
        }
        if let Some(code) = s.died {
            let file = if s.last_file.is_empty() { "a test file" } else { &s.last_file };
            if tap {
                n += 1;
                println!("# Subtest: {file}");
                println!("not ok {n} - {file}");
                println!("  ---");
                println!("  location: '{file}'");
                println!("  failureType: 'testCodeFailure'");
                println!("  error: 'test failed'");
                println!("  code: 'ERR_TEST_FAILURE'");
                println!("  ...");
            } else {
                println!("✖ {file} (0ms)");
            }
            died.push((file.to_string(), code));
        }
        total.plan += s.plan;
        total.tests += s.tests;
        total.suites += s.suites;
        total.pass += s.pass;
        total.fail += s.fail;
        total.skipped += s.skipped;
        total.todo += s.todo;
        total.cancelled += s.cancelled;
        // The wall clock of the whole run, which is what a reader wants:
        // the shards overlapped, so adding their durations would report time
        // that was never spent.
        total.duration = total.duration.max(s.duration);
    }
    if tap {
        println!("1..{n}");
        println!("# tests {}", total.tests);
        println!("# suites {}", total.suites);
        println!("# pass {}", total.pass);
        println!("# fail {}", total.fail);
        println!("# cancelled {}", total.cancelled);
        println!("# skipped {}", total.skipped);
        println!("# todo {}", total.todo);
        println!("# duration_ms {}", ms(total.duration));
    } else if plan.reporter == "junit" {
        junit_tail(&total);
    } else if plan.reporter == "spec" {
        println!("ℹ tests {}", total.tests);
        println!("ℹ suites {}", total.suites);
        println!("ℹ pass {}", total.pass);
        println!("ℹ fail {}", total.fail);
        println!("ℹ cancelled {}", total.cancelled);
        println!("ℹ skipped {}", total.skipped);
        println!("ℹ todo {}", total.todo);
        println!("ℹ duration_ms {}", ms(total.duration));
    }
    // Kept for the next run's boundaries. Written whole rather than merged,
    // because a file that stopped being run should stop counting.
    let mut times = String::new();
    for s in &shards {
        for (path, ms) in &s.times {
            let _ = writeln!(times, "{ms} {path}");
        }
    }
    if !times.is_empty() {
        let _ = std::fs::write(timings_path(&plan.exe), times);
    }

    let mut any: String = shards.iter().map(|s| s.failures.as_str()).collect();
    for (file, code) in &died {
        // What node writes for a file whose process left before it finished:
        // the file as the test, and `'test failed'` as a string rather than an
        // error, because there is no error to have caught. The exit status
        // goes beside it, which node has nowhere to put and which is the one
        // thing a reader actually needs to chase it.
        let _ = write!(any, "\ntest at {file}\n✖ {file} (0ms)\n  'test failed'\n");
        match code {
            Some(c) => {
                let _ = writeln!(any, "  the shard running it exited {c}");
            }
            None => any.push_str("  the shard running it was killed by a signal\n"),
        }
    }
    if !any.is_empty() && plan.reporter == "spec" {
        println!();
        println!("✖ failing tests:");
        print!("{any}");
    }
    i32::from(total.fail > 0 || total.cancelled > 0 || !died.is_empty())
}

/// Where the generated entry for this set of files goes.
///
/// Named for the list and not for the process, because the entry and its
/// wrappers are files in the graph the build is keyed on: a directory that
/// moved every run put a new path in the key and made every run a miss.
pub fn entry_dir(files: &[PathBuf]) -> String {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for f in files {
        std::fs::canonicalize(f).unwrap_or_else(|_| f.clone()).to_string_lossy().hash(&mut h);
    }
    format!("e-{:016x}", h.finish())
}

/// Where a build of this graph lives, and whether one is already there.
///
/// The key is every source the graph reached, so a change anywhere under a
/// test file invalidates it and nothing else does; the compiler's own build
/// stamp goes in beside them, because the runtime it carries is part of what
/// the binary is. That is what makes a watch loop cheap: the load is a few
/// milliseconds and the rest of the build is skipped entirely.
pub fn cached(sources: &[(PathBuf, u64)], root: &Path, configuration: &str) -> PathBuf {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    use std::hash::{Hash, Hasher};
    for (p, stamp) in sources {
        p.to_string_lossy().hash(&mut h);
        stamp.hash(&mut h);
    }
    // The compiler's own identity, because the runtime it carries is part of
    // what the binary is: a change under `runtime/` moves this key.
    configuration.hash(&mut h);
    crate::runtime::pack::pack_key().hash(&mut h);
    root.join(format!("t-{:016x}", h.finish()))
}

/// Every source the build reached, kept beside the binary so a watch knows
/// what to watch without loading the graph again.
pub fn deps_path(exe: &Path) -> PathBuf {
    exe.with_extension("deps")
}

pub fn write_deps(exe: &Path, sources: &[(PathBuf, u64)]) {
    let mut out = String::new();
    for (p, _) in sources {
        out.push_str(&p.to_string_lossy());
        out.push('\n');
    }
    write_whole(&deps_path(exe), &out);
}

/// A file another `ferrits test` may be reading as this one writes it: the
/// timings decide where the next run's shards cut, and a reader that saw
/// half of them cut in the wrong places. Written beside its name and renamed
/// into place, so what a reader sees is the old file or the new one.
fn write_whole(path: &Path, text: &str) {
    let staged = path.with_extension(format!("{}.part", std::process::id()));
    if std::fs::write(&staged, text).is_ok() && std::fs::rename(&staged, path).is_err() {
        let _ = std::fs::remove_file(&staged);
    }
}

/// What the watch compares between passes: every source the build reached and
/// what the discovery answers now.
///
/// Both halves are needed. A file that changed is the ordinary case; a file
/// that appeared is the one a stamp over the last graph cannot see, and a
/// suite that never notices a new test is worse than one that rebuilds too
/// often.
fn watch_stamp(exe: &Path, paths: &[String]) -> Vec<(PathBuf, std::time::SystemTime)> {
    let mut watched: Vec<PathBuf> = Vec::new();
    if let Ok(text) = std::fs::read_to_string(deps_path(exe)) {
        watched.extend(text.lines().map(PathBuf::from));
    }
    if let Ok(found) = discover(paths) {
        for f in found {
            if !watched.contains(&f) {
                watched.push(f);
            }
        }
    }
    watched.sort();
    watched.dedup();
    watched
        .into_iter()
        .map(|p| {
            let t = std::fs::metadata(&p)
                .and_then(|m| m.modified())
                .unwrap_or(std::time::UNIX_EPOCH);
            (p, t)
        })
        .collect()
}

/// Re-run whenever anything the last build read changes.
///
/// Each pass is this binary run again rather than the work done in process:
/// the cache is keyed on the graph, so a pass that changed nothing pays the
/// load and stops, and one that changed a file pays the build it has to. It
/// also means a pass cannot leave the next one holding anything.
pub fn watch(paths: &[String], args: &[String]) -> ! {
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("ferrits: --watch cannot find this binary: {e}");
            std::process::exit(1);
        }
    };
    loop {
        let mut cmd = Command::new(&exe);
        cmd.arg("test").args(paths).args(args);
        let code = cmd.status().ok().and_then(|s| s.code()).unwrap_or(1);
        eprintln!("ferrits: waiting for a change (exit {code})");
        // The stamp is taken after the run, so a file edited while the tests
        // were running is a change the next pass sees rather than one it
        // misses.
        let last = current(&exe, paths);
        loop {
            std::thread::sleep(std::time::Duration::from_millis(120));
            if current(&exe, paths) != last {
                break;
            }
        }
    }
}

/// The stamp for this pass, over whatever binary the last build wrote.
fn current(exe: &Path, paths: &[String]) -> Vec<(PathBuf, std::time::SystemTime)> {
    // The binary a run built is named for its graph, so the watch reads the
    // dependency list of whichever one is newest rather than of one name.
    let mut newest: Option<PathBuf> = None;
    if let Some(dir) = cache_test_dir()
        && let Ok(entries) = std::fs::read_dir(&dir)
    {
        let mut best = std::time::UNIX_EPOCH;
        for e in entries.flatten() {
            let p = e.path();
            if p.extension().and_then(|x| x.to_str()) != Some("deps") {
                continue;
            }
            if let Ok(t) = e.metadata().and_then(|m| m.modified())
                && t >= best
            {
                best = t;
                newest = Some(p.with_extension(""));
            }
        }
    }
    watch_stamp(newest.as_deref().unwrap_or(exe), paths)
}

fn cache_test_dir() -> Option<PathBuf> {
    let d = crate::cache_root().join("test");
    d.is_dir().then_some(d)
}

/// Where the last run's per-file timings are kept, beside the binary they
/// were measured from.
pub fn timings_path(exe: &Path) -> PathBuf {
    exe.with_extension("times")
}

/// What each file cost last time, for the files this run is about to run.
pub fn read_timings(path: &Path, files: &[PathBuf]) -> Vec<f64> {
    let mut known: HashMap<String, f64> = HashMap::new();
    if let Ok(text) = std::fs::read_to_string(path) {
        for line in text.lines() {
            if let Some((ms, p)) = line.split_once(' ')
                && let Ok(v) = ms.parse::<f64>()
            {
                known.insert(p.to_string(), v);
            }
        }
    }
    files
        .iter()
        .map(|f| {
            let abs = std::fs::canonicalize(f).unwrap_or_else(|_| f.clone());
            // A file nothing measured is assumed to cost the average of the
            // ones that were, which keeps a new file from being free.
            known.get(&abs.to_string_lossy().to_string()).copied().unwrap_or(-1.0)
        })
        .collect()
}

/// The boundaries of each shard's block, chosen so the blocks cost the same
/// rather than hold the same number of files.
///
/// Blocks rather than every n-th file, because concatenating them has to be
/// the file order a single run would have used: that is what makes a sharded
/// report the unsharded one. What the timings change is only where the cuts
/// fall.
pub fn blocks(costs: &[f64], shards: usize) -> Vec<(usize, usize)> {
    let n = costs.len();
    if shards <= 1 || n == 0 {
        return vec![(0, n)];
    }
    let seen: Vec<f64> = costs.iter().copied().filter(|c| *c >= 0.0).collect();
    let avg = if seen.is_empty() { 1.0 } else { seen.iter().sum::<f64>() / seen.len() as f64 };
    let w: Vec<f64> = costs.iter().map(|c| if *c < 0.0 { avg } else { *c }).collect();
    let total: f64 = w.iter().sum();
    let want = total / shards as f64;
    let mut out = Vec::new();
    let mut lo = 0usize;
    let mut acc = 0.0;
    for (i, c) in w.iter().enumerate() {
        acc += c;
        let left = shards - out.len();
        // Every shard after this one still needs a file, so the cut cannot
        // take them all.
        let must_stop = n - (i + 1) == left - 1;
        if (acc >= want && left > 1 && i + 1 < n) || must_stop {
            out.push((lo, i + 1));
            lo = i + 1;
            acc = 0.0;
            if out.len() == shards - 1 {
                break;
            }
        }
    }
    if lo < n {
        out.push((lo, n));
    }
    out
}

/// How many shards to divide the files between when nothing said.
///
/// One per core, capped by the file count: a shard with no file in it costs a
/// process and reports nothing. One file is one shard, which is also what
/// makes `ferrits test one.test.ts` behave exactly as running it does.
///
/// And capped again by what there is to divide. A process costs about what a
/// small suite's tests do, so twenty of them for three milliseconds of work is
/// twenty spawns to save nothing; below the floor the run is one process,
/// which also streams its output rather than buffering it. The floor is read
/// off the last run, so the first one still fans out and the second knows
/// better.
pub fn default_shards(files: usize, measured: f64) -> usize {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    let by_core = cores.min(files).max(1);
    if measured <= 0.0 {
        return by_core;
    }
    // A shard is worth having once it has more work in it than a spawn costs,
    // which is about a millisecond here. Ten of those is the floor: below it
    // the whole run is shorter than the fan-out it would pay for.
    if measured < 10.0 {
        return 1;
    }
    by_core.min((measured / 10.0).ceil() as usize).max(1)
}

/// The flags `ferrits test` reads itself, split from the ones every shard gets.
pub fn split_args(args: &[String]) -> (Vec<String>, Vec<String>, Option<usize>, String) {
    let mut paths = Vec::new();
    let mut forward = Vec::new();
    let mut shards = None;
    let mut reporter = "spec".to_string();
    for a in args {
        if let Some(v) = a.strip_prefix("--shards=") {
            shards = v.parse::<usize>().ok();
        } else if let Some(v) = a.strip_prefix("--test-reporter=") {
            reporter = v.to_string();
            forward.push(a.clone());
        } else if a.starts_with('-') {
            forward.push(a.clone());
        } else {
            paths.push(a.clone());
        }
    }
    (paths, forward, shards, reporter)
}

/// What went into the binary, as the loader saw it.
pub fn graph_stamp(graph: &crate::loader::Graph<'_>) -> Vec<(PathBuf, u64)> {
    let mut seen: HashMap<PathBuf, u64> = HashMap::new();
    for u in &graph.units {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        use std::hash::{Hash, Hasher};
        u.source.hash(&mut h);
        seen.insert(u.path.clone(), h.finish());
    }
    for (path, source) in &graph.compilation.features.sources {
        use std::hash::{Hash, Hasher};
        let mut hash = std::collections::hash_map::DefaultHasher::new();
        source.hash(&mut hash);
        seen.insert(path.clone(), hash.finish());
    }
    for group in &graph.native_groups {
        use std::hash::{Hash, Hasher};
        let mut hash_file = |p: PathBuf| {
            if let Ok(bytes) = std::fs::read(&p) {
                let mut h = std::collections::hash_map::DefaultHasher::new();
                bytes.hash(&mut h);
                seen.insert(p, h.finish());
            }
        };
        for rel in &group.sources {
            hash_file(group.package_root.join(rel));
        }
        for rel in &group.abi_headers {
            hash_file(group.package_root.join(rel));
        }
        for bh in &group.browser_hosts {
            hash_file(group.package_root.join(&bh.file));
        }
        for inc in &group.includes {
            let dir = group.package_root.join(inc);
            if let Ok(entries) = std::fs::read_dir(&dir) {
                for entry in entries.flatten() {
                    let p = entry.path();
                    if matches!(
                        p.extension().and_then(|e| e.to_str()),
                        Some("h" | "hh" | "hpp" | "hxx" | "inc")
                    ) {
                        hash_file(p);
                    }
                }
            }
        }
    }
    let mut out: Vec<(PathBuf, u64)> = seen.into_iter().collect();
    out.sort();
    out
}
