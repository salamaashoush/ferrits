//! The surface a program can reach, measured by asking the compiler.
//!
//! `crates/ferrits/src/api/` is not the whole surface, so a diff against it
//! reports gaps that are not there: `Array.prototype.map` and `flat` are built
//! with no row in the table because their result type comes from a callback,
//! `Math.PI` is a constant in the builder, and the global functions sit under
//! the empty surface. The oracle that cannot be wrong about this is the
//! compiler, so the ledger enumerates the surface out of the engines, writes
//! one probe program per member, runs `ferrits check` over it and reads the
//! answer.
//!
//! Three realms, one pipeline. The ECMAScript intrinsics and node's own API
//! are enumerated by `surface.mjs`, run under node and bun and unioned for the
//! language half because no one engine is the standard, and probed here. The
//! `ferrits:` namespace has no oracle but the compiler, so `table.rs` reads it
//! off the API table the gate already links and takes the table's own word for
//! what is built.
//!
//! Each surface is asked about before its members are, because a type that
//! does not exist here answers for all of them at once: `Temporal.Duration.prototype`
//! has 40 members and one reason, and counting that reason 40 times as missing
//! members would bury the ones that really are. A node module this compiler
//! does not implement answers for its members the same way.
//!
//! Every probe's answer is cached under the compiler's hash and the probe's
//! text, so a run against an unchanged compiler is seconds, and the output is
//! deterministic: sorted rows, no timestamps, the compiler's version and the
//! engine versions as provenance. `gate ledger` writes `docs/ledger.md`, the
//! JSON the site reads, and the counts into `docs/roadmap.md`; `gate ledger
//! --check` regenerates and fails where the committed JSON differs, which is
//! the `ledger` group.
//!
//! The provenance names no git commit. It used to name `HEAD`, which made the
//! `ledger` group unsatisfiable: writing the file and committing it moves
//! `HEAD` past the value just written, so the next run disagreed with the file
//! it had itself produced. What identifies the answer is the compiler and the
//! engines, both of which the documents still carry.
//!
//! A second axis is the WebAssembly targets. Every probed member the native
//! compiler builds is checked again under each of `WASM_TARGETS`, which is
//! the same `ferrits check` with a `--target`: what the target refuses it
//! refuses by the surface's name, which is read off the module rather than
//! linked, so the axis needs no wasi-sdk and answers the same on every
//! machine. The `ferrits:` realm is the table's word and is not on it.

mod editions;
mod probes;
mod report;
mod sync;
mod table;
mod verdicts;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use crate::cache::{Key, decode_output, encode_output};
use crate::ctx::Ctx;
use crate::proc::{Capture, Output, Stdin, command};
use verdicts::Verdict;

/// The triples every built member is checked under.
pub const WASM_TARGETS: [&str; 4] = ["wasm32-wasip1", "wasm32-wasip2", "wasm32-wasip3", "wasm32-wasip1-threads"];

/// What a target answered for a member the native build has.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TargetVerdict {
    Built,
    /// Refused by name, with the reason after `--target <triple>:`.
    Refused(String),
    /// Anything else, which is a bug: a member the native build has and
    /// the target neither builds nor refuses by name.
    Failed(String),
}

/// One member of the surface and the compiler's answer for it.
#[derive(Clone, Debug)]
pub struct Row {
    /// `ecmascript`, `web`, `node` or `ferrits`.
    pub realm: &'static str,
    /// The section a row is reported under: the intrinsic, the module, the
    /// global's name.
    pub group: String,
    pub surface: String,
    pub name: String,
    pub kind: String,
    pub verdict: Verdict,
    pub reason: String,
    pub edition: Option<u16>,
    pub proposal: Option<&'static str>,
    pub engines: Vec<String>,
    /// `probe`, `table` or `package`: how the verdict was reached.
    pub source: &'static str,
    /// What each of `WASM_TARGETS` answered, for a probed member the native
    /// build has; empty otherwise.
    pub targets: BTreeMap<&'static str, TargetVerdict>,
}

/// A member as the enumerator reported it.
#[derive(Clone, Debug)]
struct Member {
    realm: String,
    surface: String,
    name: String,
    kind: String,
    symbol: bool,
    callable_module: bool,
    engines: Vec<String>,
}

