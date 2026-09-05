mod build;
mod config;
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
mod shard;
mod testrun;
mod ty;
mod verify;
mod wasm;

use std::path::{Path, PathBuf};
use std::process::Command;

use oxc_allocator::Allocator;

#[derive(PartialEq, Clone, Copy)]
enum Cmd {
    Build,
    Run,
    Check,
    Emit,
}

/// What the runtime is held to. `-Wcast-align` and `-Wcast-qual` are the two
/// that matter most here: the count living in the eight bytes before a pointer
/// is the load-bearing pun in the whole layout, and both of them watch it.
const C_WARNINGS: &[&str] = &[
    "-Wall",
    "-Wextra",
    "-Wpedantic",
    "-Wcast-align",
    "-Wcast-qual",
    "-Wdouble-promotion",
    "-Wsign-conversion",
    "-Wshadow",
    "-Wstrict-prototypes",
    "-Wvla",
    "-Wformat=2",
    // Calling through a function pointer of a different type is undefined even
    // where every ABI passes the arguments the same way, and it is what a
    // control-flow integrity check looks for.
    "-Wcast-function-type-strict",
    "-Wmissing-variable-declarations",
    "-Wmissing-noreturn",
    // Nothing in the runtime may warn. The suppression that used to sit here
    // was hiding `ucontext`, which is now a hand-written switch.
    "-Werror",
];

/// What `-std=c23` takes away and the runtime needs back.
///
/// Pinning the standard sets `__STRICT_ANSI__`, and libc then hides
/// `clock_gettime` behind a feature macro, so the runtime did not compile on
/// Linux at all. `_POSIX_C_SOURCE` asks for POSIX 2008, which is most of what
/// it uses, and the Darwin escape keeps kqueue visible once that narrows the
/// namespace; it is an unknown macro on Linux. POSIX alone is still not
/// enough, because glibc guards `realpath` behind `__USE_XOPEN_EXTENDED`,
/// which POSIX 2008 does not set, so `_DEFAULT_SOURCE` is the Linux
/// counterpart of the Darwin escape.
///
/// One list rather than three: these used to be literals in the build path,
/// matched again by string where the C++ path drops them, and absent from
/// `abi-check` entirely. That last omission is why `abi-check` could not
/// compile `poll.c` on glibc while every other gate was green.
const C_FEATURE_MACROS: &[&str] = &[
    "-D_POSIX_C_SOURCE=200809L",
    "-D_DARWIN_C_SOURCE",
    "-D_DEFAULT_SOURCE",
    // The XSI half, which POSIX 2008 does not imply: `posix_openpt`,
    // `grantpt`, `unlockpt` and `ptsname` are all behind it, and `pty.c` is
    // four undeclared identifiers without it. Here rather than at the top of
    // that one file for the reason the list exists at all -- a feature macro
    // the build path knows and `abi-check` does not is how `poll.c` came to
    // compile in one and not the other.
    "-D_XOPEN_SOURCE=700",
];

/// What `process.version` and `process.versions` answer, from the one place
/// this project's version is written. A literal in `rt.h` would be a second
/// copy of it, and `object_cache` hashes the flags, so changing the version
/// rebuilds the unit that reads it.
fn version_define() -> String {
    format!("-DTSLLVM_VERSION=\"{}\"", env!("CARGO_PKG_VERSION"))
}

/// The node this compiler answers `process.versions.node` with.
///
/// A compatibility claim rather than a boast, and the same one bun and deno
/// make: both report `26.3.0` beside their own key, so a cross-runtime program
/// that compares this against a floor lands in the same bucket as the other
/// two node-compatible runtimes rather than in one of its own.
///
/// Reporting it at all is the point. The field is how such a program asks
/// whether the node API surface is present, not whose binary is running.
/// Answering `undefined`, which this used to, sent every one of them past its
/// bun, deno and node branches into the browser branch, which is the surface
/// supported least here.
///
/// It is deliberately not `mise.toml`'s pin. That pin says which node
/// `just conformance` compares output against, which is a question about the
/// test bench; this says which node's API a program may expect, which is a
/// question about the runtime. Tying them would move this every time the
/// bench moved.
const NODE_COMPAT: &str = "26.3.0";

fn node_version_define() -> String {
    format!("-DTSLLVM_NODE_VERSION=\"{NODE_COMPAT}\"")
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
        Some("abi-check") => return abi_check(),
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
        Some("warm") => return warm_cache(),
        // Prints every runtime unit with the flags it takes, as JSON, for a
        // build that is not this compiler's own: the C tests under
        // `runtime/tests/` link the same units and used to read the lists
        // out of this file with `sed`. `-O<n>` and `-D<name>` after it are
        // added to the flags the runtime's own units take.
        Some("runtime-plan") => runtime_plan(&args[1..]),
        // Prints a `.wasm` module as text and stops. A fixture checked in as
        // bytes is otherwise unreadable, and a refusal names a byte offset,
        // which is only useful next to the instruction at it.
        Some("wasm") => {
            let Some(path) = args.get(1) else { fail("`tsllvm wasm` needs a file") };
            let bytes = match std::fs::read(path) {
                Ok(b) => b,
                Err(e) => fail(&format!("{path}: {e}")),
            };
            match wasm::parse(&bytes) {
                Ok(m) => {
                    print!("{}", wasm::text(&m));
                    return;
                }
                Err(r) => fail(&format!("{path}: {r}")),
            }
        }
        // Prints the matcher for one pattern and stops. The generator is below
        // the mid-level representation and answers in LLVM IR, so this is how
        // it is exercised without a program around it.
        Some("regex-ir") => {
            let pat = args.get(1).cloned().unwrap_or_default();
            let flags = args.get(2).cloned().unwrap_or_default();
            match regex::parse(&pat, &flags) {
                Ok(re) => {
                    print!("{}", regex::emit::matcher(&re, "ts.re.test"));
                    return;
                }
                Err(e) => fail(&e),
            }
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
    // BoringSSL's module is validated as one contiguous image, so a build that
    // wants to go on to its delocate step must not let the linker take the
    // module apart. Off by default because per-function sections are worth
    // 1,520,176 bytes on a program that only hashes.
    let mut fips_module = false;
    // The platform this build is for. `None` is the machine it runs on, which
    // is every build that does not say otherwise.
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
    let opt = opt.unwrap_or_else(|| if release { "-O3" } else { "-O1" }.to_string());
    let lto = lto.unwrap_or(release);

    let Some(input) = input else { return usage() };
    // Settled before anything is loaded, so a triple this compiler has not
    // built for is a sentence rather than a link error after a compile.
    let tc = Toolchain::select(target);

    let allocator = Allocator::default();
    let (graph, load_errors) = loader::load(&input, &allocator);
    let t_load = std::time::Instant::now();
    if std::env::var_os("TSLLVM_PHASES").is_some() {
        let t = &graph.timing;
        let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
        eprintln!(
            "load: {:.1} ms (read {:.1}, parse {:.1}, semantic {:.1}, renumber {:.1}, \
             scan {:.1}, resolve {:.1}, order {:.1})",
            ms(t.total()),
            ms(t.read),
            ms(t.parse),
            ms(t.semantic),
            ms(t.renumber),
            ms(t.scan),
            ms(t.resolve),
            ms(t.order),
        );
        eprintln!(
            "  {} files, {} KB, {} specifiers, {} resolved",
            graph.units.len(),
            t.bytes / 1024,
            t.specifiers,
            t.resolved,
        );
    }

    let report = |e: &infer::Error| {
        let Some(u) = graph.units.get(e.file as usize) else {
            eprintln!("tsllvm: {}", e.msg);
            return;
        };
        let (line, col) = line_col(u.source, e.span.start as usize);
        eprintln!("{}:{line}:{col}: error: {}", u.display(), e.msg);
        eprintln!("  {}", u.source.lines().nth(line - 1).unwrap_or("").trim_end());
    };
    if !load_errors.is_empty() {
        for e in &load_errors {
            report(e);
        }
        std::process::exit(1);
    }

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

    let mut analysis =
        match infer::analyze(&graph, infer::Options { strict_f64, unchecked_index }) {
            Ok(a) => a,
            Err(errs) => {
                for e in &errs {
                    report(e);
                }
                std::process::exit(1);
            }
        };
    infer::Infer::finish_layouts(&mut analysis);
    // Which pass a compilation is spending its time in. `TSLLVM_RC_STATS`
    // already reports what the counting did; this is the same shape of answer
    // for how long each half took, and it is what settled that the type
    // checker was not the cost.
    if std::env::var_os("TSLLVM_PHASES").is_some() {
        eprintln!("infer: {} ms", t_load.elapsed().as_millis());
    }

    if show_repr {
        dump_repr(&analysis, &graph);
    }

    if emit_mir {
        let mut b = build::Builder::new(&analysis, &graph);
        b.declare_globals();
        b.declare_statics();
        let built = b.build_functions().and_then(|named| {
            let body = b.build_main()?;
            let mut all = named;
            all.push(body);
            Ok(all)
        });
        match built {
            Ok(mut all) => {
                all.extend(std::mem::take(&mut b.extra));
                let mut frames = std::mem::take(&mut b.frames);
                for body in &mut all {
                    coro::split(body, &mut frames);
                    coro::seal(body);
                }
                let slots = rc::Slots::new(&analysis, &b.envs, &frames, &b.global_types(), &all);
                for body in &mut all {
                    rc::apply_frozen_facts(body, &slots);
                    rc::insert(body, &slots);
                    rc::finish_unwind_edges(body);
                }
                for (i, s) in b.strings.iter().enumerate() {
                    println!("str#{i} = {s:?}");
                }
                for body in &all {
                    println!("{body}");
                }
                return;
            }
            Err(e) => {
                report(&e);
                std::process::exit(1);
            }
        }
    }

    let module_name = input.file_name().unwrap().to_string_lossy().to_string();
    let t1 = std::time::Instant::now();
    let (ir, icu_needs) = match build_via_mir(&graph, &analysis, &module_name, fast_math, rc_check) {
        Ok(pair) => pair,
        Err(e) => {
            report(&e);
            std::process::exit(1);
        }
    };

    if std::env::var_os("TSLLVM_PHASES").is_some() {
        eprintln!("total mir and ir: {} ms", t1.elapsed().as_millis());
    }
    if cmd == Cmd::Check {
        eprintln!("{}: ok", input.display());
        return;
    }
    if emit_ir {
        print!("{ir}");
        return;
    }

    // raylib is not in a cross build's archive, its own headers belonging to
    // the window system rather than to any compiler. Said here, where the
    // program that reached it is still the subject and before 449 translation
    // units are compiled for a link that cannot happen.
    if let Some(t) = &tc.target
        && ir.contains("@ts_gfx_")
    {
        fail(&format!(
            "--target {t}: `tsllvm:gfx` needs that platform's X11 or Cocoa headers, which no compiler bundles"
        ));
    }

    // `run` builds into a cache directory so repeated runs do not litter the
    // source tree.
    let exe = match (&output, run) {
        (Some(o), _) => o.clone(),
        (None, false) => input.with_extension(""),
        (None, true) => {
            let mut p = cache_root().join("run");
            let _ = std::fs::create_dir_all(&p);
            p.push(input.file_stem().unwrap_or_default());
            p
        }
    };
    // A test binary is shared by every `tsllvm test` over the same files,
    // and one of those decides whether to build by whether the file exists.
    // Linked straight to its name, the file existed while the linker was
    // still writing it, and a second invocation started at that moment ran
    // it: `Text file busy` on a good day. So it is linked beside its name
    // and renamed into place whole.
    let staged_exe = plan.as_ref().map(|_| exe.with_extension(format!("{}.part", std::process::id())));
    let link_target = staged_exe.clone().unwrap_or_else(|| exe.clone());
    let dir = scratch_dir();

    // Everything that reaches the C. These are the cache key as well as the
    // command, so a flag added here and not passed to `runtime_objects` would
    // hand back objects built for a different program.
    let mut cflags = base_cflags(&opt);
    if stats {
        cflags.push("-DTS_STATS".into());
    }
    // Poison a block before it returns to the free list and trap on a count
    // that has gone wrong, so a mistake in the release pass is a crash at the
    // point of the mistake rather than a plausible wrong answer later.
    if rc_check {
        cflags.push("-DTS_RC_CHECK".into());
    }
    // Undefined behaviour is the one thing the warning set cannot see, because
    // it is about values rather than about shapes. `-fno-sanitize-recover`
    // makes the first one fatal rather than a line on stderr nobody reads.
    //
    // `--tsan` is the other one and is not a variation on it: address and
    // thread cannot both be on, their shadow memories being two claims on the
    // same address space, so a build says which. What it is for is the claim
    // `tsllvm:parallel` and `node:worker_threads` rest on, which is that no
    // counted value ever reaches two threads. The positive reference-count
    // path is a plain increment by design, so if that claim is ever wrong this
    // is what says so, and it is the only tool that can: `--rc-check` counts
    // and cannot see a race, and a wrong count from a lost update is a use
    // after free rather than a wrong number.
    let sanitize_flags: &[&str] = if tsan {
        &["-fsanitize=thread", "-fno-omit-frame-pointer", "-g"]
    } else {
        &[
            "-fsanitize=address,undefined",
            "-fno-sanitize-recover=all",
            "-fno-omit-frame-pointer",
            // The bump allocator hands out slices of a `malloc`ed chunk, so
            // the sanitiser sees one live block and cannot tell one value from
            // the next inside it. Leaks it can still see, and those are what
            // the counting is for.
            "-g",
        ]
    };
    if sanitize && tsan {
        fail(
            "`--sanitize` and `--tsan` cannot both be on: address and thread each map the \
             whole address space to a shadow of their own, and clang refuses the pair",
        );
    }
    // Everything below asks "is a sanitiser on" rather than which, because
    // what it decides is the same either way: dead stripping is off, the ICU
    // archive arrives whole, and the C++ shim is neither bitcode nor
    // instrumented.
    let sanitize = sanitize || tsan;
    if sanitize {
        cflags.extend(sanitize_flags.iter().map(|s| (*s).to_string()));
    }
    // The runtime is a separate translation unit, so without this every call
    // into it survives as a call. That costs nothing today, where the calls
    // left are large ones like ts_str_replace, but refcounting puts a
    // two-instruction dup and drop on the hot path and those have to inline.
    // Under `-flto` the cached objects are bitcode, so this holds either way.
    if lto {
        cflags.push("-flto".into());
    }
    let runtime = runtime_objects(&cflags, &opt, sanitize, sanitize_flags, fips_module, &tc);

    // Everything that reaches the program's own module, which is the key of
    // the object cache as well as the command that fills it.
    let mut asm_flags: Vec<String> = vec![opt.clone(), "-Wno-override-module".into()];
    // A section per function and per constant, which is what lets
    // `--gc-sections` take the program's own object apart the way it already
    // takes the runtime archive apart.
    //
    // Not under the sanitisers, for the reason `runtime_objects` gives: ASan's
    // module constructor lands in a section of its own while `.init_array`
    // still points at it, and the link fails with "defined in discarded
    // section". `--gc-sections` is off there anyway.
    if sanitize {
        asm_flags.extend(sanitize_flags.iter().map(|s| (*s).to_string()));
    } else {
        asm_flags.push("-ffunction-sections".into());
        asm_flags.push("-fdata-sections".into());
    }
    if lto {
        asm_flags.push("-flto".into());
    }
    // The module in pieces, assembled at once. Everything before this has had
    // the whole of it, so what is being divided is the backend's work and
    // nothing else; `src/shard.rs` carries why nothing is ever copied.
    let chunks = shard::split(&ir, shard_count(&ir));
    let mut objects = program_objects(&dir, &chunks, &asm_flags, &tc);
    // The locale data this program reaches, sliced to it and compiled beside
    // its own object rather than shared. `NEXT-ICU.md` has the two axes; this
    // is the one worth 31.6 MB.
    if let Some(o) = icu_data_object(&dir, &ir, &icu_needs, &icu_slice, &opt, &tc) {
        objects.push(o);
    }

    let mut cc = tc.command(false);
    cc.args(&asm_flags);
    let status = cc
        .args(&objects)
        // Every Node-API addon the program imports, linked rather than opened.
        //
        // Before the runtime archive rather than after it. A static archive is
        // scanned once, in order, and a member is taken only for a symbol
        // already undefined: with the addon after it, nothing had yet asked
        // for `napi_*` and the whole surface was left out, so `swc` failed to
        // link against a runtime that defines every symbol it imports.
        .args(napi_link(&graph))
        .args(&runtime)
        .arg("-lm")
        // The display and the driver, for a program that reached `tsllvm:gfx`.
        //
        // Asked for by what the module emitted rather than by what it imported:
        // these libraries are the X server's and the GPU vendor's, they cannot
        // be vendored, and requiring them on a machine that is compiling a
        // command-line program would make every build depend on a display. A
        // program with no `ts_gfx_` call in it therefore links exactly what it
        // did before this existed.
        .args(gl_libraries(&ir))
        // `ada` is the only thing left asking for this, and it asks for the
        // whole standard library rather than a corner of it: it is C++ and it
        // builds `std::string`. A program that never mentions a URL reaches no
        // member of it and links none, which is what the archive granularity
        // below is for.
        //
        // The personality used to be the other half of this, and is not any
        // more. `runtime/personality.c` is the routine the landing pads name,
        // so a program with a `try` in it no longer reaches libstdc++ for one
        // function and carries its terminate handler behind it: a hello world
        // is 42,616 bytes with the C++ one and 17,824 with ours.
        //
        // Which library it is still differs: macOS has libc++ beside
        // libSystem, and on Linux libstdc++ is what clang already depends on
        // while libc++abi is a package a user would have to install for no
        // other reason.
        //
        // Linked statically on Linux, because loading it is 285 microseconds
        // of dynamic relocation before `main` and a command-line program's
        // whole run is under a millisecond.
        //
        // Under zig the C++ library is libc++, which it carries for every
        // target it knows; libstdc++ belongs to the machine and there is no
        // copy of it for another one.
        .args(if tc.cross() || cfg!(target_os = "macos") {
            vec!["-lc++".to_string()]
        } else {
            vec![
                "-Wl,-Bstatic".to_string(),
                "-lstdc++".to_string(),
                "-Wl,-Bdynamic".to_string(),
            ]
        })
        // A program that reaches no C++ should not carry a dependency on the
        // C++ standard library, and one that reaches none of the runtime
        // should not carry that either. The linker knows what was used.
        // Under the sanitisers this drops the section holding ASan's module
        // constructor while `.init_array` still points at it, and every
        // program that reaches C++ fails to link with "defined in discarded
        // section". Dead stripping is a size argument and `--sanitize` is not
        // a size build, so it simply does not apply there.
        //
        // Which flag it is follows the target rather than the host: a cross
        // build here only ever names an ELF platform, so it takes the ELF
        // spelling whichever machine asked for it.
        .args(match (!tc.cross() && cfg!(target_os = "macos"), sanitize) {
            (_, true) => &[][..],
            (true, false) => &["-Wl,-dead_strip", "-Wl,-dead_strip_dylibs"][..],
            (false, false) => &["-Wl,--gc-sections", "-Wl,--as-needed"][..],
        })
        // The symbol table, which is a tenth to a fifth of every binary here
        // and which nothing at run time reads. The one thing that would is
        // `backtrace_symbols_fd` in `core.c`, and that sits inside
        // `#ifdef TS_RC_CHECK`; a sanitiser report wants them too. So both of
        // those keep their symbols and everything else loses them:
        // `tests/conformance/url.ts` is 1,069,312 bytes with them and
        // 871,816 without.
        //
        // ELF only. macOS strips with `strip -x` after the fact rather than a
        // linker flag, and nothing here can test that.
        .args(match (!tc.cross() && cfg!(target_os = "macos"), sanitize || rc_check) {
            (false, false) => &["-Wl,--strip-all"][..],
            _ => &[][..],
        })
        .arg("-o")
        .arg(&link_target)
        .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(_) => fail("clang failed to link the module"),
        Err(e) => fail(&format!("could not run clang: {e}")),
    }
    if let Some(staged) = &staged_exe {
        // Another invocation may have won the race, and its binary is as
        // good as this one: the key is the sources.
        if std::fs::rename(staged, &exe).is_err() && !exe.is_file() {
            fail(&format!("could not move the test binary into {}", exe.display()));
        }
        let _ = std::fs::remove_file(staged);
    }

    // The `.ll` has been consumed by clang and is not wanted again. Every
    // path that gets this far removes it; the ones that do not are what
    // `sweep_stale` is for, because `fail` exits and unwinds nothing.
    drop_scratch(&dir);

    if let Some(p) = &plan {
        std::process::exit(testrun::run(p));
    }
    if run {
        let path = if exe.is_absolute() { exe } else { PathBuf::from(".").join(&exe) };
        let code = Command::new(path)
            .args(&program_args)
            .status()
            .map(|s| s.code().unwrap_or(1))
            .unwrap_or(1);
        std::process::exit(code);
    }
    eprintln!("wrote {}", exe.display());
}

