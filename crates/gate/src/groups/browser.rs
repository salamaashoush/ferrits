//! Every program as a `wasm32-browser` build, run in headless Chrome and
//! held to node.
//!
//! The run is `tsllvm run --target wasm32-browser`, which serves the page
//! from beside the module, opens it in Chrome with ANGLE over SwiftShader
//! and brings the standard streams and the exit status back, so what is
//! compared is what a terminal would see. A program the target refuses by
//! name passes with the refusal as its note, since the refusal is the
//! contract; a page has no standard input, so a fixture that reads one is
//! skipped; and `engine-lacks: browser <what>` marks a fixture whose
//! observable belongs to a machine a page has not got, a real file system
//! most of all. The graphics programs that end on their own are held to
//! their own verdicts, `golden: ok` among them, which is the pixel gate
//! answering the same pixels in a browser that it answers natively, and
//! `golden audio: ok`, whose device there is a worklet pulling from the page.

use std::io::{BufRead, BufReader};
use std::process::{Command, Stdio};
use std::time::Duration;

use super::wasm::programs;
use crate::ctx::Ctx;
use crate::oracle;
use crate::proc::{Capture, Stdin};
use crate::program::Program;
use crate::sched::{Check, Outcome};

const GROUP: &str = "browser";

/// The graphics programs that draw and then exit, each held to its own
/// verdict rather than to node, which cannot run `tsllvm:gfx`. Not
/// `pace.ts`: its claim is a rate, and eight SwiftShader pages beside the
/// rest of a parallel gate answer the machine's load rather than the
/// loop's pacing; `just gfx` runs it in a page on a quiet machine, as it
/// runs `coexist.ts` natively.
const GFX: &[(&str, &str)] = &[
    ("benchmarks/gfx/golden.ts", "golden: ok"),
    ("benchmarks/gfx/golden_audio.ts", "golden audio: ok"),
    ("benchmarks/gfx/interact.ts", "interact: ok"),
    ("benchmarks/gfx/overhead_shaped.ts", "frames"),
];

/// The programs only a page can run, each held to its own verdict. What
/// they reach for is the page: a relative URL is the page's own, and node
/// has no page to resolve one against, nor a document to mutate.
const PAGE: &[(&str, &str)] = &[
    ("tests/browser/configuration/main.ts", "configuration: ok"),
    ("benchmarks/browser/callbacks.ts", "callbacks: ok"),
    ("tests/browser/fetch.ts", "fetch: ok"),
    ("tests/browser/dom.ts", "dom: ok"),
    ("tests/browser/dom_make.ts", "dom make: ok"),
    ("tests/browser/dom_lifetime.ts", "dom lifetime: ok"),
    ("tests/browser/dom_exceptions.ts", "dom exceptions: ok"),
    ("tests/browser/dom_catch.ts", "dom catch: ok"),
    ("tests/browser/gfx_data.ts", "gfx data: ok"),
    ("tests/browser/input.ts", "input: ok"),
    ("tests/browser/window_lifecycle.ts", "window lifecycle: ok"),
    ("tests/browser/window.ts", "window: ok"),
    ("tests/browser/window_unref.ts", "window unref: ok"),
    ("tests/window/cancel.ts", "window cancellation: ok"),
    ("tests/window/frames.ts", "window frames: ok"),
    ("tests/window/platform.ts", "window platform: ok"),
    ("tests/window/frame_unref.ts", "unreferenced window frame does not hold the loop"),
    ("tests/browser/frame_cancel_failure.ts", "frame cancellation failure: readers settled"),
    ("tests/browser/window_gfx.ts", "window gfx: ok"),
    ("tests/browser/window_jspi.ts", "window jspi: ok"),
    ("tests/browser/jspi.ts", "jspi: ok"),
];

/// The pages that need the browser's WebGPU. Chromium hides it behind a flag
/// in a headless process, which `TSLLVM_WEBGPU_SOFTWARE` turns into
/// SwiftShader: a software adapter is a real implementation of the surface
/// and not a hardware measurement. A browser that still answers no adapter
/// says so on its own line and the check skips.
const PAGE_GPU: &[(&str, &str)] = &[
    ("tests/browser/webgpu.ts", "webgpu page: ok"),
];

