//! Compiling a program and running what came out, each remembered.
//!
//! A build is keyed on the compiler, the toolchain, the source closure and
//! the flags, so a second run against the same compiler pays no link. A run
//! is keyed on the bytes of the binary and what it was fed, so a compiler
//! change that leaves a program's binary identical leaves its result known
//! without running it. Builds are reproducible here by gate, which is what
//! makes that second key mean anything.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::cache::{Key, decode_output, encode_output, hash_file};
use crate::ctx::{Ctx, Stats};
use crate::proc::{Capture, Output, Stdin};
use crate::program::Program;

#[derive(Clone, Debug)]
pub struct Artifact {
    pub exe: PathBuf,
    /// The hash of the binary's bytes.
    pub hash: u64,
}

/// A flag that decides the optimisation level for itself, so the profile's
/// `--release` is not added in front of it. `--sanitize` and `--tsan` under
/// `--release` link the whole runtime through LTO on every build, 42 seconds
/// a program against 0.4, and find nothing the `-O1` build does not.
fn owns_level(flags: &[&str]) -> bool {
    flags.iter().any(|f| {
        matches!(*f, "--release" | "--sanitize" | "--tsan") || f.starts_with("-O") || f.starts_with("--lto")
    })
}

/// The flags a build is keyed and run with: the check's own, with the
/// profile's level in front unless the check chose one.
pub fn flags_for(ctx: &Ctx, flags: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    if !owns_level(flags) {
        v.extend(ctx.opt_flags().iter().map(|s| (*s).to_string()));
    }
    v.extend(flags.iter().map(|s| (*s).to_string()));
    v
}

fn build_key(ctx: &Ctx, program: &Program, flags: &[String]) -> Key {
    // A WebAssembly build goes through wasi-sdk's clang rather than this
    // machine's, so that is the toolchain its key names.
    let wasm = flags.iter().any(|f| f.starts_with("wasm32"));
    let toolchain = match (&ctx.wasi_sdk, wasm) {
        (Some(sdk), true) => &sdk.version,
        _ => &ctx.clang.version,
    };
    Key::of(&("build", ctx.compiler_id, toolchain, program.closure, flags))
}

/// Compiles the program, or returns the compiler's message.
pub fn build(ctx: &Ctx, program: &Program, flags: &[&str]) -> Result<Artifact, String> {
    let flags = flags_for(ctx, flags);
    let key = build_key(ctx, program, &flags);
    let cell = {
        let mut map = match ctx.builds.lock() {
            Ok(m) => m,
            Err(e) => e.into_inner(),
        };
        Arc::clone(map.entry(key).or_insert_with(|| Arc::new(OnceLock::new())))
    };
    cell.get_or_init(|| build_uncached(ctx, program, &flags, key)).clone()
}

fn build_uncached(ctx: &Ctx, program: &Program, flags: &[String], key: Key) -> Result<Artifact, String> {
    if ctx.use_cache {
        let hash = ctx.cache.get("exehash", key).and_then(|b| String::from_utf8(b).ok()).and_then(|s| u64::from_str_radix(s.trim(), 16).ok());
        if let (Some(exe), Some(hash)) = (ctx.cache.find("exe", key), hash) {
            Stats::bump(&ctx.stats.builds_cached);
            return Ok(Artifact { exe, hash });
        }
        if let Some(msg) = ctx.cache.get("buildfail", key) {
            Stats::bump(&ctx.stats.builds_cached);
            return Err(String::from_utf8_lossy(&msg).into_owned());
        }
    }
    Stats::bump(&ctx.stats.builds);
    let out = ctx.scratch.path("exe");
    let mut cmd = ctx.ferrits_bare();
    cmd.args(flags).arg(&program.path).arg("-o").arg(&out);
    let result = ctx.run_for(&mut cmd, Stdin::Null, Capture::Merged, Duration::from_secs(600));
    if !result.ok() {
        let msg = if result.timed_out {
            "the compiler did not finish in 600s".to_string()
        } else {
            result.stdout_str()
        };
        if ctx.use_cache && !result.timed_out {
            ctx.cache.put("buildfail", key, msg.as_bytes());
        }
        return Err(msg);
    }
    let Some(hash) = hash_file(&out) else {
        return Err(format!("the compiler exited 0 and wrote no {}", out.display()));
    };
    let exe = if ctx.use_cache {
        ctx.cache.put("exehash", key, format!("{hash:x}").as_bytes());
        ctx.cache.keep("exe", key, &out)
    } else {
        out
    };
    Ok(Artifact { exe, hash })
}

