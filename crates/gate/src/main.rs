//! `gate`: every check this project holds itself to, in one runner.
//!
//! Two profiles. `check` is the inner loop: every group, with programs built
//! at the default `-O1`, which is what a development loop wants and what
//! the compiler's own measurements say runs the same. `ready` is what a
//! commit needs: the same groups with every program built `--release`,
//! which is what ships, plus the container gate. Both run every check on a
//! pool the width of the machine, and both answer from the cache for
//! anything whose inputs have not changed.

mod bench;
mod build;
mod cache;
mod chrome;
mod ctx;
mod groups;
mod idl;
mod ledger;
mod tsdiff;
mod tscbase;
mod oracle;
mod proc;
mod program;
mod refusals;
mod sched;
mod test262;

use std::path::PathBuf;
use std::time::{Duration, Instant};

use ctx::{Ctx, Options, Profile};
use sched::Check;

/// A group of checks, and whether the inner loop runs it.
struct Group {
    name: &'static str,
    doc: &'static str,
    in_check: bool,
    build: fn(&Ctx) -> Vec<Check>,
}

const GROUPS: &[Group] = &[
    Group { name: "abi", doc: "the runtime's C surface against the table the emitter declares from", in_check: true, build: groups::scripts::abi },
    Group { name: "clippy", doc: "cargo clippy, every lint denied", in_check: true, build: groups::scripts::clippy },
    Group { name: "tsc", doc: "every example clean under tsc --strict", in_check: true, build: groups::tsc::checks },
    Group { name: "conformance", doc: "every program's output and exit status are node's", in_check: true, build: groups::conformance::checks },
    Group { name: "corpus", doc: "real-world TypeScript projects (upm, std-env, hono-app, zod-mini) hold their error ceilings", in_check: true, build: groups::corpus::checks },
    Group { name: "unit", doc: "cargo test across the workspace", in_check: true, build: groups::scripts::unit },
    Group { name: "types", doc: "each type-system construct against tsc, and what is still refused", in_check: true, build: groups::types::checks },
    Group { name: "rc", doc: "every program agrees with itself under --rc-check", in_check: true, build: groups::rc::checks },
    Group { name: "leaks", doc: "live bytes at exit are flat in the turn count", in_check: true, build: groups::leaks::checks },
    Group { name: "ir", doc: "the IR through the LLVM verifier at -O0, -O2 and -O3", in_check: true, build: groups::ir::checks },
    Group { name: "reproducible", doc: "the same source compiled twice is the same module and the same binary", in_check: true, build: groups::reproducible::checks },
    Group { name: "testrunner", doc: "`node:test` and `ferrits test`, against node running the same files", in_check: true, build: groups::testrunner::checks },
    Group { name: "runtime", doc: "the C tests for the runtime's memory operations", in_check: true, build: groups::runtime::checks },
    Group { name: "sanitize", doc: "every example under the address and UB sanitisers", in_check: true, build: groups::sanitize::checks },
    Group { name: "tsan", doc: "every threaded example under the thread sanitiser", in_check: true, build: groups::sanitize::tsan_checks },
    Group { name: "tui", doc: "golden escape streams, grapheme widths, every TERM", in_check: true, build: groups::tui::checks },
    Group { name: "verify", doc: "every benchmark byte-identical to node", in_check: true, build: groups::verify::checks },
    Group { name: "wasm", doc: "every program as a WebAssembly build under wasmtime and hosted by its own runtime, against node", in_check: true, build: groups::wasm::checks },
    Group { name: "browser", doc: "every program as a browser build in headless Chrome, against node; the pixel gate in a page", in_check: true, build: groups::browser::checks },
    Group { name: "performance", doc: "core patterns against fixed instruction and native/Bun timing baselines", in_check: false, build: bench::checks },
    Group { name: "pg", doc: "what postgres refuses about a program, decided while compiling", in_check: true, build: groups::scripts::pg },
    Group { name: "raylib", doc: "the pixel-free half of the raylib gate", in_check: true, build: groups::scripts::raylib },
    Group { name: "canvas", doc: "Canvas 2D over Skia on the WebGPU device, under --rc-check", in_check: true, build: groups::canvas::checks },
    Group { name: "audio", doc: "Web Audio against Chrome's own in a page, and the pinned IDL against the package", in_check: true, build: groups::audio::checks },
    Group { name: "media", doc: "the Web media APIs against Chrome's own in a page, and each pinned IDL against its package", in_check: true, build: groups::media::checks },
    Group { name: "webgpu", doc: "the pinned WebGPU IDL against the package, and the fixtures against a device", in_check: true, build: groups::webgpu::checks },
    Group { name: "values", doc: "value-style code allocates nothing", in_check: true, build: groups::scripts::values },
    Group { name: "napi", doc: "a Node-API addon linked while compiling, byte-identical to node", in_check: true, build: groups::scripts::napi },
    Group { name: "linux", doc: "the runtime compiled and run on linux in a container", in_check: false, build: groups::scripts::linux },
    Group { name: "ledger", doc: "the committed ledger is what the compiler answers today", in_check: false, build: ledger::checks },
    Group { name: "site", doc: "the site builds to static files with no warnings", in_check: true, build: groups::site::checks },
];

