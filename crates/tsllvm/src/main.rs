mod build;
mod cache;
mod commands;
mod config;
mod driver;
mod icu;
mod intl;
mod coro;
mod cycle;
mod devirt;
mod loader;
mod mir;
mod emit;
mod infer;
mod api;
mod rc;
mod regex;
mod rt;
mod runtime;
mod shard;
mod testrun;
mod toolchain;
mod ty;
mod verify;
mod wasm;

use std::path::PathBuf;

use oxc_allocator::Allocator;

pub use cache::cache_root;
pub use runtime::pack::runtime_dir;

use runtime::objects::IcuSlice;
use toolchain::Toolchain;

#[derive(PartialEq, Clone, Copy)]
enum Cmd {
    Build,
    Run,
    Check,
    Emit,
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();

    // Set by `tsllvm test`, which is an ordinary build of a generated entry
    // plus a run that is several processes rather than one.
    let mut plan: Option<testrun::Plan> = None;

    // `tsllvm build|run|check|emit <file>`; a bare file argument still builds.
    let cmd = match args.first().map(String::as_str) {
        Some("build") => {
            args.remove(0);
            Cmd::Build
        }
        Some("run") => {
            args.remove(0);
            Cmd::Run
        }
        Some("check") => {
            args.remove(0);
            Cmd::Check
        }
        // Refused by name rather than absent, because somebody who typed one
        // of these wants to be told that a build already does it.
        Some(what @ ("install" | "add")) => {
            eprintln!(
                "tsllvm {what}: there is no install step. A build runs the project's own \
                 package manager where a dependency is not installed, which is what \
                 `cargo build` does and what this used to make you do by hand; adding one \
                 is `bun add`, `npm install <pkg>` or whichever made the lockfile."
            );
            std::process::exit(1);
        }
        Some("emit") | Some("emit-llvm") => {
            args.remove(0);
            Cmd::Emit
        }
        // Every test found compiled into one binary, run in shards. The
        // discovery, the generated entry and the merge are `src/testrun.rs`;
        // what happens here is the ordinary build, pointed at the entry that
        // file wrote and with the run at the end replaced.
        Some("test") => {
            args.remove(0);
            let (paths, forward, want_shards, reporter) = testrun::split_args(&args);
            // Re-running on a change is this binary run again, so it is
            // handled before anything is loaded: what a pass does is exactly
            // what one `tsllvm test` does.
            if args.iter().any(|a| a == "--watch" || a == "-w") {
                let rest: Vec<String> =
                    forward.iter().filter(|a| *a != "--watch" && *a != "-w").cloned().collect();
                testrun::watch(&paths, &rest);
            }
            let files = match testrun::discover(&paths) {
                Ok(f) => f,
                Err(e) => fail(&e),
            };
            if files.is_empty() {
                eprintln!("tsllvm: no test files found");
                std::process::exit(1);
            }
            // Named for the file list rather than for this process, because
            // the generated entry is part of the graph the cache key is taken
            // over: a directory that moved every run made every run a miss.
            let dir = cache_root().join("test").join(testrun::entry_dir(&files));
            let entry = match testrun::generate(&files, &dir) {
                Ok(e) => e,
                Err(e) => fail(&e),
            };
            plan = Some(testrun::Plan {
                files,
                exe: PathBuf::new(),
                // Settled once the binary is named, the floor coming from what
                // the last run of it measured.
                shards: want_shards.unwrap_or(0),
                reporter,
                args: forward,
            });
            args = vec![entry.to_string_lossy().to_string()];
            Cmd::Build
        }
        Some("abi-check") => return commands::abi::run(),
        // Unpacks the runtime and compiles it, so the first real build does
        // not. Everything under `runtime/` is 449 translation units and 15.4
        // seconds of a cold build against 0.07 warm, and none of it depends on
        // the program being compiled, so it is work that belongs to whoever
        // installs the compiler rather than to whoever first uses it.
        //
        // Not on the way to anything, though. `just build` used to run this
        // and does not: it builds the two archives one after the other, and a
        // gate starting cold overlaps them instead. See the note there for the
        // numbers. What it is still for is a container layer, or any other
        // place that would rather pay now than on the first build.
        Some("warm") => return commands::warm::run(),
        // Prints every runtime unit with the flags it takes, as JSON, for a
        // build that is not this compiler's own: the C tests under
        // `runtime/tests/` link the same units and used to read the lists
        // out of this file with `sed`. `-O<n>` and `-D<name>` after it are
        // added to the flags the runtime's own units take.
        Some("runtime-plan") => commands::plan::run(&args[1..]),
        Some("wasm") => {
            let Some(path) = args.get(1) else { fail("`tsllvm wasm` needs a file") };
            return commands::wasm::run(path);
        }
        Some("regex-ir") => {
            let pat = args.get(1).cloned().unwrap_or_default();
            let flags = args.get(2).cloned().unwrap_or_default();
            return commands::regex_ir::run(&pat, &flags);
        }
        _ => Cmd::Build,
    };

