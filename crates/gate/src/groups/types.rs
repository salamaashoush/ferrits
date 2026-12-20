//! The type system measured against tsc, one small program per construct.
//!
//! Every probe must be clean under `tsc --strict`, so a failure is always
//! this compiler's. A probe this compiler does not build yet says so in a
//! `ferrits-refuses:` line, which pins the refusal to its message and fails
//! in both directions: one that stops firing is a line to delete, one that
//! starts firing is a regression. A `tsc-rejects:` probe is the mirror: a
//! program tsc refuses that this compiler has to refuse too, which is the
//! direction that matters for soundness.
//!
//! A probe that builds has to run and print what the engines print. bun runs
//! all of TypeScript, so it must always answer; node strips types and
//! refuses a construct that emits code of its own, which it says by name,
//! and only that refusal skips it.

use crate::build::{self, RunSpec, diff_head};
use crate::ctx::Ctx;
use crate::oracle;
use crate::program::{Program, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "types";

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    ts_files(&ctx.root.join("tests/types"))
        .into_iter()
        .map(|path| {
            let p = Program::load(&ctx.root, &path);
            Check::new(GROUP, p.stem(), move |ctx| probe(ctx, &p))
        })
        .collect()
}

fn first_error(text: &str) -> String {
    text.lines()
        .find_map(|l| l.split_once("error: ").map(|(_, m)| m))
        .unwrap_or("")
        .chars()
        .take(80)
        .collect()
}

fn probe(ctx: &Ctx, p: &Program) -> Outcome {
    if let Some((line, name)) = &p.header.unknown {
        return Outcome::Fail(format!("line {line}: `{name}:` is not a directive this gate knows"));
    }
    let tsc = ctx.require_tsc();
    let tsc_out = oracle::tsc_lines(ctx, tsc, p, &p.path);
    let want = p.header.ferrits_refuses.as_deref();

    if let Some(code) = &p.header.tsc_rejects {
        if !tsc_out.iter().any(|l| l.contains(code.as_str())) {
            return Outcome::Fail(format!("declares tsc-rejects {code} but tsc does not report it"));
        }
        let got = build::check(ctx, p);
        if got.ok() {
            return Outcome::Fail("tsc rejects it and this compiler accepts it".into());
        }
        if let Some(want) = want
            && !got.stdout_str().contains(want)
        {
            return Outcome::Fail(format!("refused for a different reason than it declares\nwants: {want}\ngot:   {}", first_error(&got.stdout_str())));
        }
        return Outcome::Pass("refused with tsc".into());
    }

    if !tsc_out.is_empty() {
        return Outcome::Fail(format!("tsc rejects the probe itself\n{}", tsc_out.iter().take(2).cloned().collect::<Vec<_>>().join("\n")));
    }

    let got = build::check(ctx, p);
    if let Some(want) = want {
        if got.ok() {
            return Outcome::Fail("declares a refusal that no longer fires\ndelete the `ferrits-refuses` line: this one builds now".into());
        }
        if !got.stdout_str().contains(want) {
            return Outcome::Fail(format!("refused for a different reason than it declares\nwants: {want}\ngot:   {}", first_error(&got.stdout_str())));
        }
        return Outcome::Pass("refused by name".into());
    }
    if !got.ok() {
        return Outcome::Fail(format!("tsc accepts it and this compiler does not\n{}", first_error(&got.stdout_str())));
    }

    // Accepted, so it has to run and answer what the engines answer.
    let art = match build::build(ctx, p, &[]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("checks but does not build\n{}", build::head(&e, 2))),
    };
    let mine = build::run(ctx, p, &art, &RunSpec { timeout: ctx.timeout, ..RunSpec::default() });
    if mine.timed_out {
        return Outcome::Fail(format!("timed out after {}s", ctx.timeout.as_secs()));
    }
    let mut problems = Vec::new();
    match oracle::bun(ctx, p, &p.path, None, &[]) {
        None => problems.push("no bun on PATH, and bun is the engine that runs every probe".to_string()),
        Some(theirs) => {
            if !theirs.ok() && mine.ok() {
                problems.push(format!("bun does not run the probe itself\n{}", build::head(&theirs.stdout_str(), 2)));
            } else if mine.stdout != theirs.stdout {
                problems.push(format!("diverges from bun\n{}", diff_head(&mine.stdout, &theirs.stdout, 6)));
            } else if mine.shell_status() != theirs.shell_status() {
                problems.push(format!("exit {} where bun exits {}", mine.shell_status(), theirs.shell_status()));
            }
        }
    }
    let theirs = oracle::node(ctx, p, &p.path, None, &[]);
    let refused = theirs.stdout_str().contains("ERR_UNSUPPORTED_TYPESCRIPT_SYNTAX")
        || theirs.stdout_str().contains("ERR_INVALID_TYPESCRIPT_SYNTAX");
    let mut note = "built and matches bun and node".to_string();
    if refused {
        note = "built and matches bun; node strips types and cannot run it".to_string();
    } else if mine.stdout != theirs.stdout {
        problems.push(format!("diverges from node\n{}", diff_head(&mine.stdout, &theirs.stdout, 6)));
    } else if mine.shell_status() != theirs.shell_status() {
        problems.push(format!("exit {} where node exits {}", mine.shell_status(), theirs.shell_status()));
    }
    if problems.is_empty() { Outcome::Pass(note) } else { Outcome::Fail(problems.join("\n")) }
}
