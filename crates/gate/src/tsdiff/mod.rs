//! Where this compiler's checker and `tsc` disagree about what a value may be.
//!
//! The checker is this project's own and is meant to answer what TypeScript
//! answers, and a disagreement shows up as a refusal of a program `tsc`
//! accepts, or worse as a program built against a type `tsc` would not give.
//! This puts a number on it. Both are asked the type of every identifier read
//! and every `a.b`, both answers are reduced to the kinds of value they admit
//! (`string`, `null`, `object` and the rest), and every site is one of four:
//! the two agree, this checker admits more than `tsc` (a narrowing it missed),
//! less (a narrowing `tsc` does not make, which is a wrong answer waiting for a
//! value to arrive), or a different set.
//!
//! With no argument the corpus is every program under `tests/conformance/` and
//! `tests/types/`; otherwise each argument is a program's entry, checked
//! against the `tsconfig.json` nearest it. The list of every site is written
//! to `target/gate/tsdiff.txt`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use crate::ctx::{Ctx, TSC_FLAGS};
use crate::proc::{Capture, Stdin, command};

const TYPES_JS: &str = include_str!("types.mjs");

type Key = (PathBuf, u32, u32);

/// One program as this checker typed it: every site and how many errors it
/// reported, or why it did not load.
type Ours = (PathBuf, Result<(Vec<ferrits::infer::probe::Typed>, usize), String>);

struct Theirs {
    kinds: Option<BTreeSet<String>>,
    shown: String,
}

pub fn main(ctx: &Ctx, rest: &[String]) -> bool {
    let entries: Vec<PathBuf> = if rest.is_empty() {
        let mut v = Vec::new();
        for dir in ["tests/conformance", "tests/types"] {
            v.extend(crate::program::ts_files(&ctx.root.join(dir)));
        }
        v
    } else {
        rest.iter().map(|p| absolute(Path::new(p))).collect()
    };
    if entries.is_empty() {
        crate::fatal("no programs to compare");
    }

    let theirs = tsc_side(ctx, &entries, rest.is_empty());
    let ours = our_side(&entries);

    let mut agree = 0usize;
    let mut untyped = 0usize;
    let mut opaque = 0usize;
    let mut skipped = 0usize;
    let mut by: BTreeMap<&'static str, Vec<(Key, String, String)>> = BTreeMap::new();
    let mut errors = 0usize;
    let mut missing = Vec::new();
    let mut failed = Vec::new();
    for (entry, result) in &ours {
        match result {
            Err(e) => failed.push(format!("{}: {e}", entry.display())),
            Ok((sites, n)) => {
                errors += n;
                for s in sites {
                    let key = (s.path.clone(), s.start, s.end);
                    let Some(t) = theirs.get(&key) else { continue };
                    let Some(tk) = &t.kinds else {
                        skipped += 1;
                        continue;
                    };
                    if tk.contains("param") || tk.contains("any") {
                        skipped += 1;
                        continue;
                    }
                    let Some(ok) = &s.kinds else {
                        if tk.len() == 1 && tk.contains("object") {
                            opaque += 1;
                            continue;
                        }
                        untyped += 1;
                        missing.push((key, s.shown.clone(), t.shown.clone()));
                        continue;
                    };
                    let ok: BTreeSet<String> = ok.iter().map(|k| (*k).to_string()).collect();
                    let class = if &ok == tk {
                        agree += 1;
                        continue;
                    } else if ok.is_superset(tk) {
                        "wider"
                    } else if ok.is_subset(tk) {
                        "narrower"
                    } else {
                        "different"
                    };
                    by.entry(class).or_default().push((key, s.shown.clone(), t.shown.clone()));
                }
            }
        }
    }

    let compared = agree + by.values().map(Vec::len).sum::<usize>();
    let mut report = String::new();
    let line = |s: &mut String, l: String| {
        println!("{l}");
        s.push_str(&l);
        s.push('\n');
    };
    line(&mut report, format!("{} programs, {errors} errors reported by this checker", entries.len()));
    line(&mut report, format!("{compared} sites compared, {agree} agree ({:.1}%)", pct(agree, compared)));
    for (class, v) in &by {
        line(&mut report, format!("  {class:<10} {:>6}", v.len()));
    }
    line(&mut report, format!("  {:<10} {untyped:>6}  typed by tsc and not here", "untyped"));
    line(&mut report, format!("  {:<10} {opaque:>6}  an object tsc types and this checker resolves rather than holds", "opaque"));
    line(&mut report, format!("  {:<10} {skipped:>6}  tsc answers a type parameter, `any` or nothing", "skipped"));
    for f in &failed {
        line(&mut report, format!("did not load: {f}"));
    }
    for (class, v) in &by {
        let mut pairs: HashMap<(&str, &str), usize> = HashMap::new();
        for (_, mine, theirs) in v {
            *pairs.entry((mine.as_str(), theirs.as_str())).or_default() += 1;
        }
        let mut pairs: Vec<_> = pairs.into_iter().collect();
        pairs.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
        line(&mut report, format!("\n{class}: the commonest, here against tsc"));
        for ((mine, theirs), n) in pairs.iter().take(12) {
            line(&mut report, format!("  {n:>5}  {}  vs  {}", clip(mine), clip(theirs)));
        }
    }
    report.push_str("\nevery site\n");
    for (class, v) in &by {
        for ((path, start, _), mine, theirs) in v {
            let at = position(path, *start);
            let _ = writeln!(report, "{class}\t{}:{at}\t{mine}\t{theirs}", ctx.rel(path));
        }
    }
    for ((path, start, _), _, theirs) in &missing {
        let at = position(path, *start);
        let _ = writeln!(report, "untyped\t{}:{at}\t\t{theirs}", ctx.rel(path));
    }
    let out = ctx.root.join("target/gate/tsdiff.txt");
    if let Some(dir) = out.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&out, report) {
        crate::fatal(&format!("writing {}: {e}", out.display()));
    }
    println!("\nevery site: {}", ctx.rel(&out));
    failed.is_empty()
}

