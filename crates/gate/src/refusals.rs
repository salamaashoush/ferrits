//! What real programs are refused for, counted by the rule that refused them.
//!
//! A program this compiler declines says so line by line, and reading those
//! lines one program at a time is how a week goes into a tail: each fix
//! removes a line, the next line is another rule, and nothing says which rule
//! is in the way of the most programs. This asks every program named and
//! counts the answers by the line of the compiler that gave them, which is
//! the rule: `expected A, found B` is one however many types it is said
//! about. The rule refusing the most programs is the one worth a mechanism
//! rather than a case.
//!
//! What is counted is what the compiler says first: a program whose
//! declarations are refused is not read past them, because a body typed over
//! a declaration that was refused says more about the recovery than about
//! the program. Effect's programs are eleven lines of one rule that way and
//! six thousand lines of a hundred rules the other. `--through` reads on all
//! the same, for the program whose declarations are nearly clean and whose
//! bodies are the question.
//!
//! Each argument is a program's entry, checked by the compiler that was
//! built, one process each: a program the compiler dies on is a row of the
//! report, and one that makes it allocate without end takes itself down and
//! nothing else. Nothing is installed into a program on the way. Every
//! refusal is listed under its rule in `target/gate/refusals.txt`.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use crate::ctx::Ctx;
use crate::proc::{Capture, Stdin, command};

/// The address space one check may take, in kilobytes. Effect's programs
/// take nine gigabytes each today, which is a finding of its own and is why
/// this is not smaller; a program the compiler allocates without end on
/// stops here rather than at the machine's last page.
const LIMIT_KB: u64 = 16 << 20;
const PATIENCE: Duration = Duration::from_secs(300);

struct Refusal {
    path: String,
    line: usize,
    msg: String,
    /// `file:line` in this compiler, or nothing where the compiler did not
    /// say, which is one built before it could.
    origin: String,
}

/// One rule: every distinct line of every program it refused.
#[derive(Default)]
struct Rule {
    programs: BTreeSet<usize>,
    sites: BTreeMap<(String, usize), String>,
}

pub fn main(ctx: &Ctx, rest: &[String]) -> bool {
    let through = rest.iter().any(|a| a == "--through");
    if let Some(other) = rest.iter().find(|a| a.starts_with('-') && *a != "--through") {
        crate::fatal(&format!("`gate refusals` has no option {other}; `--through` is the one it has"));
    }
    let entries: Vec<PathBuf> = rest.iter().filter(|a| !a.starts_with('-')).map(|p| absolute(Path::new(p))).collect();
    if entries.is_empty() {
        crate::fatal("`gate refusals` needs a program's entry file, or several");
    }
    let answers = ask(ctx, &entries, through);

    let mut rules: BTreeMap<String, Rule> = BTreeMap::new();
    let mut report = String::new();
    let line = |s: &mut String, l: String| {
        println!("{l}");
        s.push_str(&l);
        s.push('\n');
    };
    let (mut clean, mut broke) = (0usize, Vec::new());
    let mut refused = BTreeSet::new();
    for (i, (entry, answer)) in answers.iter().enumerate() {
        let refusals = match answer {
            Ok(r) => r,
            Err(why) => {
                broke.push(format!("{}: {why}", ctx.rel(entry)));
                continue;
            }
        };
        let mut lines = BTreeSet::new();
        let mut stages = BTreeSet::new();
        for r in refusals {
            let rule = rules.entry(r.origin.clone()).or_default();
            rule.programs.insert(i);
            rule.sites.entry((r.path.clone(), r.line)).or_insert_with(|| r.msg.clone());
            lines.insert((r.path.clone(), r.line));
            stages.insert(stage(&r.origin));
        }
        refused.extend(lines.iter().cloned());
        if lines.is_empty() {
            clean += 1;
            line(&mut report, format!("{:>6}  {}", "ok", ctx.rel(entry)));
        } else {
            let stages: Vec<&str> = stages.into_iter().collect();
            line(&mut report, format!("{:>6}  {}  ({})", lines.len(), ctx.rel(entry), stages.join(", ")));
        }
    }
    for b in &broke {
        line(&mut report, format!("{:>6}  {b}", "broke"));
    }

    let mut ranked: Vec<(&String, &Rule)> = rules.iter().collect();
    ranked.sort_by(|a, b| {
        (b.1.programs.len(), b.1.sites.len()).cmp(&(a.1.programs.len(), a.1.sites.len())).then(a.0.cmp(b.0))
    });
    line(
        &mut report,
        format!("\n{} programs, {clean} compile; {} lines refused by {} rules", entries.len(), refused.len(), ranked.len()),
    );
    line(&mut report, "\nprograms  lines  rule".to_string());
    for (origin, rule) in &ranked {
        let said = rule.sites.values().next().map_or(String::new(), |m| clip(m));
        line(&mut report, format!("{:>8}  {:>5}  {origin}  {said}", rule.programs.len(), rule.sites.len()));
    }

    report.push_str("\nevery line, under the rule that refused it\n");
    for (origin, rule) in &ranked {
        let _ = writeln!(report, "\n{origin}");
        for ((path, n), msg) in &rule.sites {
            let _ = writeln!(report, "  {path}:{n}: {msg}");
        }
    }
    let out = ctx.root.join("target/gate/refusals.txt");
    if let Some(dir) = out.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&out, report) {
        crate::fatal(&format!("writing {}: {e}", out.display()));
    }
    println!("\nevery line: {}", ctx.rel(&out));
    broke.is_empty()
}

