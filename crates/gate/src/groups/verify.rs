//! Every benchmark byte-identical to node, timing line aside.
//!
//! A benchmark that got faster by doing less work is reported rather than
//! congratulated: the lines after the first, which is the timing, must be
//! node's. The vendored suite is written for TypeScript's default index
//! typing, so it is compiled in that mode.

use crate::build::{self, RunSpec, diff_head};
use crate::ctx::Ctx;
use crate::oracle;
use crate::program::{Program, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "verify";

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    ts_files(&ctx.root.join("benchmarks/suite"))
        .into_iter()
        .chain(ts_files(&ctx.root.join("benchmarks/core")))
        .map(|path| {
            let p = Program::load(&ctx.root, &path);
            Check::new(GROUP, p.stem(), move |ctx| identical(ctx, &p))
        })
        .collect()
}

fn identical(ctx: &Ctx, p: &Program) -> Outcome {
    let art = match build::build(ctx, p, &["--unchecked-index"]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 1))),
    };
    let mine = build::run(ctx, p, &art, &RunSpec { timeout: ctx.timeout, ..RunSpec::default() });
    if mine.timed_out {
        return Outcome::Fail(format!("timed out after {}s", ctx.timeout.as_secs()));
    }
    let theirs = oracle::node(ctx, p, &p.path, None, &[]);
    if !mine.ok() || !theirs.ok() {
        return Outcome::Fail(format!("benchmark exited {}, node exited {}", mine.shell_status(), theirs.shell_status()));
    }
    let a = super::conformance::after_first_line(&mine.stdout);
    let b = super::conformance::after_first_line(&theirs.stdout);
    if a != b {
        return Outcome::Fail(format!("output differs from node\n{}", diff_head(a, b, 4)));
    }
    Outcome::Pass(String::new())
}
