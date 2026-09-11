//! A program compiled to WebAssembly behaves the way it behaves under node.
//!
//! Three checks per program. The first builds it with `--target
//! wasm32-wasip1`, runs the module under wasmtime and holds output and exit
//! status to node's, exactly as the conformance group holds the native
//! binary. The second hosts the same module through this compiler's own
//! WebAssembly path: a native program that imports the `.wasm` and starts
//! it through `node:wasi`, which is the runtime `docs/design/wasm.md`
//! describes running somebody else's bytes, here running this compiler's
//! own. The third builds it with `--target wasm32-wasip2`, a component
//! whose `wasi:sockets` imports are what let the network fixtures run, and
//! holds that to node under wasmtime too; nothing hosts it, a component
//! being what no preview 1 reader imports. The fourth is the same again
//! with `--target wasm32-wasip3`, which wasmtime runs from 48. A program
//! the target refuses by name passes with the refusal as its note, since a
//! refusal is the contract; one WASI cannot answer for says so with
//! `engine-lacks: wasi`.

use std::path::{Path, PathBuf};

use tsllvm::target::{Wasi, Wasm};

use crate::build::{self, RunSpec};
use crate::ctx::Ctx;
use crate::oracle;
use crate::program::{Program, ts_files};
use crate::sched::{Check, Outcome};

pub const GROUP: &str = "wasm";

/// Every program the target is held to: the examples and the conformance
/// fixtures, which is the corpus node is compared against natively.
pub fn programs(ctx: &Ctx) -> Vec<Program> {
    let mut files = ts_files(&ctx.root.join("examples"));
    files.extend(ts_files(&ctx.root.join("tests/conformance")));
    files.iter().map(|p| Program::load(&ctx.root, p)).collect()
}

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let mut out = Vec::new();
    for p in programs(ctx) {
        let name = p.name.clone();
        out.push(Check::new(GROUP, name.clone(), move |ctx| under_wasmtime(ctx, &p, Wasi::P1)));
    }
    for p in programs(ctx) {
        let name = format!("{} hosted", p.name);
        out.push(Check::new(GROUP, name, move |ctx| hosted(ctx, &p)));
    }
    for p in programs(ctx) {
        let name = format!("{} p2", p.name);
        out.push(Check::new(GROUP, name, move |ctx| under_wasmtime(ctx, &p, Wasi::P2)));
    }
    for p in programs(ctx) {
        let name = format!("{} p3", p.name);
        out.push(Check::new(GROUP, name, move |ctx| under_wasmtime(ctx, &p, Wasi::P3)));
    }
    out
}

/// What the whole group waits on, and says once per check rather than
/// failing.
///
/// The engine, and the toolchain the compiler builds with. Preview 3 also
/// waits on an engine that speaks it, which wasmtime does from 48.
fn tools(ctx: &Ctx, wasi: Wasi) -> Result<PathBuf, Outcome> {
    let Some(wasmtime) = &ctx.wasmtime else {
        return Err(Outcome::Skip("no wasmtime on the path or under ~/.wasmtime".into()));
    };
    if ctx.wasi_sdk.is_none() {
        return Err(Outcome::Skip("no wasi-sdk: set WASI_SDK_PATH or unpack one under ~/.local/share".into()));
    }
    let major: u32 = wasmtime.version.split_whitespace().nth(1).and_then(|v| v.split('.').next()).and_then(|m| m.parse().ok()).unwrap_or(0);
    if wasi == Wasi::P3 && major < 48 {
        return Err(Outcome::Skip(format!("{} predates WASI preview 3, which wasmtime runs from 48", wasmtime.version)));
    }
    Ok(wasmtime.path.clone())
}

/// Whether the program can be compared at all, and why not.
fn not_compared(ctx: &Ctx, p: &Program) -> Option<Outcome> {
    if let Some((line, name)) = &p.header.unknown {
        return Some(Outcome::Fail(format!("line {line}: `{name}:` is not a directive this gate knows")));
    }
    if let Some(why) = &p.header.not_in_conformance {
        return Some(Outcome::Skip(why.clone()));
    }
    if p.header.engines_only.is_some() {
        return Some(Outcome::Skip("the engines run this one and this compiler declines it".into()));
    }
    if let Some((_, what)) = p.header.engine_lacks.iter().find(|(e, _)| e == "wasi") {
        return Some(Outcome::Pass(format!("not compared: WASI has no {what}")));
    }
    if !ctx.node.enums && p.header.has_enum {
        return Some(Outcome::Pass(format!("not compared: node {} strips types and cannot run an enum", ctx.node.tool.version)));
    }
    if let Some((_, what)) = p.header.engine_lacks.iter().find(|(e, _)| e == "node") {
        return Some(Outcome::Pass(format!("not compared: node has no {what}")));
    }
    None
}

/// The build, or the outcome that stands in for it: a refusal by name is
/// the target working as designed, and anything else the compiler says is
/// a failure.
fn build_wasm(ctx: &Ctx, p: &Program, w: &Wasm) -> Result<build::Artifact, Outcome> {
    let target = w.triple();
    match build::build(ctx, p, &["--target", target]) {
        Ok(a) => Ok(a),
        Err(e) => {
            let refused = format!("--target {target}:");
            match e.lines().find(|l| l.contains(&refused)) {
                Some(line) => Err(Outcome::Pass(format!("refused: {}", line.split_once(&refused).map_or(line, |(_, r)| r.trim())))),
                None => Err(Outcome::Fail(format!("compile: {}", build::head(&e, 3)))),
            }
        }
    }
}