/// Which stage refused, read off where in the compiler the refusal was raised.
fn stage(origin: &str) -> &'static str {
    if origin.contains("/build/") {
        "build"
    } else if origin.contains("/infer/") {
        "infer"
    } else if origin.contains("loader.rs") {
        "load"
    } else {
        "driver"
    }
}

fn clip(s: &str) -> String {
    if s.chars().count() > 96 { format!("{}...", s.chars().take(93).collect::<String>()) } else { s.to_string() }
}

fn absolute(p: &Path) -> PathBuf {
    let p = if p.is_absolute() { p.to_path_buf() } else { std::env::current_dir().unwrap_or_default().join(p) };
    std::fs::canonicalize(&p).unwrap_or(p)
}

type Answer = (PathBuf, Result<Vec<Refusal>, String>);

/// How many checks run at once: as many as fit in the memory that is free
/// were every one of them to take all it is allowed. A thread per core, with
/// the compiler in this process, took the machine down.
fn at_once(ctx: &Ctx) -> usize {
    let free_kb = std::fs::read_to_string("/proc/meminfo").ok().and_then(|s| {
        let line = s.lines().find_map(|l| l.strip_prefix("MemAvailable:"))?;
        line.trim().trim_end_matches("kB").trim().parse::<u64>().ok()
    });
    free_kb.map_or(2, |kb| (kb / LIMIT_KB) as usize).clamp(1, ctx.jobs.max(1))
}

fn ask(ctx: &Ctx, entries: &[PathBuf], through: bool) -> Vec<Answer> {
    let next = Mutex::new(entries.iter());
    let out = Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..at_once(ctx) {
            s.spawn(|| {
                loop {
                    let Some(entry) = next.lock().unwrap_or_else(std::sync::PoisonError::into_inner).next() else { break };
                    let got = check(ctx, entry, through);
                    out.lock().unwrap_or_else(std::sync::PoisonError::into_inner).push((entry.clone(), got));
                }
            });
        }
    });
    let mut v = out.into_inner().unwrap_or_else(std::sync::PoisonError::into_inner);
    v.sort_by(|a, b| a.0.cmp(&b.0));
    v
}

/// One program checked, with no cap on the errors and each error followed by
/// the line that raised it.
fn check(ctx: &Ctx, entry: &Path, through: bool) -> Result<Vec<Refusal>, String> {
    let mut cmd = command("sh");
    cmd.arg("-c")
        .arg(format!("ulimit -c 0; ulimit -v {LIMIT_KB}; exec \"$@\""))
        .arg("sh")
        .arg(&ctx.ferrits)
        .arg("check")
        .arg(entry)
        .current_dir(entry.parent().unwrap_or(&ctx.root))
        .env("FERRITS_MAX_ERRORS", "1000000")
        .env("FERRITS_TRACK_DIAGNOSTICS", "1")
        .env("FERRITS_NO_INSTALL", "1")
        .env_remove("FERRITS_NO_CHECKPOINT");
    if through {
        cmd.env("FERRITS_NO_CHECKPOINT", "1");
    }
    let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, PATIENCE);
    if out.timed_out {
        return Err(format!("no answer in {}s", PATIENCE.as_secs()));
    }
    let text = out.stdout_str();
    let refusals = parse(&text, entry);
    if !refusals.is_empty() || out.ok() {
        return Ok(refusals);
    }
    if text.contains("memory allocation of") {
        return Err(format!("wanted more than the {} GB a check is allowed", LIMIT_KB >> 20));
    }
    let said = text.lines().find(|l| l.contains("panicked at")).or_else(|| text.lines().next_back()).unwrap_or("").trim();
    Err(match out.signal {
        Some(s) => format!("killed by signal {s}: {said}"),
        None => format!("exit {} with no refusal: {said}", out.shell_status()),
    })
}

/// The refusals in what a check printed: `path:line:col: error: message`,
/// the source line under it, and under that where the compiler raised it.
fn parse(text: &str, entry: &Path) -> Vec<Refusal> {
    let dir = entry.parent().unwrap_or(Path::new(""));
    let mut out: Vec<Refusal> = Vec::new();
    for l in text.lines() {
        if let Some(at) = l.strip_prefix("  raised at ") {
            if let Some(last) = out.last_mut()
                && last.origin.is_empty()
            {
                last.origin = at.trim().to_string();
            }
            continue;
        }
        let Some((at, msg)) = l.split_once(": error: ") else { continue };
        let mut parts = at.rsplitn(3, ':');
        let (Some(_col), Some(line), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let Ok(line) = line.parse() else { continue };
        let path = dir.join(path);
        out.push(Refusal { path: path.to_string_lossy().into_owned(), line, msg: msg.to_string(), origin: String::new() });
    }
    for r in &mut out {
        if r.origin.is_empty() {
            r.origin = "(a compiler that does not say)".to_string();
        }
    }
    out
}
