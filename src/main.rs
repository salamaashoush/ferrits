mod build;
mod coro;
mod devirt;
mod loader;
mod mir;
mod emit;
mod infer;
mod api;
mod rc;
mod regex;
mod rt;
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
/// `conformance.sh` compares output against, which is a question about the
/// test bench; this says which node's API a program may expect, which is a
/// question about the runtime. Tying them would move this every time the
/// bench moved.
const NODE_COMPAT: &str = "26.3.0";

fn node_version_define() -> String {
    format!("-DTSLLVM_NODE_VERSION=\"{NODE_COMPAT}\"")
}

fn main() {
    let mut args: Vec<String> = std::env::args().skip(1).collect();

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
        Some("emit") | Some("emit-llvm") => {
            args.remove(0);
            Cmd::Emit
        }
        Some("abi-check") => return abi_check(),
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
    let mut opt = "-O3".to_string();
    let mut fast_math = false;
    let mut strict_f64 = false;
    let mut unchecked_index = false;
    let mut show_repr = false;
    let mut stats = false;
    let mut lto = true;
    let mut emit_mir = false;
    let mut rc_check = false;
    let mut sanitize = false;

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
            "--no-lto" => lto = false,
            "--emit-mir" => emit_mir = true,
            "-O0" | "-O1" | "-O2" | "-O3" | "-Os" => opt = a.clone(),
            "-o" => output = it.next().map(PathBuf::from),
            "-h" | "--help" => return usage(),
            // The first non-flag is the source; anything after it in `run`
            // mode is an argument for the program.
            other if input.is_none() => input = Some(PathBuf::from(other)),
            other => trailing.push(other.to_string()),
        }
    }
    let program_args = if program_args.is_empty() { trailing } else { program_args };

    let Some(input) = input else { return usage() };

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
                let slots = rc::Slots::new(&analysis, &b.envs, &frames, &b.global_types());
                for body in &mut all {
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
    let ir = match build_via_mir(&graph, &analysis, &module_name, fast_math, rc_check) {
        Ok(ir) => ir,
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

    // `run` builds into a cache directory so repeated runs do not litter the
    // source tree.
    let exe = match (&output, run) {
        (Some(o), _) => o.clone(),
        (None, false) => input.with_extension(""),
        (None, true) => {
            let mut p = std::env::temp_dir().join("tsllvm-cache");
            let _ = std::fs::create_dir_all(&p);
            p.push(input.file_stem().unwrap_or_default());
            p
        }
    };
    let dir = std::env::temp_dir().join(format!("tsllvm-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let ll = dir.join("out.ll");
    if let Err(e) = std::fs::write(&ll, &ir) {
        fail(&format!("writing {}: {e}", ll.display()));
    }

    // Everything that reaches the C. These are the cache key as well as the
    // command, so a flag added here and not passed to `runtime_objects` would
    // hand back objects built for a different program.
    let mut cflags: Vec<String> = vec![
        opt.clone(),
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
    let sanitize_flags: &[&str] = &[
        "-fsanitize=address,undefined",
        "-fno-sanitize-recover=all",
        "-fno-omit-frame-pointer",
        // The bump allocator hands out slices of a `malloc`ed chunk, so the
        // sanitiser sees one live block and cannot tell one value from the
        // next inside it. Leaks it can still see, and those are what the
        // counting is for.
        "-g",
    ];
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
    let runtime = runtime_objects(&cflags);

    let mut cc = Command::new(clang());
    cc.arg(&opt).arg("-Wno-override-module");
    if sanitize {
        cc.args(sanitize_flags);
    }
    if lto {
        cc.arg("-flto");
    }
    let status = cc
        .arg(&ll)
        .args(&runtime)
        .arg("-lm")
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
        .args(if cfg!(target_os = "macos") {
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
        .args(if cfg!(target_os = "macos") {
            ["-Wl,-dead_strip", "-Wl,-dead_strip_dylibs"]
        } else {
            ["-Wl,--gc-sections", "-Wl,--as-needed"]
        })
        .arg("-o")
        .arg(&exe)
        .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(_) => fail("clang failed to link the module"),
        Err(e) => fail(&format!("could not run clang: {e}")),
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
        } else {
            flags.push("-std=c++20");
        }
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

/// Where the compiler actually is, so a toolchain upgrade invalidates the
/// cached runtime objects.
///
/// A bare name is resolved the way the shell resolves it. Hashing the name
/// alone would leave a build linking objects an older clang produced, which is
/// a miscompile rather than a stale timestamp.
fn clang_path() -> PathBuf {
    let name = clang();
    let p = PathBuf::from(&name);
    if p.components().count() > 1 {
        return p;
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .map(|d| d.join(&name))
        .find(|c| c.is_file())
        .unwrap_or(p)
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
fn runtime_objects(cflags: &[String]) -> Vec<PathBuf> {
    let sources = locate_runtime();
    let vendored = locate_vendor();
    let vendored_cxx = locate_vendor_cxx();

    // The vendored ones are compiled from the same flags with this project's
    // warnings taken back out, which is the only difference between them.
    let vendor_flags: Vec<String> =
        cflags.iter().filter(|f| !C_WARNINGS.contains(&f.as_str())).cloned().collect();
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

    // Every unit, with the flags it takes and the name its object gets.
    let mut units: Vec<Unit> = Vec::new();
    for (i, p) in sources.iter().enumerate() {
        units.push(Unit::new(p, RUNTIME_UNITS[i], cflags));
    }
    for (i, p) in vendored.iter().enumerate() {
        units.push(Unit::new(p, VENDOR_UNITS[i], &vendor_flags));
    }
    for (i, p) in vendored_cxx.iter().enumerate() {
        let name = VENDOR_CXX_UNITS[i];
        let flags = if CXX_THROWS.contains(&name) { &cxx_flags } else { &cxx_nothrow_flags };
        units.push(Unit::new(p, name, flags));
    }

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
    let vendor_dir = object_cache(&vendor_units, "v");
    let own_dir = object_cache(&own_units, "p");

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
    let cache = std::env::temp_dir().join("tsllvm-rt").join(stem);
    let archive = cache.join(RUNTIME_ARCHIVE);
    if archive.is_file() {
        return vec![archive];
    }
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
        }
    }
}

/// A set of objects, built once and kept under a key that is their contents.
///
/// The key covers the compiler, the flags, the unit names and every source and
/// header those units can see. A header changes the objects of each unit that
/// includes it and nothing here tracks which, so the whole directory is
/// hashed; a unit added to the list changes nothing under `runtime/` that the
/// content hash has already seen, which is why the names are in it too.
fn object_cache(units: &[&Unit], tag: &str) -> PathBuf {
    use std::hash::{Hash, Hasher};

    let mut h = std::collections::hash_map::DefaultHasher::new();
    let cc = clang_path();
    cc.hash(&mut h);
    if let Ok(m) = std::fs::metadata(&cc) {
        m.len().hash(&mut h);
        if let Ok(t) = m.modified() {
            t.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).ok().hash(&mut h);
        }
    }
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
        p.hash(&mut h);
        match std::fs::read(p) {
            Ok(bytes) => {
                bytes.len().hash(&mut h);
                bytes.hash(&mut h);
            }
            Err(e) => fail(&format!("reading {}: {e}", p.display())),
        }
    }
    let cache = std::env::temp_dir()
        .join("tsllvm-rt")
        .join(format!("{tag}-{:016x}", h.finish()));
    if units.iter().all(|u| cache.join(&u.obj).is_file()) {
        return cache;
    }

    let staging = cache.with_extension(format!("{}", std::process::id()));
    if let Err(e) = std::fs::create_dir_all(&staging) {
        fail(&format!("creating {}: {e}", staging.display()));
    }

    // Every unit at once, rather than one after another. These are independent
    // translation units and nothing about one is needed to compile the next,
    // so doing them in turn was one core's worth of work on a machine with
    // many. The longest is started first so the short ones fill in behind it.
    let mut order: Vec<usize> = (0..units.len()).collect();
    order.sort_by_key(|&i| {
        std::fs::metadata(&units[i].src).map(|m| std::cmp::Reverse(m.len())).ok()
    });
    let mut running: Vec<(usize, std::process::Child)> = Vec::new();
    for &i in &order {
        let u = units[i];
        match Command::new(clang())
            .args(&u.flags)
            .args(vendor_include())
            .arg("-c")
            .arg(&u.src)
            .arg("-o")
            .arg(staging.join(&u.obj))
            .spawn()
        {
            Ok(child) => running.push((i, child)),
            Err(e) => fail(&format!("could not run clang: {e}")),
        }
    }
    for (i, mut child) in running {
        match child.wait() {
            Ok(s) if s.success() => {}
            Ok(_) => fail(&format!("clang failed to compile {}", units[i].src.display())),
            Err(e) => fail(&format!("could not wait for clang: {e}")),
        }
    }
    let _ = std::fs::create_dir_all(cache.parent().unwrap_or(&cache));
    if std::fs::rename(&staging, &cache).is_err() && !cache.is_dir() {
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
const RUNTIME_UNITS: [&str; 37] = [
    "core.c", "text.c", "encoding.c", "collections.c", "bytes.c", "arraybuffer.c",
    "bigint.c", "buffer.c", "except.c", "personality.c",
    "poll.c", "pool.c", "sys.c", "os.c", "path.c", "fs.c", "addr.c", "emitter.c", "net.c", "dgram.c", "dns.c", "stream.c", "http.c",
    "url.c", "json.c", "async.c", "math.c", "date.c", "inspect.c", "buf.c", "table.c", "fds.c",
    "regex.c", "regexp.c", "readline.c", "wasm.c", "wasi.c",
];

/// The vendored ones, which are somebody else's code and are compiled without
/// this project's warning set.
///
/// `-Werror` over generated C reports things nobody here can act on, and
/// turning a single warning off for everyone to accommodate it would be worse.
/// The standard, the optimisation level and `-flto` are still the same, so the
/// object is the same kind of object every other unit produces.
const VENDOR_UNITS: [&str; 1] = ["vendor/picohttpparser/picohttpparser.c"];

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
const VENDOR_CXX_UNITS: [&str; 4] =
    ["vendor/ada/ada.cpp", "vendor/fdlibm/ieee754.cc", "dtoa.cpp", "math.cpp"];

/// The C++ units that can raise, which is the one that allocates.
///
/// `ada` builds `std::string`, so a failed allocation there throws and the
/// frames it passes have to be able to carry it. The other three are
/// arithmetic over doubles: Dragonbox and fdlibm allocate nothing, hold no
/// state and have no I/O, so `-fno-exceptions` says what is already true of
/// them rather than taking anything away.
const CXX_THROWS: &[&str] = &["vendor/ada/ada.cpp"];

fn runtime_dir() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime");
    if here.exists() { here } else { PathBuf::from("runtime") }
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

/// Where the vendored headers are, for the units that include them.
fn vendor_include() -> Vec<String> {
    let dir = runtime_dir();
    vec![
        format!("-I{}", dir.join("vendor/picohttpparser").display()),
        format!("-I{}", dir.join("vendor/ada").display()),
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
    tsllvm wasm  <file.wasm>            print a module as text and stop
    tsllvm emit  <file.ts>              print LLVM IR to stdout
    tsllvm abi-check                    check the runtime's C surface against
                                        the table the emitter declares from

    tsllvm <file.ts>                    same as `build`

    Use `--` to separate program arguments that look like flags:
        tsllvm run wc.ts -- -o file.txt

OPTIONS
    -o <path>     output path for `build`
    -O0..-O3      optimisation level passed to the backend (default -O3)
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
    --sanitize    build with the address and undefined behaviour sanitisers,
                  and stop at the first thing either of them finds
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
) -> Result<String, infer::Error> {
    let tp = std::time::Instant::now();
    let phase = std::env::var_os("TSLLVM_PHASES").is_some();
    let mut b = build::Builder::new(analysis, graph);
    b.declare_globals();
    b.declare_statics();
    let mut bodies = b.build_functions()?;
    bodies.extend(b.build_classes()?);
    bodies.extend(b.build_spawners()?);
    bodies.push(b.build_main()?);
    // Lambdas are lifted out of the expressions that made them.
    bodies.extend(std::mem::take(&mut b.extra));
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
    let slots = rc::Slots::new(analysis, &b.envs, &frames, &b.global_types());
    for body in &mut bodies {
        if let Err(problems) = verify::verify(body) {
            for p in &problems {
                eprintln!("tsllvm: malformed MIR: {p}");
            }
            std::process::exit(1);
        }
        // Before counting, so a call that turns out to be direct is one the
        // release pass sees as direct too.
        let direct = devirt::run(body);
        let r = rc::insert(body, &slots);
        // Which unwind edges earned a landing pad is only answerable once the
        // releases are placed, so it is decided here rather than in the
        // builder, and the verifier below sees the graph that gets emitted.
        rc::finish_unwind_edges(body);
        if std::env::var_os("TSLLVM_RC_STATS").is_some() {
            eprintln!(
                "rc {}: {} dup, {} drop, {} cancelled, {} devirtualised",
                body.name, r.dups, r.drops, r.cancelled, direct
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
    e.globals_of(&b.global_defs());
    let ir = e.module(&bodies, module_name);
    if phase {
        eprintln!("  emit: {} ms ({} bytes)", te.elapsed().as_millis(), ir.len());
    }
    Ok(ir)
}

fn fail(msg: &str) -> ! {
    eprintln!("tsllvm: {msg}");
    std::process::exit(1);
}