const SURFACE_JS: &str = include_str!("surface.mjs");

/// How many times a probe may be rewritten from the error the last one got.
const ROUNDS: usize = 2;

/// The modules whose implementation is TypeScript under `lib/`, where a
/// refusal is a throw rather than a compile error, so the probe is run too.
const LIB_MODULES: &[&str] = &["node:test", "node:timers/promises", "node:stream/consumers"];

/// The globals that are Web standards rather than node's own, so the page can
/// group them as the Web API surface. Everything else node adds beside the
/// language (`process`, `Buffer`, `console`, `setImmediate`) is node's.
const WEB_GLOBALS: &[&str] = &[
    "URL", "URLSearchParams", "URLPattern", "fetch", "Headers", "Request", "Response", "FormData", "Blob",
    "File", "TextEncoder", "TextDecoder", "TextEncoderStream", "TextDecoderStream", "ReadableStream",
    "ReadableStreamDefaultReader", "ReadableStreamBYOBReader", "ReadableStreamBYOBRequest",
    "ReadableByteStreamController", "ReadableStreamDefaultController", "WritableStream",
    "WritableStreamDefaultController", "WritableStreamDefaultWriter", "TransformStream",
    "TransformStreamDefaultController", "ByteLengthQueuingStrategy", "CountQueuingStrategy",
    "CompressionStream", "DecompressionStream", "AbortController", "AbortSignal", "Event", "EventTarget",
    "CustomEvent", "MessageEvent", "CloseEvent", "ErrorEvent", "MessageChannel", "MessagePort",
    "BroadcastChannel", "WebSocket", "EventSource", "DOMException", "QuotaExceededError", "Performance",
    "PerformanceEntry", "PerformanceMark", "PerformanceMeasure", "PerformanceObserver",
    "PerformanceObserverEntryList", "PerformanceResourceTiming", "performance", "crypto", "Crypto",
    "CryptoKey", "SubtleCrypto", "WebAssembly", "Navigator", "navigator", "Storage", "localStorage",
    "sessionStorage", "setTimeout", "clearTimeout", "setInterval", "clearInterval", "atob", "btoa",
    "reportError",
];

/// The ledger this machine writes and checks.
///
/// One per operating system, because the members are enumerated out of the
/// node running here and node's surface is not the same everywhere: a Mac has
/// `fs.lchmod` and `fs.constants.O_SYMLINK`, and its `os.constants` and
/// `process.config.variables` differ, so no Mac can reproduce a Linux ledger.
/// Linux's is the one the site reads and `docs/` counts.
fn json_name() -> String {
    match std::env::consts::OS {
        "linux" => "site/src/data/ledger.json".to_string(),
        os => format!("site/src/data/ledger.{os}.json"),
    }
}

/// The `ledger` group: one check, that this machine's ledger is what the
/// compiler answers now. It fails naming the command that rewrites it rather
/// than writing into the tree itself.
pub fn checks(ctx: &Ctx) -> Vec<crate::sched::Check> {
    let _ = ctx;
    let name = json_name();
    let title = format!("{name} is what the compiler answers today");
    vec![crate::sched::Check::new("ledger", title, move |ctx| {
        let ledger = measure(ctx);
        let json = report::json(&ledger);
        let on_disk = std::fs::read_to_string(ctx.root.join(&name)).unwrap_or_default();
        if on_disk == json {
            crate::sched::Outcome::Pass(format!("{} rows agree", ledger.rows.len()))
        } else {
            crate::sched::Outcome::Fail("the committed ledger differs from what the compiler answers; run `just ledger`".to_string())
        }
    })]
}

