//! The command line: four commands over the stages in `tsllvm::driver`.
//!
//! `build`, `run`, `check`, `test` and `clean` are the whole of it, the way
//! `cargo` has them. What used to sit beside them here,
//! warming the cache, printing the runtime's unit list, checking the ABI,
//! disassembling a `.wasm`, was the gate's business and is reached through
//! the library now; the cache is the build's own and needs no command.

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;

use oxc_allocator::Allocator;
use usage::{Args, Cli, Run, Subcommands};

use tsllvm::driver::{self, Lto, Options};
use tsllvm::runtime::objects::IcuSlice;
use tsllvm::testrun;
use tsllvm::toolchain::Toolchain;
use tsllvm::{cache_root, fail};

/// Compile TypeScript to a native binary
#[derive(Cli)]
#[usage(bin = "tsllvm", version, unknown_flags = "error")]
struct Tsllvm {
    #[usage(subcommand)]
    command: Command,
}

#[derive(Subcommands)]
#[usage(run)]
enum Command {
    /// Compile a program to an executable
    Build(Build),
    /// Compile a program and run it
    Run(RunProgram),
    /// Type-check a program and build nothing
    Check(Check),
    /// Compile every test found into one binary and run it, in shards
    Test(Test),
    /// Remove everything the cache holds
    Clean(Clean),
    /// Print the resolved target and package features as JSON
    Config(Configuration),
    /// Inspect or prebuild the modular runtime sysroot
    Sysroot(Sysroot),
}

/// The flags every command that compiles takes.
#[derive(Args)]
struct BuildOptions {
    /// Enable declared application features
    #[usage(long, delimiter = ',', help_heading = "Semantics")]
    features: Vec<String>,
    /// Disable the project's default features
    #[usage(long, help_heading = "Semantics")]
    no_default_features: bool,
    /// Enable every declared root package feature
    #[usage(long, help_heading = "Semantics")]
    all_features: bool,
    /// Select the backend CPU, including native for this machine
    #[usage(long, help_heading = "Optimisation")]
    target_cpu: Option<String>,
    /// Enable or disable backend instruction features, such as +avx2,-fma
    #[usage(long, delimiter = ',', allow_hyphen_values, help_heading = "Optimisation")]
    target_features: Vec<String>,
    /// Build for shipping: -O3, with the runtime inlined across the link
    ///
    /// The default is -O1 without either, which builds 7.8x faster and runs
    /// the same.
    #[usage(long, help_heading = "Optimisation")]
    release: bool,

