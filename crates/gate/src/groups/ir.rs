//! The IR must survive the LLVM verifier at every optimisation level.

use std::time::Duration;

use crate::build;
use crate::ctx::Ctx;
use crate::proc::{Capture, Stdin, command};
use crate::program::{Program, main_files, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "ir";

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let mut files = ts_files(&ctx.root.join("examples"));
    files.extend(main_files(&ctx.root.join("tests/modules")));
    files
        .into_iter()
        .map(|path| {
            let p = Program::load(&ctx.root, &path);
            Check::new(GROUP, p.name.clone(), move |ctx| verifies(ctx, &p))
        })
        .collect()
}

fn verifies(ctx: &Ctx, p: &Program) -> Outcome {
    let Some(opt) = &ctx.opt else {
        return Outcome::Skip("llvm `opt` not found".into());
    };
    let ir = match build::emit(ctx, p, &[]) {
        Ok(ir) => ir,
        Err(e) => return Outcome::Fail(format!("emit: {}", build::head(&e, 3))),
    };
    let ll = ctx.scratch.path("m.ll");
    if let Err(e) = std::fs::write(&ll, ir) {
        return Outcome::Fail(format!("writing {}: {e}", ll.display()));
    }
    for level in ["-O0", "-O2", "-O3"] {
        let mut cmd = command(opt);
        cmd.arg(level).arg("-S").arg(&ll).arg("-o").arg("/dev/null");
        let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(300));
        if !out.ok() {
            let _ = std::fs::remove_file(&ll);
            return Outcome::Fail(format!("llvm verifier {level}\n{}", build::head(&out.stdout_str(), 3)));
        }
    }
    let _ = std::fs::remove_file(&ll);
    Outcome::Pass(String::new())
}