pub fn main(ctx: &Ctx, args: &[String]) -> bool {
    let check_only = args.iter().any(|a| a == "--check");
    let ledger = measure(ctx);
    let json = report::json(&ledger);
    let name = json_name();
    let json_path = ctx.root.join(&name);
    if check_only {
        let on_disk = std::fs::read_to_string(&json_path).unwrap_or_default();
        if on_disk == json {
            println!("ledger: {} rows, and {name} agrees", ledger.rows.len());
            return true;
        }
        eprintln!("ledger: {name} is not what the compiler answers now; run `just ledger`");
        return false;
    }
    write(&json_path, &json);
    if std::env::consts::OS != "linux" {
        println!("{} members; wrote {name}", ledger.rows.len());
        return true;
    }
    let md_path = ctx.root.join("docs/ledger.md");
    write(&md_path, &report::markdown(&ledger));
    let roadmap = ctx.root.join("docs/roadmap.md");
    match sync::into(&roadmap, &ledger) {
        Ok(true) => println!("wrote the counts into docs/roadmap.md"),
        Ok(false) => eprintln!("ledger: docs/roadmap.md has no `{}` block to write into", sync::ANCHOR),
        Err(e) => {
            eprintln!("ledger: {e}");
            return false;
        }
    }
    let counts = ledger.counts(None);
    println!(
        "{} members: {}",
        ledger.rows.len(),
        Verdict::ALL.iter().map(|v| format!("{} {}", counts.get(v).copied().unwrap_or(0), v.word())).collect::<Vec<_>>().join(", ")
    );
    println!("wrote docs/ledger.md and site/src/data/ledger.json");
    true
}

fn write_bytes(path: &Path, bytes: &[u8]) {
    if let Err(e) = std::fs::write(path, bytes) {
        eprintln!("ledger: writing {}: {e}", path.display());
    }
}

fn write(path: &Path, text: &str) {
    if let Some(d) = path.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(path, text) {
        crate::fatal(&format!("writing {}: {e}", path.display()));
    }
}

/// Everything the ledger measured, with its provenance.
pub struct Ledger {
    pub rows: Vec<Row>,
    pub engines: Vec<String>,
    pub compiler_version: String,
}

impl Ledger {
    /// Built, refused and failed under a target, over the members on the
    /// axis.
    pub fn target_counts(&self, triple: &str) -> (usize, usize, usize) {
        let mut c = (0, 0, 0);
        for r in &self.rows {
            match r.targets.get(triple) {
                Some(TargetVerdict::Built) => c.0 += 1,
                Some(TargetVerdict::Refused(_)) => c.1 += 1,
                Some(TargetVerdict::Failed(_)) => c.2 += 1,
                None => {}
            }
        }
        c
    }

    pub fn counts(&self, realm: Option<&str>) -> BTreeMap<Verdict, usize> {
        let mut c = BTreeMap::new();
        for r in &self.rows {
            if realm.is_none_or(|x| x == r.realm) {
                *c.entry(r.verdict).or_insert(0) += 1;
            }
        }
        c
    }
}

// ------------------------------------------------------------- enumeration