    /// Optimisation level for the backend
    ///
    /// Wins over --release whichever side of it it is written on, so
    /// `--release -O2` means what it says.
    #[usage(
        short = 'O',
        value_name = "LEVEL",
        choices("0", "1", "2", "3", "s"),
        help_heading = "Optimisation"
    )]
    opt: Option<String>,

    /// How the runtime is linked: `off`, `thin` or `fat`
    ///
    /// `fat` is one optimiser pass over the program and the runtime as one
    /// module, and is what `--release` means. `thin` optimises each module
    /// apart and caches the result, so a second build links in a tenth of
    /// the time; it costs up to 19% more instructions on method-call-heavy
    /// code. `off` links the runtime's objects as they are, which is the
    /// default without `--release`.
    #[usage(long, value_name = "MODE", choices("off", "thin", "fat"), help_heading = "Optimisation")]
    lto: Option<Lto>,

    /// The linker, as `-fuse-ld` names it: `lld`, `gold`, `bfd`, `mold` or a path
    #[usage(long, value_name = "NAME", help_heading = "Optimisation")]
    linker: Option<String>,

    /// Link a position-independent executable under --release too
    ///
    /// A release build for Linux is not one, because loading one rewrites
    /// every pointer in its tables before `main`: 21,498 relocations and a
    /// fifth of the start-up of a package manager. This keeps the address
    /// randomisation of the program's own image instead.
    #[usage(long, help_heading = "Optimisation")]
    pie: bool,

    /// A flag for every C and C++ unit and the program's own object, after
    /// this compiler's own; may be repeated
    #[usage(long, value_name = "FLAG", var, allow_hyphen_values, help_heading = "Optimisation")]
    cflag: Vec<String>,

    /// A flag for the link line, after this compiler's own; may be repeated
    #[usage(long, value_name = "FLAG", var, allow_hyphen_values, help_heading = "Optimisation")]
    ldflag: Vec<String>,

    /// Allow reassociation and FMA contraction on f64 chains
    #[usage(long, help_heading = "Optimisation")]
    fast_math: bool,

    /// Build for another platform: a Linux triple, or a `wasm32-wasi*` one
    ///
    /// `<arch>-linux-gnu` or `<arch>-linux-musl` needs zig on the path,
    /// which carries that platform's headers and libc where clang carries
    /// neither; pin the glibc where the machine it will run on is older, as
    /// in `aarch64-linux-gnu.2.39`. `wasm32-wasip1` needs wasi-sdk, found
    /// through `WASI_SDK_PATH`, and writes a `.wasm` that runs under
    /// wasmtime, node's `node:wasi` or a browser shim; `wasm32-wasip2` and
    /// `wasm32-wasip3` write a component with sockets, which wasmtime runs;
    /// `wasm32-wasip1-threads` writes a module with a shared memory and
    /// threads, which wasmtime 37 to 46 run. Any other triple is refused by
    /// name.
    #[usage(long, value_name = "TRIPLE", help_heading = "Optimisation")]
    target: Option<String>,

    /// Keep every number an f64: no integer representation selection
    #[usage(long, help_heading = "Semantics")]
    strict_f64: bool,

    /// Type `a[i]` as `T` rather than `T | undefined`
    ///
    /// TypeScript's own default without noUncheckedIndexedAccess. An
    /// out-of-range read then traps.
    #[usage(long, help_heading = "Semantics")]
    unchecked_index: bool,

    /// Which locales `Intl` carries data for: tags, or `full`
    ///
    /// The default is the tags the program writes, which is what makes a
    /// formatting program 2 MB rather than 33. A program that reads its tag
    /// out of a request header carries them all, and says so with `full`.
    #[usage(long, value_name = "TAGS", delimiter = ',', help_heading = "Semantics")]
    icu: Vec<String>,

    /// Keep BoringSSL's module one contiguous image
    ///
    /// For a build that goes on to BoringSSL's delocate step. It costs the
    /// per-function sections that make a hashing program small, and is not
    /// a validated build on its own.
    #[usage(long, help_heading = "Semantics")]
    fips_module: bool,

    /// Trap on a reference counting mistake instead of carrying on
    #[usage(long, help_heading = "Instrumentation")]
    rc_check: bool,

    /// The address and undefined behaviour sanitisers
    ///
    /// The first thing either finds is fatal. Not with --tsan: the two
    /// shadow the same address space.
    #[usage(long, conflicts("--tsan"), help_heading = "Instrumentation")]
    sanitize: bool,

    /// The thread sanitiser
    ///
    /// What holds the claim that no counted value ever reaches two threads,
    /// which `--rc-check` cannot see.
    #[usage(long, help_heading = "Instrumentation")]
    tsan: bool,

    /// Count the runtime's allocations and print the totals on exit
    ///
    /// Off by default, so an ordinary build's allocation path is unchanged.
    #[usage(long, help_heading = "Instrumentation")]
    stats: bool,

    /// Print what representation selection decided, one line per number
    #[usage(long, help_heading = "Diagnostics")]
    show_repr: bool,
}