/// Stops the run with a message. For the runner's own failures, not a
/// check's.
pub fn fatal(msg: &str) -> ! {
    eprintln!("gate: {msg}");
    std::process::exit(2)
}

fn usage() -> ! {
    eprintln!(
        "gate: every check this project holds itself to

USAGE
    gate check [GROUP...]     the inner loop: every group, programs built -O1
    gate ready [GROUP...]     what a commit needs: every group, built --release
    gate run GROUP... [--profile check|ready]
    gate ledger [--check]     probe every member of the surface; write docs/ledger.md,
                              site/src/data/ledger.json and the counts in docs/roadmap.md
    gate tsdiff [ENTRY...]    where this checker and tsc disagree about what a value
                              may be; the fixtures, or the programs named
    gate refusals ENTRY...    what each program named is refused for, counted by the
                              line of the compiler that refused it; `--through`
                              reads on past declarations that were refused
    gate tscbase PATH [S]     crates/checker against tsc's own type baselines, from a
                              typescript-go checkout; cases whose name contains S
    gate list                 the groups and what each holds
    gate bench [...]          the benchmarks; `gate bench --help`
    gate test262 PATH         attempt a local Test262 corpus; diagnostic report
    gate tui-update           rewrite the terminal golden files from the scenes
    gate cache [stats|clear]  what the gate remembers between runs
    gate chrome               fetch the current Stable Chrome the page fixtures are held to

OPTIONS
    -j, --jobs N       how many checks at once (default: the machine's cores)
    -k, --filter S     only checks whose group/name contains S
    -v, --verbose      every check as it finishes, and the slowest at the end
    --no-cache         compute everything, remember nothing
    --no-build         do not `cargo build --release` first
    --timeout S        the wall-clock limit per program (default 60)
    --json PATH        write every result as JSON (default target/gate/last.json)
    --junit PATH       write a JUnit report
    --test262 PATH     additionally attempt Test262 from PATH (never enabled by default)
"
    );
    std::process::exit(2)
}

struct Args {
    command: String,
    groups: Vec<String>,
    profile: Option<Profile>,
    jobs: Option<usize>,
    filter: Option<String>,
    verbose: bool,
    use_cache: bool,
    build: bool,
    timeout: Duration,
    json: Option<PathBuf>,
    junit: Option<PathBuf>,
    test262: Option<String>,
    rest: Vec<String>,
}

fn parse(argv: &[String]) -> Args {
    let mut a = Args {
        command: String::new(),
        groups: Vec::new(),
        profile: None,
        jobs: None,
        filter: None,
        verbose: false,
        use_cache: true,
        build: true,
        timeout: Duration::from_secs(60),
        json: None,
        junit: None,
        test262: None,
        rest: Vec::new(),
    };
    let mut it = argv.iter();
    let value = |it: &mut std::slice::Iter<'_, String>, flag: &str| -> String {
        it.next().cloned().unwrap_or_else(|| fatal(&format!("{flag} needs a value")))
    };
    while let Some(arg) = it.next() {
        match arg.as_str() {
            "-j" | "--jobs" => a.jobs = Some(value(&mut it, arg).parse().unwrap_or_else(|_| fatal("--jobs needs a number"))),
            "-k" | "--filter" => a.filter = Some(value(&mut it, arg)),
            "-v" | "--verbose" => a.verbose = true,
            "--no-cache" => a.use_cache = false,
            "--no-build" => a.build = false,
            "--timeout" => a.timeout = Duration::from_secs(value(&mut it, arg).parse().unwrap_or_else(|_| fatal("--timeout needs seconds"))),
            "--json" if a.command == "bench" => {
                a.rest.push(arg.clone());
                a.rest.push(value(&mut it, arg));
            }
            "--json" => a.json = Some(PathBuf::from(value(&mut it, arg))),
            "--junit" => a.junit = Some(PathBuf::from(value(&mut it, arg))),
            "--test262" => a.test262 = Some(value(&mut it, arg)),
            "--profile" => {
                a.profile = Some(match value(&mut it, arg).as_str() {
                    "check" => Profile::Check,
                    "ready" | "full" | "release" => Profile::Full,
                    other => fatal(&format!("no profile called {other}")),
                });
            }
            "-h" | "--help" => usage(),
            s if s.starts_with('-') && !matches!(a.command.as_str(), "bench" | "ledger" | "tsdiff" | "tscbase" | "refusals") => {
                fatal(&format!("unknown option {s}; `gate --help`"))
            }
            s if a.command.is_empty() => a.command = s.to_string(),
            s if matches!(a.command.as_str(), "bench" | "cache" | "ledger" | "test262" | "tsdiff" | "tscbase" | "refusals") => a.rest.push(s.to_string()),
            s => a.groups.push(s.to_string()),
        }
    }
    if a.command.is_empty() {
        usage();
    }
    a
}

