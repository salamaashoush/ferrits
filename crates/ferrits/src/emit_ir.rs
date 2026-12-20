//! Direct MIR to LLVM IR emission via `llvm_backend::ir::Builder` (`LLVMBuilderRef`).
//!
//! Compiles eligible programs straight from MIR into an in-memory `LLVMModuleRef`
//! and runs the New Pass Manager + `TargetMachine` pipeline with `0 us` of text
//! IR formatting or `llvm::parseIR` reparsing. Programs using features not yet
//! ported to this builder cleanly fall back to `emit.rs`.

#![cfg(ferrits_has_llvm)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use llvm_backend::ir::{
    ATTR_FN_INDEX, BasicBlock, Builder, Context, FAST_MATH_ALL, Function, Global, IntPred, Linkage,
    Module, RealPred, ThreadLocalMode, Type, UnnamedAddr, Value,
};

use crate::infer::Analysis;
use crate::mir::*;
use crate::rt;
use crate::ty::{Repr, Ty};

/// Everything `emit_ir` needs from the driver to decide eligibility and compile directly.
pub struct DirectInput<'a> {
    pub analysis: &'a Analysis,
    pub strings: &'a [String],
    pub bodies: &'a [Body],
    pub envs: &'a [Vec<EnvSlot>],
    pub fn_thunks: &'a BTreeSet<String>,
    pub global_defs: &'a [(String, &'static str, String, bool)],
    pub module_name: &'a str,
    pub target_attributes: &'a str,
    pub fast_math: bool,
    pub rc_check: bool,
    pub drains_loop: bool,
    pub sets_exit_code: bool,
    /// True when the program uses module-level features still handled by `emit.rs`
    /// (wasm, napi, regexes, worklets, witnesses, views, recasts, fn_meta,
    /// str_index/char_code_at thunks, cyclic tables, desc_types, errors, unknown/sqlcell).
    pub has_unported_features: bool,
}

/// Checks in a fast linear scan whether every construct in `input` is supported
/// by the direct `LLVMBuilderRef` emitter without approximation.
pub fn can_emit_direct(input: &DirectInput<'_>) -> bool {
    let why = std::env::var_os("FERRITS_DIRECT_IR_WHY").is_some();
    if std::env::var_os("FERRITS_NO_DIRECT_IR").is_some() {
        return false;
    }
    if input.has_unported_features || input.analysis.target.wasm || input.analysis.target.browser {
        if why { eprintln!("direct_ir: has_unported_features={} wasm={} browser={}", input.has_unported_features, input.analysis.target.wasm, input.analysis.target.browser); }
        return false;
    }
    if input.bodies.is_empty() {
        return false;
    }
    for (name, ll, zero, _) in input.global_defs {
        if !matches!(*ll, "i1" | "i8" | "i16" | "i32" | "i64" | "float" | "double" | "ptr")
            || !matches!(zero.as_str(), "0" | "0.0" | "false" | "null" | "zeroinitializer")
        {
            if why { eprintln!("direct_ir: global {name} ll={ll} zero={zero}"); }
            return false;
        }
    }
    for env in input.envs {
        for slot in env {
            if !matches!(slot.ll, "i1" | "i8" | "i16" | "i32" | "i64" | "float" | "double" | "ptr")
                || !ty_supported(input.analysis, &slot.ty)
            {
                if why { eprintln!("direct_ir: env slot ll={} ty={:?}", slot.ll, slot.ty); }
                return false;
            }
        }
    }
    for thunk in input.fn_thunks {
        let Some(sig) = input.analysis.fns.get(thunk) else {
            if why { eprintln!("direct_ir: missing fn_thunk sig {thunk}"); }
            return false;
        };
        if !sig.params.iter().all(|t| ty_supported(input.analysis, t))
            || !ty_supported(input.analysis, &sig.call_result())
        {
            if why { eprintln!("direct_ir: fn_thunk {thunk} unsupported sig"); }
            return false;
        }
    }
    for b in input.bodies {
        if b.is_async
            || b.is_generator
            || b.coroutine.is_some()
            || b.returns_bits
            || b.is_worker
        {
            if why { eprintln!("direct_ir: body {} flags", b.name); }
            return false;
        }
        if !ty_supported(input.analysis, &b.ret.0) {
            if why { eprintln!("direct_ir: body {} ret {:?}", b.name, b.ret.0); }
            return false;
        }
        for (li, d) in b.locals.iter().enumerate() {
            if d.frozen_of.is_some()
                || d.cached_view
                || !ty_supported(input.analysis, &d.ty)
            {
                if why { eprintln!("direct_ir: body {} local _{li} boxed={} cell={} region={:?} drop_flag={:?} frozen={:?} cached_view={} ty={:?}", b.name, d.boxed, d.cell, d.region, d.drop_flag, d.frozen_of, d.cached_view, d.ty); }
                return false;
            }
        }
        for blk in &b.blocks {
            for s in &blk.stmts {
                if !stmt_supported(input.analysis, input.envs, b, &s.kind) {
                    if why { eprintln!("direct_ir: body {} stmt {:?}", b.name, s.kind); }
                    return false;
                }
            }
            if !term_supported(input.analysis, input.envs, b, &blk.term) {
                if why { eprintln!("direct_ir: body {} term {:?}", b.name, blk.term); }
                return false;
            }
        }
    }
    true
}

fn ty_supported(a: &Analysis, ty: &Ty) -> bool {
    let mut visited = HashSet::default();
    ty_supported_rec(a, ty, &mut visited)
}

fn ty_supported_rec(a: &Analysis, ty: &Ty, visited: &mut HashSet<FieldOwner>) -> bool {
    match ty {
        Ty::Num
        | Ty::NumSet(_)
        | Ty::Bool
        | Ty::BoolLit(_)
        | Ty::Str
        | Ty::StrLit(_)
        | Ty::StrSet(_)
        | Ty::Void
        | Ty::Never
        | Ty::Null
        | Ty::Undef
        | Ty::Fn { .. }
        | Ty::Region => true,
        Ty::Opt(inner, _) => ty_supported_rec(a, inner, visited),
        Ty::Array(elem) => ty_supported_rec(a, elem, visited),
        Ty::Shape(id) => {
            let Some(sh) = a.shapes.get(*id as usize) else { return false };
            if crate::infer::shape_presence_words(a, *id) != 0
                || crate::infer::shape_order_slot(a, *id).is_some()
                || crate::infer::shape_log(a, *id).is_some()
                || crate::infer::shape_rest_slot(a, *id).is_some()
            {
                return false;
            }
            if !visited.insert(FieldOwner::Shape(*id)) {
                return true;
            }
            sh.fields.iter().all(|f| ty_supported_rec(a, &f.ty, visited))
        }
        Ty::Class(name) => {
            let Some(info) = a.classes.get(name) else { return false };
            if info.polymorphic
                || info.presence_words != 0
                || info.open
                || crate::infer::Infer::native_of(a, name).is_some()
            {
                return false;
            }
            if !visited.insert(FieldOwner::Class(name.clone())) {
                return true;
            }
            info.fields.iter().all(|f| ty_supported_rec(a, &f.ty, visited))
        }
        _ => false,
    }
}

fn place_supported(a: &Analysis, envs: &[Vec<EnvSlot>], b: &Body, p: &Place) -> bool {
    match p {
        Place::Local(_) | Place::Global(_) => true,
        Place::Cell(l) => b.locals.get(*l as usize).is_some_and(|d| d.boxed || d.cell),
        Place::Field { owner: FieldOwner::Class(c), .. } => {
            a.classes.get(c).is_some_and(|i| !i.polymorphic && i.presence_words == 0 && !i.open)
        }
        Place::Field { owner: FieldOwner::Shape(id), .. } => {
            crate::infer::shape_presence_words(a, *id) == 0
                && crate::infer::shape_order_slot(a, *id).is_none()
                && crate::infer::shape_log(a, *id).is_none()
                && crate::infer::shape_rest_slot(a, *id).is_none()
        }
        Place::Field { owner: FieldOwner::Env(id), index, .. } => {
            envs.get(*id as usize).is_some_and(|slots| (*index as usize) < slots.len())
        }
        Place::Field { owner: FieldOwner::Closure, index, .. } => *index <= 5,
        Place::Index { base, index } => {
            matches!(b.locals[*base as usize].ty.inner(), Ty::Array(e) if ty_supported(a, e))
                && operand_supported(a, envs, b, index)
        }
        _ => false,
    }
}

fn const_supported(a: &Analysis, c: &Const) -> bool {
    match c {
        Const::Int(_)
        | Const::F64(_)
        | Const::Bool(_)
        | Const::Str(_)
        | Const::Null
        | Const::Undef
        | Const::Global(_)
        | Const::FnRef(_) => true,
        Const::ElemOps(t) | Const::AnyOps(t) => ty_supported(a, t),
        _ => false,
    }
}

fn operand_supported(a: &Analysis, envs: &[Vec<EnvSlot>], b: &Body, o: &Operand) -> bool {
    match o {
        Operand::Copy(p) | Operand::Move(p) => place_supported(a, envs, b, p),
        Operand::Const(c) => const_supported(a, c),
    }
}

fn callee_supported(a: &Analysis, envs: &[Vec<EnvSlot>], b: &Body, c: &Callee) -> bool {
    match c {
        Callee::Static(_) | Callee::Runtime(_) => true,
        Callee::Native(sig) => {
            let ok = |t: crate::ty::NativeType| !matches!(
                t,
                crate::ty::NativeType::I64
                    | crate::ty::NativeType::U64
                    | crate::ty::NativeType::Isize
                    | crate::ty::NativeType::Usize
                    | crate::ty::NativeType::RawPtr
            );
            ok(sig.ret) && sig.params.iter().all(|p| ok(p.ty))
        }
        Callee::Intrinsic(name, ret) => {
            matches!(*ret, "double" | "i64" | "i32" | "i1" | "void") && !name.is_empty()
        }
        Callee::Closure(f) => operand_supported(a, envs, b, f),
        Callee::Lambda { closure, .. } => operand_supported(a, envs, b, closure),
        _ => false,
    }
}

fn rvalue_supported(a: &Analysis, envs: &[Vec<EnvSlot>], b: &Body, rv: &RValue) -> bool {
    match rv {
        RValue::Len(o) => !matches!(o.place(), Some(Place::Global(_))) && operand_supported(a, envs, b, o),
        RValue::Use(o)
        | RValue::Unary(_, o)
        | RValue::Cast { val: o, .. }
        | RValue::ToBits(o)
        | RValue::NewCell(o) => operand_supported(a, envs, b, o),
        RValue::FromBits(o, t) | RValue::Box(o, t) | RValue::Unbox(o, t) => {
            operand_supported(a, envs, b, o) && ty_supported(a, t)
        }
        RValue::Load(p) => place_supported(a, envs, b, p),
        RValue::Binary(_, l, r) => operand_supported(a, envs, b, l) && operand_supported(a, envs, b, r),
        RValue::Call { func, args } => {
            callee_supported(a, envs, b, func)
                && args.iter().all(|arg| operand_supported(a, envs, b, arg))
        }
        RValue::Closure { env, env_shape, .. } => {
            envs.get(*env_shape as usize).is_some()
                && env.iter().all(|e| operand_supported(a, envs, b, e))
        }
        RValue::Array { elem, items, .. } => {
            ty_supported(a, elem) && items.iter().all(|it| operand_supported(a, envs, b, it))
        }
        RValue::New { class, args, .. } => {
            ty_supported(a, &Ty::Class(class.clone()))
                && args.iter().all(|arg| operand_supported(a, envs, b, arg))
        }
        RValue::Object { shape, fields, spread, .. } => {
            spread.is_empty()
                && ty_supported(a, &Ty::Shape(*shape))
                && fields.iter().all(|f| operand_supported(a, envs, b, f))
        }
        RValue::ConcatN(parts) | RValue::AppendN(parts) => {
            parts.iter().all(|p| operand_supported(a, envs, b, p))
        }
        _ => false,
    }
}

fn stmt_supported(a: &Analysis, envs: &[Vec<EnvSlot>], b: &Body, s: &StmtKind) -> bool {
    match s {
        StmtKind::Assign(p, rv) => {
            place_supported(a, envs, b, p) && rvalue_supported(a, envs, b, rv)
        }
        StmtKind::Eval(rv) => rvalue_supported(a, envs, b, rv),
        StmtKind::Dup(o) | StmtKind::Drop(o) => {
            !matches!(o.place(), Some(Place::Global(_))) && operand_supported(a, envs, b, o)
        }
        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => true,
    }
}

fn term_supported(a: &Analysis, envs: &[Vec<EnvSlot>], b: &Body, t: &Term) -> bool {
    match t {
        Term::Goto(_) | Term::Unreachable | Term::Resume => true,
        Term::If { cond, .. } => operand_supported(a, envs, b, cond),
        Term::Switch { scrutinee, arms, .. } => {
            operand_supported(a, envs, b, scrutinee)
                && arms.iter().all(|(c, _)| matches!(c, Const::Int(_)))
        }
        Term::Call { func, args, dest, .. } => {
            callee_supported(a, envs, b, func)
                && args.iter().all(|arg| operand_supported(a, envs, b, arg))
                && dest.as_ref().is_none_or(|p| place_supported(a, envs, b, p))
        }
        Term::Throw { value, .. } => operand_supported(a, envs, b, value),
        Term::Return(opt) => opt.as_ref().is_none_or(|o| operand_supported(a, envs, b, o)),
        _ => false,
    }
}