/// What the module can see of the machine, which is what `tsllvm run`
/// hands it.
///
/// The working directory, `/tmp`, the zone database with the host's own
/// zone named so a date prints as node prints it, and for a component the
/// network.
fn launcher(wasmtime: &Path, w: &Wasm) -> Vec<String> {
    let mut v = vec![wasmtime.display().to_string()];
    v.extend(tsllvm::driver::wasmtime_args(w));
    v
}

fn under_wasmtime(ctx: &Ctx, p: &Program, wasi: Wasi) -> Outcome {
    let wasmtime = match tools(ctx, wasi) {
        Ok(w) => w,
        Err(o) => return o,
    };
    if let Some(o) = not_compared(ctx, p) {
        return o;
    }
    let w = Wasm { wasi, threads: false };
    let art = match build_wasm(ctx, p, &w) {
        Ok(a) => a,
        Err(o) => return o,
    };
    let input = p.header.stdin.as_deref();
    let launch = launcher(&wasmtime, &w);
    let mine = build::run(ctx, p, &art, &RunSpec { stdin: input, timeout: ctx.timeout, launcher: &launch, ..RunSpec::default() });
    if mine.timed_out {
        return Outcome::Fail(format!("timed out after {}s", ctx.timeout.as_secs()));
    }
    let ef = p.engine_file().to_path_buf();
    let theirs = oracle::node(ctx, p, &ef, input, &[]);
    if theirs.timed_out {
        return Outcome::Fail(format!("node timed out after {}s on {}", ctx.timeout.as_secs(), ctx.rel(&ef)));
    }
    compare(ctx, &mine, &theirs, &ef)
}

fn compare(ctx: &Ctx, mine: &crate::proc::Output, theirs: &crate::proc::Output, ef: &Path) -> Outcome {
    if mine.stdout != theirs.stdout {
        return Outcome::Fail(format!("output differs from node on {}\n{}", ctx.rel(ef), build::show_diff(&mine.stdout, &theirs.stdout, "node", 8)));
    }
    if mine.shell_status() != theirs.shell_status() {
        return Outcome::Fail(format!("exit {} where node exits {}", mine.shell_status(), theirs.shell_status()));
    }
    Outcome::Pass(String::new())
}

/// The module hosted by a native program this compiler builds: the same
/// bytes, imported and started through `node:wasi`, compared against node
/// running the source. The host is written into the scratch directory
/// beside the module, because a `.wasm` import is resolved beside the file
/// that names it.
fn hosted(ctx: &Ctx, p: &Program) -> Outcome {
    if let Err(o) = tools(ctx, Wasi::P1) {
        return o;
    }
    if let Some(o) = not_compared(ctx, p) {
        return o;
    }
    let art = match build_wasm(ctx, p, &Wasm { wasi: Wasi::P1, threads: false }) {
        Ok(a) => a,
        Err(o) => return o,
    };
    let dir = ctx.scratch.path("host");
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return Outcome::Fail(format!("creating {}: {e}", dir.display()));
    }
    let module = dir.join("guest.wasm");
    if let Err(e) = std::fs::copy(&art.exe, &module) {
        return Outcome::Fail(format!("copying the module: {e}"));
    }
    let zone = tsllvm::toolchain::host_zone().unwrap_or_default();
    let host = format!(
        "import {{ WASI }} from \"node:wasi\";\nimport * as prog from \"./guest.wasm\";\n\
         const wasi = new WASI({{ version: \"preview1\", args: [\"{}\"], env: {{ TZ: \"{zone}\" }}, \
         preopens: {{ \".\": \".\", \"/tmp\": \"/tmp\", \"/usr/share/zoneinfo\": \"/usr/share/zoneinfo\" }}, returnOnExit: false }});\n\
         wasi.start(prog);\n",
        p.name
    );
    let written = std::fs::write(dir.join("guest.wasm.d.ts"), "export function _start(): void;\nexport const memory: { buffer: ArrayBuffer };\n")
        .and_then(|()| std::fs::write(dir.join("main.ts"), host));
    if let Err(e) = written {
        return Outcome::Fail(format!("writing the host: {e}"));
    }
    let host_program = Program::load(&ctx.root, &dir.join("main.ts"));
    let host_art = match build::build(ctx, &host_program, &[]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("compile of the host: {}", build::head(&e, 3))),
    };
    let input = p.header.stdin.as_deref();
    let mine = build::run(ctx, p, &host_art, &RunSpec { stdin: input, timeout: ctx.timeout, ..RunSpec::default() });
    let _ = std::fs::remove_dir_all(&dir);
    if mine.timed_out {
        return Outcome::Fail(format!("timed out after {}s", ctx.timeout.as_secs()));
    }
    let ef = p.engine_file().to_path_buf();
    let theirs = oracle::node(ctx, p, &ef, input, &[]);
    if theirs.timed_out {
        return Outcome::Fail(format!("node timed out after {}s on {}", ctx.timeout.as_secs(), ctx.rel(&ef)));
    }
    compare(ctx, &mine, &theirs, &ef)
}