/// What a run is fed and told, all of which its answer depends on.
pub struct RunSpec<'a> {
    pub args: &'a [String],
    pub stdin: Option<&'a [u8]>,
    pub env: &'a [(String, String)],
    pub cwd: Option<&'a Path>,
    pub timeout: Duration,
    /// The command the binary is handed to rather than run as, with its
    /// own arguments: an engine for a WebAssembly build. Empty for a
    /// native one. The binary goes after it, then `args`, which the engine
    /// hands to the program as they are.
    pub launcher: &'a [String],
    /// Standard error kept apart from standard output, for a comparison
    /// whose reference has only the one: the `audio` group's page captures
    /// what a program logs, and what its console reports goes nowhere the
    /// harness reads.
    pub split: bool,
}

impl Default for RunSpec<'_> {
    fn default() -> Self {
        RunSpec {
            args: &[],
            stdin: None,
            env: &[],
            cwd: None,
            timeout: Duration::from_secs(60),
            launcher: &[],
            split: false,
        }
    }
}

/// Runs the binary, or answers from the last time these bytes ran on this
/// input. Both streams in one, in write order, which is what every
/// comparison here is of.
/// What a file argument is, as one number: its bytes where it is small
/// enough to read, its length and modification time otherwise, and zero for
/// an argument that names no file, which is most of them.
fn input_stamp(path: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let Ok(meta) = std::fs::metadata(path) else { return 0 };
    if !meta.is_file() {
        return 0;
    }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    if meta.len() <= 1 << 20
        && let Ok(bytes) = std::fs::read(path)
    {
        bytes.hash(&mut h);
        return h.finish();
    }
    meta.len().hash(&mut h);
    if let Ok(t) = meta.modified() {
        t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0).hash(&mut h);
    }
    h.finish()
}

///
/// One run of a program at a time, whichever build of it: the fixtures
/// write files beside themselves and in the working directory, and two
/// builds of `file_streams.ts` running at once found each other's
/// directory half made. Different programs still run together.
pub fn run(ctx: &Ctx, program: &Program, art: &Artifact, spec: &RunSpec<'_>) -> Output {
    // An argument that names a file is an input to the run, so the answer
    // cached against it is only good while that file is what it was. `wc.ts`
    // is handed the project's `justfile`, which grows with the project, and
    // the `rc` group compared a run cached before an edit against one made
    // after it: 220 lines against 225, reported as the counting disagreeing
    // with itself.
    //
    // A variable naming a file is the same, and the one that mattered is a
    // library the program loads: `FERRITS_DAWN_LIBRARY` rebuilt with a change
    // to how it presents answered every WebGPU and canvas fixture from runs
    // made against the library it replaced.
    let inputs: Vec<u64> = spec
        .args
        .iter()
        .map(String::as_str)
        .chain(spec.env.iter().map(|(_, v)| v.as_str()))
        .map(|a| input_stamp(Path::new(a)))
        .collect();
    let key = Key::of(&("run", ctx.execution_context, art.hash, spec.args, &inputs, spec.stdin, spec.env, spec.cwd.map(Path::to_path_buf), spec.launcher, spec.split));
    if ctx.use_cache
        && let Some(bytes) = ctx.cache.get("run", key)
        && let Some(o) = decode_output(&bytes)
    {
        Stats::bump(&ctx.stats.runs_cached);
        return o;
    }
    Stats::bump(&ctx.stats.runs);
    let _one_at_a_time = ctx.program_lock(&program.path);
    let mut cmd = match spec.launcher.split_first() {
        Some((engine, engine_args)) => {
            let mut c = crate::proc::command(engine);
            c.args(engine_args).arg(&art.exe);
            c
        }
        None => crate::proc::command(&art.exe),
    };
    cmd.current_dir(spec.cwd.unwrap_or(&ctx.root)).args(spec.args);
    for (k, v) in spec.env {
        cmd.env(k, v);
    }
    let stdin = match spec.stdin {
        Some(b) => Stdin::Bytes(b),
        None => Stdin::Null,
    };
    let capture = if spec.split { Capture::Split } else { Capture::Merged };
    let mut out = ctx.run_for(&mut cmd, stdin, capture, spec.timeout);
    // A binary that could not be started at all is the gate's failure, not
    // the program's, and says so where the comparison will show it.
    if out.status == Some(127) && !out.stderr.is_empty() {
        out.stdout = out.stderr.clone();
        return out;
    }
    // A run that was killed at the limit is not an answer about the program
    // and is not kept; neither is one large enough to be a mistake.
    if ctx.use_cache && !out.timed_out && out.stdout.len() < 32 << 20 {
        ctx.cache.put("run", key, &encode_output(&out));
    }
    out
}

