//! Canvas 2D against a real device, through Skia on the WebGPU device.
//!
//! Three things a machine may not have, and each is a skip with its reason
//! rather than a failure: Dawn, the Skia shim built beside it, and a window
//! system to present to. `docs/design/canvas.md` has the two build commands.
//!
//! What runs, runs under `--rc-check`: a context, a canvas over a swapchain
//! texture and a kept path are three counted handles with a parent between
//! two of them, which is where a counting mistake hides.

use std::path::PathBuf;

use crate::build::{self, RunSpec};
use crate::ctx::Ctx;
use crate::program::{Program, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "canvas";

fn library(name: &str) -> Option<String> {
    std::env::var(name).ok().filter(|p| PathBuf::from(p).is_file())
}

fn presents() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some()
}

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    ts_files(&ctx.root.join("tests/canvas"))
        .into_iter()
        .map(|path| {
            let p = Program::load(&ctx.root, &path);
            Check::new(GROUP, p.name.clone(), move |ctx| fixture(ctx, &p))
        })
        .collect()
}

fn fixture(ctx: &Ctx, p: &Program) -> Outcome {
    let built = match build::build(ctx, p, &["--rc-check"]) {
        Ok(exe) => exe,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 2))),
    };
    let Some(dawn) = library("TSLLVM_DAWN_LIBRARY") else {
        return Outcome::Skip("no Dawn: set TSLLVM_DAWN_LIBRARY to libwebgpu_dawn.so".into());
    };
    let Some(skia) = library("TSLLVM_SKIA_LIBRARY") else {
        return Outcome::Skip("no Skia: set TSLLVM_SKIA_LIBRARY to libtsllvm_skia.so".into());
    };
    if !presents() {
        return Outcome::Skip("no display for a canvas to present to".into());
    }
    let env = vec![
        ("TSLLVM_DAWN_LIBRARY".to_string(), dawn),
        ("TSLLVM_SKIA_LIBRARY".to_string(), skia),
    ];
    let spec = RunSpec { env: &env, timeout: ctx.timeout, ..RunSpec::default() };
    let out = build::run(ctx, p, &built, &spec);
    if out.timed_out {
        return Outcome::Fail(format!("timed out after {}s", ctx.timeout.as_secs()));
    }
    if let Some(signal) = out.signal {
        return Outcome::Fail(format!("died with signal {signal}\n{}", build::head(&out.stdout_str(), 4)));
    }
    let text = out.stdout_str();
    // A machine with both libraries and no device says so rather than
    // failing, which is what the WebGPU fixtures beside these do.
    if !out.ok() && (text.contains("NotSupportedError") || text.contains("adapter")) {
        return Outcome::Skip(build::head(&text, 1));
    }
    if !out.ok() {
        return Outcome::Fail(format!("exit {}\n{}", out.shell_status(), build::head(&text, 6)));
    }
    Outcome::Pass(text.lines().last().unwrap_or("").to_string())
}
