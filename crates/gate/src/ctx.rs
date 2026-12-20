//! What every check shares: the compiler under test, the engines it is held
//! to, the cache, and the profile the run was asked for.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use crate::cache::{Cache, Key, hash_file};
use crate::proc::{Capture, Scratch, Stdin, command, run};

/// A tool the gate calls, with what identifies its answers.
#[derive(Clone, Debug)]
pub struct Tool {
    pub path: PathBuf,
    /// Its version line, which is part of every cache key an answer of its
    /// goes under.
    pub version: String,
}

impl Tool {
    fn probe(path: PathBuf, arg: &str) -> Option<Tool> {
        let out = std::process::Command::new(&path).arg(arg).output().ok()?;
        if !out.status.success() {
            return None;
        }
        let version = String::from_utf8_lossy(&out.stdout).lines().next()?.trim().to_string();
        Some(Tool { path, version })
    }
}

/// How the node the gate compares against runs a TypeScript file, which is
/// not one answer across versions. Before 23 it needed
/// `--experimental-transform-types`; from 23 it strips types by default, and
/// 26 removed the flag, so asking for it there is an error. Stripping is not
/// transforming: an `enum` needs code generated for it and a stripping-only
/// node refuses the file outright, which `enums` records.
#[derive(Clone, Debug)]
pub struct Node {
    pub tool: Tool,
    pub ts_flag: Option<String>,
    pub enums: bool,
}

impl Node {
    /// `--experimental-ffi` unconditionally, and not only for the programs
    /// that use it: it is what `node:ffi` needs, `--no-warnings` takes off the
    /// warning it prints, and one set of flags is one answer to
    /// `isBuiltin("node:ffi")` across every program.
    pub fn args(&self) -> Vec<String> {
        let mut v = vec!["--no-warnings".to_string(), "--experimental-ffi".to_string()];
        if let Some(f) = &self.ts_flag {
            v.push(f.clone());
        }
        v
    }

    pub fn identity(&self) -> String {
        format!("{} {} {:?}", self.tool.path.display(), self.tool.version, self.ts_flag)
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Profile {
    /// `-O1`: the inner loop.
    Check,
    /// `--release`: what ships, and what a commit needs.
    Full,
}

/// One build's result, filled once by whichever check asked first.
pub type Build = OnceLock<Result<crate::build::Artifact, String>>;

pub struct Ctx {
    pub root: PathBuf,
    pub ferrits: PathBuf,
    /// The hash of the compiler binary, which carries the runtime and `lib/`
    /// inside it. Part of every build key.
    pub compiler_id: u64,
    pub profile: Profile,
    pub jobs: usize,
    pub timeout: Duration,
    pub verbose: bool,
    pub use_cache: bool,
    pub execution_context: Key,
    pub node: Node,
    pub bun: Option<Tool>,
    pub tsc: Option<Tool>,
    /// What the node type definitions and the compiler are, which is part of
    /// every tsc key.
    pub tsc_identity: String,
    pub clang: Tool,
    pub opt: Option<PathBuf>,
    pub python: Option<PathBuf>,
    /// What a benchmark is counted under: `perf stat` on Linux, and on macOS
    /// `/usr/bin/time -l`, which reads the same two counters off the kernel.
    pub perf: Option<PathBuf>,
    /// The engine the `wasm` group runs a WebAssembly build under, and the
    /// wasi-sdk the compiler builds one with. Either missing skips the group.
    pub wasmtime: Option<Tool>,
    pub wasi_sdk: Option<Tool>,
    /// The engine that still runs wasi-threads, which is the compiler's own
    /// rule for a `wasm32-wasip1-threads` build. Missing, the threaded
    /// checks skip with a sentence.
    pub wasmtime_threads: Option<Tool>,
    pub cache: Cache,
    pub scratch: Scratch,
    /// Builds in flight or done this run, so two checks wanting the same
    /// binary share one compile.
    pub builds: Mutex<HashMap<Key, Arc<Build>>>,
    /// One lock per program, held while a build of it runs. Leaked on
    /// purpose, one per program, so a guard can outlive the map's borrow.
    pub running: Mutex<HashMap<PathBuf, &'static Mutex<()>>>,
    /// What the cache answered and what had to be done, for the footer.
    pub stats: Stats,
}

#[derive(Default)]
pub struct Stats {
    pub builds: std::sync::atomic::AtomicUsize,
    pub builds_cached: std::sync::atomic::AtomicUsize,
    pub runs: std::sync::atomic::AtomicUsize,
    pub runs_cached: std::sync::atomic::AtomicUsize,
    pub oracles: std::sync::atomic::AtomicUsize,
    pub oracles_cached: std::sync::atomic::AtomicUsize,
}

impl Stats {
    pub fn bump(counter: &std::sync::atomic::AtomicUsize) {
        counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    }
}

impl Ctx {
    /// `--release` where the profile is the shipping one, nothing otherwise.
    pub fn opt_flags(&self) -> &'static [&'static str] {
        match self.profile {
            Profile::Check => &[],
            Profile::Full => &["--release"],
        }
    }

    pub fn release(&self) -> bool {
        self.profile == Profile::Full
    }

    pub fn rel(&self, p: &Path) -> String {
        p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy().into_owned()
    }

    /// Runs a command under the run's limit, capturing as asked.
    pub fn run(&self, cmd: &mut std::process::Command, stdin: Stdin<'_>, capture: Capture) -> crate::proc::Output {
        run(&self.scratch, cmd, stdin, capture, self.timeout)
    }

    pub fn run_for(
        &self,
        cmd: &mut std::process::Command,
        stdin: Stdin<'_>,
        capture: Capture,
        timeout: Duration,
    ) -> crate::proc::Output {
        run(&self.scratch, cmd, stdin, capture, timeout)
    }

    /// The lock a run of this program holds; see `build::run`.
    pub fn program_lock(&self, path: &Path) -> std::sync::MutexGuard<'static, ()> {
        let lock: &'static Mutex<()> = {
            let mut map = match self.running.lock() {
                Ok(m) => m,
                Err(e) => e.into_inner(),
            };
            map.entry(path.to_path_buf()).or_insert_with(|| Box::leak(Box::new(Mutex::new(()))))
        };
        match lock.lock() {
            Ok(g) => g,
            Err(e) => e.into_inner(),
        }
    }

    /// The compiler, with the profile's flags in front of the caller's.
    pub fn ferrits(&self, flags: &[&str]) -> std::process::Command {
        let mut c = command(&self.ferrits);
        c.current_dir(&self.root);
        c.args(self.opt_flags());
        c.args(flags);
        c
    }

    /// The compiler with none of the profile's flags: for a subcommand, or
    /// for a build whose optimisation level is the check's own business.
    pub fn ferrits_bare(&self) -> std::process::Command {
        let mut c = command(&self.ferrits);
        c.current_dir(&self.root);
        c
    }
}