/// Prints what representation selection decided, one line per `number`.
fn dump_repr(a: &infer::Analysis, graph: &loader::Graph<'_>) {
    let mut rows: Vec<(String, &'static str)> = Vec::new();
    for (sym, ty) in &a.var_ty {
        if !ty.is_num() {
            continue;
        }
        let r = a.var_repr.get(sym).copied().unwrap_or(crate::ty::Repr::Int);
        rows.push((
            graph.symbol_name(*sym).to_string(),
            if r == crate::ty::Repr::Int { "i64" } else { "double" },
        ));
    }
    rows.sort();
    eprintln!("-- representation selection --");
    for (n, r) in rows {
        eprintln!("  let {n:<20} {r}");
    }
    for (name, f) in &a.fns {
        let ps: Vec<&str> = f
            .param_repr
            .iter()
            .map(|r| if *r == crate::ty::Repr::Int { "i64" } else { "double" })
            .collect();
        let ret = if f.ret_repr == crate::ty::Repr::Int { "i64" } else { "double" };
        eprintln!("  fn  {name:<20} ({}) -> {}", ps.join(", "), if f.ret == crate::ty::Ty::Void { "void" } else { ret });
    }
    eprintln!("  bounds checks removed: {}", a.unchecked.len());
}

/// Compiles the runtime and checks every helper it exports against the table
/// the emitter writes its `declare` lines from. A signature that disagrees is
/// IR that verifies and then miscompiles, so this is the one place both halves
/// are looked at together.
/// Compiles the runtime for the default flags and stops.
///
/// The flag set has to be the one an ordinary build uses or this warms a cache
/// nothing will read, which is why it goes through `runtime_objects` rather
/// than assembling a list of its own.
/// Everything that reaches the C and does not depend on a flag the caller
/// passed. `warm` and an ordinary build must agree about this exactly, because
/// it is most of the cache key: a difference here warms a directory nothing
/// will ever look in.
fn base_cflags(opt: &str) -> Vec<String> {
    let mut cflags: Vec<String> = vec![
        opt.to_string(),
        // The runtime is compiled with the C standard pinned and every warning
        // that has ever caught something here turned on. Without `-std` it was
        // whatever the toolchain happened to default to, so a compiler upgrade
        // could change the language under it.
        "-std=c23".into(),
    ];
    cflags.extend(C_FEATURE_MACROS.iter().map(|s| (*s).to_string()));
    cflags.push(version_define());
    cflags.push(node_version_define());
    cflags.extend(C_WARNINGS.iter().map(|s| (*s).to_string()));
    // C has no exceptions, so clang marks every function in the runtime
    // `nounwind`. Under LTO that is fatal rather than untidy: `ts_throw`
    // inlines into its caller, the caller inherits the claim, and LLVM deletes
    // the unwind edge of every `invoke` reaching it, which deletes the cleanup
    // pads and the releases in them. The throw then reports itself uncaught.
    // This says what is true, that an exception passes through the runtime.
    cflags.push("-fexceptions".into());
    cflags.push("-fno-math-errno".into());
    // A section per function and per object, so `--gc-sections` can strip what
    // a program does not reach.
    //
    // Under LTO this changes nothing: the whole runtime is one module by then
    // and the optimiser has already dropped it. Without LTO it is the whole
    // difference, because the linker takes an archive member whole: a hello
    // world was 1,885,672 bytes in a default build and 17,824 in a release
    // one, and every byte of the gap was BoringSSL arriving behind one symbol
    // in `crypto.c`. BoringSSL has carried these flags since it was vendored,
    // for the same reason and with the same number beside it.
    cflags.push("-ffunction-sections".into());
    cflags.push("-fdata-sections".into());
    cflags
}

fn warm_cache() {
    let started = std::time::Instant::now();
    let dir = runtime_dir();
    let unpacked = started.elapsed();
    // Both sets, because both are what a session compiles against: the
    // default build wants `-O1` objects and `--release` wants `-O3` bitcode,
    // and paying for one of them on the first real build is exactly what this
    // command exists to avoid.
    let tc = Toolchain::select(None);
    let dev = base_cflags("-O1");
    let _ = runtime_objects(&dev, "-O1", false, &[], false, &tc);
    let mut cflags = base_cflags("-O3");
    cflags.push("-flto".into());
    let objects = runtime_objects(&cflags, "-O3", false, &[], false, &tc);
    eprintln!(
        "runtime unpacked to {} in {:.2}s, and built in {:.2}s",
        dir.display(),
        unpacked.as_secs_f64(),
        started.elapsed().as_secs_f64() - unpacked.as_secs_f64(),
    );
    // The archive on stdout and nothing else, so a script can use it. The C
    // tests link against this rather than compiling BoringSSL a second time:
    // they define every `ts_` symbol themselves, so archive granularity means
    // the only members pulled out of it are the ones nothing else provides.
    if let Some(a) = objects.first() {
        println!("{}", a.display());
    }
}

/// `tsllvm runtime-plan`: the units and flags `runtime_objects` would
/// compile, printed rather than compiled.
fn runtime_plan(args: &[String]) -> ! {
    let mut opt = "-O2".to_string();
    let mut defines: Vec<String> = Vec::new();
    for a in args {
        if a.starts_with("-O") {
            opt = a.clone();
        } else if a.starts_with("-D") {
            defines.push(a.clone());
        } else {
            fail(&format!("runtime-plan: unknown argument {a}"));
        }
    }
    let tc = Toolchain::select(None);
    let mut cflags = base_cflags(&opt);
    cflags.extend(defines);
    let units = runtime_units(&cflags, &opt, false, &[], false, &tc);
    let dir = runtime_dir();
    let kind_of = |u: &Unit| -> &'static str {
        let name = u.src.strip_prefix(&dir).unwrap_or(&u.src).to_string_lossy().into_owned();
        if name.starts_with("vendor/boringssl/") {
            if name.ends_with(".S") { "boringssl-asm" } else { "boringssl" }
        } else if name.starts_with("vendor/icu/") {
            "icu"
        } else if u.cxx {
            "cxx"
        } else if u.vendored {
            "vendor"
        } else {
            "runtime"
        }
    };
    let list: Vec<serde_json::Value> = units
        .iter()
        .map(|u| {
            serde_json::json!({
                "src": u.src.display().to_string(),
                "name": u.src.strip_prefix(&dir).unwrap_or(&u.src).display().to_string(),
                "obj": u.obj,
                "flags": u.flags,
                "cxx": u.cxx,
                "vendored": u.vendored,
                "kind": kind_of(u),
            })
        })
        .collect();
    let doc = serde_json::json!({
        "runtime_dir": dir.display().to_string(),
        "include": vendor_include(),
        "cc": tc.cc,
        "cxx": tc.cxx,
        "features": C_FEATURE_MACROS,
        "version": env!("CARGO_PKG_VERSION"),
        "node_version": NODE_COMPAT,
        "icu_data": ICU_DATA_UNIT,
        "units": list,
    });
    println!("{}", serde_json::to_string_pretty(&doc).unwrap_or_default());
    std::process::exit(0)
}

fn abi_check() {
    // One unit at a time, because `-o -` cannot hold more than one output. A
    // helper and the layout it takes need not live in the same file, so the
    // table is checked against the runtime's IR as a whole rather than per
    // unit, and the pieces are concatenated first.
    //
    // The C++ units this project wrote are in it too. `math.cpp` exports
    // `ts_math_*`, which the table declares like any other helper, and without
    // them here the check passed while the link failed: the whole point of it
    // is that the two halves cannot disagree.
    let mut ir = String::new();
    let cxx: Vec<PathBuf> = locate_vendor_cxx()
        .into_iter()
        .filter(|p| !p.components().any(|c| c.as_os_str() == "vendor"))
        .collect();
    let c_units = locate_runtime();
    let c_end = c_units.len();
    for (i, unit) in c_units.into_iter().chain(cxx).enumerate() {
        // The same standard and the same feature macros the build uses, and
        // for the C half the macros are not optional: without them glibc hides
        // `clock_gettime` and this cannot compile `poll.c` at all, so the
        // check that holds the ABI together never ran on Linux.
        let mut flags: Vec<&str> = vec!["-S", "-emit-llvm", "-O0", "-o", "-"];
        let define = version_define();
        let node_define = node_version_define();
        if i < c_end {
            flags.push("-std=c23");
            flags.extend(C_FEATURE_MACROS);
            flags.push(&define);
            flags.push(&node_define);
            // The same defines the build gives `sqlite.c`, because half of
            // them decide what `sqlite3.h` declares: without them this cannot
            // compile the file at all and the check that holds the two halves
            // of the ABI together never runs.
            if RUNTIME_UNITS[i] == "sqlite.c" {
                flags.extend(SQLITE_DEFINES);
            }
        } else {
            flags.push("-std=c++20");
        }
        // This machine's compiler, never a target's: what is being checked is
        // that the runtime's C surface and the table the emitter writes its
        // `declare` lines from describe the same ABI, and both are this
        // build's.
        let out = Command::new(clang())
            .args(&flags)
            .args(vendor_include())
            .arg(&unit)
            .output();
        match out {
            Ok(o) if o.status.success() => ir.push_str(&String::from_utf8_lossy(&o.stdout)),
            Ok(o) => fail(&format!(
                "could not compile {}:\n{}",
                unit.display(),
                String::from_utf8_lossy(&o.stderr)
            )),
            Err(e) => fail(&format!("could not run clang: {e}")),
        }
    }
    let mut problems = rt::check_abi(&ir);
    problems.extend(rt::check_layouts(&ir, emit::PRELUDE));
    // The other end of the same join: a member's lowering names a helper, and
    // nothing until now compared that name against the runtime's table.
    problems.extend(api::check_table());
    // And the record shapes, whose two halves are the compiler's layout rule
    // and a C struct. A field added on one side and not the other is silent
    // memory corruption rather than a build failure, which is why this
    // compares them rather than trusting either.
    problems.extend(api::record::check(&ir));
    // And every event's listener helper, which is the same join one rung up:
    // an event is a member whose signature the literal at the call decides.
    problems.extend(api::event::check());
    if problems.is_empty() {
        eprintln!(
            "runtime ABI: {} helpers, {} layouts, {} records and {} events agree with the table, and {} members agree with them",
            rt::count(),
            rt::shared_layouts(),
            api::record::count(),
            api::event::count(),
            api::member_count()
        );
        return;
    }
    for p in &problems {
        eprintln!("tsllvm: {p}");
    }
    std::process::exit(1);
}

fn clang() -> String {
    std::env::var("TSLLVM_CLANG").unwrap_or_else(|_| "clang".into())
}

/// Which compiler drives a build, and what it is building for.
///
/// Everything without `--target` is the machine's own clang building for the
/// machine, which is every build this project did before cross-compilation and
/// is what the gates measure. A target that is not this machine needs the
/// target's headers and its libc, and clang carries neither: `zig cc` carries
/// both, for every platform it knows, in one download. So the flag selects the
/// driver rather than the driver being a setting of its own.
///
/// `zig cc` is not the default and is not faster. Measured on the same module
/// at `-O1`, clang 22 assembles it in 249 ms and zig's clang 21 in 330. What
/// it is, is the only one of the two that can answer for another platform.
#[derive(Clone)]
struct Toolchain {
    /// The command and the arguments in front of whatever a compile writes:
    /// `["clang"]`, or `["zig", "cc"]` for a target.
    cc: Vec<String>,
    /// The same for a unit that is C++. `zig cc` carries no C++ standard
    /// library headers, so `ada.cpp` fails on `#include <memory>` under it and
    /// `zig c++` is what has them.
    cxx: Vec<String>,
    /// The triple a build asked for, where it asked for one.
    target: Option<String>,
}

impl Toolchain {
    /// The driver for a target, or the host's clang where there is none.
    ///
    /// A triple this compiler has not built for is refused by name rather than
    /// attempted: what a wrong sysroot produces is a link error a page long,
    /// several layers below anything the person who asked for it wrote.
    fn select(target: Option<String>) -> Toolchain {
        let Some(t) = target else {
            let cc = vec![clang()];
            return Toolchain { cxx: cc.clone(), cc, target: None };
        };
        // Only what has been built and run. `NEXT-CLI.md` and `README.md`
        // carry what each of the others is missing; the messages here say it
        // where a person asking for one will read it.
        if !t.contains("-linux-gnu") && !t.contains("-linux-musl") {
            let why = if t.contains("macos") || t.contains("darwin") || t.contains("ios") {
                "the raylib units need the macOS SDK's frameworks, which no compiler bundles"
            } else if t.contains("windows") {
                "`statx`, `arc4random_buf` and the poller are POSIX, and there is no win32 arm behind them"
            } else {
                "this compiler builds `<arch>-linux-gnu` and `<arch>-linux-musl`, and nothing else yet"
            };
            fail(&format!("--target {t}: {why}"));
        }
        if which(&PathBuf::from("zig")).is_none() {
            fail(&format!(
                "--target {t} needs zig on the path: it carries the target's headers and libc, and clang carries neither"
            ));
        }
        Toolchain {
            cc: vec!["zig".into(), "cc".into()],
            cxx: vec!["zig".into(), "c++".into()],
            target: Some(t),
        }
    }

    /// Whether this is building for something other than the machine it runs
    /// on, which is the question the raylib units and the link flags ask.
    fn cross(&self) -> bool {
        self.target.is_some()
    }

    /// A command with the driver and the target already on it. `cxx` picks the
    /// C++ driver, which only matters under zig.
    fn command(&self, cxx: bool) -> Command {
        let argv = if cxx { &self.cxx } else { &self.cc };
        let mut c = Command::new(&argv[0]);
        c.args(&argv[1..]);
        if let Some(t) = &self.target {
            c.arg("-target").arg(t);
        }
        c
    }

    /// Everything a cache key has to cover about the toolchain: which programs
    /// they are, where they are, and what they were asked to build for.
    ///
    /// The path and its stamp rather than the name alone, because a name
    /// resolved to a newer compiler is a build linking objects an older one
    /// produced, which is a miscompile rather than a stale timestamp.
    fn hash_into(&self, h: &mut impl std::hash::Hasher) {
        use std::hash::Hash;
        for argv in [&self.cc, &self.cxx] {
            argv.hash(h);
            let p = which(&PathBuf::from(&argv[0])).unwrap_or_else(|| PathBuf::from(&argv[0]));
            p.hash(h);
            if let Ok(m) = std::fs::metadata(&p) {
                m.len().hash(h);
                if let Ok(t) = m.modified() {
                    t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).ok().hash(h);
                }
            }
        }
        self.target.hash(h);
    }
}

/// Where a program actually is, resolved the way the shell resolves it.
fn which(name: &Path) -> Option<PathBuf> {
    if name.components().count() > 1 {
        return name.is_file().then(|| name.to_path_buf());
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).map(|d| d.join(name)).find(|c| c.is_file())
}

