mod build;
mod builtins;
mod mir;
mod emit;
mod infer;
mod lower;
mod modules;
mod rc;
mod rt;
mod ty;
mod verify;

use std::path::{Path, PathBuf};
use std::process::Command;

use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_semantic::SemanticBuilder;
use oxc_span::SourceType;

#[derive(PartialEq, Clone, Copy)]
enum Cmd {
    Build,
    Run,
    Check,
    Emit,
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
    let mut use_mir = false;
    let mut use_rc = false;
    let mut rc_check = false;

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
            "--no-lto" => lto = false,
            "--emit-mir" => emit_mir = true,
            "--mir" => use_mir = true,
            "--rc" => {
                use_mir = true;
                use_rc = true;
            }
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
    let source = match std::fs::read_to_string(&input) {
        Ok(s) => s,
        Err(e) => fail(&format!("{}: {e}", input.display())),
    };

    let allocator = Allocator::default();
    let source_type = SourceType::from_path(&input).unwrap_or_else(|_| SourceType::ts());
    let parsed = Parser::new(&allocator, &source, source_type).parse();

    if !parsed.diagnostics.is_empty() {
        for d in &parsed.diagnostics {
            eprintln!("{}: {}", input.display(), d);
        }
        std::process::exit(1);
    }

    let semantic = SemanticBuilder::new().build(&parsed.program).semantic;

    let report = |e: &infer::Error| {
        let (line, col) = line_col(&source, e.span.start as usize);
        eprintln!("{}:{line}:{col}: error: {}", input.display(), e.msg);
        eprintln!("  {}", source.lines().nth(line - 1).unwrap_or("").trim_end());
    };

    let mut analysis = match infer::analyze(
        &parsed.program,
        &semantic,
        infer::Options { strict_f64, unchecked_index },
    ) {
        Ok(a) => a,
        Err(errs) => {
            for e in &errs {
                report(e);
            }
            std::process::exit(1);
        }
    };
    infer::Infer::finish_layouts(&mut analysis);

    if show_repr {
        dump_repr(&analysis, &semantic);
    }

