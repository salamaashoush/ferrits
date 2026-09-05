mod api;
mod build;
mod cache;
mod config;
mod coro;
mod cycle;
mod devirt;
mod emit;
mod icu;
mod infer;
mod intl;
mod loader;
mod mir;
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
use std::process::Command;

use oxc_allocator::Allocator;

use cache::{cache_root, drop_scratch, scratch_dir};
use runtime::objects::{
    base_cflags, icu_data_object, node_version_define, program_objects, runtime_objects,
    shard_count, version_define, IcuSlice, C_FEATURE_MACROS, NODE_COMPAT,
};
use runtime::pack::{locate_runtime, locate_vendor_cxx, runtime_dir, vendor_include};
use runtime::units::{runtime_units, Unit, ICU_DATA_UNIT, RUNTIME_UNITS, SQLITE_DEFINES};
use toolchain::{clang, Toolchain};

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