fn pct(n: usize, of: usize) -> f64 {
    if of == 0 { 0.0 } else { n as f64 * 100.0 / of as f64 }
}

fn clip(s: &str) -> String {
    let s = s.replace('\n', " ");
    if s.chars().count() > 70 { format!("{}...", s.chars().take(67).collect::<String>()) } else { s }
}

/// `line:column`, both from one, the column in UTF-16 units as `tsc` counts.
fn position(path: &Path, utf16: u32) -> String {
    let Ok(text) = std::fs::read_to_string(path) else { return utf16.to_string() };
    let (mut line, mut col, mut n) = (1, 1, 0u32);
    for c in text.chars() {
        if n >= utf16 {
            break;
        }
        n += c.len_utf16() as u32;
        if c == '\n' {
            line += 1;
            col = 1;
        } else {
            col += c.len_utf16();
        }
    }
    format!("{line}:{col}")
}

fn absolute(p: &Path) -> PathBuf {
    let p = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    std::fs::canonicalize(&p).unwrap_or(p)
}

/// Every program typed by this checker, a thread per core.
fn our_side(entries: &[PathBuf]) -> Vec<Ours> {
    let next = Mutex::new(entries.iter());
    let out = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| {
                loop {
                    let Some(entry) = next.lock().unwrap_or_else(std::sync::PoisonError::into_inner).next() else { break };
                    let entry = entry.clone();
                    let got = std::thread::Builder::new()
                        .stack_size(256 << 20)
                        .spawn({
                            let entry = entry.clone();
                            move || ferrits::infer::probe::program(&entry)
                        })
                        .map_err(|e| e.to_string())
                        .and_then(|h| h.join().map_err(|_| "the checker panicked".to_string()))
                        .and_then(|r| r);
                    out.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((entry, got));
                }
            });
        }
    });
    let mut v = out.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// What `tsc` says, through its API, for every file of every program.