impl BuildOptions {
    /// The flags as `driver` takes them. What `--release` implies and what
    /// `tsllvm.toml` says are resolved there, under the program's own
    /// config, so an explicit `-O` or `--lto` wins over both.
    fn resolve(&self) -> Options {
        let icu = if self.icu.is_empty() {
            IcuSlice::Reached
        } else if self.icu.iter().any(|t| t == "full") {
            IcuSlice::Full
        } else {
            IcuSlice::Named(self.icu.clone())
        };
        Options {
            project_entry: None,
            testing: false,
            features: self.features.clone(),
            no_default_features: self.no_default_features,
            all_features: self.all_features,
            target_cpu: self.target_cpu.clone(),
            target_features: self.target_features.clone(),
            release: self.release,
            opt: self.opt.as_ref().map(|level| format!("-O{level}")),
            lto: self.lto,
            linker: self.linker.clone(),
            pie: self.pie,
            cflags: self.cflag.clone(),
            ldflags: self.ldflag.clone(),
            icu,
            fast_math: self.fast_math,
            strict_f64: self.strict_f64,
            unchecked_index: self.unchecked_index,
            show_repr: self.show_repr,
            stats: self.stats,
            rc_check: self.rc_check,
            sanitize: self.sanitize,
            tsan: self.tsan,
            fips_module: self.fips_module,
            target: self.target.as_ref().map(|t| tsllvm::target::Wasm::of(t).map_or_else(|| t.clone(), |w| w.name().to_string())),
            read_only: std::env::var_os("TSLLVM_NO_INSTALL").is_some(),
        }
    }
}

/// Compile a program to an executable
#[derive(Args)]
struct Build {
    #[usage(flatten)]
    options: BuildOptions,

    /// Where the executable goes
    ///
    /// Beside the source, without its extension, otherwise.
    #[usage(short = 'o', long, value_name = "PATH")]
    output: Option<PathBuf>,

    /// Stop at a stage and print it instead of linking
    ///
    /// `llvm-ir` is the module as the backend sees it and `mir` the
    /// mid-level representation after every pass. To stdout, or to `-o`.
    #[usage(long, value_name = "KIND", choices("llvm-ir", "mir"), help_heading = "Diagnostics")]
    emit: Option<String>,

    /// The program's entry file
    file: PathBuf,
}

impl Run for Build {
    type Output = ();
    fn run(self) {
        let opts = self.options.resolve();
        if let Some(kind) = self.emit.as_deref() {
            let allocator = Allocator::default();
            let graph = driver::load(&self.file, &allocator, &opts);
            let analysis = driver::analyze(&graph, &opts);
            let text = match kind {
                "mir" => match driver::mir_text(&graph, &analysis) {
                    Ok(text) => text,
                    Err(errors) => {
                        for e in &errors {
                            driver::report(&graph, e);
                        }
                        std::process::exit(1);
                    }
                },
                _ => driver::module(&graph, &analysis, &self.file, &opts).ir,
            };
            match &self.output {
                Some(path) => {
                    if let Err(e) = std::fs::write(path, text) {
                        fail(&format!("writing {}: {e}", path.display()));
                    }
                }
                None => print!("{text}"),
            }
            return;
        }
        let (module, tc) = driver::build_for_link(&self.file, &opts);
        let exe = driver::exe_path(&self.file, self.output.as_deref(), false, tc.wasm.is_some());
        driver::link_owned(module, &opts, &tc, &exe);
        eprintln!("wrote {}", exe.display());
    }
}

/// Compile a program and run it
///
/// Everything after the file belongs to the program, flags included, the
/// way it does under node: `tsllvm run app.ts --port 80` hands `--port 80`
/// to `app.ts`. The build's own flags go before the file. The binary is
/// kept in the cache rather than beside the source.
#[derive(Args)]
struct RunProgram {
    #[usage(flatten)]
    options: BuildOptions,

    /// The program's entry file
    #[usage(double_dash = "automatic")]
    file: PathBuf,

    /// The program's arguments
    args: Vec<String>,
}

impl Run for RunProgram {
    type Output = ();
    fn run(self) {
        let opts = self.options.resolve();
        let (module, tc) = driver::build_for_link(&self.file, &opts);
        let exe = driver::exe_path(&self.file, None, true, tc.wasm.is_some());
        driver::link_owned(module, &opts, &tc, &exe);
        driver::run(&exe, &self.args, &tc);
    }
}

/// Type-check a program and build nothing
///
/// Every pass up to the backend runs, so what this accepts is what `build`
/// would compile and what it refuses is refused by name.
#[derive(Args)]
struct Check {
    #[usage(flatten)]
    options: BuildOptions,

    /// The program's entry file
    file: PathBuf,
}

