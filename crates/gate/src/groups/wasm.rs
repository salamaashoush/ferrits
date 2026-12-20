//! A program compiled to WebAssembly behaves the way it behaves under node.
//!
//! Six checks per program. The first builds it with `--target
//! wasm32-wasip1`, runs the module under wasmtime and holds output and exit
//! status to node's, exactly as the conformance group holds the native
//! binary. The second hosts the same module through this compiler's own
//! WebAssembly path: a native program that imports the `.wasm` and starts
//! it through `node:wasi`, which is the runtime `docs/design/wasm.md`
//! describes running somebody else's bytes, here running this compiler's
//! own. The third builds it with `--target wasm32-wasip2`, a component
//! whose `wasi:sockets` imports are what let the network fixtures run, and
//! holds that to node under wasmtime too, and the fourth hosts that
//! component through the reader the same way as the module. The fifth and
//! sixth are the same pair again with `--target wasm32-wasip3`, which
//! wasmtime runs from 48 and the reader hosts through the asynchronous
//! half of the canonical ABI. And every
//! program that starts a thread, the `tsan` group's corpus, is built with
//! `--target wasm32-wasip1-threads` and held to node under the last
//! wasmtime that runs wasi-threads, and hosted by the reader once more,
//! its threads being threads of the host. A program the target refuses by name
//! passes with the refusal as its note, since a refusal is the contract;
//! one WASI cannot answer for says so with `engine-lacks: wasi`.

use std::path::{Path, PathBuf};

use ferrits::target::{Wasi, Wasm};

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
        out.push(Check::new(GROUP, name.clone(), move |ctx| under_wasmtime(ctx, &p, Wasm { wasi: Wasi::P1, threads: false, browser: false })));
    }
    for p in programs(ctx) {
        let name = format!("{} hosted", p.name);
        out.push(Check::new(GROUP, name, move |ctx| hosted(ctx, &p, Wasm { wasi: Wasi::P1, threads: false, browser: false })));
    }
    for p in programs(ctx) {
        let name = format!("{} hosted p2", p.name);
        out.push(Check::new(GROUP, name, move |ctx| hosted(ctx, &p, Wasm { wasi: Wasi::P2, threads: false, browser: false })));
    }
    for p in programs(ctx) {
        let name = format!("{} p2", p.name);
        out.push(Check::new(GROUP, name, move |ctx| under_wasmtime(ctx, &p, Wasm { wasi: Wasi::P2, threads: false, browser: false })));
    }
    for p in programs(ctx) {
        let name = format!("{} p3", p.name);
        out.push(Check::new(GROUP, name, move |ctx| under_wasmtime(ctx, &p, Wasm { wasi: Wasi::P3, threads: false, browser: false })));
    }
    for p in programs(ctx) {
        let name = format!("{} hosted p3", p.name);
        out.push(Check::new(GROUP, name, move |ctx| hosted(ctx, &p, Wasm { wasi: Wasi::P3, threads: false, browser: false })));
    }
    for path in super::sanitize::threaded_programs(ctx) {
        let p = Program::load(&ctx.root, &path);
        let name = format!("{} threads", p.name);
        out.push(Check::new(GROUP, name, move |ctx| under_wasmtime(ctx, &p, Wasm { wasi: Wasi::P1, threads: true, browser: false })));
    }
    for path in super::sanitize::threaded_programs(ctx) {
        let p = Program::load(&ctx.root, &path);
        let name = format!("{} hosted threads", p.name);
        out.push(Check::new(GROUP, name, move |ctx| hosted(ctx, &p, Wasm { wasi: Wasi::P1, threads: true, browser: false })));
    }
    out
}