///
/// The fixtures are one project with every file a module, which is what each
/// is when `tsc` checks it alone. A program named on the command line is
/// checked under its own `tsconfig.json`, or under the gate's flags where it
/// has none.
fn tsc_side(ctx: &Ctx, entries: &[PathBuf], fixtures: bool) -> HashMap<Key, Theirs> {
    let tsc = ctx.require_tsc();
    let pkg = tsc_package(&tsc.path);
    let dir = ctx.scratch.dir("tsdiff");
    let script = dir.join("types.mjs");
    write(&script, TYPES_JS);

    let mut projects: Vec<PathBuf> = Vec::new();
    if fixtures {
        projects.push(generated(ctx, &dir.join("tsconfig.json"), entries));
    } else {
        for (i, e) in entries.iter().enumerate() {
            match nearest_tsconfig(e) {
                Some(p) => projects.push(p),
                None => projects.push(generated(ctx, &dir.join(format!("tsconfig.{i}.json")), std::slice::from_ref(e))),
            }
        }
        projects.sort();
        projects.dedup();
    }

    let mut out = HashMap::new();
    for project in projects {
        let mut cmd = command(&ctx.node.tool.path);
        cmd.current_dir(&ctx.root).arg(&script).arg(&pkg).arg(&project);
        let o = ctx.run_for(&mut cmd, Stdin::Null, Capture::Split, std::time::Duration::from_secs(1200));
        if !o.ok() {
            crate::fatal(&format!("tsc's API over {}:\n{}", project.display(), String::from_utf8_lossy(&o.stderr)));
        }
        for l in String::from_utf8_lossy(&o.stdout).lines() {
            let Ok(v) = serde_json::from_str::<serde_json::Value>(l) else { continue };
            let path = absolute(Path::new(v["f"].as_str().unwrap_or_default()));
            let key = (path, v["s"].as_u64().unwrap_or(0) as u32, v["e"].as_u64().unwrap_or(0) as u32);
            let kinds = v["k"].as_array().map(|a| a.iter().filter_map(|k| k.as_str().map(str::to_string)).collect());
            out.insert(key, Theirs { kinds, shown: v["t"].as_str().unwrap_or_default().to_string() });
        }
    }
    out
}

/// The `typescript` package the gate's `tsc` belongs to, whose API is what
/// `types.mjs` drives.
fn tsc_package(tsc: &Path) -> PathBuf {
    let mut dir = std::fs::canonicalize(tsc).unwrap_or_else(|_| tsc.to_path_buf());
    while dir.pop() {
        let pkg = dir.join("node_modules/typescript");
        if pkg.join("dist/api/sync/api.js").is_file() {
            return pkg;
        }
        if dir.join("dist/api/sync/api.js").is_file() && dir.ends_with("typescript") {
            return dir;
        }
    }
    crate::fatal(&format!("no `typescript` package with its API beside {}", tsc.display()))
}

fn nearest_tsconfig(entry: &Path) -> Option<PathBuf> {
    let mut dir = entry.parent()?.to_path_buf();
    loop {
        let p = dir.join("tsconfig.json");
        if p.is_file() {
            return Some(p);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// A `tsconfig.json` saying what `TSC_FLAGS` says, over the given files.
fn generated(ctx: &Ctx, path: &Path, files: &[PathBuf]) -> PathBuf {
    let mut opts = serde_json::Map::new();
    let mut it = TSC_FLAGS.iter();
    while let Some(flag) = it.next() {
        let Some(name) = flag.strip_prefix("--") else { continue };
        if name == "noEmit" || !matches!(name, "target" | "lib" | "module" | "moduleResolution" | "types") {
            opts.insert(name.to_string(), serde_json::Value::Bool(true));
            continue;
        }
        let value = it.next().map(|v| v.to_string()).unwrap_or_default();
        let v = if matches!(name, "lib" | "types") {
            serde_json::Value::Array(value.split(',').map(|s| serde_json::Value::String(s.to_string())).collect())
        } else {
            serde_json::Value::String(value)
        };
        opts.insert(name.to_string(), v);
    }
    opts.insert("moduleDetection".into(), "force".into());
    opts.insert("typeRoots".into(), serde_json::json!([ctx.root.join("node_modules/@types")]));
    let config = serde_json::json!({
        "compilerOptions": opts,
        "files": files,
    });
    write(path, &serde_json::to_string_pretty(&config).unwrap_or_default());
    path.to_path_buf()
}

fn write(path: &Path, text: &str) {
    if let Err(e) = std::fs::write(path, text) {
        crate::fatal(&format!("writing {}: {e}", path.display()));
    }
}
