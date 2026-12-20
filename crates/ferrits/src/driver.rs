//! The build pipeline, in the order a build goes through it: load, check,
//! build the module, link it, run it.
//!
//! A command is a composition of these and nothing more. `check` stops after
//! the module, `emit` prints it, `build` links it and `run` runs what was
//! linked; `test` is `build` pointed at a generated entry with the run at the
//! end replaced. The flags a build takes are `Options`, resolved once from the
//! command line, so nothing below reads `--release` for itself.

use std::path::{Path, PathBuf};
use std::process::Command;

use oxc_allocator::Allocator;

use crate::cache::{cache_root, drop_scratch, scratch_dir, sweep_paced};
use crate::runtime::objects::{
    base_cflags, icu_data_object, program_objects, program_objects_llvm, runtime_objects_for,
    shard_count, shard_count_llvm, PrebuiltRuntime,
};
use crate::runtime::units::Component;
use crate::toolchain::Toolchain;
use crate::{build, coro, devirt, emit, fail, icu, infer, loader, mir, shard, verify, wasm};
use crate::mir::Callee;
use rustc_hash::FxHashSet as HashSet;

pub use ferrits_support::options::{Lto, Options};

/// An object file emitted directly via `LLVMBuilderRef` and deleted on drop.
pub struct DirectObject(pub PathBuf);

impl Drop for DirectObject {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// The module the emitter wrote for a program, and what the link needs to
/// know about the program beyond it.
pub struct Module {
    pub cpu: crate::cpu::Config,
    pub ir: String,
    /// When the direct `LLVMBuilderRef` emitter compiled the module straight
    /// from MIR (single or multi-CGU) without generating textual `.ll`, this
    /// holds the emitted `.o` / `.bc` objects.
    pub direct_objects: Vec<DirectObject>,
    /// Runtime functions (`ts_*`) and element-ops globals (`ts_elem_*`)
    /// referenced by this module, populated by both `emit.rs` and `emit_ir.rs`.
    pub rt_symbols: Vec<String>,
    /// What `ferrits.toml`'s `[build]` said, for `link` to resolve the
    /// command line against.
    pub config: crate::config::Build,
    /// The ICU items the program's `Intl` calls reach.
    pub icu: icu::Needs,
    /// The linker flags for every Node-API addon the program imports.
    pub napi: Vec<String>,
    /// Active reached `[native]` groups, in consumer-before-provider link order.
    pub native_groups: Vec<ferrits_support::native_config::ResolvedNativeGroup>,
    /// Compile-time C↔TS ABI verification probes indexed into `native_groups`.
    pub native_abi_probes: Vec<(usize, Vec<crate::runtime::native::AbiProbeFn>)>,
    /// Browser host JS plugins `(package_root, spec)` from active native groups.
    pub browser_hosts: Vec<(PathBuf, ferrits_support::native_config::BrowserHostSpec)>,
}

impl Module {
    /// Synthesises a compact LLVM declaration index (`declare void @<sym>()\n`)
    /// for every runtime symbol referenced by this module. Works identically
    /// for both textual IR (`emit.rs`) and direct `LLVMBuilderRef` (`emit_ir.rs`)
    /// without scanning megabytes of emitted IR.
    pub fn rt_decl_index(&self) -> String {
        use std::fmt::Write as _;
        let mut out = String::with_capacity(self.rt_symbols.len() * 32);
        for sym in &self.rt_symbols {
            let _ = writeln!(out, "declare void @{sym}()");
        }
        out
    }
}

/// Loads the program's whole graph, reporting every error and stopping on
/// the first file that does not load.
pub fn load<'a>(input: &Path, allocator: &'a Allocator, opts: &Options) -> loader::Graph<'a> {
    let (graph, load_errors) = loader::load(input, allocator, opts);
    if std::env::var_os("FERRITS_PHASES").is_some() {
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
    if !load_errors.is_empty() {
        for e in &load_errors {
            report(&graph, e);
        }
        std::process::exit(1);
    }
    graph
}

/// An error, at the line and column of the source it names.
pub use crate::infer::report;

/// Type checks the graph and lays out every type in it, or reports every
/// error and stops.
pub fn analyze(graph: &loader::Graph<'_>, opts: &Options) -> infer::Analysis {
    let t = std::time::Instant::now();
    let mut analysis = match infer::analyze(
        graph,
        infer::Options {
            strict_f64: opts.strict_f64,
            // The flag, or a `tsconfig.json` that does not ask for
            // `noUncheckedIndexedAccess`, which is `tsc`'s own default.
            unchecked_index: opts.unchecked_index || graph.no_unchecked_indexed_access == Some(false),
            target: graph.compilation.target.layout,
        },
    ) {
        Ok(a) => a,
        Err(errs) => {
            for e in &errs {
                report(graph, e);
            }
            std::process::exit(1);
        }
    };
    infer::Infer::finish_layouts(&mut analysis);
    // Which pass a compilation is spending its time in. `FERRITS_RC_STATS`
    // already reports what the counting did; this is the same shape of answer
    // for how long each half took, and it is what settled that the type
    // checker was not the cost.
    if std::env::var_os("FERRITS_PHASES").is_some() {
        eprintln!("infer: {} ms", t.elapsed().as_millis());
    }
    if opts.show_repr {
        dump_repr(&analysis, graph);
    }
    analysis
}

/// The mid-level representation, after the passes that shape it and before
/// the emitter, as text.
pub fn mir_text(graph: &loader::Graph<'_>, analysis: &infer::Analysis) -> Result<String, Vec<infer::Error>> {
    use std::fmt::Write as _;
    let mut b = build::Builder::new(analysis, graph);
    b.declare_globals();
    b.declare_statics();
    let mut all = b.build_all()?;
    let global_types = b.global_types();
    let global_type_map: rustc_hash::FxHashMap<String, crate::ty::Ty> =
        global_types.iter().cloned().collect();
    {
        let devirt_ctx = devirt::DevirtCtx {
            analysis,
            witnesses: &b.witnesses,
            envs: &b.envs,
            fn_thunks: &b.fn_thunks,
            global_types: &global_type_map,
        };
        devirt::run_whole_program(&mut all, &devirt_ctx, false);
    }
    let targets = devirt::targets(&all);
    for body in &mut all {
        devirt::run(body, &targets);
    }
    crate::generators::run(&mut all);
    let mutable_fields = crate::facts::mutable_fields(analysis, &all);
    crate::forward::run(&mut all);
    crate::fold::globals(&mut all, &mut b.strings, analysis.target.ptr_bytes);
    ferrits_core::specialize::run(
        &mut all,
        &mut b.envs,
        &mut b.fn_meta,
        &mut b.strings,
        analysis.target.ptr_bytes,
    );
    devirt::collapse_mir_adapters(&mut all, &b.envs, analysis.target);
    {
        let devirt_ctx = devirt::DevirtCtx {
            analysis,
            witnesses: &b.witnesses,
            envs: &b.envs,
            fn_thunks: &b.fn_thunks,
            global_types: &global_type_map,
        };
        devirt::run_whole_program(&mut all, &devirt_ctx, true);
    }
    crate::inline::run(&mut all, analysis);
    devirt::collapse_mir_adapters(&mut all, &b.envs, analysis.target);
    devirt::devirt_bound_bodies(&mut all, &b.witnesses);
    for body in &mut all {
        devirt::run_local(body);
    }
    for body in &mut all { crate::fold::run(body, &mut b.strings, analysis.target.ptr_bytes); }
    crate::fold::globals(&mut all, &mut b.strings, analysis.target.ptr_bytes);
    crate::integer::run(&mut all, &b.strings);
    for body in &mut all { crate::fold::run(body, &mut b.strings, analysis.target.ptr_bytes); }
    crate::own::storage::run(&mut all, analysis, &mut b.witnesses, &mut b.recasts);
    let mut frames = std::mem::take(&mut b.frames);
    for body in &mut all {
        coro::split(body, &mut frames);
        crate::mir::clear_unreachable(body);
        crate::own::unwind::split_shared_pads(body);
    }
    if analysis.arrays_widened.load(std::sync::atomic::Ordering::Relaxed) {
        all.iter_mut().for_each(crate::mir::ask_widened_arrays);
    }
    if !b.adapted_array_targets.is_empty() {
        for body in &mut all {
            crate::mir::ask_adapted_arrays(body, &b.adapted_array_targets);
        }
    }
    let mut program = crate::own::count::Program::new(analysis, &b.envs, &frames, &b.global_types(), &all, &b.witnesses, mutable_fields);
    program.infer_answers(&all, &crate::own::count::indirect_entries(analysis, &all, &b.witnesses));
    let unwinding = may_unwind(analysis, &all);
    let unwinds = |c: &Callee| unwinding.may_unwind(c);
    let allow_view_hoist = !crate::facts::program_can_grow_shared(&all);
    let mut broke_trust = false;
    for body in &mut all {
        crate::facts::hoist_stable_loads(body, &program.facts);
        crate::facts::apply_frozen_facts(body, &program.facts);
        crate::own::unwind::prune_non_unwinding(body, &unwinds);
        broke_trust |= crate::own::count::count(body, &program).broke_trust;
        crate::own::unwind::finish_unwind_edges(body);
        crate::own::unwind::pin_handler_doubles(body, &unwinds);
        crate::facts::hoist_view_headers(body, &program.effects, allow_view_hoist);
    }
    if broke_trust {
        crate::own::frames::unseal(&mut all);
    }
    let guards: Vec<_> = all.iter_mut().filter_map(coro::guard).collect();
    all.extend(guards);
    let mut out = String::new();
    for (i, s) in b.strings.iter().enumerate() {
        let _ = writeln!(out, "str#{i} = {s:?}");
    }
    for body in &all {
        let _ = writeln!(out, "{body}");
    }
    Ok(out)
}

/// Which calls can unwind, for the passes that take an edge away from one
/// that cannot. Every name the MIR does not define counts as unwinding: a
/// wasm export and a Node-API function are two, and each traps by throwing.
struct Unwinding {
    bodies: HashSet<String>,
    unwinding: HashSet<String>,
}

impl Unwinding {
    fn may_unwind(&self, c: &Callee) -> bool {
        match c {
            Callee::Static(n) | Callee::Lambda { func: n, .. } => {
                let n = n.trim_start_matches('@');
                !self.bodies.contains(n) || self.unwinding.contains(n)
            }
            Callee::Runtime(n) => crate::rt::find(n).is_none_or(|r| r.unwinds()),
            Callee::Native(sig) => sig.unwinds(),
            Callee::Intrinsic(..) | Callee::Foreign { .. } => false,
            Callee::Virtual { .. } | Callee::Closure(_) | Callee::Bound { .. } => true,
        }
    }
}

fn may_unwind(analysis: &infer::Analysis, bodies: &[mir::Body]) -> Unwinding {
    let names: HashSet<String> = bodies.iter().map(|b| b.name.trim_start_matches('@').to_string()).collect();
    let mut outside = HashSet::default();
    for body in bodies {
        for block in &body.blocks {
            let calls = block.stmts.iter().filter_map(|s| match &s.kind {
                mir::StmtKind::Assign(_, mir::RValue::Call { func, .. }) | mir::StmtKind::Eval(mir::RValue::Call { func, .. }) => Some(func),
                _ => None,
            });
            let term = match &block.term {
                mir::Term::Call { func, .. } => Some(func),
                _ => None,
            };
            for c in calls.chain(term) {
                if let Callee::Static(n) | Callee::Lambda { func: n, .. } = c
                    && !names.contains(n.trim_start_matches('@'))
                {
                    outside.insert(n.trim_start_matches('@').to_string());
                }
            }
        }
    }
    let virt = |class: &str, slot: u32| -> Vec<String> {
        let Some(ci) = analysis.classes.get(class) else { return Vec::new() };
        let Some(m) = slot.checked_sub(2).and_then(|i| ci.vslots.get(i as usize)) else { return Vec::new() };
        crate::infer::Infer::method_impls(analysis, class, m)
    };
    let unwinding = mir::unwinding_bodies(bodies, &outside, &virt);
    Unwinding { bodies: names, unwinding }
}

/// The whole module for a checked graph, or every refusal that stopped it.
pub fn module(
    graph: &loader::Graph<'_>,
    analysis: &infer::Analysis,
    input: &Path,
    opts: &Options,
) -> Module {
    module_impl(graph, analysis, input, opts, None)
}

fn resolve_direct_llvm_opts(
    graph: &loader::Graph<'_>,
    opts: &Options,
    tc: &Toolchain,
) -> Option<llvm_backend::CodegenOpts> {
    let build = &graph.config.build;
    let opt = opts
        .opt
        .clone()
        .or_else(|| build.opt.clone())
        .unwrap_or_else(|| if opts.release { "-O3" } else { "-O1" }.to_string());
    let lto = opts.lto.or(build.lto).unwrap_or(if opts.release { Lto::Fat } else { Lto::Off });
    let cflags_user = &graph.compilation.cpu.flags;
    let debug_symbols = cflags_user
        .iter()
        .rev()
        .find_map(|flag| match flag.as_str() {
            "-g0" | "-ggdb0" => Some(false),
            "-g" | "-g1" | "-g2" | "-g3" | "-ggdb" | "-ggdb1" | "-ggdb2" | "-ggdb3"
            | "-gline-tables-only" | "-gline-directives-only" => Some(true),
            _ => None,
        })
        .unwrap_or(false);
    let sanitize = opts.sanitize || opts.tsan;
    if !graph.native_groups.is_empty()
        && lto != Lto::Off
        && crate::runtime::native::has_bitcode_version_mismatch(tc)
    {
        return None;
    }
    direct_llvm_opts(&opt, lto, sanitize, debug_symbols, cflags_user, tc)
}

/// Like [`module`], allowing eligible programs to bypass textual `.ll`
/// emission and compile straight from MIR via `LLVMBuilderRef` (`emit_ir`).
pub fn module_for_link(
    graph: &loader::Graph<'_>,
    analysis: &infer::Analysis,
    input: &Path,
    opts: &Options,
    tc: &Toolchain,
) -> Module {
    let cg = resolve_direct_llvm_opts(graph, opts, tc);
    module_impl(graph, analysis, input, opts, cg.as_ref())
}

/// Builds a linkable `(Module, Toolchain)` while dropping the AST early.
///
/// Loads, checks, lowers initial MIR, drops the parser allocator and AST graph
/// early, and then runs optimisation, reference counting, cycle analysis, and
/// LLVM IR emission before returning `(Module, Toolchain)`.
pub fn build_for_link(input: &Path, opts: &Options) -> (Module, Toolchain) {
    let allocator = Allocator::default();
    let graph = load(input, &allocator, opts);
    let tc = Toolchain::select(graph.compilation.target.triple.clone());
    let mut analysis = analyze(&graph, opts);
    let direct_cg = resolve_direct_llvm_opts(&graph, opts, &tc);
    let t1 = std::time::Instant::now();
    let phase = std::env::var_os("FERRITS_PHASES").is_some();
    let artifacts = match build_mir_initial(&graph, &analysis, phase) {
        Ok(a) => a,
        Err(unreported) => {
            for e in &unreported {
                report(&graph, e);
            }
            std::process::exit(1);
        }
    };
    let module_name = input.file_name().unwrap().to_string_lossy().to_string();
    let module = if analysis.wasm.is_empty() {
        // Free the parser arena, ASTs, source buffers, oxc semantic tables,
        // and frontend-only Analysis maps BEFORE storage, inlining, RC,
        // compaction, cycle analysis, and IR emission allocate.
        drop(graph);
        drop(allocator);
        analysis.release_frontend_tables();
        llvm_backend::elf_link::trim_heap();
        match finish_mir_and_emit(&analysis, artifacts, &module_name, opts, direct_cg.as_ref()) {
            Ok(m) => m,
            Err(unreported) => {
                for e in &unreported {
                    eprintln!("ferrits: {}", e.msg);
                }
                std::process::exit(1);
            }
        }
    } else {
        let res = finish_mir_and_emit(&analysis, artifacts, &module_name, opts, direct_cg.as_ref());
        match res {
            Ok(m) => {
                drop(graph);
                drop(allocator);
                m
            }
            Err(unreported) => {
                for e in &unreported {
                    report(&graph, e);
                }
                std::process::exit(1);
            }
        }
    };
    if phase {
        eprintln!("total mir and ir: {} ms", t1.elapsed().as_millis());
    }
    drop(analysis);
    llvm_backend::elf_link::trim_heap();
    (module, tc)
}

/// Loads, checks, lowers initial MIR, drops the parser allocator and AST graph
/// early, and finishes MIR/IR emission for `ferrits check`.
pub fn check_owned(input: &Path, opts: &Options) -> (Module, Option<String>) {
    let allocator = Allocator::default();
    let graph = load(input, &allocator, opts);
    let target_triple = graph.compilation.target.triple.clone();
    let mut analysis = analyze(&graph, opts);
    let t1 = std::time::Instant::now();
    let phase = std::env::var_os("FERRITS_PHASES").is_some();
    let artifacts = match build_mir_initial(&graph, &analysis, phase) {
        Ok(a) => a,
        Err(unreported) => {
            for e in &unreported {
                report(&graph, e);
            }
            std::process::exit(1);
        }
    };
    let module_name = input.file_name().unwrap().to_string_lossy().to_string();
    let module = if analysis.wasm.is_empty() {
        // Free the parser arena, ASTs, source buffers, oxc semantic tables,
        // and frontend-only Analysis maps BEFORE storage, inlining, RC,
        // compaction, cycle analysis, and IR emission allocate.
        drop(graph);
        drop(allocator);
        analysis.release_frontend_tables();
        llvm_backend::elf_link::trim_heap();
        match finish_mir_and_emit(&analysis, artifacts, &module_name, opts, None) {
            Ok(m) => m,
            Err(unreported) => {
                for e in &unreported {
                    eprintln!("ferrits: {}", e.msg);
                }
                std::process::exit(1);
            }
        }
    } else {
        let res = finish_mir_and_emit(&analysis, artifacts, &module_name, opts, None);
        match res {
            Ok(m) => {
                drop(graph);
                drop(allocator);
                m
            }
            Err(unreported) => {
                for e in &unreported {
                    report(&graph, e);
                }
                std::process::exit(1);
            }
        }
    };
    if phase {
        eprintln!("total mir and ir: {} ms", t1.elapsed().as_millis());
    }
    drop(analysis);
    llvm_backend::elf_link::trim_heap();
    (module, target_triple)
}