/// What the whole group waits on, and says once per check rather than
/// failing.
///
/// The engine, and the toolchain the compiler builds with. Preview 3 also
/// waits on an engine that speaks it, which wasmtime does from 48.
fn tools(ctx: &Ctx, w: &Wasm) -> Result<PathBuf, Outcome> {
    sdk(ctx)?;
    if w.threads {
        let Some(engine) = &ctx.wasmtime_threads else {
            return Err(Outcome::Skip(format!(
                "no wasmtime that runs wasi-threads and compiles the exceptions proposal, which is {} to {}: on the path as `wasmtime44` or named by FERRITS_WASMTIME_THREADS",
                ferrits::toolchain::WASMTIME_EXCEPTIONS,
                ferrits::toolchain::WASMTIME_THREADS_WARNS - 1
            )));
        };
        // 45 and 46 run a threaded module and say so on stderr on every run,
        // which a comparison of merged output would read as the program's.
        if major_of(engine) >= ferrits::toolchain::WASMTIME_THREADS_WARNS {
            return Err(Outcome::Skip(format!(
                "{} warns on stderr on every threaded run; the threaded checks want {} to {}",
                engine.version,
                ferrits::toolchain::WASMTIME_EXCEPTIONS,
                ferrits::toolchain::WASMTIME_THREADS_WARNS - 1
            )));
        }
        return Ok(engine.path.clone());
    }
    let Some(wasmtime) = &ctx.wasmtime else {
        return Err(Outcome::Skip("no wasmtime on the path or under ~/.wasmtime".into()));
    };
    if w.wasi == Wasi::P3 && major_of(wasmtime) < 48 {
        return Err(Outcome::Skip(format!("{} predates WASI preview 3, which wasmtime runs from 48", wasmtime.version)));
    }
    Ok(wasmtime.path.clone())
}