/// Emits MIR directly via `LLVMBuilderRef` into one or more parallel MIR-level
/// Codegen Units (CGUs) and compiles straight to `.o` / `.bc` with zero textual
/// `.ll` formatting or `llvm::parseIR` reparsing.
pub fn compile_direct_cgus(
    input: &DirectInput<'_>,
    out_dir: &Path,
    stem: &str,
    opts: &llvm_backend::CodegenOpts,
) -> Result<(Vec<PathBuf>, llvm_backend::CompileStats, Vec<String>), String> {
    let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
    let n_cgus = if input.bodies.len() >= 64 && cores > 1 {
        (input.bodies.len() / 32).min(cores).clamp(2, 16)
    } else {
        1
    };

    if n_cgus <= 1 {
        let out_path = out_dir.join(format!("{stem}.o"));
        let (stats, rt_symbols) = compile_direct_one(input, None, &out_path, opts)?;
        return Ok((vec![out_path], stats, rt_symbols));
    }

    // Deterministic weighted LPT partitioning of MIR bodies into `n_cgus` CGUs.
    // CGU 0 always owns `main` (entry body) plus module globals and `fn_thunks`.
    let mut weights: Vec<(usize, usize)> = input
        .bodies
        .iter()
        .enumerate()
        .map(|(i, b)| {
            let cost: usize = b.blocks.iter().map(|blk| blk.stmts.len() + 2).sum();
            (i, cost.max(1))
        })
        .collect();
    weights.sort_unstable_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));

    let mut cgu_loads = vec![0usize; n_cgus];
    let mut cgu_sets: Vec<HashSet<usize>> =
        std::iter::repeat_with(HashSet::default).take(n_cgus).collect();
    for (idx, cost) in weights {
        let target = if input.bodies[idx].is_entry {
            0
        } else {
            cgu_loads
                .iter()
                .enumerate()
                .min_by_key(|&(_, &w)| w)
                .map_or(0, |(c, _)| c)
        };
        cgu_sets[target].insert(idx);
        cgu_loads[target] += cost;
    }

    let native_classes = crate::own::table::native_classes_handle();
    type CguOutput = (PathBuf, llvm_backend::CompileStats, Vec<String>);
    let results: Vec<Result<CguOutput, String>> = std::thread::scope(|s| {
            let handles: Vec<_> = cgu_sets
                .iter()
                .enumerate()
                .map(|(cgu_idx, owned)| {
                    let out_path = out_dir.join(format!("{stem}.cgu{cgu_idx}.o"));
                    let nc = std::sync::Arc::clone(&native_classes);
                    s.spawn(move || {
                        crate::own::table::with_native_classes(nc, || {
                            let (st, syms) = compile_direct_one(
                                input,
                                Some((cgu_idx, owned)),
                                &out_path,
                                opts,
                            )?;
                            Ok((out_path, st, syms))
                        })
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().map_err(|_| "direct MIR-CGU worker thread panicked".to_string())?)
                .collect()
        });

    let mut paths = Vec::with_capacity(n_cgus);
    let mut total_stats = llvm_backend::CompileStats::default();
    let mut all_syms: Vec<String> = Vec::new();
    for res in results {
        let (p, st, syms) = res?;
        paths.push(p);
        total_stats.parse_us += st.parse_us;
        total_stats.opt_us = total_stats.opt_us.max(st.opt_us);
        total_stats.emit_us = total_stats.emit_us.max(st.emit_us);
        all_syms.extend(syms);
    }
    all_syms.sort();
    all_syms.dedup();
    Ok((paths, total_stats, all_syms))
}

/// Emits MIR directly via `LLVMBuilderRef` and compiles straight to `out_path`
/// (native `.o` or LTO `.bc`) with zero textual `.ll` formatting or parsing.
pub fn compile_direct(
    input: &DirectInput<'_>,
    out_path: &Path,
    opts: &llvm_backend::CodegenOpts,
) -> Result<(llvm_backend::CompileStats, Vec<String>), String> {
    compile_direct_one(input, None, out_path, opts)
}

fn compile_direct_one(
    input: &DirectInput<'_>,
    cgu: Option<(usize, &HashSet<usize>)>,
    out_path: &Path,
    opts: &llvm_backend::CodegenOpts,
) -> Result<(llvm_backend::CompileStats, Vec<String>), String> {
    let ctx = Context::new();
    let mod_name = match cgu {
        Some((idx, _)) => format!("{}.cgu{idx}", input.module_name),
        None => input.module_name.to_string(),
    };
    let module = ctx.create_module(&mod_name);
    let b = ctx.create_builder();
    let rt_symbols = {
        let mut emitter = DirectEmitter::new(input, cgu, &ctx, &module, &b);
        emitter.emit_all();
        let mut syms: Vec<String> = emitter.rt_fns.keys().map(|s| (*s).to_string()).collect();
        syms.extend(emitter.eops_globals.keys().map(|s| (*s).to_string()));
        syms.sort();
        syms.dedup();
        syms
    };
    if cfg!(debug_assertions) || std::env::var_os("FERRITS_VERIFY_DIRECT_IR").is_some() {
        module.verify()?;
    }
    ctx.set_discard_value_names(true);
    let stats = module.compile(out_path, opts)?;
    Ok((stats, rt_symbols))
}

/// Emits MIR directly via `LLVMBuilderRef` and prints textual LLVM IR via
/// `LLVMPrintModuleToString` (for `--emit llvm-ir` or testing).
pub fn emit_direct_text(input: &DirectInput<'_>) -> Result<String, String> {
    let ctx = Context::new();
    let module = ctx.create_module(input.module_name);
    let b = ctx.create_builder();
    {
        let mut emitter = DirectEmitter::new(input, None, &ctx, &module, &b);
        emitter.emit_all();
    }
    module.verify()?;
    Ok(module.print_to_string())
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ScalarTy {
    Void,
    I1,
    I8,
    I16,
    I32,
    I64,
    F32,
    F64,
    Ptr,
}

impl ScalarTy {
    fn from_ll(ll: &str) -> Self {
        match ll {
            "void" => Self::Void,
            "i1" => Self::I1,
            "i8" => Self::I8,
            "i16" => Self::I16,
            "i32" => Self::I32,
            "i64" => Self::I64,
            "float" => Self::F32,
            "double" => Self::F64,
            "ptr" => Self::Ptr,
            other => unreachable!("unsupported scalar LLVM type in emit_ir: {other}"),
        }
    }

    fn to_llvm<'ctx>(self, ctx: &'ctx Context) -> Type<'ctx> {
        match self {
            Self::Void => ctx.void_ty(),
            Self::I1 => ctx.i1_ty(),
            Self::I8 => ctx.i8_ty(),
            Self::I16 => ctx.i16_ty(),
            Self::I32 => ctx.i32_ty(),
            Self::I64 => ctx.i64_ty(),
            Self::F32 => ctx.f32_ty(),
            Self::F64 => ctx.f64_ty(),
            Self::Ptr => ctx.ptr_ty(),
        }
    }
}

struct DirectEmitter<'a, 'ctx> {
    in_: &'a DirectInput<'a>,
    cgu: Option<(usize, &'a HashSet<usize>)>,
    ctx: &'ctx Context,
    m: &'a Module<'ctx>,
    b: &'a Builder<'ctx>,

    ts_string_ty: Type<'ctx>,
    ts_array_ty: Type<'ctx>,
    ts_elem_ops_ty: Type<'ctx>,
    ts_closure_ty: Type<'ctx>,
    eh_pair_ty: Type<'ctx>,
    null_blk_ty: Type<'ctx>,
    null_blk: Global<'ctx>,
    bool_box_ty: Type<'ctx>,
    bool_box: Global<'ctx>,

    str_globals: Vec<Global<'ctx>>,
    str_data_globals: Vec<Global<'ctx>>,
    shape_tys: Vec<Type<'ctx>>,
    env_tys: Vec<Type<'ctx>>,
    class_tys: HashMap<String, Type<'ctx>>,
    global_vars: HashMap<String, (Global<'ctx>, ScalarTy)>,
    fn_sigs: HashMap<String, (Function<'ctx>, Type<'ctx>, ScalarTy, Vec<ScalarTy>)>,
    rt_fns: HashMap<&'static str, (Function<'ctx>, Type<'ctx>, ScalarTy, Vec<ScalarTy>)>,
    eops_globals: HashMap<&'static str, Global<'ctx>>,
    custom_eops: HashMap<FieldOwner, Global<'ctx>>,
    drop_helpers: HashMap<FieldOwner, Function<'ctx>>,
    pending_drops: Vec<FieldOwner>,
    fin_helpers: HashMap<FieldOwner, Function<'ctx>>,
    pending_fins: Vec<FieldOwner>,
    static_closures: HashMap<String, Global<'ctx>>,
    personality_fn: Option<Function<'ctx>>,
    personality_used: bool,
    target_attrs: Vec<(String, String)>,
    cur_entry_bb: Option<BasicBlock<'ctx>>,
    cur_bb: Option<BasicBlock<'ctx>>,
    cur_eh_slot: Option<Value<'ctx>>,
    into_region: Option<Value<'ctx>>,
    region_closed: bool,
}

impl<'a, 'ctx> DirectEmitter<'a, 'ctx> {
    fn new(
        in_: &'a DirectInput<'a>,
        cgu: Option<(usize, &'a HashSet<usize>)>,
        ctx: &'ctx Context,
        m: &'a Module<'ctx>,
        b: &'a Builder<'ctx>,
    ) -> Self {
        let i32_t = ctx.i32_ty();
        let i64_t = ctx.i64_ty();
        let i8_t = ctx.i8_ty();
        let ptr_t = ctx.ptr_ty();

        // %TsString = type { i32, i32, i64, ptr, ptr, ptr, i64, i32, i32 }
        let ts_string_ty = ctx.named_struct_ty("TsString");
        ctx.set_struct_body(
            ts_string_ty,
            &[i32_t, i32_t, i64_t, ptr_t, ptr_t, ptr_t, i64_t, i32_t, i32_t],
            false,
        );

        // %TsArray = type { i32, i32, i64, i64, i64, ptr, ptr, ptr }
        let ts_array_ty = ctx.named_struct_ty("TsArray");
        ctx.set_struct_body(
            ts_array_ty,
            &[i32_t, i32_t, i64_t, i64_t, i64_t, ptr_t, ptr_t, ptr_t],
            false,
        );

        // %TsElemOps = type { ptr, ptr, i32, i32, i64, i64 }
        let ts_elem_ops_ty = ctx.named_struct_ty("TsElemOps");
        ctx.set_struct_body(ts_elem_ops_ty, &[ptr_t, ptr_t, i32_t, i32_t, i64_t, i64_t], false);

        // %TsClosure = type { ptr, ptr, ptr, ptr, ptr, i64 }
        let ts_closure_ty = ctx.named_struct_ty("TsClosure");
        ctx.set_struct_body(ts_closure_ty, &[ptr_t, ptr_t, ptr_t, ptr_t, ptr_t, i64_t], false);

        let eh_pair_ty = ctx.struct_ty(&[ptr_t, i32_t], false);

        // @ts.null.blk = internal unnamed_addr global { [8 x i8], %TsString } zeroinitializer, align 16
        let null_blk_ty = ctx.struct_ty(&[ctx.array_ty(i8_t, 8), ts_string_ty], false);
        let null_blk = m
            .add_global(null_blk_ty, "ts.null.blk")
            .set_linkage(Linkage::Internal)
            .set_unnamed_addr(UnnamedAddr::Global)
            .set_alignment(16)
            .set_initializer(ctx.const_null(null_blk_ty));

        // @ts.bool.box = private unnamed_addr constant [2 x { i32, i32, i64 }]
        let box_slot_ty = ctx.struct_ty(&[i32_t, i32_t, i64_t], false);
        let bool_box_ty = ctx.array_ty(box_slot_ty, 2);
        let bool_box_init = ctx.const_array(
            box_slot_ty,
            &[
                ctx.const_struct(&[ctx.const_i32(0), ctx.const_i32(0), ctx.const_i64(0)], false),
                ctx.const_struct(&[ctx.const_i32(0), ctx.const_i32(0), ctx.const_i64(1)], false),
            ],
        );
        let bool_box = m
            .add_global(bool_box_ty, "ts.bool.box")
            .set_linkage(Linkage::Private)
            .set_unnamed_addr(UnnamedAddr::Global)
            .set_constant(true)
            .set_alignment(8)
            .set_initializer(bool_box_init);

        let target_attrs = parse_target_attrs(in_.target_attributes);

        Self {
            in_,
            cgu,
            ctx,
            m,
            b,
            ts_string_ty,
            ts_array_ty,
            ts_elem_ops_ty,
            ts_closure_ty,
            eh_pair_ty,
            null_blk_ty,
            null_blk,
            bool_box_ty,
            bool_box,
            str_globals: Vec::with_capacity(in_.strings.len()),
            str_data_globals: Vec::with_capacity(in_.strings.len()),
            shape_tys: Vec::with_capacity(in_.analysis.shapes.len()),
            env_tys: Vec::with_capacity(in_.envs.len()),
            class_tys: HashMap::default(),
            global_vars: HashMap::default(),
            fn_sigs: HashMap::default(),
            rt_fns: HashMap::default(),
            eops_globals: HashMap::default(),
            custom_eops: HashMap::default(),
            drop_helpers: HashMap::default(),
            pending_drops: Vec::new(),
            fin_helpers: HashMap::default(),
            pending_fins: Vec::new(),
            static_closures: HashMap::default(),
            personality_fn: None,
            personality_used: false,
            target_attrs,
            cur_entry_bb: None,
            cur_bb: None,
            cur_eh_slot: None,
            into_region: None,
            region_closed: false,
        }
    }

    fn is_primary_cgu(&self) -> bool {
        self.cgu.is_none_or(|(idx, _)| idx == 0)
    }

    fn owns_body(&self, idx: usize) -> bool {
        self.cgu.is_none_or(|(_, owned)| owned.contains(&idx))
    }

    fn helper_linkage(&self) -> Linkage {
        if self.cgu.is_some() { Linkage::LinkOnceOdr } else { Linkage::Internal }
    }

    fn personality(&mut self) -> Function<'ctx> {
        self.personality_used = true;
        if let Some(f) = self.personality_fn {
            return f;
        }
        let fn_ty = self.ctx.fn_ty(self.ctx.i32_ty(), &[], true);
        let f = self.m.get_or_add_function("tsi_personality", fn_ty);
        self.personality_fn = Some(f);
        f
    }

    fn null_value(&self) -> Value<'ctx> {
        self.ctx.const_inbounds_gep(
            self.null_blk_ty,
            self.null_blk.as_value(),
            &[self.ctx.const_i32(0), self.ctx.const_i32(1)],
        )
    }

    fn apply_fn_attrs(&self, func: Function<'ctx>, nounwind: bool, cold: bool, optsize: bool) {
        if nounwind {
            self.ctx.add_enum_attr(func, ATTR_FN_INDEX, "nounwind", 0);
        } else {
            // `uwtable(async)` matches `#1` in `emit.rs` so unwinding traverses the frame.
            self.ctx.add_enum_attr(func, ATTR_FN_INDEX, "uwtable", 2);
        }
        if cold {
            self.ctx.add_enum_attr(func, ATTR_FN_INDEX, "cold", 0);
        }
        if optsize {
            self.ctx.add_enum_attr(func, ATTR_FN_INDEX, "optsize", 0);
        }
        for (k, v) in &self.target_attrs {
            self.ctx.add_str_attr(func, ATTR_FN_INDEX, k, v);
        }
    }

    fn emit_all(&mut self) {
        if self.is_primary_cgu() {
            self.emit_desc_stubs();
        }
        self.emit_strings();
        self.emit_types();
        self.emit_globals();
        self.declare_bodies();
        self.emit_fn_thunks();
        for (idx, body) in self.in_.bodies.iter().enumerate() {
            if self.owns_body(idx) {
                self.emit_body(body);
            }
        }
        // Emit generated drop & region-finalize helpers until fixpoint.
        loop {
            if let Some(owner) = self.pending_drops.pop() {
                self.emit_drop_helper(&owner);
            } else if let Some(owner) = self.pending_fins.pop() {
                self.emit_fin_helper(&owner);
            } else {
                break;
            }
        }
        if self.is_primary_cgu() && (self.in_.drains_loop || self.personality_used) {
            self.emit_protect_body();
        }
    }

    fn emit_protect_body(&mut self) {
        let ptr_t = self.ctx.ptr_ty();
        let void_t = self.ctx.void_ty();
        let fn_ty = self.ctx.fn_ty(void_t, &[ptr_t, ptr_t, ptr_t], false);
        let func = self.m.add_function("tsi_protect", fn_ty);
        self.apply_fn_attrs(func, false, false, false);
        let pers = self.personality();
        func.set_personality(pers);

        let entry = self.ctx.append_block(func, "entry");
        let ok = self.ctx.append_block(func, "ok");
        let pad = self.ctx.append_block(func, "pad");

        let body_fn = func.param(0);
        let cleanup_fn = func.param(1);
        let arg = func.param(2);
        let cb_ty = self.ctx.fn_ty(void_t, &[ptr_t], false);

        self.b.position_at_end(entry);
        self.b.invoke(cb_ty, body_fn, &[arg], ok, pad);

        self.b.position_at_end(ok);
        self.b.call(cb_ty, cleanup_fn, &[arg]);
        self.b.ret_void();

        self.b.position_at_end(pad);
        let lp = self.b.landing_pad(self.eh_pair_ty, Some(pers), 0);
        lp.set_cleanup(true);
        self.b.call(cb_ty, cleanup_fn, &[arg]);
        self.b.resume(lp);
    }

    fn emit_fn_thunks(&mut self) {
        let thunks: Vec<String> = self.in_.fn_thunks.iter().cloned().collect();
        for name in thunks {
            let Some(sig) = self.in_.analysis.fns.get(&name).cloned() else { continue };
            let ptr_t = self.ctx.ptr_ty();
            let i64_t = self.ctx.i64_ty();
            let f64_t = self.ctx.f64_ty();

            let mut decl_tys: Vec<Type<'ctx>> = vec![ptr_t];
            let mut decl_sts: Vec<ScalarTy> = vec![ScalarTy::Ptr];
            if sig.receiver.is_some() {
                decl_tys.push(ptr_t);
                decl_sts.push(ScalarTy::Ptr);
            }
            for ty in &sig.params {
                let st = if ty.is_num() { ScalarTy::F64 } else { ScalarTy::from_ll(ty.ll()) };
                decl_tys.push(st.to_llvm(self.ctx));
                decl_sts.push(st);
            }
            decl_tys.push(i64_t);
            decl_sts.push(ScalarTy::I64);

            let ret_ty_ast = sig.call_result();
            let ret_outer_st = if ret_ty_ast.is_num() {
                ScalarTy::F64
            } else {
                ScalarTy::from_ll(ret_ty_ast.ll_ret())
            };
            let thunk_ty = self.ctx.fn_ty(ret_outer_st.to_llvm(self.ctx), &decl_tys, false);
            let thunk_name = format!("ts.{name}.thunk");
            let thunk_fn = self.m.add_function(&thunk_name, thunk_ty);
            if self.cgu.is_some() {
                thunk_fn.set_linkage(Linkage::External);
            } else {
                thunk_fn.set_linkage(Linkage::Internal);
            }
            self.fn_sigs.insert(thunk_name.clone(), (thunk_fn, thunk_ty, ret_outer_st, decl_sts));
            if !self.is_primary_cgu() {
                continue;
            }
            self.apply_fn_attrs(thunk_fn, false, false, false);

            let sym = sig.ll_name.trim_start_matches('@');
            let Some((callee_fn, callee_ty, callee_ret_st, callee_param_sts)) =
                self.fn_sigs.get(sym).cloned()
            else {
                continue;
            };
            let entry = self.ctx.append_block(thunk_fn, "entry");
            self.b.position_at_end(entry);
            let mut call_args: Vec<Value<'ctx>> = Vec::new();
            let mut p_idx = 1u32;
            if sig.receiver.is_some() {
                call_args.push(thunk_fn.param(p_idx));
                p_idx += 1;
            }
            for (i, (ty, &repr)) in sig.params.iter().zip(&sig.param_repr).enumerate() {
                let raw = thunk_fn.param(p_idx);
                p_idx += 1;
                if ty.is_num() && repr == Repr::Int {
                    call_args.push(self.b.fptosi(raw, i64_t));
                } else {
                    let want = callee_param_sts.get(call_args.len()).copied().unwrap_or(ScalarTy::Ptr);
                    let got = if ty.is_num() { ScalarTy::F64 } else { ScalarTy::from_ll(ty.ll()) };
                    let _ = i;
                    call_args.push(self.coerce(raw, got, want));
                }
            }
            if sig.takes_argc() {
                call_args.push(thunk_fn.param(p_idx));
            }
            let res = self.b.call(callee_ty, callee_fn.as_value(), &call_args);
            if ret_outer_st == ScalarTy::Void {
                self.b.ret_void();
            } else if ret_ty_ast.is_num() && callee_ret_st == ScalarTy::I64 {
                self.b.ret(self.b.sitofp(res, f64_t));
            } else {
                self.b.ret(self.coerce(res, callee_ret_st, ret_outer_st));
            }
        }
    }

    fn emit_desc_stubs(&mut self) {
        let i32_t = self.ctx.i32_ty();
        let ptr_t = self.ctx.ptr_ty();
        let empty_arr_t = self.ctx.array_ty(ptr_t, 0);
        self.m
            .add_global(i32_t, "tsi_desc_count")
            .set_constant(true)
            .set_initializer(self.ctx.const_i32(0));
        self.m
            .add_global(empty_arr_t, "tsi_desc_ops")
            .set_constant(true)
            .set_initializer(self.ctx.const_array(ptr_t, &[]));

        // `i64 @tsi_desc_resolve(ptr %value, i64 %id) { ret i64 0 }`
        let i64_t = self.ctx.i64_ty();
        let res_ty = self.ctx.fn_ty(i64_t, &[ptr_t, i64_t], false);
        let res_fn = self.m.add_function("tsi_desc_resolve", res_ty);
        self.apply_fn_attrs(res_fn, true, false, false);
        let bb = self.ctx.append_block(res_fn, "entry");
        self.b.position_at_end(bb);
        self.b.ret(self.ctx.const_i64(0));

        // `ptr @tsi_desc_identity(ptr %value, i64 %id) { ret ptr %value }`
        let id_ty = self.ctx.fn_ty(ptr_t, &[ptr_t, i64_t], false);
        let id_fn = self.m.add_function("tsi_desc_identity", id_ty);
        self.apply_fn_attrs(id_fn, true, false, false);
        let bb = self.ctx.append_block(id_fn, "entry");
        self.b.position_at_end(bb);
        self.b.ret(id_fn.param(0));

        // `i32 @tsi_desc_assignable(i64 %got, i64 %want) { ret i32 (got == want) }`
        let asg_ty = self.ctx.fn_ty(i32_t, &[i64_t, i64_t], false);
        let asg_fn = self.m.add_function("tsi_desc_assignable", asg_ty);
        self.apply_fn_attrs(asg_fn, true, false, false);
        let bb = self.ctx.append_block(asg_fn, "entry");
        self.b.position_at_end(bb);
        let eq = self.b.icmp(IntPred::Eq, asg_fn.param(0), asg_fn.param(1));
        let res = self.b.zext(eq, i32_t);
        self.b.ret(res);

        // `i32 @tsi_ops_is_error(ptr %ops) { ret i32 0 }`
        let err_ty = self.ctx.fn_ty(i32_t, &[ptr_t], false);
        let err_fn = self.m.add_function("tsi_ops_is_error", err_ty);
        self.apply_fn_attrs(err_fn, true, false, false);
        let bb = self.ctx.append_block(err_fn, "entry");
        self.b.position_at_end(bb);
        self.b.ret(self.ctx.const_i32(0));
    }

    fn emit_strings(&mut self) {
        let i8_t = self.ctx.i8_ty();
        let null_ptr = self.ctx.const_null_ptr();
        for (i, s) in self.in_.strings.iter().enumerate() {
            let (bytes, units) = crate::ty::wtf8(s);
            let data_ty = self.ctx.array_ty(i8_t, (bytes.len() + 1) as u64);
            let data_val = self.ctx.const_bytes(&bytes, true);
            let data_gv = self
                .m
                .add_global(data_ty, &format!(".sdata.{i}"))
                .set_linkage(Linkage::Private)
                .set_unnamed_addr(UnnamedAddr::Global)
                .set_constant(true)
                .set_initializer(data_val);

            let hash = crate::emit::str_hash(&bytes) as i32;
            let str_init = self.ctx.const_named_struct(
                self.ts_string_ty,
                &[
                    self.ctx.const_i32(0),
                    self.ctx.const_i32(0),
                    self.ctx.const_i64(bytes.len() as i64),
                    data_gv.as_value(),
                    null_ptr,
                    null_ptr,
                    self.ctx.const_i64(units as i64),
                    self.ctx.const_i32(hash),
                    self.ctx.const_i32(0),
                ],
            );
            let str_gv = self
                .m
                .add_global(self.ts_string_ty, &format!(".str.{i}"))
                .set_linkage(Linkage::Private)
                .set_unnamed_addr(UnnamedAddr::Global)
                .set_constant(true)
                .set_alignment(16)
                .set_initializer(str_init);
            self.str_globals.push(str_gv);
            self.str_data_globals.push(data_gv);
        }
    }

    fn emit_types(&mut self) {
        for (i, sh) in self.in_.analysis.shapes.iter().enumerate() {
            let st = self.ctx.named_struct_ty(&format!("S.{i}"));
            let fields: Vec<Type<'ctx>> = sh
                .fields
                .iter()
                .map(|f| ScalarTy::from_ll(f.ty.ll_held(f.repr)).to_llvm(self.ctx))
                .collect();
            self.ctx.set_struct_body(st, &fields, false);
            self.shape_tys.push(st);
        }
        for (i, env) in self.in_.envs.iter().enumerate() {
            let st = self.ctx.named_struct_ty(&format!("Env.{i}"));
            let fields: Vec<Type<'ctx>> = if env.is_empty() {
                vec![self.ctx.i8_ty()]
            } else {
                env.iter().map(|s| ScalarTy::from_ll(s.ll).to_llvm(self.ctx)).collect()
            };
            self.ctx.set_struct_body(st, &fields, false);
            self.env_tys.push(st);
        }
        for name in &self.in_.analysis.layout_order {
            let c = &self.in_.analysis.classes[name];
            if c.polymorphic || c.presence_words != 0 || c.open {
                continue;
            }
            let st = self.ctx.named_struct_ty(&format!("C.{}", c.name));
            let fields: Vec<Type<'ctx>> = c
                .fields
                .iter()
                .map(|f| ScalarTy::from_ll(f.ty.ll_held(f.repr)).to_llvm(self.ctx))
                .collect();
            self.ctx.set_struct_body(st, &fields, false);
            self.class_tys.insert(c.name.clone(), st);
        }
    }

    fn emit_globals(&mut self) {
        let multi = self.cgu.is_some();
        let primary = self.is_primary_cgu();
        for (name, ll, _, per_thread) in self.in_.global_defs {
            let st = ScalarTy::from_ll(ll);
            let lt = st.to_llvm(self.ctx);
            let mut gv = self.m.add_global(lt, name);
            if multi {
                gv = gv.set_linkage(Linkage::External);
                if primary {
                    gv = gv.set_initializer(self.ctx.const_null(lt));
                }
            } else {
                gv = gv.set_linkage(Linkage::Internal).set_initializer(self.ctx.const_null(lt));
            }
            if *per_thread {
                gv.set_thread_local(ThreadLocalMode::LocalExec);
            }
            self.global_vars.insert(name.clone(), (gv, st));
        }
    }

    fn declare_bodies(&mut self) {
        let multi = self.cgu.is_some();
        for (idx, body) in self.in_.bodies.iter().enumerate() {
            let (ret_st, param_sts) = if body.is_entry {
                (ScalarTy::I32, vec![ScalarTy::I32, ScalarTy::Ptr])
            } else if body.env_shape.is_some() {
                let ret_st = if body.ret.0.is_num() {
                    ScalarTy::F64
                } else {
                    ScalarTy::from_ll(body.ret.0.ll_ret_repr(body.ret.1))
                };
                let mut param_sts: Vec<ScalarTy> = body
                    .params
                    .iter()
                    .map(|&p| {
                        let d = &body.locals[p as usize];
                        if p == 0 {
                            ScalarTy::Ptr
                        } else if body.argc == Some(p) {
                            ScalarTy::I64
                        } else if d.ty.is_num() {
                            ScalarTy::F64
                        } else if d.boxed || d.cell || d.ty == Ty::Void {
                            ScalarTy::Ptr
                        } else {
                            ScalarTy::from_ll(d.ty.ll_repr(body.repr_of(p)))
                        }
                    })
                    .collect();
                if body.argc.is_none() {
                    param_sts.push(ScalarTy::I64);
                }
                (ret_st, param_sts)
            } else {
                let ret_st = ScalarTy::from_ll(body.ret.0.ll_ret_repr(body.ret.1));
                let param_sts: Vec<ScalarTy> = body
                    .params
                    .iter()
                    .map(|&p| {
                        let d = &body.locals[p as usize];
                        if d.boxed || d.cell || d.ty == Ty::Void {
                            ScalarTy::Ptr
                        } else {
                            ScalarTy::from_ll(d.ty.ll_repr(body.repr_of(p)))
                        }
                    })
                    .collect();
                (ret_st, param_sts)
            };
            let param_ll: Vec<Type<'ctx>> = param_sts.iter().map(|s| s.to_llvm(self.ctx)).collect();
            let fn_ty = self.ctx.fn_ty(ret_st.to_llvm(self.ctx), &param_ll, false);
            let sym = if body.is_entry { "main" } else { body.name.trim_start_matches('@') };
            let func = self.m.add_function(sym, fn_ty);
            if !body.is_entry {
                func.set_linkage(if multi { Linkage::External } else { Linkage::Internal });
            }
            if self.owns_body(idx) {
                let may_unwind = body_may_unwind(body);
                self.apply_fn_attrs(func, !may_unwind, body.cold, body.small);
                if body.noinline {
                    self.ctx.add_enum_attr(func, ATTR_FN_INDEX, "noinline", 0);
                }
            }
            self.fn_sigs.insert(body.name.trim_start_matches('@').to_string(), (func, fn_ty, ret_st, param_sts));
        }
    }

    fn get_rt(&mut self, name: &'static str) -> (Function<'ctx>, Type<'ctx>, ScalarTy, Vec<ScalarTy>) {
        if let Some(cached) = self.rt_fns.get(name) {
            return cached.clone();
        }
        let info = rt::find(name).unwrap_or_else(|| panic!("unknown runtime helper in emit_ir: {name}"));
        let ret_st = ScalarTy::from_ll(info.ret);
        let param_sts: Vec<ScalarTy> = info.params.iter().map(|p| ScalarTy::from_ll(p)).collect();
        let param_ll: Vec<Type<'ctx>> = param_sts.iter().map(|s| s.to_llvm(self.ctx)).collect();
        let fn_ty = self.ctx.fn_ty(ret_st.to_llvm(self.ctx), &param_ll, false);
        let func = self.m.get_or_add_function(info.name, fn_ty);
        if info.flags.has(rt::Flag::NOUNWIND) {
            self.ctx.add_enum_attr(func, ATTR_FN_INDEX, "nounwind", 0);
        }
        if info.flags.has(rt::Flag::NORETURN) {
            self.ctx.add_enum_attr(func, ATTR_FN_INDEX, "noreturn", 0);
        }
        if info.flags.has(rt::Flag::COLD) {
            self.ctx.add_enum_attr(func, ATTR_FN_INDEX, "cold", 0);
        }
        if info.flags.has(rt::Flag::PURE) {
            self.ctx.add_enum_attr(func, ATTR_FN_INDEX, "willreturn", 0);
        }
        let entry = (func, fn_ty, ret_st, param_sts);
        self.rt_fns.insert(name, entry.clone());
        entry
    }

    fn get_rt_eops(&mut self, sym: &'static str) -> Value<'ctx> {
        let name = sym.trim_start_matches('@');
        if let Some(&g) = self.eops_globals.get(name) {
            return g.as_value();
        }
        let g = self.m.add_global(self.ts_elem_ops_ty, name).set_constant(true);
        self.eops_globals.insert(name, g);
        g.as_value()
    }

    fn custom_elem_ops(&mut self, owner: FieldOwner, ty: &Ty) -> Value<'ctx> {
        if let Some(&g) = self.custom_eops.get(&owner) {
            return g.as_value();
        }
        let drop_fn = self.drop_helper(&owner);
        let (dup_fn, _, _, _) = self.get_rt("ts_obj_dup");
        let any = rt::any_kind(ty, false);
        let init = self.ctx.const_named_struct(
            self.ts_elem_ops_ty,
            &[
                dup_fn.as_value(),
                drop_fn.as_value(),
                self.ctx.const_i32(any),
                self.ctx.const_i32(0),
                self.ctx.const_i64(0),
                self.ctx.const_i64(-1),
            ],
        );
        let name = match &owner {
            FieldOwner::Shape(id) => format!("ts.eops.S.{id}"),
            FieldOwner::Class(c) => format!("ts.eops.C.{c}"),
            other => unreachable!("unsupported custom_elem_ops owner: {other:?}"),
        };
        let g = self
            .m
            .add_global(self.ts_elem_ops_ty, &name)
            .set_linkage(self.helper_linkage())
            .set_unnamed_addr(UnnamedAddr::Global)
            .set_constant(true)
            .set_initializer(init);
        self.custom_eops.insert(owner, g);
        g.as_value()
    }

    fn elem_ops_val(&mut self, ty: &Ty, any_kind: bool) -> Value<'ctx> {
        if crate::own::table::runtime_counts(ty) {
            if matches!(ty, Ty::Opt(inner, _) if crate::ty::opt_boxed(inner)) {
                return self.get_rt_eops("@ts_elem_box");
            }
            return match ty.inner() {
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => self.get_rt_eops("@ts_elem_str"),
                Ty::Array(_) => self.get_rt_eops("@ts_elem_array"),
                Ty::Fn { .. } => self.get_rt_eops("@ts_elem_closure"),
                Ty::Region => self.get_rt_eops("@ts_elem_region"),
                Ty::Shape(id) => self.custom_elem_ops(FieldOwner::Shape(*id), ty),
                Ty::Class(c) => self.custom_elem_ops(FieldOwner::Class(c.clone()), ty),
                _ => self.ctx.const_null_ptr(),
            };
        }
        if !any_kind {
            return self.ctx.const_null_ptr();
        }
        match rt::any_kind(ty, self.in_.analysis.elem_repr(ty) == Repr::Int) {
            3 => self.get_rt_eops("@ts_elem_f64"),
            4 => self.get_rt_eops("@ts_elem_int"),
            5 => self.get_rt_eops("@ts_elem_bool"),
            8 => self.get_rt_eops("@ts_elem_opt_num"),
            1 => self.get_rt_eops("@ts_elem_nothing"),
            _ => self.ctx.const_null_ptr(),
        }
    }

    fn layout_size(&self, owner: &FieldOwner) -> u64 {
        let target = self.in_.analysis.target;
        let fields: Vec<(u64, u64)> = match owner {
            FieldOwner::Shape(id) => self.in_.analysis.shapes[*id as usize]
                .fields
                .iter()
                .map(|f| ll_size_align(f.ty.ll_held(f.repr), target.ptr_bytes))
                .collect(),
            FieldOwner::Class(c) => self.in_.analysis.classes[c]
                .fields
                .iter()
                .map(|f| ll_size_align(f.ty.ll_held(f.repr), target.ptr_bytes))
                .collect(),
            FieldOwner::Env(id) => self.in_.envs[*id as usize]
                .iter()
                .map(|s| ll_size_align(s.ll, target.ptr_bytes))
                .collect(),
            FieldOwner::Closure => vec![
                (target.ptr_bytes, target.ptr_bytes),
                (target.ptr_bytes, target.ptr_bytes),
                (target.ptr_bytes, target.ptr_bytes),
                (target.ptr_bytes, target.ptr_bytes),
                (target.ptr_bytes, target.ptr_bytes),
                (8, 8),
            ],
            FieldOwner::Cell(_) => return 8,
            _ => return 8,
        };
        struct_size(fields)
    }

    fn drop_helper(&mut self, owner: &FieldOwner) -> Function<'ctx> {
        if let Some(&f) = self.drop_helpers.get(owner) {
            return f;
        }
        let name = match owner {
            FieldOwner::Shape(id) => format!("ts.drop.S.{id}"),
            FieldOwner::Class(c) => format!("ts.drop.C.{c}"),
            FieldOwner::Env(id) => format!("ts.drop.Env.{id}"),
            FieldOwner::Cell(ty) => format!("ts.drop.Cell.{}", sanitise_ty_name(&format!("{ty}"))),
            other => unreachable!("unsupported drop owner in emit_ir: {other:?}"),
        };
        let fn_ty = self.ctx.fn_ty(self.ctx.void_ty(), &[self.ctx.ptr_ty()], false);
        let f = self.m.add_function(&name, fn_ty).set_linkage(self.helper_linkage());
        self.apply_fn_attrs(f, true, false, true);
        self.drop_helpers.insert(owner.clone(), f);
        self.pending_drops.push(owner.clone());
        f
    }

    fn owner_has_counted_fields(&self, owner: &FieldOwner) -> bool {
        match owner {
            FieldOwner::Shape(id) => self.in_.analysis.shapes[*id as usize]
                .fields
                .iter()
                .any(|f| crate::own::table::runtime_counts(&f.ty)),
            FieldOwner::Class(c) => self.in_.analysis.classes[c]
                .fields
                .iter()
                .any(|f| crate::own::table::runtime_counts(&f.ty)),
            FieldOwner::Env(id) => self.in_.envs[*id as usize]
                .iter()
                .any(|s| s.cell || crate::own::table::runtime_counts(&s.ty)),
            FieldOwner::Cell(ty) => crate::own::table::runtime_counts(ty),
            _ => false,
        }
    }

    fn fin_helper(&mut self, owner: &FieldOwner) -> Option<Function<'ctx>> {
        if !self.owner_has_counted_fields(owner) {
            return None;
        }
        if let Some(&f) = self.fin_helpers.get(owner) {
            return Some(f);
        }
        let name = match owner {
            FieldOwner::Shape(id) => format!("ts.rfin.S.{id}"),
            FieldOwner::Class(c) => format!("ts.rfin.C.{c}"),
            FieldOwner::Env(id) => format!("ts.rfin.Env.{id}"),
            FieldOwner::Cell(ty) => format!("ts.rfin.Cell.{}", sanitise_ty_name(&format!("{ty}"))),
            _ => return None,
        };
        let fn_ty = self.ctx.fn_ty(self.ctx.void_ty(), &[self.ctx.ptr_ty()], false);
        let f = self.m.add_function(&name, fn_ty).set_linkage(self.helper_linkage());
        self.apply_fn_attrs(f, true, false, true);
        self.fin_helpers.insert(owner.clone(), f);
        self.pending_fins.push(owner.clone());
        Some(f)
    }

    fn emit_fin_helper(&mut self, owner: &FieldOwner) {
        let func = self.fin_helpers[owner];
        let entry = self.ctx.append_block(func, "entry");
        let p = func.param(0);
        self.b.position_at_end(entry);
        self.emit_release_fields(owner, p);
        self.b.ret_void();
    }

    fn emit_region_alloc(&mut self, region: Value<'ctx>, size: u64, owner: &FieldOwner) -> Value<'ctx> {
        let (alloc_fn, alloc_ty, _, _) = self.get_rt("ts_region_alloc");
        let obj = self.b.call(alloc_ty, alloc_fn.as_value(), &[region, self.ctx.const_i64(size as i64)]);
        if !self.region_closed
            && let Some(fin) = self.fin_helper(owner)
        {
            let (adopt_fn, adopt_ty, _, _) = self.get_rt("ts_region_adopt");
            self.b.call(adopt_ty, adopt_fn.as_value(), &[region, obj, fin.as_value()]);
        }
        obj
    }

    fn emit_release_fields(&mut self, owner: &FieldOwner, p: Value<'ctx>) {
        match owner {
            FieldOwner::Cell(ty) => {
                if crate::own::table::runtime_counts(ty) {
                    let fv = self.b.load(self.ctx.ptr_ty(), p);
                    self.emit_release(fv, ty);
                }
            }
            FieldOwner::Env(id) => {
                let struct_ty = self.env_tys[*id as usize];
                let slots = self.in_.envs[*id as usize].clone();
                for (idx, s) in slots.iter().enumerate() {
                    if s.cell {
                        let fp = self.b.struct_gep(struct_ty, p, idx as u32);
                        let fv = self.b.load(self.ctx.ptr_ty(), fp);
                        let cf = self.drop_helper(&FieldOwner::Cell(s.ty.clone()));
                        let ft = self.ctx.fn_ty(self.ctx.void_ty(), &[self.ctx.ptr_ty()], false);
                        self.b.call(ft, cf.as_value(), &[fv]);
                    } else if crate::own::table::runtime_counts(&s.ty) {
                        let fp = self.b.struct_gep(struct_ty, p, idx as u32);
                        let fv = self.b.load(self.ctx.ptr_ty(), fp);
                        self.emit_release(fv, &s.ty);
                    }
                }
            }
            FieldOwner::Shape(id) => {
                let struct_ty = self.shape_tys[*id as usize];
                let fields: Vec<(u32, Ty)> = self.in_.analysis.shapes[*id as usize]
                    .fields
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| crate::own::table::runtime_counts(&f.ty))
                    .map(|(i, f)| (i as u32, f.ty.clone()))
                    .collect();
                for (idx, fty) in fields {
                    let fp = self.b.struct_gep(struct_ty, p, idx);
                    let fv = self.b.load(self.ctx.ptr_ty(), fp);
                    self.emit_release(fv, &fty);
                }
            }
            FieldOwner::Class(c) => {
                let struct_ty = self.class_tys[c];
                let fields: Vec<(u32, Ty)> = self.in_.analysis.classes[c]
                    .fields
                    .iter()
                    .enumerate()
                    .filter(|(_, f)| crate::own::table::runtime_counts(&f.ty))
                    .map(|(i, f)| (i as u32, f.ty.clone()))
                    .collect();
                for (idx, fty) in fields {
                    let fp = self.b.struct_gep(struct_ty, p, idx);
                    let fv = self.b.load(self.ctx.ptr_ty(), fp);
                    self.emit_release(fv, &fty);
                }
            }
            _ => unreachable!(),
        }
    }

    fn emit_drop_helper(&mut self, owner: &FieldOwner) {
        let func = self.drop_helpers[owner];
        let entry = self.ctx.append_block(func, "entry");
        let check = self.ctx.append_block(func, "check");
        let dec = self.ctx.append_block(func, "dec");
        let free_bb = self.ctx.append_block(func, "free");
        let done = self.ctx.append_block(func, "done");

        let p = func.param(0);
        self.b.position_at_end(entry);
        let is_null = self.b.icmp(IntPred::Eq, p, self.ctx.const_null_ptr());
        self.b.cond_br(is_null, done, check);

        self.b.position_at_end(check);
        let rcp = self.b.inbounds_gep(self.ctx.i8_ty(), p, &[self.ctx.const_i64(-8)]);
        let rc = self.b.load(self.ctx.i32_ty(), rcp);
        let persist = self.b.icmp(IntPred::Eq, rc, self.ctx.const_i32(0));
        self.b.cond_br(persist, done, dec);

        self.b.position_at_end(dec);
        let next = self.b.sub(rc, self.ctx.const_i32(1));
        self.b.store(next, rcp);
        let zero = self.b.icmp(IntPred::Eq, next, self.ctx.const_i32(0));
        self.b.cond_br(zero, free_bb, done);

        self.b.position_at_end(free_bb);
        self.emit_release_fields(owner, p);
        let size = self.layout_size(owner);
        let (free_fn, free_ty, _, _) = self.get_rt("ts_free");
        self.b.call(free_ty, free_fn.as_value(), &[p, self.ctx.const_i64(size as i64)]);
        self.b.br(done);

        self.b.position_at_end(done);
        self.b.ret_void();
    }

    fn emit_release(&mut self, val: Value<'ctx>, ty: &Ty) {
        if !crate::own::table::runtime_counts(ty) {
            return;
        }
        if matches!(ty, Ty::Opt(inner, _) if crate::ty::opt_boxed(inner)) {
            let (f, ft, _, _) = self.get_rt("ts_box_drop");
            self.b.call(ft, f.as_value(), &[val]);
            return;
        }
        match ty.inner() {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                let (f, ft, _, _) = self.get_rt("ts_str_drop");
                self.b.call(ft, f.as_value(), &[val]);
            }
            Ty::Array(_) => {
                let (f, ft, _, _) = self.get_rt("ts_array_drop");
                self.b.call(ft, f.as_value(), &[val]);
            }
            Ty::Fn { .. } => {
                let (f, ft, _, _) = self.get_rt("ts_closure_drop");
                self.b.call(ft, f.as_value(), &[val]);
            }
            Ty::Region => {
                let (f, ft, _, _) = self.get_rt("ts_region_free");
                self.b.call(ft, f.as_value(), &[val]);
            }
            Ty::Shape(id) => {
                let f = self.drop_helper(&FieldOwner::Shape(*id));
                let ft = self.ctx.fn_ty(self.ctx.void_ty(), &[self.ctx.ptr_ty()], false);
                self.b.call(ft, f.as_value(), &[val]);
            }
            Ty::Class(c) => {
                let f = self.drop_helper(&FieldOwner::Class(c.clone()));
                let ft = self.ctx.fn_ty(self.ctx.void_ty(), &[self.ctx.ptr_ty()], false);
                self.b.call(ft, f.as_value(), &[val]);
            }
            _ => {}
        }
    }

    fn emit_body(&mut self, body: &Body) {
        let key = body.name.trim_start_matches('@');
        let (func, _, _, _) = self.fn_sigs[key];

        // Collect all landingpad blocks in this body.
        let mut pads: HashSet<u32> = HashSet::default();
        for blk in &body.blocks {
            match &blk.term {
                Term::Call { unwind: Some(u), .. } | Term::Throw { unwind: Some(u), .. } => {
                    pads.insert(*u);
                }
                _ => {}
            }
        }
        let pers = if !pads.is_empty() {
            let p = self.personality();
            func.set_personality(p);
            Some(p)
        } else {
            None
        };

        let entry_bb = self.ctx.append_block(func, "entry");
        let bbs: Vec<BasicBlock<'ctx>> = (0..body.blocks.len())
            .map(|i| self.ctx.append_block(func, &format!("bb{i}")))
            .collect();

        // Entry block: allocas + parameter stores + main prologue.
        // We defer `br bb0` until after all blocks are emitted so `on_stack`
        // allocations inside loops can safely place their allocas in `entry_bb`.
        self.b.position_at_end(entry_bb);
        let eh_slot = if !pads.is_empty() {
            Some(self.b.alloca(self.eh_pair_ty))
        } else {
            None
        };
        let mut slots: Vec<Option<(Value<'ctx>, ScalarTy)>> = Vec::with_capacity(body.locals.len());
        for d in &body.locals {
            if d.ty == Ty::Void && !d.boxed {
                slots.push(None);
                continue;
            }
            let st = if d.boxed || d.cell {
                ScalarTy::Ptr
            } else {
                ScalarTy::from_ll(d.ty.ll_repr(d.repr))
            };
            let alloca = self.b.alloca(st.to_llvm(self.ctx));
            slots.push(Some((alloca, st)));
        }
        if !body.is_entry {
            for (idx, &p) in body.params.iter().enumerate() {
                if let Some((slot_ptr, held_st)) = slots[p as usize] {
                    let raw = func.param(idx as u32);
                    let d = &body.locals[p as usize];
                    let given_st = if body.env_shape.is_some() {
                        if p == 0 {
                            ScalarTy::Ptr
                        } else if body.argc == Some(p) {
                            held_st
                        } else if d.ty.is_num() {
                            ScalarTy::F64
                        } else {
                            held_st
                        }
                    } else {
                        held_st
                    };
                    let stored = self.coerce(raw, given_st, held_st);
                    self.b.store(stored, slot_ptr);
                }
            }
        } else {
            let (init_argv, init_argv_ty, _, _) = self.get_rt("ts_init_argv");
            self.b.call(init_argv_ty, init_argv.as_value(), &[func.param(0), func.param(1)]);

            let (set_null, set_null_ty, _, _) = self.get_rt("ts_set_null");
            self.b.call(set_null_ty, set_null.as_value(), &[self.null_value()]);

            let (set_err, set_err_ty, _, _) = self.get_rt("ts_set_error_layout");
            let z64 = self.ctx.const_i64(0);
            let nptr = self.ctx.const_null_ptr();
            self.b.call(set_err_ty, set_err.as_value(), &[z64, z64, z64, nptr, nptr, z64]);
        }

        self.cur_entry_bb = Some(entry_bb);
        self.cur_eh_slot = eh_slot;
        for (i, blk) in body.blocks.iter().enumerate() {
            self.cur_bb = Some(bbs[i]);
            self.b.position_at_end(bbs[i]);
            if pads.contains(&(i as u32)) {
                let catches = crate::mir::pad_catches(body, i as u32);
                let lp = self.b.landing_pad(self.eh_pair_ty, pers, u32::from(catches));
                if catches {
                    lp.add_clause(self.ctx.const_null_ptr());
                } else {
                    lp.set_cleanup(true);
                }
                self.b.store(lp, eh_slot.expect("eh_slot allocated when pads non-empty"));
                if catches {
                    let exc = self.b.extract_value(lp, 0);
                    let (rel_fn, rel_ty, _, _) = self.get_rt("ts_exc_release");
                    self.b.call(rel_ty, rel_fn.as_value(), &[exc]);
                }
            }
            for s in &blk.stmts {
                self.emit_stmt(body, func, &slots, &s.kind);
            }
            self.emit_term(body, func, &slots, &bbs, &blk.term);
        }
        self.cur_eh_slot = None;
        self.cur_bb = None;
        self.cur_entry_bb = None;
        self.b.position_at_end(entry_bb);
        self.b.br(bbs[0]);
    }

    fn emit_stmt(
        &mut self,
        body: &Body,
        func: Function<'ctx>,
        slots: &[Option<(Value<'ctx>, ScalarTy)>],
        kind: &StmtKind,
    ) {
        match kind {
            StmtKind::Assign(place, rv) => {
                if let Place::Local(l) = place
                    && let Some(r) = body.locals[*l as usize].region
                {
                    let (reg, _) = self.load_place(body, slots, &Place::Local(r));
                    self.into_region = Some(reg);
                    self.region_closed = body.locals[*l as usize].closed;
                }
                let want = self.place_scalar(body, place);
                let (val, got) = self.emit_rvalue(body, slots, rv, Some(want));
                self.into_region = None;
                self.region_closed = false;
                if want != ScalarTy::Void {
                    let v = self.coerce(val, got, want);
                    self.store_place(body, slots, place, v, want);
                }
            }
            StmtKind::Eval(rv) => {
                let _ = self.emit_rvalue(body, slots, rv, None);
            }
            StmtKind::Dup(o) => {
                if let Some(Place::Local(l)) = o.place() {
                    let d = &body.locals[*l as usize];
                    if d.on_stack {
                        return;
                    }
                    if d.cell {
                        let (v, _) = self.emit_operand(body, slots, o);
                        let (f, ft, _, _) = self.get_rt("ts_obj_dup");
                        self.b.call(ft, f.as_value(), &[v]);
                        return;
                    }
                    if d.boxed {
                        return;
                    }
                }
                let ty = self.operand_ty(body, o);
                if crate::own::table::runtime_counts(&ty) {
                    let (v, _) = self.emit_operand(body, slots, o);
                    self.emit_retain_in(func, v, &ty);
                }
            }
            StmtKind::Drop(o) => {
                if let Some(flag) = o.local().and_then(|l| body.locals[l as usize].drop_flag) {
                    let (f, fst) = self.load_place(body, slots, &Place::Local(flag));
                    let cond = self.coerce(f, fst, ScalarTy::I1);
                    let go = self.ctx.append_block(func, "df.go");
                    let skip = self.ctx.append_block(func, "df.skip");
                    self.b.cond_br(cond, go, skip);
                    self.b.position_at_end(go);
                    self.cur_bb = Some(go);
                    self.emit_drop_uncond(body, slots, o);
                    self.b.br(skip);
                    self.b.position_at_end(skip);
                    self.cur_bb = Some(skip);
                } else {
                    self.emit_drop_uncond(body, slots, o);
                }
            }
            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
        }
    }

    fn emit_drop_uncond(
        &mut self,
        body: &Body,
        slots: &[Option<(Value<'ctx>, ScalarTy)>],
        o: &Operand,
    ) {
        if let Some(Place::Local(l)) = o.place() {
            let d = &body.locals[*l as usize];
            if d.cell {
                let ty = d.ty.clone();
                let (v, _) = self.emit_operand(body, slots, o);
                let f = self.drop_helper(&FieldOwner::Cell(ty));
                let ft = self.ctx.fn_ty(self.ctx.void_ty(), &[self.ctx.ptr_ty()], false);
                self.b.call(ft, f.as_value(), &[v]);
                return;
            }
            if d.on_stack {
                if d.closed {
                    return;
                }
                let ty = d.ty.clone();
                let (v, _) = self.emit_operand(body, slots, o);
                match ty.inner() {
                    Ty::Array(elem) if crate::own::table::runtime_counts(elem) => {
                        let (f, ft, _, _) = self.get_rt("ts_array_frame_release");
                        self.b.call(ft, f.as_value(), &[v]);
                    }
                    Ty::Shape(id) => self.emit_release_fields(&FieldOwner::Shape(*id), v),
                    Ty::Class(c) => self.emit_release_fields(&FieldOwner::Class(c.clone()), v),
                    _ => {}
                }
                return;
            }
            if d.boxed {
                return;
            }
        }
        let ty = self.operand_ty(body, o);
        if crate::own::table::runtime_counts(&ty) {
            let (v, _) = self.emit_operand(body, slots, o);
            self.emit_release(v, &ty);
        }
    }

    fn emit_retain_in(&mut self, func: Function<'ctx>, val: Value<'ctx>, ty: &Ty) {
        if matches!(ty, Ty::Opt(inner, _) if crate::ty::opt_boxed(inner)) {
            let (f, ft, _, _) = self.get_rt("ts_obj_dup");
            self.b.call(ft, f.as_value(), &[val]);
            return;
        }
        match ty.inner() {
            Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                let (f, ft, _, _) = self.get_rt("ts_str_dup");
                self.b.call(ft, f.as_value(), &[val]);
            }
            Ty::Array(_) => {
                let (f, ft, _, _) = self.get_rt("ts_array_dup");
                self.b.call(ft, f.as_value(), &[val]);
            }
            Ty::Fn { .. } => {
                let (f, ft, _, _) = self.get_rt("ts_obj_dup");
                self.b.call(ft, f.as_value(), &[val]);
            }
            Ty::Region => {
                let (f, ft, _, _) = self.get_rt("ts_region_dup");
                self.b.call(ft, f.as_value(), &[val]);
            }
            Ty::Shape(_) | Ty::Class(_) => {
                let check = self.ctx.append_block(func, "ret.chk");
                let inc = self.ctx.append_block(func, "ret.inc");
                let done = self.ctx.append_block(func, "ret.done");
                let is_null = self.b.icmp(IntPred::Eq, val, self.ctx.const_null_ptr());
                self.b.cond_br(is_null, done, check);
                self.b.position_at_end(check);
                let rcp = self.b.inbounds_gep(self.ctx.i8_ty(), val, &[self.ctx.const_i64(-8)]);
                let rc = self.b.load(self.ctx.i32_ty(), rcp);
                let persist = self.b.icmp(IntPred::Eq, rc, self.ctx.const_i32(0));
                self.b.cond_br(persist, done, inc);
                self.b.position_at_end(inc);
                let next = self.b.add(rc, self.ctx.const_i32(1));
                self.b.store(next, rcp);
                self.b.br(done);
                self.b.position_at_end(done);
                self.cur_bb = Some(done);
            }
            _ => {}
        }
    }

    fn emit_term(
        &mut self,
        body: &Body,
        func: Function<'ctx>,
        slots: &[Option<(Value<'ctx>, ScalarTy)>],
        bbs: &[BasicBlock<'ctx>],
        term: &Term,
    ) {
        match term {
            Term::Goto(target) => {
                self.b.br(bbs[*target as usize]);
            }
            Term::If { cond, then, else_ } => {
                let (v, st) = self.emit_operand(body, slots, cond);
                let c = self.coerce(v, st, ScalarTy::I1);
                let br = self.b.cond_br(c, bbs[*then as usize], bbs[*else_ as usize]);
                if body.blocks[*then as usize].unlikely && !body.blocks[*else_ as usize].unlikely {
                    br.attach_branch_weights(&[1, 2000]);
                } else if body.blocks[*else_ as usize].unlikely && !body.blocks[*then as usize].unlikely {
                    br.attach_branch_weights(&[2000, 1]);
                }
            }
            Term::Switch { scrutinee, arms, default } => {
                let (v, st) = self.emit_operand(body, slots, scrutinee);
                let sv = self.coerce(v, st, ScalarTy::I64);
                let sw = self.b.switch(sv, bbs[*default as usize], arms.len() as u32);
                for (c, target) in arms {
                    let Const::Int(n) = c else { unreachable!("only integer switch arms supported") };
                    sw.add_case(self.ctx.const_i64(*n), bbs[*target as usize]);
                }
            }
            Term::Call { func: callee, args, dest, ret, unwind } => {
                if let Some(Place::Local(l)) = dest
                    && let Some(r) = body.locals[*l as usize].region
                {
                    let (reg, _) = self.load_place(body, slots, &Place::Local(r));
                    self.into_region = Some(reg);
                    self.region_closed = body.locals[*l as usize].closed;
                }
                let want = dest.as_ref().map(|p| self.place_scalar(body, p));
                let inv = unwind.map(|u| {
                    let cont = self.ctx.append_block(func, "inv.cont");
                    (cont, bbs[u as usize])
                });
                let (val, got) = self.emit_call(body, slots, callee, args, want, inv);
                self.into_region = None;
                self.region_closed = false;
                if let Some((cont, _)) = inv {
                    self.cur_bb = Some(cont);
                }
                if let Some(p) = dest {
                    let w = want.unwrap_or(ScalarTy::Void);
                    if w != ScalarTy::Void {
                        let v = self.coerce(val, got, w);
                        self.store_place(body, slots, p, v, w);
                    }
                }
                self.b.br(bbs[*ret as usize]);
            }
            Term::Throw { value, unwind } => {
                let (v, _) = self.emit_operand(body, slots, value);
                let ops = match value {
                    Operand::Const(Const::Str(_)) => self.get_rt_eops("@ts_elem_str"),
                    _ => match value.local() {
                        Some(l) => {
                            let ty = body.ty_of(l).clone();
                            self.elem_ops_val(&ty, false)
                        }
                        None => self.ctx.const_null_ptr(),
                    },
                };
                let (throw_fn, throw_ty, _, _) = self.get_rt("ts_throw");
                if let Some(u) = unwind {
                    let cont = self.ctx.append_block(func, "throw.cont");
                    self.b.invoke(throw_ty, throw_fn.as_value(), &[v, ops], cont, bbs[*u as usize]);
                    self.b.position_at_end(cont);
                    self.cur_bb = Some(cont);
                } else {
                    self.b.call(throw_ty, throw_fn.as_value(), &[v, ops]);
                }
                self.b.unreachable();
            }
            Term::Resume => {
                let slot = self.cur_eh_slot.expect("Resume requires eh_slot");
                let r = self.b.load(self.eh_pair_ty, slot);
                self.b.resume(r);
            }
            Term::Return(None) => {
                if body.is_entry {
                    if self.in_.drains_loop {
                        let (f, ft, _, _) = self.get_rt("ts_run_loop");
                        self.b.call(ft, f.as_value(), &[]);
                    }
                    if self.in_.sets_exit_code {
                        let (f, ft, _, _) = self.get_rt("ts_exit_status");
                        let status = self.b.call(ft, f.as_value(), &[]);
                        self.b.ret(status);
                    } else {
                        self.b.ret(self.ctx.const_i32(0));
                    }
                } else if matches!(body.ret.0, Ty::Void | Ty::Never) {
                    self.b.ret_void();
                } else {
                    let st = if body.env_shape.is_some() && body.ret.0.is_num() {
                        ScalarTy::F64
                    } else {
                        ScalarTy::from_ll(body.ret.0.ll_repr(body.ret.1))
                    };
                    self.b.ret(self.ctx.const_null(st.to_llvm(self.ctx)));
                }
            }
            Term::Return(Some(_)) if !body.is_entry && body.ret.0 == Ty::Void => {
                self.b.ret_void();
            }
            Term::Return(Some(_)) if !body.is_entry && body.ret.0 == Ty::Never => {
                self.b.unreachable();
            }
            Term::Return(Some(o)) => {
                let (v, st) = self.emit_operand(body, slots, o);
                let want = if body.env_shape.is_some() && body.ret.0.is_num() {
                    ScalarTy::F64
                } else {
                    ScalarTy::from_ll(body.ret.0.ll_ret_repr(body.ret.1))
                };
                let coerced = self.coerce(v, st, want);
                self.b.ret(coerced);
            }
            Term::Unreachable => {
                self.b.unreachable();
            }
            other => unreachable!("unsupported terminator in emit_ir: {other:?}"),
        }
    }

    fn place_scalar(&self, body: &Body, p: &Place) -> ScalarTy {
        match p {
            Place::Local(l) => {
                let d = &body.locals[*l as usize];
                if d.boxed || d.cell {
                    ScalarTy::Ptr
                } else if d.ty == Ty::Void {
                    ScalarTy::Void
                } else {
                    ScalarTy::from_ll(d.ty.ll_repr(d.repr))
                }
            }
            Place::Cell(l) => {
                let d = &body.locals[*l as usize];
                if d.ty == Ty::Void { ScalarTy::Void } else { ScalarTy::from_ll(d.ty.ll_repr(d.repr)) }
            }
            Place::Global(g) => self.global_vars.get(g).map_or(ScalarTy::Ptr, |(_, st)| *st),
            Place::Field { owner, index, .. } => self.field_scalar(owner, *index),
            Place::Index { base, .. } => self.elem_scalar(body, *base),
        }
    }

    fn field_scalar(&self, owner: &FieldOwner, index: u32) -> ScalarTy {
        match owner {
            FieldOwner::Shape(id) => {
                let f = &self.in_.analysis.shapes[*id as usize].fields[index as usize];
                ScalarTy::from_ll(f.ty.ll_held(f.repr))
            }
            FieldOwner::Class(c) => {
                let f = &self.in_.analysis.classes[c].fields[index as usize];
                ScalarTy::from_ll(f.ty.ll_held(f.repr))
            }
            FieldOwner::Env(id) => {
                let s = &self.in_.envs[*id as usize][index as usize];
                ScalarTy::from_ll(s.ll)
            }
            FieldOwner::Closure => {
                if index == 5 { ScalarTy::I64 } else { ScalarTy::Ptr }
            }
            _ => ScalarTy::Ptr,
        }
    }

    fn elem_scalar(&self, body: &Body, base: LocalId) -> ScalarTy {
        match body.locals[base as usize].ty.inner() {
            Ty::Array(e) if **e == Ty::Void => ScalarTy::Ptr,
            Ty::Array(e) => {
                let repr = self.in_.analysis.elem_repr(e);
                ScalarTy::from_ll(e.ll_repr(repr))
            }
            _ => ScalarTy::Ptr,
        }
    }

    fn operand_ty(&self, body: &Body, o: &Operand) -> Ty {
        match o {
            Operand::Copy(p) | Operand::Move(p) => match p {
                Place::Local(l) | Place::Cell(l) => body.locals[*l as usize].ty.clone(),
                Place::Global(_) => Ty::Unknown,
                Place::Field { owner: FieldOwner::Shape(id), index, .. } => {
                    self.in_.analysis.shapes[*id as usize].fields[*index as usize].ty.clone()
                }
                Place::Field { owner: FieldOwner::Class(c), index, .. } => {
                    self.in_.analysis.classes[c].fields[*index as usize].ty.clone()
                }
                Place::Field { owner: FieldOwner::Env(id), index, .. } => {
                    self.in_.envs[*id as usize][*index as usize].ty.clone()
                }
                Place::Index { base, .. } => match body.locals[*base as usize].ty.inner() {
                    Ty::Array(e) => (**e).clone(),
                    _ => Ty::Unknown,
                },
                _ => Ty::Unknown,
            },
            Operand::Const(c) => match c {
                Const::Int(_) | Const::F64(_) => Ty::Num,
                Const::Bool(_) => Ty::Bool,
                Const::Str(_) => Ty::Str,
                Const::Null => Ty::Null,
                Const::Undef => Ty::Undef,
                _ => Ty::Unknown,
            },
        }
    }

    fn load_place(
        &mut self,
        body: &Body,
        slots: &[Option<(Value<'ctx>, ScalarTy)>],
        p: &Place,
    ) -> (Value<'ctx>, ScalarTy) {
        match p {
            Place::Local(l) => match slots[*l as usize] {
                Some((ptr, st)) => (self.b.load(st.to_llvm(self.ctx), ptr), st),
                None => (self.ctx.const_null_ptr(), ScalarTy::Void),
            },
            Place::Cell(l) => {
                let d = &body.locals[*l as usize];
                if d.ty == Ty::Void {
                    return (self.ctx.const_null_ptr(), ScalarTy::Ptr);
                }
                let st = ScalarTy::from_ll(d.ty.ll_repr(d.repr));
                let (cell_ptr, _) = self.load_place(body, slots, &Place::Local(*l));
                (self.b.load(st.to_llvm(self.ctx), cell_ptr), st)
            }
            Place::Global(g) => {
                let (gv, st) = self.global_vars[g];
                (self.b.load(st.to_llvm(self.ctx), gv.as_value()), st)
            }
            Place::Field { base, index, owner } => {
                let (obj, _) = self.load_place(body, slots, &Place::Local(*base));
                let struct_ty = self.owner_struct_ty(owner);
                let fp = self.b.struct_gep(struct_ty, obj, *index);
                let st = self.field_scalar(owner, *index);
                (self.b.load(st.to_llvm(self.ctx), fp), st)
            }
            Place::Index { base, index } => {
                if matches!(body.locals[*base as usize].ty.inner(), Ty::Array(e) if **e == Ty::Void) {
                    return (self.ctx.const_null_ptr(), ScalarTy::Ptr);
                }
                let (arr, _) = self.load_place(body, slots, &Place::Local(*base));
                let (idx_v, idx_st) = self.emit_operand(body, slots, index);
                let idx = self.coerce(idx_v, idx_st, ScalarTy::I64);
                let st = self.elem_scalar(body, *base);
                let dp = self.b.struct_gep(self.ts_array_ty, arr, 5);
                let data = self.b.load(self.ctx.ptr_ty(), dp);
                let ep = self.b.inbounds_gep(st.to_llvm(self.ctx), data, &[idx]);
                (self.b.load(st.to_llvm(self.ctx), ep), st)
            }
        }
    }

    fn store_place(
        &mut self,
        body: &Body,
        slots: &[Option<(Value<'ctx>, ScalarTy)>],
        p: &Place,
        val: Value<'ctx>,
        st: ScalarTy,
    ) {
        match p {
            Place::Local(l) => {
                if let Some((ptr, _)) = slots[*l as usize] {
                    self.b.store(val, ptr);
                }
            }
            Place::Cell(l) => {
                let (cell_ptr, _) = self.load_place(body, slots, &Place::Local(*l));
                self.b.store(val, cell_ptr);
            }
            Place::Global(g) => {
                let (gv, _) = self.global_vars[g];
                self.b.store(val, gv.as_value());
            }
            Place::Field { base, index, owner } => {
                let (obj, _) = self.load_place(body, slots, &Place::Local(*base));
                let struct_ty = self.owner_struct_ty(owner);
                let fp = self.b.struct_gep(struct_ty, obj, *index);
                self.b.store(val, fp);
            }
            Place::Index { base, index } => {
                if matches!(body.locals[*base as usize].ty.inner(), Ty::Array(e) if **e == Ty::Void) {
                    return;
                }
                let (arr, _) = self.load_place(body, slots, &Place::Local(*base));
                let (idx_v, idx_st) = self.emit_operand(body, slots, index);
                let idx = self.coerce(idx_v, idx_st, ScalarTy::I64);
                let dp = self.b.struct_gep(self.ts_array_ty, arr, 5);
                let data = self.b.load(self.ctx.ptr_ty(), dp);
                let ep = self.b.inbounds_gep(st.to_llvm(self.ctx), data, &[idx]);
                self.b.store(val, ep);
            }
        }
    }

    fn owner_struct_ty(&self, owner: &FieldOwner) -> Type<'ctx> {
        match owner {
            FieldOwner::Shape(id) => self.shape_tys[*id as usize],
            FieldOwner::Class(c) => self.class_tys[c],
            FieldOwner::Env(id) => self.env_tys[*id as usize],
            FieldOwner::Closure => self.ts_closure_ty,
            other => unreachable!("unsupported FieldOwner in emit_ir: {other:?}"),
        }
    }

    fn emit_operand(
        &mut self,
        body: &Body,
        slots: &[Option<(Value<'ctx>, ScalarTy)>],
        o: &Operand,
    ) -> (Value<'ctx>, ScalarTy) {
        match o {
            Operand::Copy(p) | Operand::Move(p) => self.load_place(body, slots, p),
            Operand::Const(c) => self.emit_const(c),
        }
    }

    fn emit_const(&mut self, c: &Const) -> (Value<'ctx>, ScalarTy) {
        match c {
            Const::Int(n) => (self.ctx.const_i64(*n), ScalarTy::I64),
            Const::F64(bits) => (self.ctx.const_f64(f64::from_bits(*bits)), ScalarTy::F64),
            Const::Bool(v) => (self.ctx.const_i1(*v), ScalarTy::I1),
            Const::Str(i) => (self.str_globals[*i as usize].as_value(), ScalarTy::Ptr),
            Const::Null => (self.null_value(), ScalarTy::Ptr),
            Const::Undef => (self.ctx.const_null_ptr(), ScalarTy::Ptr),
            Const::Global(name) => {
                let clean = name.trim_start_matches('@');
                if let Some(info) = rt::find(clean) {
                    let (f, _, _, _) = self.get_rt(info.name);
                    return (f.as_value(), ScalarTy::Ptr);
                }
                let gv = self
                    .m
                    .get_global(clean)
                    .unwrap_or_else(|| self.m.add_global(self.ctx.i8_ty(), clean));
                (gv.as_value(), ScalarTy::Ptr)
            }
            Const::FnRef(name) => {
                let sym = name.trim_start_matches('@');
                (self.fn_sigs[sym].0.as_value(), ScalarTy::Ptr)
            }
            Const::ElemOps(t) => (self.elem_ops_val(t, false), ScalarTy::Ptr),
            Const::AnyOps(t) => (self.elem_ops_val(t, true), ScalarTy::Ptr),
            other => unreachable!("unsupported const in emit_ir: {other:?}"),
        }
    }

    fn coerce(&self, val: Value<'ctx>, got: ScalarTy, want: ScalarTy) -> Value<'ctx> {
        if got == want || want == ScalarTy::Void {
            return val;
        }
        match (got, want) {
            (ScalarTy::I64, ScalarTy::F64) => self.b.sitofp(val, self.ctx.f64_ty()),
            (ScalarTy::F64, ScalarTy::I64) => self.b.fptosi(val, self.ctx.i64_ty()),
            (ScalarTy::I64, ScalarTy::I32) => self.b.trunc(val, self.ctx.i32_ty()),
            (ScalarTy::I32, ScalarTy::I64) => self.b.sext(val, self.ctx.i64_ty()),
            (ScalarTy::I1, ScalarTy::I32) => self.b.zext(val, self.ctx.i32_ty()),
            (ScalarTy::I1, ScalarTy::I64) => self.b.zext(val, self.ctx.i64_ty()),
            (ScalarTy::I32, ScalarTy::I1) => self.b.icmp(IntPred::Ne, val, self.ctx.const_i32(0)),
            (ScalarTy::I64, ScalarTy::I1) => self.b.icmp(IntPred::Ne, val, self.ctx.const_i64(0)),
            (ScalarTy::Ptr, ScalarTy::I1) => self.b.icmp(IntPred::Ne, val, self.ctx.const_null_ptr()),
            (ScalarTy::F64, ScalarTy::I1) => self.b.fcmp(RealPred::One, val, self.ctx.const_f64(0.0)),
            (ScalarTy::I1, ScalarTy::F64) => self.b.uitofp(val, self.ctx.f64_ty()),
            (ScalarTy::I32, ScalarTy::F64) => self.b.sitofp(val, self.ctx.f64_ty()),
            (ScalarTy::F64, ScalarTy::I32) => self.b.fptosi(val, self.ctx.i32_ty()),
            (ScalarTy::Ptr, ScalarTy::F64) => {
                self.ctx.const_f64(f64::from_bits(crate::ty::OPT_NUM_UNDEF))
            }
            (ScalarTy::I64, ScalarTy::I8) => self.b.trunc(val, self.ctx.i8_ty()),
            (ScalarTy::I8, ScalarTy::I64) => self.b.zext(val, self.ctx.i64_ty()),
            _ => val,
        }
    }

    fn emit_rvalue(
        &mut self,
        body: &Body,
        slots: &[Option<(Value<'ctx>, ScalarTy)>],
        rv: &RValue,
        want: Option<ScalarTy>,
    ) -> (Value<'ctx>, ScalarTy) {
        match rv {
            RValue::Use(Operand::Const(Const::Null)) if want == Some(ScalarTy::F64) => {
                (self.ctx.const_f64(f64::from_bits(crate::ty::OPT_NUM_NULL)), ScalarTy::F64)
            }
            RValue::Use(o) => self.emit_operand(body, slots, o),
            RValue::Load(p) => self.load_place(body, slots, p),
            RValue::Binary(op, l, r) => self.emit_binary(body, slots, *op, l, r),
            RValue::Unary(op, o) => self.emit_unary(body, slots, *op, o),
            RValue::Cast { op, val } => {
                let (v, st) = self.emit_operand(body, slots, val);
                match op {
                    CastOp::IntToF64 => (self.coerce(v, st, ScalarTy::F64), ScalarTy::F64),
                    CastOp::F64ToInt => (self.coerce(v, st, ScalarTy::I64), ScalarTy::I64),
                }
            }
            RValue::Len(o) => {
                let ty = self.operand_ty(body, o);
                let (v, _) = self.emit_operand(body, slots, o);
                match ty.inner() {
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => {
                        let lp = self.b.struct_gep(self.ts_string_ty, v, 6);
                        (self.b.load(self.ctx.i64_ty(), lp), ScalarTy::I64)
                    }
                    Ty::Array(_) => {
                        let lp = self.b.struct_gep(self.ts_array_ty, v, 2);
                        (self.b.load(self.ctx.i64_ty(), lp), ScalarTy::I64)
                    }
                    other => unreachable!("unsupported Len target in emit_ir: {other:?}"),
                }
            }
            RValue::Box(o, ty) => {
                let (v, st) = self.emit_operand(body, slots, o);
                if *ty == Ty::Void {
                    return (self.ctx.const_null_ptr(), ScalarTy::Ptr);
                }
                if ty.is_bool() {
                    let b = self.coerce(v, st, ScalarTy::I1);
                    let idx = self.b.zext(b, self.ctx.i64_ty());
                    let p = self.b.inbounds_gep(
                        self.bool_box_ty,
                        self.bool_box.as_value(),
                        &[self.ctx.const_i64(0), idx, self.ctx.const_i32(2)],
                    );
                    return (p, ScalarTy::Ptr);
                }
                let d = self.coerce(v, st, ScalarTy::F64);
                let (alloc_fn, alloc_ty, _, _) = self.get_rt("ts_alloc");
                let p = self.b.call(alloc_ty, alloc_fn.as_value(), &[self.ctx.const_i64(8)]);
                self.b.store(d, p);
                (p, ScalarTy::Ptr)
            }
            RValue::Unbox(o, ty) => {
                let (v, _) = self.emit_operand(body, slots, o);
                if *ty == Ty::Void {
                    return (self.ctx.const_null_ptr(), ScalarTy::Ptr);
                }
                if ty.is_bool() {
                    let w = self.b.load(self.ctx.i64_ty(), v);
                    return (self.b.trunc(w, self.ctx.i1_ty()), ScalarTy::I1);
                }
                (self.b.load(self.ctx.f64_ty(), v), ScalarTy::F64)
            }
            RValue::ToBits(o) => {
                let (v, st) = self.emit_operand(body, slots, o);
                match st {
                    ScalarTy::F64 => (self.b.bitcast(v, self.ctx.i64_ty()), ScalarTy::I64),
                    ScalarTy::Ptr => (self.b.ptr_to_int(v, self.ctx.i64_ty()), ScalarTy::I64),
                    ScalarTy::I1 => (self.b.zext(v, self.ctx.i64_ty()), ScalarTy::I64),
                    _ => (self.coerce(v, st, ScalarTy::I64), ScalarTy::I64),
                }
            }
            RValue::FromBits(o, want_ty) => {
                let (v, st) = self.emit_operand(body, slots, o);
                let iv = self.coerce(v, st, ScalarTy::I64);
                let target = ScalarTy::from_ll(want_ty.ll_repr(Repr::F64));
                match target {
                    ScalarTy::F64 => (self.b.bitcast(iv, self.ctx.f64_ty()), ScalarTy::F64),
                    ScalarTy::Ptr => (self.b.int_to_ptr(iv, self.ctx.ptr_ty()), ScalarTy::Ptr),
                    ScalarTy::I1 => (self.b.icmp(IntPred::Ne, iv, self.ctx.const_i64(0)), ScalarTy::I1),
                    _ => (iv, ScalarTy::I64),
                }
            }
            RValue::Array { elem, elem_repr, items, on_stack } => {
                let (elem_size, _) = elem.layout(*elem_repr, self.in_.analysis.target);
                let eops = self.elem_ops_val(elem, true);
                let st = if *elem == Ty::Void { ScalarTy::I64 } else { ScalarTy::from_ll(elem.ll_repr(*elem_repr)) };
                let lt = st.to_llvm(self.ctx);
                let (arr, data) = if *on_stack {
                    let entry_bb = self.cur_entry_bb.expect("entry_bb active");
                    let cur_bb = self.cur_bb.expect("cur_bb active");
                    self.b.position_at_end(entry_bb);
                    let arr = self.b.alloca(self.ts_array_ty);
                    let data = self.b.alloca(self.ctx.array_ty(lt, items.len().max(1) as u64));
                    self.b.position_at_end(cur_bb);
                    let fields = [
                        self.ctx.const_i32(0),
                        self.ctx.const_i32(0x41), // TS_OBJ_ARRAY
                        self.ctx.const_i64(items.len() as i64),
                        self.ctx.const_i64(items.len() as i64),
                        self.ctx.const_i64(elem_size as i64),
                        data,
                        eops,
                        self.ctx.const_null_ptr(),
                    ];
                    for (i, fv) in fields.into_iter().enumerate() {
                        let fp = self.b.struct_gep(self.ts_array_ty, arr, i as u32);
                        self.b.store(fv, fp);
                    }
                    (arr, data)
                } else if let Some(reg) = self.into_region.take() {
                    let (new_fn, new_ty, _, _) = self.get_rt("ts_array_new_in");
                    let arr = self.b.call(
                        new_ty,
                        new_fn.as_value(),
                        &[
                            reg,
                            self.ctx.const_i64(elem_size as i64),
                            self.ctx.const_i64(items.len() as i64),
                            eops,
                            self.ctx.const_i32(i32::from(self.region_closed)),
                        ],
                    );
                    let data = if items.is_empty() {
                        self.ctx.const_null_ptr()
                    } else {
                        let dp = self.b.struct_gep(self.ts_array_ty, arr, 5);
                        self.b.load(self.ctx.ptr_ty(), dp)
                    };
                    (arr, data)
                } else {
                    let (new_fn, new_ty, _, _) = self.get_rt("ts_array_new");
                    let arr = self.b.call(
                        new_ty,
                        new_fn.as_value(),
                        &[self.ctx.const_i64(elem_size as i64), self.ctx.const_i64(items.len() as i64), eops],
                    );
                    let data = if items.is_empty() {
                        self.ctx.const_null_ptr()
                    } else {
                        let dp = self.b.struct_gep(self.ts_array_ty, arr, 5);
                        self.b.load(self.ctx.ptr_ty(), dp)
                    };
                    (arr, data)
                };
                if !items.is_empty() {
                    for (i, it) in items.iter().enumerate() {
                        let (v, vst) = self.emit_operand(body, slots, it);
                        let cv = if *elem == Ty::Void { self.ctx.const_i64(0) } else { self.coerce(v, vst, st) };
                        let ep = self.b.inbounds_gep(lt, data, &[self.ctx.const_i64(i as i64)]);
                        self.b.store(cv, ep);
                    }
                }
                (arr, ScalarTy::Ptr)
            }
            RValue::Object { shape, fields, on_stack, .. } => {
                let owner = FieldOwner::Shape(*shape);
                let st_ty = self.shape_tys[*shape as usize];
                let obj = if *on_stack {
                    let hdr_ty = self.ctx.array_ty(self.ctx.i8_ty(), 8);
                    let blk_ty = self.ctx.struct_ty(&[hdr_ty, st_ty], false);
                    let entry_bb = self.cur_entry_bb.expect("entry_bb active");
                    let cur_bb = self.cur_bb.expect("cur_bb active");
                    self.b.position_at_end(entry_bb);
                    let raw = self.b.alloca(blk_ty);
                    self.b.store(self.ctx.const_null(hdr_ty), raw);
                    self.b.position_at_end(cur_bb);
                    let p = self.b.struct_gep(blk_ty, raw, 1);
                    if fields.len() < self.in_.analysis.shapes[*shape as usize].fields.len() {
                        self.b.store(self.ctx.const_null(st_ty), p);
                    }
                    p
                } else if let Some(reg) = self.into_region.take() {
                    let size = self.layout_size(&owner);
                    self.emit_region_alloc(reg, size, &owner)
                } else {
                    let size = self.layout_size(&owner);
                    let (alloc_fn, alloc_ty, _, _) = self.get_rt("ts_alloc");
                    self.b.call(alloc_ty, alloc_fn.as_value(), &[self.ctx.const_i64(size as i64)])
                };
                for (i, fop) in fields.iter().enumerate() {
                    let (v, vst) = self.emit_operand(body, slots, fop);
                    let want_st = self.field_scalar(&owner, i as u32);
                    let cv = self.coerce(v, vst, want_st);
                    let fp = self.b.struct_gep(st_ty, obj, i as u32);
                    self.b.store(cv, fp);
                }
                (obj, ScalarTy::Ptr)
            }
            RValue::New { class, args, ctor, on_stack } => {
                let owner = FieldOwner::Class(class.clone());
                let st_ty = self.class_tys[class];
                let obj = if *on_stack {
                    let hdr_ty = self.ctx.array_ty(self.ctx.i8_ty(), 8);
                    let blk_ty = self.ctx.struct_ty(&[hdr_ty, st_ty], false);
                    let entry_bb = self.cur_entry_bb.expect("entry_bb active");
                    let cur_bb = self.cur_bb.expect("cur_bb active");
                    self.b.position_at_end(entry_bb);
                    let raw = self.b.alloca(blk_ty);
                    self.b.store(self.ctx.const_null(hdr_ty), raw);
                    self.b.position_at_end(cur_bb);
                    let p = self.b.struct_gep(blk_ty, raw, 1);
                    self.b.store(self.ctx.const_null(st_ty), p);
                    p
                } else if let Some(reg) = self.into_region.take() {
                    let size = self.layout_size(&owner);
                    self.emit_region_alloc(reg, size, &owner)
                } else {
                    let size = self.layout_size(&owner);
                    let (alloc_fn, alloc_ty, _, _) = self.get_rt("ts_alloc");
                    self.b.call(alloc_ty, alloc_fn.as_value(), &[self.ctx.const_i64(size as i64)])
                };
                if *ctor {
                    let ctor_sym = format!("ts.{class}.ctor");
                    if let Some((f, ft, _, param_sts)) = self.fn_sigs.get(&ctor_sym).cloned() {
                        let mut call_args = Vec::with_capacity(args.len() + 1);
                        call_args.push(obj);
                        for (i, aop) in args.iter().enumerate() {
                            let (v, vst) = self.emit_operand(body, slots, aop);
                            let pst = param_sts.get(i + 1).copied().unwrap_or(vst);
                            call_args.push(self.coerce(v, vst, pst));
                        }
                        self.b.call(ft, f.as_value(), &call_args);
                    }
                }
                (obj, ScalarTy::Ptr)
            }
            RValue::NewCell(o) => {
                let (v, _) = self.emit_operand(body, slots, o);
                let (alloc_fn, alloc_ty, _, _) = self.get_rt("ts_alloc");
                let p = self.b.call(alloc_ty, alloc_fn.as_value(), &[self.ctx.const_i64(8)]);
                self.b.store(v, p);
                (p, ScalarTy::Ptr)
            }
            RValue::Closure { func, env, env_shape, kind, function_kind } => {
                let proto = match function_kind {
                    crate::ty::FunctionKind::Generator => -2i64,
                    _ => -1i64,
                };
                let sym = func.trim_start_matches('@');
                let code_val = self.fn_sigs[sym].0.as_value();
                if *kind == ClosureKind::Static {
                    let i32_t = self.ctx.i32_ty();
                    let blk_ty = self.ctx.struct_ty(&[i32_t, i32_t, self.ts_closure_ty], false);
                    let gv = if let Some(&existing) = self.static_closures.get(sym) {
                        existing
                    } else {
                        let nptr = self.ctx.const_null_ptr();
                        let clo_init = self.ctx.const_named_struct(
                            self.ts_closure_ty,
                            &[code_val, nptr, nptr, nptr, nptr, self.ctx.const_i64(proto)],
                        );
                        let blk_init = self.ctx.const_struct(
                            &[self.ctx.const_i32(0), self.ctx.const_i32(0), clo_init],
                            false,
                        );
                        let g = self
                            .m
                            .add_global(blk_ty, &format!("{sym}.value"))
                            .set_linkage(Linkage::Internal)
                            .set_alignment(8)
                            .set_initializer(blk_init);
                        g.set_thread_local(ThreadLocalMode::LocalExec);
                        self.static_closures.insert(sym.to_string(), g);
                        g
                    };
                    let ptr_t = self.ctx.ptr_ty();
                    let tls_fn_ty = self.ctx.fn_ty(ptr_t, &[ptr_t], false);
                    let tls_fn = self.m.get_or_add_function("llvm.threadlocal.address.p0", tls_fn_ty);
                    let at = self.b.call(tls_fn_ty, tls_fn.as_value(), &[gv.as_value()]);
                    let val = self.b.struct_gep(blk_ty, at, 2);
                    return (val, ScalarTy::Ptr);
                }
                let region = self.into_region.take();
                let env_owner = FieldOwner::Env(*env_shape);
                let env_size = self.layout_size(&env_owner);
                let envp = match region {
                    Some(reg) => self.emit_region_alloc(reg, env_size, &env_owner),
                    None => {
                        let (alloc_fn, alloc_ty, _, _) = self.get_rt("ts_alloc");
                        self.b.call(alloc_ty, alloc_fn.as_value(), &[self.ctx.const_i64(env_size as i64)])
                    }
                };
                let env_ty = self.env_tys[*env_shape as usize];
                for (i, e) in env.iter().enumerate() {
                    let (v, vst) = self.emit_operand(body, slots, e);
                    let want_st = self.field_scalar(&env_owner, i as u32);
                    let cv = self.coerce(v, vst, want_st);
                    let fp = self.b.struct_gep(env_ty, envp, i as u32);
                    self.b.store(cv, fp);
                }
                let clo_size = self.layout_size(&FieldOwner::Closure);
                let clo = match region {
                    Some(reg) => {
                        let (ralloc_fn, ralloc_ty, _, _) = self.get_rt("ts_region_alloc");
                        self.b.call(ralloc_ty, ralloc_fn.as_value(), &[reg, self.ctx.const_i64(clo_size as i64)])
                    }
                    None => {
                        let (alloc_fn, alloc_ty, _, _) = self.get_rt("ts_alloc");
                        self.b.call(alloc_ty, alloc_fn.as_value(), &[self.ctx.const_i64(clo_size as i64)])
                    }
                };
                self.b.store(code_val, clo);
                let pe = self.b.struct_gep(self.ts_closure_ty, clo, 1);
                self.b.store(envp, pe);
                let ed = self.drop_helper(&env_owner);
                let pd = self.b.struct_gep(self.ts_closure_ty, clo, 2);
                if *kind == ClosureKind::Founder {
                    let (fam_fn, _, _, _) = self.get_rt("ts_family_env_drop");
                    self.b.store(ed.as_value(), envp);
                    let slot = self.b.inbounds_gep(
                        self.ctx.ptr_ty(),
                        envp,
                        &[self.ctx.const_i64(crate::mir::FAMILY_HEAD as i64)],
                    );
                    self.b.store(clo, slot);
                    self.b.store(fam_fn.as_value(), pd);
                } else {
                    self.b.store(ed.as_value(), pd);
                }
                let identity = if *kind == ClosureKind::Adapter {
                    let orig = env.first().expect("adapter captures original closure");
                    let (ov, _) = self.emit_operand(body, slots, orig);
                    let (id_fn, id_ty, _, _) = self.get_rt("ts_closure_identity");
                    self.b.call(id_ty, id_fn.as_value(), &[ov])
                } else {
                    self.ctx.const_null_ptr()
                };
                let pi = self.b.struct_gep(self.ts_closure_ty, clo, 3);
                self.b.store(identity, pi);
                let pp = self.b.struct_gep(self.ts_closure_ty, clo, 4);
                self.b.store(self.ctx.const_null_ptr(), pp);
                let pproto = self.b.struct_gep(self.ts_closure_ty, clo, 5);
                self.b.store(self.ctx.const_i64(proto), pproto);
                (clo, ScalarTy::Ptr)
            }
            RValue::Call { func, args } => self.emit_call(body, slots, func, args, want, None),
            RValue::ConcatN(parts) | RValue::AppendN(parts) => {
                let helper = if matches!(rv, RValue::AppendN(_)) {
                    "ts_str_append_n"
                } else {
                    "ts_str_concat_n"
                };
                let arr_ty = self.ctx.array_ty(self.ctx.ptr_ty(), parts.len().max(1) as u64);
                let entry_bb = self.cur_entry_bb.expect("entry_bb active");
                let cur_bb = self.cur_bb.expect("cur_bb active");
                self.b.position_at_end(entry_bb);
                let buf = self.b.alloca(arr_ty);
                self.b.position_at_end(cur_bb);
                for (i, p) in parts.iter().enumerate() {
                    let (v, _) = self.emit_operand(body, slots, p);
                    let ep = self.b.inbounds_gep(self.ctx.ptr_ty(), buf, &[self.ctx.const_i64(i as i64)]);
                    self.b.store(v, ep);
                }
                let (f, ft, _, _) = self.get_rt(helper);
                let r = self.b.call(ft, f.as_value(), &[buf, self.ctx.const_i64(parts.len() as i64)]);
                (r, ScalarTy::Ptr)
            }
            other => unreachable!("unsupported RValue in emit_ir: {other:?}"),
        }
    }

    fn emit_binary(
        &mut self,
        body: &Body,
        slots: &[Option<(Value<'ctx>, ScalarTy)>],
        op: BinOp,
        l: &Operand,
        r: &Operand,
    ) -> (Value<'ctx>, ScalarTy) {
        if op == BinOp::Concat {
            let (lv, _) = self.emit_operand(body, slots, l);
            let (rv, _) = self.emit_operand(body, slots, r);
            let (f, ft, _, _) = self.get_rt("ts_str_concat");
            return (self.b.call(ft, f.as_value(), &[lv, rv]), ScalarTy::Ptr);
        }
        let (lv, lst) = self.emit_operand(body, slots, l);
        let (rv, rst) = self.emit_operand(body, slots, r);
        let lst = if lst == ScalarTy::Void { ScalarTy::Ptr } else { lst };
        let rst = if rst == ScalarTy::Void { ScalarTy::Ptr } else { rst };

        // Optional number (`double` holding spare NaN bits) compared against
        // `undefined` or `null` must compare bit patterns, since `fcmp oeq NaN`
        // is always false.
        if matches!(op, BinOp::Eq | BinOp::Ne) {
            let absent_bits = |o: &Operand| match o {
                Operand::Const(Const::Undef) => Some(crate::ty::OPT_NUM_UNDEF),
                Operand::Const(Const::Null) => Some(crate::ty::OPT_NUM_NULL),
                _ => None,
            };
            let pair = match (lst, rst) {
                (ScalarTy::F64, _) => absent_bits(r).map(|bits| (lv, bits)),
                (_, ScalarTy::F64) => absent_bits(l).map(|bits| (rv, bits)),
                _ => None,
            };
            if let Some((val, bits)) = pair {
                let raw = self.b.bitcast(val, self.ctx.i64_ty());
                let pred = if op == BinOp::Eq { IntPred::Eq } else { IntPred::Ne };
                return (self.b.icmp(pred, raw, self.ctx.const_i64(bits as i64)), ScalarTy::I1);
            }
        }

        // String comparisons
        let lty = self.operand_ty(body, l);
        let rty = self.operand_ty(body, r);
        if matches!(lty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
            && matches!(rty.inner(), Ty::Str | Ty::StrLit(_) | Ty::StrSet(_))
            && matches!(op, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
        {
            return match op {
                BinOp::Eq | BinOp::Ne => {
                    let (f, ft, _, _) = self.get_rt("ts_str_eq");
                    let eq = self.b.call(ft, f.as_value(), &[lv, rv]);
                    let b = self.b.icmp(if op == BinOp::Eq { IntPred::Ne } else { IntPred::Eq }, eq, self.ctx.const_i32(0));
                    (b, ScalarTy::I1)
                }
                _ => {
                    let (f, ft, _, _) = self.get_rt("ts_str_cmp");
                    let cmp = self.b.call(ft, f.as_value(), &[lv, rv]);
                    let pred = match op {
                        BinOp::Lt => IntPred::Slt,
                        BinOp::Le => IntPred::Sle,
                        BinOp::Gt => IntPred::Sgt,
                        BinOp::Ge => IntPred::Sge,
                        _ => unreachable!(),
                    };
                    (self.b.icmp(pred, cmp, self.ctx.const_i32(0)), ScalarTy::I1)
                }
            };
        }

        // Bitwise ops always run in i32 (JS ToInt32 / ToUint32) -> i64
        if matches!(op, BinOp::BitAnd | BinOp::BitOr | BinOp::BitXor | BinOp::Shl | BinOp::Shr | BinOp::UShr) {
            let li = self.coerce(lv, lst, ScalarTy::I64);
            let ri = self.coerce(rv, rst, ScalarTy::I64);
            let l32 = self.b.trunc(li, self.ctx.i32_ty());
            let r32 = self.b.trunc(ri, self.ctx.i32_ty());
            let shift_mask = self.b.and(r32, self.ctx.const_i32(31));
            let res32 = match op {
                BinOp::BitAnd => self.b.and(l32, r32),
                BinOp::BitOr => self.b.or(l32, r32),
                BinOp::BitXor => self.b.xor(l32, r32),
                BinOp::Shl => self.b.shl(l32, shift_mask),
                BinOp::Shr => self.b.ashr(l32, shift_mask),
                BinOp::UShr => self.b.lshr(l32, shift_mask),
                _ => unreachable!(),
            };
            let res64 = if op == BinOp::UShr {
                self.b.zext(res32, self.ctx.i64_ty())
            } else {
                self.b.sext(res32, self.ctx.i64_ty())
            };
            return (res64, ScalarTy::I64);
        }

        // Pointer or Bool equality
        if lst == ScalarTy::Ptr && rst == ScalarTy::Ptr {
            let pred = if op == BinOp::Eq { IntPred::Eq } else { IntPred::Ne };
            return (self.b.icmp(pred, lv, rv), ScalarTy::I1);
        }
        if lst == ScalarTy::I1 && rst == ScalarTy::I1 {
            let pred = match op {
                BinOp::Eq => IntPred::Eq,
                BinOp::Ne => IntPred::Ne,
                BinOp::Lt => IntPred::Ult,
                BinOp::Le => IntPred::Ule,
                BinOp::Gt => IntPred::Ugt,
                BinOp::Ge => IntPred::Uge,
                _ => unreachable!(),
            };
            return (self.b.icmp(pred, lv, rv), ScalarTy::I1);
        }

        // Integer arithmetic & comparisons when both operands are i64
        if lst == ScalarTy::I64 && rst == ScalarTy::I64 {
            return match op {
                BinOp::Add => (self.b.nsw_add(lv, rv), ScalarTy::I64),
                BinOp::Sub => (self.b.nsw_sub(lv, rv), ScalarTy::I64),
                BinOp::Mul => (self.b.nsw_mul(lv, rv), ScalarTy::I64),
                BinOp::Div => {
                    let ld = self.b.sitofp(lv, self.ctx.f64_ty());
                    let rd = self.b.sitofp(rv, self.ctx.f64_ty());
                    let v = self.b.fdiv(ld, rd);
                    if self.in_.fast_math {
                        v.set_fast_math(FAST_MATH_ALL);
                    }
                    (v, ScalarTy::F64)
                }
                BinOp::Rem => (self.b.srem(lv, rv), ScalarTy::I64),
                BinOp::Lt => (self.b.icmp(IntPred::Slt, lv, rv), ScalarTy::I1),
                BinOp::Le => (self.b.icmp(IntPred::Sle, lv, rv), ScalarTy::I1),
                BinOp::Gt => (self.b.icmp(IntPred::Sgt, lv, rv), ScalarTy::I1),
                BinOp::Ge => (self.b.icmp(IntPred::Sge, lv, rv), ScalarTy::I1),
                BinOp::Eq => (self.b.icmp(IntPred::Eq, lv, rv), ScalarTy::I1),
                BinOp::Ne => (self.b.icmp(IntPred::Ne, lv, rv), ScalarTy::I1),
                _ => unreachable!(),
            };
        }

        // Floating-point arithmetic & comparisons
        let ld = self.coerce(lv, lst, ScalarTy::F64);
        let rd = self.coerce(rv, rst, ScalarTy::F64);
        match op {
            BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => {
                let v = match op {
                    BinOp::Add => self.b.fadd(ld, rd),
                    BinOp::Sub => self.b.fsub(ld, rd),
                    BinOp::Mul => self.b.fmul(ld, rd),
                    BinOp::Div => self.b.fdiv(ld, rd),
                    BinOp::Rem => self.b.frem(ld, rd),
                    _ => unreachable!(),
                };
                if self.in_.fast_math {
                    v.set_fast_math(FAST_MATH_ALL);
                }
                (v, ScalarTy::F64)
            }
            BinOp::Lt => (self.b.fcmp(RealPred::Olt, ld, rd), ScalarTy::I1),
            BinOp::Le => (self.b.fcmp(RealPred::Ole, ld, rd), ScalarTy::I1),
            BinOp::Gt => (self.b.fcmp(RealPred::Ogt, ld, rd), ScalarTy::I1),
            BinOp::Ge => (self.b.fcmp(RealPred::Oge, ld, rd), ScalarTy::I1),
            BinOp::Eq => (self.b.fcmp(RealPred::Oeq, ld, rd), ScalarTy::I1),
            BinOp::Ne => (self.b.fcmp(RealPred::Une, ld, rd), ScalarTy::I1),
            _ => unreachable!(),
        }
    }

    fn emit_unary(
        &mut self,
        body: &Body,
        slots: &[Option<(Value<'ctx>, ScalarTy)>],
        op: UnOp,
        o: &Operand,
    ) -> (Value<'ctx>, ScalarTy) {
        let (v, st) = self.emit_operand(body, slots, o);
        match op {
            UnOp::Neg => {
                if st == ScalarTy::I64 {
                    (self.b.nsw_sub(self.ctx.const_i64(0), v), ScalarTy::I64)
                } else {
                    let d = self.coerce(v, st, ScalarTy::F64);
                    (self.b.fneg(d), ScalarTy::F64)
                }
            }
            UnOp::Not => {
                let b = self.coerce(v, st, ScalarTy::I1);
                (self.b.xor(b, self.ctx.const_i1(true)), ScalarTy::I1)
            }
            UnOp::BitNot => {
                let i = self.coerce(v, st, ScalarTy::I64);
                let i32v = self.b.trunc(i, self.ctx.i32_ty());
                let inv = self.b.xor(i32v, self.ctx.const_i32(-1));
                (self.b.sext(inv, self.ctx.i64_ty()), ScalarTy::I64)
            }
            UnOp::Trunc32 => {
                let i = self.coerce(v, st, ScalarTy::I64);
                let i32v = self.b.trunc(i, self.ctx.i32_ty());
                (self.b.sext(i32v, self.ctx.i64_ty()), ScalarTy::I64)
            }
            UnOp::ToUint32 => {
                let i = self.coerce(v, st, ScalarTy::I64);
                let i32v = self.b.trunc(i, self.ctx.i32_ty());
                (self.b.zext(i32v, self.ctx.i64_ty()), ScalarTy::I64)
            }
        }
    }

    fn emit_call(
        &mut self,
        body: &Body,
        slots: &[Option<(Value<'ctx>, ScalarTy)>],
        callee: &Callee,
        args: &[Operand],
        want: Option<ScalarTy>,
        unwind: Option<(BasicBlock<'ctx>, BasicBlock<'ctx>)>,
    ) -> (Value<'ctx>, ScalarTy) {
        let do_call = |b: &Builder<'ctx>,
                       ft: Type<'ctx>,
                       target: Value<'ctx>,
                       vals: &[Value<'ctx>]|
         -> Value<'ctx> {
            if let Some((cont, pad)) = unwind {
                let v = b.invoke(ft, target, vals, cont, pad);
                b.position_at_end(cont);
                v
            } else {
                b.call(ft, target, vals)
            }
        };
        match callee {
            Callee::Static(name) => {
                let sym = name.trim_start_matches('@');
                let (f, ft, ret_st, param_sts) = self.fn_sigs[sym].clone();
                let mut vals = Vec::with_capacity(args.len());
                for (i, aop) in args.iter().enumerate() {
                    let (v, st) = self.emit_operand(body, slots, aop);
                    let pst = param_sts.get(i).copied().unwrap_or(st);
                    vals.push(self.coerce(v, st, pst));
                }
                let res = do_call(self.b, ft, f.as_value(), &vals);
                (res, ret_st)
            }
            Callee::Runtime(name) => {
                let mut rt_name = *name;
                let mut vals = Vec::with_capacity(args.len() + 2);
                let mut closed_arg = None;
                if let Some(info) = rt::find(rt_name)
                    && let Some(twin) = info.own.region
                    && let Some(reg) = self.into_region.take()
                {
                    rt_name = twin;
                    vals.push(reg);
                    if let Some(twin_info) = rt::find(twin)
                        && twin_info.params.len() == args.len() + 2
                    {
                        closed_arg = Some(self.region_closed);
                    }
                }
                let (f, ft, ret_st, param_sts) = self.get_rt(rt_name);
                let skip = vals.len();
                for (i, aop) in args.iter().enumerate() {
                    let (v, st) = self.emit_operand(body, slots, aop);
                    let pst = param_sts.get(i + skip).copied().unwrap_or(st);
                    vals.push(self.coerce(v, st, pst));
                }
                if let Some(closed) = closed_arg {
                    vals.push(self.ctx.const_i32(i32::from(closed)));
                }
                let res = do_call(self.b, ft, f.as_value(), &vals);
                (res, ret_st)
            }
            Callee::Native(sig) => {
                self.emit_native_call_direct(body, slots, sig, args, do_call)
            }
            Callee::Closure(_) | Callee::Lambda { .. } => {
                let (f_op, known) = match callee {
                    Callee::Closure(f) => (f, None),
                    Callee::Lambda { func, closure } => (closure, Some(func.as_str())),
                    _ => unreachable!(),
                };
                let (clo, _) = self.emit_operand(body, slots, f_op);
                let code = match known {
                    Some(name) => self.fn_sigs[name.trim_start_matches('@')].0.as_value(),
                    None => self.b.load(self.ctx.ptr_ty(), clo),
                };
                let pe = self.b.struct_gep(self.ts_closure_ty, clo, 1);
                let env = self.b.load(self.ctx.ptr_ty(), pe);
                let mut vals = Vec::with_capacity(args.len() + 1);
                let mut param_tys = Vec::with_capacity(args.len() + 1);
                vals.push(env);
                param_tys.push(self.ctx.ptr_ty());
                let last = args.len().saturating_sub(1);
                for (i, aop) in args.iter().enumerate() {
                    let (v, st) = self.emit_operand(body, slots, aop);
                    let st = if st == ScalarTy::Void { ScalarTy::Ptr } else { st };
                    let target_st = if i == last {
                        ScalarTy::I64
                    } else if st == ScalarTy::I64 {
                        ScalarTy::F64
                    } else {
                        st
                    };
                    vals.push(self.coerce(v, st, target_st));
                    param_tys.push(target_st.to_llvm(self.ctx));
                }
                let ret_st = match want {
                    Some(ScalarTy::I64) => ScalarTy::F64,
                    Some(s) => s,
                    None => ScalarTy::Void,
                };
                let fn_ty = self.ctx.fn_ty(ret_st.to_llvm(self.ctx), &param_tys, false);
                let res = do_call(self.b, fn_ty, code, &vals);
                (res, ret_st)
            }
            Callee::Intrinsic(name, ret_ll) => {
                let ret_st = ScalarTy::from_ll(ret_ll);
                let base_name = name.trim_start_matches('@');
                let mut arg_vals = Vec::with_capacity(args.len());
                let mut param_tys = Vec::with_capacity(args.len());
                for aop in args {
                    let (v, st) = self.emit_operand(body, slots, aop);
                    let target_st = if *ret_ll == "double" { ScalarTy::F64 } else { st };
                    arg_vals.push(self.coerce(v, st, target_st));
                    param_tys.push(target_st.to_llvm(self.ctx));
                }
                let fn_ty = self.ctx.fn_ty(ret_st.to_llvm(self.ctx), &param_tys, false);
                let f = self.m.get_or_add_function(base_name, fn_ty);
                let res = self.b.call(fn_ty, f.as_value(), &arg_vals);
                (res, ret_st)
            }
            other => unreachable!("unsupported callee in emit_ir: {other:?}"),
        }
    }

    fn emit_native_call_direct(
        &mut self,
        body: &Body,
        slots: &[Option<(Value<'ctx>, ScalarTy)>],
        sig: &crate::ty::NativeSig,
        args: &[Operand],
        do_call: impl FnOnce(&Builder<'ctx>, Type<'ctx>, Value<'ctx>, &[Value<'ctx>]) -> Value<'ctx>,
    ) -> (Value<'ctx>, ScalarTy) {
        use crate::ty::{NativeFlags, NativeType as N};
        let i64_ty = self.ctx.i64_ty();
        let ptr_ty = self.ctx.ptr_ty();
        let llvm_ty = |nt: N| -> Type<'ctx> {
            match nt {
                N::Void => self.ctx.void_ty(),
                N::Bool => self.ctx.i1_ty(),
                N::I8 | N::U8 => self.ctx.i8_ty(),
                N::I16 | N::U16 => self.ctx.i16_ty(),
                N::I32 | N::U32 => self.ctx.i32_ty(),
                N::I53 | N::I64 | N::U64 | N::Isize | N::Usize => self.ctx.i64_ty(),
                N::F32 => self.ctx.f32_ty(),
                N::F64 => self.ctx.f64_ty(),
                _ => self.ctx.ptr_ty(),
            }
        };
        let mut param_tys: Vec<Type<'ctx>> = Vec::with_capacity(sig.params.len() + 2);
        let mut param_attrs: Vec<(u32, &'static str)> = Vec::new();
        for p in &sig.params {
            let idx = (param_tys.len() + 1) as u32;
            match p.ty {
                N::Slice(_) => {
                    param_tys.push(ptr_ty);
                    if p.nocapture { param_attrs.push((idx, "nocapture")); }
                    if p.readonly { param_attrs.push((idx, "readonly")); }
                    param_tys.push(i64_ty);
                }
                _ => {
                    param_tys.push(llvm_ty(p.ty));
                    if let Some(ext) = p.ty.llvm_ext_attr() {
                        param_attrs.push((idx, ext));
                    }
                    if p.ty.is_pointer_param() {
                        if p.nocapture { param_attrs.push((idx, "nocapture")); }
                        if p.readonly { param_attrs.push((idx, "readonly")); }
                    }
                }
            }
        }
        let ret_ty = llvm_ty(sig.ret);
        let fn_ty = self.ctx.fn_ty(ret_ty, &param_tys, false);
        let sym = sig.symbol.trim_start_matches('@');
        let func = self.m.get_or_add_function(sym, fn_ty);
        if !sig.unwinds() {
            self.ctx.add_enum_attr(func, ATTR_FN_INDEX, "nounwind", 0);
        }
        if sig.flags.has(NativeFlags::PURE) || sig.flags.has(NativeFlags::READONLY) {
            self.ctx.add_enum_attr(func, ATTR_FN_INDEX, "willreturn", 0);
        }
        if let Some(ext) = sig.ret.llvm_ext_attr() {
            self.ctx.add_enum_attr(func, 0, ext, 0);
        }
        for (idx, attr) in param_attrs {
            self.ctx.add_enum_attr(func, idx, attr, 0);
        }

        let mut vals: Vec<Value<'ctx>> = Vec::with_capacity(param_tys.len());
        for (aop, p) in args.iter().zip(&sig.params) {
            match p.ty {
                N::CStr => {
                    if let Operand::Const(Const::Str(id)) = aop {
                        vals.push(self.str_data_globals[*id as usize].as_value());
                    } else {
                        let (v, st) = self.emit_operand(body, slots, aop);
                        let sp = self.coerce(v, st, ScalarTy::Ptr);
                        let cstr_ty = self.ctx.fn_ty(ptr_ty, &[ptr_ty], false);
                        let cstr_fn = self.m.get_or_add_function("ferrits_str_cstr", cstr_ty);
                        self.ctx.add_enum_attr(cstr_fn, ATTR_FN_INDEX, "nounwind", 0);
                        vals.push(self.b.call(cstr_ty, cstr_fn.as_value(), &[sp]));
                    }
                }
                N::Slice(_) => {
                    let (v, st) = self.emit_operand(body, slots, aop);
                    let arr = self.coerce(v, st, ScalarTy::Ptr);
                    let lp = self.b.struct_gep(self.ts_array_ty, arr, 2);
                    let len64 = self.b.load(i64_ty, lp);
                    let dp = self.b.struct_gep(self.ts_array_ty, arr, 5);
                    let raw = self.b.load(ptr_ty, dp);
                    let empty = self.b.icmp(IntPred::Eq, len64, self.ctx.const_i64(0));
                    let ptr_val = self.b.select(empty, self.ctx.const_null_ptr(), raw);
                    vals.push(ptr_val);
                    vals.push(len64);
                }
                _ => {
                    let (v, st) = self.emit_operand(body, slots, aop);
                    let cv = match (p.ty, st) {
                        (N::Bool, ScalarTy::I1) => v,
                        (N::Bool, _) => self.coerce(v, st, ScalarTy::I1),
                        (N::I8 | N::I16 | N::I32, ScalarTy::I64) => self.b.trunc(v, llvm_ty(p.ty)),
                        (N::I8 | N::I16 | N::I32, ScalarTy::F64) => self.b.fptosi(v, llvm_ty(p.ty)),
                        (N::U8 | N::U16 | N::U32, ScalarTy::I64) => self.b.trunc(v, llvm_ty(p.ty)),
                        (N::U8 | N::U16 | N::U32, ScalarTy::F64) => self.b.fptoui(v, llvm_ty(p.ty)),
                        (N::I53, _) => self.coerce(v, st, ScalarTy::I64),
                        (N::F32, ScalarTy::F64) => self.b.fptrunc(v, self.ctx.f32_ty()),
                        (N::F32, ScalarTy::I64) => self.b.sitofp(v, self.ctx.f32_ty()),
                        (N::F64, _) => self.coerce(v, st, ScalarTy::F64),
                        _ => self.coerce(v, st, ScalarTy::Ptr),
                    };
                    vals.push(cv);
                }
            }
        }

        let res = do_call(self.b, fn_ty, func.as_value(), &vals);
        match sig.ret {
            N::Void => (res, ScalarTy::Void),
            N::Bool => (res, ScalarTy::I1),
            N::I8 | N::I16 | N::I32 => (self.b.sext(res, i64_ty), ScalarTy::I64),
            N::U8 | N::U16 | N::U32 => (self.b.zext(res, i64_ty), ScalarTy::I64),
            N::I53 => (res, ScalarTy::I64),
            N::F32 => (self.b.fpext(res, self.ctx.f64_ty()), ScalarTy::F64),
            N::F64 => (res, ScalarTy::F64),
            _ => (res, ScalarTy::Ptr),
        }
    }
}

fn body_may_unwind(body: &Body) -> bool {
    for blk in &body.blocks {
        match &blk.term {
            Term::Throw { .. } | Term::Resume => return true,
            Term::Call { unwind: Some(_), .. } => return true,
            Term::Call { func, .. } if callee_may_unwind(func) => return true,
            _ => {}
        }
        for s in &blk.stmts {
            if let StmtKind::Assign(_, RValue::Call { func, .. })
            | StmtKind::Eval(RValue::Call { func, .. }) = &s.kind
                && callee_may_unwind(func)
            {
                return true;
            }
        }
    }
    false
}

fn callee_may_unwind(c: &Callee) -> bool {
    match c {
        Callee::Runtime(n) => rt::find(n).is_none_or(|r| r.unwinds()),
        Callee::Native(sig) => sig.unwinds(),
        Callee::Intrinsic(..) | Callee::Foreign { .. } => false,
        Callee::Static(_) | Callee::Lambda { .. } | Callee::Closure(_) | Callee::Virtual { .. } | Callee::Bound { .. } => true,
    }
}

fn sanitise_ty_name(s: &str) -> String {
    s.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '.' }).collect()
}

fn ll_size_align(ll: &str, ptr_bytes: u64) -> (u64, u64) {
    match ll {
        "double" | "i64" => (8, 8),
        "i32" | "float" => (4, 4),
        "i16" => (2, 2),
        "i1" | "i8" => (1, 1),
        "ptr" => (ptr_bytes, ptr_bytes),
        _ => (8, 8),
    }
}

fn struct_size(fields: impl IntoIterator<Item = (u64, u64)>) -> u64 {
    let mut size = 0u64;
    let mut align = 1u64;
    for (s, a) in fields {
        size = size.div_ceil(a) * a;
        size += s;
        align = align.max(a);
    }
    (size.div_ceil(align) * align).max(1)
}

/// Extracts `"key"="value"` pairs from `cpu::Config::function_attributes` (e.g.
/// `"target-cpu"="znver4" "target-features"="+avx2,..."`).
fn parse_target_attrs(raw: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut rest = raw.trim();
    while !rest.is_empty() {
        let Some(after_q1) = rest.strip_prefix('"') else {
            rest = rest.split_once(' ').map_or("", |(_, r)| r.trim_start());
            continue;
        };
        let Some((k, after_k)) = after_q1.split_once('"') else { break };
        let Some(after_eq) = after_k.strip_prefix("=\"") else {
            rest = after_k.trim_start();
            continue;
        };
        let Some((v, after_v)) = after_eq.split_once('"') else { break };
        out.push((k.to_string(), v.to_string()));
        rest = after_v.trim_start();
    }
    out
}