fn module_impl(
    graph: &loader::Graph<'_>,
    analysis: &infer::Analysis,
    input: &Path,
    opts: &Options,
    direct_cg: Option<&llvm_backend::CodegenOpts>,
) -> Module {
    let module_name = input.file_name().unwrap().to_string_lossy().to_string();
    let t1 = std::time::Instant::now();
    let phase = std::env::var_os("FERRITS_PHASES").is_some();
    let artifacts = match build_mir_initial(graph, analysis, phase) {
        Ok(a) => a,
        Err(unreported) => {
            for e in &unreported {
                report(graph, e);
            }
            std::process::exit(1);
        }
    };
    let module = match finish_mir_and_emit(analysis, artifacts, &module_name, opts, direct_cg) {
        Ok(res) => res,
        Err(unreported) => {
            for e in &unreported {
                report(graph, e);
            }
            std::process::exit(1);
        }
    };
    if phase {
        eprintln!("total mir and ir: {} ms", t1.elapsed().as_millis());
    }
    module
}

/// Where a build goes. `run` builds into a cache directory so repeated runs do
/// not litter the source tree.
pub fn exe_path(input: &Path, output: Option<&Path>, run: bool, wasm: bool) -> PathBuf {
    let ext = if wasm { "wasm" } else { "" };
    match (output, run) {
        (Some(o), _) => o.to_path_buf(),
        (None, false) => input.with_extension(ext),
        (None, true) => {
            let mut p = cache_root().join("run");
            let _ = std::fs::create_dir_all(&p);
            sweep_paced(&p, std::time::Duration::from_secs(24 * 3600));
            // Concurrent runs may share both the input name and configuration.
            p.push(format!("{}-{}", input.file_stem().unwrap_or_default().to_string_lossy(), std::process::id()));
            if wasm {
                p.set_extension(ext);
            }
            p
        }
    }
}

/// Assembles the module, compiles whatever of the runtime is not already
/// compiled, and links the two into `exe`.
pub fn link(module: &Module, opts: &Options, tc: &Toolchain, exe: &Path) {
    link_impl(module, None, opts, tc, exe);
}

/// Like [`link`], taking ownership of `module` so the monolithic LLVM IR text
/// is freed immediately after sharding and before LLVM codegen begins.
pub fn link_owned(mut module: Module, opts: &Options, tc: &Toolchain, exe: &Path) {
    let owned_ir = std::mem::take(&mut module.ir);
    link_impl(&module, Some(owned_ir), opts, tc, exe);
}

fn link_impl(
    module: &Module,
    owned_ir: Option<String>,
    opts: &Options,
    tc: &Toolchain,
    exe: &Path,
) {
    let ir: &str = owned_ir.as_deref().unwrap_or(module.ir.as_str());
    let build = &module.config;
    // The default is a development build, and `--release` is the shipping
    // one.
    //
    // Measured on the largest module graph here and on `bench.ts`, which is
    // call-heavy and so is the case LTO exists for, since it is what inlines
    // the refcount dup and drop:
    //
    //     flags                build     run     2M runtime calls
    //     -O0 --lto off         62 ms   450 ms          -
    //     -O1 --lto off        118 ms    77 ms       155 ms
    //     -O3 --lto fat        915 ms    77 ms       152 ms
    //
    // So `-O1` without LTO builds 7.8x faster than `-O3` with it and runs the
    // same, within noise, on the workload LTO is for. `-O0` is the one to
    // avoid: 5.8x slower at run time, which is a debug build nobody would run.
    let opt = &opts
        .opt
        .clone()
        .or_else(|| build.opt.clone())
        .unwrap_or_else(|| if opts.release { "-O3" } else { "-O1" }.to_string());
    let lto = opts.lto.or(build.lto).unwrap_or(if opts.release { Lto::Fat } else { Lto::Off });
    let linker = opts.linker.clone().or_else(|| build.linker.clone());
    let cpu = &module.cpu;
    let cflags_user = &cpu.flags;
    let debug_symbols = cflags_user.iter().rev().find_map(|flag| match flag.as_str() {
        "-g0" | "-ggdb0" => Some(false),
        "-g" | "-g1" | "-g2" | "-g3" | "-ggdb" | "-ggdb1" | "-ggdb2" | "-ggdb3"
        | "-gline-tables-only" | "-gline-directives-only" => Some(true),
        _ => None,
    }).unwrap_or(false);
    let ldflags_user: Vec<String> = build.ldflags.iter().chain(&opts.ldflags).cloned().collect();

    let rt_index = module.rt_decl_index();
    let sym_ir = if rt_index.is_empty() { ir } else { rt_index.as_str() };
    refusals(sym_ir, tc.wasm.as_ref().map(|w| w.name()).or(tc.target.as_deref()));

    let dir = scratch_dir();

    // Everything that reaches the C. These are the cache key as well as the
    // command, so a flag added here and not passed to `runtime_objects` would
    // hand back objects built for a different program.
    let mut cflags = base_cflags(opt);
    cflags.extend(tc.arch_flags(cflags_user));
    if opts.stats {
        cflags.push("-DTS_STATS".into());
    }
    // Poison a block before it returns to the free list and trap on a count
    // that has gone wrong, so a mistake in the release pass is a crash at the
    // point of the mistake rather than a plausible wrong answer later.
    if opts.rc_check {
        cflags.push("-DTS_RC_CHECK".into());
    }
    // Undefined behaviour is the one thing the warning set cannot see, because
    // it is about values rather than about shapes. `-fno-sanitize-recover`
    // makes the first one fatal rather than a line on stderr nobody reads.
    //
    // `--tsan` is the other one and is not a variation on it: address and
    // thread cannot both be on, their shadow memories being two claims on the
    // same address space, so a build says which. What it is for is the claim
    // `ferrits:parallel` and `node:worker_threads` rest on, which is that no
    // counted value ever reaches two threads. The positive reference-count
    // path is a plain increment by design, so if that claim is ever wrong this
    // is what says so, and it is the only tool that can: `--rc-check` counts
    // and cannot see a race, and a wrong count from a lost update is a use
    // after free rather than a wrong number.
    let sanitize_flags: &[&str] = if opts.tsan {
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
    if opts.sanitize && opts.tsan {
        fail(
            "`--sanitize` and `--tsan` cannot both be on: address and thread each map the \
             whole address space to a shadow of their own, and clang refuses the pair",
        );
    }
    // Everything below asks "is a sanitiser on" rather than which, because
    // what it decides is the same either way: dead stripping is off, the ICU
    // archive arrives whole, and the C++ shim is neither bitcode nor
    // instrumented.
    let sanitize = opts.sanitize || opts.tsan;
    if sanitize {
        cflags.extend(sanitize_flags.iter().map(|s| (*s).to_string()));
    }
    // The runtime is a separate translation unit, so without this every call
    // into it survives as a call. That costs nothing today, where the calls
    // left are large ones like ts_str_replace, but refcounting puts a
    // two-instruction dup and drop on the hot path and those have to inline.
    // Under `-flto` the cached objects are bitcode, so this holds either way.
    match lto {
        Lto::Off => {}
        Lto::Thin => cflags.push("-flto=thin".into()),
        Lto::Fat => cflags.push("-flto".into()),
    }
    // What the program asked for, last so that it can override anything
    // above. In the key as everything else here is: a flag set is an
    // archive of its own.
    cflags.extend(cflags_user.iter().cloned());
    let canvas = draws_2d(sym_ir);
    let prebuilt = PrebuiltRuntime {
        opt,
        lto,
        rc_check: opts.rc_check,
        stats: opts.stats,
        canvas,
        fips_module: opts.fips_module,
        sanitize,
        custom_cflags: !cflags_user.is_empty(),
    };
    let rt_refs: Vec<&str> = module.rt_symbols.iter().map(String::as_str).collect();
    let mut components = if rt_refs.is_empty() {
        crate::rt::needed_components(ir, &[], canvas)
    } else {
        crate::rt::needed_components("", &rt_refs, canvas)
    };
    let native_opts = crate::runtime::native::NativeBuildOpts {
        opt,
        lto,
        rc_check: opts.rc_check,
        stats: opts.stats,
        sanitize,
        sanitize_flags,
        cflags_user,
        tc,
    };
    for (idx, probes) in &module.native_abi_probes {
        if let Some(group) = module.native_groups.get(*idx) {
            crate::runtime::native::verify_native_abi(group, probes, &native_opts);
        }
    }
    let native = crate::runtime::native::build_native_groups(&module.native_groups, &native_opts);
    if native.needs_window && !components.contains(&Component::Gfx) {
        components.push(Component::Gfx);
        components = Component::expand_deps(&components, canvas);
    }
    let mut runtime = native.archives;
    runtime.extend(runtime_objects_for(
        &cflags,
        opt,
        sanitize,
        sanitize_flags,
        opts.fips_module,
        canvas,
        Some(&prebuilt),
        &components,
        None,
        tc,
    ));

    // Everything that reaches the program's own module, which is the key of
    // the object cache as well as the command that fills it.
    let mut asm_flags: Vec<String> = vec![opt.clone(), "-Wno-override-module".into()];
    asm_flags.extend(tc.arch_flags(cflags_user));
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
    match lto {
        Lto::Off => {}
        Lto::Thin => asm_flags.push("-flto=thin".into()),
        Lto::Fat => asm_flags.push("-flto".into()),
    }
    let mut program_flags = asm_flags.clone();
    // Only `#1` (unwinding) functions carry explicit `uwtable` in LLVM IR;
    // suppress unwind tables on `#0` (`nounwind`) functions so `.eh_frame`
    // is emitted only where exceptions can actually unwind.
    if !sanitize {
        program_flags.push("-fno-asynchronous-unwind-tables".into());
        program_flags.push("-fno-unwind-tables".into());
    }
    if opt == "-O3" {
        // Hoist invariant Number bounds before early vectorization obscures
        // the integer reductions. The default budget rejects moderate loops.
        program_flags.extend(["-mllvm".into(), "-unswitch-threshold=200".into()]);
        // Vectorize the inputs without reassociating the floating accumulator.
        program_flags.extend(["-mllvm".into(), "-force-ordered-reductions=true".into()]);
    }
    program_flags.extend(cflags_user.iter().cloned());
    asm_flags.extend(cflags_user.iter().cloned());
    // Precompute everything derived from `sym_ir` before sharding so `owned_ir`
    // can be dropped immediately after `shard::split_opts` and before LLVM runs.
    let uses_async = if !module.rt_symbols.is_empty() {
        module.rt_symbols.iter().any(|s| {
            s == "ts_run_loop"
                || s.starts_with("ts_promise_")
                || s.starts_with("ts_task_")
                || s.starts_with("ts_gen_")
                || s.starts_with("ts_timer_")
                || s.starts_with("ts_set_timeout")
                || s.starts_with("ts_set_interval")
                || s.starts_with("ts_set_immediate")
                || s.starts_with("ts_queue_microtask")
        })
    } else {
        sym_ir.contains("@ts_run_loop")
            || sym_ir.contains("@ts_promise_")
            || sym_ir.contains("@ts_task_")
            || sym_ir.contains("@ts_gen_")
    };
    let icu_obj = icu_data_object(&dir, sym_ir, &module.icu, &opts.icu, opt, tc);
    let extra_inputs: Vec<String> =
        published(tc, module.napi.iter().cloned().chain(canvas_link(sym_ir)));
    let mut sys_libs = native.link_flags.clone();
    let gl_libs = gl_libraries(sym_ir);
    if !gl_libs.is_empty() {
        sys_libs.extend(gl_libs);
    } else if native.needs_window {
        sys_libs.extend(sdl_libraries());
    }

    // Import small callees for optimization while emitting each symbol once;
    // splitting must not hide their bodies from pre-link vectorization.
    let phase = std::env::var_os("FERRITS_PHASES").is_some();
    let mut objects = if !module.direct_objects.is_empty() {
        drop(owned_ir);
        module.direct_objects.iter().map(|d| d.0.clone()).collect()
    } else {
        let direct_cg = direct_llvm_opts(opt, lto, sanitize, debug_symbols, cflags_user, tc);
        let n_shards = if direct_cg.is_some() { shard_count_llvm(ir) } else { shard_count(ir) };
        let t_split = std::time::Instant::now();
        let import_bodies = !matches!(opt.as_str(), "-O0" | "-O1") && lto == Lto::Off;
        let chunks = shard::split_opts(ir, n_shards, import_bodies);
        // Free the monolithic IR buffer before LLVM codegen allocates contexts.
        drop(owned_ir);
        llvm_backend::elf_link::trim_heap();
        let n_chunks = chunks.len();
        if phase {
            eprintln!("shard ({n_chunks} shards): {} ms", t_split.elapsed().as_millis());
        }
        let t_cg = std::time::Instant::now();
        let objs = if let Some(ref cg_opts) = direct_cg {
            program_objects_llvm(chunks, cg_opts)
        } else {
            program_objects(&dir, &chunks, &program_flags, tc)
        };
        if phase {
            let via = if direct_cg.is_some() { "llvm" } else { "clang" };
            eprintln!("codegen ({via}, {n_chunks} shards): {} ms", t_cg.elapsed().as_millis());
        }
        objs
    };
    let program_shards = objects.len();
    // The locale data this program reaches, sliced to it and compiled beside
    // its own object rather than shared. `NEXT-ICU.md` has the two axes; this
    // is the one worth 31.6 MB.
    if let Some(o) = icu_obj {
        objects.push(o);
    }
    if let Some(w) = &tc.wasm {
        let strip = !(sanitize || opts.rc_check || debug_symbols) && std::env::var_os("FERRITS_NO_STRIP").is_none();
        let mut wasm_ldflags = native.link_flags;
        wasm_ldflags.extend(ldflags_user.iter().cloned());
        link_wasm(
            &WasmLink {
                features: &crate::toolchain::wasm_opt_features(cpu.info().unwrap_or_else(|e| fail(&e))),
                objects: &objects,
                runtime: &runtime,
                asm_flags: &asm_flags,
                ldflags_user: &wasm_ldflags,
                scratch: &dir,
                opt,
                lto,
                strip,
                release: opts.release,
                browser_hosts: &module.browser_hosts,
                allow_direct_lld: !native.bitcode_version_mismatch,
            },
            tc,
            w,
            exe,
        );
        drop_scratch(&dir);
        return;
    }

    // Place hot runtime C objects (`core`, `cycle`, `collections`, `async`,
    // `text`) immediately before Tier 0 program shards so hot runtime + Tier 0
    // share one contiguous `.text` prefix rather than sitting megabytes apart
    // behind Tier 1/2. Requires `--gc-sections` (`!sanitize`) on ELF targets;
    // static archives remain after all objects for standard ELF resolution.
    if !sanitize && program_shards >= 2 && (tc.cross() || !cfg!(target_os = "macos")) {
        let mut hot_rt = extract_hot_runtime_objects(&runtime, &dir.join("hot_rt"), uses_async);
        if !hot_rt.is_empty() {
            hot_rt.extend(objects);
            objects = hot_rt;
        }
    }

    let pie = opts.pie || build.pie.unwrap_or(!opts.release);
    let strip_all = !(sanitize || opts.rc_check || debug_symbols) && std::env::var_os("FERRITS_NO_STRIP").is_none();
    let t_link = std::time::Instant::now();
    if !native.bitcode_version_mismatch
        && try_link_direct_lld(
        exe,
        &objects,
        &extra_inputs,
        &runtime,
        &sys_libs,
        &ldflags_user,
        opt,
        lto,
        linker.as_deref(),
        sanitize,
        pie,
        strip_all,
        tc,
    ) {
        if phase {
            eprintln!("link (lld): {} ms", t_link.elapsed().as_millis());
        }
        drop_scratch(&dir);
        return;
    }

    let mut cc = tc.command(false);
    cc.args(&asm_flags);
    if let Some(ld) = &linker {
        cc.arg(format!("-fuse-ld={ld}"));
    }
    // Thin LTO's cache, which is what makes it thin: a module optimised once
    // against one set of imports is not optimised again. The option is the
    // linker's own, and the three linkers spell it two ways: lld and Apple's
    // as their own flag, bfd, gold and mold through the plugin.
    if lto == Lto::Thin {
        let cache = cache_root().join("thinlto");
        let policy = "cache_size_bytes=4g";
        if !tc.cross() && cfg!(target_os = "macos") {
            cc.arg(format!("-Wl,-cache_path_lto,{}", cache.display()));
        } else if tc.cross() || linker.as_deref() == Some("lld") {
            cc.arg(format!("-Wl,--thinlto-cache-dir={}", cache.display()));
            cc.arg(format!("-Wl,--thinlto-cache-policy={policy}"));
        } else {
            cc.arg(format!("-Wl,-plugin-opt,cache-dir={}", cache.display()));
            cc.arg(format!("-Wl,-plugin-opt,cache-policy={policy}"));
        }
    }
    let status = cc
        .args(&objects)
        // Every Node-API addon the program imports, linked rather than opened.
        //
        // Before the runtime archive rather than after it. A static archive is
        // scanned once, in order, and a member is taken only for a symbol
        // already undefined: with the addon after it, nothing had yet asked
        // for `napi_*` and the whole surface was left out, so `swc` failed to
        // link against a runtime that defines every symbol it imports.
        .args(&extra_inputs)
        .args(&runtime)
        .arg("-lm")
        // The display and the driver, for a program that reached `ferrits:raylib`.
        //
        // Asked for by what the module emitted rather than by what it imported:
        // these libraries are the X server's and the GPU vendor's, they cannot
        // be vendored, and requiring them on a machine that is compiling a
        // command-line program would make every build depend on a display. A
        // program with no `ts_gfx_` call in it therefore links exactly what it
        // did before this existed.
        .args(&sys_libs)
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
        .args(match (cfg!(target_os = "macos"), tc.cross(), sanitize) {
            (_, _, true) => &[][..],
            (true, false, false) => &["-Wl,-dead_strip", "-Wl,-dead_strip_dylibs"][..],
            // `zig cc`'s linker rejects `-z noseparate-code`, while native ELF
            // linkers use it to share read-only data and code pages.
            (_, true, false) => &["-Wl,--gc-sections", "-Wl,--as-needed"][..],
            (false, false, false) => &["-Wl,--gc-sections", "-Wl,--as-needed", "-Wl,-z,noseparate-code"][..],
        })
        // Safe Identical Code Folding merges byte-identical drops, views,
        // thunks, and layout helpers without breaking address-taken identity.
        .args(match (!tc.cross() && cfg!(target_os = "macos"), sanitize, linker.as_deref()) {
            (false, false, Some("lld" | "gold")) => &["-Wl,--icf=safe"][..],
            _ => &[][..],
        })
        // The symbol table, which is a tenth to a fifth of every binary here
        // and which nothing at run time reads. The one thing that would is
        // `backtrace_symbols_fd` in `core.c`, and that sits inside
        // `#ifdef TS_RC_CHECK`; a sanitiser report wants them too. So both of
        // those and explicit debug-info flags keep their symbols:
        // `tests/conformance/url.ts` is 1,069,312 bytes with them and
        // 871,816 without.
        //
        // ELF only. macOS strips with `strip -x` after the fact rather than a
        // linker flag, and nothing here can test that.
        .args(match (!tc.cross() && cfg!(target_os = "macos"), sanitize || opts.rc_check || debug_symbols) {
            (false, false) => &["-Wl,--strip-all"][..],
            _ => &[][..],
        })
        // A position-independent executable is loaded by rewriting every
        // pointer in its tables before `main`. upm carries 21,498 of them:
        // 517 KB of `.rela.dyn`, and 17% of the cycles of `upm --help`, which
        // is the whole of a no-op run. A release build for Linux is therefore
        // linked at a fixed address, as Go's are, and gives up randomising its
        // own image; the libraries it loads are still randomised. Packed
        // relocations were the other way out and cost 15% more start-up
        // cycles than the table they replace.
        //
        // macOS has no fixed-address executables on arm64, and the sanitisers
        // keep the layout their own runtimes are tested against.
        .args(
            match (
                !tc.cross() && cfg!(target_os = "macos"),
                sanitize,
                opts.pie || build.pie.unwrap_or(!opts.release),
            ) {
                (false, false, false) => &["-no-pie"][..],
                _ => &[][..],
            },
        )
        .args(&ldflags_user)
        .arg("-o")
        .arg(exe)
        .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(_) => fail("clang failed to link the module"),
        Err(e) => fail(&format!("could not run clang: {e}")),
    }
    if phase {
        eprintln!("link (clang): {} ms", t_link.elapsed().as_millis());
    }

    // The `.ll` has been consumed by clang and is not wanted again. Every
    // path that gets this far removes it; the ones that do not are what
    // `sweep_stale` is for, because `fail` exits and unwinds nothing.
    drop_scratch(&dir);
}