impl Run for Check {
    type Output = ();
    fn run(self) {
        let opts = self.options.resolve();
        let tc = match opts.target.as_deref() {
            Some(t) if tsllvm::target::is_wasm(t) => {
                tsllvm::toolchain::wasm_of(t);
                None
            }
            _ => Some(Toolchain::select(opts.target.clone())),
        };
        let allocator = Allocator::default();
        let graph = driver::load(&self.file, &allocator, &opts);
        let analysis = driver::analyze(&graph, &opts);
        let module = driver::module(&graph, &analysis, &self.file, &opts);
        driver::refusals(&module.rt_decl_index(), opts.target.as_deref());
        if let Some(tc) = tc.as_ref() {
            driver::verify_native(&module, &opts, tc);
        } else if !module.native_abi_probes.is_empty() && tsllvm::toolchain::wasi_sdk().is_some() {
            let tc = Toolchain::select(graph.compilation.target.triple);
            driver::verify_native(&module, &opts, &tc);
        }
        eprintln!("{}: ok", self.file.display());
    }
}

/// Compile every test found into one binary and run it, in shards
///
/// Test files are node's own pattern: `*.test.ts`, `*-test.ts`, `*_test.ts`,
/// `test-*.ts`, `test.ts`, and anything under a `test/` directory. A path
/// named outright is run whatever it is called. The `--test-*` flags are
/// node's, spelled the same, and reach every shard.
#[derive(Args)]
struct Test {
    #[usage(flatten)]
    options: BuildOptions,

    /// How many processes to divide the files between
    ///
    /// The default comes from what the last run measured: one per core
    /// while there is work to divide, and one process for a suite too small
    /// to be worth splitting.
    #[usage(long, value_name = "N", help_heading = "Running")]
    shards: Option<usize>,

    /// Re-run whenever anything the build read changes
    #[usage(short = 'w', long, help_heading = "Running")]
    watch: bool,

    /// Which reporter writes the results
    #[usage(
        long,
        value_name = "NAME",
        choices("spec", "tap", "dot", "junit"),
        help_heading = "Running"
    )]
    test_reporter: Option<String>,

    /// Run only the tests whose name matches
    #[usage(long, value_name = "PATTERN", help_heading = "Running")]
    test_name_pattern: Option<String>,

    /// Run only the tests marked `only`
    #[usage(long, help_heading = "Running")]
    test_only: bool,

    /// How many tests run at once within a shard
    #[usage(long, value_name = "N", help_heading = "Running")]
    test_concurrency: Option<u32>,

    /// Milliseconds a test may take before it fails
    #[usage(long, value_name = "MS", help_heading = "Running")]
    test_timeout: Option<u64>,

    /// Rewrite every snapshot the tests compare against
    #[usage(long, help_heading = "Running")]
    test_update_snapshots: bool,

    /// Files and directories to search; the working directory otherwise
    paths: Vec<String>,
}

impl Test {
    /// The flags each shard is handed, spelled the way node's own runner
    /// reads them, which is the `=` form and nothing else.
    fn forwarded(&self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(r) = &self.test_reporter {
            out.push(format!("--test-reporter={r}"));
        }
        if let Some(p) = &self.test_name_pattern {
            out.push(format!("--test-name-pattern={p}"));
        }
        if self.test_only {
            out.push("--test-only".to_string());
        }
        if let Some(n) = self.test_concurrency {
            out.push(format!("--test-concurrency={n}"));
        }
        if let Some(ms) = self.test_timeout {
            out.push(format!("--test-timeout={ms}"));
        }
        if self.test_update_snapshots {
            out.push("--test-update-snapshots".to_string());
        }
        out
    }

