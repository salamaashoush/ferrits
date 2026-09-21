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

use std::fmt::Write as _;
use std::path::PathBuf;

use crate::build::{self, RunSpec};
use crate::idl;
use crate::ctx::Ctx;
use crate::program::{Program, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "webgpu";

/// The same package over the browser's own `navigator.gpu`, which is also
/// where the two members a desktop cannot name are held to existing.
const PAGE: &str = "tests/browser/webgpu.ts";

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
            // A fixture that presents to a window needs one, which a
            // machine running the gate over ssh has not got.
            let windowed = ["surface", "cubes", "tetris"].iter().any(|n| p.name.contains(n));
            Check::new(GROUP, p.name.clone(), move |ctx| fixture(ctx, &p, windowed))
        })
        .collect();
    out.push(Check::new(GROUP, "every member of the pinned IDL", coverage));
    // The same package over the browser's own `navigator.gpu`, run by the
    // browser group's page machinery and counted here, where it is one check
    // beside a dozen rather than one beside four hundred.
    let page = Program::load(&ctx.root, &ctx.root.join(PAGE));
    out.push(Check::new(GROUP, format!("{} in a page", page.name), move |ctx| {
        super::browser::with_a_gpu(ctx, &page, "webgpu page: ok")
    }));
    out
}

/// A member the package puts somewhere other than on the interface that
/// declares it, and where it is checked instead. Neither of these two takes
/// an argument a desktop has: an `HTMLVideoElement` and an `ImageBitmap` are
/// a page's, and their handles are `JsValue`s that a native build refuses to
/// name at all. So they are free functions in `tsllvm:webgpu/browser`, and
/// the page fixture is what holds them to existing.
const ELSEWHERE: &[idl::Elsewhere] = &[
    idl::Elsewhere {
        owner: "GPUDevice",
        member: "importExternalTexture",
        why: "a free function in `tsllvm:webgpu/browser`, named by the page fixture",
    },
    idl::Elsewhere {
        owner: "GPUQueue",
        member: "copyExternalImageToTexture",
        why: "a free function in `tsllvm:webgpu/browser`, named by the page fixture",
    },
];

/// The TypeScript standing for an IDL interface this package does not declare
/// under that name. `Navigator` and `WorkerNavigator` are a page's two hosts
/// for the `NavigatorGPU` mixin; here the global `navigator` is the object
/// that carries it, and its one member is the same member.
const RENAMED: &[idl::Renamed] = &[
    idl::Renamed { owner: "Navigator", ts: "(typeof navigator)" },
    idl::Renamed { owner: "WorkerNavigator", ts: "(typeof navigator)" },
];

fn clip(line: &str) -> String {
    // An enumeration's diagnostic carries the whole union, which is a
    // thousand characters of formats nobody is reading here.
    match line.char_indices().nth(160) {
        Some((at, _)) => format!("{}...", &line[..at]),
        None => line.to_string(),
    }
}

/// The compiler's diagnostics with the generated file's name taken off them.
/// What a reader needs is the member, and the path is a scratch directory
/// with a process number in it.
fn diagnostics(text: &str, errors: usize) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut left = errors;
    for line in text.lines() {
        match line.split_once(": error: ") {
            Some((_, message)) => {
                if left == 0 {
                    break;
                }
                left -= 1;
                out.push(format!("  {}", clip(message)));
            }
            // The source line the compiler echoes under a diagnostic, which
            // is the probe's own and names the member.
            None if left < errors && !line.trim().is_empty() => {
                out.push(format!("  {}", clip(line.trim())));
            }
            None => {}
        }
    }
    out.join("\n")
}

/// Every member the pinned `webgpu.idl` declares, checked by the compiler.
///
/// The IDL is turned into a TypeScript program that names each member as a
/// type, `GPUDevice["createBuffer"]`, asserts that an operation is callable
/// and that an enumeration carries the standard's values and no others, and
/// tests each flag constant against the number the IDL gives it. Reaching a
/// member as a type needs no arguments and no device, so the whole standard
/// compiles without a GPU; the constants are the one part that runs, and
/// reading them opens nothing.
///
/// This used to ask whether the member's name appeared anywhere in the
/// package's source, which `gpu` satisfies by accident and a member on the
/// wrong class satisfies on purpose. The IDL is vendored, so the answer is
/// for the revision `docs/design/webgpu.md` pins.
fn coverage(ctx: &Ctx) -> Outcome {
    let path = ctx.root.join("runtime/vendor/dawn/gpuweb/webgpu.idl");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Outcome::Fail(format!("cannot read {}", path.display()));
    };
    let idl = match idl::Idl::parse(&text) {
        Ok(idl) => idl,
        Err(e) => return Outcome::Fail(format!("reading the pinned IDL: {e}")),
    };
    // An exception has to answer to something, or the list becomes the place
    // a gap hides: the member has to still be in the IDL, and the fixture
    // that carries it instead has to still name it.
    let page = ctx.root.join(PAGE);
    let named = std::fs::read_to_string(&page).unwrap_or_default();
    for e in ELSEWHERE {
        let known = idl.blocks.iter().any(|b| {
            b.name == e.owner
                && b.members.iter().any(|m| matches!(m, idl::Member::Operation(n) | idl::Member::Attribute(n) | idl::Member::Field(n) if n == e.member))
        });
        if !known {
            return Outcome::Fail(format!(
                "`{}.{}` is named as living elsewhere and the pinned IDL does not declare it",
                e.owner, e.member
            ));
        }
        if !named.contains(e.member) {
            return Outcome::Fail(format!(
                "`{}.{}` is checked by {PAGE}, which no longer names it",
                e.owner, e.member
            ));
        }
    }
    let dir = ctx.scratch.dir("webgpu-idl");
    let file = dir.join("idl.ts");
        let probe = idl::Probe {
        module: "tsllvm:webgpu",
        only: &[],
        elsewhere: ELSEWHERE,
        renamed: RENAMED,
        done: "webgpu idl: ok",
    };
    if let Err(e) = std::fs::write(&file, idl.probe(&probe)) {
        return Outcome::Fail(format!("writing {}: {e}", file.display()));
    }
    let p = Program::load(&ctx.root, &file);
    let built = match build::build(ctx, &p, &[]) {
        Ok(exe) => exe,
        Err(e) => {
            return Outcome::Fail(format!(
                "the package does not carry every member the pinned IDL declares:\n{}",
                diagnostics(&e, 6)
            ));
        }
    };
    let spec = RunSpec { timeout: ctx.timeout, ..RunSpec::default() };
    let out = build::run(ctx, &p, &built, &spec);
    if !out.ok() {
        return Outcome::Fail(format!(
            "a flag constant does not carry the value the pinned IDL gives it\n{}",
            build::head(&out.stdout_str(), 4)
        ));
    }
    let mut said = format!(
        "{} members of {} declarations",
        idl.members(),
        idl.blocks.len()
    );
    for e in ELSEWHERE {
        let _ = write!(said, "\n{}.{}: {}, {PAGE}", e.owner, e.member, e.why);
    }
    Outcome::Pass(said)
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
        // Tetris plays itself here, and fast: thirty frames of a game nobody
        // is at would otherwise be one piece falling half way.
        ("TSLLVM_TETRIS_DEMO".to_string(), "1".to_string()),
        ("TSLLVM_LEVEL".to_string(), "12".to_string()),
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