/// Converts a user-facing `--target` spelling (including zig glibc-version
/// suffixes such as `aarch64-linux-gnu.2.39`) into a canonical LLVM triple.
fn llvm_triple_for(tc: &Toolchain) -> String {
    if let Some(w) = &tc.wasm {
        return match (w.wasi, w.threads) {
            (crate::target::Wasi::P1, false) => "wasm32-unknown-wasip1".into(),
            (crate::target::Wasi::P1, true) => "wasm32-unknown-wasip1-threads".into(),
            (crate::target::Wasi::P2, _) => "wasm32-unknown-wasip2".into(),
            (crate::target::Wasi::P3, _) => "wasm32-unknown-wasip3".into(),
        };
    }
    let Some(t) = tc.target.as_deref() else {
        return String::new();
    };
    let arch = t.split('-').next().unwrap_or("");
    if t.contains("-linux-musl") {
        format!("{arch}-unknown-linux-musl")
    } else if t.contains("-linux-gnu") {
        format!("{arch}-unknown-linux-gnu")
    } else {
        t.to_string()
    }
}

fn direct_llvm_opts(
    opt: &str,
    lto: Lto,
    sanitize: bool,
    debug_symbols: bool,
    cflags_user: &[String],
    tc: &Toolchain,
) -> Option<llvm_backend::CodegenOpts> {
    if !llvm_backend::available()
        || std::env::var_os("FERRITS_USE_CLANG").is_some()
        || sanitize
        || debug_symbols
    {
        return None;
    }
    let opt_level = llvm_backend::OptLevel::parse(opt)?;
    let lto_mode = match lto {
        Lto::Off => llvm_backend::LtoMode::Off,
        Lto::Thin => llvm_backend::LtoMode::Thin,
        Lto::Fat => llvm_backend::LtoMode::Fat,
    };

    // For cross Linux builds without a local target sysroot, linking goes
    // through `zig cc` (which may bundle an older LLVM version than host
    // `libLLVM`): emit native ELF `.o` via in-process LLVM for `Lto::Off`, and
    // defer LTO bitcode to `zig cc` unless our own in-process LLD will link it.
    if tc.cross()
        && tc.wasm.is_none()
        && lto != Lto::Off
        && tc.target.as_deref().and_then(llvm_backend::elf_link::discover_cross_elf_env).is_none()
    {
        return None;
    }

    let triple = llvm_triple_for(tc);
    let mut cpu = String::new();
    let mut features: Vec<String> = Vec::new();
    if let Some(w) = &tc.wasm {
        cpu = "generic".into();
        features.extend(
            [
                "+simd128",
                "+tail-call",
                "+exception-handling",
                "+bulk-memory",
                "+sign-ext",
                "+mutable-globals",
                "+nontrapping-fptoint",
                "+multivalue",
                "+reference-types",
            ]
            .into_iter()
            .map(str::to_string),
        );
        if w.threads {
            features.push("+atomics".into());
        }
    } else {
        for flag in tc.arch_flags(cflags_user) {
            if let Some(c) = flag.strip_prefix("-march=").or_else(|| flag.strip_prefix("-mcpu=")) {
                // `Toolchain::arch_flags` uses zig underscore spelling for cross targets.
                cpu = c.replace('_', "-");
            }
        }
    }

    let mut i = 0;
    while i < cflags_user.len() {
        let f = &cflags_user[i];
        if let Some(c) = f.strip_prefix("-march=").or_else(|| f.strip_prefix("-mcpu=")) {
            cpu = c.replace('_', "-");
            i += 1;
        } else if f == "-Xclang"
            && cflags_user.get(i + 1).map(String::as_str) == Some("-target-feature")
            && cflags_user.get(i + 2).map(String::as_str) == Some("-Xclang")
            && let Some(feat) = cflags_user.get(i + 3)
        {
            features.push(feat.clone());
            i += 4;
        } else {
            // Unrecognised user C/codegen flag: let clang/zig handle it.
            return None;
        }
    }

    Some(llvm_backend::CodegenOpts {
        triple,
        cpu,
        features: features.join(","),
        opt: opt_level,
        lto: lto_mode,
        pic: tc.wasm.is_none(),
        function_sections: true,
        data_sections: true,
        o3_extra_tuning: opt == "-O3",
    })
}

#[expect(clippy::too_many_arguments)]
fn try_link_direct_lld(
    exe: &Path,
    objects: &[PathBuf],
    extra_inputs: &[String],
    runtime: &[PathBuf],
    sys_libs: &[String],
    ldflags_user: &[String],
    opt: &str,
    lto: Lto,
    linker: Option<&str>,
    sanitize: bool,
    pie: bool,
    strip_all: bool,
    tc: &Toolchain,
) -> bool {
    if !llvm_backend::available()
        || std::env::var_os("FERRITS_USE_CLANG").is_some()
        || tc.wasm.is_some()
        || sanitize
        || !matches!(linker, None | Some("lld"))
    {
        return false;
    }
    let Some(opt_level) = llvm_backend::OptLevel::parse(opt) else {
        return false;
    };
    let lto_mode = match lto {
        Lto::Off => llvm_backend::LtoMode::Off,
        Lto::Thin => llvm_backend::LtoMode::Thin,
        Lto::Fat => llvm_backend::LtoMode::Fat,
    };
    let thin_cache = (lto == Lto::Thin).then(|| cache_root().join("thinlto"));

    // macOS host: link directly in-process via `ld64.lld` with zero `clang`.
    if cfg!(target_os = "macos") && tc.target.is_none() {
        if !llvm_backend::has_lld_macho() || llvm_backend::macho_link::host_macho_env().is_none() {
            return false;
        }
        let mut probe = Vec::new();
        for f in extra_inputs.iter().chain(sys_libs).chain(ldflags_user) {
            if !llvm_backend::macho_link::translate_driver_flag(f, &mut probe) {
                return false;
            }
        }
        let spec = llvm_backend::macho_link::MachOLinkSpec {
            output: exe,
            objects,
            extra_inputs,
            runtime,
            system_libs: sys_libs,
            ldflags_user,
            opt: opt_level,
            lto: lto_mode,
            thinlto_cache_dir: thin_cache.as_deref(),
            dead_strip: true,
            icf_safe: true,
            strip_all,
            o3_extra_tuning: opt == "-O3",
        };
        if let Err(e) = llvm_backend::macho_link::link_macho_executable(&spec) {
            fail(&format!("ld64.lld failed to link the module: {e}"));
        }
        return true;
    }

    if !llvm_backend::has_lld() {
        return false;
    }
    let has_env = if let Some(t) = tc.target.as_deref() {
        llvm_backend::elf_link::discover_cross_elf_env(t).is_some()
    } else {
        cfg!(target_os = "linux") && llvm_backend::elf_link::host_elf_env().is_some()
    };
    if !has_env {
        return false;
    }
    let mut probe = Vec::new();
    for f in extra_inputs.iter().chain(sys_libs).chain(ldflags_user) {
        if !llvm_backend::elf_link::translate_driver_flag(f, &mut probe) {
            return false;
        }
    }
    let spec = llvm_backend::elf_link::ElfLinkSpec {
        target_triple: tc.target.as_deref(),
        output: exe,
        objects,
        extra_inputs,
        runtime,
        system_libs: sys_libs,
        ldflags_user,
        opt: opt_level,
        lto: lto_mode,
        thinlto_cache_dir: thin_cache.as_deref(),
        pie,
        gc_sections: true,
        icf_safe: true,
        strip_all,
        o3_extra_tuning: opt == "-O3",
    };
    if let Err(e) = llvm_backend::elf_link::link_elf_executable(&spec) {
        fail(&format!("lld failed to link the module: {e}"));
    }
    true
}

/// Runs a linked program with its arguments and exits with its status.
///
/// A `.wasm` runs under wasmtime with what a native build would see of the
/// machine handed in, which `wasmtime_args` is. The arguments after it are
/// the program's.
pub fn run(exe: &Path, args: &[String], tc: &Toolchain) -> ! {
    let path = if exe.is_absolute() { exe.to_path_buf() } else { PathBuf::from(".").join(exe) };
    if let Some(w) = &tc.wasm
        && w.browser
    {
        crate::browser::run(&path, args);
    }
    let mut cmd = match &tc.wasm {
        Some(w) => {
            let Some(wasmtime) = crate::toolchain::wasmtime_for(w) else {
                if w.threads {
                    fail(&format!(
                        "running a `{}` build needs a wasmtime that carries wasi-threads and compiles the \
                         exceptions proposal, which is {} to {}: on the path as `wasmtime44` or named by \
                         `FERRITS_WASMTIME_THREADS`",
                        w.triple(),
                        crate::toolchain::WASMTIME_EXCEPTIONS,
                        crate::toolchain::WASMTIME_DROPPED_THREADS - 1
                    ));
                }
                fail("running a WebAssembly build needs wasmtime, on the path or under ~/.wasmtime/bin");
            };
            let mut c = Command::new(wasmtime);
            c.args(wasmtime_args(w)).arg(&path);
            c
        }
        None => Command::new(path),
    };
    let code = cmd.args(args).status().map(|s| s.code().unwrap_or_else(|| killed(&s))).unwrap_or(1);
    std::process::exit(code);
}

/// A program a signal ended, said and answered the way a shell does: its
/// exit status was none, and answering 1 for it said nothing at all.
#[cfg(unix)]
fn killed(status: &std::process::ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    let Some(signal) = status.signal() else { return 1 };
    let what = match signal {
        4 => "an illegal instruction",
        6 => "an abort",
        7 => "a bus error",
        8 => "a floating point exception",
        9 => "a kill",
        11 => "a segmentation fault",
        _ => "a signal",
    };
    eprintln!("ferrits: the program was ended by {what} (signal {signal})");
    128 + signal
}

#[cfg(not(unix))]
fn killed(_: &std::process::ExitStatus) -> i32 {
    1
}

/// What wasmtime is told, so a module sees of the machine what a native
/// build would.
///
/// The working directory, `/tmp`, and the zone database with the machine's
/// own zone named, since wasi-libc answers UTC for a module told nothing. A
/// preview 2 or 3 build is also handed the host's network, TCP, UDP and the
/// resolver, which is what its `wasi:sockets` imports reach and what
/// wasmtime withholds unless asked. The gate runs a module with the same
/// arguments, so a program behaves under `ferrits run` as it does under
/// `just wasm`.
pub fn wasmtime_args(w: &crate::target::Wasm) -> Vec<String> {
    let mut v = vec!["run".to_string(), "--dir=.".to_string()];
    for dir in ["/tmp", "/usr/share/zoneinfo"] {
        if Path::new(dir).is_dir() {
            v.push(format!("--dir={dir}"));
        }
    }
    if let Some(zone) = crate::toolchain::host_zone() {
        v.push(format!("--env=TZ={zone}"));
    }
    if w.sockets() {
        for s in ["inherit-network", "tcp", "udp", "allow-ip-name-lookup"] {
            v.push(format!("-S{s}"));
        }
    }
    // The engine that runs a threaded module is an older one, where the
    // exceptions proposal and a shared memory are each behind a switch that
    // 48 has on by default, and wasi-threads is the switch 48 has not got.
    if w.threads {
        for s in ["-Sthreads", "-Wexceptions", "-Wshared-memory"] {
            v.push(s.to_string());
        }
    }
    v
}

/// The link of a WebAssembly build, which shares the program's objects and
/// the runtime archive with the native one and nothing after them.
///
/// wasm-ld strips unreached sections without being asked and knows none of
/// the ELF flags, so the line is shorter. What it needs that the other does
/// not: the two backend options again, because LTO runs the backend over
/// the whole program here and a module half in each exception form does not
/// link; the emulation libraries wasi-libc keeps beside itself; `setjmp`,
/// libunwind for the exception tag, and libc++ for `ada`, which the C driver
/// does not add on its own; and a stack the size node gives a program,
/// because wasm-ld's default is sixty-four kilobytes and a recursion a few
/// hundred deep is a trap rather than an answer.
struct WasmLink<'a> {
    features: &'a [String],
    objects: &'a [PathBuf],
    runtime: &'a [PathBuf],
    asm_flags: &'a [String],
    ldflags_user: &'a [String],
    scratch: &'a Path,
    opt: &'a str,
    lto: Lto,
    strip: bool,
    release: bool,
    browser_hosts: &'a [(PathBuf, ferrits_support::native_config::BrowserHostSpec)],
    allow_direct_lld: bool,
}