    /// This command line without `--watch`, which is what a watch pass runs.
    fn rerun_args(&self) -> Vec<String> {
        let mut out = self.forwarded();
        if let Some(n) = self.shards {
            out.push(format!("--shards={n}"));
        }
        let o = &self.options;
        if o.all_features { out.push("--all-features".into()); }
        if let Some(cpu) = &o.target_cpu { out.push(format!("--target-cpu={cpu}")); }
        if !o.target_features.is_empty() { out.push(format!("--target-features={}", o.target_features.join(","))); }
        if o.no_default_features { out.push("--no-default-features".into()); }
        let mut features = o.features.clone();
        features.sort();
        features.dedup();
        if !features.is_empty() { out.push(format!("--features={}", features.join(","))); }
        for (on, flag) in [
            (o.release, "--release"),
            (o.fast_math, "--fast-math"),
            (o.strict_f64, "--strict-f64"),
            (o.unchecked_index, "--unchecked-index"),
            (o.fips_module, "--fips-module"),
            (o.pie, "--pie"),
            (o.rc_check, "--rc-check"),
            (o.sanitize, "--sanitize"),
            (o.tsan, "--tsan"),
            (o.stats, "--stats"),
            (o.show_repr, "--show-repr"),
        ] {
            if on {
                out.push(flag.to_string());
            }
        }
        if let Some(level) = &o.opt {
            out.push(format!("-O{level}"));
        }
        if let Some(mode) = o.lto {
            out.push(format!("--lto={}", match mode { Lto::Off => "off", Lto::Thin => "thin", Lto::Fat => "fat" }));
        }
        if let Some(ld) = &o.linker {
            out.push(format!("--linker={ld}"));
        }
        for f in &o.cflag {
            out.push(format!("--cflag={f}"));
        }
        for f in &o.ldflag {
            out.push(format!("--ldflag={f}"));
        }
        if let Some(t) = &o.target {
            out.push(format!("--target={t}"));
        }
        if !o.icu.is_empty() {
            out.push(format!("--icu={}", o.icu.join(",")));
        }
        out
    }
}

impl Run for Test {
    type Output = ();
    fn run(self) {
        // Re-running on a change is this binary run again, so it is handled
        // before anything is loaded: what a pass does is exactly what one
        // `tsllvm test` does.
        if self.watch {
            testrun::watch(&self.paths, &self.rerun_args());
        }
        let files = match testrun::discover(&self.paths) {
            Ok(f) => f,
            Err(e) => fail(&e),
        };
        if files.is_empty() {
            fail("no test files found");
        }
        // Named for the file list rather than for this process, because the
        // generated entry is part of the graph the cache key is taken over: a
        // directory that moved every run made every run a miss.
        let root = cache_root().join("test");
        let entry = match testrun::generate(&files, &root.join(testrun::entry_dir(&files))) {
            Ok(e) => e,
            Err(e) => fail(&e),
        };
        let mut opts = self.options.resolve();
        opts.project_entry = files.first().cloned();
        opts.testing = true;
        let (module, tc, exe, plan) = {
            let allocator = Allocator::default();
            let graph = driver::load(&entry, &allocator, &opts);
            let tc = Toolchain::select(graph.compilation.target.triple.clone());

            // A build of this exact graph may already be on disk. The key is
            // every source the loader reached plus the compiler's own runtime
            // stamp, so a change under any of them moves it and nothing else
            // does; the load that computed it is a few milliseconds, which is
            // what makes a watch loop cost the tests and not the compile.
            let _ = std::fs::create_dir_all(&root);
            let stamp = testrun::graph_stamp(&graph);
            let exe = testrun::cached(&stamp, &root, &graph.compilation.cache_identity(&opts, &graph.config.build));
            let shards = self.shards.unwrap_or_else(|| {
                let costs = testrun::read_timings(&testrun::timings_path(&exe), &files);
                let measured: f64 = costs.iter().filter(|c| **c >= 0.0).sum();
                testrun::default_shards(files.len(), measured)
            });
            let plan = testrun::Plan {
                files,
                exe: exe.clone(),
                shards,
                reporter: self.test_reporter.clone().unwrap_or_else(|| "spec".to_string()),
                args: self.forwarded(),
            };
            testrun::write_deps(&exe, &stamp);
            if exe.is_file() {
                std::process::exit(testrun::run(&plan));
            }

            let analysis = driver::analyze(&graph, &opts);
            let module = driver::module_for_link(&graph, &analysis, &entry, &opts, &tc);
            (module, tc, exe, plan)
        };
        // The binary is shared by every `tsllvm test` over the same files,
        // and one of those decides whether to build by whether the file
        // exists. Linked straight to its name, the file existed while the
        // linker was still writing it, and a second invocation started at
        // that moment ran it: `Text file busy` on a good day. So it is
        // linked beside its name and renamed into place whole.
        let staged = exe.with_extension(format!("{}.part", std::process::id()));
        driver::link_owned(module, &opts, &tc, &staged);
        // Another invocation may have won the race, and its binary is as
        // good as this one: the key is the sources.
        if std::fs::rename(&staged, &exe).is_err() && !exe.is_file() {
            fail(&format!("could not move the test binary into {}", exe.display()));
        }
        let _ = std::fs::remove_file(&staged);
        std::process::exit(testrun::run(&plan));
    }
}

