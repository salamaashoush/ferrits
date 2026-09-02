//! `tsllvm test`: every test found compiled into one binary, run in shards.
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
use std::path::{Path, PathBuf};
use std::process::Command;

/// What the command was asked for, once the flags have been read.
pub struct Plan {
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
             Point `tsllvm test` at the TypeScript, or rename these",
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
        "// Generated by `tsllvm test`. One import per discovered file, each\n\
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
    duration: f64,
    /// How many top-level subtests this shard reported, which is what its
    /// share of the run's TAP plan is.
    plan: u64,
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
        duration: 0.0,
        plan: 0,
    };
    let mut in_failures = false;
    for line in out.split_inclusive('\n') {
        if line.starts_with("##tsllvm-counts ") {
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
            continue;
        }
        if line.starts_with("##tsllvm-failures") {
            in_failures = true;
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
/// six decimal places at most. `lib/test/report.ts` rounds the same way.
fn ms(d: f64) -> String {
    let r = (d * 1e6).round() / 1e6;
    format!("{r}")
}

/// Run the binary, once per shard, and print what they wrote as one report.
pub fn run(plan: &Plan) -> i32 {
    if plan.shards <= 1 {
        // Still named, so a test asking `t.workerId` gets the same answer it
        // gets under node's `--test`, which reports the worker it ran in
        // whether or not there was more than one.
        let status = Command::new(&plan.exe)
            .args(&plan.args)
            .arg("--test-shard=1/1")
            .status();
        return status.map(|s| s.code().unwrap_or(1)).unwrap_or(1);
    }
    let mut children = Vec::new();
    for i in 1..=plan.shards {
        let mut cmd = Command::new(&plan.exe);
        cmd.args(&plan.args)
            .arg(format!("--test-shard={i}/{}", plan.shards))
            .arg("--test-shard-child")
            .stdout(std::process::Stdio::piped());
        match cmd.spawn() {
            Ok(c) => children.push(c),
            Err(e) => {
                eprintln!("tsllvm: could not run {}: {e}", plan.exe.display());
                return 1;
            }
        }
    }
    let mut shards = Vec::new();
    for c in children {
        match c.wait_with_output() {
            Ok(o) => shards.push(split(&String::from_utf8_lossy(&o.stdout))),
            Err(e) => {
                eprintln!("tsllvm: a shard failed: {e}");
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
        duration: 0.0,
        plan: 0,
    };
    // TAP numbers a run's top-level subtests from one, and a shard only knows
    // about its own. A nested plan belongs to the suite that wrote it and
    // stays; the outer one is the whole run's and is written once, below.
    let tap = plan.reporter == "tap";
    if tap {
        println!("TAP version 13");
    }
    let mut n = 0u64;
    for s in &shards {
        if tap {
            print!("{}", renumber(&s.body, &mut n));
        } else {
            print!("{}", s.body);
        }
        total.plan += s.plan;
        total.tests += s.tests;
        total.suites += s.suites;
        total.pass += s.pass;
        total.fail += s.fail;
        total.skipped += s.skipped;
        total.todo += s.todo;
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
        println!("# cancelled 0");
        println!("# skipped {}", total.skipped);
        println!("# todo {}", total.todo);
        println!("# duration_ms {}", ms(total.duration));
    } else if plan.reporter == "spec" {
        println!("ℹ tests {}", total.tests);
        println!("ℹ suites {}", total.suites);
        println!("ℹ pass {}", total.pass);
        println!("ℹ fail {}", total.fail);
        println!("ℹ cancelled 0");
        println!("ℹ skipped {}", total.skipped);
        println!("ℹ todo {}", total.todo);
        println!("ℹ duration_ms {}", ms(total.duration));
    }
    let any: String = shards.iter().map(|s| s.failures.as_str()).collect();
    if !any.is_empty() && plan.reporter == "spec" {
        println!();
        println!("✖ failing tests:");
        print!("{any}");
    } else if !any.is_empty() {
        print!("{any}");
    }
    i32::from(total.fail > 0)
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
pub fn cached(sources: &[(PathBuf, u64)], root: &Path) -> PathBuf {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    use std::hash::{Hash, Hasher};
    for (p, stamp) in sources {
        p.to_string_lossy().hash(&mut h);
        stamp.hash(&mut h);
    }
    // The compiler's own identity, because the runtime it carries is part of
    // what the binary is: a change under `runtime/` moves this key.
    env!("TSLLVM_PACK_KEY").hash(&mut h);
    root.join(format!("t-{:016x}", h.finish()))
}

/// How many shards to divide the files between when nothing said.
///
/// One per core, capped by the file count: a shard with no file in it costs a
/// process and reports nothing. One file is one shard, which is also what
/// makes `tsllvm test one.test.ts` behave exactly as running it does.
pub fn default_shards(files: usize) -> usize {
    let cores = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(1);
    cores.min(files).max(1)
}

/// The flags `tsllvm test` reads itself, split from the ones every shard gets.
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
    let mut out: Vec<(PathBuf, u64)> = seen.into_iter().collect();
    out.sort();
    out
}