fn try_link_wasm_direct_lld(link: &WasmLink<'_>, w: &crate::target::Wasm, exe: &Path) -> bool {
    if !link.allow_direct_lld
        || !llvm_backend::available()
        || !llvm_backend::has_lld_wasm()
        || std::env::var_os("FERRITS_USE_CLANG").is_some()
        || w.component()
    {
        return false;
    }
    let Some(sdk) = crate::toolchain::wasi_sdk() else {
        return false;
    };
    let sysroot_triple = if w.threads { "wasm32-wasip1-threads" } else { "wasm32-wasip1" };
    let rt_triple = if w.threads { "wasm32-unknown-wasip1-threads" } else { "wasm32-unknown-wasip1" };
    let sysroot_lib = sdk.join("share/wasi-sysroot/lib").join(sysroot_triple);
    let sysroot_eh = sysroot_lib.join("eh");
    let crt1 = sysroot_lib.join(if w.browser { "crt1-reactor.o" } else { "crt1-command.o" });
    if !sysroot_lib.is_dir() || !crt1.is_file() {
        return false;
    }

    let clang_lib_root = sdk.join("lib/clang");
    let llvm_major = llvm_backend::llvm_version().split('.').next().unwrap_or("");
    let mut rt_found: Option<(PathBuf, PathBuf, String)> = None;
    if let Ok(entries) = std::fs::read_dir(&clang_lib_root) {
        let mut vers: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        vers.sort();
        for vdir in vers.into_iter().rev() {
            let ver = vdir.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string();
            let dir = vdir.join("lib").join(rt_triple);
            let builtins = ["libclang_rt.builtins.a", "libclang_rt.builtins-wasm32.a"]
                .into_iter()
                .map(|n| dir.join(n))
                .find(|p| p.is_file());
            if let Some(b) = builtins {
                rt_found = Some((dir, b, ver));
                break;
            }
        }
    }
    let Some((rt_dir, builtins_a, sdk_clang_ver)) = rt_found else {
        return false;
    };
    let sdk_major = sdk_clang_ver.split('.').next().unwrap_or("");
    if link.lto != Lto::Off && sdk_major != llvm_major {
        return false;
    }

    let mut extra_ld: Vec<String> = Vec::new();
    for f in link.ldflags_user {
        if !llvm_backend::elf_link::translate_driver_flag(f, &mut extra_ld) {
            return false;
        }
    }

    let mut args: Vec<String> = Vec::with_capacity(64 + link.objects.len() + link.runtime.len());
    args.push("-m".into());
    args.push("wasm32".into());
    args.push(format!("-L{}", rt_dir.display()));
    if sysroot_eh.is_dir() {
        args.push(format!("-L{}", sysroot_eh.display()));
    }
    args.push(format!("-L{}", sysroot_lib.display()));
    args.push(crt1.to_string_lossy().into_owned());
    if w.browser {
        args.push("--entry".into());
        args.push("_initialize".into());
        args.push("--export=__main_void".into());
        args.push("--export=ferrits_turn".into());
        args.push("--export=__stack_pointer".into());
    }
    if w.threads {
        args.push("--shared-memory".into());
        args.push("--import-memory".into());
        args.push("--export-memory".into());
        args.push("--max-memory=4294967296".into());
    }
    for opt in crate::toolchain::WASM_BACKEND_OPTIONS {
        args.push("-mllvm".into());
        args.push((*opt).into());
    }
    if link.lto != Lto::Off {
        let lto_o = match link.opt {
            "-O0" => "--lto-O0",
            "-O1" => "--lto-O1",
            "-O2" | "-Os" => "--lto-O2",
            _ => "--lto-O3",
        };
        args.push(lto_o.into());
        if link.lto == Lto::Thin {
            let cache = cache_root().join("thinlto");
            args.push(format!("--thinlto-cache-dir={}", cache.display()));
            args.push("--thinlto-cache-policy=cache_size_bytes=4g".into());
        }
    }
    for o in link.objects {
        args.push(o.to_string_lossy().into_owned());
    }
    for r in link.runtime {
        args.push(r.to_string_lossy().into_owned());
    }
    for lib in crate::toolchain::WASM_LIBS {
        args.push((*lib).into());
    }
    args.push("-lc++".into());
    args.push("-lc++abi".into());
    if w.threads {
        args.push("-lpthread".into());
    }
    args.push("-lc".into());
    args.push(builtins_a.to_string_lossy().into_owned());
    args.push("-z".into());
    args.push("stack-size=8388608".into());
    if link.strip {
        args.push("--strip-all".into());
    }
    args.extend(extra_ld);
    args.push("-o".into());
    args.push(exe.to_string_lossy().into_owned());

    let t = std::time::Instant::now();
    if let Err(e) = llvm_backend::link_wasm(&args) {
        fail(&format!("wasm-ld failed to link the module: {e}"));
    }
    if std::env::var_os("FERRITS_PHASES").is_some() {
        eprintln!("link (wasm-ld): {} ms", t.elapsed().as_millis());
    }
    true
}

fn link_wasm(link: &WasmLink<'_>, tc: &Toolchain, w: &crate::target::Wasm, exe: &Path) {
    if try_link_wasm_direct_lld(link, w, exe) {
        if link.release && !w.component() {
            wasm_opt(w, exe, link.features);
        }
        if w.browser {
            write_browser_host(exe, link.browser_hosts);
        }
        return;
    }
    let mut cc = tc.command(false);
    if link.release
        && w.component()
        && let Some(script) = wasm_ld_then_opt(link.scratch, tc, link.features)
    {
        cc.arg(format!("-Wl,--wasm-ld-path={}", script.display()));
    }
    // The compile flags, less the `-mllvm` pairs, which the link has no
    // backend run to hand them to and warns about; `wasm_link_features` is
    // the same options in the spelling the linker takes.
    let mut skip = false;
    let flags = link.asm_flags.iter().filter(|f| {
        if skip {
            skip = false;
            return false;
        }
        if *f == "-mllvm" {
            skip = true;
            return false;
        }
        true
    });
    cc.args(flags);
    cc.args(crate::toolchain::wasm_link_features(w));
    // A threaded module's memory is the host's to hand to every thread, so
    // it is imported and exported rather than defined, and a shared memory
    // has to say how far it may grow: the whole of wasm32's four gigabytes,
    // since a thread that spawns is a program that may also allocate. The
    // triple itself puts `--shared-memory` and `-lpthread` on the line.
    if w.threads {
        cc.arg("-Wl,--import-memory,--export-memory,--max-memory=4294967296");
    }
    // A page hosts a reactor rather than a command: wasi-libc's `_start`
    // would call `main` and then `exit`, and the loop has to outlive `main`
    // by however long the page keeps it. So there is no `_start`; the page
    // calls `_initialize` and then `__main_void`, which is the same fetch of
    // the arguments and call of `__main_argc_argv` that `_start` makes, and
    // drives the loop through `ferrits_turn` from there.
    if w.browser {
        cc.arg("-mexec-model=reactor");
        cc.arg("-Wl,--export=__main_void");
        // `ferrits_turn` is the program's own function, written by the
        // emitter, and the release link internalises what nothing in the
        // module names before the backend reads its export name, so the
        // linker is told to keep it. The runtime's own exports carry
        // `used` instead, which keeps them through the same pass without
        // extracting the archive member that defines each: naming those to
        // the linker put raylib's platform in a program with no window.
        cc.arg("-Wl,--export=ferrits_turn");
        // The shadow stack's pointer, which the page switches for a call it
        // starts while another activation is suspended: one stack cannot
        // hold two, since the first to resume carries on below its own
        // suspension point and that is where the second's frames are.
        // `runtime/async.c`'s `ferrits_stack_alloc` is where the blocks come
        // from and `docs/design/wasm.md` has the rule.
        cc.arg("-Wl,--export=__stack_pointer");
    }
    let status = cc
        .args(link.objects)
        .args(link.runtime)
        .args(crate::toolchain::WASM_LIBS)
        .args(["-lc++", "-lc++abi"])
        .arg("-Wl,-z,stack-size=8388608")
        .args(if link.strip { &["-Wl,--strip-all"][..] } else { &[][..] })
        .args(link.ldflags_user)
        .arg("-o")
        .arg(exe)
        .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(_) => fail("clang failed to link the module"),
        Err(e) => fail(&format!("could not run clang: {e}")),
    }
    if link.release && !w.component() {
        wasm_opt(w, exe, link.features);
    }
    if w.browser {
        write_browser_host(exe, link.browser_hosts);
    }
}

/// The page half of a browser build, written beside the module.
///
/// `ferrits.js` is the host: the WASI a page can supply, the loop driven
/// from the page's timers and animation frames, the canvas as the window,
/// and WebGL 2 behind raylib's GL imports. It is this project's and is
/// written over on every build. `<name>.html` is a page that loads it and
/// is written once: it is the program's, and a program that has made its
/// own keeps it.
fn write_browser_host(
    exe: &Path,
    browser_hosts: &[(PathBuf, ferrits_support::native_config::BrowserHostSpec)],
) {
    let host = crate::runtime_dir().join("browser");
    let dir = exe.parent().unwrap_or(Path::new("."));
    // The host, and the DOM's imports beside it: `ferrits.js` loads the
    // second only where the module asks for one, so a program that reaches
    // no `ferrits:dom` never fetches it and every program has it to hand.
    for (from, to) in [("ferrits.js", "ferrits.js"), ("dom.js", "ferrits-dom.js")] {
        let at = dir.join(to);
        if let Err(e) = copy_host(&host.join(from), &at) {
            fail(&format!("writing {}: {e}", at.display()));
        }
    }
    let stem = exe.file_stem().and_then(|s| s.to_str()).unwrap_or("app");
    // Copy declarative browser host plugins and write `<stem>.hosts.json`.
    let mut headed = false;
    let mut plugin_entries: Vec<String> = Vec::with_capacity(browser_hosts.len());
    for (pkg_root, spec) in browser_hosts {
        let src = pkg_root.join(&spec.file);
        let bytes = match std::fs::read(&src) {
            Ok(b) => b,
            Err(e) => fail(&format!("reading browser host plugin {}: {e}", src.display())),
        };
        let mut h = std::collections::hash_map::DefaultHasher::new();
        use std::hash::{Hash, Hasher};
        bytes.hash(&mut h);
        let hash8 = format!("{:08x}", (h.finish() & 0xffff_ffff) as u32);
        let base = src.file_name().and_then(|n| n.to_str()).unwrap_or("host.js");
        let dest_name = format!("ferrits-host-{hash8}-{base}");
        let dest = dir.join(&dest_name);
        if let Err(e) = copy_host(&src, &dest) {
            fail(&format!("writing browser host plugin {}: {e}", dest.display()));
        }
        headed |= spec.headed;
        let mods_json: Vec<String> = spec
            .wasm_modules
            .iter()
            .map(|m| format!("\"{}\"", m.replace('\\', "\\\\").replace('"', "\\\"")))
            .collect();
        plugin_entries.push(format!(
            "{{\"file\":\"./{dest_name}\",\"modules\":[{}]}}",
            mods_json.join(",")
        ));
    }
    let hosts_json = format!(
        "{{\"headed\":{},\"plugins\":[{}]}}\n",
        if headed { "true" } else { "false" },
        plugin_entries.join(",")
    );
    let hosts_path = dir.join(format!("{stem}.hosts.json"));
    let staged_hosts = hosts_path.with_extension(format!("hosts-{}.part", std::process::id()));
    if let Err(e) = std::fs::write(&staged_hosts, &hosts_json)
        .and_then(|()| std::fs::rename(&staged_hosts, &hosts_path))
    {
        let _ = std::fs::remove_file(&staged_hosts);
        fail(&format!("writing {}: {e}", hosts_path.display()));
    }
    let html = dir.join(format!("{stem}.html"));
    if html.exists() {
        return;
    }
    let page = match std::fs::read_to_string(host.join("index.html")) {
        Ok(t) => t.replace("{{module}}", &format!("{stem}.wasm")).replace("{{title}}", stem),
        Err(e) => fail(&format!("reading the page template: {e}")),
    };
    if let Err(e) = std::fs::write(&html, page) {
        fail(&format!("writing {}: {e}", html.display()));
    }
}

fn copy_host(from: &Path, to: &Path) -> std::io::Result<()> {
    use std::fs::{File, OpenOptions};
    use std::sync::atomic::{AtomicU64, Ordering};

    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut source = File::open(from)?;
    let (staged, mut output) = loop {
        let staged = to.with_extension(format!("stage-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        match OpenOptions::new().write(true).create_new(true).open(&staged) {
            Ok(file) => break (staged, file),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    };
    let copied = std::io::copy(&mut source, &mut output);
    drop(output);
    // Other builds serve this directory while compiling. Replacing the inode
    // keeps a reader on a complete module even when several builds update it.
    let result = copied.and_then(|_| std::fs::rename(&staged, to));
    if result.is_err() { let _ = std::fs::remove_file(&staged); }
    result
}

/// binaryen's second pass over a core module, where the machine has it.
///
/// After the link and only at `--release`, since a development build is
/// timed by how fast it links. A component is wrapped by the time the link
/// returns, and `wasm-opt` reads no component, so that target's pass is
/// `wasm_ld_then_opt`, inside the link. Written beside the module and
/// moved over it, so a failure leaves what wasm-ld wrote.
fn wasm_opt(w: &crate::target::Wasm, exe: &Path, features: &[String]) {
    let Some(tool) = crate::toolchain::wasm_opt() else { return };
    let staged = exe.with_extension("opt.wasm");
    let mut cmd = Command::new(&tool);
    cmd.arg("-O3").args(features);
    if w.threads {
        cmd.arg("--enable-threads");
    }
    let status = cmd.arg(exe).arg("-o").arg(&staged).status();
    match status {
        Ok(s) if s.success() => {}
        Ok(_) => fail(&format!("{} failed over the linked module", tool.display())),
        Err(e) => fail(&format!("could not run {}: {e}", tool.display())),
    }
    if let Err(e) = std::fs::rename(&staged, exe) {
        fail(&format!("moving the optimised module over {}: {e}", exe.display()));
    }
}

/// The same pass on a component, as the linker `wasm-component-ld` is told
/// to run: a script that runs the SDK's own wasm-ld and then `wasm-opt` over
/// what it wrote, before the component is wrapped around it.
///
/// `wasm-component-ld` takes a linker by path and nothing to run between
/// the two steps, so the script is the seam. It is written into the link's
/// scratch directory, which goes with the objects. The core module keeps
/// the custom sections the wrapping reads, `wasm-opt` copying what it does
/// not understand. None where the machine has no `wasm-opt`.
fn wasm_ld_then_opt(scratch: &Path, tc: &Toolchain, features: &[String]) -> Option<PathBuf> {
    use std::os::unix::fs::PermissionsExt as _;
    let tool = crate::toolchain::wasm_opt()?;
    let ld = Path::new(&tc.cc[0]).with_file_name("wasm-ld");
    let quote = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "'\\''"));
    let features = features.join(" ");
    let script = format!(
        "#!/bin/sh\nset -e\nout=\nprev=\nfor a in \"$@\"; do\n  [ \"$prev\" = -o ] && out=$a\n  prev=$a\ndone\n\
         {ld} \"$@\"\n{opt} -O3 {features} \"$out\" -o \"$out.opt\"\nmv \"$out.opt\" \"$out\"\n",
        ld = quote(&ld),
        opt = quote(&tool),
    );
    let path = scratch.join("wasm-ld-opt.sh");
    if let Err(e) = std::fs::write(&path, script) {
        fail(&format!("writing {}: {e}", path.display()));
    }
    if let Err(e) = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)) {
        fail(&format!("marking {} executable: {e}", path.display()));
    }
    Some(path)
}

/// What a target refuses of a program, said by the surface's name while the
/// program is still the subject, and before anything is compiled.
///
/// raylib is not in a cross build's archive, its own headers belonging to
/// the window system rather than to any compiler, so `ferrits:raylib` is refused
/// under every target before 449 translation units are compiled for a link
/// that cannot happen. A WebAssembly build leaves out more, which
/// `wasm_refusal` reads off the module. `link` asks this, and so does
/// `ferrits check` with a `--target`, so what a check accepts is what a build
/// would link.
pub fn refusals(ir: &str, target: Option<&str>) {
    // The spelling a person wrote: `wasm32-browser` is compiled as the
    // preview 1 triple, and the difference is the whole of this question.
    let wasm = target.and_then(crate::target::Wasm::of);
    let browser = wasm.is_some_and(|w| w.browser);
    // `ferrits:dom` is a page's alone. Every other build, the native one
    // first, has no document, and its link would say so as four hundred
    // undefined symbols rather than as the sentence.
    if (ir.contains("@ts_dom_") || ir.contains("@ts_js_")) && !browser {
        fail("`ferrits:dom`: a document is a page's, and this build is not `--target wasm32-browser`");
    }
    let Some(t) = target else { return };
    if (ir.contains("@ts_window_") || ir.contains("@ts_gpu_canvas")) && !browser {
        fail(&format!("--target {t}: `ferrits:window` needs a target SDL3 SDK"));
    }
    if ir.contains("@ts_audio_device_") && !browser {
        fail(&format!("--target {t}: `AudioContext` needs a target SDL3 SDK"));
    }
    if let Some(w) = wasm
        && let Some(why) = wasm_refusal(ir, &w)
    {
        fail(&format!("--target {}: {why}", w.name()));
    }
}

/// The `ts_` helpers a unit defines, read off its own source: a line at
/// column zero naming one with its parameter list, whose body opens before
/// any `;` does, since a call is indented and a declaration ends at its
/// parameter list. That is the one place the two are joined, and joining
/// them by the table would need each row to say which unit defines it,
/// which nothing else wants to know.
///
/// The `;` is the half that was missing. `audio.c` declares
/// `ts_queue_microtask` to call it, the declaration read as a definition,
/// and every WebAssembly program that queued a microtask was refused as one
/// using Web Audio.
fn helpers_in(unit: &Path) -> Vec<String> {
    let Ok(text) = std::fs::read_to_string(unit) else { return Vec::new() };
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let Some(c) = line.chars().next() else { continue };
        if c.is_whitespace() || c == '#' || c == '/' || c == '}' {
            continue;
        }
        let Some(at) = line.find("ts_") else { continue };
        let name: String = line[at..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        if !line[at + name.len()..].starts_with('(') || line.starts_with("static") {
            continue;
        }
        let rest = text.lines().skip(i).flat_map(str::chars).find(|c| *c == '{' || *c == ';');
        if rest == Some('{') {
            out.push(name);
        }
    }
    out
}

