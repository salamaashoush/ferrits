//! Every example clean under `tsc --strict --noUncheckedIndexedAccess`.
//!
//! Accepting a program tsc rejects, or rejecting one it accepts, is a bug in
//! this compiler. A file may name the diagnostics it knowingly diverges on
//! and each must still fire. Its own group rather than a half of the
//! conformance one, because tsc's answer is cached on the source and this
//! whole group is then free until a file changes.

use crate::ctx::Ctx;
use crate::oracle;
use crate::program::Program;
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "tsc";

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let mut out = Vec::new();
    for p in super::conformance::programs(ctx) {
        if p.header.not_in_conformance.is_some() {
            continue;
        }
        let name = p.name.clone();
        if p.reference.is_some() {
            let name = ctx.rel(p.engine_file());
            let q = p.clone();
            out.push(Check::new(GROUP, name, move |ctx| verdict(ctx, &q, true)));
        }
        out.push(Check::new(GROUP, name, move |ctx| verdict(ctx, &p, false)));
    }
    out
}

fn verdict(ctx: &Ctx, p: &Program, reference: bool) -> Outcome {
    let tsc = ctx.require_tsc();
    let file = if reference { p.engine_file().to_path_buf() } else { p.path.clone() };
    // The reference's own directives, not the extension's: it is a separate
    // file and declares its own divergences.
    let owned;
    let program = if reference {
        owned = Program::load(&ctx.root, &file);
        &owned
    } else {
        p
    };
    match oracle::tsc_verdict(ctx, tsc, program, &file) {
        Ok(()) => Outcome::Pass(String::new()),
        Err(e) => Outcome::Fail(e),
    }
}