    // Everything after `--` belongs to the compiled program, not to us.
    let program_args: Vec<String> = match args.iter().position(|a| a == "--") {
        Some(i) => {
            let rest = args.split_off(i);
            rest[1..].to_vec()
        }
        None => Vec::new(),
    };

    let mut input: Option<PathBuf> = None;
    let mut output: Option<PathBuf> = None;
    let mut emit_ir = cmd == Cmd::Emit;
    let mut run = cmd == Cmd::Run;
    let mut trailing: Vec<String> = Vec::new();
    // What the backend is asked for, and whether the runtime is linked as
    // bitcode. Both are `None` until something says, because `--release` sets
    // each and an explicit flag has to be able to override it either way.
    let mut opt: Option<String> = None;
    let mut lto: Option<bool> = None;
    let mut release = false;
    let mut icu_slice = IcuSlice::Reached;
    let mut fast_math = false;
    let mut strict_f64 = false;
    let mut unchecked_index = false;
    let mut show_repr = false;
    let mut stats = false;
    let mut emit_mir = false;
    let mut rc_check = false;
    let mut sanitize = false;
    let mut tsan = false;
    let mut fips_module = false;
    let mut target: Option<String> = None;

    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--emit-llvm" => emit_ir = true,
            "--run" => run = true,
            "--fast-math" => fast_math = true,
            "--strict-f64" => strict_f64 = true,
            "--unchecked-index" => unchecked_index = true,
            "--show-repr" => show_repr = true,
            "--stats" => stats = true,
            "--rc-check" => rc_check = true,
            "--sanitize" => sanitize = true,
            "--tsan" => tsan = true,
            "--fips-module" => fips_module = true,
            "--no-lto" => lto = Some(false),
            "--release" => release = true,
            // Which locales the program carries data for. The default is what
            // its calls write, which is what makes a formatting program small;
            // a program whose tag arrives in a request says so here.
            _ if a.starts_with("--icu=") => {
                let rest = &a["--icu=".len()..];
                icu_slice = if rest == "full" {
                    IcuSlice::Full
                } else {
                    IcuSlice::Named(
                        rest.split(',').filter(|t| !t.is_empty()).map(str::to_string).collect(),
                    )
                };
            }
            "--emit-mir" => emit_mir = true,
            "-O0" | "-O1" | "-O2" | "-O3" | "-Os" => opt = Some(a.clone()),
            "--target" => target = it.next().cloned(),
            "-o" => output = it.next().map(PathBuf::from),
            "-h" | "--help" => return usage(),
            // The first non-flag is the source; anything after it in `run`
            // mode is an argument for the program.
            other if input.is_none() => input = Some(PathBuf::from(other)),
            other => trailing.push(other.to_string()),
        }
    }
    let program_args = if program_args.is_empty() { trailing } else { program_args };

    // The default is a development build, and `--release` is the shipping one.
    //
    // Measured on the largest module graph here and on `bench.ts`, which is
    // call-heavy and so is the case LTO exists for, since it is what inlines
    // the refcount dup and drop:
    //
    //     flags                build     run     2M runtime calls
    //     -O0 --no-lto          62 ms   450 ms          -
    //     -O1 --no-lto         118 ms    77 ms       155 ms
    //     -O3 + LTO            915 ms    77 ms       152 ms
    //
    // So `-O1` without LTO builds 7.8x faster than `-O3` with it and runs the
    // same, within noise, on the workload LTO is for. `-O0` is the one to
    // avoid: 5.8x slower at run time, which is a debug build nobody would run.
    //
    // An explicit `-O` or `--no-lto` still wins, whichever side of `--release`
    // it is written on, which is what makes `--release -O2` mean what it says.
    let opts = driver::Options {
        opt: opt.unwrap_or_else(|| if release { "-O3" } else { "-O1" }.to_string()),
        lto: lto.unwrap_or(release),
        icu: icu_slice,
        fast_math,
        strict_f64,
        unchecked_index,
        show_repr,
        stats,
        rc_check,
        sanitize,
        tsan,
        fips_module,
        target,
    };

    let Some(input) = input else { return usage() };
    // Settled before anything is loaded, so a triple this compiler has not
    // built for is a sentence rather than a link error after a compile.
    let tc = Toolchain::select(opts.target.clone());

    let allocator = Allocator::default();
    let graph = driver::load(&input, &allocator);

    // A build of this exact graph may already be on disk. The key is every
    // source the loader reached plus the compiler's own runtime stamp, so a
    // change under any of them moves it and nothing else does; the load that
    // computed it is a few milliseconds, which is what makes a watch loop over
    // `tsllvm test` cost the tests and not the compile.
    if let Some(p) = &mut plan {
        let root = cache_root().join("test");
        let _ = std::fs::create_dir_all(&root);
        p.exe = testrun::cached(&testrun::graph_stamp(&graph), &root);
        if p.shards == 0 {
            let costs = testrun::read_timings(&testrun::timings_path(&p.exe), &p.files);
            let measured: f64 = costs.iter().filter(|c| **c >= 0.0).sum();
            p.shards = testrun::default_shards(p.files.len(), measured);
        }
        testrun::write_deps(&p.exe, &testrun::graph_stamp(&graph));
        if p.exe.is_file() {
            std::process::exit(testrun::run(p));
        }
        output = Some(p.exe.clone());
    }

    let analysis = driver::analyze(&graph, &opts);

    if emit_mir {
        match driver::mir_text(&graph, &analysis) {
            Ok(text) => print!("{text}"),
            Err(e) => {
                driver::report(&graph, &e);
                std::process::exit(1);
            }
        }
        return;
    }

    let module = driver::module(&graph, &analysis, &input, &opts);
    if cmd == Cmd::Check {
        eprintln!("{}: ok", input.display());
        return;
    }
    if emit_ir {
        print!("{}", module.ir);
        return;
    }

    let exe = driver::exe_path(&input, output.as_deref(), run);
    // A test binary is shared by every `tsllvm test` over the same files,
    // and one of those decides whether to build by whether the file exists.
    // Linked straight to its name, the file existed while the linker was
    // still writing it, and a second invocation started at that moment ran
    // it: `Text file busy` on a good day. So it is linked beside its name
    // and renamed into place whole.
    let staged_exe = plan.as_ref().map(|_| exe.with_extension(format!("{}.part", std::process::id())));
    driver::link(&module, &opts, &tc, staged_exe.as_deref().unwrap_or(&exe));
    if let Some(staged) = &staged_exe {
        // Another invocation may have won the race, and its binary is as
        // good as this one: the key is the sources.
        if std::fs::rename(staged, &exe).is_err() && !exe.is_file() {
            fail(&format!("could not move the test binary into {}", exe.display()));
        }
        let _ = std::fs::remove_file(staged);
    }

    if let Some(p) = &plan {
        std::process::exit(testrun::run(p));
    }
    if run {
        driver::run(&exe, &program_args);
    }
    eprintln!("wrote {}", exe.display());
}