/// Why a program cannot be a WebAssembly build, if it reaches a helper of a
/// unit `WASM_ABSENT` leaves out, by the first such helper's unit.
fn wasm_refusal(ir: &str, w: &crate::target::Wasm) -> Option<String> {
    let root = crate::runtime_dir();
    let mut absent: Vec<(String, &'static str)> = Vec::new();
    for (unit, why) in crate::runtime::units::wasm_absent_units(w) {
        for name in helpers_in(&root.join(unit)) {
            absent.push((name, why));
        }
    }
    // A unit this target carries instead answers some of what an absent one
    // would have: `fetch` under the browser is the page's own, so a program
    // that reaches it is not refused for the socket client it does not use.
    if w.browser {
        for unit in crate::runtime::units::BROWSER_ONLY {
            for name in helpers_in(&root.join(unit)) {
                absent.retain(|(had, _)| *had != name);
            }
        }
    }
    for line in ir.lines() {
        let Some(rest) = line.strip_prefix("declare ") else { continue };
        let Some(at) = rest.find(" @ts_") else { continue };
        let name: String =
            rest[at + 2..].chars().take_while(|c| c.is_alphanumeric() || *c == '_').collect();
        if let Some((_, why)) = absent.iter().find(|(n, _)| *n == name) {
            return Some((*why).to_string());
        }
    }
    None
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

/// Build every body, check the graph, then emit. The verifier runs on the way
/// out of the builder because a malformed graph emits happily and misbehaves
/// later, which is much harder to trace back than a failure here.
///
/// The error is what stopped it and has not been reported yet.
struct PruneTables<'a> {
    fn_thunks: &'a mut std::collections::BTreeSet<String>,
    views: &'a mut std::collections::BTreeMap<u32, Vec<mir::ViewArm>>,
    recasts: &'a mut mir::Recasts,
    witnesses: &'a mut std::collections::BTreeMap<String, mir::WitnessTable>,
    envs: &'a [Vec<mir::EnvSlot>],
    global_types: &'a [(String, crate::ty::Ty)],
    fresh_descs: &'a [crate::ty::Ty],
}

fn prune_unreachable(
    bodies: &mut Vec<mir::Body>,
    tables: &mut PruneTables<'_>,
    frames: &[Vec<mir::FrameSlot>],
    analysis: &infer::Analysis,
    phase: bool,
    label: &str,
) -> (mir::Reached, HashSet<crate::ty::Ty>) {
    let tp = std::time::Instant::now();
    let mut roots: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for body in bodies.iter() {
        if body.is_entry || body.is_worker {
            roots.insert(body.name.trim_start_matches('@').to_string());
        }
    }
    let mut class_roots: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for name in ["Error", "CancellationError"] {
        if analysis.classes.contains_key(name) {
            class_roots.insert(name.to_string());
        }
    }
    class_roots.extend(analysis.synth_errors.iter().cloned());
    let shape_roots: HashSet<u32> = if analysis.napi_addons.is_empty() {
        HashSet::default()
    } else {
        (0..analysis.shapes.len() as u32).collect()
    };
    let mut extra: rustc_hash::FxHashMap<String, Vec<String>> = rustc_hash::FxHashMap::default();
    let mut wasm_thunks: HashSet<String> = HashSet::default();
    for inst in &analysis.wasm {
        for (k, imp) in inst.module.imports.iter().enumerate() {
            if matches!(imp.ty, crate::wasm::ExternTy::Func(_))
                && let Some(crate::wasm::Bind::Module { file, name }) = inst.binds.get(k)
                && let Some(key) = analysis.exports.get(*file as usize).and_then(|e| e.get(name)).and_then(|e| e.func.as_ref())
            {
                wasm_thunks.insert(key.clone());
                roots.insert(format!("ts.{key}.thunk"));
            }
        }
    }
    for name in tables.fn_thunks.iter() {
        if let Some(sig) = analysis.fns.get(name) {
            extra
                .entry(format!("ts.{name}.thunk"))
                .or_default()
                .push(sig.ll_name.trim_start_matches('@').to_string());
        }
    }
    let described = emit::described_types(bodies, analysis, tables.fresh_descs);
    let desc_ids: rustc_hash::FxHashMap<crate::ty::Ty, i64> = described
        .iter()
        .enumerate()
        .map(|(i, ty)| (ty.clone(), i as i64))
        .collect();
    let desc_classes: rustc_hash::FxHashMap<i64, String> = described
        .iter()
        .enumerate()
        .filter_map(|(i, ty)| match ty {
            crate::ty::Ty::Class(c) => Some((i as i64, c.clone())),
            _ => None,
        })
        .collect();
    let mut desc_roots: HashSet<i64> = HashSet::default();
    for root_ty in [
        crate::ty::Ty::Str,
        crate::ty::Ty::Dict(std::sync::Arc::new(crate::ty::Ty::Unknown)),
        crate::ty::Ty::Array(std::sync::Arc::new(crate::ty::Ty::Unknown)),
    ] {
        if let Some(&id) = desc_ids.get(&root_ty) {
            desc_roots.insert(id);
        }
    }
    for c in &class_roots {
        if let Some(&id) = desc_ids.get(&crate::ty::Ty::Class(c.clone())) {
            desc_roots.insert(id);
        }
    }
    let global_tys: rustc_hash::FxHashMap<String, crate::ty::Ty> = tables
        .global_types
        .iter()
        .cloned()
        .collect();
    let collect_builtins = |root: &crate::ty::Ty, out: &mut HashSet<crate::ty::Ty>| {
        let mut stack: Vec<crate::ty::Ty> = vec![root.clone()];
        let mut seen_shapes: HashSet<u32> = HashSet::default();
        let mut seen_sums: HashSet<u32> = HashSet::default();
        let mut seen_unions: HashSet<u32> = HashSet::default();
        while let Some(ty) = stack.pop() {
            let inner = ty.inner();
            if crate::ty::builtin(inner).is_some() {
                out.insert(inner.clone());
                continue;
            }
            match inner {
                crate::ty::Ty::Class(c) => {
                    if let Some(base) = crate::own::table::native_base(c) {
                        stack.push(base);
                    }
                }
                crate::ty::Ty::Array(e)
                | crate::ty::Ty::Dict(e)
                | crate::ty::Ty::Set(e)
                | crate::ty::Ty::Iter(e)
                | crate::ty::Ty::Promise(e)
                | crate::ty::Ty::AsyncGen(e)
                | crate::ty::Ty::ReadableStream(e)
                | crate::ty::Ty::StreamReader(e)
                | crate::ty::Ty::StreamController(e)
                | crate::ty::Ty::WritableStream(e)
                | crate::ty::Ty::StreamWriter(e)
                | crate::ty::Ty::TransformController(e)
                | crate::ty::Ty::Statement(e)
                | crate::ty::Ty::PgStatement(e)
                | crate::ty::Ty::RowIter(e)
                | crate::ty::Ty::Group(e)
                | crate::ty::Ty::AsyncLocalStorage(e)
                | crate::ty::Ty::PortEvent(e)
                | crate::ty::Ty::Awaitable(e) => stack.push((**e).clone()),
                crate::ty::Ty::Map(k, v)
                | crate::ty::Ty::TransformStream(k, v)
                | crate::ty::Ty::Worker(k, v)
                | crate::ty::Ty::MessageChannel(k, v)
                | crate::ty::Ty::MessagePort(k, v) => {
                    stack.push((**k).clone());
                    stack.push((**v).clone());
                }
                crate::ty::Ty::Gen(y, r, n) => {
                    stack.push((**y).clone());
                    stack.push((**r).clone());
                    stack.push((**n).clone());
                }
                crate::ty::Ty::Tuple(ts) => {
                    for t in ts.iter() {
                        stack.push(t.clone());
                    }
                }
                crate::ty::Ty::Union(u) => {
                    if seen_unions.insert(*u)
                        && let Some(info) = analysis.unions.get(*u as usize)
                    {
                        for (_, owner) in &info.members {
                            match owner {
                                crate::mir::FieldOwner::Shape(s) => stack.push(crate::ty::Ty::Shape(*s)),
                                crate::mir::FieldOwner::Class(c) => stack.push(crate::ty::Ty::Class(c.clone())),
                                _ => {}
                            }
                        }
                    }
                }
                crate::ty::Ty::Sum(i) => {
                    if seen_sums.insert(*i)
                        && let Some(sum) = analysis.sums.get(*i as usize)
                    {
                        for m in &sum.members {
                            stack.push(m.clone());
                        }
                    }
                }
                crate::ty::Ty::Shape(s) => {
                    if seen_shapes.insert(*s)
                        && let Some(sh) = analysis.shapes.get(*s as usize)
                    {
                        for f in &sh.fields {
                            stack.push(f.ty.clone());
                        }
                    }
                }
                _ => {}
            }
        }
    };
    let dispatch = |concrete: &str, base: &str, slot: u32| -> Option<String> {
        if !crate::infer::Infer::derives_from(analysis, concrete, base) {
            return None;
        }
        let ci = analysis.classes.get(base)?;
        let m = slot.checked_sub(2).and_then(|i| ci.vslots.get(i as usize))?;
        let sub = analysis.classes.get(concrete)?;
        if sub.abstract_members.contains(m) {
            return None;
        }
        analysis.slot_impl(concrete, m)
    };
    let derives = |sub: &str, base: &str| crate::infer::Infer::derives_from(analysis, sub, base);
    let field_ty = |owner: &mir::FieldOwner, index: u32| -> Option<&crate::ty::Ty> {
        let i = index as usize;
        match owner {
            mir::FieldOwner::Class(c) => analysis.classes.get(c)?.fields.get(i).map(|f| &f.ty),
            mir::FieldOwner::Shape(s) | mir::FieldOwner::Tuple(s) => {
                analysis.shapes.get(*s as usize)?.fields.get(i).map(|f| &f.ty)
            }
            mir::FieldOwner::Env(e) => tables.envs.get(*e as usize)?.get(i).map(|s| &s.ty),
            mir::FieldOwner::Frame(f) => frames.get(*f as usize)?.get(i).map(|s| &s.ty),
            _ => None,
        }
    };
    let rt_ret_map = {
        static RT_RETS: std::sync::OnceLock<rustc_hash::FxHashMap<&'static str, Vec<crate::ty::Ty>>> =
            std::sync::OnceLock::new();
        RT_RETS.get_or_init(|| {
            let mut map: rustc_hash::FxHashMap<&'static str, Vec<crate::ty::Ty>> = Default::default();
            for m in crate::api::all() {
                if let crate::api::Lower::Rt(func, _) = m.lower {
                    let ret = (m.ret)(&crate::ty::Ty::Void);
                    if !matches!(ret, crate::ty::Ty::Void | crate::ty::Ty::Num | crate::ty::Ty::Bool | crate::ty::Ty::Str) {
                        map.entry(func).or_default().push(ret);
                    }
                }
            }
            map
        })
    };
    let collect_rt_builtins = |rt_name: &str, out: &mut HashSet<crate::ty::Ty>| {
        if let Some(rets) = rt_ret_map.get(rt_name) {
            for ret in rets {
                collect_builtins(ret, out);
            }
        }
    };
    let reach_in = mir::ReachInput {
        roots: &roots,
        class_roots: &class_roots,
        shape_roots: &shape_roots,
        extra: &extra,
        witnesses: tables.witnesses,
        views: tables.views,
        recasts: tables.recasts,
        desc_ids: &desc_ids,
        desc_classes: &desc_classes,
        desc_roots: &desc_roots,
        global_tys: &global_tys,
        dispatch: &dispatch,
        derives: &derives,
        collect_builtins: &collect_builtins,
        field_ty: &field_ty,
        collect_rt_builtins: &collect_rt_builtins,
    };
    let live = mir::reachable_bodies(bodies, &reach_in);
    let before = bodies.len();
    bodies.retain(|b| live.bodies.contains(b.name.trim_start_matches('@')));
    mir::prune_dead_guards(bodies, &live, &desc_ids, &desc_classes, &derives);
    tables.fn_thunks.retain(|k| wasm_thunks.contains(k) || live.bodies.contains(&format!("ts.{k}.thunk")));
    tables.witnesses.retain(|sym, _| live.bodies.contains(sym.trim_start_matches('@')));
    for table in tables.witnesses.values_mut() {
        if let Some(v) = &table.value
            && !live.bodies.contains(v.trim_start_matches('@'))
        {
            table.value = None;
        }
        for slot in table.entries.iter_mut().chain(&mut table.properties) {
            if let Some(n) = slot
                && !live.bodies.contains(n.trim_start_matches('@'))
            {
                *slot = None;
            }
        }
    }
    {
        let (witnesses, envs) = (&mut *tables.witnesses, tables.envs);
        mir::compact_witness_slots(
            bodies,
            witnesses,
            &live.bound_slots,
            &global_tys,
            &|owner, index| {
                let i = index as usize;
                match owner {
                    mir::FieldOwner::Class(c) => analysis.classes.get(c)?.fields.get(i).map(|f| &f.ty),
                    mir::FieldOwner::Shape(s) | mir::FieldOwner::Tuple(s) => {
                        analysis.shapes.get(*s as usize)?.fields.get(i).map(|f| &f.ty)
                    }
                    mir::FieldOwner::Env(e) => envs.get(*e as usize)?.get(i).map(|s| &s.ty),
                    mir::FieldOwner::Frame(f) => frames.get(*f as usize)?.get(i).map(|s| &s.ty),
                    _ => None,
                }
            },
        );
    }
    tables.views.retain(|view, arms| {
        if !live.bodies.contains(&format!("ts.view.{view}")) {
            return false;
        }
        arms.retain(|arm| live.bodies.contains(arm.table.trim_start_matches('@')));
        true
    });
    tables.recasts.retain(|(from, to), (arms, _)| {
        if !live.bodies.contains(&format!("ts.recast.{from}.{to}")) {
            return false;
        }
        arms.retain(|(src, dst)| {
            live.bodies.contains(src.trim_start_matches('@'))
                && live.bodies.contains(dst.trim_start_matches('@'))
        });
        true
    });
    if phase {
        eprintln!(
            "  {label}: {} ms ({} of {} bodies, {} of {} classes kept)",
            tp.elapsed().as_millis(),
            bodies.len(),
            before,
            live.classes.len(),
            analysis.class_order.len()
        );
    }
    let live_descs: HashSet<crate::ty::Ty> = live
        .descs
        .iter()
        .filter_map(|&id| described.get(id as usize).cloned())
        .collect();
    (live, live_descs)
}

fn body_uses_bigint(body: &mir::Body) -> bool {
    for blk in &body.blocks {
        for stmt in &blk.stmts {
            if let mir::StmtKind::Assign(_, mir::RValue::Call { func: Callee::Runtime(name), .. }) =
                &stmt.kind
                && name.starts_with("ts_bigint_")
            {
                return true;
            }
        }
        if let mir::Term::Call { func: Callee::Runtime(name), .. } = &blk.term
            && name.starts_with("ts_bigint_")
        {
            return true;
        }
    }
    false
}

/// Runs `fold::run` over every body in parallel using deterministic LPT load
/// balancing. Bodies that call `ts_bigint_*` helpers (the only path that can
/// append new entries to `strings`) run serially in exact index order so
/// interned string indices stay bit-for-bit deterministic.
fn fold_bodies_parallel(bodies: &mut Vec<mir::Body>, strings: &mut Vec<String>, ptr_bytes: u64) {
    let n = bodies.len();
    if n < 64 {
        for body in bodies {
            crate::fold::run(body, strings, ptr_bytes);
        }
        return;
    }
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let strings_bytes: usize =
        strings.iter().map(|s| s.len() + std::mem::size_of::<String>()).sum();
    let mem_cap = (64 * 1024 * 1024 / strings_bytes.max(1)).max(1);
    let max_threads = if n > 4096 { 8 } else { 24 };
    let threads = (n / 32).min(cores).min(mem_cap).clamp(1, max_threads);
    if threads <= 1 {
        for body in bodies {
            crate::fold::run(body, strings, ptr_bytes);
        }
        return;
    }

    let mut par_order: Vec<(usize, usize)> = Vec::with_capacity(n);
    let mut seq_indices: Vec<usize> = Vec::new();
    for (i, b) in bodies.iter().enumerate() {
        if body_uses_bigint(b) {
            seq_indices.push(i);
        } else {
            let w: usize = b.blocks.iter().map(|blk| blk.stmts.len() + 2).sum();
            par_order.push((i, w.max(1)));
        }
    }
    if par_order.len() < 64 {
        for body in bodies {
            crate::fold::run(body, strings, ptr_bytes);
        }
        return;
    }
    par_order.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let actual_threads = threads.min(par_order.len());
    let mut slots: Vec<Option<mir::Body>> = bodies.drain(..).map(Some).collect();
    let mut bins: Vec<Vec<(usize, mir::Body)>> =
        std::iter::repeat_with(Vec::new).take(actual_threads).collect();
    let mut loads = vec![0usize; actual_threads];
    for (idx, weight) in par_order {
        let best = loads
            .iter()
            .enumerate()
            .min_by_key(|&(_, &l)| l)
            .map_or(0, |(c, _)| c);
        bins[best].push((idx, slots[idx].take().expect("unique index")));
        loads[best] += weight;
    }

    let initial_len = strings.len();
    let strings_ref: &[String] = strings;
    let worker_results: Vec<Vec<(usize, mir::Body)>> = std::thread::scope(|s| {
        let handles: Vec<_> = bins
            .into_iter()
            .map(|bin| {
                s.spawn(move || {
                    let mut local_strings = strings_ref.to_vec();
                    bin.into_iter()
                        .map(|(idx, mut body)| {
                            crate::fold::run(&mut body, &mut local_strings, ptr_bytes);
                            debug_assert_eq!(local_strings.len(), initial_len);
                            (idx, body)
                        })
                        .collect()
                })
            })
            .collect();
        handles
            .into_iter()
            .map(|h| h.join().expect("parallel fold worker panicked"))
            .collect()
    });
    for group in worker_results {
        for (idx, body) in group {
            slots[idx] = Some(body);
        }
    }
    bodies.extend(slots.into_iter().map(|s| s.expect("body restored")));
    for idx in seq_indices {
        crate::fold::run(&mut bodies[idx], strings, ptr_bytes);
    }
}

/// Owned MIR and metadata detached from `loader::Graph` and `oxc_allocator` so
/// the frontend AST arena can be freed before optimisation, RC, and IR emission.
struct MirArtifacts {
    bodies: Vec<mir::Body>,
    direct: Vec<usize>,
    strings: Vec<String>,
    frames: Vec<Vec<mir::FrameSlot>>,
    envs: Vec<Vec<mir::EnvSlot>>,
    fn_thunks: std::collections::BTreeSet<String>,
    fn_meta: std::collections::BTreeMap<String, build::FnMeta>,
    fn_meta_used: bool,
    witnesses: std::collections::BTreeMap<String, mir::WitnessTable>,
    views: std::collections::BTreeMap<u32, Vec<mir::ViewArm>>,
    recasts: mir::Recasts,
    str_index_used: bool,
    adapted_array_targets: rustc_hash::FxHashSet<crate::ty::Ty>,
    fresh_descs: Vec<crate::ty::Ty>,
    global_types: Vec<(String, crate::ty::Ty)>,
    global_defs: Vec<(String, &'static str, String, bool)>,
    icu: icu::Needs,
    cpu: crate::cpu::Config,
    target_attributes: String,
    napi: Vec<String>,
    has_addons: bool,
    config: crate::config::Build,
    native_groups: Vec<ferrits_support::native_config::ResolvedNativeGroup>,
    native_sym_groups: rustc_hash::FxHashMap<String, usize>,
    native_pkg_deps: Vec<(PathBuf, Vec<PathBuf>)>,
    native_abi_probes: Vec<(usize, Vec<crate::runtime::native::AbiProbeFn>)>,
    tp: std::time::Instant,
    phase: bool,
}

fn build_mir_initial(
    graph: &loader::Graph<'_>,
    analysis: &infer::Analysis,
    phase: bool,
) -> Result<MirArtifacts, Vec<infer::Error>> {
    let tp = std::time::Instant::now();
    let mut b = build::Builder::new(analysis, graph);
    b.declare_globals();
    b.declare_statics();
    // The builder reports each refusal where it meets it, so what comes back
    // of them here has been said already.
    b.announce = true;
    let Ok(mut bodies) = b.build_all() else { return Err(Vec::new()) };
    if phase {
        eprintln!("  build_all: {} ms ({} bodies)", tp.elapsed().as_millis(), bodies.len());
    }
    let global_types = b.global_types();
    // Prune unreachable bodies, dead class guards and dead pure global
    // initialisers BEFORE devirtualisation, storage planning, inlining and
    // counting: dead closures must not become speculative targets in `devirt`,
    // and dead library code need not be analysed or optimised.
    {
        let mut tables = PruneTables {
            fn_thunks: &mut b.fn_thunks,
            views: &mut b.views,
            recasts: &mut b.recasts,
            witnesses: &mut b.witnesses,
            envs: &b.envs,
            global_types: &global_types,
            fresh_descs: &b.fresh_descs,
        };
        let _ = prune_unreachable(&mut bodies, &mut tables, &[], analysis, phase, "reach(pre)");
    }
    bodies.shrink_to_fit();
    llvm_backend::elf_link::trim_heap();
    // What every `ferrits:parallel` body touches, followed through the calls it
    // makes. Here rather than at the call it was lowered from, because that is
    // where the whole program is in hand: a recursive `join` is the shape the
    // fork-join half exists for, and reading only the body itself could not
    // see past its own call.
    // Before the walk, so a call through a closure the builder emitted a name
    // for is one the walk can follow. It used to run inside the counting loop
    // below, which is after this: a `parMap` whose body called a helper bound
    // to a local was refused for naming no body, and it named one all along.
    let global_type_map: rustc_hash::FxHashMap<String, crate::ty::Ty> =
        global_types.iter().cloned().collect();
    let devirt_ctx = devirt::DevirtCtx {
        analysis,
        witnesses: &b.witnesses,
        envs: &b.envs,
        fn_thunks: &b.fn_thunks,
        global_types: &global_type_map,
    };
    let mut direct = devirt::run_whole_program(&mut bodies, &devirt_ctx, false);
    let targets = devirt::targets(&bodies);
    let local_direct: Vec<usize> = crate::mir::par_map_lpt(&mut bodies, 24, |body| {
        devirt::run(body, &targets)
    });
    for (d, l) in direct.iter_mut().zip(local_direct) {
        *d += l;
    }
    drop(targets);
    if let Some(e) = b.check_parallel(&bodies) {
        return Err(vec![e]);
    }
    let global_defs = b.global_defs();
    let (native_groups, native_sym_groups, native_pkg_deps, native_abi_probes) =
        collect_native_metadata(graph, analysis)?;
    let artifacts = MirArtifacts {
        bodies,
        direct,
        strings: std::mem::take(&mut b.strings),
        frames: std::mem::take(&mut b.frames),
        envs: std::mem::take(&mut b.envs),
        fn_thunks: std::mem::take(&mut b.fn_thunks),
        fn_meta: std::mem::take(&mut b.fn_meta),
        fn_meta_used: b.fn_meta_used,
        witnesses: std::mem::take(&mut b.witnesses),
        views: std::mem::take(&mut b.views),
        recasts: std::mem::take(&mut b.recasts),
        str_index_used: b.str_index_used,
        adapted_array_targets: std::mem::take(&mut b.adapted_array_targets),
        fresh_descs: std::mem::take(&mut b.fresh_descs),
        global_types,
        global_defs,
        icu: b.icu.clone(),
        cpu: graph.compilation.cpu.clone(),
        target_attributes: graph.compilation.cpu.function_attributes().unwrap_or_else(|e| fail(&e)),
        napi: napi_link(graph),
        has_addons: !graph.addons.is_empty(),
        config: graph.config.build.clone(),
        native_groups,
        native_sym_groups,
        native_pkg_deps,
        native_abi_probes,
        tp,
        phase,
    };
    drop(b);
    Ok(artifacts)
}

fn finish_mir_and_emit(
    analysis: &infer::Analysis,
    artifacts: MirArtifacts,
    module_name: &str,
    opts: &Options,
    direct_cg: Option<&llvm_backend::CodegenOpts>,
) -> Result<Module, Vec<infer::Error>> {
    let MirArtifacts {
        mut bodies,
        mut direct,
        mut strings,
        mut frames,
        mut envs,
        mut fn_thunks,
        mut fn_meta,
        fn_meta_used,
        mut witnesses,
        mut views,
        mut recasts,
        str_index_used,
        adapted_array_targets,
        fresh_descs,
        global_types,
        global_defs,
        icu,
        cpu,
        target_attributes,
        napi,
        has_addons,
        config,
        native_groups,
        native_sym_groups,
        native_pkg_deps,
        native_abi_probes,
        tp,
        phase,
    } = artifacts;
    let fast_math = opts.fast_math;
    let rc_check = opts.rc_check;
    // Before inlining takes the ramp apart and before the split makes the
    // generator a state machine, either of which leaves nothing to copy; and
    // before counting, which then sees a generator run in place as the
    // ordinary code it is.
    let ts = std::time::Instant::now();
    crate::generators::run(&mut bodies);
    let mutable_fields = crate::facts::mutable_fields(analysis, &bodies);
    crate::forward::run(&mut bodies);
    if phase {
        eprintln!("  gen+fwd: {} ms", ts.elapsed().as_millis());
    }
    let ts = std::time::Instant::now();
    crate::fold::globals(&mut bodies, &mut strings, analysis.target.ptr_bytes);
    ferrits_core::specialize::run(
        &mut bodies,
        &mut envs,
        &mut fn_meta,
        &mut strings,
        analysis.target.ptr_bytes,
    );
    devirt::collapse_mir_adapters(&mut bodies, &envs, analysis.target);
    direct.resize(bodies.len(), 0);
    {
        let global_type_map: rustc_hash::FxHashMap<String, crate::ty::Ty> =
            global_types.iter().cloned().collect();
        let devirt_ctx = devirt::DevirtCtx {
            analysis,
            witnesses: &witnesses,
            envs: &envs,
            fn_thunks: &fn_thunks,
            global_types: &global_type_map,
        };
        for (d, h) in direct.iter_mut().zip(devirt::run_whole_program(&mut bodies, &devirt_ctx, true)) {
            *d += h;
        }
    }
    crate::inline::run(&mut bodies, analysis);
    devirt::collapse_mir_adapters(&mut bodies, &envs, analysis.target);
    llvm_backend::elf_link::trim_heap();
    if phase {
        eprintln!("  inline: {} ms", ts.elapsed().as_millis());
    }
    let ts = std::time::Instant::now();
    fold_bodies_parallel(&mut bodies, &mut strings, analysis.target.ptr_bytes);
    let mut bound_hits = 0usize;
    for (d, h) in direct.iter_mut().zip(devirt::devirt_bound_bodies(&mut bodies, &witnesses)) {
        *d += h;
        bound_hits += h;
    }
    for (d, body) in direct.iter_mut().zip(bodies.iter_mut()) {
        let h = devirt::run_local(body);
        *d += h;
        bound_hits += h;
    }
    let spec_hits = ferrits_core::specialize::run_with_budget(
        &mut bodies,
        &mut envs,
        &mut fn_meta,
        &mut strings,
        analysis.target.ptr_bytes,
        256,
    );
    let mut pass2_devirt_hits = 0usize;
    {
        let global_type_map: rustc_hash::FxHashMap<String, crate::ty::Ty> =
            global_types.iter().cloned().collect();
        let devirt_ctx = devirt::DevirtCtx {
            analysis,
            witnesses: &witnesses,
            envs: &envs,
            fn_thunks: &fn_thunks,
            global_types: &global_type_map,
        };
        if spec_hits > 0 {
            direct.resize(bodies.len(), 0);
            devirt::collapse_mir_adapters(&mut bodies, &envs, analysis.target);
            for (d, h) in direct
                .iter_mut()
                .zip(devirt::run_whole_program(&mut bodies, &devirt_ctx, true))
            {
                *d += h;
                pass2_devirt_hits += h;
            }
        } else {
            for (d, h) in direct
                .iter_mut()
                .zip(devirt::propagate_const_global_closure_trees(&mut bodies, &devirt_ctx))
            {
                *d += h;
                pass2_devirt_hits += h;
            }
        }
        if bound_hits > 0 || spec_hits > 0 || pass2_devirt_hits > 0 {
            crate::inline::run(&mut bodies, analysis);
            devirt::collapse_mir_adapters(&mut bodies, &envs, analysis.target);
            let mut post_tree_hits = 0usize;
            for (d, h) in direct
                .iter_mut()
                .zip(devirt::propagate_const_global_closure_trees(&mut bodies, &devirt_ctx))
            {
                *d += h;
                post_tree_hits += h;
            }
            if post_tree_hits > 0 {
                crate::inline::run(&mut bodies, analysis);
                devirt::collapse_mir_adapters(&mut bodies, &envs, analysis.target);
            }
        }
    }
    crate::fold::globals(&mut bodies, &mut strings, analysis.target.ptr_bytes);
    crate::integer::run(&mut bodies, &strings);
    direct.resize(bodies.len(), 0);
    fold_bodies_parallel(&mut bodies, &mut strings, analysis.target.ptr_bytes);
    llvm_backend::elf_link::trim_heap();
    if phase {
        eprintln!("  fold+int: {} ms", ts.elapsed().as_millis());
    }
    let ts = std::time::Instant::now();
    crate::own::storage::run(&mut bodies, analysis, &mut witnesses, &mut recasts);
    if phase {
        eprintln!("  storage: {} ms", ts.elapsed().as_millis());
    }
    // Before counting, because the spill of a live local into the frame is an
    // ordinary field store and the release pass has to see it as one. That is
    // what makes a dropped task release what it was holding.
    if phase {
        eprintln!("  build mir: {} ms ({} bodies)", tp.elapsed().as_millis(), bodies.len());
    }
    let tc = std::time::Instant::now();
    for body in &mut bodies {
        coro::split(body, &mut frames);
        crate::mir::clear_unreachable(body);
        // Nested finally bodies can branch into a handler also reached by unwinding.
        crate::own::unwind::split_shared_pads(body);
    }
    // What each container slot holds, so a store can release what it replaces.
    // Built after the split, because a coroutine frame grows a slot per local
    // that turns out to live across an `await`.
    if phase {
        eprintln!("  coro: {} ms", tc.elapsed().as_millis());
    }
    let tr = std::time::Instant::now();
    if analysis.arrays_widened.load(std::sync::atomic::Ordering::Relaxed) {
        bodies.iter_mut().for_each(crate::mir::ask_widened_arrays);
    }
    if !adapted_array_targets.is_empty() {
        for body in &mut bodies {
            crate::mir::ask_adapted_arrays(body, &adapted_array_targets);
        }
    }
    let tr_new = std::time::Instant::now();
    let mut program = crate::own::count::Program::new(analysis, &envs, &frames, &global_types, &bodies, &witnesses, mutable_fields);
    let t_prog_new = tr_new.elapsed().as_millis();

    let tr_prep = std::time::Instant::now();
    let rc_workers = if bodies.len() > 8192 { 8 } else { 24 };
    llvm_backend::elf_link::trim_heap();
    let prep_results: Vec<(bool, Option<Vec<verify::Problem>>)> =
        crate::mir::par_map_lpt(&mut bodies, rc_workers, |body| {
            if let Err(problems) = verify::verify(body) {
                return (false, Some(problems));
            }
            crate::facts::hoist_stable_loads(body, &program.facts);
            crate::facts::apply_frozen_facts(body, &program.facts);
            let bt = program.prepare_body(body);
            (bt, None)
        });
    let mut broke_trust = false;
    for (bt, err) in prep_results {
        if let Some(problems) = err {
            for p in &problems {
                eprintln!("ferrits: malformed MIR: {p}");
            }
            std::process::exit(1);
        }
        broke_trust |= bt;
    }
    let t_prep = tr_prep.elapsed().as_millis();

    let tr_inter = std::time::Instant::now();
    let indirect = crate::own::count::indirect_entries(analysis, &bodies, &witnesses);
    program.infer_answers(&bodies, &indirect);
    program.infer_owned_params(&bodies, &indirect);
    drop(indirect);
    let unwinding = may_unwind(analysis, &bodies);
    let t_inter = tr_inter.elapsed().as_millis();

    let tr_cnt = std::time::Instant::now();
    let allow_view_hoist = !crate::facts::program_can_grow_shared(&bodies);
    let rc_stats = std::env::var_os("FERRITS_RC_STATS").is_some();
    if rc_stats {
        let unwinds = |c: &Callee| unwinding.may_unwind(c);
        for (i, body) in bodies.iter_mut().enumerate() {
            crate::own::unwind::prune_non_unwinding(body, &unwinds);
            let r = crate::own::count::count_prepared(body, &program);
            broke_trust |= r.broke_trust;
            crate::own::unwind::finish_unwind_edges(body);
            crate::own::unwind::pin_handler_doubles(body, &unwinds);
            crate::facts::hoist_view_headers(body, &program.effects, allow_view_hoist);
            eprintln!(
                "rc {}: {} dup, {} drop, {} cancelled, {} devirtualised",
                body.name, r.dups, r.drops, r.cancelled, direct.get(i).copied().unwrap_or(0)
            );
            if let Err(problems) = verify::verify(body) {
                for p in &problems {
                    eprintln!("ferrits: reference counting produced malformed MIR: {p}");
                }
                std::process::exit(1);
            }
        }
    } else {
        let cnt_results: Vec<(bool, Option<Vec<verify::Problem>>)> =
            crate::mir::par_map_lpt(&mut bodies, rc_workers, |body| {
                let unwinds = |c: &Callee| unwinding.may_unwind(c);
                crate::own::unwind::prune_non_unwinding(body, &unwinds);
                let r = crate::own::count::count_prepared(body, &program);
                crate::own::unwind::finish_unwind_edges(body);
                crate::own::unwind::pin_handler_doubles(body, &unwinds);
                crate::facts::hoist_view_headers(body, &program.effects, allow_view_hoist);
                if let Err(problems) = verify::verify(body) {
                    return (r.broke_trust, Some(problems));
                }
                (r.broke_trust, None)
            });
        for (bt, err) in cnt_results {
            if let Some(problems) = err {
                for p in &problems {
                    eprintln!("ferrits: reference counting produced malformed MIR: {p}");
                }
                std::process::exit(1);
            }
            broke_trust |= bt;
        }
    }
    let t_cnt = tr_cnt.elapsed().as_millis();
    drop(program);
    drop(unwinding);
    drop(direct);
    if broke_trust {
        crate::own::frames::unseal(&mut bodies);
    }
    if phase {
        eprintln!(
            "  rc+verify: {} ms (prog_new={t_prog_new}, prepare={t_prep}, interproc={t_inter}, count={t_cnt})",
            tr.elapsed().as_millis()
        );
    }
    let guards: Vec<_> = bodies.iter_mut().filter_map(coro::guard).collect();
    bodies.extend(guards);

    // What nothing can reach is not emitted. `build_functions` and
    // `classes_of` walk declarations rather than call sites, so a program
    // importing one member of `node:test` gets the runner, the four reporters
    // and the snapshot store as well, and pays to have every one of them
    // assembled on every build.
    //
    // The roots are the whole of the correctness argument: they are the
    // symbols the module names from outside a body, and the module is what the
    // linker resolves. Everything else is found from them by the walk.
    let (live, mut live_descs) = {
        let mut tables = PruneTables {
            fn_thunks: &mut fn_thunks,
            views: &mut views,
            recasts: &mut recasts,
            witnesses: &mut witnesses,
            envs: &envs,
            global_types: &global_types,
            fresh_descs: &fresh_descs,
        };
        prune_unreachable(&mut bodies, &mut tables, &frames, analysis, phase, "reach")
    };
    drop(global_types);
    bodies.shrink_to_fit();
    llvm_backend::elf_link::trim_heap();

    let t_cmp = std::time::Instant::now();
    let (layout_map, desc_map) = ferrits_core::compact::compact_post_dce(
        &mut bodies,
        analysis,
        &witnesses,
        &mut views,
        &envs,
        &frames,
        &live.classes,
        &live.shapes,
        &mut live_descs,
        &fresh_descs,
    );
    if phase {
        eprintln!(
            "  compact: {} ms (layouts={} -> {}, descs={})",
            t_cmp.elapsed().as_millis(),
            analysis.layout_ids(),
            layout_map.layout_ids(),
            desc_map.desc_types.len(),
        );
    }

    let (active_native_groups, active_abi_probes, browser_hosts) = filter_active_native(
        &bodies,
        &native_groups,
        &native_sym_groups,
        &native_pkg_deps,
        &native_abi_probes,
    );

    let te = std::time::Instant::now();
    let mut e = emit::Emitter::new(analysis, &strings);
    e.target_attributes = target_attributes;
    e.is_elf = !analysis.target.wasm
        && crate::target::Description::resolve(opts.target.as_deref())
            .is_ok_and(|d| d.os == "linux");
    e.layouts = Some(std::sync::Arc::new(layout_map));
    e.compact_descs = Some(std::sync::Arc::new(desc_map.desc_types));

    e.envs = std::sync::Arc::new(envs);
    e.frames = std::sync::Arc::new(frames);
    e.fn_thunks = fn_thunks;
    if fn_meta_used {
        e.fn_meta = fn_meta.into_iter().collect();
    }
    e.witnesses = std::sync::Arc::new(witnesses);
    e.views = std::sync::Arc::new(views);
    e.recasts = std::sync::Arc::new(recasts);
    e.used_str_index = str_index_used;
    e.live_bodies = std::sync::Arc::new(live.bodies);
    e.live_builtins = Some(std::sync::Arc::new(live.builtins));
    e.live_descs = Some(std::sync::Arc::new(live_descs));
    e.fast_math = fast_math;
    e.rc_check = rc_check;
    let tc = std::time::Instant::now();
    e.analyse_cycles(&bodies, &fresh_descs);
    if phase {
        eprintln!("  cycles: {} ms", tc.elapsed().as_millis());
    }
    llvm_backend::elf_link::trim_heap();
    if std::env::var_os("FERRITS_CYCLES").is_some() {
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

    // The wasm modules, compiled before the emitter walks the bodies so that a
    // construct one of them uses and this compiler does not build is an error
    // naming it and the byte it was found at, reported against the `import`
    // that reached it. A wasm binary has no lines, so the caret goes on the
    // specifier. After the cycle analysis, because a multi-value export
    // answers a tuple whose header the emitter tags by what that found.
    let mut wasm = wasm::Emitted::empty();
    let mut wasm_inits = Vec::new();
    if !analysis.wasm.is_empty() {
        let (mem, hdr) = e.wasm_tbaa();
        wasm.ir.push_str(&wasm::preamble());
        let resolve = |file: u32, name: &str| -> Option<(String, infer::FnSig)> {
            let key = analysis.exports.get(file as usize)?.get(name)?.func.clone()?;
            let sig = analysis.fns.get(&key)?.clone();
            Some((key, sig))
        };
        let tuples = |items: &[crate::ty::Ty]| e.tuple_layout(items);
        let mut ids = wasm::TypeIds::default();
        for inst in &analysis.wasm {
            match wasm::module_ir(inst, (&mem, &hdr), &resolve, &tuples, &mut ids) {
                Ok(one) => {
                    wasm.absorb(one);
                    // One instantiated where a file's top level asks for it
                    // is placed by the builder rather than run here.
                    if inst.importer.is_none() {
                        wasm_inits.push(inst.init_symbol());
                    }
                }
                Err(r) => {
                    let (file, lo, hi) = inst.from;
                    return Err(vec![infer::Error::new(
                        file,
                        oxc_span::Span::new(lo, hi),
                        format!("{}: {r}", inst.path),
                    )]);
                }
            }
        }
    }
    e.set_wasm(wasm, wasm_inits);
    e.live_classes = std::sync::Arc::new(live.classes);
    e.live_shapes = Some(std::sync::Arc::new(live.shapes));
    e.globals_of(&global_defs);

    #[cfg(ferrits_has_llvm)]
    if let Some(cg_opts) = direct_cg {
        let drains_loop = emit::drains_loop(&bodies);
        let sets_exit_code = emit::reaches_helper(&bodies, |n| n == "ts_set_exit_code");
        let used_str_char_code_at = emit::reaches_helper(&bodies, |n| n == "ts_str_char_code_at");
        let drains_port = emit::reaches_helper(&bodies, |n| {
            matches!(n, "ts_port_receive_num" | "ts_port_receive_ptr" | "ts_port_has_message")
        });
        let starts_worker_by_value = emit::reaches_helper(&bodies, |n| n == "ts_worker_new_at");
        let builds_unknown = emit::builds_unknown(&bodies);
        let builds_sql_cell = emit::builds_sql_cell(&bodies);
        let has_unported_features = !analysis.wasm.is_empty()
            || has_addons
            || !analysis.regexes.is_empty()
            || !analysis.worklet_modules.is_empty()
            || !analysis.worker_files.is_empty()
            || !analysis.synth_errors.is_empty()
            || !e.witnesses.is_empty()
            || !e.views.is_empty()
            || !e.recasts.is_empty()
            || !e.fn_meta.is_empty()
            || e.used_str_index
            || used_str_char_code_at
            || !e.cyclic.id.is_empty()
            || !analysis.described.is_empty()
            || !fresh_descs.is_empty()
            || !analysis.widened.is_empty()
            || drains_port
            || starts_worker_by_value
            || builds_unknown
            || builds_sql_cell;
        let direct_in = crate::emit_ir::DirectInput {
            analysis,
            strings: &strings,
            bodies: &bodies,
            envs: e.envs.as_slice(),
            fn_thunks: &e.fn_thunks,
            global_defs: &global_defs,
            module_name,
            target_attributes: &e.target_attributes,
            fast_math,
            rc_check,
            drains_loop,
            sets_exit_code,
            has_unported_features,
        };
        if crate::emit_ir::can_emit_direct(&direct_in) {
            let out_dir = cache_root().join("direct");
            let _ = std::fs::create_dir_all(&out_dir);
            let stem = format!("direct-{}", std::process::id());
            match crate::emit_ir::compile_direct_cgus(&direct_in, &out_dir, &stem, cg_opts) {
                Ok((obj_paths, stats, rt_symbols)) => {
                    drop(bodies);
                    drop(e);
                    drop(strings);
                    llvm_backend::elf_link::trim_heap();
                    if phase {
                        eprintln!(
                            "  emit+codegen (direct IRBuilder, {} CGU): {} ms (parse={} us, opt={} ms, emit={} ms)",
                            obj_paths.len(),
                            te.elapsed().as_millis(),
                            stats.parse_us,
                            stats.opt_us / 1000,
                            stats.emit_us / 1000,
                        );
                    }
                    return Ok(Module {
                        cpu,
                        ir: String::new(),
                        direct_objects: obj_paths.into_iter().map(DirectObject).collect(),
                        rt_symbols,
                        icu,
                        napi,
                        config,
                        native_groups: active_native_groups,
                        native_abi_probes: active_abi_probes,
                        browser_hosts,
                    });
                }
                Err(err_msg) => fail(&format!("direct LLVM IRBuilder failed: {err_msg}")),
            }
        }
    }
    #[cfg(not(ferrits_has_llvm))]
    let _ = (direct_cg, has_addons);

    let ir = e.module_consuming(bodies, module_name);
    let mut rt_symbols = e.runtime_symbols();
    drop(e);
    drop(strings);
    llvm_backend::elf_link::trim_heap();
    if !analysis.wasm.is_empty() {
        rt_symbols.push("ts_wasm_trap".to_string());
    }
    if phase {
        eprintln!("  emit: {} ms ({} bytes)", te.elapsed().as_millis(), ir.len());
    }
    Ok(Module {
        cpu,
        ir,
        direct_objects: Vec::new(),
        rt_symbols,
        icu,
        napi,
        config,
        native_groups: active_native_groups,
        native_abi_probes: active_abi_probes,
        browser_hosts,
    })
}

/// Runs compile-time C↔TS ABI verification for all active native groups with
/// `abi-headers` (used by `ferrits check`).
pub fn verify_native(module: &Module, opts: &Options, tc: &Toolchain) {
    if module.native_abi_probes.is_empty() {
        return;
    }
    let build = &module.config;
    let opt = opts
        .opt
        .clone()
        .or_else(|| build.opt.clone())
        .unwrap_or_else(|| if opts.release { "-O3" } else { "-O1" }.to_string());
    let lto = opts.lto.or(build.lto).unwrap_or(if opts.release { Lto::Fat } else { Lto::Off });
    let sanitize = opts.sanitize || opts.tsan;
    let native_opts = crate::runtime::native::NativeBuildOpts {
        opt: &opt,
        lto,
        rc_check: opts.rc_check,
        stats: opts.stats,
        sanitize,
        sanitize_flags: &[],
        cflags_user: &module.cpu.flags,
        tc,
    };
    for (idx, probes) in &module.native_abi_probes {
        if let Some(group) = module.native_groups.get(*idx) {
            crate::runtime::native::verify_native_abi(group, probes, &native_opts);
        }
    }
}

type NativeMetadata = (
    Vec<ferrits_support::native_config::ResolvedNativeGroup>,
    rustc_hash::FxHashMap<String, usize>,
    Vec<(PathBuf, Vec<PathBuf>)>,
    Vec<(usize, Vec<crate::runtime::native::AbiProbeFn>)>,
);

fn collect_native_metadata(
    graph: &loader::Graph<'_>,
    analysis: &infer::Analysis,
) -> Result<NativeMetadata, Vec<infer::Error>> {
    if graph.native_groups.is_empty() {
        return Ok((Vec::new(), rustc_hash::FxHashMap::default(), Vec::new(), Vec::new()));
    }
    // Check for duplicate C symbol names declared across distinct native groups.
    let mut sym_owner: rustc_hash::FxHashMap<&str, (usize, crate::loader::FileId, oxc_span::Span)> =
        rustc_hash::FxHashMap::default();
    let mut errs = Vec::new();
    let mut probes_by_group: std::collections::BTreeMap<
        usize,
        Vec<crate::runtime::native::AbiProbeFn>,
    > = std::collections::BTreeMap::new();

    for (group_idx, file, span, sig) in &analysis.native_decls {
        if sig.refused.is_some() {
            continue;
        }
        if let Some(&(prev_group, _, _)) = sym_owner.get(sig.symbol.as_str()) {
            if prev_group != *group_idx {
                let prev_pkg = graph
                    .native_groups
                    .get(prev_group)
                    .map(|g| g.package_name.as_str())
                    .unwrap_or("unknown");
                let cur_pkg = graph
                    .native_groups
                    .get(*group_idx)
                    .map(|g| g.package_name.as_str())
                    .unwrap_or("unknown");
                errs.push(infer::Error::new(
                    *file,
                    *span,
                    format!(
                        "native C symbol `{}` is declared by both `{prev_pkg}` and `{cur_pkg}`",
                        sig.symbol
                    ),
                ));
                continue;
            }
        } else {
            sym_owner.insert(sig.symbol.as_str(), (*group_idx, *file, *span));
        }

        if graph
            .native_groups
            .get(*group_idx)
            .is_some_and(|g| !g.abi_headers.is_empty())
        {
            let unit = &graph.units[*file as usize];
            let ts_line = line_of_offset(unit.source, span.start as usize);
            let mut c_params: Vec<Vec<String>> = Vec::with_capacity(sig.params.len() + 2);
            for p in &sig.params {
                match p.ty {
                    crate::ty::NativeType::Slice(prim) => {
                        let base = p.ty.c_param_types()[0];
                        let const_ptr = format!("const {base}");
                        let _ = prim;
                        c_params.push(vec![base.to_string(), const_ptr]);
                        c_params.push(vec!["size_t".to_string()]);
                    }
                    crate::ty::NativeType::RawPtr => {
                        c_params.push(vec!["void *".to_string(), "const void *".to_string()]);
                    }
                    other => {
                        for &t in other.c_param_types() {
                            c_params.push(vec![t.to_string()]);
                        }
                    }
                }
            }
            probes_by_group
                .entry(*group_idx)
                .or_default()
                .push(crate::runtime::native::AbiProbeFn {
                    symbol: sig.symbol.clone(),
                    c_ret: sig.ret.c_ret_type().to_string(),
                    c_params,
                    ts_file: unit.path.to_string_lossy().into_owned(),
                    ts_line,
                });
        }
    }
    if !errs.is_empty() {
        return Err(errs);
    }

    let pkg_deps: Vec<(PathBuf, Vec<PathBuf>)> = graph
        .compilation
        .features
        .packages
        .iter()
        .map(|(root, pkg)| {
            let edges: Vec<PathBuf> = pkg.edges.values().cloned().collect();
            (root.clone(), edges)
        })
        .collect();

    let sym_groups: rustc_hash::FxHashMap<String, usize> = sym_owner
        .into_iter()
        .map(|(sym, (g, _, _))| (sym.to_string(), g))
        .collect();

    Ok((
        graph.native_groups.clone(),
        sym_groups,
        pkg_deps,
        probes_by_group.into_iter().collect(),
    ))
}

fn line_of_offset(source: &str, offset: usize) -> u32 {
    let end = offset.min(source.len());
    let mut line = 1u32;
    for b in source.as_bytes()[..end].iter() {
        if *b == b'\n' {
            line += 1;
        }
    }
    line
}

type ActiveNative = (
    Vec<ferrits_support::native_config::ResolvedNativeGroup>,
    Vec<(usize, Vec<crate::runtime::native::AbiProbeFn>)>,
    Vec<(PathBuf, ferrits_support::native_config::BrowserHostSpec)>,
);

fn filter_active_native(
    bodies: &[mir::Body],
    native_groups: &[ferrits_support::native_config::ResolvedNativeGroup],
    native_sym_groups: &rustc_hash::FxHashMap<String, usize>,
    pkg_deps: &[(PathBuf, Vec<PathBuf>)],
    all_probes: &[(usize, Vec<crate::runtime::native::AbiProbeFn>)],
) -> ActiveNative {
    if native_groups.is_empty() {
        return (Vec::new(), Vec::new(), Vec::new());
    }
    // 1. Collect group indices directly reached by surviving Callee::Native calls.
    let mut reached_groups: HashSet<usize> = HashSet::default();
    for body in bodies {
        for block in &body.blocks {
            for stmt in &block.stmts {
                if let mir::StmtKind::Assign(_, mir::RValue::Call { func: Callee::Native(sig), .. })
                | mir::StmtKind::Eval(mir::RValue::Call { func: Callee::Native(sig), .. }) =
                    &stmt.kind
                    && let Some(&g) = native_sym_groups.get(&sig.symbol)
                {
                    reached_groups.insert(g);
                }
            }
            if let mir::Term::Call { func: Callee::Native(sig), .. } = &block.term
                && let Some(&g) = native_sym_groups.get(&sig.symbol)
            {
                reached_groups.insert(g);
            }
        }
    }
    if reached_groups.is_empty() {
        return (Vec::new(), Vec::new(), Vec::new());
    }

    // 2. Include sibling groups in the same package (e.g. vendor C group + shim group)
    //    plus pure-C provider groups (bindings.is_empty()) in transitive package deps.
    let mut active_pkgs: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    for &idx in &reached_groups {
        if let Some(g) = native_groups.get(idx) {
            active_pkgs.insert(g.package_root.clone());
        }
    }
    let deps_map: std::collections::HashMap<&Path, &[PathBuf]> = pkg_deps
        .iter()
        .map(|(k, v)| (k.as_path(), v.as_slice()))
        .collect();
    let mut dep_pkgs: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
    let mut queue: Vec<PathBuf> = active_pkgs.iter().cloned().collect();
    while let Some(pkg) = queue.pop() {
        if let Some(edges) = deps_map.get(pkg.as_path()) {
            for dep in *edges {
                if dep_pkgs.insert(dep.clone()) {
                    queue.push(dep.clone());
                }
            }
        }
    }

    // 3. Compact active groups in original consumer-before-provider order and remap probe indices.
    let mut out_groups = Vec::new();
    let mut remap: rustc_hash::FxHashMap<usize, usize> = rustc_hash::FxHashMap::default();
    let mut browser_hosts = Vec::new();
    for (orig_idx, group) in native_groups.iter().enumerate() {
        let keep = reached_groups.contains(&orig_idx)
            || active_pkgs.contains(&group.package_root)
            || (group.bindings.is_empty() && dep_pkgs.contains(&group.package_root));
        if keep {
            let new_idx = out_groups.len();
            remap.insert(orig_idx, new_idx);
            for bh in &group.browser_hosts {
                browser_hosts.push((group.package_root.clone(), bh.clone()));
            }
            out_groups.push(group.clone());
        }
    }
    let mut out_probes = Vec::new();
    for (orig_idx, probes) in all_probes {
        if let Some(&new_idx) = remap.get(orig_idx) {
            out_probes.push((
                new_idx,
                probes
                    .iter()
                    .map(|p| crate::runtime::native::AbiProbeFn {
                        symbol: p.symbol.clone(),
                        c_ret: p.c_ret.clone(),
                        c_params: p.c_params.clone(),
                        ts_file: p.ts_file.clone(),
                        ts_line: p.ts_line,
                    })
                    .collect(),
            ));
        }
    }
    (out_groups, out_probes, browser_hosts)
}

/// Prebuilds modular runtime component archives into the sysroot.
///
/// Subsequent builds targeting that profile resolve directly from the sysroot
/// with zero external `clang`, `ar`, or `nasm` invocations.
pub fn build_sysroot(
    target: Option<String>,
    opt: Option<String>,
    lto: Option<Lto>,
    release: bool,
    rc_check: bool,
    canvas: bool,
    components: &[Component],
    out_dir: Option<&Path>,
) {
    let tc = Toolchain::select(target);
    let profiles: Vec<(&str, Lto)> = if opt.is_some() || lto.is_some() || release {
        let o = opt.as_deref().unwrap_or(if release { "-O3" } else { "-O1" });
        let l = lto.unwrap_or(if release { Lto::Fat } else { Lto::Off });
        vec![(o, l)]
    } else {
        vec![("-O1", Lto::Off), ("-O3", Lto::Fat)]
    };
    let comps = if components.is_empty() {
        Component::ALL.to_vec()
    } else {
        Component::expand_deps(components, canvas)
    };
    let ttag = crate::runtime::sysroot::target_tag(&tc);
    for (o, l) in profiles {
        let mut cflags = base_cflags(o);
        cflags.extend(tc.arch_flags(&[]));
        if rc_check {
            cflags.push("-DTS_RC_CHECK".into());
        }
        match l {
            Lto::Off => {}
            Lto::Thin => cflags.push("-flto=thin".into()),
            Lto::Fat => cflags.push("-flto".into()),
        }
        let prebuilt = PrebuiltRuntime {
            opt: o,
            lto: l,
            rc_check,
            stats: false,
            canvas,
            fips_module: false,
            sanitize: false,
            custom_cflags: false,
        };
        let t0 = std::time::Instant::now();
        let archives = runtime_objects_for(
            &cflags,
            o,
            false,
            &[],
            false,
            canvas,
            Some(&prebuilt),
            &comps,
            out_dir,
            &tc,
        );
        let lto_str = match l {
            Lto::Off => "off",
            Lto::Thin => "thin",
            Lto::Fat => "fat",
        };
        let mut unique: Vec<&PathBuf> = Vec::new();
        for a in &archives {
            if !unique.contains(&a) {
                unique.push(a);
            }
        }
        let total_kb: u64 = unique
            .iter()
            .filter_map(|p| std::fs::metadata(p).ok().map(|m| m.len() / 1024))
            .sum();
        println!(
            "sysroot [{ttag}] {o} --lto={lto_str}: {} components ({total_kb} KB) in {:.2}s",
            unique.len(),
            t0.elapsed().as_secs_f64(),
        );
    }
    // Copy the ICU data table into `<sysroot>/data/icudt78l.dat` so `Intl`
    // builds resolve directly from the distributed sysroot with zero source unpack.
    let icu_src = crate::runtime::pack::runtime_dir().join("vendor/icu/data/icudt78l.dat");
    if icu_src.is_file() {
        let mut icu_roots = vec![crate::runtime::sysroot::default_sysroot()];
        if let Some(out) = out_dir {
            icu_roots.push(out.to_path_buf());
        }
        for root in icu_roots {
            let dest = root.join("data/icudt78l.dat");
            if !dest.is_file()
                && let Some(parent) = dest.parent()
                && std::fs::create_dir_all(parent).is_ok()
            {
                let _ = std::fs::copy(&icu_src, &dest);
            }
        }
    }
}

/// Native windows use the host's SDL3 library; its platform backend owns the
/// display connection. An `AudioContext` plays through the same library's
/// audio device. Programs that reach neither do not link it.
fn gl_libraries(ir: &str) -> Vec<String> {
    let windows = ir.contains("@ts_window_") || ir.contains("@ts_gpu_canvas") || ir.contains("@ts_audio_device_");
    if windows { sdl_libraries() } else { Vec::new() }
}

/// SDL3 alone, which is what a window and an audio device link.
pub fn sdl_libraries() -> Vec<String> {
    sdl_search_dir().map(|d| format!("-L{}", d.display())).into_iter().chain(["-lSDL3".to_string()]).collect()
}

/// SDL3 and the GL raylib draws through: a library on Linux, four frameworks
/// on a Mac.
pub fn graphics_libraries() -> Vec<String> {
    let gl: Vec<String> = if cfg!(target_os = "macos") {
        ["Cocoa", "IOKit", "CoreVideo", "OpenGL"].iter().flat_map(|f| ["-framework".to_string(), (*f).to_string()]).collect()
    } else {
        vec!["-lGL".to_string()]
    };
    gl.into_iter().chain(sdl_libraries()).collect()
}

/// Where SDL3 is on a Mac, which is Homebrew's prefix rather than anywhere
/// Apple's linker searches: `/opt/homebrew` on Apple silicon, `/usr/local` on
/// Intel, and `HOMEBREW_PREFIX` for a prefix of its own. Elsewhere the
/// library is the system's and the default search finds it.
fn sdl_search_dir() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    std::env::var_os("HOMEBREW_PREFIX")
        .map(PathBuf::from)
        .into_iter()
        .chain(["/opt/homebrew", "/usr/local"].map(PathBuf::from))
        .map(|p| p.join("lib"))
        .find(|d| d.join("libSDL3.dylib").exists())
}

/// Whether this program can open the Skia shim, which is what makes ICU its
/// business: the shim is opened with `RTLD_NOW`, so every symbol it names
/// resolves then rather than when a string is first drawn. Every
/// `ts_canvas_` helper can be the first to open it: a `Path2D` or an
/// `OffscreenCanvas` needs no window.
fn draws_2d(ir: &str) -> bool {
    ir.contains("@ts_canvas_")
}

/// The export list a program that draws in two dimensions needs.
///
/// `libferrits_skia.so` carries no ICU of its own: `skia_use_system_icu` left
/// the twenty-four `ubidi`, `ubrk`, `uloc`, `uscript` and `utext` symbols
/// `SkUnicode` calls undefined, so there is one ICU 78.3 in the process and
/// it is the one this program already carries, sliced to what it reaches.
/// The shim is opened with `RTLD_NOW`, so they have to be published before
/// `dlopen` rather than when a string is first drawn.
///
/// Named prefixes rather than `-rdynamic`, for the reason `napi_link` gives:
/// the whole program in `.dynsym` costs more and publishes everything else
/// besides.
/// The link flags a program's addons and its canvas ask for, with the
/// symbols they publish named by prefix where the linker can do that. zig's
/// cannot, taking `-rdynamic` and nothing narrower, so a cross build publishes
/// the whole program instead: more of `.dynsym`, and the same answer to every
/// `dlsym` the named prefixes would have given.
///
/// Apple's linker spells all three differently, and they are written here in
/// the ELF spelling and translated once rather than at each place that asks.
/// A C symbol carries a leading underscore in Mach-O. An export list is
/// `-exported_symbol`, which takes the same wildcards, and it is also what
/// keeps a symbol LTO would otherwise make private to the executable. And
/// there is no `--as-needed` to switch off: a library is dropped only by
/// `-dead_strip_dylibs`, which `-needed_library` is the exception to.
fn published(tc: &Toolchain, flags: impl Iterator<Item = String>) -> Vec<String> {
    let flags: Vec<String> = flags.collect();
    if !tc.cross() && cfg!(target_os = "macos") {
        let mut needed = false;
        return flags
            .into_iter()
            .filter_map(|f| {
                if f == "-Wl,--no-as-needed" {
                    needed = true;
                    return None;
                }
                if f == "-Wl,--as-needed" {
                    needed = false;
                    return None;
                }
                if let Some(p) = f.strip_prefix("-Wl,--export-dynamic-symbol=") {
                    return Some(format!("-Wl,-exported_symbol,_{p}"));
                }
                if let Some(sym) = f.strip_prefix("-Wl,-u,").or_else(|| f.strip_prefix("-Wl,--undefined=")) {
                    return Some(format!("-Wl,-u,_{sym}"));
                }
                if needed && !f.starts_with('-') {
                    return Some(format!("-Wl,-needed_library,{f}"));
                }
                Some(f)
            })
            .collect();
    }
    if !tc.cross() || !flags.iter().any(|f| f.starts_with("-Wl,--export-dynamic-symbol=")) {
        return flags;
    }
    flags
        .into_iter()
        .filter(|f| !f.starts_with("-Wl,--export-dynamic-symbol="))
        .chain(["-rdynamic".to_string()])
        .collect()
}

fn canvas_link(ir: &str) -> Vec<String> {
    if !draws_2d(ir) {
        return Vec::new();
    }
    let mut out: Vec<String> = ["u_*", "ubidi_*", "ubrk_*", "uloc_*", "uscript_*", "utext_*"]
        .iter()
        .map(|p| format!("-Wl,--export-dynamic-symbol={p}"))
        .collect();
    // Published is not linked. The runtime is one archive and a member is
    // taken only for a symbol already undefined; a program that draws text
    // has none of these undefined, calling them through the shim rather than
    // itself, so without this the export list names symbols the binary does
    // not have and `dlopen` answers `undefined symbol: ubidi_setPara_78`.
    for symbol in SKIA_ICU {
        out.push(format!("-Wl,-u,{symbol}"));
    }
    out
}

/// Every ICU symbol `libferrits_skia.so` leaves undefined.
///
/// Read off the shim rather than reasoned about. A Skia upgrade that reaches
/// one more of ICU is caught by the `canvas` group, which runs a program
/// that opens the shim: the miss is `dlopen` answering `undefined symbol:`
/// and naming it, rather than anything silent.
///
/// ```sh
/// nm --undefined-only libferrits_skia.so | awk '{print $2}' | grep _78$ | sort -u
/// ```
///
/// The suffix is ICU's version, spelled out here the way `icudt78l` is
/// spelled out across the rest of this compiler.
pub const SKIA_ICU: &[&str] = &[
    "ubidi_close_78", "ubidi_getDirection_78", "ubidi_getLength_78", "ubidi_getLevelAt_78",
    "ubidi_openSized_78", "ubidi_reorderVisual_78", "ubidi_setPara_78", "ubrk_clone_78",
    "ubrk_close_78", "ubrk_current_78", "ubrk_first_78", "ubrk_following_78",
    "ubrk_getLocaleByType_78", "ubrk_getRuleStatus_78", "ubrk_next_78", "ubrk_open_78",
    "ubrk_preceding_78", "ubrk_setText_78", "ubrk_setUText_78", "u_errorName_78",
    "u_getIntPropertyValue_78", "u_hasBinaryProperty_78", "u_iscntrl_78", "u_isspace_78",
    "u_isWhitespace_78", "uloc_forLanguageTag_78", "uloc_getDefault_78",
    "uscript_getScript_78", "u_strToUpper_78", "utext_close_78", "utext_openUChars_78",
    "utext_openUTF8_78",
];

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



/// Extracts hot runtime C object members from `libferrits_core.a` into `out_dir`
/// in deterministic priority order so the linker places them immediately before
/// Tier 0 program shards.
fn extract_hot_runtime_objects(
    runtime: &[PathBuf],
    out_dir: &Path,
    include_async: bool,
) -> Vec<PathBuf> {
    const MAGIC: &[u8] = b"!<arch>\n";
    let wanted: &[&str] = if include_async {
        &["core.c.o", "cycle.c.o", "collections.c.o", "async.c.o", "text.c.o"]
    } else {
        &["core.c.o", "cycle.c.o", "collections.c.o", "text.c.o"]
    };
    let Some(core_archive) = runtime
        .iter()
        .rev()
        .find(|p| p.file_name().and_then(|n| n.to_str()) == Some("libferrits_core.a"))
    else {
        return Vec::new();
    };
    let Ok(bytes) = std::fs::read(core_archive) else {
        return Vec::new();
    };
    if !bytes.starts_with(MAGIC) {
        return Vec::new();
    }
    let mut found: Vec<Option<PathBuf>> = vec![None; wanted.len()];
    let mut strtab: Option<&[u8]> = None;
    let mut pos = MAGIC.len();
    let mut created_dir = false;
    while pos + 60 <= bytes.len() {
        if bytes[pos + 58] != b'`' || bytes[pos + 59] != b'\n' {
            break;
        }
        let name_field = &bytes[pos..pos + 16];
        let size_field = &bytes[pos + 48..pos + 58];
        let Ok(size_str) = std::str::from_utf8(size_field) else {
            break;
        };
        let Ok(size) = size_str.trim().parse::<usize>() else {
            break;
        };
        let data_start = pos + 60;
        let Some(data_end) = data_start.checked_add(size) else {
            break;
        };
        if data_end > bytes.len() {
            break;
        }
        let raw_data = &bytes[data_start..data_end];
        pos = data_end + (size & 1);

        let raw_name = std::str::from_utf8(name_field).unwrap_or("").trim_end();
        if raw_name == "/" || raw_name == "/SYM64/" {
            continue;
        }
        if raw_name == "//" {
            strtab = Some(raw_data);
            continue;
        }
        let (member_name, obj_data): (String, &[u8]) =
            if let Some(rest) = raw_name.strip_prefix("#1/") {
                let Ok(nlen) = rest.trim().parse::<usize>() else {
                    continue;
                };
                if nlen > raw_data.len() {
                    continue;
                }
                let name_bytes = &raw_data[..nlen];
                let end = name_bytes.iter().position(|&b| b == 0).unwrap_or(nlen);
                let Ok(s) = std::str::from_utf8(&name_bytes[..end]) else {
                    continue;
                };
                (s.to_string(), &raw_data[nlen..])
            } else if let Some(off_str) = raw_name.strip_prefix('/') {
                let Some(tab) = strtab else { continue };
                let Ok(off) = off_str.trim().parse::<usize>() else {
                    continue;
                };
                if off >= tab.len() {
                    continue;
                }
                let slice = &tab[off..];
                let end = slice
                    .iter()
                    .position(|&b| b == b'/' || b == b'\n')
                    .unwrap_or(slice.len());
                let Ok(s) = std::str::from_utf8(&slice[..end]) else {
                    continue;
                };
                (s.to_string(), raw_data)
            } else {
                (raw_name.trim_end_matches('/').to_string(), raw_data)
            };

        if let Some(slot) = wanted.iter().position(|&w| w == member_name)
            && found[slot].is_none()
        {
            if !created_dir {
                if std::fs::create_dir_all(out_dir).is_err() {
                    return Vec::new();
                }
                created_dir = true;
            }
            let out_path = out_dir.join(wanted[slot]);
            if std::fs::write(&out_path, obj_data).is_ok() {
                found[slot] = Some(out_path);
            }
        }
    }
    found.into_iter().flatten().collect()
}

#[cfg(test)]
mod host_tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn extract_hot_runtime_objects_orders_members_and_respects_async_flag() {
        fn push_ar_member(buf: &mut Vec<u8>, name: &str, data: &[u8]) {
            let len = data.len();
            let hdr = format!("{name:<16}0           0     0     100644  {len:<10}`\n");
            assert_eq!(hdr.len(), 60);
            buf.extend_from_slice(hdr.as_bytes());
            buf.extend_from_slice(data);
            if len & 1 == 1 {
                buf.push(b'\n');
            }
        }

        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("ferrits-hotrt-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();

        let mut ar = b"!<arch>\n".to_vec();
        push_ar_member(&mut ar, "/", b"\0\0\0\0");
        push_ar_member(&mut ar, "//", b"collections.c.o/\n");
        push_ar_member(&mut ar, "other.c.o/", b"other");
        push_ar_member(&mut ar, "text.c.o/", b"TXT");
        push_ar_member(&mut ar, "async.c.o/", b"ASYN");
        push_ar_member(&mut ar, "/0", b"COLL!");
        push_ar_member(&mut ar, "cycle.c.o/", b"CYC");
        push_ar_member(&mut ar, "core.c.o/", b"CORE");

        let archive = dir.join("libferrits_core.a");
        std::fs::write(&archive, &ar).unwrap();

        let sync_objs =
            extract_hot_runtime_objects(std::slice::from_ref(&archive), &dir.join("sync"), false);
        let sync_names: Vec<&str> =
            sync_objs.iter().map(|p| p.file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(sync_names, vec!["core.c.o", "cycle.c.o", "collections.c.o", "text.c.o"]);
        assert_eq!(std::fs::read(&sync_objs[0]).unwrap(), b"CORE");
        assert_eq!(std::fs::read(&sync_objs[2]).unwrap(), b"COLL!");

        let async_objs = extract_hot_runtime_objects(&[archive], &dir.join("async"), true);
        let async_names: Vec<&str> =
            async_objs.iter().map(|p| p.file_name().unwrap().to_str().unwrap()).collect();
        assert_eq!(
            async_names,
            vec!["core.c.o", "cycle.c.o", "collections.c.o", "async.c.o", "text.c.o"]
        );
        assert_eq!(std::fs::read(&async_objs[3]).unwrap(), b"ASYN");

        drop_scratch(&dir);
    }

    #[test]
    fn host_readers_keep_a_complete_module_during_replacement() {
        let nonce = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("ferrits-host-{}-{nonce}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let source = dir.join("source.js");
        let target = dir.join("ferrits.js");
        let old = vec![b'a'; 131_072];
        let new = vec![b'b'; 65_536];
        std::fs::write(&target, &old).unwrap();
        std::fs::write(&source, &new).unwrap();
        let mut reader = std::fs::File::open(&target).unwrap();
        copy_host(&source, &target).unwrap();
        let mut read = Vec::new();
        reader.read_to_end(&mut read).unwrap();
        assert_eq!(read, old);
        assert_eq!(std::fs::read(&target).unwrap(), new);

        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..100 { copy_host(&source, &target).unwrap(); }
                });
            }
            for _ in 0..1_000 { assert_eq!(std::fs::read(&target).unwrap(), new); }
        });
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        drop_scratch(&dir);
    }
}