fn repo_root() -> PathBuf {
    let mut dir = std::env::current_dir().unwrap_or_else(|e| fatal(&format!("cwd: {e}")));
    loop {
        if dir.join("Cargo.toml").is_file() && dir.join("crates/gate").is_dir() && dir.join("runtime").is_dir() {
            return dir;
        }
        if !dir.pop() {
            fatal("not inside the ferrits repository");
        }
    }
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let args = parse(&argv);
    let root = repo_root();

    match args.command.as_str() {
        "list" => {
            for g in GROUPS {
                let mark = if g.in_check { "check+ready" } else { "ready      " };
                println!("{:<14} {mark}  {}", g.name, g.doc);
            }
            return;
        }
        "cache" => {
            let cache = cache::Cache::open(cache_root());
            match args.rest.first().map(String::as_str) {
                Some("clear") => {
                    cache.clear();
                    println!("cleared {}", cache.root().display());
                }
                _ => {
                    println!("{}", cache.root().display());
                    let mut total = 0u64;
                    for (kind, n, bytes) in cache.stats() {
                        total += bytes;
                        println!("  {kind:<10} {n:>7} entries  {:>8.1} MB", bytes as f64 / 1e6);
                    }
                    println!("  {:<10} {:>7}          {:>8.1} MB", "total", "", total as f64 / 1e6);
                }
            }
            return;
        }
        "chrome" => match chrome::fetch() {
            Ok((version, binary)) => {
                println!("Chrome {version} at {}", binary.display());
                return;
            }
            Err(e) => fatal(&e),
        },
        _ => {}
    }

    let profile = match args.command.as_str() {
        "check" => args.profile.unwrap_or(Profile::Check),
        "ready" | "full" => args.profile.unwrap_or(Profile::Full),
        "run" | "bench" | "tui-update" | "ledger" | "test262" | "tsdiff" | "tscbase" | "refusals" => args.profile.unwrap_or(Profile::Check),
        other => fatal(&format!("no command called {other}; `gate --help`")),
    };
    let jobs = args.jobs.unwrap_or_else(|| std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get));
    let started = Instant::now();
    let ctx = ctx::open(
        root,
        &Options { profile, jobs, timeout: args.timeout, verbose: args.verbose, use_cache: args.use_cache, build: args.build },
    );

    if args.command == "bench" {
        let ok = sched::exclusively(&ctx, || bench::main(&ctx, &args.rest));
        std::process::exit(i32::from(!ok));
    }
    if args.command == "tui-update" {
        let ok = groups::tui::update(&ctx);
        std::process::exit(i32::from(!ok));
    }
    if args.command == "ledger" {
        let ok = ledger::main(&ctx, &args.rest);
        std::process::exit(i32::from(!ok));
    }
    if args.command == "tsdiff" {
        let ok = tsdiff::main(&ctx, &args.rest);
        std::process::exit(i32::from(!ok));
    }
    if args.command == "refusals" {
        let ok = refusals::main(&ctx, &args.rest);
        std::process::exit(i32::from(!ok));
    }
    if args.command == "tscbase" {
        let ok = tscbase::main(&ctx, &args.rest);
        std::process::exit(i32::from(!ok));
    }
    if args.command == "test262" {
        let path = args.json.clone().unwrap_or_else(|| ctx.root.join("target/gate/test262.json"));
        let ok = test262::run(&ctx, &args.rest, args.filter.as_deref(), &path, args.junit.as_deref());
        std::process::exit(i32::from(!ok));
    }

    // Which groups: the ones named, or the profile's.
    let wanted: Vec<&Group> = if args.groups.is_empty() {
        if args.command == "run" {
            fatal("`gate run` needs a group; `gate list` names them");
        }
        GROUPS.iter().filter(|g| g.in_check || profile == Profile::Full).collect()
    } else {
        args.groups
            .iter()
            .map(|name| GROUPS.iter().find(|g| g.name == name).unwrap_or_else(|| fatal(&format!("no group called {name}; `gate list` names them"))))
            .collect()
    };

    let mut checks: Vec<Check> = Vec::new();
    for g in &wanted {
        checks.extend((g.build)(&ctx));
    }
    if let Some(f) = &args.filter {
        checks.retain(|c| c.id().contains(f.as_str()));
    }
    if checks.is_empty() {
        fatal("nothing to run");
    }
    let st = sched::Style::detect_stderr();
    eprintln!(
        "{} {} · {} checks in {} groups · {} jobs · compiler {} · node {} · {} · cache {}",
        st.bold("gate"),
        st.bold(match profile {
            Profile::Check => "check (-O1)",
            Profile::Full => "ready (--release)",
        }),
        checks.len(),
        wanted.len(),
        jobs,
        &format!("{:016x}", ctx.compiler_id)[..10],
        ctx.node.tool.version,
        chrome::describe(),
        if ctx.use_cache { "on" } else { "off" },
    );

    let results = sched::run_all(&ctx, checks);
    let json = args.json.clone().unwrap_or_else(|| ctx.root.join("target/gate/last.json"));
    sched::write_json(&ctx, &results, &json);
    if let Some(p) = &args.junit {
        sched::write_junit(&results, p);
    }
    let mut ok = sched::report(&ctx, &results, started);
    if let Some(corpus) = args.test262 {
        let report = json.with_extension("test262.json");
        ok &= test262::run(&ctx, &[corpus], args.filter.as_deref(), &report, None);
    }
    std::process::exit(i32::from(!ok));
}

fn cache_root() -> PathBuf {
    std::env::var_os("FERRITS_GATE_CACHE").map(PathBuf::from).unwrap_or_else(|| {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
        home.join(".cache").join("ferrits-gate")
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn test262_requires_explicit_opt_in() {
        let default = super::parse(&["ready".into()]);
        assert!(default.test262.is_none());
        let enabled = super::parse(&["ready".into(), "--test262".into(), "/tmp/test262".into()]);
        assert_eq!(enabled.command, "ready");
        assert_eq!(enabled.test262.as_deref(), Some("/tmp/test262"));
    }
}