/// The programs only a page can run against a server, which is this
/// project's own: `net_server.ts` is built natively and started first, and
/// prints the two ports it took, the event stream's and then the echo
/// socket's. Each program is handed the one it connects to.
const SERVER: &str = "tests/browser/net_server.ts";
const SERVED: &[(&str, &str, usize)] =
    &[("tests/browser/events.ts", "events: ok", 0), ("tests/browser/ws.ts", "ws: ok", 1)];

pub fn checks(ctx: &Ctx) -> Vec<Check> {
    let mut out = vec![Check::new(GROUP, "host lifecycle", |ctx| {
        let mut cmd = Command::new(&ctx.node.tool.path);
        cmd.arg("--test").arg(ctx.root.join("tests/browser/host.mjs"));
        let result = ctx.run(&mut cmd, Stdin::Null, Capture::Merged);
        if result.status == Some(0) && !result.timed_out {
            Outcome::Pass(String::new())
        } else {
            Outcome::Fail(String::from_utf8_lossy(&result.stdout).into_owned())
        }
    })];
    for p in programs(ctx) {
        let name = p.name.clone();
        out.push(Check::new(GROUP, name, move |ctx| against_node(ctx, &p)));
    }
    for (path, verdict) in GFX {
        let p = Program::load(&ctx.root, &ctx.root.join(path));
        let name = format!("{} draws in a page", p.name);
        out.push(Check::new(GROUP, name, move |ctx| on_its_own(ctx, &p, verdict)));
    }
    for (path, verdict) in PAGE_GPU {
        let p = Program::load(&ctx.root, &ctx.root.join(path));
        let name = format!("{} in a page", p.name);
        out.push(Check::new(GROUP, name, move |ctx| with_a_gpu(ctx, &p, verdict)));
    }
    for (path, verdict) in PAGE {
        let p = Program::load(&ctx.root, &ctx.root.join(path));
        let name = format!("{} in a page", p.name);
        out.push(Check::new(GROUP, name, move |ctx| on_its_own(ctx, &p, verdict)));
    }
    for (path, verdict, which) in SERVED {
        let p = Program::load(&ctx.root, &ctx.root.join(path));
        let name = format!("{} in a page, against the native server", p.name);
        out.push(Check::new(GROUP, name, move |ctx| against_server(ctx, &p, verdict, *which)));
    }
    out
}

/// The native server started, the program run in a page with the port it
/// needs, and the server ended. The server's first line is its ports, and a
/// server that exits or says anything else fails the check rather than
/// hanging it.
fn against_server(ctx: &Ctx, p: &Program, verdict: &str, which: usize) -> Outcome {
    if let Err(o) = tools(ctx) {
        return o;
    }
    let server = Program::load(&ctx.root, &ctx.root.join(SERVER));
    let art = match crate::build::build(ctx, &server, &[]) {
        Ok(a) => a,
        Err(e) => return Outcome::Fail(format!("building the server: {}", crate::build::head(&e, 3))),
    };
    let mut cmd = Command::new(&art.exe);
    cmd.stdout(Stdio::piped()).stderr(Stdio::null()).stdin(Stdio::null());
    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return Outcome::Fail(format!("starting the server: {e}")),
    };
    let mut line = String::new();
    if let Some(out) = child.stdout.take() {
        let _ = BufReader::new(out).read_line(&mut line);
    }
    let ports: Vec<&str> = line.trim().strip_prefix("ports ").map(|s| s.split(' ').collect()).unwrap_or_default();
    let outcome = match ports.get(which) {
        Some(port) => on_its_own_with(ctx, p, verdict, &[(*port).to_string()]),
        None => Outcome::Fail(format!("the server said `{}` rather than its ports", line.trim())),
    };
    let _ = child.kill();
    let _ = child.wait();
    outcome
}

fn tools(ctx: &Ctx) -> Result<(), Outcome> {
    if ctx.wasi_sdk.is_none() {
        return Err(Outcome::Skip("no wasi-sdk: set WASI_SDK_PATH or unpack one under ~/.local/share".into()));
    }
    if tsllvm::browser::browser().is_none() {
        return Err(Outcome::Skip(match tsllvm::browser::kind() {
            tsllvm::browser::Kind::Chrome => "no Chrome or Chromium on the path, and TSLLVM_CHROME names none".into(),
            tsllvm::browser::Kind::Firefox => "TSLLVM_BROWSER asks for Firefox, and none is on the path or named by TSLLVM_FIREFOX".into(),
        }));
    }
    Ok(())
}