/// The runtime, compiled once per distinct set of flags and reused after that.
///
/// Two thirds of every build used to be recompiling four thousand lines of C
/// that had not changed, which the test suites pay several hundred times over.
/// Under `-flto` an object is a bitcode wrapper, so the optimiser is handed
/// exactly what it was handed when the sources went in directly and the output
/// is byte for byte the same.
///
/// The key is the whole correctness argument. It covers the compiler binary,
/// every flag that reaches the C, and the bytes of every runtime source and
/// header. Miss one of those and a build links a stale runtime against fresh
/// IR, which is a wrong answer rather than a slow build.
/// Every translation unit the runtime is made of, each with the flags it
/// takes at this level. What `runtime_objects` compiles, and what
/// `tsllvm runtime-plan` prints for a build that is not this compiler's own,
/// which is how the C tests under `runtime/tests/` compile the same units
/// with the same flags rather than a copy of the list.
fn runtime_units(
    cflags: &[String],
    opt_level: &str,
    sanitize: bool,
    sanitize_flags: &[&str],
    fips_module: bool,
    tc: &Toolchain,
) -> Vec<Unit> {
    let sources = locate_runtime();
    let vendored = locate_vendor();
    let vendored_cxx = locate_vendor_cxx();
    let boringssl = locate_boringssl();
    let boringssl_asm = locate_boringssl_asm();
    let icu = locate_icu();

    // The vendored ones are compiled from the same flags with this project's
    // warnings taken back out, which is the only difference between them.
    let mut vendor_flags: Vec<String> =
        cflags.iter().filter(|f| !C_WARNINGS.contains(&f.as_str())).cloned().collect();
    // nghttp2 reads a `config.h` for the four things it asks the platform, and
    // the one beside its sources is written down rather than generated. Its
    // own build defines this the same way; without it the library compiles
    // with no `<arpa/inet.h>` and calls `htonl` undeclared.
    vendor_flags.push("-DHAVE_CONFIG_H".into());
    // The C++ ones take the same set again with the standard swapped and the
    // feature macros dropped. Those narrow what libc's headers declare, which
    // is what the C half wants and what the C++ standard library's own headers
    // are not written against; `ada` asks nothing of POSIX either way.
    let cxx_flags: Vec<String> = vendor_flags
        .iter()
        .filter(|f| f.as_str() != "-std=c23" && !C_FEATURE_MACROS.contains(&f.as_str()))
        .cloned()
        .chain(["-std=c++20".to_string()])
        .collect();
    // The same again for the units that cannot throw, which is every C++ one
    // except `ada`.
    //
    // This is worth a flag of its own because of what one reference costs.
    // Compiled as C++, `dtoa.cpp` names a personality routine even though
    // Dragonbox neither allocates nor throws, and `text.c` calls it for every
    // number a program prints. That reference reaches libstdc++'s
    // `eh_personality.o`, which reaches `terminate`, `__cxa_throw` and
    // `eh_alloc.o` behind it: 24,792 bytes and 21.6 microseconds of startup in
    // a hello world, for a handler nothing can reach. Measured with
    // `-Wl,-y,__gxx_personality_v0`, which names `dtoa.cpp.o` as the only
    // thing asking.
    let cxx_nothrow_flags: Vec<String> =
        cxx_flags.iter().cloned().chain(["-fno-exceptions".to_string()]).collect();

    // BoringSSL, which takes a set of its own because almost none of the
    // above applies to it.
    //
    // Every flag here was measured against a working TLS client, from the
    // 2,608,784 bytes a stock cmake `Release` build produces down to
    // 1,408,104, and `NEXT-TLS.md` carries the ladder:
    //
    // - `-ffunction-sections -fdata-sections` is the whole story and worth
    //   1,551,120 bytes to 30,944 on a program that only hashes. Without it
    //   `bcm.cc.o`, the module holding every primitive, is one 740 KB
    //   translation unit the linker must take whole for a single `SHA256`.
    // - `-fno-exceptions -fno-rtti` leaves two compiler-emitted references to
    //   the C++ standard library, which `cxxshim.cc` answers, so no program
    //   here links libstdc++ for crypto any more than for a `throw`.
    // - `-DOPENSSL_SMALL` drops the P-256 and curve25519 precomputed tables,
    //   204,800 bytes, and costs nothing symmetric: AES-GCM measured 27,027
    //   MB/s against 26,771 without it, and SHA-256 2,605 against 2,579.
    // - `-fvisibility=hidden` and `-DNDEBUG` are what BoringSSL's own build
    //   passes, and leaving them out cost 24,584 bytes on the same program.
    //
    // `-flto` is deliberately not here even when the rest of the build has it.
    // It is worth 4,112 bytes on a hashing program and costs 176,152 on one
    // that opens a connection, because inlining across the protocol code grows
    // it faster than dead stripping shrinks it.
    let mut bssl_flags: Vec<String> = vec![
        "-std=gnu++17".into(),
        opt_level.into(),
        "-DNDEBUG".into(),
        "-DOPENSSL_SMALL".into(),
        "-DBORINGSSL_IMPLEMENTATION".into(),
        "-fno-exceptions".into(),
        "-fno-rtti".into(),
        "-fvisibility=hidden".into(),
        "-fno-common".into(),
        "-fno-strict-aliasing".into(),
        "-fno-asynchronous-unwind-tables".into(),
        "-Wa,--noexecstack".into(),
    ];
    // Not instrumented, even under `--sanitize`.
    //
    // What that gate is for is this project's own memory operations, and
    // BoringSSL is somebody else's code with its own. Instrumenting it puts an
    // ASan module constructor and destructor in each of 405 translation units,
    // and under `-flto` the combined object references them from
    // `.init_array` while their sections are discarded, so every program that
    // reaches C++ fails to link. Sanitised code calling uninstrumented code is
    // ordinary; what is lost is coverage of a library this gate never claimed.
    // The assembly takes none of the C++ half of that, and is where the speed
    // is: SHA on the SHA extensions, AES-GCM on VAES, the bignum cores.
    let mut bssl_asm_flags: Vec<String> = vec![
        opt_level.into(),
        "-DNDEBUG".into(),
        "-fno-asynchronous-unwind-tables".into(),
        "-Wa,--noexecstack".into(),
    ];

    // ICU4C, which takes a set of its own for the reason BoringSSL does:
    // almost none of the C set applies to it.
    //
    // `-frtti` is not optional and is why this is not `bssl_flags` with the
    // standard swapped. `unifiedcache.h` compares `typeid(*this)` and
    // `uniset_props.cpp` reaches for a `dynamic_cast`, so the library does not
    // compile without it. Exceptions it genuinely does not need: ICU carries
    // every failure in a `UErrorCode`, and `-fno-exceptions` compiles all 456
    // units without one `try` in the way.
    //
    // `-ffunction-sections -fdata-sections` is worth here what it is there.
    // ICU is one library whose members reach each other, so a program that
    // formats a number takes 1,420,896 bytes of it with them and 5,614,576
    // without, measured on the same program against the same data.
    //
    // `-flto` is deliberately absent, as it is for BoringSSL: 456 C++
    // translation units through the link would be paid on every cold build
    // for inlining across a library this project calls at seven entry points.
    //
    // Nor instrumented under `--sanitize`, which is what building this set
    // from nothing rather than from `cflags` says: the sanitiser flags never
    // reach it. The mechanism is BoringSSL's, one ASan module constructor per
    // translation unit referenced from `.init_array` while its section is
    // discarded, and so is the argument. What that gate is for is this
    // project's own memory operations, and ICU is somebody else's code with
    // its own; what is lost is coverage it never claimed.
    let mut icu_flags: Vec<String> = vec![
        // ICU 78 is a C++17 library. The rest of the C++ here is `-std=c++20`,
        // which it also compiles under; the standard it documents is the one
        // it gets, so an upgrade is not also a language change.
        "-std=c++17".into(),
        opt_level.into(),
        "-DNDEBUG".into(),
        // What tells the headers there is no shared library on the other side
        // of them, so nothing is declared `__declspec(dllimport)` and the
        // symbols resolve inside this link.
        "-DU_STATIC_IMPLEMENTATION=1".into(),
        "-fno-exceptions".into(),
        "-fvisibility=hidden".into(),
        // Somebody else's code, and this project's warning set is C's. ICU
        // builds clean under its own and reports things nobody here can act on
        // under ours.
        "-w".into(),
    ];

    // Per-function sections are what make a hashing program 30,944 bytes
    // rather than 1,551,120, and they are also what a FIPS build cannot have:
    // the module is validated as one contiguous image, so the linker must not
    // be able to take it apart. `--fips-module` keeps it whole and pays the
    // size, for a build that wants to go on to BoringSSL's own delocate step.
    // It is not a validated build on its own and does not claim to be.
    //
    // And not under the sanitisers either. ASan puts its module constructor in
    // a `.text.asan.module_ctor` section and references it from `.init_array`;
    // with per-function sections the linker discards the one and keeps the
    // reference, and every program that reaches C++ fails to link with
    // "defined in discarded section". Size is not what `--sanitize` is for.
    if !fips_module && !sanitize {
        bssl_flags.push("-ffunction-sections".into());
        bssl_flags.push("-fdata-sections".into());
        bssl_asm_flags.push("-ffunction-sections".into());
        bssl_asm_flags.push("-fdata-sections".into());
        icu_flags.push("-ffunction-sections".into());
        icu_flags.push("-fdata-sections".into());
    }

    // Every unit, with the flags it takes and the name its object gets.
    let mut units: Vec<Unit> = Vec::new();
    // `runtime/sqlite.c` takes the same defines the amalgamation does, because
    // half of them decide what `sqlite3.h` declares rather than what
    // `sqlite3.c` compiles: without `SQLITE_ENABLE_SESSION` there is no
    // `sqlite3_session` type at all, and the file that uses one does not
    // build. Anything that includes a vendored header has to see the flags
    // that header was configured with.
    let runtime_sqlite: Vec<String> =
        cflags.iter().cloned().chain(SQLITE_DEFINES.iter().map(|d| (*d).into())).collect();
    for (i, p) in sources.iter().enumerate() {
        let name = RUNTIME_UNITS[i];
        let flags = if name == "sqlite.c" { &runtime_sqlite } else { cflags };
        units.push(Unit::new(p, name, flags));
    }
    // raylib takes the vendor flags and four defines of its own: which platform
    // backend `rcore.c` compiles in, which GL profile `rlgl.h` targets, and
    // which window system GLFW builds against. Without the first two it
    // compiles to a library with no platform at all, and `rglfw.c` refuses
    // outright with "Cannot disable Wayland and X11 at the same time".
    //
    // `-fno-strict-aliasing` is raylib's own Makefile's and stays: its image
    // and mesh code reads the same buffer through more than one element type.
    // Wayland is not built. It needs `wayland-scanner` and the protocol XML at
    // build time, which is a code generator this project would have to carry
    // and run; X11 through XWayland is what a Wayland session gives a program
    // that asks for X11, and that is what this does today.
    let raylib_flags: Vec<String> = vendor_flags
        .iter()
        .cloned()
        .chain([
            "-DPLATFORM_DESKTOP_GLFW".to_string(),
            "-DGRAPHICS_API_OPENGL_33".to_string(),
            "-D_GLFW_X11".to_string(),
            "-D_GNU_SOURCE".to_string(),
            "-fno-strict-aliasing".to_string(),
            // Somebody else's code, and clang warns about it by default even
            // with this project's own set filtered out: a tautological pointer
            // comparison in stb_vorbis, which nobody here can act on and which
            // would otherwise print on every build a program ever does.
            "-w".to_string(),
        ])
        .collect();
    // `rglfw.c` defines `_GNU_SOURCE` itself, guarded on not already having
    // one, and then warns that ours redefined it. It is the one raylib unit
    // that wants the macro left alone, which is what raylib's own Makefile
    // says too.
    let rglfw_flags: Vec<String> =
        raylib_flags.iter().filter(|f| *f != "-D_GNU_SOURCE").cloned().collect();
    let sqlite_flags: Vec<String> =
        vendor_flags.iter().cloned().chain(SQLITE_DEFINES.iter().map(|d| (*d).into())).collect();
    for (i, p) in vendored.iter().enumerate() {
        let name = VENDOR_UNITS[i];
        let flags = match name {
            "vendor/raylib/rglfw.c" => &rglfw_flags,
            n if n.starts_with("vendor/raylib/") || n.starts_with("vendor/raygui/") => {
                &raylib_flags
            }
            "vendor/sqlite/sqlite3.c" => &sqlite_flags,
            _ => &vendor_flags,
        };
        units.push(Unit::new(p, name, flags));
    }
    // `cxxshim.cc` is the one unit that must not be bitcode. Its
    // `__throw_out_of_range_fmt` is weak so that libstdc++'s real one wins
    // wherever `ada` puts that library on the line, and weak resolution
    // against an archive is something the linker does and the LTO plugin does
    // not: as bitcode the symbol is claimed before libstdc++ is consulted and
    // the link fails with a duplicate definition, which is what every URL
    // program did.
    // Nor instrumented, for a reason that follows from not being bitcode. An
    // ASan-instrumented object that is not bitcode puts its module constructor
    // in a comdat the LTO object also defines, and the linker keeps the
    // reference while discarding the definition: "defined in discarded
    // section", on every program that reaches C++. There is nothing here for a
    // sanitiser to find anyway, the whole file being `free` and `abort`.
    let shim_flags: Vec<String> = cxx_nothrow_flags
        .iter()
        .filter(|f| f.as_str() != "-flto" && !sanitize_flags.contains(&f.as_str()))
        .cloned()
        .collect();
    for (i, p) in vendored_cxx.iter().enumerate() {
        let name = VENDOR_CXX_UNITS[i];
        let flags = match name {
            "cxxshim.cc" => &shim_flags,
            n if CXX_THROWS.contains(&n) => &cxx_flags,
            _ => &cxx_nothrow_flags,
        };
        units.push(Unit::new(p, name, flags));
    }
    for (i, p) in boringssl.iter().enumerate() {
        units.push(Unit::new(p, BORINGSSL_UNITS[i], &bssl_flags));
    }
    for (i, p) in boringssl_asm.iter().enumerate() {
        units.push(Unit::new(p, BORINGSSL_ASM[i], &bssl_asm_flags));
    }
    // One define per library, which is the whole of what ICU's own build
    // system contributes here. Each says which of the two a unit is compiling
    // into, and the headers read it to decide what is exported; a `common`
    // unit built as `i18n` links and then resolves the wrong visibility.
    let icu_common: Vec<String> =
        icu_flags.iter().cloned().chain(["-DU_COMMON_IMPLEMENTATION=1".to_string()]).collect();
    let icu_i18n: Vec<String> =
        icu_flags.iter().cloned().chain(["-DU_I18N_IMPLEMENTATION=1".to_string()]).collect();
    for (i, p) in icu.iter().enumerate() {
        let name = ICU_UNITS[i];
        // The stub is the common library's symbol, so it takes that define.
        let flags = if name.starts_with("vendor/icu/i18n/") { &icu_i18n } else { &icu_common };
        units.push(Unit::new(p, name, flags));
    }
    // The data is not here. It is sliced to the program that asked for it, so
    // it is compiled beside that program's own object rather than shared: the
    // archive is one per machine and the package is one per program.
    // raylib reaches the window system's own headers, `X11/Xlib.h` on Linux
    // and Cocoa on macOS, and those belong to the machine rather than to any
    // compiler: zig bundles a libc for every target it knows and no target's
    // X11. So a cross build leaves them out, and `gl_libraries` refuses a
    // program that reaches one by name rather than letting the link say it
    // eight hundred symbols later.
    if tc.cross() {
        units.retain(|u| {
            let n = u.obj.as_str();
            !n.starts_with("vendor_raylib_") && !n.starts_with("vendor_raygui_")
        });
    }

    units
}

