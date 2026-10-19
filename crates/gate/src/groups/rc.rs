//! Every program compiled twice, once with `--rc-check`, which poisons a
//! block before it returns to the free list and traps on a count that has
//! gone wrong. The two must agree and neither may trap: emitting dup and
//! drop from the compiler is the part most likely to be wrong, and without
//! this a mistake is a plausible answer several seconds later rather than
//! an abort at the mistake.

use crate::build::{self, RunSpec, diff_head};
use crate::ctx::Ctx;
use crate::program::{Program, main_files, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "rc";

/// What each program is built with and handed, beyond the profile's flags.
struct Shape {
    flags: &'static [&'static str],
    args: Vec<String>,
    /// A benchmark prints its own elapsed milliseconds on the first line,
    /// which differs between any two runs.
    drop_first_line: bool,
}

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let ex = ctx.root.join("examples");
    let tests = ctx.root.join("tests");
    let mut files: Vec<(std::path::PathBuf, Shape)> = Vec::new();
    let plain = |p: std::path::PathBuf| (p, Shape { flags: &[], args: Vec::new(), drop_first_line: false });
    files.extend(ts_files(&ex).into_iter().map(plain));
    files.extend(ts_files(&tests.join("conformance")).into_iter().map(plain));
    // An app that needs arguments is exercised by `benchmarks/cli.sh`; here
    // it is handed a file to read, the same one under both builds.
    for p in ts_files(&ex.join("cli")) {
        let arg = ctx.root.join("justfile");
        files.push((p, Shape { flags: &[], args: vec![arg.to_string_lossy().into_owned()], drop_first_line: false }));
    }
    files.extend(ts_files(&tests.join("timing")).into_iter().map(|p| (p, Shape { flags: &[], args: Vec::new(), drop_first_line: true })));
    files.extend(ts_files(&tests.join("divergent")).into_iter().map(plain));
    // The leak programs default to tens of thousands of turns because that
    // is what makes a leak visible in `--stats`. A counting mistake shows on
    // the first turn, so this runs them short.
    // A program that names its own turns runs at the smaller, where that is
    // fewer.
    files.extend(ts_files(&tests.join("leaks")).into_iter().map(|p| {
        let turns = Program::load(&ctx.root, &p).header.turns.map_or(200, |(small, _)| small.min(200));
        (p, Shape { flags: &[], args: vec![turns.to_string()], drop_first_line: false })
    }));
    files.extend(ts_files(&tests.join("extensions")).into_iter().map(plain));
    files.extend(main_files(&tests.join("modules")).into_iter().map(plain));
    files.extend(main_files(&tests.join("wasm")).into_iter().map(plain));
    // The vendored benchmarks are written for TypeScript's default index
    // typing; everything under examples/ is written for
    // noUncheckedIndexedAccess.
    files.extend(
        ts_files(&ctx.root.join("benchmarks/suite"))
            .into_iter()
            .map(|p| (p, Shape { flags: &["--unchecked-index"], args: Vec::new(), drop_first_line: true })),
    );
    files
        .into_iter()
        .map(|(path, shape)| {
            let p = Program::load(&ctx.root, &path);
            Check::new(GROUP, p.name.clone(), move |ctx| agree(ctx, &p, &shape))
        })
        .collect()
}

fn agree(ctx: &Ctx, p: &Program, shape: &Shape) -> Outcome {
    // A file this compiler declines on purpose: there is nothing of ours in
    // it to count.
    if p.header.engines_only.is_some() {
        return Outcome::Skip("engines-only".into());
    }
    let plain = match build::build(ctx, p, shape.flags) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 1))),
    };
    let mut checked_flags: Vec<&str> = shape.flags.to_vec();
    checked_flags.push("--rc-check");
    let checked = match build::build(ctx, p, &checked_flags) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile --rc-check: {}", build::head(&e, 1))),
    };
    let spec = RunSpec { args: &shape.args, stdin: p.header.stdin.as_deref(), timeout: ctx.timeout, ..RunSpec::default() };
    let a = build::run(ctx, p, &plain, &spec);
    let b = build::run(ctx, p, &checked, &spec);
    if a.timed_out || b.timed_out {
        return Outcome::Fail(format!("timed out after {}s", ctx.timeout.as_secs()));
    }
    // A crash in both builds agrees with itself, so the comparison alone
    // would pass it.
    if let Some(sig) = a.signal.or(b.signal) {
        return Outcome::Fail(format!("died with signal {sig}"));
    }
    if a.shell_status() != b.shell_status() {
        return Outcome::Fail(format!("exit {} unchecked, {} under --rc-check", a.shell_status(), b.shell_status()));
    }
    let (x, y) = if shape.drop_first_line {
        (super::conformance::after_first_line(&a.stdout), super::conformance::after_first_line(&b.stdout))
    } else {
        (&a.stdout[..], &b.stdout[..])
    };
    if x != y {
        return Outcome::Fail(format!("output differs under --rc-check\n{}", diff_head(x, y, 4)));
    }
    Outcome::Pass(String::new())
}