/// The program's IR as text, at the profile's level. Not cached: the front
/// end answers in milliseconds.
pub fn emit(ctx: &Ctx, program: &Program, flags: &[&str]) -> Result<String, String> {
    let flags = flags_for(ctx, flags);
    let mut cmd = ctx.ferrits_bare();
    cmd.arg("build").args(&flags).arg("--emit=llvm-ir").arg(&program.path);
    let out = ctx.run(&mut cmd, Stdin::Null, Capture::Split);
    if out.ok() { Ok(out.stdout_str()) } else { Err(out.stderr_str()) }
}

/// The program's mid-level representation, the same way.
pub fn emit_mir(ctx: &Ctx, program: &Program, flags: &[&str]) -> Result<String, String> {
    let flags = flags_for(ctx, flags);
    let mut cmd = ctx.ferrits_bare();
    cmd.arg("build").args(&flags).arg("--emit=mir").arg(&program.path);
    let out = ctx.run(&mut cmd, Stdin::Null, Capture::Split);
    if out.ok() { Ok(out.stdout_str()) } else { Err(out.stderr_str()) }
}

/// `ferrits check`: the type checker alone.
pub fn check(ctx: &Ctx, program: &Program) -> Output {
    let mut cmd = ctx.ferrits_bare();
    cmd.arg("check").arg(&program.path);
    ctx.run(&mut cmd, Stdin::Null, Capture::Merged)
}

/// Both outputs in full where they are short, else the first differing
/// lines: what a person needs to see which side is wrong.
pub fn show_diff(mine: &[u8], theirs: &[u8], who: &str, n: usize) -> String {
    let a = String::from_utf8_lossy(mine);
    let b = String::from_utf8_lossy(theirs);
    if a.lines().count() <= 12 && b.lines().count() <= 12 {
        let mut s = String::from("mine:\n");
        for l in a.lines() {
            s.push_str("  | ");
            s.push_str(l);
            s.push('\n');
        }
        s.push_str(who);
        s.push_str(":\n");
        for l in b.lines() {
            s.push_str("  | ");
            s.push_str(l);
            s.push('\n');
        }
        s.pop();
        return s;
    }
    diff_head(mine, theirs, n)
}

/// The first `n` lines of a failure, for a message.
pub fn head(text: &str, n: usize) -> String {
    text.lines().take(n).collect::<Vec<_>>().join("\n")
}

/// A unified-ish diff of two outputs, the first few differing lines only,
/// which is what `diff | head` gave.
pub fn diff_head(mine: &[u8], theirs: &[u8], n: usize) -> String {
    let a = String::from_utf8_lossy(mine);
    let b = String::from_utf8_lossy(theirs);
    let al: Vec<&str> = a.lines().collect();
    let bl: Vec<&str> = b.lines().collect();
    let mut out = Vec::new();
    let mut i = 0;
    let mut j = 0;
    while (i < al.len() || j < bl.len()) && out.len() < n {
        match (al.get(i), bl.get(j)) {
            (Some(x), Some(y)) if x == y => {
                i += 1;
                j += 1;
            }
            (Some(x), Some(y)) => {
                // Resynchronise on the next line the two share, within a
                // window, so one inserted line is one line of diff.
                let sync = (1..6).find(|k| al.get(i + k) == Some(y)).map(|k| (k, 0)).or_else(|| (1..6).find(|k| bl.get(j + k) == Some(x)).map(|k| (0, k)));
                match sync {
                    Some((da, 0)) => {
                        for line in &al[i..i + da] {
                            out.push(format!("< {line}"));
                        }
                        i += da;
                    }
                    Some((0, db)) => {
                        for line in &bl[j..j + db] {
                            out.push(format!("> {line}"));
                        }
                        j += db;
                    }
                    _ => {
                        out.push(format!("< {x}"));
                        out.push(format!("> {y}"));
                        i += 1;
                        j += 1;
                    }
                }
            }
            (Some(x), None) => {
                out.push(format!("< {x}"));
                i += 1;
            }
            (None, Some(y)) => {
                out.push(format!("> {y}"));
                j += 1;
            }
            (None, None) => break,
        }
    }
    if out.is_empty() && mine != theirs {
        out.push("(the outputs differ only in a trailing newline or in bytes no line shows)".to_string());
    }
    out.join("\n")
}