fn runtime_objects(
    cflags: &[String],
    opt_level: &str,
    sanitize: bool,
    sanitize_flags: &[&str],
    fips_module: bool,
    tc: &Toolchain,
) -> Vec<PathBuf> {
    let units = runtime_units(cflags, opt_level, sanitize, sanitize_flags, fips_module, tc);
    // Two caches, split by whether anyone here edits the source.
    //
    // `ada.cpp` is 4.7 seconds of a 5.3 second build and it has not changed
    // since it was vendored. One cache over everything meant that editing any
    // runtime file changed the key for all of it, so every edit paid for ada
    // again: that was the whole of the iteration loop for anyone working on
    // the C. Nothing under `runtime/vendor` includes a project header, which
    // is what makes the split sound rather than merely convenient.
    let (vendor_units, own_units): (Vec<&Unit>, Vec<&Unit>) =
        units.iter().partition(|u| u.vendored);
    let vendor_dir = object_key(&vendor_units, "v", tc);
    let own_dir = object_key(&own_units, "p", tc);

    // One archive rather than a list of objects, because the linker pulls a
    // member out of an archive only when something still needs it. A hello
    // world then contains the allocator, the strings and the console and none
    // of the URL parser, the JSON writer or the collections: 4312 bytes of
    // code became 2436, and the binary 53624 bytes became 51432.
    let stem = format!(
        "a-{}-{}",
        vendor_dir.file_name().unwrap_or_default().to_string_lossy(),
        own_dir.file_name().unwrap_or_default().to_string_lossy()
    );
    let cache = cache_root().join("archives").join(stem);
    let archive = cache.join(RUNTIME_ARCHIVE);
    // Asked before the objects are, because the archive is what the link
    // wants and the objects are only how one is made. It used to be asked
    // after, and the objects are swept by age, so an hour of quiet cost 16
    // seconds of recompiling 449 units to rebuild an archive that was sitting
    // beside them the whole time.
    if archive.is_file() {
        touch(&cache);
        return vec![archive];
    }
    // Only what is about to be added is swept, so a hit costs no directory
    // walk. Weeks rather than the hour the objects get: this is the artifact
    // every later build answers from, and 55 MB apiece is what made an
    // unswept directory here 64 GB.
    sweep_stale(&cache_root().join("archives"), ARCHIVE_STALE);
    let vendor_dir = object_cache(vendor_dir, &vendor_units, tc);
    let own_dir = object_cache(own_dir, &own_units, tc);
    let staging = cache.with_extension(format!("{}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&staging) {
        fail(&format!("creating {}: {e}", staging.display()));
    }
    let objects: Vec<PathBuf> = units
        .iter()
        .map(|u| if u.vendored { vendor_dir.join(&u.obj) } else { own_dir.join(&u.obj) })
        .collect();
    let staged_archive = staging.join(RUNTIME_ARCHIVE);
    let status = Command::new("ar").arg("rcs").arg(&staged_archive).args(&objects).status();
    match status {
        Ok(s) if s.success() => {}
        Ok(_) => fail("ar failed to archive the runtime"),
        Err(e) => fail(&format!("could not run ar: {e}")),
    }
    let _ = std::fs::create_dir_all(cache.parent().unwrap_or(&cache));
    // Another build may have won the race, in which case its archive is as
    // good as this one: the key is the content.
    if std::fs::rename(&staging, &cache).is_err() && !archive.is_file() {
        return vec![staged_archive];
    }
    vec![archive]
}

/// The program's own module, assembled once per distinct module.
///
/// This compiler is whole program on purpose: escape analysis, the
/// representation fixpoint and devirtualisation each need every call site, so
/// there is no per-file object to cache and this is not one. What it is keyed
/// on is the module the emitter produced, which is the only thing the assembly
/// depends on. Editing a comment, a type annotation, a piece of formatting or
/// a body nothing reaches leaves that module identical, and the whole-program
/// cache above it does not: that one is keyed on every source the loader
/// reached, so any of those rebuilds and relinks.
///
/// It is worth having because assembling is where a build's time goes.
/// Measured on a twenty-file suite against `node:test`, 250 ms of a 300 ms
/// build; the link that follows is 34.
///
/// Content addressed, so there is no lock. Two builds racing on one key write
/// the same bytes and the rename settles which copy stays; what a lock would
/// save is one duplicated assembly, and what it would cost is every build in
/// every worktree waiting out a directory some cancelled run left behind.
/// How many pieces to divide a module into.
///
/// One below a size where dividing pays for itself: each piece re-reads the
/// type definitions and the `declare` lines, which is a few milliseconds it
/// would otherwise not spend, and a module small enough is over before that
/// matters. Above it, one piece per core up to eight, which measured 5.7x on
/// the suite's module where sixteen measured 7.0 and asked half again as much
/// of the machine.
fn shard_count(ir: &str) -> usize {
    const FLOOR: usize = 256 * 1024;
    if ir.len() < FLOOR {
        return 1;
    }
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    (ir.len() / (FLOOR / 2)).min(cores).clamp(1, 8)
}

/// Each piece of the module as an object, assembled at once and each kept
/// under a key of its own.
///
/// The key being one piece rather than the whole module is worth more than it
/// sounds: a piece whose text did not change is a piece already on disk, so an
/// edit reaching one of eight reassembles one of eight.
fn program_objects(
    dir: &Path,
    chunks: &[String],
    flags: &[String],
    tc: &Toolchain,
) -> Vec<PathBuf> {
    let cache = cache_root().join("modules");
    // Whatever a previous run abandoned, and whatever nobody has wanted for an
    // hour. One object is up to a few megabytes and a session compiles
    // hundreds of distinct modules, so this is bounded by age the way the
    // runtime's objects are.
    sweep_stale(&cache, MODULE_STALE);
    if let Err(e) = std::fs::create_dir_all(&cache) {
        fail(&format!("creating {}: {e}", cache.display()));
    }

    let mut objects: Vec<PathBuf> = Vec::with_capacity(chunks.len());
    let mut running: Vec<(usize, PathBuf, std::process::Child)> = Vec::new();
    for (i, text) in chunks.iter().enumerate() {
        let key = module_key(text, flags, tc);
        let object = cache.join(format!("{key}.o"));
        objects.push(object.clone());
        if object.is_file() {
            touch(&object);
            continue;
        }
        let ll = dir.join(format!("out{i}.ll"));
        if let Err(e) = std::fs::write(&ll, text) {
            fail(&format!("writing {}: {e}", ll.display()));
        }
        let staging = cache.join(format!("{key}.{}.o", std::process::id()));
        match tc
            .command(false)
            .args(flags)
            .arg("-c")
            .arg(&ll)
            .arg("-o")
            .arg(&staging)
            .spawn()
        {
            Ok(child) => running.push((i, staging, child)),
            Err(e) => fail(&format!("could not run clang: {e}")),
        }
    }
    for (i, staging, mut child) in running {
        match child.wait() {
            Ok(s) if s.success() => {}
            Ok(_) => fail("clang failed to assemble the module"),
            Err(e) => fail(&format!("could not wait for clang: {e}")),
        }
        // Another build may have won the race, in which case its object is as
        // good as this one: the key is the content. A rename that fails leaves
        // this copy where the sweep will find it, and the link uses it as it
        // stands.
        if std::fs::rename(&staging, &objects[i]).is_err() && !objects[i].is_file() {
            objects[i] = staging;
        }
    }
    objects
}

/// What one piece of a module is keyed on: the piece, the flags that reach the
/// assembly, and which compiler is doing it.
fn module_key(text: &str, flags: &[String], tc: &Toolchain) -> String {
    use std::hash::{Hash, Hasher};

    let mut h = std::collections::hash_map::DefaultHasher::new();
    // The same parts `object_key` covers and for the same reason: a toolchain
    // upgrade has to move the key, or a build links an object an older clang
    // produced.
    tc.hash_into(&mut h);
    flags.hash(&mut h);
    text.len().hash(&mut h);
    text.hash(&mut h);
    format!("m-{:016x}", h.finish())
}

/// How long a program object nobody has asked for is kept.
const MODULE_STALE: std::time::Duration = std::time::Duration::from_secs(3600);

/// How long a runtime archive nobody has asked for is kept.
///
/// Longer than the objects it was made of, because it is what a build answers
/// from and rebuilding one is 16 seconds. Long enough to cover a week away
/// from a branch and short enough that a directory of 55 MB archives does not
/// become the largest thing on the disk, which unswept it did: 64 GB.
const ARCHIVE_STALE: std::time::Duration = std::time::Duration::from_secs(7 * 24 * 3600);

/// Say that something in a cache is still wanted.
///
/// Every sweep here goes by age and a hit reads without writing, so what a
/// build has answered from all week is otherwise exactly what looks abandoned.
fn touch(path: &Path) {
    // Read rather than write: this is a directory as often as a file, and a
    // directory cannot be opened for writing.
    if let Ok(f) = std::fs::File::open(path) {
        let times = std::fs::FileTimes::new().set_modified(std::time::SystemTime::now());
        let _ = f.set_times(times);
    }
}

/// The runtime, as one archive. Named here because the cache checks for it and
/// the build writes it.
const RUNTIME_ARCHIVE: &str = "libtsruntime.a";

/// One translation unit of the runtime: where it is, what it is compiled with,
/// and whether anyone here edits it.
struct Unit {
    src: PathBuf,
    obj: String,
    flags: Vec<String>,
    vendored: bool,
    /// The unit is C++, so it takes the C++ driver. Only `zig cc` and
    /// `zig c++` are different programs; clang is one either way and reads the
    /// suffix itself.
    cxx: bool,
}

impl Unit {
    fn new(src: &Path, name: &str, flags: &[String]) -> Unit {
        Unit {
            src: src.to_path_buf(),
            obj: format!("{}.o", name.replace('/', "_")),
            flags: flags.to_vec(),
            // By path rather than by list: `dtoa.cpp` and `math.cpp` sit
            // beside the vendored C++ in `VENDOR_CXX_UNITS` and are this
            // project's own, so the list cannot answer this and the directory
            // can.
            vendored: src.components().any(|c| c.as_os_str() == "vendor"),
            cxx: matches!(
                src.extension().and_then(|e| e.to_str()),
                Some("cc") | Some("cpp") | Some("cxx")
            ),
        }
    }
}

/// Where a set of objects lives, by a key that is their contents.
///
/// The key covers the compiler, the flags, the unit names and every source and
/// header those units can see. A header changes the objects of each unit that
/// includes it and nothing here tracks which, so the whole directory is
/// hashed; a unit added to the list changes nothing under `runtime/` that the
/// content hash has already seen, which is why the names are in it too.
///
/// Answering without building is what lets the caller ask for the archive
/// first. The archive's name is made of these two keys and nothing else, so it
/// is knowable before a single object exists, and the objects are only ever
/// wanted to make one.
fn object_key(units: &[&Unit], tag: &str, tc: &Toolchain) -> PathBuf {
    use std::hash::{Hash, Hasher};

    let mut h = std::collections::hash_map::DefaultHasher::new();
    tc.hash_into(&mut h);
    for u in units {
        u.obj.hash(&mut h);
        u.flags.hash(&mut h);
    }
    // Every source and header a unit in this set can reach. The two sets are
    // rooted at different directories, so editing one does not disturb the
    // other's key.
    let dir = runtime_dir();
    let mut inputs: Vec<PathBuf> = Vec::new();
    collect_sources(&dir, &mut inputs);
    inputs.retain(|p| {
        let is_vendor = p.components().any(|c| c.as_os_str() == "vendor");
        is_vendor == units.first().is_some_and(|u| u.vendored)
    });
    inputs.sort();
    for p in &inputs {
        // Relative to the unpacked runtime, so the key is the sources and not
        // where this machine keeps them: a cache pointed elsewhere by
        // `TSLLVM_CACHE_DIR` holds the same objects under the same names.
        p.strip_prefix(&dir).unwrap_or(p).hash(&mut h);
        match std::fs::read(p) {
            Ok(bytes) => {
                bytes.len().hash(&mut h);
                bytes.hash(&mut h);
            }
            Err(e) => fail(&format!("reading {}: {e}", p.display())),
        }
    }
    cache_root().join("objects").join(format!("{tag}-{:016x}", h.finish()))
}

/// The objects themselves, compiled if they are not already there.
///
/// Reached only when the archive made of them is missing, which is what makes
/// the lock below rare: on a machine that has built this runtime once, every
/// later build answers from the archive and never comes here at all.
fn object_cache(cache: PathBuf, units: &[&Unit], tc: &Toolchain) -> PathBuf {
    if units.iter().all(|u| cache.join(&u.obj).is_file()) {
        return cache;
    }
    // Whatever a previous run abandoned, on the way past, and whatever nobody
    // has wanted for an hour. A staging directory is `<key>.<pid>` beside the
    // cache it was going to become. Swept here rather than on the way in
    // because this is the only path that adds one, and an hour is right for
    // an intermediate: what outlives it is the archive.
    if let Some(objects) = cache.parent() {
        sweep_stale(objects, std::time::Duration::from_secs(3600));
    }

    // One builder at a time, across processes. See `Heartbeat` for why the
    // holder says so while it works.
    //
    // The bound below is per process, and the gates run many of these at
    // once: `just conformance`, `just conformance` and the `sanitize` recipe each compile
    // as many programs in parallel as the machine has cores. On a cold cache
    // every one of them misses, so every one of them compiles the whole
    // runtime, and bounding each at the core count still asks for the core
    // count squared. Whoever creates this directory does the work and the rest
    // wait for what it produces, which also removes the duplicated work.
    let lock = cache.with_extension("lock");
    let mut held = std::fs::create_dir(&lock).ok().map(|()| Heartbeat::start(&lock));
    if held.is_none() {
        // Someone else holds the same key. Wait for their answer rather than
        // racing them for the memory, for as long as they keep saying they are
        // there: a holder that has gone quiet is one that has gone, and taking
        // the lock over is what stops a cancelled run in one worktree from
        // stalling every build in the next.
        loop {
            if units.iter().all(|u| cache.join(&u.obj).is_file()) {
                return cache;
            }
            if !lock.is_dir() {
                // The holder finished between the check above and this one, so
                // look once more before deciding to do the work again. Without
                // the second look fifteen waiters all lose that race at once,
                // which is most of the duplicated compiling this exists to
                // remove.
                if units.iter().all(|u| cache.join(&u.obj).is_file()) {
                    return cache;
                }
                break;
            }
            if let Some(h) = lock_steal(&lock) {
                held = Some(h);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    let staging = cache.with_extension(format!("{}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&staging) {
        let _ = std::fs::remove_dir_all(&lock);
        fail(&format!("creating {}: {e}", staging.display()));
    }

    // Several at once rather than one after another, but never more than the
    // machine has cores for. These are independent translation units and
    // nothing about one is needed to compile the next, so doing them in turn
    // was one core's worth of work on a machine with many; doing all of them
    // at once is worse, and the bound is what this got wrong.
    //
    // It used to spawn every unit and then wait, which was fine at the 41
    // units this had before a TLS stack was vendored. BoringSSL makes it 449,
    // and the gates run 32 builds at a time, so a cold cache asked for about
    // fourteen thousand concurrent clang processes. What that does on a
    // 60 GB machine is exhaust memory, take the OOM killer through the
    // session, and stop the machine: it did, three times.
    //
    // The longest unit is started first so the short ones fill in behind it.
    let mut order: Vec<usize> = (0..units.len()).collect();
    order.sort_by_key(|&i| {
        std::fs::metadata(&units[i].src).map(|m| std::cmp::Reverse(m.len())).ok()
    });
    let jobs = std::thread::available_parallelism().map_or(4, std::num::NonZeroUsize::get);
    let mut running: Vec<(usize, std::process::Child)> = Vec::new();
    let done = |slot: (usize, std::process::Child)| {
        let (i, mut child) = slot;
        match child.wait() {
            Ok(s) if s.success() => {}
            Ok(_) => {
                let _ = std::fs::remove_dir_all(&lock);
                fail(&format!("clang failed to compile {}", units[i].src.display()))
            }
            Err(e) => {
                let _ = std::fs::remove_dir_all(&lock);
                fail(&format!("could not wait for clang: {e}"))
            }
        }
    };
    for &i in &order {
        // Oldest first, which is the one most likely to have finished. Waiting
        // on it rather than polling keeps this loop off the processor.
        if running.len() >= jobs {
            done(running.remove(0));
        }
        let u = units[i];
        match tc
            .command(u.cxx)
            .args(&u.flags)
            .args(vendor_include())
            .arg("-c")
            .arg(&u.src)
            .arg("-o")
            .arg(staging.join(&u.obj))
            .spawn()
        {
            Ok(child) => running.push((i, child)),
            Err(e) => {
                let _ = std::fs::remove_dir_all(&lock);
                fail(&format!("could not run clang: {e}"))
            }
        }
    }
    for slot in running {
        done(slot);
    }
    let _ = std::fs::create_dir_all(cache.parent().unwrap_or(&cache));
    let renamed = std::fs::rename(&staging, &cache).is_ok();
    // Released after the rename, so a waiter sees a finished cache rather than
    // a half-populated staging directory.
    drop(held);
    let _ = std::fs::remove_dir_all(&lock);
    if !renamed && !cache.is_dir() {
        return staging;
    }
    cache
}

fn collect_sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for e in entries.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect_sources(&p, out);
        } else if matches!(
            p.extension().and_then(|x| x.to_str()),
            Some("c") | Some("h") | Some("cpp")
        ) {
            out.push(p);
        }
    }
}

/// The runtime's translation units, in the order a reader should meet them.
///
/// `core` holds the counts and the allocator every other one calls into, so it
/// is compiled with the program rather than prebuilt: `-flto` is what lets a
/// dup and a drop inline into the code the emitter wrote, and that only works
/// while the runtime is bitcode at link time.
const RUNTIME_UNITS: [&str; 76] = [
    "core.c", "cycle.c", "atomics.c", "text.c", "encoding.c", "collections.c", "bytes.c", "arraybuffer.c",
    "bigint.c", "buffer.c", "blob.c", "except.c", "personality.c", "crypto.c", "subtle.c", "tls.c", "zlib.c", "http2.c",
    "poll.c", "pool.c", "sys.c", "os.c", "path.c", "fs.c", "addr.c", "emitter.c", "event.c", "diagnostics.c", "net.c", "dgram.c", "dns.c", "stream.c", "http.c", "httpc.c", "ws.c", "sse.c", "eventsource.c",
    "url.c", "querystring.c", "json.c", "async.c", "math.c", "date.c", "inspect.c", "buf.c", "table.c", "fds.c",
    "regex.c", "regexp.c", "readline.c", "wasm.c", "wasi.c", "tui.c", "pty.c", "assert.c",
    // The structured clone's runtime half: the memo, and the three array
    // shapes. Its own unit because `structuredClone` is a global a program
    // with no threads in it calls, so it cannot live beside `postMessage`,
    // and because a program that calls neither should link neither.
    "clone.c",
    // `node:worker_threads`. A worker is a `pthread` running an entry point
    // this binary already has, with a loop of its own and the completion queue
    // that already existed between two loops as the port between them.
    "worker.c",
    // `tsllvm:parallel`. Its own unit because nothing in it may carry
    // `Flag::LOOP`: a `parMap` returns with every slice finished, so a program
    // that writes one must not gain an event loop it would otherwise not have.
    "parallel.c",
    // `tsllvm:sql`, which is postgres over protocol version 3 on the socket
    // this project already has. `NEXT-POSTGRES.md` measures why it is not
    // libpq, and it is not that libpq is slow.
    "pg.c",
    // `Intl`, which is ICU4C bound directly: `vendor/icu/` is the library and
    // this is the binding over it. Its own unit because a program that never
    // writes `Intl` should take neither the wrappers nor, through them, the
    // 31.6 MB data package the archive holds beside them.
    "intl.c",
    // `node:sqlite`, over the amalgamation in `vendor/sqlite/`. What is here is
    // opening a connection, stepping a statement and reading one cell; a result
    // row never crosses this boundary as a row, because the column list is
    // known before the program runs and the reads are emitted.
    "sqlite.c",
    // `node:ffi`. Three calls and no marshalling: what a foreign call costs is
    // the instruction the emitter wrote through the address this resolved.
    "ffi.c",
    // Node-API. Its own unit because it is two things nothing else here wants:
    // an object model on the addon's side of the boundary, and the `napi_*`
    // symbols a published addon resolves against this program. A program that
    // imports no `.node` file reaches none of it.
    //
    // `napi_todo.c` is the rest of that surface, generated from the headers by
    // `benchmarks/napi/gen-todo.py` and refusing by name. It is not padding: an
    // addon that imports a symbol rather than resolving it with `dlsym` does
    // not link without one, and `swc` imports 45 while calling 6.
    "napi.c", "napi_todo.c",
    // Node-API's asynchronous half, which is a unit of its own for one reason:
    // `LOOP` is a property of the unit rather than of the helper, so a promise
    // helper in `napi.c` would mark every conversion beside it and any program
    // calling an addon would drain the loop. That is 105 KB against 409 on
    // `benchmarks/napi/addon.ts`.
    "napi_async.c",
    // `node:stream`'s own shape over the web streams, and the file that feeds
    // one. Its own unit because neither half belongs to the other two:
    // `stream.c` is the Streams Standard and knows nothing of listeners, and
    // `fs.c` would pull the whole stream layer into every program that opens a
    // file if it named it.
    "nodestream.c",
    // `node:child_process`'s synchronous half. Its own unit because it is on
    // no other program's path: nothing else here spawns, and `posix_spawn`,
    // `waitpid` and a poll over three descriptors belong nowhere near the
    // file layer that would otherwise have carried them.
    "child.c",
    // `tsllvm:gfx`. One unit per capability, all six generated from `raylib.h`
    // by `runtime/vendor/raylib/genshim.py`, with the hand-written half in
    // front of them: 568 wrappers nobody should read and 23 that had to be
    // written.
    "gfx.c", "gfx_core.c", "gfx_shapes.c", "gfx_textures.c", "gfx_text.c",
    "gfx_models.c", "gfx_audio.c",
    // rlgl, raylib's own OpenGL abstraction, and raygui, its immediate-mode
    // UI. Both are libraries raylib ships beside itself and both are bound by
    // the same generator from the same parse.
    "gfx_gl.c", "gfx_gui.c",
];

/// The vendored ones, which are somebody else's code and are compiled without
/// this project's warning set.
///
/// `-Werror` over generated C reports things nobody here can act on, and
/// turning a single warning off for everyone to accommodate it would be worse.
/// The standard, the optimisation level and `-flto` are still the same, so the
/// object is the same kind of object every other unit produces.
const VENDOR_UNITS: [&str; 64] = [
    "vendor/picohttpparser/picohttpparser.c",
    // zlib-ng, which is `node:zlib` and HTTP content encoding.
    //
    // The portable half of it: no runtime dispatch, no per-file vector flags
    // and so no `cpu_features` table to keep, which is what made it vendorable
    // the way BoringSSL was. `runtime/vendor/NOTICE` carries the measurement
    // against zlib and against zlib-ng's own vector build.
    "vendor/zlib-ng/adler32.c", "vendor/zlib-ng/arch/generic/adler32_c.c",
    "vendor/zlib-ng/arch/generic/chunkset_c.c",
    "vendor/zlib-ng/arch/generic/compare256_c.c",
    "vendor/zlib-ng/arch/generic/crc32_braid_c.c",
    "vendor/zlib-ng/arch/generic/crc32_chorba_c.c",
    "vendor/zlib-ng/arch/generic/slide_hash_c.c", "vendor/zlib-ng/compress.c",
    "vendor/zlib-ng/cpu_features.c", "vendor/zlib-ng/crc32_braid_comb.c",
    "vendor/zlib-ng/crc32.c", "vendor/zlib-ng/deflate.c", "vendor/zlib-ng/deflate_fast.c",
    "vendor/zlib-ng/deflate_huff.c", "vendor/zlib-ng/deflate_medium.c",
    "vendor/zlib-ng/deflate_quick.c", "vendor/zlib-ng/deflate_rle.c",
    "vendor/zlib-ng/deflate_slow.c", "vendor/zlib-ng/deflate_stored.c",
    "vendor/zlib-ng/functable.c", "vendor/zlib-ng/infback.c", "vendor/zlib-ng/inflate.c",
    "vendor/zlib-ng/inftrees.c", "vendor/zlib-ng/insert_string.c", "vendor/zlib-ng/trees.c",
    "vendor/zlib-ng/uncompr.c", "vendor/zlib-ng/zutil.c",
    // nghttp2, which is `node:http2`. MIT, twenty-six plain C files, one
    // hand-written `config.h` of four defines and one generated version
    // header: no cmake, and 151,976 bytes linked into a program that opens a
    // session. `runtime/vendor/NOTICE` carries the comparison.
    "vendor/nghttp2/nghttp2_alpn.c", "vendor/nghttp2/nghttp2_buf.c",
    "vendor/nghttp2/nghttp2_callbacks.c", "vendor/nghttp2/nghttp2_debug.c",
    "vendor/nghttp2/nghttp2_extpri.c", "vendor/nghttp2/nghttp2_frame.c",
    "vendor/nghttp2/nghttp2_hd.c", "vendor/nghttp2/nghttp2_hd_huffman.c",
    "vendor/nghttp2/nghttp2_hd_huffman_data.c", "vendor/nghttp2/nghttp2_helper.c",
    "vendor/nghttp2/nghttp2_http.c", "vendor/nghttp2/nghttp2_map.c",
    "vendor/nghttp2/nghttp2_mem.c", "vendor/nghttp2/nghttp2_option.c",
    "vendor/nghttp2/nghttp2_outbound_item.c", "vendor/nghttp2/nghttp2_pq.c",
    "vendor/nghttp2/nghttp2_priority_spec.c", "vendor/nghttp2/nghttp2_queue.c",
    "vendor/nghttp2/nghttp2_ratelim.c", "vendor/nghttp2/nghttp2_rcbuf.c",
    "vendor/nghttp2/nghttp2_session.c", "vendor/nghttp2/nghttp2_stream.c",
    "vendor/nghttp2/nghttp2_submit.c", "vendor/nghttp2/nghttp2_time.c",
    "vendor/nghttp2/nghttp2_version.c", "vendor/nghttp2/sfparse.c",
    // termbox2, which is `tsllvm:tui`. The header is the library and this is
    // the one unit that asks it for the implementation; see the NOTICE beside
    // it for the two patches the vendored copy carries.
    "vendor/termbox2/termbox2.c",
    // raylib, which is `tsllvm:gfx`. Seven units, zlib licence, pure C: no
    // libstdc++, which is what makes it compatible with a runtime that goes
    // out of its way not to link one.
    //
    // What is vendored is the desktop GLFW platform and nothing else: no
    // Android, DRM, RGFW, SDL, web or win32 `rcore`, no Wayland or Win32 half
    // of GLFW, no GLES loader and no software rasteriser. 15 MB of raylib's
    // `src/` became 11, and 1.9 of it compressed into this binary.
    //
    // Every `SUPPORT_FILEFORMAT_*` in `config.h` is on, which is the opposite
    // trim and deliberate: the formats are code that is already vendored, and
    // a game whose textures happen to be JPEG should not meet a refusal that
    // exists only because raylib's default build is sized for a demo.
    "vendor/raylib/rcore.c", "vendor/raylib/rshapes.c",
    "vendor/raylib/rtextures.c", "vendor/raylib/rtext.c",
    "vendor/raylib/rmodels.c", "vendor/raylib/raudio.c",
    "vendor/raylib/rglfw.c",
    // raygui, which is `tsllvm:gfx/gui`. One header, 61 controls, and the
    // reason a tool with a properties panel is a hundred lines of TypeScript.
    // A vendored unit rather than one of ours, so raygui's own warnings are
    // not this project's to answer.
    "vendor/raygui/raygui.c",
    // SQLite, which is `node:sqlite`. One translation unit of 269,668 lines,
    // public domain, generated by `vendor/sqlite/update.sh` rather than taken
    // from the zip sqlite.org publishes: two of the defines only take effect
    // while the parser is being generated. `runtime/vendor/NOTICE` carries the
    // define set, what each half of it measured, and why `THREADSAFE` is 2.
    "vendor/sqlite/sqlite3.c",
];

/// SQLite's defines, which are in `sqlite_defines.rs` beside `Cargo.toml`.
///
/// A file rather than a constant because a build script cannot read a `const`
/// out of the crate it builds, and `crates/sqlcheck/build.rs` compiles the same
/// amalgamation into the compiler so that a statement can be prepared while
/// compiling. What each define is for, and the other three readers, are
/// written there.
const SQLITE_DEFINES: [&str; 15] = include!("../../../sqlite_defines.rs");

/// BoringSSL, which is `node:crypto`, `crypto.subtle`, `node:tls` and
/// `node:https`.
///
/// The list is `gen/sources.json`'s, which is BoringSSL's own manifest and is
/// vendored beside the sources so the next update regenerates this rather than
/// curating it. Three of its targets are taken: `bcm` (the module holding the
/// primitives), `crypto` and `ssl`.
///
/// Nothing here needs cmake, Go or perl, which is what made it vendorable at
/// all: `gen/` holds the pre-generated assembly and error tables that
/// BoringSSL's own build would otherwise produce, so plain clang compiles all
/// 405 of these.
const BORINGSSL_UNITS: [&str; 282] = [
    "vendor/boringssl/crypto/aes/aes.cc", "vendor/boringssl/crypto/asn1/a_bitstr.cc",
    "vendor/boringssl/crypto/asn1/a_bool.cc", "vendor/boringssl/crypto/asn1/a_d2i_fp.cc",
    "vendor/boringssl/crypto/asn1/a_dup.cc", "vendor/boringssl/crypto/asn1/a_gentm.cc",
    "vendor/boringssl/crypto/asn1/a_i2d_fp.cc", "vendor/boringssl/crypto/asn1/a_int.cc",
    "vendor/boringssl/crypto/asn1/a_mbstr.cc", "vendor/boringssl/crypto/asn1/a_object.cc",
    "vendor/boringssl/crypto/asn1/a_octet.cc", "vendor/boringssl/crypto/asn1/a_strex.cc",
    "vendor/boringssl/crypto/asn1/a_strnid.cc", "vendor/boringssl/crypto/asn1/a_time.cc",
    "vendor/boringssl/crypto/asn1/a_type.cc", "vendor/boringssl/crypto/asn1/a_utctm.cc",
    "vendor/boringssl/crypto/asn1/asn1_lib.cc", "vendor/boringssl/crypto/asn1/asn1_par.cc",
    "vendor/boringssl/crypto/asn1/asn_pack.cc", "vendor/boringssl/crypto/asn1/f_int.cc",
    "vendor/boringssl/crypto/asn1/f_string.cc", "vendor/boringssl/crypto/asn1/posix_time.cc",
    "vendor/boringssl/crypto/asn1/tasn_dec.cc", "vendor/boringssl/crypto/asn1/tasn_enc.cc",
    "vendor/boringssl/crypto/asn1/tasn_fre.cc", "vendor/boringssl/crypto/asn1/tasn_new.cc",
    "vendor/boringssl/crypto/asn1/tasn_typ.cc", "vendor/boringssl/crypto/asn1/tasn_utl.cc",
    "vendor/boringssl/crypto/base64/base64.cc", "vendor/boringssl/crypto/bio/bio.cc",
    "vendor/boringssl/crypto/bio/bio_mem.cc", "vendor/boringssl/crypto/bio/connect.cc",
    "vendor/boringssl/crypto/bio/errno.cc", "vendor/boringssl/crypto/bio/fd.cc",
    "vendor/boringssl/crypto/bio/file.cc", "vendor/boringssl/crypto/bio/hexdump.cc",
    "vendor/boringssl/crypto/bio/pair.cc", "vendor/boringssl/crypto/bio/printf.cc",
    "vendor/boringssl/crypto/bio/socket.cc", "vendor/boringssl/crypto/bio/socket_helper.cc",
    "vendor/boringssl/crypto/blake2/blake2.cc", "vendor/boringssl/crypto/bn/bn_asn1.cc",
    "vendor/boringssl/crypto/bn/convert.cc", "vendor/boringssl/crypto/bn/div.cc",
    "vendor/boringssl/crypto/bn/exponentiation.cc", "vendor/boringssl/crypto/bn/sqrt.cc",
    "vendor/boringssl/crypto/buf/buf.cc", "vendor/boringssl/crypto/bytestring/asn1_compat.cc",
    "vendor/boringssl/crypto/bytestring/ber.cc", "vendor/boringssl/crypto/bytestring/cbb.cc",
    "vendor/boringssl/crypto/bytestring/cbs.cc", "vendor/boringssl/crypto/bytestring/unicode.cc",
    "vendor/boringssl/crypto/chacha/chacha.cc", "vendor/boringssl/crypto/cipher/derive_key.cc",
    "vendor/boringssl/crypto/cipher/e_aesctrhmac.cc",
    "vendor/boringssl/crypto/cipher/e_aeseax.cc",
    "vendor/boringssl/crypto/cipher/e_aesgcmsiv.cc",
    "vendor/boringssl/crypto/cipher/e_chacha20poly1305.cc",
    "vendor/boringssl/crypto/cipher/e_des.cc", "vendor/boringssl/crypto/cipher/e_null.cc",
    "vendor/boringssl/crypto/cipher/e_rc2.cc", "vendor/boringssl/crypto/cipher/e_rc4.cc",
    "vendor/boringssl/crypto/cipher/e_tls.cc", "vendor/boringssl/crypto/cipher/get_cipher.cc",
    "vendor/boringssl/crypto/cipher/tls_cbc.cc", "vendor/boringssl/crypto/cms/cms.cc",
    "vendor/boringssl/crypto/conf/conf.cc", "vendor/boringssl/crypto/cpu_aarch64_apple.cc",
    "vendor/boringssl/crypto/cpu_aarch64_fuchsia.cc",
    "vendor/boringssl/crypto/cpu_aarch64_linux.cc",
    "vendor/boringssl/crypto/cpu_aarch64_openbsd.cc",
    "vendor/boringssl/crypto/cpu_aarch64_sysreg.cc",
    "vendor/boringssl/crypto/cpu_aarch64_win.cc", "vendor/boringssl/crypto/cpu_arm_freebsd.cc",
    "vendor/boringssl/crypto/cpu_arm_linux.cc", "vendor/boringssl/crypto/cpu_intel.cc",
    "vendor/boringssl/crypto/crypto.cc", "vendor/boringssl/crypto/curve25519/curve25519.cc",
    "vendor/boringssl/crypto/curve25519/curve25519_64_adx.cc",
    "vendor/boringssl/crypto/curve25519/spake25519.cc", "vendor/boringssl/crypto/des/des.cc",
    "vendor/boringssl/crypto/dh/dh_asn1.cc", "vendor/boringssl/crypto/dh/params.cc",
    "vendor/boringssl/crypto/digest/digest_extra.cc", "vendor/boringssl/crypto/dsa/dsa.cc",
    "vendor/boringssl/crypto/dsa/dsa_asn1.cc", "vendor/boringssl/crypto/ec/ec_asn1.cc",
    "vendor/boringssl/crypto/ec/ec_derive.cc", "vendor/boringssl/crypto/ec/hash_to_curve.cc",
    "vendor/boringssl/crypto/ecdh/ecdh.cc", "vendor/boringssl/crypto/ecdsa/ecdsa_asn1.cc",
    "vendor/boringssl/crypto/ecdsa/ecdsa_p1363.cc", "vendor/boringssl/crypto/engine/engine.cc",
    "vendor/boringssl/crypto/err/err.cc", "vendor/boringssl/crypto/evp/evp.cc",
    "vendor/boringssl/crypto/evp/evp_asn1.cc", "vendor/boringssl/crypto/evp/evp_ctx.cc",
    "vendor/boringssl/crypto/evp/evp_kem.cc", "vendor/boringssl/crypto/evp/p_dh.cc",
    "vendor/boringssl/crypto/evp/p_dsa.cc", "vendor/boringssl/crypto/evp/p_ec.cc",
    "vendor/boringssl/crypto/evp/p_ed25519.cc", "vendor/boringssl/crypto/evp/p_hkdf.cc",
    "vendor/boringssl/crypto/evp/p_mldsa.cc", "vendor/boringssl/crypto/evp/p_mlkem.cc",
    "vendor/boringssl/crypto/evp/p_rsa.cc", "vendor/boringssl/crypto/evp/p_x25519.cc",
    "vendor/boringssl/crypto/evp/p_xwing.cc", "vendor/boringssl/crypto/evp/pbkdf.cc",
    "vendor/boringssl/crypto/evp/print.cc", "vendor/boringssl/crypto/evp/scrypt.cc",
    "vendor/boringssl/crypto/evp/sign.cc", "vendor/boringssl/crypto/ex_data.cc",
    "vendor/boringssl/crypto/fipsmodule/bcm.cc",
    "vendor/boringssl/crypto/fipsmodule/fips_shared_support.cc",
    "vendor/boringssl/crypto/fuzzer_mode.cc", "vendor/boringssl/crypto/hpke/hpke.cc",
    "vendor/boringssl/crypto/hrss/hrss.cc", "vendor/boringssl/crypto/lhash/lhash.cc",
    "vendor/boringssl/crypto/md4/md4.cc", "vendor/boringssl/crypto/md5/md5.cc",
    "vendor/boringssl/crypto/mem.cc", "vendor/boringssl/crypto/mldsa/mldsa.cc",
    "vendor/boringssl/crypto/mlkem/mlkem.cc", "vendor/boringssl/crypto/obj/obj.cc",
    "vendor/boringssl/crypto/obj/obj_xref.cc", "vendor/boringssl/crypto/pem/pem_all.cc",
    "vendor/boringssl/crypto/pem/pem_info.cc", "vendor/boringssl/crypto/pem/pem_lib.cc",
    "vendor/boringssl/crypto/pem/pem_oth.cc", "vendor/boringssl/crypto/pem/pem_pk8.cc",
    "vendor/boringssl/crypto/pem/pem_pkey.cc", "vendor/boringssl/crypto/pem/pem_x509.cc",
    "vendor/boringssl/crypto/pem/pem_xaux.cc", "vendor/boringssl/crypto/pkcs7/pkcs7.cc",
    "vendor/boringssl/crypto/pkcs7/pkcs7_x509.cc", "vendor/boringssl/crypto/pkcs8/p5_pbev2.cc",
    "vendor/boringssl/crypto/pkcs8/pkcs8.cc", "vendor/boringssl/crypto/pkcs8/pkcs8_x509.cc",
    "vendor/boringssl/crypto/poly1305/poly1305.cc",
    "vendor/boringssl/crypto/poly1305/poly1305_arm.cc",
    "vendor/boringssl/crypto/poly1305/poly1305_vec.cc", "vendor/boringssl/crypto/pool/pool.cc",
    "vendor/boringssl/crypto/rand/deterministic.cc",
    "vendor/boringssl/crypto/rand/fork_detect.cc", "vendor/boringssl/crypto/rand/forkunsafe.cc",
    "vendor/boringssl/crypto/rand/getentropy.cc", "vendor/boringssl/crypto/rand/ios.cc",
    "vendor/boringssl/crypto/rand/rand.cc", "vendor/boringssl/crypto/rand/trusty.cc",
    "vendor/boringssl/crypto/rand/urandom.cc", "vendor/boringssl/crypto/rand/windows.cc",
    "vendor/boringssl/crypto/rc4/rc4.cc", "vendor/boringssl/crypto/refcount.cc",
    "vendor/boringssl/crypto/rsa/rsa_asn1.cc", "vendor/boringssl/crypto/rsa/rsa_crypt.cc",
    "vendor/boringssl/crypto/rsa/rsa_extra.cc", "vendor/boringssl/crypto/rsa/rsa_print.cc",
    "vendor/boringssl/crypto/sha/sha1.cc", "vendor/boringssl/crypto/sha/sha256.cc",
    "vendor/boringssl/crypto/sha/sha512.cc", "vendor/boringssl/crypto/siphash/siphash.cc",
    "vendor/boringssl/crypto/slhdsa/slhdsa.cc",
    "vendor/boringssl/crypto/spake2plus/spake2plus.cc", "vendor/boringssl/crypto/stack/stack.cc",
    "vendor/boringssl/crypto/thread.cc", "vendor/boringssl/crypto/thread_none.cc",
    "vendor/boringssl/crypto/thread_pthread.cc", "vendor/boringssl/crypto/thread_win.cc",
    "vendor/boringssl/crypto/trust_token/pmbtoken.cc",
    "vendor/boringssl/crypto/trust_token/trust_token.cc",
    "vendor/boringssl/crypto/trust_token/voprf.cc", "vendor/boringssl/crypto/x509/a_digest.cc",
    "vendor/boringssl/crypto/x509/a_sign.cc", "vendor/boringssl/crypto/x509/a_verify.cc",
    "vendor/boringssl/crypto/x509/algorithm.cc", "vendor/boringssl/crypto/x509/asn1_gen.cc",
    "vendor/boringssl/crypto/x509/by_dir.cc", "vendor/boringssl/crypto/x509/by_file.cc",
    "vendor/boringssl/crypto/x509/i2d_pr.cc", "vendor/boringssl/crypto/x509/name_print.cc",
    "vendor/boringssl/crypto/x509/policy.cc", "vendor/boringssl/crypto/x509/rsa_pss.cc",
    "vendor/boringssl/crypto/x509/t_crl.cc", "vendor/boringssl/crypto/x509/t_req.cc",
    "vendor/boringssl/crypto/x509/t_x509.cc", "vendor/boringssl/crypto/x509/t_x509a.cc",
    "vendor/boringssl/crypto/x509/v3_akey.cc", "vendor/boringssl/crypto/x509/v3_akeya.cc",
    "vendor/boringssl/crypto/x509/v3_alt.cc", "vendor/boringssl/crypto/x509/v3_bcons.cc",
    "vendor/boringssl/crypto/x509/v3_bitst.cc", "vendor/boringssl/crypto/x509/v3_conf.cc",
    "vendor/boringssl/crypto/x509/v3_cpols.cc", "vendor/boringssl/crypto/x509/v3_crld.cc",
    "vendor/boringssl/crypto/x509/v3_enum.cc", "vendor/boringssl/crypto/x509/v3_extku.cc",
    "vendor/boringssl/crypto/x509/v3_genn.cc", "vendor/boringssl/crypto/x509/v3_ia5.cc",
    "vendor/boringssl/crypto/x509/v3_info.cc", "vendor/boringssl/crypto/x509/v3_int.cc",
    "vendor/boringssl/crypto/x509/v3_lib.cc", "vendor/boringssl/crypto/x509/v3_ncons.cc",
    "vendor/boringssl/crypto/x509/v3_ocsp.cc", "vendor/boringssl/crypto/x509/v3_pcons.cc",
    "vendor/boringssl/crypto/x509/v3_pmaps.cc", "vendor/boringssl/crypto/x509/v3_prn.cc",
    "vendor/boringssl/crypto/x509/v3_purp.cc", "vendor/boringssl/crypto/x509/v3_skey.cc",
    "vendor/boringssl/crypto/x509/v3_utl.cc", "vendor/boringssl/crypto/x509/x509.cc",
    "vendor/boringssl/crypto/x509/x509_att.cc", "vendor/boringssl/crypto/x509/x509_cmp.cc",
    "vendor/boringssl/crypto/x509/x509_d2.cc", "vendor/boringssl/crypto/x509/x509_def.cc",
    "vendor/boringssl/crypto/x509/x509_ext.cc", "vendor/boringssl/crypto/x509/x509_lu.cc",
    "vendor/boringssl/crypto/x509/x509_mtc.cc", "vendor/boringssl/crypto/x509/x509_obj.cc",
    "vendor/boringssl/crypto/x509/x509_req.cc", "vendor/boringssl/crypto/x509/x509_set.cc",
    "vendor/boringssl/crypto/x509/x509_trs.cc", "vendor/boringssl/crypto/x509/x509_txt.cc",
    "vendor/boringssl/crypto/x509/x509_v3.cc", "vendor/boringssl/crypto/x509/x509_vfy.cc",
    "vendor/boringssl/crypto/x509/x509_vpm.cc", "vendor/boringssl/crypto/x509/x509cset.cc",
    "vendor/boringssl/crypto/x509/x509name.cc", "vendor/boringssl/crypto/x509/x509rset.cc",
    "vendor/boringssl/crypto/x509/x509spki.cc", "vendor/boringssl/crypto/x509/x_algor.cc",
    "vendor/boringssl/crypto/x509/x_all.cc", "vendor/boringssl/crypto/x509/x_attrib.cc",
    "vendor/boringssl/crypto/x509/x_crl.cc", "vendor/boringssl/crypto/x509/x_exten.cc",
    "vendor/boringssl/crypto/x509/x_name.cc", "vendor/boringssl/crypto/x509/x_pubkey.cc",
    "vendor/boringssl/crypto/x509/x_req.cc", "vendor/boringssl/crypto/x509/x_sig.cc",
    "vendor/boringssl/crypto/x509/x_spki.cc", "vendor/boringssl/crypto/x509/x_x509.cc",
    "vendor/boringssl/crypto/x509/x_x509a.cc", "vendor/boringssl/crypto/xwing/xwing.cc",
    "vendor/boringssl/gen/crypto/err_data.cc", "vendor/boringssl/ssl/bio_ssl.cc",
    "vendor/boringssl/ssl/d1_both.cc", "vendor/boringssl/ssl/d1_lib.cc",
    "vendor/boringssl/ssl/d1_pkt.cc", "vendor/boringssl/ssl/d1_srtp.cc",
    "vendor/boringssl/ssl/dtls_method.cc", "vendor/boringssl/ssl/dtls_record.cc",
    "vendor/boringssl/ssl/encrypted_client_hello.cc", "vendor/boringssl/ssl/extensions.cc",
    "vendor/boringssl/ssl/handoff.cc", "vendor/boringssl/ssl/handshake.cc",
    "vendor/boringssl/ssl/handshake_client.cc", "vendor/boringssl/ssl/handshake_server.cc",
    "vendor/boringssl/ssl/s3_both.cc", "vendor/boringssl/ssl/s3_lib.cc",
    "vendor/boringssl/ssl/s3_pkt.cc", "vendor/boringssl/ssl/ssl_aead_ctx.cc",
    "vendor/boringssl/ssl/ssl_asn1.cc", "vendor/boringssl/ssl/ssl_buffer.cc",
    "vendor/boringssl/ssl/ssl_cert.cc", "vendor/boringssl/ssl/ssl_cipher.cc",
    "vendor/boringssl/ssl/ssl_credential.cc", "vendor/boringssl/ssl/ssl_file.cc",
    "vendor/boringssl/ssl/ssl_key_share.cc", "vendor/boringssl/ssl/ssl_lib.cc",
    "vendor/boringssl/ssl/ssl_privkey.cc", "vendor/boringssl/ssl/ssl_session.cc",
    "vendor/boringssl/ssl/ssl_stat.cc", "vendor/boringssl/ssl/ssl_transcript.cc",
    "vendor/boringssl/ssl/ssl_versions.cc", "vendor/boringssl/ssl/ssl_x509.cc",
    "vendor/boringssl/ssl/t1_enc.cc", "vendor/boringssl/ssl/tls13_both.cc",
    "vendor/boringssl/ssl/tls13_client.cc", "vendor/boringssl/ssl/tls13_enc.cc",
    "vendor/boringssl/ssl/tls13_server.cc", "vendor/boringssl/ssl/tls_method.cc",
    "vendor/boringssl/ssl/tls_record.cc"
];

/// The assembly beside it, which is where the speed is: SHA on the SHA
/// extensions, AES-GCM on VAES, and the bignum cores.
///
/// Every one of these is compiled on every platform, because each guards
/// itself (`#if !defined(OPENSSL_NO_ASM) && defined(OPENSSL_X86_64) &&
/// defined(__ELF__)`) and the ones that do not apply produce an empty object.
/// That is why there is no per-platform list here to rot.
const BORINGSSL_ASM: [&str; 123] = [
    "vendor/boringssl/crypto/curve25519/asm/x25519-asm-arm.S",
    "vendor/boringssl/crypto/hrss/asm/poly_rq_mul.S",
    "vendor/boringssl/crypto/poly1305/poly1305_arm_asm.S",
    "vendor/boringssl/gen/bcm/aes-gcm-avx2-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/aes-gcm-avx2-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/aes-gcm-avx512-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/aes-gcm-avx512-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/aesni-gcm-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/aesni-gcm-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/aesni-x86-apple.S", "vendor/boringssl/gen/bcm/aesni-x86-linux.S",
    "vendor/boringssl/gen/bcm/aesni-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/aesni-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/aesv8-armv7-linux.S",
    "vendor/boringssl/gen/bcm/aesv8-armv8-apple.S",
    "vendor/boringssl/gen/bcm/aesv8-armv8-linux.S", "vendor/boringssl/gen/bcm/aesv8-armv8-win.S",
    "vendor/boringssl/gen/bcm/aesv8-gcm-armv8-apple.S",
    "vendor/boringssl/gen/bcm/aesv8-gcm-armv8-linux.S",
    "vendor/boringssl/gen/bcm/aesv8-gcm-armv8-win.S",
    "vendor/boringssl/gen/bcm/armv4-mont-linux.S", "vendor/boringssl/gen/bcm/armv8-mont-apple.S",
    "vendor/boringssl/gen/bcm/armv8-mont-linux.S", "vendor/boringssl/gen/bcm/armv8-mont-win.S",
    "vendor/boringssl/gen/bcm/bn-586-apple.S", "vendor/boringssl/gen/bcm/bn-586-linux.S",
    "vendor/boringssl/gen/bcm/bn-armv8-apple.S", "vendor/boringssl/gen/bcm/bn-armv8-linux.S",
    "vendor/boringssl/gen/bcm/bn-armv8-win.S", "vendor/boringssl/gen/bcm/bsaes-armv7-linux.S",
    "vendor/boringssl/gen/bcm/co-586-apple.S", "vendor/boringssl/gen/bcm/co-586-linux.S",
    "vendor/boringssl/gen/bcm/ghash-armv4-linux.S",
    "vendor/boringssl/gen/bcm/ghash-neon-armv8-apple.S",
    "vendor/boringssl/gen/bcm/ghash-neon-armv8-linux.S",
    "vendor/boringssl/gen/bcm/ghash-neon-armv8-win.S",
    "vendor/boringssl/gen/bcm/ghash-ssse3-x86-apple.S",
    "vendor/boringssl/gen/bcm/ghash-ssse3-x86-linux.S",
    "vendor/boringssl/gen/bcm/ghash-ssse3-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/ghash-ssse3-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/ghash-x86-apple.S", "vendor/boringssl/gen/bcm/ghash-x86-linux.S",
    "vendor/boringssl/gen/bcm/ghash-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/ghash-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/ghashv8-armv7-linux.S",
    "vendor/boringssl/gen/bcm/ghashv8-armv8-apple.S",
    "vendor/boringssl/gen/bcm/ghashv8-armv8-linux.S",
    "vendor/boringssl/gen/bcm/ghashv8-armv8-win.S",
    "vendor/boringssl/gen/bcm/p256-armv8-asm-apple.S",
    "vendor/boringssl/gen/bcm/p256-armv8-asm-linux.S",
    "vendor/boringssl/gen/bcm/p256-armv8-asm-win.S",
    "vendor/boringssl/gen/bcm/p256-x86_64-asm-apple.S",
    "vendor/boringssl/gen/bcm/p256-x86_64-asm-linux.S",
    "vendor/boringssl/gen/bcm/p256_beeu-armv8-asm-apple.S",
    "vendor/boringssl/gen/bcm/p256_beeu-armv8-asm-linux.S",
    "vendor/boringssl/gen/bcm/p256_beeu-armv8-asm-win.S",
    "vendor/boringssl/gen/bcm/p256_beeu-x86_64-asm-apple.S",
    "vendor/boringssl/gen/bcm/p256_beeu-x86_64-asm-linux.S",
    "vendor/boringssl/gen/bcm/rdrand-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/rdrand-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/rsaz-avx2-apple.S", "vendor/boringssl/gen/bcm/rsaz-avx2-linux.S",
    "vendor/boringssl/gen/bcm/sha1-586-apple.S", "vendor/boringssl/gen/bcm/sha1-586-linux.S",
    "vendor/boringssl/gen/bcm/sha1-armv4-large-linux.S",
    "vendor/boringssl/gen/bcm/sha1-armv8-apple.S", "vendor/boringssl/gen/bcm/sha1-armv8-linux.S",
    "vendor/boringssl/gen/bcm/sha1-armv8-win.S", "vendor/boringssl/gen/bcm/sha1-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/sha1-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/sha256-586-apple.S", "vendor/boringssl/gen/bcm/sha256-586-linux.S",
    "vendor/boringssl/gen/bcm/sha256-armv4-linux.S",
    "vendor/boringssl/gen/bcm/sha256-armv8-apple.S",
    "vendor/boringssl/gen/bcm/sha256-armv8-linux.S",
    "vendor/boringssl/gen/bcm/sha256-armv8-win.S",
    "vendor/boringssl/gen/bcm/sha256-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/sha256-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/sha512-586-apple.S", "vendor/boringssl/gen/bcm/sha512-586-linux.S",
    "vendor/boringssl/gen/bcm/sha512-armv4-linux.S",
    "vendor/boringssl/gen/bcm/sha512-armv8-apple.S",
    "vendor/boringssl/gen/bcm/sha512-armv8-linux.S",
    "vendor/boringssl/gen/bcm/sha512-armv8-win.S",
    "vendor/boringssl/gen/bcm/sha512-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/sha512-x86_64-linux.S",
    "vendor/boringssl/gen/bcm/vpaes-armv7-linux.S",
    "vendor/boringssl/gen/bcm/vpaes-armv8-apple.S",
    "vendor/boringssl/gen/bcm/vpaes-armv8-linux.S", "vendor/boringssl/gen/bcm/vpaes-armv8-win.S",
    "vendor/boringssl/gen/bcm/vpaes-x86-apple.S", "vendor/boringssl/gen/bcm/vpaes-x86-linux.S",
    "vendor/boringssl/gen/bcm/vpaes-x86_64-apple.S",
    "vendor/boringssl/gen/bcm/vpaes-x86_64-linux.S", "vendor/boringssl/gen/bcm/x86-mont-apple.S",
    "vendor/boringssl/gen/bcm/x86-mont-linux.S", "vendor/boringssl/gen/bcm/x86_64-mont-apple.S",
    "vendor/boringssl/gen/bcm/x86_64-mont-linux.S",
    "vendor/boringssl/gen/bcm/x86_64-mont5-apple.S",
    "vendor/boringssl/gen/bcm/x86_64-mont5-linux.S",
    "vendor/boringssl/gen/crypto/aes128gcmsiv-x86_64-apple.S",
    "vendor/boringssl/gen/crypto/aes128gcmsiv-x86_64-linux.S",
    "vendor/boringssl/gen/crypto/chacha-armv4-linux.S",
    "vendor/boringssl/gen/crypto/chacha-armv8-apple.S",
    "vendor/boringssl/gen/crypto/chacha-armv8-linux.S",
    "vendor/boringssl/gen/crypto/chacha-armv8-win.S",
    "vendor/boringssl/gen/crypto/chacha-x86-apple.S",
    "vendor/boringssl/gen/crypto/chacha-x86-linux.S",
    "vendor/boringssl/gen/crypto/chacha-x86_64-apple.S",
    "vendor/boringssl/gen/crypto/chacha-x86_64-linux.S",
    "vendor/boringssl/gen/crypto/chacha20_poly1305_armv8-apple.S",
    "vendor/boringssl/gen/crypto/chacha20_poly1305_armv8-linux.S",
    "vendor/boringssl/gen/crypto/chacha20_poly1305_armv8-win.S",
    "vendor/boringssl/gen/crypto/chacha20_poly1305_x86_64-apple.S",
    "vendor/boringssl/gen/crypto/chacha20_poly1305_x86_64-linux.S",
    "vendor/boringssl/gen/crypto/md5-586-apple.S", "vendor/boringssl/gen/crypto/md5-586-linux.S",
    "vendor/boringssl/gen/crypto/md5-x86_64-apple.S",
    "vendor/boringssl/gen/crypto/md5-x86_64-linux.S",
    "vendor/boringssl/third_party/fiat/asm/fiat_curve25519_adx_mul.S",
    "vendor/boringssl/third_party/fiat/asm/fiat_curve25519_adx_square.S",
    "vendor/boringssl/third_party/fiat/asm/fiat_p256_adx_mul.S",
    "vendor/boringssl/third_party/fiat/asm/fiat_p256_adx_sqr.S"
];

/// ICU4C's two libraries, which are what `Intl` is.
///
/// The lists are `common/sources.txt` and `i18n/sources.txt` read in order,
/// and both manifests are vendored beside the sources so the next upgrade
/// regenerates this rather than curating it, exactly as BoringSSL's
/// `gen/sources.json` does. Nothing here needs ICU's configure: `platform.h`
/// is checked in rather than generated, so the only thing its build system
/// contributes is one define per library, which `objects` passes.
///
/// Whole rather than pared down. What a program does not reach costs it
/// nothing, the archive being taken a member at a time and `--gc-sections`
/// taking the rest. `NEXT-ICU.md` has the two axes `--icu` slices along, and
/// neither of them is a shorter list than this: the code axis was measured at
/// 4,136 bytes of 2,374,912 and declined.
const ICU_UNITS: [&str; 457] = [
    // ICU's own empty package, which is here for the archive's sake rather
    // than for any program's. A program that reaches `Intl` carries its own
    // sliced package and defines `icudt78_dat` before the archive is read, so
    // this member is never taken; the runtime's C tests link every unit and
    // define none, and without it they do not link at all.
    "vendor/icu/stubdata/stubdata.cpp",
    "vendor/icu/common/appendable.cpp", "vendor/icu/common/bmpset.cpp",
    "vendor/icu/common/brkeng.cpp", "vendor/icu/common/brkiter.cpp",
    "vendor/icu/common/bytesinkutil.cpp", "vendor/icu/common/bytestream.cpp",
    "vendor/icu/common/bytestrie.cpp", "vendor/icu/common/bytestriebuilder.cpp",
    "vendor/icu/common/bytestrieiterator.cpp", "vendor/icu/common/caniter.cpp",
    "vendor/icu/common/characterproperties.cpp", "vendor/icu/common/chariter.cpp",
    "vendor/icu/common/charstr.cpp", "vendor/icu/common/cmemory.cpp", "vendor/icu/common/cstr.cpp",
    "vendor/icu/common/cstring.cpp", "vendor/icu/common/cwchar.cpp",
    "vendor/icu/common/dictbe.cpp", "vendor/icu/common/dictionarydata.cpp",
    "vendor/icu/common/dtintrv.cpp", "vendor/icu/common/edits.cpp",
    "vendor/icu/common/emojiprops.cpp", "vendor/icu/common/errorcode.cpp",
    "vendor/icu/common/filteredbrk.cpp", "vendor/icu/common/filterednormalizer2.cpp",
    "vendor/icu/common/fixedstring.cpp", "vendor/icu/common/icudataver.cpp",
    "vendor/icu/common/icuplug.cpp", "vendor/icu/common/loadednormalizer2impl.cpp",
    "vendor/icu/common/localebuilder.cpp", "vendor/icu/common/localematcher.cpp",
    "vendor/icu/common/localeprioritylist.cpp", "vendor/icu/common/locavailable.cpp",
    "vendor/icu/common/locbased.cpp", "vendor/icu/common/locdispnames.cpp",
    "vendor/icu/common/locdistance.cpp", "vendor/icu/common/locdspnm.cpp",
    "vendor/icu/common/locid.cpp", "vendor/icu/common/loclikely.cpp",
    "vendor/icu/common/loclikelysubtags.cpp", "vendor/icu/common/locmap.cpp",
    "vendor/icu/common/locresdata.cpp", "vendor/icu/common/locutil.cpp",
    "vendor/icu/common/lsr.cpp", "vendor/icu/common/lstmbe.cpp",
    "vendor/icu/common/messagepattern.cpp", "vendor/icu/common/mlbe.cpp",
    "vendor/icu/common/normalizer2.cpp", "vendor/icu/common/normalizer2impl.cpp",
    "vendor/icu/common/normlzr.cpp", "vendor/icu/common/parsepos.cpp",
    "vendor/icu/common/patternprops.cpp", "vendor/icu/common/pluralmap.cpp",
    "vendor/icu/common/propname.cpp", "vendor/icu/common/propsvec.cpp",
    "vendor/icu/common/punycode.cpp", "vendor/icu/common/putil.cpp", "vendor/icu/common/rbbi.cpp",
    "vendor/icu/common/rbbi_cache.cpp", "vendor/icu/common/rbbidata.cpp",
    "vendor/icu/common/rbbinode.cpp", "vendor/icu/common/rbbirb.cpp",
    "vendor/icu/common/rbbiscan.cpp", "vendor/icu/common/rbbisetb.cpp",
    "vendor/icu/common/rbbistbl.cpp", "vendor/icu/common/rbbitblb.cpp",
    "vendor/icu/common/resbund.cpp", "vendor/icu/common/resbund_cnv.cpp",
    "vendor/icu/common/resource.cpp", "vendor/icu/common/restrace.cpp",
    "vendor/icu/common/ruleiter.cpp", "vendor/icu/common/schriter.cpp",
    "vendor/icu/common/serv.cpp", "vendor/icu/common/servlk.cpp", "vendor/icu/common/servlkf.cpp",
    "vendor/icu/common/servls.cpp", "vendor/icu/common/servnotf.cpp",
    "vendor/icu/common/servrbf.cpp", "vendor/icu/common/servslkf.cpp",
    "vendor/icu/common/sharedobject.cpp", "vendor/icu/common/simpleformatter.cpp",
    "vendor/icu/common/static_unicode_sets.cpp", "vendor/icu/common/stringpiece.cpp",
    "vendor/icu/common/stringtriebuilder.cpp", "vendor/icu/common/uarrsort.cpp",
    "vendor/icu/common/ubidi.cpp", "vendor/icu/common/ubidi_props.cpp",
    "vendor/icu/common/ubidiln.cpp", "vendor/icu/common/ubiditransform.cpp",
    "vendor/icu/common/ubidiwrt.cpp", "vendor/icu/common/ubrk.cpp", "vendor/icu/common/ucase.cpp",
    "vendor/icu/common/ucasemap.cpp", "vendor/icu/common/ucasemap_titlecase_brkiter.cpp",
    "vendor/icu/common/ucat.cpp", "vendor/icu/common/uchar.cpp",
    "vendor/icu/common/ucharstrie.cpp", "vendor/icu/common/ucharstriebuilder.cpp",
    "vendor/icu/common/ucharstrieiterator.cpp", "vendor/icu/common/uchriter.cpp",
    "vendor/icu/common/ucln_cmn.cpp", "vendor/icu/common/ucmndata.cpp",
    "vendor/icu/common/ucnv.cpp", "vendor/icu/common/ucnv2022.cpp",
    "vendor/icu/common/ucnv_bld.cpp", "vendor/icu/common/ucnv_cb.cpp",
    "vendor/icu/common/ucnv_cnv.cpp", "vendor/icu/common/ucnv_ct.cpp",
    "vendor/icu/common/ucnv_err.cpp", "vendor/icu/common/ucnv_ext.cpp",
    "vendor/icu/common/ucnv_io.cpp", "vendor/icu/common/ucnv_lmb.cpp",
    "vendor/icu/common/ucnv_set.cpp", "vendor/icu/common/ucnv_u16.cpp",
    "vendor/icu/common/ucnv_u32.cpp", "vendor/icu/common/ucnv_u7.cpp",
    "vendor/icu/common/ucnv_u8.cpp", "vendor/icu/common/ucnvbocu.cpp",
    "vendor/icu/common/ucnvdisp.cpp", "vendor/icu/common/ucnvhz.cpp",
    "vendor/icu/common/ucnvisci.cpp", "vendor/icu/common/ucnvlat1.cpp",
    "vendor/icu/common/ucnvmbcs.cpp", "vendor/icu/common/ucnvscsu.cpp",
    "vendor/icu/common/ucnvsel.cpp", "vendor/icu/common/ucol_swp.cpp",
    "vendor/icu/common/ucptrie.cpp", "vendor/icu/common/ucurr.cpp", "vendor/icu/common/udata.cpp",
    "vendor/icu/common/udatamem.cpp", "vendor/icu/common/udataswp.cpp",
    "vendor/icu/common/uenum.cpp", "vendor/icu/common/uhash.cpp", "vendor/icu/common/uhash_us.cpp",
    "vendor/icu/common/uidna.cpp", "vendor/icu/common/uinit.cpp", "vendor/icu/common/uinvchar.cpp",
    "vendor/icu/common/uiter.cpp", "vendor/icu/common/ulist.cpp", "vendor/icu/common/uloc.cpp",
    "vendor/icu/common/uloc_keytype.cpp", "vendor/icu/common/uloc_tag.cpp",
    "vendor/icu/common/ulocale.cpp", "vendor/icu/common/ulocbuilder.cpp",
    "vendor/icu/common/umapfile.cpp", "vendor/icu/common/umath.cpp",
    "vendor/icu/common/umutablecptrie.cpp", "vendor/icu/common/umutex.cpp",
    "vendor/icu/common/unames.cpp", "vendor/icu/common/unifiedcache.cpp",
    "vendor/icu/common/unifilt.cpp", "vendor/icu/common/unifunct.cpp",
    "vendor/icu/common/uniset.cpp", "vendor/icu/common/uniset_closure.cpp",
    "vendor/icu/common/uniset_props.cpp", "vendor/icu/common/unisetspan.cpp",
    "vendor/icu/common/unistr.cpp", "vendor/icu/common/unistr_case.cpp",
    "vendor/icu/common/unistr_case_locale.cpp", "vendor/icu/common/unistr_cnv.cpp",
    "vendor/icu/common/unistr_props.cpp", "vendor/icu/common/unistr_titlecase_brkiter.cpp",
    "vendor/icu/common/unorm.cpp", "vendor/icu/common/unormcmp.cpp",
    "vendor/icu/common/uobject.cpp", "vendor/icu/common/uprops.cpp",
    "vendor/icu/common/ures_cnv.cpp", "vendor/icu/common/uresbund.cpp",
    "vendor/icu/common/uresdata.cpp", "vendor/icu/common/usc_impl.cpp",
    "vendor/icu/common/uscript.cpp", "vendor/icu/common/uscript_props.cpp",
    "vendor/icu/common/uset.cpp", "vendor/icu/common/uset_props.cpp",
    "vendor/icu/common/usetiter.cpp", "vendor/icu/common/ushape.cpp",
    "vendor/icu/common/usprep.cpp", "vendor/icu/common/ustack.cpp",
    "vendor/icu/common/ustr_cnv.cpp", "vendor/icu/common/ustr_titlecase_brkiter.cpp",
    "vendor/icu/common/ustr_wcs.cpp", "vendor/icu/common/ustrcase.cpp",
    "vendor/icu/common/ustrcase_locale.cpp", "vendor/icu/common/ustrenum.cpp",
    "vendor/icu/common/ustrfmt.cpp", "vendor/icu/common/ustring.cpp",
    "vendor/icu/common/ustrtrns.cpp", "vendor/icu/common/utext.cpp",
    "vendor/icu/common/utf_impl.cpp", "vendor/icu/common/util.cpp",
    "vendor/icu/common/util_props.cpp", "vendor/icu/common/utrace.cpp",
    "vendor/icu/common/utrie.cpp", "vendor/icu/common/utrie2.cpp",
    "vendor/icu/common/utrie2_builder.cpp", "vendor/icu/common/utrie_swap.cpp",
    "vendor/icu/common/uts46.cpp", "vendor/icu/common/utypes.cpp", "vendor/icu/common/uvector.cpp",
    "vendor/icu/common/uvectr32.cpp", "vendor/icu/common/uvectr64.cpp",
    "vendor/icu/common/wintz.cpp", "vendor/icu/i18n/alphaindex.cpp",
    "vendor/icu/i18n/anytrans.cpp", "vendor/icu/i18n/astro.cpp", "vendor/icu/i18n/basictz.cpp",
    "vendor/icu/i18n/bocsu.cpp", "vendor/icu/i18n/brktrans.cpp", "vendor/icu/i18n/buddhcal.cpp",
    "vendor/icu/i18n/calendar.cpp", "vendor/icu/i18n/casetrn.cpp", "vendor/icu/i18n/cecal.cpp",
    "vendor/icu/i18n/chnsecal.cpp", "vendor/icu/i18n/choicfmt.cpp", "vendor/icu/i18n/coleitr.cpp",
    "vendor/icu/i18n/coll.cpp", "vendor/icu/i18n/collation.cpp",
    "vendor/icu/i18n/collationbuilder.cpp", "vendor/icu/i18n/collationcompare.cpp",
    "vendor/icu/i18n/collationdata.cpp", "vendor/icu/i18n/collationdatabuilder.cpp",
    "vendor/icu/i18n/collationdatareader.cpp", "vendor/icu/i18n/collationdatawriter.cpp",
    "vendor/icu/i18n/collationfastlatin.cpp", "vendor/icu/i18n/collationfastlatinbuilder.cpp",
    "vendor/icu/i18n/collationfcd.cpp", "vendor/icu/i18n/collationiterator.cpp",
    "vendor/icu/i18n/collationkeys.cpp", "vendor/icu/i18n/collationroot.cpp",
    "vendor/icu/i18n/collationrootelements.cpp", "vendor/icu/i18n/collationruleparser.cpp",
    "vendor/icu/i18n/collationsets.cpp", "vendor/icu/i18n/collationsettings.cpp",
    "vendor/icu/i18n/collationtailoring.cpp", "vendor/icu/i18n/collationweights.cpp",
    "vendor/icu/i18n/compactdecimalformat.cpp", "vendor/icu/i18n/coptccal.cpp",
    "vendor/icu/i18n/cpdtrans.cpp", "vendor/icu/i18n/csdetect.cpp", "vendor/icu/i18n/csmatch.cpp",
    "vendor/icu/i18n/csr2022.cpp", "vendor/icu/i18n/csrecog.cpp", "vendor/icu/i18n/csrmbcs.cpp",
    "vendor/icu/i18n/csrsbcs.cpp", "vendor/icu/i18n/csrucode.cpp", "vendor/icu/i18n/csrutf8.cpp",
    "vendor/icu/i18n/curramt.cpp", "vendor/icu/i18n/currfmt.cpp", "vendor/icu/i18n/currpinf.cpp",
    "vendor/icu/i18n/currunit.cpp", "vendor/icu/i18n/dangical.cpp", "vendor/icu/i18n/datefmt.cpp",
    "vendor/icu/i18n/dayperiodrules.cpp", "vendor/icu/i18n/dcfmtsym.cpp",
    "vendor/icu/i18n/decContext.cpp", "vendor/icu/i18n/decNumber.cpp",
    "vendor/icu/i18n/decimfmt.cpp", "vendor/icu/i18n/displayoptions.cpp",
    "vendor/icu/i18n/double-conversion-bignum-dtoa.cpp",
    "vendor/icu/i18n/double-conversion-bignum.cpp",
    "vendor/icu/i18n/double-conversion-cached-powers.cpp",
    "vendor/icu/i18n/double-conversion-double-to-string.cpp",
    "vendor/icu/i18n/double-conversion-fast-dtoa.cpp",
    "vendor/icu/i18n/double-conversion-string-to-double.cpp",
    "vendor/icu/i18n/double-conversion-strtod.cpp", "vendor/icu/i18n/dtfmtsym.cpp",
    "vendor/icu/i18n/dtitvfmt.cpp", "vendor/icu/i18n/dtitvinf.cpp", "vendor/icu/i18n/dtptngen.cpp",
    "vendor/icu/i18n/dtrule.cpp", "vendor/icu/i18n/erarules.cpp", "vendor/icu/i18n/esctrn.cpp",
    "vendor/icu/i18n/ethpccal.cpp", "vendor/icu/i18n/fmtable.cpp",
    "vendor/icu/i18n/fmtable_cnv.cpp", "vendor/icu/i18n/format.cpp",
    "vendor/icu/i18n/formatted_string_builder.cpp", "vendor/icu/i18n/formattedval_iterimpl.cpp",
    "vendor/icu/i18n/formattedval_sbimpl.cpp", "vendor/icu/i18n/formattedvalue.cpp",
    "vendor/icu/i18n/fphdlimp.cpp", "vendor/icu/i18n/fpositer.cpp", "vendor/icu/i18n/funcrepl.cpp",
    "vendor/icu/i18n/gender.cpp", "vendor/icu/i18n/gregocal.cpp", "vendor/icu/i18n/gregoimp.cpp",
    "vendor/icu/i18n/hebrwcal.cpp", "vendor/icu/i18n/indiancal.cpp",
    "vendor/icu/i18n/inputext.cpp", "vendor/icu/i18n/islamcal.cpp",
    "vendor/icu/i18n/iso8601cal.cpp", "vendor/icu/i18n/japancal.cpp",
    "vendor/icu/i18n/listformatter.cpp", "vendor/icu/i18n/measfmt.cpp",
    "vendor/icu/i18n/measunit.cpp", "vendor/icu/i18n/measunit_extra.cpp",
    "vendor/icu/i18n/measure.cpp", "vendor/icu/i18n/msgfmt.cpp",
    "vendor/icu/i18n/messageformat2.cpp", "vendor/icu/i18n/messageformat2_arguments.cpp",
    "vendor/icu/i18n/messageformat2_checker.cpp", "vendor/icu/i18n/messageformat2_data_model.cpp",
    "vendor/icu/i18n/messageformat2_errors.cpp", "vendor/icu/i18n/messageformat2_evaluation.cpp",
    "vendor/icu/i18n/messageformat2_formatter.cpp",
    "vendor/icu/i18n/messageformat2_formattable.cpp",
    "vendor/icu/i18n/messageformat2_function_registry.cpp",
    "vendor/icu/i18n/messageformat2_parser.cpp", "vendor/icu/i18n/messageformat2_serializer.cpp",
    "vendor/icu/i18n/name2uni.cpp", "vendor/icu/i18n/nfrs.cpp", "vendor/icu/i18n/nfrule.cpp",
    "vendor/icu/i18n/nfsubs.cpp", "vendor/icu/i18n/nortrans.cpp", "vendor/icu/i18n/nultrans.cpp",
    "vendor/icu/i18n/number_affixutils.cpp", "vendor/icu/i18n/number_asformat.cpp",
    "vendor/icu/i18n/number_capi.cpp", "vendor/icu/i18n/number_compact.cpp",
    "vendor/icu/i18n/number_currencysymbols.cpp", "vendor/icu/i18n/number_decimalquantity.cpp",
    "vendor/icu/i18n/number_decimfmtprops.cpp", "vendor/icu/i18n/number_fluent.cpp",
    "vendor/icu/i18n/number_formatimpl.cpp", "vendor/icu/i18n/number_grouping.cpp",
    "vendor/icu/i18n/number_integerwidth.cpp", "vendor/icu/i18n/number_longnames.cpp",
    "vendor/icu/i18n/number_mapper.cpp", "vendor/icu/i18n/number_modifiers.cpp",
    "vendor/icu/i18n/number_multiplier.cpp", "vendor/icu/i18n/number_notation.cpp",
    "vendor/icu/i18n/number_output.cpp", "vendor/icu/i18n/number_padding.cpp",
    "vendor/icu/i18n/number_patternmodifier.cpp", "vendor/icu/i18n/number_patternstring.cpp",
    "vendor/icu/i18n/number_rounding.cpp", "vendor/icu/i18n/number_scientific.cpp",
    "vendor/icu/i18n/number_simple.cpp", "vendor/icu/i18n/number_skeletons.cpp",
    "vendor/icu/i18n/number_symbolswrapper.cpp", "vendor/icu/i18n/number_usageprefs.cpp",
    "vendor/icu/i18n/number_utils.cpp", "vendor/icu/i18n/numfmt.cpp",
    "vendor/icu/i18n/numparse_affixes.cpp", "vendor/icu/i18n/numparse_compositions.cpp",
    "vendor/icu/i18n/numparse_currency.cpp", "vendor/icu/i18n/numparse_decimal.cpp",
    "vendor/icu/i18n/numparse_impl.cpp", "vendor/icu/i18n/numparse_parsednumber.cpp",
    "vendor/icu/i18n/numparse_scientific.cpp", "vendor/icu/i18n/numparse_symbols.cpp",
    "vendor/icu/i18n/numparse_validators.cpp", "vendor/icu/i18n/numrange_capi.cpp",
    "vendor/icu/i18n/numrange_fluent.cpp", "vendor/icu/i18n/numrange_impl.cpp",
    "vendor/icu/i18n/numsys.cpp", "vendor/icu/i18n/olsontz.cpp", "vendor/icu/i18n/persncal.cpp",
    "vendor/icu/i18n/pluralranges.cpp", "vendor/icu/i18n/plurfmt.cpp",
    "vendor/icu/i18n/plurrule.cpp", "vendor/icu/i18n/quant.cpp",
    "vendor/icu/i18n/quantityformatter.cpp", "vendor/icu/i18n/rbnf.cpp", "vendor/icu/i18n/rbt.cpp",
    "vendor/icu/i18n/rbt_data.cpp", "vendor/icu/i18n/rbt_pars.cpp", "vendor/icu/i18n/rbt_rule.cpp",
    "vendor/icu/i18n/rbt_set.cpp", "vendor/icu/i18n/rbtz.cpp", "vendor/icu/i18n/regexcmp.cpp",
    "vendor/icu/i18n/regeximp.cpp", "vendor/icu/i18n/regexst.cpp", "vendor/icu/i18n/regextxt.cpp",
    "vendor/icu/i18n/region.cpp", "vendor/icu/i18n/reldatefmt.cpp", "vendor/icu/i18n/reldtfmt.cpp",
    "vendor/icu/i18n/rematch.cpp", "vendor/icu/i18n/remtrans.cpp", "vendor/icu/i18n/repattrn.cpp",
    "vendor/icu/i18n/rulebasedcollator.cpp", "vendor/icu/i18n/scientificnumberformatter.cpp",
    "vendor/icu/i18n/scriptset.cpp", "vendor/icu/i18n/search.cpp", "vendor/icu/i18n/selfmt.cpp",
    "vendor/icu/i18n/sharedbreakiterator.cpp", "vendor/icu/i18n/simpletz.cpp",
    "vendor/icu/i18n/smpdtfmt.cpp", "vendor/icu/i18n/smpdtfst.cpp", "vendor/icu/i18n/sortkey.cpp",
    "vendor/icu/i18n/standardplural.cpp", "vendor/icu/i18n/string_segment.cpp",
    "vendor/icu/i18n/strmatch.cpp", "vendor/icu/i18n/strrepl.cpp", "vendor/icu/i18n/stsearch.cpp",
    "vendor/icu/i18n/taiwncal.cpp", "vendor/icu/i18n/timezone.cpp", "vendor/icu/i18n/titletrn.cpp",
    "vendor/icu/i18n/tmunit.cpp", "vendor/icu/i18n/tmutamt.cpp", "vendor/icu/i18n/tmutfmt.cpp",
    "vendor/icu/i18n/tolowtrn.cpp", "vendor/icu/i18n/toupptrn.cpp", "vendor/icu/i18n/translit.cpp",
    "vendor/icu/i18n/transreg.cpp", "vendor/icu/i18n/tridpars.cpp", "vendor/icu/i18n/tzfmt.cpp",
    "vendor/icu/i18n/tzgnames.cpp", "vendor/icu/i18n/tznames.cpp",
    "vendor/icu/i18n/tznames_impl.cpp", "vendor/icu/i18n/tzrule.cpp",
    "vendor/icu/i18n/tztrans.cpp", "vendor/icu/i18n/ucal.cpp", "vendor/icu/i18n/ucln_in.cpp",
    "vendor/icu/i18n/ucol.cpp", "vendor/icu/i18n/ucol_res.cpp", "vendor/icu/i18n/ucol_sit.cpp",
    "vendor/icu/i18n/ucoleitr.cpp", "vendor/icu/i18n/ucsdet.cpp", "vendor/icu/i18n/udat.cpp",
    "vendor/icu/i18n/udateintervalformat.cpp", "vendor/icu/i18n/udatpg.cpp",
    "vendor/icu/i18n/ufieldpositer.cpp", "vendor/icu/i18n/uitercollationiterator.cpp",
    "vendor/icu/i18n/ulistformatter.cpp", "vendor/icu/i18n/ulocdata.cpp",
    "vendor/icu/i18n/umsg.cpp", "vendor/icu/i18n/unesctrn.cpp", "vendor/icu/i18n/uni2name.cpp",
    "vendor/icu/i18n/units_data.cpp", "vendor/icu/i18n/units_complexconverter.cpp",
    "vendor/icu/i18n/units_converter.cpp", "vendor/icu/i18n/units_router.cpp",
    "vendor/icu/i18n/unum.cpp", "vendor/icu/i18n/unumsys.cpp", "vendor/icu/i18n/upluralrules.cpp",
    "vendor/icu/i18n/uregex.cpp", "vendor/icu/i18n/uregexc.cpp", "vendor/icu/i18n/uregion.cpp",
    "vendor/icu/i18n/usearch.cpp", "vendor/icu/i18n/uspoof.cpp",
    "vendor/icu/i18n/uspoof_build.cpp", "vendor/icu/i18n/uspoof_conf.cpp",
    "vendor/icu/i18n/uspoof_impl.cpp", "vendor/icu/i18n/utf16collationiterator.cpp",
    "vendor/icu/i18n/utf8collationiterator.cpp", "vendor/icu/i18n/utmscale.cpp",
    "vendor/icu/i18n/utrans.cpp", "vendor/icu/i18n/vtzone.cpp", "vendor/icu/i18n/vzone.cpp",
    "vendor/icu/i18n/windtfmt.cpp", "vendor/icu/i18n/winnmfmt.cpp",
    "vendor/icu/i18n/wintzimpl.cpp", "vendor/icu/i18n/zonemeta.cpp", "vendor/icu/i18n/zrule.cpp",
    "vendor/icu/i18n/ztrans.cpp",
];

/// The data package, as the one object that is not compiled from anything.
///
/// `icudata.S` is an `.incbin` of `icudt78l.dat` under the name
/// `U_ICUDATA_ENTRY_POINT` expands to, which is ICU's static data packaging.
/// It is 31.6 MB against 1.4 MB for all the code a formatting program takes,
/// so it is the whole of what `--icu` has to slice, and it is not per target:
/// one little-endian package answers every LE machine where a Rust staticlib
/// would have been rebuilt for each.
/// The assembly that includes the package, compiled per program rather than
/// into the archive: the code is the same everywhere and the data is not.
const ICU_DATA_UNIT: &str = "vendor/icu/icudata.S";

/// The C++ units, which are why the link line asks for the
/// C++ standard library rather than for the unwinder alone.
///
/// `ada` is the URL parser node itself uses, so what this answers for a URL is
/// what node answers by construction rather than by chasing its edge cases.
/// `ieee754.cc` is the same argument for `Math`, and `math.cpp` the C surface
/// over it: the machine's own `libm` disagrees with node on a quarter of the
/// values tried, and a last-ulp difference is still a different answer.
/// `dtoa.cpp` is thirty lines of ours over Dragonbox, which is the shortest
/// round-trip digits of a double: what was there before ran `snprintf` and
/// `strtod` up to eighteen times each and cost about 1050 nanoseconds a
/// number against Dragonbox's 7.
///
/// Both are compiled with the standard swapped and this project's warning set
/// off, because the set is C's.
const VENDOR_CXX_UNITS: [&str; 5] =
    ["vendor/ada/ada.cpp", "vendor/fdlibm/ieee754.cc", "dtoa.cpp", "math.cpp", "cxxshim.cc"];

/// The C++ units that can raise, which is the one that allocates.
///
/// `ada` builds `std::string`, so a failed allocation there throws and the
/// frames it passes have to be able to carry it. The other three are
/// arithmetic over doubles: Dragonbox and fdlibm allocate nothing, hold no
/// state and have no I/O, so `-fno-exceptions` says what is already true of
/// them rather than taking anything away.
const CXX_THROWS: &[&str] = &["vendor/ada/ada.cpp"];

/// Where build artifacts live, which is deliberately not the temporary
/// directory.
///
/// It used to be `std::env::temp_dir()`. On this machine that is `/tmp`, and
/// `/tmp` is a tmpfs: the object cache was held in RAM, it reached 12 GB
/// across 5,592 entries in a day, and a reboot wiped it so every session paid
/// the cold build again. Both halves of that are wrong, and a cache that
/// cannot survive a reboot is not a cache.
///
/// So it goes where a cache goes, which is the same place cargo, ccache and
/// everything else put one. `TSLLVM_CACHE_DIR` overrides it, then
/// `XDG_CACHE_HOME`, then `~/.cache`; the temporary directory is only the
/// answer when there is no home to put it in.
fn cache_root() -> PathBuf {
    if let Some(d) = std::env::var_os("TSLLVM_CACHE_DIR") {
        return PathBuf::from(d);
    }
    if let Some(d) = std::env::var_os("XDG_CACHE_HOME")
        && !d.is_empty()
    {
        return PathBuf::from(d).join("tsllvm");
    }
    if let Some(h) = std::env::var_os("HOME")
        && !h.is_empty()
    {
        return PathBuf::from(h).join(".cache").join("tsllvm");
    }
    std::env::temp_dir().join("tsllvm")
}

/// The per-compile scratch, which holds the `.ll` on its way to clang.
///
/// Removed by `drop_scratch` when the build finishes, and swept by age on the
/// way in for the runs that did not get there: `fail` exits the process, so
/// nothing unwinds and no destructor gets to tidy up. Not sweeping was worth
/// 77,284 abandoned directories in `/tmp`.
fn scratch_dir() -> PathBuf {
    let root = cache_root().join("build");
    sweep_stale(&root, std::time::Duration::from_secs(3600));
    let dir = root.join(format!("{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    if let Err(e) = std::fs::create_dir_all(&dir) {
        fail(&format!("creating {}: {e}", dir.display()));
    }
    dir
}

fn drop_scratch(dir: &Path) {
    let _ = std::fs::remove_dir_all(dir);
}

// ---------------------------------------------------------------- the locks
//
// One builder at a time across processes, for the object cache and for the
// unpacked runtime. `create_dir` is the primitive because it either creates or
// fails with no window between the two, and it needs nothing this project
// forbids.
//
// What it cannot say on its own is whether the holder is still there. A run
// that is interrupted -- a Ctrl-C in a gate, a worktree cancelled, an OOM kill
// -- leaves the directory behind with nobody coming back for it, and every
// later build in every worktree then waited out the whole cap for a process
// that had already gone. Two worktrees share these keys by design: the
// vendored tree is the same 449 objects either side, and sharing the work is
// the point.
//
// So the holder says so, once a second, from a thread of its own. A waiter
// that sees nothing for `LOCK_STALE` takes the lock over. A process that is
// killed stops saying it in the same instant, whatever signal took it, because
// the thread goes with the process.

/// How long a lock may go unmentioned before a waiter treats it as abandoned.
///
/// Comfortably longer than the gap between two heartbeats and shorter than
/// anything a person will sit through. It is not a bound on the work: a holder
/// that is alive keeps saying so however long it takes.
const LOCK_STALE: std::time::Duration = std::time::Duration::from_secs(10);

/// The heartbeat a lock's holder keeps. Dropping it stops the thread; the
/// process ending stops it too, which is the case this exists for.
struct Heartbeat {
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Heartbeat {
    fn start(lock: &Path) -> Heartbeat {
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let beat = lock.join("beat");
        let flag = std::sync::Arc::clone(&stop);
        // Written once here as well, so a waiter that looks between the
        // `create_dir` and the first tick sees a fresh lock rather than a
        // missing heartbeat.
        let _ = std::fs::write(&beat, b"");
        std::thread::spawn(move || {
            while !flag.load(std::sync::atomic::Ordering::Relaxed) {
                std::thread::sleep(std::time::Duration::from_secs(1));
                if std::fs::write(&beat, b"").is_err() {
                    return;
                }
            }
        });
        Heartbeat { stop }
    }
}

impl Drop for Heartbeat {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// Whether this lock's holder has said anything recently.
///
/// A lock with no heartbeat in it yet is one created microseconds ago, so the
/// directory's own age answers for it until the first tick lands.
fn lock_fresh(lock: &Path) -> bool {
    let age = |p: PathBuf| {
        std::fs::metadata(p)
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
    };
    match age(lock.join("beat")) {
        Some(d) => d < LOCK_STALE,
        None => age(lock.to_path_buf()).is_none_or(|d| d < LOCK_STALE),
    }
}

/// Take a lock whose holder has gone, so that the caller does the work rather
/// than waiting for a process that will never finish.
fn lock_steal(lock: &Path) -> Option<Heartbeat> {
    if lock_fresh(lock) {
        return None;
    }
    let _ = std::fs::remove_dir_all(lock);
    std::fs::create_dir(lock).ok().map(|()| Heartbeat::start(lock))
}

/// Anything under `dir` older than `age`, removed.
///
/// This is what collects a staging directory whose build lost the rename race
/// and a scratch directory whose build died. Both are named by process id, and
/// a pid is reused, so age rather than liveness is what decides.
fn sweep_stale(dir: &Path, age: std::time::Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let now = std::time::SystemTime::now();
    for e in entries.flatten() {
        let Ok(meta) = e.metadata() else { continue };
        let Ok(modified) = meta.modified() else { continue };
        if now.duration_since(modified).is_ok_and(|d| d > age) {
            if meta.is_dir() {
                let _ = std::fs::remove_dir_all(e.path());
            } else {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
}

/// `runtime/`, packed by `build.rs` and carried inside this binary.
static RUNTIME_PACK: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/runtime.pack"));

/// Where the runtime's sources are, which is wherever this binary put them.
///
/// Always the unpacked copy, never the tree beside the source. That is one
/// code path rather than two, so what a shipped binary does is what every gate
/// here exercises; and it is not stale, because `build.rs` reruns on any
/// change under `runtime/` and a changed pack unpacks under a new key.
fn runtime_dir() -> PathBuf {
    let dir = cache_root().join("runtime").join(env!("TSLLVM_PACK_KEY"));
    // A marker written last, so a half-written directory is never mistaken for
    // a finished one.
    let done = dir.join(".unpacked");
    if done.is_file() {
        touch(&dir);
        return dir;
    }
    unpack_runtime(&dir, &done)
}

fn unpack_runtime(dir: &Path, done: &Path) -> PathBuf {
    // The same lock the object cache takes, for the same reason: the gates run
    // many builds at once and the first one on a new machine would otherwise
    // have all of them writing the same 764 files over each other.
    let lock = dir.with_extension("lock");
    let _ = std::fs::create_dir_all(dir.parent().unwrap_or(dir));
    // The key is the packed runtime's, so every edit to `runtime/` leaves a
    // tree of its own behind: 453 of them at 26 MB was 12 GB. Swept here
    // because this is the only path that adds one, and on the same age as the
    // archives made from it, which is what keeps the two in step.
    if let Some(root) = dir.parent() {
        sweep_stale(root, ARCHIVE_STALE);
    }
    let mut held = std::fs::create_dir(&lock).ok().map(|()| Heartbeat::start(&lock));
    if held.is_none() {
        // For as long as the holder keeps saying it is there. One that has
        // gone quiet has gone, and its lock is taken over rather than waited
        // out; see `Heartbeat`.
        loop {
            if done.is_file() {
                return dir.to_path_buf();
            }
            if !lock.is_dir() {
                break;
            }
            if let Some(h) = lock_steal(&lock) {
                held = Some(h);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    if done.is_file() {
        drop(held);
        let _ = std::fs::remove_dir_all(&lock);
        return dir.to_path_buf();
    }

    let raw_len: usize = env!("TSLLVM_PACK_RAW_LEN").parse().unwrap_or(0);
    let Ok(raw) = miniz_oxide::inflate::decompress_to_vec_with_limit(RUNTIME_PACK, raw_len.max(1))
    else {
        let _ = std::fs::remove_dir_all(&lock);
        fail("the runtime packed into this binary did not decompress");
    };

    // Into a staging directory and then renamed, so nothing ever reads a
    // partly written tree even if this process dies in the middle.
    let staging = dir.with_extension(format!("{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&staging);
    let mut at = 0usize;
    while at + 4 <= raw.len() {
        let n = read_u32(&raw, &mut at) as usize;
        if at + n > raw.len() {
            break;
        }
        let name = String::from_utf8_lossy(&raw[at..at + n]).into_owned();
        at += n;
        if at + 4 > raw.len() {
            break;
        }
        let len = read_u32(&raw, &mut at) as usize;
        if at + len > raw.len() {
            break;
        }
        let path = staging.join(&name);
        if let Some(parent) = path.parent()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            let _ = std::fs::remove_dir_all(&lock);
            fail(&format!("creating {}: {e}", parent.display()));
        }
        if let Err(e) = std::fs::write(&path, &raw[at..at + len]) {
            let _ = std::fs::remove_dir_all(&lock);
            fail(&format!("writing {}: {e}", path.display()));
        }
        at += len;
    }
    let _ = std::fs::write(staging.join(".unpacked"), b"");
    // Another process may have won; its copy is this copy, the key is the
    // content.
    if std::fs::rename(&staging, dir).is_err() && !done.is_file() {
        let _ = std::fs::remove_dir_all(&staging);
        let _ = std::fs::remove_dir_all(&lock);
        fail("could not put the unpacked runtime in place");
    }
    let _ = std::fs::remove_dir_all(&staging);
    drop(held);
    let _ = std::fs::remove_dir_all(&lock);
    dir.to_path_buf()
}

fn read_u32(b: &[u8], at: &mut usize) -> u32 {
    let mut n = [0u8; 4];
    n.copy_from_slice(&b[*at..*at + 4]);
    *at += 4;
    u32::from_le_bytes(n)
}

fn locate_runtime() -> Vec<PathBuf> {
    let dir = runtime_dir();
    RUNTIME_UNITS.iter().map(|u| dir.join(u)).collect()
}

fn locate_vendor_cxx() -> Vec<PathBuf> {
    let dir = runtime_dir();
    VENDOR_CXX_UNITS.iter().map(|u| dir.join(u)).collect()
}

fn locate_vendor() -> Vec<PathBuf> {
    let dir = runtime_dir();
    VENDOR_UNITS.iter().map(|u| dir.join(u)).collect()
}

fn locate_icu() -> Vec<PathBuf> {
    let dir = runtime_dir();
    ICU_UNITS.iter().map(|u| dir.join(u)).collect()
}

fn locate_boringssl() -> Vec<PathBuf> {
    let dir = runtime_dir();
    BORINGSSL_UNITS.iter().map(|u| dir.join(u)).collect()
}

fn locate_boringssl_asm() -> Vec<PathBuf> {
    let dir = runtime_dir();
    BORINGSSL_ASM.iter().map(|u| dir.join(u)).collect()
}

/// Where the vendored headers are, for the units that include them.
/// What linking raylib needs, and only where the program reached it.
///
/// `@ts_gfx_` in the module is the question: a program that imported
/// `tsllvm:gfx` and called nothing in it emits no reference, needs no GL
/// context, and should not carry a `DT_NEEDED` on the display server for a
/// window it never opens.
///
/// These cannot be vendored the way BoringSSL and raylib itself were. `libGL`
/// is the driver and `libX11` is the display server's client library; both are
/// the machine's, and a program that carried its own copy would be talking to
/// the wrong one.
/// The linker flags a program that imports a Node-API addon needs.
///
/// Three things, and leaving out any one of them produces a program that
/// builds and then does not work.
///
/// The addon goes on the command line as a shared object, which is what it is,
/// so the dynamic loader maps it before `main` and binds its `napi_*` calls to
/// this program. `--no-as-needed` around it because nothing in the program has
/// an undefined symbol the addon satisfies: the entry is read through a handle
/// rather than by reference, and `--as-needed` would drop the whole dependency.
///
/// The runpath, because the `.node` file is wherever the package put it and
/// `NEEDED` records the name rather than the path when the addon has a
/// `SONAME`, which `bufferutil` and `classic-level` both do.
///
/// And the export list. napi-rs's `dyn-symbols` builds, which is half the
/// addons published today, resolve the whole table with `dlsym` against the
/// running image, so the host has to publish it. Naming the two prefixes costs
/// 8 KB of `.dynsym` where `-rdynamic` costs 12 and publishes everything else
/// in the program besides.
fn napi_link(graph: &loader::Graph<'_>) -> Vec<String> {
    if graph.addons.is_empty() {
        return Vec::new();
    }
    let mut out = vec!["-Wl,--no-as-needed".to_string()];
    let mut dirs: Vec<String> = Vec::new();
    for a in &graph.addons {
        out.push(a.path.to_string_lossy().to_string());
        if let Some(d) = a.path.parent() {
            let d = d.to_string_lossy().to_string();
            if !dirs.contains(&d) {
                dirs.push(d);
            }
        }
    }
    out.push("-Wl,--as-needed".to_string());
    for d in dirs {
        out.push(format!("-Wl,-rpath,{d}"));
    }
    out.push("-Wl,--export-dynamic-symbol=napi_*".to_string());
    out.push("-Wl,--export-dynamic-symbol=node_api_*".to_string());
    // And `napi_async.c`, whether or not the program awaits anything. An
    // archive member is taken only for a symbol already undefined, and a
    // `dyn-symbols` addon has no undefined `napi_*` at all: it resolves the
    // table with `dlsym` against the running image, so a unit nothing pulled
    // in is a name that answers "has not been loaded" the first time the addon
    // asks. Registration reaches `napi_create_threadsafe_function` in 12 of the
    // 22 addons here, so this is not a corner. It costs 8 KB and no loop: what
    // starts the loop is `ts_run_loop`, and whether that is called is
    // `drains_loop`'s question rather than the linker's.
    out.push("-Wl,--undefined=napi_create_threadsafe_function".to_string());
    out
}


fn gl_libraries(ir: &str) -> Vec<String> {
    if !ir.contains("@ts_gfx_") {
        return Vec::new();
    }
    if cfg!(target_os = "macos") {
        ["Cocoa", "IOKit", "CoreVideo", "OpenGL"]
            .iter()
            .flat_map(|f| ["-framework".to_string(), (*f).to_string()])
            .collect()
    } else {
        vec!["-lGL".to_string(), "-lX11".to_string()]
    }
}

fn vendor_include() -> Vec<String> {
    let dir = runtime_dir();
    vec![
        format!("-I{}", dir.join("vendor/picohttpparser").display()),
        format!("-I{}", dir.join("vendor/ada").display()),
        format!("-I{}", dir.join("vendor/boringssl/include").display()),
        format!("-I{}", dir.join("vendor/boringssl").display()),
        format!("-I{}", dir.join("vendor/zlib-ng").display()),
        format!("-I{}", dir.join("vendor/nghttp2").display()),
        format!("-I{}", dir.join("vendor/nghttp2/includes").display()),
        format!("-I{}", dir.join("vendor/termbox2").display()),
        format!("-I{}", dir.join("vendor/raylib").display()),
        format!("-I{}", dir.join("vendor/raylib/external/glfw/include").display()),
        format!("-I{}", dir.join("vendor/raygui").display()),
        format!("-I{}", dir.join("vendor/sqlite").display()),
        // ICU's two libraries, ahead of the machine's headers rather than
        // beside them: a box with `libicu-dev` on it has `unicode/uloc.h` on
        // the default search path too, and `intl.c` compiled against those
        // while linking these is a version skew nothing would report.
        format!("-I{}", dir.join("vendor/icu/common").display()),
        format!("-I{}", dir.join("vendor/icu/i18n").display()),
        // Where `icudata.S` finds the package it includes. The assembler
        // resolves `.incbin` against the include path, and the file keeps the
        // name ICU gave it because `icupkg` derives an item's expected prefix
        // from the filename and fails on every call otherwise.
        format!("-I{}", dir.join("vendor/icu/data").display()),
    ]
}

fn line_col(src: &str, offset: usize) -> (usize, usize) {
    let mut line = 1;
    let mut col = 1;
    for (i, ch) in src.char_indices() {
        if i >= offset {
            break;
        }
        if ch == '\n' {
            line += 1;
            col = 1;
        } else {
            col += 1;
        }
    }
    (line, col)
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

/// Build every body, check the graph, then emit. The verifier runs on the way
/// out of the builder because a malformed graph emits happily and misbehaves
/// later, which is much harder to trace back than a failure here.
fn build_via_mir(
    graph: &loader::Graph<'_>,
    analysis: &infer::Analysis,
    module_name: &str,
    fast_math: bool,
    rc_check: bool,
) -> Result<(String, icu::Needs), infer::Error> {
    let tp = std::time::Instant::now();
    let phase = std::env::var_os("TSLLVM_PHASES").is_some();
    let mut b = build::Builder::new(analysis, graph);
    b.declare_globals();
    b.declare_statics();
    let mut bodies = b.build_functions()?;
    bodies.extend(b.build_classes()?);
    bodies.extend(b.build_spawners()?);
    bodies.push(b.build_main()?);
    // One per worker entry point, each an entry of its own so the dead-code
    // walk below keeps it: nothing in the module names them, the caller being
    // `ts_worker_start` through a pointer.
    bodies.extend(b.build_workers()?);
    // Lambdas are lifted out of the expressions that made them.
    bodies.extend(std::mem::take(&mut b.extra));
    // What `convert` could not build. It answers a triple rather than an `R`,
    // so a case it cannot lower is recorded rather than raised, and the first
    // one is reported here: a value with nowhere to go in a union used to be
    // handed through untagged, which reads back as tag zero and is never
    // released.
    if !b.refusals.is_empty() {
        return Err(b.refusals.remove(0));
    }
    // What every `tsllvm:parallel` body touches, followed through the calls it
    // makes. Here rather than at the call it was lowered from, because that is
    // where the whole program is in hand: a recursive `join` is the shape the
    // fork-join half exists for, and reading only the body itself could not
    // see past its own call.
    // Before the walk, so a call through a closure the builder emitted a name
    // for is one the walk can follow. It used to run inside the counting loop
    // below, which is after this: a `parMap` whose body called a helper bound
    // to a local was refused for naming no body, and it named one all along.
    let mut direct: Vec<usize> = Vec::with_capacity(bodies.len());
    for body in &mut bodies {
        direct.push(devirt::run(body));
    }
    if let Some(e) = b.check_parallel(&bodies) {
        return Err(e);
    }
    // Before counting, because the spill of a live local into the frame is an
    // ordinary field store and the release pass has to see it as one. That is
    // what makes a dropped task release what it was holding.
    if phase {
        eprintln!("  build mir: {} ms ({} bodies)", tp.elapsed().as_millis(), bodies.len());
    }
    let tc = std::time::Instant::now();
    let mut frames = std::mem::take(&mut b.frames);
    for body in &mut bodies {
        coro::split(body, &mut frames);
        // After the split, so the blocks it made are sealed too.
        coro::seal(body);
    }
    // What each container slot holds, so a store can release what it replaces.
    // Built after the split, because a coroutine frame grows a slot per local
    // that turns out to live across an `await`.
    if phase {
        eprintln!("  coro: {} ms", tc.elapsed().as_millis());
    }
    let tr = std::time::Instant::now();
    let slots = rc::Slots::new(analysis, &b.envs, &frames, &b.global_types(), &bodies);
    for (i, body) in bodies.iter_mut().enumerate() {
        if let Err(problems) = verify::verify(body) {
            for p in &problems {
                eprintln!("tsllvm: malformed MIR: {p}");
            }
            std::process::exit(1);
        }
        // The same order and for the same reason: a bounds check this folds
        // away takes an arm with it, and the counting pass reads the graph
        // that is left rather than one with a branch nothing reaches.
        rc::apply_frozen_facts(body, &slots);
        let r = rc::insert(body, &slots);
        // Which unwind edges earned a landing pad is only answerable once the
        // releases are placed, so it is decided here rather than in the
        // builder, and the verifier below sees the graph that gets emitted.
        rc::finish_unwind_edges(body);
        if std::env::var_os("TSLLVM_RC_STATS").is_some() {
            eprintln!(
                "rc {}: {} dup, {} drop, {} cancelled, {} devirtualised",
                body.name, r.dups, r.drops, r.cancelled, direct[i]
            );
        }
        // A pass that produces a malformed graph is caught here rather than at
        // run time, which is the whole reason the verifier exists.
        if let Err(problems) = verify::verify(body) {
            for p in &problems {
                eprintln!("tsllvm: reference counting produced malformed MIR: {p}");
            }
            std::process::exit(1);
        }
    }
    if phase {
        eprintln!("  rc+verify: {} ms", tr.elapsed().as_millis());
    }

    // What nothing can reach is not emitted. `build_functions` and
    // `classes_of` walk declarations rather than call sites, so a program
    // importing one member of `node:test` gets the runner, the four reporters
    // and the snapshot store as well, and pays to have every one of them
    // assembled on every build.
    //
    // The roots are the whole of the correctness argument: they are the
    // symbols the module names from outside a body, and the module is what the
    // linker resolves. Everything else is found from them by the walk.
    let tp = std::time::Instant::now();
    let mut roots: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for body in &bodies {
        if body.is_entry || body.is_worker {
            roots.insert(body.name.trim_start_matches('@').to_string());
        }
    }
    // `Error` and `CancellationError`, whose instances the runtime builds
    // rather than the program: `ts_set_error_layout` is handed their vtable so
    // that a `throw` from C answers as one of them. No `New` names those, so
    // nothing else here would.
    let mut class_roots: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for name in ["Error", "CancellationError"] {
        if analysis.classes.contains_key(name) {
            class_roots.insert(name.to_string());
        }
    }
    // The thunk that presents a named function as a closure calls it by name,
    // and the thunk is written from `fn_thunks` rather than from a body.
    for name in &b.fn_thunks {
        if let Some(sig) = analysis.fns.get(name) {
            roots.insert(sig.ll_name.trim_start_matches('@').to_string());
        }
    }
    // A witness table over a class calls that class's members, through the
    // vtable where it dispatches and by name where it does not. Every method
    // rather than the ones the interface declares: the table is written from
    // the shape and the receiver, and duplicating which of the two decides
    // each slot would be a second copy of `bound_entry` to keep in step.
    for (recv, _) in b.witnesses.values() {
        let crate::ty::Ty::Class(c) = recv.inner() else { continue };
        let Some(ci) = analysis.classes.get(c) else { continue };
        for sig in ci.methods.values() {
            roots.insert(sig.ll_name.trim_start_matches('@').to_string());
        }
    }
    let virt = |class: &str, slot: u32| -> Vec<String> {
        let Some(ci) = analysis.classes.get(class) else { return Vec::new() };
        let Some(m) = slot.checked_sub(2).and_then(|i| ci.vslots.get(i as usize)) else {
            return Vec::new();
        };
        crate::infer::Infer::method_impls(analysis, class, m)
    };
    // What one class's table names, which is what makes it live.
    let vtable = |class: &str| -> Vec<String> {
        let Some(ci) = analysis.classes.get(class) else { return Vec::new() };
        if !ci.polymorphic {
            return Vec::new();
        }
        ci.vslots
            .iter()
            .filter(|slot| !ci.abstract_members.contains(slot))
            .filter_map(|slot| analysis.slot_sig(class, slot))
            .map(|sig| sig.ll_name.clone())
            .collect()
    };
    let live = mir::reachable_bodies(&bodies, &roots, &class_roots, &virt, &vtable);
    let before = bodies.len();
    bodies.retain(|b| live.bodies.contains(b.name.trim_start_matches('@')));
    if phase {
        eprintln!(
            "  reach: {} ms ({} of {} bodies, {} of {} classes kept)",
            tp.elapsed().as_millis(),
            bodies.len(),
            before,
            live.classes.len(),
            analysis.class_order.len()
        );
    }

    let te = std::time::Instant::now();
    let strings = b.strings.clone();
    let mut e = emit::Emitter::new(analysis, &strings);

    // The wasm modules, compiled before the emitter walks the bodies so that a
    // construct one of them uses and this compiler does not build is an error
    // naming it and the byte it was found at, reported against the `import`
    // that reached it. A wasm binary has no lines, so the caret goes on the
    // specifier.
    let mut wasm = wasm::Emitted::empty();
    let mut wasm_inits = Vec::new();
    if !analysis.wasm.is_empty() {
        let (mem, hdr) = e.wasm_tbaa();
        wasm.ir.push_str(&wasm::preamble());
        for inst in &analysis.wasm {
            match wasm::module_ir(inst, (&mem, &hdr)) {
                Ok(one) => {
                    wasm.absorb(one);
                    wasm_inits.push(inst.init_symbol());
                }
                Err(r) => {
                    let (file, lo, hi) = inst.from;
                    return Err(infer::Error {
                        file,
                        span: oxc_span::Span::new(lo, hi),
                        msg: format!("{}: {r}", inst.path),
                    });
                }
            }
        }
    }
    e.set_wasm(wasm, wasm_inits);
    e.envs = std::mem::take(&mut b.envs);
    e.frames = frames;
    e.fn_thunks = std::mem::take(&mut b.fn_thunks);
    e.witnesses = std::mem::take(&mut b.witnesses);
    e.used_str_index = b.str_index_used;
    e.fast_math = fast_math;
    e.rc_check = rc_check;
    e.cyclic = cycle::analyse(analysis, &e.envs, &e.frames);
    if std::env::var_os("TSLLVM_CYCLES").is_some() {
        eprintln!(
            "cyclic: {} candidate, {} traced",
            e.cyclic.candidate.len(),
            e.cyclic.id.len()
        );
        let mut names: Vec<String> =
            e.cyclic.candidate.iter().map(|o| format!("{o:?}")).collect();
        names.sort();
        for n in names {
            eprintln!("  candidate {n}");
        }
    }
    e.live_classes = live.classes;
    e.globals_of(&b.global_defs());
    let ir = e.module(&bodies, module_name);
    if phase {
        eprintln!("  emit: {} ms ({} bytes)", te.elapsed().as_millis(), ir.len());
    }
    Ok((ir, b.icu.clone()))
}

fn fail(msg: &str) -> ! {
    eprintln!("tsllvm: {msg}");
    std::process::exit(1);
}

/// The program's own copy of ICU's data, sliced to what it reaches.
///
/// `None` where the program reaches no `Intl` at all, which is nearly all of
/// them: the object is 31.6 MB before slicing and nothing links it by
/// accident, the archive member holding the binding not being taken either.
///
/// The slice is written into the program's build directory under the name ICU
/// gave the package, because `icudata.S` includes it by that name and because
/// ICU derives an item's expected prefix from it. The assembly is the vendored
/// one, compiled here rather than in the shared archive: the code is the same
/// for every program and the data is not.
fn icu_data_object(
    dir: &Path,
    ir: &str,
    needs: &icu::Needs,
    asked: &IcuSlice,
    opt_level: &str,
    tc: &Toolchain,
) -> Option<PathBuf> {
    let surfaces = icu::Surfaces::of(ir);
    if !surfaces.any() {
        return None;
    }
    let source = runtime_dir().join("vendor/icu/data/icudt78l.dat");
    let bytes = std::fs::read(&source)
        .unwrap_or_else(|e| fail(&format!("reading {}: {e}", source.display())));
    let package = icu::Package::read(&bytes).unwrap_or_else(|e| fail(&e));
    let all: Vec<String> = package.items.iter().map(|i| i.name.clone()).collect();
    // What the call sites asked for, widened by what `--icu` named.
    let mut needs = needs.clone();
    let mut every = false;
    match asked {
        IcuSlice::Reached => {}
        // The world, which is what a program reading a tag out of a request
        // header wants and is the package ICU ships.
        IcuSlice::Full => every = true,
        IcuSlice::Named(tags) => {
            for t in tags {
                needs.saw(t);
            }
        }
    }
    let keep = if every {
        all.iter().cloned().collect()
    } else {
        package.closure(&icu::roots(&package, &needs, &surfaces, &all))
    };
    let sliced = package.write(&keep);
    if std::env::var_os("TSLLVM_ICU").is_some() {
        eprintln!(
            "icu: {} of {} items, {:.2} MB of {:.2}",
            keep.len(),
            all.len(),
            sliced.len() as f64 / 1_048_576.0,
            bytes.len() as f64 / 1_048_576.0
        );
        if std::env::var_os("TSLLVM_ICU_LIST").is_some() {
            for n in &keep {
                eprintln!("  {n}");
            }
        }
    }
    let data = dir.join("icudt78l.dat");
    if let Some(keep_at) = std::env::var_os("TSLLVM_ICU_SAVE") {
        let _ = std::fs::write(PathBuf::from(keep_at), &sliced);
    }
    std::fs::write(&data, &sliced)
        .unwrap_or_else(|e| fail(&format!("writing {}: {e}", data.display())));
    let obj = dir.join("icudata.o");
    let asm = runtime_dir().join(ICU_DATA_UNIT);
    // The build directory first on the include path, so the `.incbin` finds
    // this program's package rather than the whole one beside the assembly.
    let status = tc
        .command(false)
        .arg(opt_level)
        .arg(format!("-I{}", dir.display()))
        .arg("-c")
        .arg(&asm)
        .arg("-o")
        .arg(&obj)
        .status();
    match status {
        Ok(s) if s.success() => Some(obj),
        _ => fail("could not assemble the ICU data for this program"),
    }
}

/// What `--icu` asked for.
enum IcuSlice {
    /// The locales the program writes, which is the default and is what makes
    /// a formatting program small.
    Reached,
    /// A set named at the command line, for a program whose tag arrives in a
    /// request rather than in its source.
    Named(Vec<String>),
    /// Every locale ICU carries.
    Full,
}
