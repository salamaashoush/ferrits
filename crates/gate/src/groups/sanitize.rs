//! Every example under the address and undefined-behaviour sanitisers, and
//! every threaded one under the thread sanitiser.
//!
//! Both are `-O1` builds whatever the profile: `--release` with a sanitiser
//! links the whole runtime through LTO on every program, 42 seconds each
//! against 0.4, and finds nothing the `-O1` build does not.

use crate::build::{self, RunSpec};
use crate::ctx::Ctx;
use crate::program::{Program, main_files, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "sanitize";
pub const TSAN: &str = "tsan";

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let tests = ctx.root.join("tests");
    let mut files = ts_files(&ctx.root.join("examples"));
    for sub in ["conformance", "extensions", "timing"] {
        files.extend(ts_files(&tests.join(sub)));
    }
    files.extend(main_files(&tests.join("modules")));
    files.extend(main_files(&tests.join("wasm")));
    files
        .into_iter()
        .map(|path| {
            let p = Program::load(&ctx.root, &path);
            Check::new(GROUP, p.name.clone(), move |ctx| clean(ctx, &p))
        })
        .collect()
}

fn clean(ctx: &Ctx, p: &Program) -> Outcome {
    // A file this compiler declines on purpose; the engines run it.
    if p.header.engines_only.is_some() {
        return Outcome::Skip("engines-only".into());
    }
    let art = match build::build(ctx, p, &["--sanitize"]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 3))),
    };
    // The arguments the file's header names, beside the file, as conformance
    // hands them: without them a program that reads one takes its error path,
    // which is not the run the header promises exits as it says.
    let beside = p.path.parent().unwrap_or(&ctx.root);
    let args: Vec<String> = p.header.args.iter().map(|a| beside.join(a).display().to_string()).collect();
    let out = build::run(ctx, p, &art, &RunSpec { args: &args, stdin: p.header.stdin.as_deref(), timeout: ctx.timeout * 3, ..RunSpec::default() });
    if out.timed_out {
        return Outcome::Fail(format!("timed out after {}s", (ctx.timeout * 3).as_secs()));
    }
    let text = out.stdout_str();
    let report: Vec<&str> = text.lines().filter(|l| l.contains("runtime error") || l.contains("ERROR: ") || l.contains("SUMMARY")).take(4).collect();
    // A program whose observable is a non-zero exit says so at the top of
    // the file. What is being looked for is a sanitiser report, which is on
    // stderr either way; the status is only how ordinary programs say they
    // were fine.
    let want = p.header.exits.unwrap_or(0);
    if out.shell_status() != want {
        return Outcome::Fail(format!("exit {}, expected {want}\n{}", out.shell_status(), report.join("\n")));
    }
    if text.contains("runtime error") || text.contains("ERROR: AddressSanitizer") {
        return Outcome::Fail(report.join("\n"));
    }
    Outcome::Pass(String::new())
}

/// Every example that starts a thread, found by what it imports rather than
/// by a list, so one added later is covered without anyone remembering.
/// There are no suppressions and there should not be: a report here is a
/// bug.
pub fn tsan_checks(ctx: &Ctx) -> Vec<Check> {
    threaded_programs(ctx)
        .into_iter()
        .map(|path| {
            let p = Program::load(&ctx.root, &path);
            Check::new(TSAN, p.name.clone(), move |ctx| no_races(ctx, &p))
        })
        .collect()
}

/// Every program that starts a thread, which is this group's corpus and
/// the `wasm` group's for the threaded triple: one naming a thread surface,
/// or one hosting a module that imports `wasi.thread-spawn`, whose threads
/// are the host's too.
pub fn threaded_programs(ctx: &Ctx) -> Vec<std::path::PathBuf> {
    let mut all = Vec::new();
    crate::program::ts_files_recursive(&ctx.root.join("examples"), &mut all);
    crate::program::ts_files_recursive(&ctx.root.join("tests"), &mut all);
    all.into_iter()
        .filter(|p| {
            let name = p.to_string_lossy();
            if name.ends_with(".reference.ts") {
                return false;
            }
            // A worker's own file and a module a main file imports are
            // compiled as part of it rather than run on their own.
            let base = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let under_program_dir = p.parent().and_then(|d| d.parent()).is_some_and(|gp| {
                gp.file_name().is_some_and(|n| n == "modules" || n == "wasm")
            });
            if under_program_dir && base != "main.ts" {
                return false;
            }
            if p.parent().is_some_and(|d| d.file_name().is_some_and(|n| n == "workers")) {
                return false;
            }
            if base == "work.ts" || base == "echo.ts" {
                return false;
            }
            // `serve({ workers })` answers on threads of its own.
            std::fs::read_to_string(p).is_ok_and(|s| {
                s.contains("node:worker_threads")
                    || s.contains("ferrits:parallel")
                    || (s.contains("serve(") && s.contains("workers:"))
            })
                || (under_program_dir && hosts_threaded_module(p))
        })
        .collect()
}

/// Whether a module beside the program imports `wasi.thread-spawn`, read
/// off the bytes: an import's name is written out in the binary as it is.
fn hosts_threaded_module(main: &std::path::Path) -> bool {
    let Some(dir) = main.parent() else { return false };
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().any(|e| {
        let path = e.path();
        path.extension().is_some_and(|x| x == "wasm")
            && std::fs::read(&path).is_ok_and(|b| b.windows(12).any(|w| w == b"thread-spawn"))
    })
}

fn no_races(ctx: &Ctx, p: &Program) -> Outcome {
    let art = match build::build(ctx, p, &["--tsan"]) {
        // A program that names a thread surface and is refused by this
        // compiler is the conformance group's business.
        Ok(a) => a,
        Err(_) => return Outcome::Skip("refused by the compiler; conformance holds it".into()),
    };
    let args = vec!["20".to_string()];
    let out = build::run(ctx, p, &art, &RunSpec { args: &args, timeout: ctx.timeout * 3, ..RunSpec::default() });
    let text = out.stdout_str();
    let n = text.matches("WARNING: ThreadSanitizer").count();
    if n == 0 {
        return Outcome::Pass(String::new());
    }
    let detail: Vec<&str> = text.lines().skip_while(|l| !l.contains("WARNING: ThreadSanitizer")).take(8).collect();
    Outcome::Fail(format!("{n} data race(s)\n{}", detail.join("\n")))
}