fn usage() {
    eprintln!(
        "tsllvm - compile TypeScript to a native binary

USAGE
    tsllvm build <file.ts> [-o <exe>]   compile to an executable
    tsllvm run   <file.ts> [args...]    compile and run, forwarding args
    tsllvm check <file.ts>              type check only, emit nothing
    tsllvm test  [<path>...]            compile every test found into one
                                        binary and run it, in shards
    tsllvm test --watch                 the same, again on every change
    tsllvm wasm  <file.wasm>            print a module as text and stop
    tsllvm emit  <file.ts>              print LLVM IR to stdout
    tsllvm abi-check                    check the runtime's C surface against
                                        the table the emitter declares from
    tsllvm warm                         unpack and compile the runtime now, so
                                        the first build does not

    tsllvm <file.ts>                    same as `build`

    Use `--` to separate program arguments that look like flags:
        tsllvm run wc.ts -- -o file.txt

    Test files are node's own pattern: `*.test.ts`, `*-test.ts`, `*_test.ts`,
    `test-*.ts`, `test.ts`, and anything under a `test/` directory. A path
    named outright is run whatever it is called.

OPTIONS
    -o <path>     output path for `build`
    --shards <n>  written `--shards=<n>`: how many processes `test` divides
                  the files between. The default comes from what the last run
                  measured: one per core while there is work to divide, and
                  one process for a suite too small to be worth splitting
    --watch       re-run whenever anything the build read changes
                  Everything else after `test` goes to each shard, including
                  node's own --test-reporter (spec, tap, dot or junit),
                  --test-name-pattern, --test-only, --test-concurrency,
                  --test-timeout, --test-shard and --test-update-snapshots
    --target <triple>
                  build for another platform, which needs zig on the path: it
                  carries that platform's headers and libc and clang carries
                  neither. `<arch>-linux-gnu`, and pin the glibc where the
                  machine it will run on is older, as in
                  aarch64-linux-gnu.2.39. Any other triple is refused by name.
                  Without it the build is this machine's own clang, which is
                  what every gate measures and what is faster
    --release     build for shipping: -O3 and cross-module inlining. The
                  default is -O1 without either, which builds 7.8x faster and
                  measures the same at run time
    -O0..-O3      optimisation level passed to the backend, whichever side of
                  --release it is written on (default -O1, or -O3 with it)
    --fast-math   allow reassociation and FMA contraction on f64 chains
    --strict-f64  disable integer representation selection (every number is f64)
    --unchecked-index
                  type `a[i]` as `T` rather than `T | undefined`, matching
                  TypeScript's default rather than noUncheckedIndexedAccess;
                  out-of-range reads then trap
    --show-repr   print what representation selection decided
    --stats       count allocations in the runtime and print the totals to
                  stderr on exit; off by default, so an ordinary build's
                  allocation path is unchanged
    --no-lto      link the runtime without cross-module inlining
    --emit-mir    print the mid-level representation and stop
    --rc-check    trap on a reference counting mistake instead of carrying on
    --tsan        build with the thread sanitiser, which is what holds the
                  claim that no counted value reaches two threads. Not with
                  `--sanitize`: the two shadow the same address space
    --sanitize    build with the address and undefined behaviour sanitisers,
                  and stop at the first thing either of them finds
    --icu=<tags>  which locales `Intl` carries data for, as a comma-separated
                  list, or `full` for every locale ICU has. The default is the
                  tags the program writes, which is what makes a formatting
                  program 2 MB rather than 33; a program that reads its tag
                  out of a request header carries them all and says so here
    --emit-llvm   same as the `emit` command
    --run         same as the `run` command"
    );
}

pub fn fail(msg: &str) -> ! {
    eprintln!("tsllvm: {msg}");
    std::process::exit(1);
}
