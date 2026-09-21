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
    let mut out: Vec<Check> = files
        .into_iter()
        .map(|path| {
            let p = Program::load(&ctx.root, &path);
            let windowed = p.name.contains("surface") || p.name.contains("cubes");
            Check::new(GROUP, p.name.clone(), move |ctx| fixture(ctx, &p, windowed))
        })
        .collect();
    out.push(Check::new(GROUP, "every member of the pinned IDL", coverage));
    // The same package over the browser's own `navigator.gpu`, run by the
    // browser group's page machinery and counted here, where it is one check
    // beside a dozen rather than one beside four hundred.
    let page = Program::load(&ctx.root, &ctx.root.join("tests/browser/webgpu.ts"));
    out.push(Check::new(GROUP, format!("{} in a page", page.name), move |ctx| {
        super::browser::with_a_gpu(ctx, &page, "webgpu page: ok")
    }));
    out
}

/// What the package does not implement, and why. A member here is a sentence
/// rather than a silence; everything else in the pinned IDL has to appear in
/// the package's source or in the globals over it. Empty at this revision:
/// `NavigatorGPU.gpu` was the last one, and `navigator` is a global here now.
const UNIMPLEMENTED: &[(&str, &str)] = &[];

/// Every interface member the pinned `webgpu.idl` declares, against the
/// package that implements it.
///
/// The check is by name, which is what a text comparison can be sure of: a
/// member the package never spells is missing, and one it spells is held to
/// its behaviour by the fixtures beside this. The IDL is vendored, so this
/// answers for one revision and says which.
fn coverage(ctx: &Ctx) -> Outcome {
    let idl = ctx.root.join("runtime/vendor/dawn/gpuweb/webgpu.idl");
    let Ok(text) = std::fs::read_to_string(&idl) else {
        return Outcome::Fail(format!("cannot read {}", idl.display()));
    };
    let mut package = String::new();
    // The package and the globals over it: `navigator.gpu` is a `NavigatorGPU`
    // in `lib/global/webgpu/`, which is the file the loader carries for a
    // program that imports nothing.
    let sources = [
        "lib/@tsllvm/webgpu/index.ts",
        "lib/@tsllvm/webgpu/browser.ts",
        "lib/@tsllvm/webgpu/enums.ts",
        "lib/global/webgpu/index.ts",
    ];
    for name in sources {
        let path = ctx.root.join(name);
        match std::fs::read_to_string(&path) {
            Ok(source) => package.push_str(&source),
            Err(e) => return Outcome::Fail(format!("cannot read {}: {e}", path.display())),
        }
    }
    let mut missing: Vec<String> = Vec::new();
    let mut members = 0usize;
    let mut interface = String::new();
    let mut depth = 0usize;
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or("").trim().to_string();
        if depth == 0 {
            if let Some(name) = declared(&line) {
                interface = name;
            }
            if line.ends_with('{') {
                depth = 1;
            }
            continue;
        }
        if line.starts_with('}') {
            depth = 0;
            continue;
        }
        // An enumeration's members are its strings, which the package's
        // unions carry; everything else names an identifier before `(` or `;`.
        let Some(member) = member_name(&line) else { continue };
        if member.is_empty() || member == "constructor" {
            continue;
        }
        members += 1;
        if UNIMPLEMENTED.iter().any(|(name, _)| *name == member) {
            continue;
        }
        if !package.contains(&member) {
            missing.push(format!("{interface}.{member}"));
        }
    }
    if !missing.is_empty() {
        missing.sort();
        missing.dedup();
        return Outcome::Fail(format!(
            "{} of {members} members of the pinned IDL are not in the package:\n{}",
            missing.len(),
            missing.iter().take(12).cloned().collect::<Vec<_>>().join("\n")
        ));
    }
    Outcome::Pass(format!("{members} members, {} named as unimplemented", UNIMPLEMENTED.len()))
}

/// The name a block declares, for the four kinds of block that have members.
fn declared(line: &str) -> Option<String> {
    for prefix in ["interface mixin ", "partial interface ", "interface ", "dictionary ", "namespace ", "enum "] {
        if let Some(rest) = line.strip_prefix(prefix) {
            let name: String = rest.chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
            if !name.is_empty() {
                return Some(name);
            }
        }
    }
    None
}

/// The identifier a member line declares: what stands before its arguments or
/// its semicolon, less the type in front of it.
fn member_name(line: &str) -> Option<String> {
    let line = line.trim_start_matches('[');
    let line = line.rsplit(']').next().unwrap_or(line).trim();
    if line.starts_with('"') || line.is_empty() {
        return None;
    }
    // Whichever comes first: a constant carries both an `=` and a `;`, and
    // reading past the `=` takes its value for its name.
    let end = ['(', '=', ';'].iter().filter_map(|c| line.find(*c)).min()?;
    let head = &line[..end];
    let word: String = head
        .rsplit(|c: char| c.is_whitespace() || c == '>' || c == '?')
        .next()
        .unwrap_or("")
        .chars()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect();
    Some(word)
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