/// Runs `surface.mjs` under every engine, once with `--experimental-ffi`
/// under node for the module that flag adds, and unions the members.
fn enumerate(ctx: &Ctx) -> (Vec<String>, Vec<Member>) {
    let dir = ctx.scratch.dir("ledger-surface");
    let script = dir.join("surface.mjs");
    write(&script, SURFACE_JS);

    let mut engines: Vec<String> = Vec::new();
    let mut members: BTreeMap<(String, String), Member> = BTreeMap::new();

    let mut runs: Vec<(PathBuf, Vec<&str>)> = vec![
        (ctx.node.tool.path.clone(), vec!["--no-warnings"]),
        (ctx.node.tool.path.clone(), vec!["--no-warnings", "--experimental-ffi"]),
    ];
    if let Some(bun) = &ctx.bun {
        runs.push((bun.path.clone(), vec![]));
    }
    for (exe, flags) in runs {
        let mut cmd = command(&exe);
        cmd.args(&flags).arg(&script).current_dir(&ctx.root);
        let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Split, Duration::from_secs(120));
        if !out.ok() {
            if flags.contains(&"--experimental-ffi") {
                continue;
            }
            crate::fatal(&format!("{} could not enumerate the surface:\n{}", exe.display(), out.stderr_str()));
        }
        let doc: serde_json::Value = match serde_json::from_slice(&out.stdout) {
            Ok(d) => d,
            Err(e) => crate::fatal(&format!("{}: the surface is not JSON: {e}", exe.display())),
        };
        let engine = doc["engine"].as_str().unwrap_or("").to_string();
        let short = engine.split(' ').next().unwrap_or("").to_string();
        if !engines.contains(&engine) {
            engines.push(engine.clone());
        }
        for m in doc["members"].as_array().into_iter().flatten() {
            let surface = m["surface"].as_str().unwrap_or("").to_string();
            let name = m["name"].as_str().unwrap_or("").to_string();
            let entry = members.entry((surface.clone(), name.clone())).or_insert_with(|| Member {
                realm: m["realm"].as_str().unwrap_or("ecmascript").to_string(),
                surface,
                name,
                kind: m["kind"].as_str().unwrap_or("method").to_string(),
                symbol: m["symbol"].as_bool().unwrap_or(false),
                callable_module: m["callable_module"].as_bool().unwrap_or(false),
                engines: Vec::new(),
            });
            if !entry.engines.contains(&short) {
                entry.engines.push(short.clone());
            }
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    (engines, members.into_values().collect())
}

// ------------------------------------------------------------------ probing

/// `ferrits check` over a probe, cached under the compiler and the source.
/// Answers whether it compiled and what it said.
fn probe(ctx: &Ctx, surface: &str, source: &str, run: bool) -> (bool, String) {
    let key = Key::of(&(ctx.compiler_id, source, run, 1u8));
    if ctx.use_cache
        && let Some(bytes) = ctx.cache.get("ledger", key)
        && let Some(out) = decode_output(&bytes)
    {
        return (out.ok(), out.stdout_str());
    }
    let dir = ctx.scratch.dir("ledger-probe");
    let path = dir.join("probe.ts");
    write(&path, source);
    for (name, bytes) in probes::files(surface) {
        write_bytes(&dir.join(name), bytes);
    }
    let mut cmd = ctx.ferrits_bare();
    cmd.current_dir(&dir).arg("check").arg(&path);
    let mut out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(120));
    let mut ok = out.ok() && !out.stdout_str().contains("error:");
    if ok && run {
        let mut cmd = ctx.ferrits_bare();
        cmd.current_dir(&dir).arg("run").arg(&path);
        let ran = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(300));
        let text = ran.stdout_str();
        if let Some(sentence) = verdicts::is_declared_throw(&text) {
            ok = false;
            out = Output { status: Some(1), stdout: format!("error: {sentence}\n").into_bytes(), ..Output::default() };
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
    let stored = Output { status: Some(i32::from(!ok)), stdout: out.stdout.clone(), ..Output::default() };
    ctx.cache.put("ledger", key, &encode_output(&stored));
    (ok, out.stdout_str())
}

/// The same probe under a WebAssembly target, cached the same way. A
/// refusal is read off the compiler's own sentence, which names the triple.
fn probe_target(ctx: &Ctx, surface: &str, source: &str, triple: &'static str) -> TargetVerdict {
    let key = Key::of(&(ctx.compiler_id, source, triple, 2u8));
    let text = if ctx.use_cache
        && let Some(bytes) = ctx.cache.get("ledger", key)
        && let Some(out) = decode_output(&bytes)
    {
        if out.ok() {
            return TargetVerdict::Built;
        }
        out.stdout_str()
    } else {
        let dir = ctx.scratch.dir("ledger-target");
        let path = dir.join("probe.ts");
        write(&path, source);
        for (name, bytes) in probes::files(surface) {
            write_bytes(&dir.join(name), bytes);
        }
        let mut cmd = ctx.ferrits_bare();
        cmd.current_dir(&dir).arg("check").arg("--target").arg(triple).arg(&path);
        let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(120));
        let _ = std::fs::remove_dir_all(&dir);
        let ok = out.ok() && !out.stdout_str().contains("error:");
        let stored = Output { status: Some(i32::from(!ok)), stdout: out.stdout.clone(), ..Output::default() };
        ctx.cache.put("ledger", key, &encode_output(&stored));
        if ok {
            return TargetVerdict::Built;
        }
        out.stdout_str()
    };
    let prefix = format!("--target {triple}: ");
    match text.lines().find_map(|l| l.split_once(&prefix).map(|(_, why)| why.trim().to_string())) {
        Some(why) => TargetVerdict::Refused(why),
        None => TargetVerdict::Failed(verdicts::first_error(&text)),
    }
}