/// The toolchain the compiler builds with, which is all a hosted check
/// needs: the reader is the engine.
fn sdk(ctx: &Ctx) -> Result<(), Outcome> {
    if ctx.wasi_sdk.is_none() {
        return Err(Outcome::Skip("no wasi-sdk: set WASI_SDK_PATH or unpack one under ~/.local/share".into()));
    }
    Ok(())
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

/// What the module can see of the machine, which is what `ferrits run`
/// hands it.
///
/// The working directory, `/tmp`, the zone database with the host's own
/// zone named so a date prints as node prints it, and for a component the
/// network.
fn launcher(wasmtime: &Path, w: &Wasm) -> Vec<String> {
    let mut v = vec![wasmtime.display().to_string()];
    v.extend(ferrits::driver::wasmtime_args(w));
    // WASI has no way to ask how many processors there are and wasi-libc
    // answers one, which would run every `ferrits:parallel` program on the
    // calling thread; eight is what `benchmarks/threads/run.sh` pins the
    // native pool to, and what makes these checks the threaded ones.
    if w.threads {
        v.push("--env=FERRITS_PAR_THREADS=8".into());
    }
    v
}

/// The major version a tool's version line names, or zero.
fn major_of(tool: &crate::ctx::Tool) -> u32 {
    tool.version.split_whitespace().nth(1).and_then(|v| v.split('.').next()).and_then(|m| m.parse().ok()).unwrap_or(0)
}

fn under_wasmtime(ctx: &Ctx, p: &Program, w: Wasm) -> Outcome {
    let wasmtime = match tools(ctx, &w) {
        Ok(e) => e,
        Err(o) => return o,
    };
    if let Some(o) = not_compared(ctx, p) {
        return o;
    }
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
    if w.threads && !node_answers(ctx, p) {
        // The threaded corpus is the `tsan` group's, and two of its programs
        // have no answer from node: a leak fixture over `ferrits:parallel`,
        // which node cannot run, and a divergence the conformance group
        // names, which node answers differently by design. Both are held
        // natively by their own groups, so the native build is what the
        // threaded module is held to there.
        let theirs = match build::build(ctx, p, &[]) {
            Ok(a) => build::run(ctx, p, &a, &RunSpec { stdin: input, timeout: ctx.timeout, ..RunSpec::default() }),
            Err(e) => return Outcome::Fail(format!("native compile: {}", build::head(&e, 3))),
        };
        if theirs.timed_out {
            return Outcome::Fail(format!("the native build timed out after {}s", ctx.timeout.as_secs()));
        }
        return compare(ctx, p, &mine, &theirs, &p.path, "the native build");
    }
    let theirs = oracle::node(ctx, p, &ef, input, &[]);
    if theirs.timed_out {
        return Outcome::Fail(format!("node timed out after {}s on {}", ctx.timeout.as_secs(), ctx.rel(&ef)));
    }
    compare(ctx, p, &mine, &theirs, &ef, "node")
}

/// Whether node is the program's oracle: not under `tests/divergent`, and
/// either carrying a reference node runs or importing nothing of this
/// project's own.
fn node_answers(ctx: &Ctx, p: &Program) -> bool {
    if p.path.starts_with(ctx.root.join("tests/divergent")) {
        return false;
    }
    p.reference.is_some() || !std::fs::read_to_string(&p.path).is_ok_and(|s| s.contains("\"ferrits:"))
}

fn compare(ctx: &Ctx, p: &Program, mine: &crate::proc::Output, theirs: &crate::proc::Output, ef: &Path, who: &str) -> Outcome {
    // What `tests/exit_status/` says of a program whose report carries node's
    // source excerpt and stack: its status and that it printed something are
    // what is held, as the conformance group holds them.
    if p.header.output_diverges {
        if mine.shell_status() != theirs.shell_status() {
            return Outcome::Fail(format!("exit {} where {who} exits {}", mine.shell_status(), theirs.shell_status()));
        }
        if mine.stdout.is_empty() {
            return Outcome::Fail(format!("exit {} as {who}, but printed nothing", mine.shell_status()));
        }
        return Outcome::Pass(format!("exit {} as {who}, output diverges as documented", mine.shell_status()));
    }
    if mine.stdout != theirs.stdout {
        return Outcome::Fail(format!("output differs from {who} on {}\n{}", ctx.rel(ef), build::show_diff(&mine.stdout, &theirs.stdout, who, 8)));
    }
    if mine.shell_status() != theirs.shell_status() {
        return Outcome::Fail(format!("exit {} where {who} exits {}", mine.shell_status(), theirs.shell_status()));
    }
    Outcome::Pass(String::new())
}

/// The module hosted by a native program this compiler builds: the same
/// bytes, imported and started through `node:wasi`, compared against node
/// running the source. The host is written into the scratch directory
/// beside the module, because a `.wasm` import is resolved beside the file
/// that names it. A preview 1 module, a preview 2 component and a threaded
/// module are hosted alike: the reader reads all three, `start` calls the
/// module's `_start` or the component's `wasi:cli/run`, and a threaded
/// module's `wasi.thread-spawn` is a thread of the host.
fn hosted(ctx: &Ctx, p: &Program, w: Wasm) -> Outcome {
    // The reader needs no engine: what the checks under wasmtime wait on,
    // the host does not.
    if let Err(o) = sdk(ctx) {
        return o;
    }
    if let Some(o) = not_compared(ctx, p) {
        return o;
    }
    let art = match build_wasm(ctx, p, &w) {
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
    let zone = ferrits::toolchain::host_zone().unwrap_or_default();
    // The pool eight wide for a threaded module, as the wasmtime run has it.
    let threads = if w.threads { ", FERRITS_PAR_THREADS: \"8\"" } else { "" };
    let host = format!(
        "import {{ WASI }} from \"node:wasi\";\nimport * as prog from \"./guest.wasm\";\n\
         const wasi = new WASI({{ version: \"preview1\", args: [\"{}\"], env: {{ TZ: \"{zone}\"{threads} }}, \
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
    if w.threads && !node_answers(ctx, p) {
        let theirs = match build::build(ctx, p, &[]) {
            Ok(a) => build::run(ctx, p, &a, &RunSpec { stdin: input, timeout: ctx.timeout, ..RunSpec::default() }),
            Err(e) => return Outcome::Fail(format!("native compile: {}", build::head(&e, 3))),
        };
        if theirs.timed_out {
            return Outcome::Fail(format!("the native build timed out after {}s", ctx.timeout.as_secs()));
        }
        return compare(ctx, p, &mine, &theirs, &p.path, "the native build");
    }
    let theirs = oracle::node(ctx, p, &ef, input, &[]);
    if theirs.timed_out {
        return Outcome::Fail(format!("node timed out after {}s on {}", ctx.timeout.as_secs(), ctx.rel(&ef)));
    }
    compare(ctx, p, &mine, &theirs, &ef, "node")
}