    if emit_mir {
        let mut b = build::Builder::new(&analysis, &semantic);
        b.declare_globals(&parsed.program);
        let named = match b.build_functions(&parsed.program) {
            Ok(v) => v,
            Err(e) => {
                report(&e);
                std::process::exit(1);
            }
        };
        match b.build_main(&parsed.program) {
            Ok(body) => {
                let mut all = named;
                all.push(body);
                all.extend(std::mem::take(&mut b.extra));
                for body in &mut all {
                    if use_rc {
                        rc::insert(body);
                    }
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

    if false {
        let mut b = build::Builder::new(&analysis, &semantic);
        match b.build_main(&parsed.program) {
            Ok(body) => {
                if let Err(problems) = verify::verify(&body) {
                    for p in &problems {
                        eprintln!("tsllvm: malformed MIR: {p}");
                    }
                    std::process::exit(1);
                }
                if let Err(problems) = verify::check_initialised(&body) {
                    for p in &problems {
                        eprintln!("tsllvm: malformed MIR: {p}");
                    }
                    std::process::exit(1);
                }
                for (i, s) in b.strings.iter().enumerate() {
                    println!("str#{i} = {s:?}");
                }
                println!("{body}");
            }
            Err(e) => {
                report(&e);
                std::process::exit(1);
            }
        }
        return;
    }

    let module_name = input.file_name().unwrap().to_string_lossy().to_string();
    let opts = lower::Opts { fast_math };
    // The MIR path is selected explicitly while it grows; the direct-from-AST
    // path stays the default until it passes every suite.
    let ir = if use_mir {
        match build_via_mir(&parsed.program, &semantic, &analysis, &module_name, use_rc) {
            Ok(ir) => ir,
            Err(e) => {
                report(&e);
                std::process::exit(1);
            }
        }
    } else {
        match lower::lower(&parsed.program, &semantic, &analysis, &module_name, opts) {
            Ok(ir) => ir,
            Err(e) => {
                report(&e);
                std::process::exit(1);
            }
        }
    };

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
            let mut p = std::env::temp_dir();
            p.push("tsllvm-cache");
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

    let runtime = locate_runtime();
    let mut cc = Command::new(clang());
    cc.arg(&opt)
        .arg("-Wno-override-module")
        .arg("-fno-math-errno")
        .arg("-Wno-deprecated-declarations");
    if stats {
        cc.arg("-DTS_STATS");
    }
    // Poison a block before it returns to the free list and trap on a count
    // that has gone wrong, so a mistake in the release pass is a crash at the
    // point of the mistake rather than a plausible wrong answer later.
    if rc_check {
        cc.arg("-DTS_RC_CHECK");
    }
    // The runtime is a separate translation unit, so without this every call
    // into it survives as a call. That costs nothing today, where the calls
    // left are large ones like ts_str_replace, but refcounting puts a
    // two-instruction dup and drop on the hot path and those have to inline.
    if lto {
        cc.arg("-flto");
    }
    let status = cc
        .arg(&ll)
        .arg(&runtime)
        .arg("-lm")
        .arg("-o")
        .arg(&exe)
        .status();
    match status {
        Ok(s) if s.success() => {}
        Ok(_) => fail("clang failed to link the module"),
        Err(e) => fail(&format!("could not run clang: {e}")),
    }

    if run {
        let path = if exe.is_absolute() { exe.clone() } else { PathBuf::from(".").join(&exe) };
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
fn dump_repr(a: &infer::Analysis, sem: &oxc_semantic::Semantic<'_>) {
    let mut rows: Vec<(String, &'static str)> = Vec::new();
    for (sym, ty) in &a.var_ty {
        if !ty.is_num() {
            continue;
        }
        let r = a.var_repr.get(sym).copied().unwrap_or(crate::ty::Repr::Int);
        rows.push((
            sem.scoping().symbol_name(*sym).to_string(),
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

fn clang() -> String {
    std::env::var("TSLLVM_CLANG").unwrap_or_else(|_| "clang".into())
}

fn locate_runtime() -> PathBuf {
    let here = Path::new(env!("CARGO_MANIFEST_DIR")).join("runtime/runtime.c");
    if here.exists() {
        return here;
    }
    PathBuf::from("runtime/runtime.c")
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
    tsllvm emit  <file.ts>              print LLVM IR to stdout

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
    --rc          insert reference counting over the MIR (implies --mir)
    --rc-check    trap on a reference counting mistake instead of carrying on
    --mir         compile through the MIR path rather than straight from the
                  AST; the two produce the same program, and this becomes the
                  only path once it passes every suite
    --emit-llvm   same as the `emit` command
    --run         same as the `run` command"
    );
}

/// Build every body, check the graph, then emit. The verifier runs on the way
/// out of the builder because a malformed graph emits happily and misbehaves
/// later, which is much harder to trace back than a failure here.
fn build_via_mir(
    program: &oxc_ast::ast::Program<'_>,
    semantic: &oxc_semantic::Semantic<'_>,
    analysis: &infer::Analysis,
    module_name: &str,
    use_rc: bool,
) -> Result<String, infer::Error> {
    let mut b = build::Builder::new(analysis, semantic);
    b.declare_globals(program);
    let mut bodies = b.build_functions(program)?;
    bodies.extend(b.build_classes(program)?);
    bodies.extend(b.build_spawners(program)?);
    bodies.push(b.build_main(program)?);
    // Lambdas are lifted out of the expressions that made them.
    bodies.extend(std::mem::take(&mut b.extra));
    for body in &mut bodies {
        if let Err(problems) = verify::verify(body) {
            for p in &problems {
                eprintln!("tsllvm: malformed MIR: {p}");
            }
            std::process::exit(1);
        }
        if use_rc {
            let r = rc::insert(body);
            if std::env::var_os("TSLLVM_RC_STATS").is_some() {
                eprintln!(
                    "rc {}: {} dup, {} drop, {} cancelled",
                    body.name, r.dups, r.drops, r.cancelled
                );
            }
            // A pass that produces a malformed graph is caught here rather
            // than at run time, which is the whole reason the verifier exists.
            if let Err(problems) = verify::verify(body) {
                for p in &problems {
                    eprintln!("tsllvm: reference counting produced malformed MIR: {p}");
                }
                std::process::exit(1);
            }
        }
    }
    let strings = b.strings.clone();
    let mut e = emit::Emitter::new(analysis, &strings);
    e.envs = std::mem::take(&mut b.envs);
    e.frames = std::mem::take(&mut b.frames);
    e.fn_thunks = std::mem::take(&mut b.fn_thunks);
    e.globals_of(&b.global_defs());
    Ok(e.module(&bodies, module_name))
}

fn fail(msg: &str) -> ! {
    eprintln!("tsllvm: {msg}");
    std::process::exit(1);
}