/// Why a whole surface is out of reach, where it is: the module is not
/// implemented, or the receiver cannot be built.
enum Absent {
    Module(String),
    Type(String),
}

fn check_surfaces(ctx: &Ctx, members: &[Member], receivers: &BTreeMap<&str, &str>) -> BTreeMap<String, Absent> {
    let surfaces: BTreeSet<&str> = members.iter().map(|m| m.surface.as_str()).collect();
    let list: Vec<&str> = surfaces.into_iter().collect();
    let results: Mutex<BTreeMap<String, Absent>> = Mutex::new(BTreeMap::new());
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..ctx.jobs.max(1) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(surface) = list.get(i) else { break };
                    let Some(src) = probes::surface_probe(surface, receivers) else { continue };
                    let (ok, text) = probe(ctx, surface, &src, false);
                    if ok {
                        continue;
                    }
                    let why = verdicts::first_error(&text);
                    let verdict = verdicts::classify(&text);
                    // A receiver's probe builds the receiver, so any failure is
                    // the type's. A static probe calls a member that cannot
                    // exist, so only a `no-type` or `no-module` answer is about
                    // the surface; `undeclared` there is the surface saying it
                    // is present and has never heard of that one.
                    let absent = if receivers.contains_key(surface) {
                        Some(Absent::Type(why))
                    } else if verdict == Verdict::NoModule {
                        Some(Absent::Module(why))
                    } else if verdict == Verdict::NoType {
                        Some(Absent::Type(why))
                    } else {
                        None
                    };
                    if let Some(a) = absent
                        && let Ok(mut r) = results.lock()
                    {
                        r.insert((*surface).to_string(), a);
                    }
                }
            });
        }
    });
    let mut out = results.into_inner().unwrap_or_default();
    // A class surface inherits its module's absence.
    let modules: Vec<(String, String)> = out
        .iter()
        .filter_map(|(s, a)| match a {
            Absent::Module(w) => Some((s.clone(), w.clone())),
            Absent::Type(_) => None,
        })
        .collect();
    for surface in &list {
        for (module, why) in &modules {
            if surface != module && probes::module_of(surface) == Some(module.as_str()) {
                out.entry((*surface).to_string()).or_insert_with(|| Absent::Module(why.clone()));
            }
        }
    }
    out
}

/// The verdict, its reason, and for a member that is built the probe that
/// built it, which the WebAssembly axis checks again.
type Answer = (Verdict, String, Option<String>);

