//! `--stats` prints what the program still holds at exit. A leak shows up
//! as a `live=` that grows with the turn count and moves no answer at all,
//! so each of these runs at two sizes and the two have to agree. Every file
//! here was written after a leak it now pins.

use crate::build::{self, RunSpec};
use crate::ctx::Ctx;
use crate::program::{Program, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "leaks";

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    ts_files(&ctx.root.join("tests/leaks"))
        .into_iter()
        .map(|path| {
            let p = Program::load(&ctx.root, &path);
            Check::new(GROUP, p.name.clone(), move |ctx| flat(ctx, &p))
        })
        .collect()
}

/// `live=N` anywhere in the output rather than on its first line. What can
/// get above it is the program saying why it stopped early, and a machine
/// that has been benchmarking says `connect EADDRNOTAVAIL` there.
fn live_of(out: &[u8]) -> Option<u64> {
    let text = String::from_utf8_lossy(out);
    let pos = text.find("live=")?;
    let digits: String = text[pos + 5..].chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

fn flat(ctx: &Ctx, p: &Program) -> Outcome {
    let art = match build::build(ctx, p, &["--stats"]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 3))),
    };
    let run_at = |turns: &str| {
        let args = vec![turns.to_string()];
        build::run(ctx, p, &art, &RunSpec { args: &args, stdin: p.header.stdin.as_deref(), timeout: ctx.timeout, ..RunSpec::default() })
    };
    let small = run_at("500");
    let large = run_at("1000");
    if small.timed_out || large.timed_out {
        return Outcome::Fail(format!("timed out after {}s", ctx.timeout.as_secs()));
    }
    match (live_of(&small.stdout), live_of(&large.stdout)) {
        (Some(a), Some(b)) if a == b => Outcome::Pass(format!("live={a}, flat in the turn count")),
        (Some(a), Some(b)) => Outcome::Fail(format!("live={a} at 500 turns and {b} at 1000, so it leaks")),
        _ => Outcome::Fail(format!("--stats printed no live=: {} / {}", small.first_line(), large.first_line())),
    }
}