/// The program's output under the target, or the outcome that stands in
/// for a run: a refusal by name is the target working as designed.
fn run_in_page(ctx: &Ctx, p: &Program, args: &[String]) -> Result<crate::proc::Output, Outcome> {
    run_in_page_with(ctx, p, args, &[])
}

fn run_in_page_with(ctx: &Ctx, p: &Program, args: &[String],
    env: &[(&str, &str)]) -> Result<crate::proc::Output, Outcome> {
    let mut flags = vec!["--target", "wasm32-browser"];
    if p.name.ends_with("dom_lifetime.ts") {
        flags.push("--rc-check");
    }
    // Built first, untimed and under the build lock like every other
    // group's programs, so that what the timeout below measures is the
    // page. `tsllvm run` builds again, which is the driver's own cache
    // answering in seconds; what it is not is the first browser build of
    // a fresh compiler compiling the whole runtime for wasm32 inside a
    // check's ninety seconds, with seven other checks queued behind the
    // archive it makes. Four checks timed out that way with the program
    // never reached, each passing alone in a second.
    if let Err(e) = crate::build::build(ctx, p, &flags) {
        if e.contains("--target wasm32-browser:") {
            // The refusal is read off the run below, whose wording is the
            // note the check passes with.
        } else if e.starts_with("tsllvm: ") {
            return Err(Outcome::Fail(format!("compile: {}", crate::build::head(&e, 3))));
        }
    }
    let mut cmd = Command::new(&ctx.tsllvm);
    cmd.arg("run").args(&flags);
    cmd.args(ctx.opt_flags());
    cmd.arg(&p.path);
    if !args.is_empty() {
        cmd.arg("--").args(args);
    }
    cmd.env("TSLLVM_HEADLESS", "1");
    for (name, value) in env {
        cmd.env(name, value);
    }
    let timeout = ctx.timeout + Duration::from_secs(30);
    // Merged, in write order, which is what the other groups compare and
    // what a page's posts keep: the two streams share one queue.
    let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, timeout);
    let text = String::from_utf8_lossy(&out.stdout);
    if let Some(line) = text.lines().find(|line| {
        line.contains("tsllvm: allocation bug:") || line.contains("tsllvm: reference counting bug:")
    }) {
        return Err(Outcome::Fail(line.to_string()));
    }
    if out.timed_out {
        let said: Vec<&str> = text.lines().filter(|l| !l.starts_with("INFO:") && !l.trim().is_empty()).collect();
        let tail = said.iter().rev().take(4).rev().copied().collect::<Vec<_>>().join("\n");
        return Err(Outcome::Fail(format!("timed out after {}s\n{tail}", timeout.as_secs())));
    }
    let refused = "--target wasm32-browser:";
    if out.status != Some(0)
        && let Some(line) = text.lines().find(|l| l.contains(refused))
    {
        return Err(Outcome::Pass(format!("refused: {}", line.split_once(refused).map_or(line, |(_, r)| r.trim()))));
    }
    if out.status != Some(0) && text.lines().next().is_some_and(|l| l.starts_with("tsllvm: ")) {
        return Err(Outcome::Fail(format!("compile: {}", crate::build::head(&text, 3))));
    }
    Ok(out)
}

