//! The WebGPU fixtures, against a real device.
//!
//! Every one compiles wherever the gate runs, which is the half that catches
//! a table and a runtime that stopped agreeing. Running one needs three
//! things this machine may not have: Dawn's shared library, a GPU it can
//! open, and for the surface and the example a window system to present to.
//! Each is a skip with the reason rather than a failure, because a laptop
//! without them is not a broken compiler.
//!
//! What runs, runs under `--rc-check`: a handle graph with parents, weak
//! child lists and mapped ranges is exactly what a counting mistake hides in.

use std::path::PathBuf;

use crate::build::{self, RunSpec};
use crate::ctx::Ctx;
use crate::program::{Program, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "webgpu";

/// `TSLLVM_DAWN_LIBRARY`, or the name the loader falls back to if the linker
/// can already find it. The compiler's own loader reads the same variable, so
/// a run inherits whatever this found.
fn library() -> Option<String> {
    if let Ok(path) = std::env::var("TSLLVM_DAWN_LIBRARY")
        && PathBuf::from(&path).is_file()
    {
        return Some(path);
    }
    None
}

fn presents() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some() || std::env::var_os("DISPLAY").is_some()
}

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let mut files = ts_files(&ctx.root.join("tests/webgpu"));
    files.extend(ts_files(&ctx.root.join("examples/webgpu")));
    files
        .into_iter()
        .map(|path| {
            let p = Program::load(&ctx.root, &path);
            let windowed = p.name.contains("surface") || p.name.contains("cubes");
            Check::new(GROUP, p.name.clone(), move |ctx| fixture(ctx, &p, windowed))
        })
        .collect()
}

fn fixture(ctx: &Ctx, p: &Program, windowed: bool) -> Outcome {
    let built = match build::build(ctx, p, &["--rc-check"]) {
        Ok(exe) => exe,
        Err(e) => return Outcome::Fail(format!("compile: {}", build::head(&e, 2))),
    };
    let Some(dawn) = library() else {
        return Outcome::Skip("no Dawn: set TSLLVM_DAWN_LIBRARY to libwebgpu_dawn.so".into());
    };
    if windowed && !presents() {
        return Outcome::Skip("no display for a window to present to".into());
    }
    // The example draws six hundred frames by default, which is ten seconds
    // of vertical blanks; the gate wants the paths, not the soak.
    let env = vec![
        ("TSLLVM_DAWN_LIBRARY".to_string(), dawn),
        ("TSLLVM_FRAMES".to_string(), "30".to_string()),
        ("TSLLVM_CUBES".to_string(), "2000".to_string()),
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
    // A machine with the library and no device says so rather than failing:
    // the binding answers `NotSupportedError` for both.
    if !out.ok() && (text.contains("NotSupportedError") || text.contains("adapter required")) {
        return Outcome::Skip(build::head(&text, 1));
    }
    if !out.ok() {
        return Outcome::Fail(format!("exit {}\n{}", out.shell_status(), build::head(&text, 6)));
    }
    Outcome::Pass(text.lines().last().unwrap_or("").to_string())
}