fn check_member(ctx: &Ctx, m: &Member, receivers: &BTreeMap<&str, &str>) -> Answer {
    let surface = m.surface.as_str();
    let run = probes::module_of(surface).is_some_and(|mo| LIB_MODULES.contains(&mo));

    if let Some(src) = probes::custom_probe(surface, &m.name) {
        let (ok, text) = probe(ctx, surface, &src, run);
        return if ok {
            (Verdict::Built, String::new(), Some(src))
        } else {
            (verdicts::classify(&text), verdicts::first_error(&text), None)
        };
    }

    if m.symbol {
        let inner = m.name.strip_prefix("Symbol(").and_then(|s| s.strip_suffix(')')).unwrap_or(&m.name);
        if surface == "Symbol" {
            let src = format!("const v = {inner};\nconsole.log(typeof v);\n");
            let (ok, text) = probe(ctx, surface, &src, false);
            return if ok {
                (Verdict::Built, String::new(), Some(src))
            } else {
                (verdicts::classify(&text), verdicts::first_error(&text), None)
            };
        }
        let Some(holder) = probes::symbol_holder(surface, receivers) else {
            return (Verdict::Unclear, "no receiver could be written for this surface".to_string(), None);
        };
        let mut stmts = vec![format!("const v = {holder}[{inner}];")];
        if inner == "Symbol.iterator" {
            stmts.push(format!("{holder}[{inner}]();"));
            stmts.push(format!("for (const _x of {holder}) {{}}"));
        } else if inner == "Symbol.asyncIterator" {
            stmts.push(format!("{holder}[{inner}]();"));
            stmts.push(format!("async function _p() {{ for await (const _x of {holder}) {{}} }}"));
        } else if inner == "Symbol.dispose" {
            stmts.push(format!("{holder}[{inner}]();"));
            stmts.push(format!("{{ using _d = {holder}; }}"));
        }
        let mut best: Option<Verdict> = None;
        let mut why = String::new();
        for stmt in stmts {
            let src = probes::program(surface, &stmt);
            let (ok, text) = probe(ctx, surface, &src, false);
            if ok {
                return (Verdict::Built, String::new(), Some(src));
            }
            let v = verdicts::classify(&text);
            let b = Verdict::better(best, v);
            if best != Some(b) {
                why = verdicts::first_error(&text);
            }
            best = Some(b);
            if v == Verdict::Declared {
                break;
            }
        }
        return (best.unwrap_or(Verdict::Unclear), why, None);
    }

    if m.callable_module {
        // `test("n", () => {})` or `new EventEmitter()`: the module itself,
        // called or constructed through a default import.
        let module = surface;
        let mut best: Option<Verdict> = None;
        let mut why = String::new();
        for args in probes::first_round(surface, "") {
            let joined = args.join(", ");
            let src = format!("import called from \"{module}\";\ncalled({joined});\nconsole.log(\"probed\");\n");
            let (ok, text) = probe(ctx, surface, &src, run);
            if ok {
                return (Verdict::Built, String::new(), Some(src));
            }
            if text.contains("a constructor must be invoked with") {
                let new_src =
                    format!("import called from \"{module}\";\nnew called({joined});\nconsole.log(\"probed\");\n");
                let (ok2, _) = probe(ctx, surface, &new_src, run);
                if ok2 {
                    return (Verdict::Built, String::new(), Some(new_src));
                }
            }
            let v = verdicts::classify(&text);
            if Verdict::better(best, v) != best.unwrap_or(v) || best.is_none() {
                best = Some(Verdict::better(best, v));
                why = verdicts::first_error(&text);
            }
        }
        return (best.unwrap_or(Verdict::Unclear), why, None);
    }

    let Some(target) = probes::target_of(surface, &m.name, receivers) else {
        let why = if surface.ends_with(".prototype") {
            "no receiver could be written for this surface"
        } else {
            "no probe could be written for this name"
        };
        return (Verdict::Unclear, why.to_string(), None);
    };

    let pascal_accessor = m.kind == "accessor"
        && surface.starts_with("node:")
        && m.name.starts_with(|c: char| c.is_ascii_uppercase())
        && m.name.chars().any(|c| c.is_ascii_lowercase());
    let looks_like_class =
        (surface == "globals" && receivers.contains_key(format!("{}.prototype", m.name).as_str())) || pascal_accessor;
    if m.kind == "class" || looks_like_class {
        // A class is reached by constructing one, by its prototype's receiver,
        // or (for callback-only classes like `Http2ServerRequest`) by an
        // `instanceof` check inside that prototype's wrapper.
        let proto = if surface == "globals" { format!("{}.prototype", m.name) } else { format!("{surface}.{}.prototype", m.name) };
        let mut candidates: Vec<String> = Vec::new();
        if pascal_accessor {
            candidates.push(format!("const v = {target};"));
        }
        if let Some(args) = probes::exact(surface, &m.name) {
            candidates.push(format!("new {target}({});", args.join(", ")));
        }
        if let Some(recv) = receivers.get(proto.as_str()) {
            if surface == "globals" || recv.contains(&m.name) {
                candidates.push(format!("const v = {recv};"));
            }
            candidates.push(format!("const v = ({recv}) instanceof {target};"));
        }
        if let Some((template, recv)) = probes::wrapper(&proto) {
            candidates.push(template.replace("{stmt}", &format!("const v = {recv} instanceof {target};")));
        }
        let p = probes::palette(surface);
        for n in 0..=p.len().min(2) {
            candidates.push(format!("new {target}({});", p[..n].join(", ")));
        }
        let mut best: Option<Verdict> = None;
        let mut why = String::new();
        for stmt in candidates {
            let src = probes::program(surface, &stmt);
            let (ok, text) = probe(ctx, surface, &src, false);
            if ok {
                return (Verdict::Built, String::new(), Some(src));
            }
            let v = verdicts::classify(&text);
            let b = Verdict::better(best, v);
            if best != Some(b) {
                why = verdicts::first_error(&text);
            }
            best = Some(b);
            if v == Verdict::Declared {
                break;
            }
        }
        return (best.unwrap_or(Verdict::Unclear), why, None);
    }

    let mut best: Option<Verdict> = None;
    let mut why = String::new();
    if m.kind == "value" || m.kind == "accessor" {
        let src = probes::program(surface, &format!("const v = {target};"));
        let (ok, text) = probe(ctx, surface, &src, false);
        if ok {
            return (Verdict::Built, String::new(), Some(src));
        }
        best = Some(verdicts::classify(&text));
        why = verdicts::first_error(&text);
        if text.contains("cannot declare a variable of type void") {
            let expr_src = probes::program(surface, &format!("{target};"));
            let (ok2, text2) = probe(ctx, surface, &expr_src, false);
            if ok2 {
                return (Verdict::Built, String::new(), Some(expr_src));
            }
            let v2 = verdicts::classify(&text2);
            let b = Verdict::better(best, v2);
            if best != Some(b) {
                why = verdicts::first_error(&text2);
            }
            best = Some(b);
        }
        if best == Some(Verdict::Declared) || m.kind == "value" {
            return (best.unwrap_or(Verdict::Unclear), why, None);
        }
    }

    let mut tried: Vec<Vec<String>> = Vec::new();
    let mut pending = probes::first_round(surface, &m.name);
    for _ in 0..=ROUNDS {
        if pending.is_empty() {
            break;
        }
        let mut last_error = String::new();
        for args in std::mem::take(&mut pending) {
            let stmt = format!("{target}({});", args.join(", "));
            let src = probes::program(surface, &stmt);
            let (ok, text) = probe(ctx, surface, &src, run);
            if ok {
                return (Verdict::Built, String::new(), Some(src));
            }
            tried.push(args);
            let v = verdicts::classify(&text);
            let b = Verdict::better(best, v);
            // The reason is the most informative verdict's, and for a member
            // that stays unclear the latest error, which is the one the last
            // rewrite was answering.
            if best != Some(b) || b == Verdict::Unclear {
                why = verdicts::first_error(&text);
            }
            best = Some(b);
            if v == Verdict::Declared {
                return (Verdict::Declared, why, None);
            }
            if v == Verdict::Unclear {
                last_error = text;
            }
        }
        if !last_error.is_empty() {
            pending = probes::next_round(surface, &last_error, &tried);
        }
    }
    (best.unwrap_or(Verdict::Unclear), why, None)
}