pub struct Options {
    pub profile: Profile,
    pub jobs: usize,
    pub timeout: Duration,
    pub verbose: bool,
    pub use_cache: bool,
    pub build: bool,
}

/// Finds everything, or says what is missing. The compiler is built first
/// unless the caller said not to, because it is the thing under test.
pub fn open(root: PathBuf, opts: &Options) -> Ctx {
    if opts.build {
        let mut cargo = command("cargo");
        cargo.current_dir(&root).args(["build", "--release", "--quiet"]);
        if !crate::proc::stream(&mut cargo) {
            crate::fatal("cargo build --release failed");
        }
    }
    let ferrits = root.join("target/release/ferrits");
    let Some(compiler_id) = hash_file(&ferrits) else {
        crate::fatal(&format!("no {}: run `just build`", ferrits.display()));
    };

    let node = probe_node(&root);
    let bun = which("bun").and_then(|p| Tool::probe(p, "--version"));
    let clang = std::env::var_os("FERRITS_CLANG")
        .map(PathBuf::from)
        .or_else(|| which("clang"))
        .and_then(|p| Tool::probe(p, "--version"));
    let Some(clang) = clang else { crate::fatal("no clang on PATH and no FERRITS_CLANG") };
    let opt = which("opt").or_else(|| {
        let p = PathBuf::from("/opt/homebrew/opt/llvm/bin/opt");
        p.is_file().then_some(p)
    });
    let (tsc, tsc_identity) = probe_tsc(&root);

    let cache_root = std::env::var_os("FERRITS_GATE_CACHE").map(PathBuf::from).unwrap_or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        home.join(".cache").join("ferrits-gate")
    });
    let cache = Cache::open(cache_root);
    // Oracles are cheap to keep and expensive to recompute; binaries are the
    // other way round, and a compiler is rebuilt many times a day.
    cache.sweep("oracle", Duration::from_secs(14 * 24 * 3600));
    cache.sweep("run", Duration::from_secs(7 * 24 * 3600));
    cache.sweep("exe", Duration::from_secs(36 * 3600));
    cache.sweep("obj", Duration::from_secs(3 * 24 * 3600));
    // Beside the cache rather than under `/tmp`, so a binary the compiler
    // wrote is *renamed* into the cache and never opened for writing by
    // this process. A copy would hold it open while another thread forks,
    // and the child holds that descriptor until its own exec, which is the
    // window in which executing the new binary fails with `Text file busy`.
    sweep_scratch(cache.root());
    let scratch = Scratch::new(cache.root().join(format!("scratch-{}", std::process::id())));

    let execution_context = crate::cache::execution_context(&root);
    Ctx {
        root,
        ferrits,
        compiler_id,
        profile: opts.profile,
        jobs: opts.jobs,
        timeout: opts.timeout,
        verbose: opts.verbose,
        use_cache: opts.use_cache,
        execution_context,
        node,
        bun,
        tsc,
        tsc_identity,
        clang,
        opt,
        python: which("python3"),
        perf: which("perf").or_else(|| {
            let time = PathBuf::from("/usr/bin/time");
            (cfg!(target_os = "macos") && time.is_file()).then_some(time)
        }),
        wasmtime: probe_wasmtime(),
        wasi_sdk: ferrits::toolchain::wasi_sdk().and_then(|sdk| Tool::probe(sdk.join("bin").join("clang"), "--version")),
        wasmtime_threads: ferrits::toolchain::wasmtime_threads().and_then(|p| Tool::probe(p, "--version")),
        cache,
        scratch,
        builds: Mutex::new(HashMap::new()),
        running: Mutex::new(HashMap::new()),
        stats: Stats::default(),
    }
}