/// Remove everything the cache holds
///
/// The runtime's compiled objects and archives, the unpacked runtime, the
/// program objects, the thin LTO cache, and the binaries `run` and `test`
/// kept. Every build after it starts cold: about fifteen seconds to compile
/// the runtime once, and nothing else is lost.
#[derive(Args)]
struct Clean {
    /// Say what would go, and remove nothing
    #[usage(short = 'n', long)]
    dry_run: bool,
}

impl Run for Clean {
    type Output = ();
    fn run(self) {
        let held = tsllvm::cache::contents();
        let total: u64 = held.iter().map(|(_, _, b)| *b).sum();
        for (kind, entries, bytes) in &held {
            println!("{kind:>10}  {entries:>6} entries  {:>9}", human(*bytes));
        }
        if self.dry_run {
            println!("{} would be removed from {}", human(total), cache_root().display());
            return;
        }
        tsllvm::cache::clean();
        println!("{} removed from {}", human(total), cache_root().display());
    }
}

fn human(bytes: u64) -> String {
    let b = bytes as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else if b >= 1e3 {
        format!("{:.1} kB", b / 1e3)
    } else {
        format!("{bytes} B")
    }
}

/// Whether the first word is one the parser answers on its own: a command,
/// a request for help or the version, or usage's own endpoints.
fn is_command(word: &OsStr) -> bool {
    let Some(w) = word.to_str() else { return false };
    matches!(w, "build" | "run" | "check" | "test" | "clean" | "config" | "sysroot" | "help" | "-h" | "--help" | "-V" | "--version")
        || w.starts_with("__usage_")
}

fn main() {
    let argv: Vec<OsString> = std::env::args_os().collect();
    // `tsllvm <file>` is `tsllvm build <file>`, and so is `tsllvm --release
    // <file>`: a first word that is not a command is `build`'s, wherever
    // the flags sit around it. The rewritten line goes through the same
    // parser with the same answers, rendered here because a parse that was
    // handed its words cannot end the process itself.
    let cli = match argv.get(1) {
        Some(first) if !is_command(first) => {
            // A bare word that names no file is a command this compiler does
            // not have, and is told so rather than "no such file".
            let looks_like_a_file = first.to_str().is_none_or(|w| w.starts_with('-') || w.contains('.'));
            if !looks_like_a_file && !std::path::Path::new(first).exists() {
                eprintln!(
                    "error: unrecognized command '{}'\n\nUsage: tsllvm <SUBCOMMAND>\n\nFor more information, try '--help'.",
                    first.to_string_lossy()
                );
                std::process::exit(2);
            }
            let mut words: Vec<&OsStr> = argv.iter().map(OsString::as_os_str).collect();
            words.insert(1, OsStr::new("build"));
            match Tsllvm::parse_from_argv(&words) {
                Ok(cli) => cli,
                Err(usage::Error::Help { cmd, long }) => {
                    print!("{}", Tsllvm::render_help(cmd, long).unwrap_or_default());
                    std::process::exit(0);
                }
                Err(usage::Error::Version { .. }) => {
                    println!("tsllvm {}", env!("CARGO_PKG_VERSION"));
                    std::process::exit(0);
                }
                Err(e) => {
                    eprint!("{}", Tsllvm::render_failure(&words[1..], &e));
                    std::process::exit(2);
                }
            }
        }
        Some(_) => Tsllvm::parse(),
        // With nothing at all, the help page and status 0, which is what
        // every tool this one is shaped like does.
        None => {
            print!("{}", Tsllvm::render_help(Tsllvm::command(), false).unwrap_or_default());
            return;
        }
    };
    cli.command.run();
}