fn realm_of(m: &Member) -> &'static str {
    if m.realm == "ecmascript" {
        return "ecmascript";
    }
    if m.surface.starts_with("node:") {
        return "node";
    }
    let base = if m.surface == "globals" { m.name.as_str() } else { m.surface.split('.').next().unwrap_or("") };
    if WEB_GLOBALS.contains(&base) { "web" } else { "node" }
}

fn group_of(m: &Member) -> String {
    if m.realm == "ecmascript" {
        let head = m.surface.strip_suffix(".prototype").unwrap_or(&m.surface);
        return if head.is_empty() { "globals".to_string() } else { head.to_string() };
    }
    if m.surface == "globals" {
        return "globals".to_string();
    }
    m.surface.split('.').next().unwrap_or(&m.surface).to_string()
}

fn qualified(m: &Member) -> String {
    if m.surface.is_empty() { m.name.clone() } else { format!("{}.{}", m.surface, m.name) }
}

pub fn measure(ctx: &Ctx) -> Ledger {
    let receivers = probes::receivers();
    let (engines, members) = enumerate(ctx);
    let absent = check_surfaces(ctx, &members, &receivers);

    let results: Mutex<Vec<Option<Answer>>> = Mutex::new(vec![None; members.len()]);
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..ctx.jobs.max(1) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(m) = members.get(i) else { break };
                    let answer = match absent.get(&m.surface) {
                        Some(Absent::Module(why)) => (Verdict::NoModule, why.clone(), None),
                        Some(Absent::Type(why)) => (Verdict::NoType, why.clone(), None),
                        None => check_member(ctx, m, &receivers),
                    };
                    if let Ok(mut r) = results.lock() {
                        r[i] = Some(answer);
                    }
                }
            });
        }
    });
    let results = results.into_inner().unwrap_or_default();

    // The WebAssembly axis: every probe that built, once more under each
    // target. The same probe text, so a member's answer is about the target
    // and nothing else.
    let built: Vec<(usize, &str, String)> = members
        .iter()
        .zip(&results)
        .enumerate()
        .filter_map(|(i, (m, a))| a.as_ref().and_then(|(_, _, src)| src.as_ref().map(|s| (i, m.surface.as_str(), s.clone()))))
        .collect();
    let work: Vec<(usize, &str, &str, &'static str)> =
        built.iter().flat_map(|(i, surface, src)| WASM_TARGETS.iter().map(move |t| (*i, *surface, src.as_str(), *t))).collect();
    let targets: Mutex<Vec<BTreeMap<&'static str, TargetVerdict>>> = Mutex::new(vec![BTreeMap::new(); members.len()]);
    let next = AtomicUsize::new(0);
    std::thread::scope(|s| {
        for _ in 0..ctx.jobs.max(1) {
            s.spawn(|| {
                loop {
                    let j = next.fetch_add(1, Ordering::Relaxed);
                    let Some((i, surface, src, triple)) = work.get(j) else { break };
                    let v = probe_target(ctx, surface, src, triple);
                    if let Ok(mut t) = targets.lock() {
                        t[*i].insert(triple, v);
                    }
                }
            });
        }
    });
    let targets = targets.into_inner().unwrap_or_default();

    let mut rows: Vec<Row> = Vec::new();
    for ((m, answer), targets) in members.iter().zip(results).zip(targets) {
        let (verdict, reason, _) = answer.unwrap_or((Verdict::Unclear, "the probe was never run".to_string(), None));
        let (edition, proposal) = match editions::edition_of(&qualified(m)) {
            Some((y, p)) => (Some(y), Some(p)),
            None => (None, None),
        };
        rows.push(Row {
            realm: realm_of(m),
            group: group_of(m),
            surface: m.surface.clone(),
            name: m.name.clone(),
            kind: m.kind.clone(),
            verdict,
            reason,
            edition: if m.realm == "ecmascript" { edition } else { None },
            proposal: if m.realm == "ecmascript" { proposal } else { None },
            engines: m.engines.clone(),
            source: "probe",
            targets,
        });
    }

    // The language itself, which no member probe sees: one program per
    // feature the editions added. A feature the compiler refuses is a
    // compile error naming it, the same as a member.
    for (edition, feature, name, src) in editions::SYNTAX {
        let (ok, text) = probe(ctx, "(syntax)", src, false);
        let (verdict, reason) =
            if ok { (Verdict::Built, String::new()) } else { (verdicts::classify(&text), verdicts::first_error(&text)) };
        rows.push(Row {
            realm: "ecmascript",
            group: "(syntax)".to_string(),
            surface: "(syntax)".to_string(),
            name: (*name).to_string(),
            kind: "syntax".to_string(),
            verdict,
            reason,
            edition: Some(*edition),
            proposal: Some(feature),
            engines: Vec::new(),
            source: "probe",
            targets: BTreeMap::new(),
        });
    }

    rows.extend(table::rows(&ctx.root));
    rows.sort_by(|a, b| (a.realm, &a.group, &a.surface, &a.name).cmp(&(b.realm, &b.group, &b.surface, &b.name)));

    Ledger { rows, engines, compiler_version: version(ctx) }
}

fn version(ctx: &Ctx) -> String {
    let mut cmd = ctx.ferrits_bare();
    cmd.arg("--version");
    let out = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(30));
    out.stdout_str().trim().to_string()
}