/// wasmtime, on the path or where its own installer puts it, which is the
/// compiler's own rule for `ferrits run`.
fn probe_wasmtime() -> Option<Tool> {
    Tool::probe(ferrits::toolchain::wasmtime()?, "--version")
}

/// Scratch directories a killed run left behind.
fn sweep_scratch(root: &Path) {
    let Ok(entries) = std::fs::read_dir(root) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with("scratch-") {
            continue;
        }
        let old = e
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| std::time::SystemTime::now().duration_since(t).ok())
            .is_some_and(|d| d > Duration::from_secs(6 * 3600));
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path).map(|d| d.join(name)).find(|p| p.is_file())
}

/// The node pinned in `mise.toml`, where mise is on the path, so a terminal
/// and CI agree about which node "identical" means.
fn probe_node(root: &Path) -> Node {
    let mut path = None;
    if let Some(mise) = which("mise")
        && let Ok(out) = std::process::Command::new(mise).args(["which", "node"]).current_dir(root).output()
        && out.status.success()
    {
        let p = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
        if p.is_file() {
            path = Some(p);
        }
    }
    let path = path.or_else(|| which("node"));
    let Some(path) = path else { crate::fatal("no node: the gate is a comparison against it") };
    let Some(tool) = Tool::probe(path, "--version") else { crate::fatal("node does not answer --version") };
    let flag_ok = std::process::Command::new(&tool.path)
        .args(["--experimental-transform-types", "-e", ""])
        .output()
        .is_ok_and(|o| o.status.success());
    if flag_ok {
        return Node { tool, ts_flag: Some("--experimental-transform-types".into()), enums: true };
    }
    let dir = std::env::temp_dir().join(format!("ferrits-gate-probe-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let probe = dir.join("probe.ts");
    let _ = std::fs::write(&probe, "const x: number = 1;\nif (x !== 1) process.exit(1);\n");
    let runs_ts = std::process::Command::new(&tool.path).arg(&probe).output().is_ok_and(|o| o.status.success());
    if !runs_ts {
        let _ = std::fs::remove_dir_all(&dir);
        crate::fatal("node is on PATH and cannot run a TypeScript file at all");
    }
    let _ = std::fs::write(&probe, "enum E { a }\nif (E.a !== 0) process.exit(1);\n");
    let enums = std::process::Command::new(&tool.path).arg(&probe).output().is_ok_and(|o| o.status.success());
    let _ = std::fs::remove_dir_all(&dir);
    Node { tool, ts_flag: None, enums }
}

/// `bun install` puts tsc and the node type definitions in `node_modules`,
/// and without the types tsc stops at TS2688, reports nothing about the file,
/// and every check would count zero errors and pass. So both are found or
/// the gate says which is missing.
fn probe_tsc(root: &Path) -> (Option<Tool>, String) {
    let local = root.join("node_modules/.bin/tsc");
    let path = if local.is_file() { Some(local) } else { which("tsc") };
    let Some(path) = path else { return (None, String::new()) };
    let Some(tool) = Tool::probe(path, "--version") else { return (None, String::new()) };
    let mut identity = tool.version.clone();
    for pkg in ["node_modules/typescript/package.json", "node_modules/@types/node/package.json"] {
        if let Some(h) = hash_file(&root.join(pkg)) {
            let _ = write!(identity, " {pkg}={h:x}");
        }
    }
    (Some(tool), identity)
}

/// The flags every example is held to under tsc. The library is `esnext`
/// rather than a year because the thing being checked is how a member is
/// used, not which edition named it; `just conformance` carried the history.
pub const TSC_FLAGS: &[&str] = &[
    "--strict",
    "--noUncheckedIndexedAccess",
    "--noEmit",
    "--target",
    "es2024",
    "--lib",
    "esnext",
    "--module",
    "esnext",
    "--moduleResolution",
    "bundler",
    "--allowImportingTsExtensions",
    "--types",
    "node",
    "--resolveJsonModule",
];

impl Ctx {
    /// Fails the run early where tsc cannot see `@types/node`, the silent
    /// failure the scripts this replaces each guarded against on their own.
    pub fn require_tsc(&self) -> &Tool {
        let Some(tsc) = &self.tsc else { crate::fatal("no tsc: run `bun install`") };
        static CHECKED: OnceLock<()> = OnceLock::new();
        CHECKED.get_or_init(|| {
            let mut c = command(&tsc.path);
            c.current_dir(&self.root).args(TSC_FLAGS).arg("/dev/null");
            let out = self.run(&mut c, Stdin::Null, Capture::Merged);
            if out.stdout_str().contains("TS2688") {
                crate::fatal("tsc cannot resolve @types/node: run `bun install`");
            }
        });
        tsc
    }
}