#[derive(Args)]
struct Configuration {
    #[usage(flatten)]
    options: BuildOptions,
    file: PathBuf,
}

impl Run for Configuration {
    type Output = ();
    fn run(self) {
        let opts = self.options.resolve();
        let allocator = Allocator::default();
        let graph = driver::load(&self.file, &allocator, &opts);
        let build = &graph.compilation;
        let cpu = build.cpu.info().unwrap_or_else(|e| fail(&e));
        let packages: Vec<_> = build.features.packages.iter().map(|(root, package)| serde_json::json!({
            "path": root, "features": package.enabled, "dependencies": package.edges
        })).collect();
        let native: Vec<_> = graph.native_groups.iter().map(|g| serde_json::json!({
            "package": g.package_name,
            "name": g.name,
            "links": g.links,
            "root": g.package_root,
            "sources": g.sources,
            "bindings": g.bindings,
            "cStd": g.c_std,
            "cxxStd": g.cxx_std,
            "unwind": g.unwind,
            "lto": g.lto,
            "libs": g.libs,
            "frameworks": g.frameworks,
            "capabilities": g.capabilities,
            "abiHeaders": g.abi_headers,
            "browserHosts": g.browser_hosts.iter().map(|b| serde_json::json!({
                "file": b.file,
                "wasmModules": b.wasm_modules,
                "headed": b.headed
            })).collect::<Vec<_>>()
        })).collect();
        let value = serde_json::json!({
            "target": { "arch": build.target.arch, "os": build.target.os, "environment": build.target.environment,
                "abi": build.target.abi, "vendor": build.target.vendor, "pointerWidth": build.target.layout.ptr_bytes * 8,
                "threads": build.target.threads, "cpu": cpu.cpu, "features": cpu.enabled },
            "debug": build.debug, "packages": packages, "native": native
        });
        println!("{}", serde_json::to_string_pretty(&value).unwrap());
    }
}


/// Inspect or prebuild the modular runtime sysroot
#[derive(Args)]
struct Sysroot {
    /// Prebuild modular runtime archives instead of printing status
    #[usage(long)]
    build: bool,
    /// Target triple to prebuild (defaults to host)
    #[usage(long, value_name = "TRIPLE")]
    target: Option<String>,
    /// Prebuild only the release (-O3 --lto fat) profile
    #[usage(long)]
    release: bool,
    /// Optimisation level for prebuilt archives
    #[usage(short = 'O', value_name = "LEVEL", choices("0", "1", "2", "3", "s"))]
    opt: Option<String>,
    /// LTO mode for prebuilt archives (`off`, `thin` or `fat`)
    #[usage(long, value_name = "MODE", choices("off", "thin", "fat"))]
    lto: Option<Lto>,
    /// Prebuild with `--rc-check` instrumentation enabled
    #[usage(long)]
    rc_check: bool,
    /// Include 2D canvas support in the `gfx` component
    #[usage(long)]
    canvas: bool,
    /// Comma-separated component subset (`core,net,tls,sqlite,icu,wasm,gfx,media`)
    #[usage(long, value_name = "LIST", delimiter = ',')]
    components: Vec<String>,
    /// Additional sysroot directory to publish prebuilt archives into
    #[usage(long, value_name = "DIR")]
    out: Option<PathBuf>,
}