fn against_node(ctx: &Ctx, p: &Program) -> Outcome {
    if let Err(o) = tools(ctx) {
        return o;
    }
    if let Some((line, name)) = &p.header.unknown {
        return Outcome::Fail(format!("line {line}: `{name}:` is not a directive this gate knows"));
    }
    if let Some(why) = &p.header.not_in_conformance {
        return Outcome::Skip(why.clone());
    }
    if p.header.engines_only.is_some() {
        return Outcome::Skip("the engines run this one and this compiler declines it".into());
    }
    if p.header.stdin.is_some() {
        return Outcome::Skip("a page has no standard input".into());
    }
    if let Some((_, what)) = p.header.engine_lacks.iter().find(|(e, _)| e == "browser") {
        return Outcome::Pass(format!("not compared: a page has no {what}"));
    }
    if let Some((_, what)) = p.header.engine_lacks.iter().find(|(e, _)| e == "wasi") {
        return Outcome::Pass(format!("not compared: WASI has no {what}"));
    }
    if !ctx.node.enums && p.header.has_enum {
        return Outcome::Pass(format!("not compared: node {} strips types and cannot run an enum", ctx.node.tool.version));
    }
    if let Some((_, what)) = p.header.engine_lacks.iter().find(|(e, _)| e == "node") {
        return Outcome::Pass(format!("not compared: node has no {what}"));
    }
    let mine = match run_in_page(ctx, p, &[]) {
        Ok(o) => o,
        Err(o) => return o,
    };
    let ef = p.engine_file().to_path_buf();
    let theirs = oracle::node(ctx, p, &ef, None, &[]);
    if theirs.timed_out {
        return Outcome::Fail(format!("node timed out after {}s on {}", ctx.timeout.as_secs(), ctx.rel(&ef)));
    }
    if mine.stdout != theirs.stdout {
        return Outcome::Fail(format!(
            "output differs from node on {}\n{}",
            ctx.rel(&ef),
            crate::build::show_diff(&mine.stdout, &theirs.stdout, "node", 8)
        ));
    }
    if mine.shell_status() != theirs.shell_status() {
        return Outcome::Fail(format!(
            "exit {} where node exits {}\n{}",
            mine.shell_status(),
            theirs.shell_status(),
            crate::build::head(&String::from_utf8_lossy(&mine.stdout), 6)
        ));
    }
    Outcome::Pass(String::new())
}

fn on_its_own(ctx: &Ctx, p: &Program, verdict: &str) -> Outcome {
    if let Err(o) = tools(ctx) {
        return o;
    }
    // The frame benchmark at two hundred frames rather than its two
    // thousand: the check is that the loop runs in a page, `pace.ts` under
    // `just gfx` is the rate, and two thousand under SwiftShader is thirty
    // seconds alone and past the timeout beside seven other pages.
    let args: Vec<String> =
        if p.name.ends_with("overhead_shaped.ts") { vec!["empty".into(), "200".into()] } else { Vec::new() };
    on_its_own_with(ctx, p, verdict, &args)
}

/// A page that wants an adapter, run with Chromium's software WebGPU turned
/// on. The program's own `unavailable` line is the skip: a browser without
/// WebGPU is not a broken binding, and neither is a machine whose headless
/// process gets no adapter at all.
fn with_a_gpu(ctx: &Ctx, p: &Program, verdict: &str) -> Outcome {
    let out = match run_in_page_with(ctx, p, &[], &[("TSLLVM_WEBGPU_SOFTWARE", "1")]) {
        Ok(o) => o,
        Err(o) => return o,
    };
    let text = String::from_utf8_lossy(&out.stdout);
    if text.contains("webgpu page: unavailable") {
        return Outcome::Skip("this browser answered no WebGPU adapter".into());
    }
    if out.status != Some(0) {
        let said: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        let tail = said.iter().rev().take(6).rev().copied().collect::<Vec<_>>().join("\n");
        return Outcome::Fail(format!("exit {}\n{tail}", out.shell_status()));
    }
    if !text.lines().any(|l| l.contains(verdict)) {
        return Outcome::Fail(format!("`{verdict}` is not in the output\n{}", crate::build::head(&text, 6)));
    }
    Outcome::Pass(text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_string())
}

fn on_its_own_with(ctx: &Ctx, p: &Program, verdict: &str, args: &[String]) -> Outcome {
    let out = match run_in_page(ctx, p, args) {
        Ok(o) => o,
        Err(o) => return o,
    };
    let text = String::from_utf8_lossy(&out.stdout);
    if out.status != Some(0) {
        let fails: Vec<&str> = text.lines().filter(|l| l.starts_with("FAIL")).take(6).collect();
        // raylib's own log comes first and says nothing about a failure;
        // the program's verdict is at the end.
        let said: Vec<&str> = text.lines().filter(|l| !l.starts_with("INFO:") && !l.trim().is_empty()).collect();
        let tail = said.iter().rev().take(6).rev().copied().collect::<Vec<_>>().join("\n");
        let shown = if fails.is_empty() { tail } else { fails.join("\n") };
        return Outcome::Fail(format!("exit {}\n{shown}", out.shell_status()));
    }
    if !text.lines().any(|l| l.contains(verdict)) {
        return Outcome::Fail(format!("`{verdict}` is not in the output\n{}", crate::build::head(&text, 6)));
    }
    Outcome::Pass(text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").to_string())
}