impl Run for Sysroot {
    type Output = ();
    fn run(self) {
        if !self.build {
            tsllvm::runtime::sysroot::print_status();
            return;
        }
        let mut comps = Vec::with_capacity(self.components.len());
        for raw in &self.components {
            match tsllvm::runtime::units::Component::parse(raw) {
                Some(c) => comps.push(c),
                None => fail(&format!(
                    "unknown runtime component `{raw}`; expected one of: core, net, tls, sqlite, icu, wasm, gfx, media"
                )),
            }
        }
        let target = self.target.as_ref().map(|t| {
            tsllvm::target::Wasm::of(t)
                .map_or_else(|| t.clone(), |w| w.name().to_string())
        });
        driver::build_sysroot(
            target,
            self.opt.map(|l| format!("-O{l}")),
            self.lto,
            self.release,
            self.rc_check,
            self.canvas,
            &comps,
            self.out.as_deref(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(words: &[&str]) -> Tsllvm {
        let owned: Vec<OsString> = words.iter().map(OsString::from).collect();
        let refs: Vec<&OsStr> = owned.iter().map(OsString::as_os_str).collect();
        match Tsllvm::parse_from(&refs) {
            Ok(cli) => cli,
            Err(e) => panic!("{words:?}: {e:?}"),
        }
    }

    #[test]
    fn the_level_and_the_link_are_what_was_written() {
        let Command::Build(b) = parse(&["build", "--release", "a.ts"]).command else { panic!() };
        let o = b.options.resolve();
        assert!(o.release && o.opt.is_none() && o.lto.is_none() && !o.pie);
        let Command::Build(b) = parse(&["build", "--release", "--pie", "a.ts"]).command else { panic!() };
        assert!(b.options.resolve().pie);
        let Command::Build(b) =
            parse(&["build", "-O2", "--release", "--lto", "thin", "--linker=mold", "a.ts"]).command
        else {
            panic!()
        };
        let o = b.options.resolve();
        assert_eq!(o.opt.as_deref(), Some("-O2"));
        assert_eq!(o.lto, Some(Lto::Thin));
        assert_eq!(o.linker.as_deref(), Some("mold"));
        let Command::Build(b) = parse(&["build", "-Os", "--cflag=-march=native", "--cflag", "-g", "a.ts"]).command
        else {
            panic!()
        };
        let o = b.options.resolve();
        assert_eq!(o.opt.as_deref(), Some("-Os"));
        assert_eq!(o.cflags, ["-march=native", "-g"]);
    }

    #[test]
    fn everything_after_the_file_belongs_to_the_program() {
        let Command::Run(r) = parse(&["run", "--stats", "app.ts", "--stats", "-o", "x"]).command
        else {
            panic!()
        };
        assert!(r.options.stats);
        assert_eq!(r.args, ["--stats", "-o", "x"]);
    }

    #[test]
    fn icu_is_a_list_or_the_world() {
        let Command::Build(b) = parse(&["build", "--icu", "en,de", "a.ts"]).command else { panic!() };
        assert!(matches!(b.options.resolve().icu, IcuSlice::Named(t) if t == ["en", "de"]));
        let Command::Build(b) = parse(&["build", "--icu=full", "a.ts"]).command else { panic!() };
        assert!(matches!(b.options.resolve().icu, IcuSlice::Full));
    }

    #[test]
    fn the_shards_are_handed_nodes_spelling() {
        let Command::Test(t) =
            parse(&["test", "--test-reporter", "tap", "--test-timeout=200", "--shards", "3", "x"]).command
        else {
            panic!()
        };
        assert_eq!(t.forwarded(), ["--test-reporter=tap", "--test-timeout=200"]);
        assert_eq!(t.shards, Some(3));
        assert_eq!(t.paths, ["x"]);
    }

    #[test]
    fn watched_tests_preserve_configuration_flags() {
        let Command::Test(test) = parse(&["test", "--all-features", "--no-default-features", "--features=physics,acme-renderer/high", "--target-cpu=x86-64-v3", "--target-features=+avx2,-fma,+fma", "main.ts"]).command else { panic!() };
        let mut words = vec!["test".to_string()];
        words.extend(test.rerun_args());
        words.extend(test.paths.iter().cloned());
        let refs: Vec<_> = words.iter().map(String::as_str).collect();
        let Command::Test(rerun) = parse(&refs).command else { panic!() };
        assert!(rerun.options.all_features && rerun.options.no_default_features);
        assert_eq!(rerun.options.features, ["acme-renderer/high", "physics"]);
        assert_eq!(rerun.options.target_cpu.as_deref(), Some("x86-64-v3"));
        assert_eq!(rerun.options.target_features, ["+avx2", "-fma", "+fma"]);
    }

    #[test]
    fn the_spec_is_coherent() {
        let _ = Tsllvm::to_kdl();
    }
}
