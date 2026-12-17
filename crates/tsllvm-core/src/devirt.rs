//! Turning calls through closures into direct calls.
//!
//! `a.map((x) => x * 2)` builds a closure and then calls it through the code
//! pointer inside it, once per element. LLVM cannot see through that: the
//! indirect call survives `-O3`, the lambda never inlines, and a loop that
//! would otherwise vectorise cannot.
//!
//! This module provides two complementary analyses:
//! 1. **Whole-program Steensgaard points-to (`run_whole_program`)**: tracks
//!    closure flow across parameters, returns, per-slot closure environments,
//!    object/class/tuple fields, containers, cells, and module globals in
//!    linear time. When a `Callee::Closure` site's equivalence class never
//!    reads from `LOOSE` (`unknown`/runtime/foreign sources) and holds strictly
//!    one ABI-compatible target, it rewrites the call unconditionally to
//!    `Callee::Lambda`. When `guard_poly` is enabled and the class holds 2..=3
//!    ABI-compatible targets, it emits a guarded code-pointer dispatch.
//! 2. **Intra-procedural copy propagation + type-based guarding (`run`)**:
//!    recovers known lambdas assigned within a single body and guards calls
//!    whose `Ty::Fn` has at most `MAX_TARGETS` closures program-wide.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::infer::Analysis;
use crate::mir::*;
use crate::rt::{Answer, Contents, Keeps};
use crate::ty::{FnTy, Repr, Ty};

/// How many lambdas a call is tested against before falling back to an indirect
/// call: few enough that the tests cost less than the call they avoid, and
/// enough for a callback a handful of lambdas share.
const MAX_TARGETS: usize = 3;

const NONE: u32 = u32::MAX;
/// The class every loosely typed or external position feeds/reads.
const LOOSE: u32 = 0;

/// Program-wide tables needed by whole-program closure devirtualisation.
pub struct DevirtCtx<'a> {
    pub analysis: &'a Analysis,
    pub witnesses: &'a BTreeMap<String, WitnessTable>,
    pub envs: &'a [Vec<EnvSlot>],
    pub fn_thunks: &'a BTreeSet<String>,
    pub global_types: &'a HashMap<String, Ty>,
}

/// The lambdas each function type's closures are made from, where there are
/// few enough of them to test for, in the order the program first makes them.
pub fn targets(bodies: &[Body]) -> HashMap<Ty, Vec<String>> {
    let mut targets: HashMap<Ty, Option<Vec<String>>> = HashMap::default();
    for body in bodies {
        for block in &body.blocks {
            for stmt in &block.stmts {
                let StmtKind::Assign(Place::Local(local), RValue::Closure { func, .. } | RValue::Member { func, .. }) =
                    &stmt.kind
                else {
                    continue;
                };
                let ty = body.ty_of(*local).inner();
                if !matches!(ty, Ty::Fn(_)) { continue; }
                let entry = targets.entry(ty.clone()).or_insert_with(|| Some(Vec::new()));
                if let Some(list) = entry
                    && !list.contains(func)
                {
                    if list.len() == MAX_TARGETS {
                        *entry = None;
                    } else {
                        list.push(func.clone());
                    }
                }
            }
        }
    }
    targets.into_iter().filter_map(|(ty, list)| list.filter(|l| !l.is_empty()).map(|l| (ty, l))).collect()
}

/// Intra-procedural copy-propagation devirtualisation (no speculative guards).
pub fn run_local(body: &mut Body) -> usize {
    let n = body.locals.len();
    // `None` is "nothing assigned yet", `Some(None)` is "known to be unknown".
    let mut known: Vec<Option<Option<String>>> = vec![None; n];
    let mut copies: Vec<Vec<LocalId>> = vec![Vec::new(); n];

    let note = |known: &mut Vec<Option<Option<String>>>, l: LocalId, v: Option<String>| {
        let slot = &mut known[l as usize];
        match slot {
            None => *slot = Some(v),
            // Two assignments have to agree, or the local could be either.
            Some(cur) if *cur != v => *cur = None,
            Some(_) => {}
        }
    };

    for b in &body.blocks {
        for st in &b.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            match rv {
                RValue::Closure { func, .. } | RValue::Member { func, .. } => {
                    note(&mut known, *l, Some(func.clone()));
                }
                RValue::Use(o) => match o.place() {
                    Some(Place::Local(m)) => copies[*l as usize].push(*m),
                    _ => note(&mut known, *l, None),
                },
                RValue::Load(Place::Local(m)) => copies[*l as usize].push(*m),
                _ => note(&mut known, *l, None),
            }
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } = &b.term
        {
            note(&mut known, *l, None);
        }
    }
    for &p in &body.params {
        known[p as usize] = Some(None);
    }

    let mut changed = true;
    while changed {
        changed = false;
        for i in 0..n {
            if copies[i].is_empty() {
                continue;
            }
            let mut merged: Option<Option<String>> = known[i].clone();
            for &m in &copies[i] {
                let from = known[m as usize].clone().unwrap_or(Some(String::new()));
                merged = match merged {
                    None => Some(from),
                    Some(cur) if cur == from => Some(cur),
                    Some(_) => Some(None),
                };
            }
            if merged != known[i] {
                known[i] = merged;
                changed = true;
            }
        }
    }

    let lookup: HashMap<LocalId, String> = (0..n)
        .filter_map(|i| match &known[i] {
            Some(Some(f)) if !f.is_empty() => Some((i as LocalId, f.clone())),
            _ => None,
        })
        .collect();
    let mut hits = 0;
    let mut rewrite = |func: &mut Callee| {
        let Callee::Closure(o) = func else { return };
        let Some(l) = o.local() else { return };
        let Some(name) = lookup.get(&l) else { return };
        *func = Callee::Lambda { func: name.clone(), closure: o.clone() };
        hits += 1;
    };
    for b in &mut body.blocks {
        for st in &mut b.stmts {
            match &mut st.kind {
                StmtKind::Assign(_, RValue::Call { func, .. })
                | StmtKind::Eval(RValue::Call { func, .. }) => rewrite(func),
                _ => {}
            }
        }
        if let Term::Call { func, .. } = &mut b.term {
            rewrite(func);
        }
    }
    hits
}

pub fn run(body: &mut Body, targets: &HashMap<Ty, Vec<String>>) -> usize {
    run_local(body) + guard_targets(body, targets)
}

fn guard_targets(body: &mut Body, targets: &HashMap<Ty, Vec<String>>) -> usize {
    let initial_blocks = body.blocks.len();
    let mut hits = 0;
    for block in 0..initial_blocks as BlockId {
        if body.blocks[block as usize].unlikely {
            continue;
        }
        let target = match &body.blocks[block as usize].term {
            Term::Call { func, .. } => guarded_targets(body, func, targets),
            _ => None,
        };
        if let Some((closure, list)) = target {
            let original = std::mem::replace(&mut body.blocks[block as usize].term, Term::Unreachable);
            let Term::Call { func, args, dest, ret, unwind } = original else { unreachable!() };
            let (directs, fallback) = branch_on_code(body, block, closure.clone(), &list);
            for (direct, target) in directs.into_iter().zip(list) {
                body.blocks[direct as usize].term = Term::Call {
                    func: Callee::Lambda { func: target, closure: closure.clone() },
                    args: args.clone(),
                    dest: dest.clone(),
                    ret,
                    unwind,
                };
            }
            body.blocks[fallback as usize].term = Term::Call { func, args, dest, ret, unwind };
            hits += 1;
        }
        for index in (0..body.blocks[block as usize].stmts.len()).rev() {
            let target = match &body.blocks[block as usize].stmts[index].kind {
                StmtKind::Assign(_, RValue::Call { func, .. }) | StmtKind::Eval(RValue::Call { func, .. }) => {
                    guarded_targets(body, func, targets)
                }
                _ => None,
            };
            let Some((closure, list)) = target else { continue };
            let join = body.new_block();
            body.blocks[join as usize].stmts = body.blocks[block as usize].stmts.split_off(index + 1);
            body.blocks[join as usize].term = std::mem::replace(&mut body.blocks[block as usize].term, Term::Unreachable);
            let original = body.blocks[block as usize].stmts.pop().expect("call statement");
            let (directs, fallback) = branch_on_code(body, block, closure.clone(), &list);
            for (direct, target) in directs.into_iter().zip(list) {
                let mut specialized = original.clone();
                match &mut specialized.kind {
                    StmtKind::Assign(_, RValue::Call { func, .. }) | StmtKind::Eval(RValue::Call { func, .. }) => {
                        *func = Callee::Lambda { func: target, closure: closure.clone() };
                    }
                    _ => unreachable!(),
                }
                body.blocks[direct as usize].stmts.push(specialized);
                body.blocks[direct as usize].term = Term::Goto(join);
            }
            body.blocks[fallback as usize].stmts.push(original);
            body.blocks[fallback as usize].term = Term::Goto(join);
            hits += 1;
        }
    }
    hits
}

fn guarded_targets(body: &Body, callee: &Callee, targets: &HashMap<Ty, Vec<String>>) -> Option<(Operand, Vec<String>)> {
    let Callee::Closure(closure) = callee else { return None };
    let Some(Place::Local(local)) = closure.place() else { return None };
    let decl = &body.locals[*local as usize];
    if decl.boxed || decl.cell {
        return None;
    }
    let list = targets.get(decl.ty.inner())?;
    Some((closure.clone(), list.clone()))
}

/// The code pointer tested against each target in turn, a block for each
/// match, and the fallback the last test leaves, which is `unlikely`: a value
/// of the type that did not come from one of them.
fn branch_on_code(body: &mut Body, block: BlockId, closure: Operand, targets: &[String]) -> (Vec<BlockId>, BlockId) {
    let code = body.new_temp(Ty::Undef, Repr::F64);
    let base = closure.local().expect("a guarded closure is a local");
    body.blocks[block as usize].stmts.push(Stmt::new(StmtKind::Assign(Place::Local(code), RValue::Load(
        Place::Field { base, index: 0, owner: FieldOwner::Closure },
    )), Default::default()));
    let mut at = block;
    let mut directs = Vec::with_capacity(targets.len());
    for target in targets {
        let matches = body.new_temp(Ty::Bool, Repr::Int);
        body.blocks[at as usize].stmts.push(Stmt::new(StmtKind::Assign(Place::Local(matches), RValue::Binary(
            BinOp::Eq, Operand::Copy(Place::Local(code)), Operand::Const(Const::FnRef(target.to_string())),
        )), Default::default()));
        let direct = body.new_block();
        let next = body.new_block();
        body.blocks[at as usize].term = Term::If { cond: Operand::Copy(Place::Local(matches)), then: direct, else_: next };
        directs.push(direct);
        at = next;
    }
    body.blocks[at as usize].unlikely = true;
    (directs, at)
}

// ---------------------------------------------------------------------------
// Whole-program Steensgaard monomorphic closure devirtualisation
// ---------------------------------------------------------------------------

#[derive(Clone, PartialEq, Eq, Hash)]
enum Key {
    Field(FieldOwner, u32),
    Contents(Ty),
    Cell(Ty),
    Ret(u32),
    Global(String),
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum SlotKey {
    Virtual(String, u32),
    Bound(Option<u32>, u32),
}

#[derive(Default)]
struct SlotHub {
    params: Vec<Option<(u32, bool)>>,
    ret: Option<(u32, bool)>,
}

struct ClosureCall {
    callee: u32,
    args: Vec<u32>,
    dest: u32,
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ClosureAbi {
    params: Vec<&'static str>,
    ret: &'static str,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PolyMode {
    Off,
    Exact,
    Loose,
}

enum CallPlan {
    Mono(String),
    Poly(Vec<String>),
}

enum CallLoc {
    Stmt(BlockId, usize),
    Term(BlockId),
}

struct MonoEdit {
    loc: CallLoc,
    target: String,
}

struct PolyGuard {
    loc: CallLoc,
    targets: Vec<String>,
}

#[derive(Default)]
struct BodyEdits {
    mono: Vec<MonoEdit>,
    poly: Vec<PolyGuard>,
}

fn has_closure_call(body: &Body) -> bool {
    body.blocks.iter().any(|b| {
        matches!(b.term, Term::Call { func: Callee::Closure(_), .. })
            || b.stmts.iter().any(|st| {
                matches!(
                    st.kind,
                    StmtKind::Assign(_, RValue::Call { func: Callee::Closure(_), .. })
                        | StmtKind::Eval(RValue::Call { func: Callee::Closure(_), .. })
                )
            })
    })
}

/// Which blocks of `body` belong to at least one cycle in the CFG.
fn loop_blocks(body: &Body) -> Vec<bool> {
    let mut in_loop = vec![false; body.blocks.len()];
    for comp in crate::mir::cycles(body) {
        for bid in comp {
            if let Some(slot) = in_loop.get_mut(bid as usize) {
                *slot = true;
            }
        }
    }
    in_loop
}

/// Whether `body` is the program's entry or entry-module top-level initialiser
/// (where top-level user callbacks and their adapters are constructed).
fn is_entry_init_body(body: &Body) -> bool {
    body.is_entry
        || body.name == "ts.init.file.0"
        || body.name.starts_with("ts.init.file.0.")
}

fn fn_typed(ty: &Ty) -> bool {
    matches!(ty.inner(), Ty::Fn(_))
}

fn container(ty: &Ty) -> Option<Ty> {
    match ty.inner() {
        t @ (Ty::Array(_) | Ty::Dict(_) | Ty::Set(_) | Ty::Map(..) | Ty::Promise(_) | Ty::Iter(_)) => {
            Some(t.clone())
        }
        Ty::ReadableStream(_) | Ty::StreamController(_) => {
            Some(Ty::ReadableStream(Arc::new(Ty::Unknown)))
        }
        Ty::WritableStream(_) | Ty::WritableController => {
            Some(Ty::WritableStream(Arc::new(Ty::Unknown)))
        }
        t @ (Ty::EventTarget | Ty::StreamWrap) => Some(t.clone()),
        _ => None,
    }
}

fn holds_functions(ty: &Ty) -> bool {
    matches!(
        ty.inner(),
        Ty::EventTarget
            | Ty::ReadableStream(_)
            | Ty::StreamController(_)
            | Ty::WritableStream(_)
            | Ty::WritableController
            | Ty::StreamWrap
    )
}

fn held(ty: &Ty) -> Option<Ty> {
    match ty.inner() {
        Ty::Array(e) | Ty::Dict(e) | Ty::Set(e) | Ty::Promise(e) | Ty::Iter(e) => Some((**e).clone()),
        Ty::Map(_, v) => Some((**v).clone()),
        _ => None,
    }
}

fn bits_locals(b: &Body) -> HashSet<LocalId> {
    let mut out = HashSet::default();
    for block in &b.blocks {
        for st in &block.stmts {
            if let StmtKind::Assign(p, rv) = &st.kind {
                match rv {
                    RValue::ToBits(_) => {
                        if let Place::Local(l) = p {
                            out.insert(*l);
                        }
                    }
                    RValue::FromBits(
                        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)),
                        _,
                    ) => {
                        out.insert(*l);
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

fn compute_loose(
    a: &Analysis,
    witnesses: &BTreeMap<String, WitnessTable>,
) -> (Vec<bool>, HashSet<u32>) {
    let mut receivers: HashMap<u32, Vec<&Ty>> = HashMap::default();
    for table in witnesses.values() {
        if let Some(view) = table.view {
            receivers.entry(view).or_default().push(&table.receiver);
        }
    }
    let mut sum_loose = vec![false; a.sums.len()];
    let mut iface_loose: HashSet<u32> = HashSet::default();
    let ty_loose = |ty: &Ty, sum_loose: &[bool], iface_loose: &HashSet<u32>| -> bool {
        match ty.inner() {
            Ty::Unknown | Ty::Described | Ty::Fn(_) => true,
            Ty::Sum(s) => sum_loose.get(*s as usize).copied().unwrap_or(true),
            Ty::Iface(v) => iface_loose.contains(v),
            _ => false,
        }
    };
    loop {
        let mut changed = false;
        for (i, sum) in a.sums.iter().enumerate() {
            if !sum_loose[i]
                && sum.members.iter().any(|m| ty_loose(m, &sum_loose, &iface_loose))
            {
                sum_loose[i] = true;
                changed = true;
            }
        }
        for (&view, rs) in &receivers {
            if !iface_loose.contains(&view)
                && rs.iter().any(|r| ty_loose(r, &sum_loose, &iface_loose))
            {
                iface_loose.insert(view);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    (sum_loose, iface_loose)
}

/// Returns `true` if a `Callee::Runtime` helper can never invoke a callback
/// argument it is handed.
fn is_non_invoking_rt(name: &str, contents: Contents) -> bool {
    matches!(
        contents,
        Contents::Untouched | Contents::AddsElements | Contents::AddsValues | Contents::WritesValues
    ) && !name.contains("sort")
        && !name.contains("then")
        && !name.contains("timer")
        && !name.contains("timeout")
        && !name.contains("interval")
        && !name.contains("immediate")
        && !name.contains("listener")
        && !name.contains("stream")
        && !name.contains("promise")
        && !name.contains("callback")
        && !name.contains("hook")
        && !name.contains("spawn")
}

fn body_closure_abi(body: &Body) -> Option<ClosureAbi> {
    if body.env_shape.is_none()
        || body.coroutine.is_some()
        || body.is_entry
        || body.is_worker
        || body.is_teardown
        || body.returns_bits
    {
        return None;
    }
    let mut params: Vec<&'static str> = body
        .params
        .iter()
        .map(|&p| {
            let d = &body.locals[p as usize];
            if p == 0 {
                "ptr"
            } else if body.argc == Some(p) {
                "i64"
            } else if d.ty.is_num() {
                "double"
            } else if d.boxed || d.cell || d.ty == Ty::Void {
                "ptr"
            } else {
                d.ty.ll_repr(body.repr_of(p))
            }
        })
        .collect();
    if body.argc.is_none() {
        params.push("i64");
    }
    let ret = if body.ret.0.is_num() {
        "double"
    } else {
        body.ret.0.ll_ret_repr(body.ret.1)
    };
    Some(ClosureAbi { params, ret })
}

struct InitDefs<'a> {
    stmt_defs: Vec<u32>,
    stmt_loc: Vec<Option<(BlockId, usize)>>,
    term_defs: Vec<u32>,
    term_callee: Vec<Option<&'a Callee>>,
    term_loc: Vec<Option<BlockId>>,
}

impl<'a> InitDefs<'a> {
    fn compute(body: &'a Body) -> Self {
        let n = body.locals.len();
        let mut is_param = vec![false; n];
        let mut stmt_defs = vec![0u32; n];
        let mut stmt_loc: Vec<Option<(BlockId, usize)>> = vec![None; n];
        let mut term_defs = vec![0u32; n];
        let mut term_callee: Vec<Option<&'a Callee>> = vec![None; n];
        let mut term_bb: Vec<Option<BlockId>> = vec![None; n];
        let mut undef_count = vec![0u32; n];
        let mut undef_loc: Vec<Option<(BlockId, usize)>> = vec![None; n];
        let mut real_stmt_defs = vec![0u32; n];
        let mut real_stmt_loc: Vec<Option<(BlockId, usize)>> = vec![None; n];

        for &p in &body.params {
            if (p as usize) < n {
                is_param[p as usize] = true;
                stmt_defs[p as usize] = 1;
                real_stmt_defs[p as usize] = 1;
            }
        }
        for (bi, blk) in body.blocks.iter().enumerate() {
            let bb = bi as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                if let Some(w) = crate::mir::statement_effects(&st.kind).1 {
                    let wi = w as usize;
                    if wi < n {
                        stmt_defs[wi] = stmt_defs[wi].saturating_add(1);
                        if stmt_defs[wi] == 1 {
                            stmt_loc[wi] = Some((bb, si));
                        } else {
                            stmt_loc[wi] = None;
                        }
                        let is_undef_init = matches!(
                            &st.kind,
                            StmtKind::Assign(
                                Place::Local(_),
                                RValue::Use(Operand::Const(Const::Undef))
                            )
                        );
                        if is_undef_init {
                            undef_count[wi] = undef_count[wi].saturating_add(1);
                            if undef_count[wi] == 1 {
                                undef_loc[wi] = Some((bb, si));
                            } else {
                                undef_loc[wi] = None;
                            }
                        } else {
                            real_stmt_defs[wi] = real_stmt_defs[wi].saturating_add(1);
                            if real_stmt_defs[wi] == 1 {
                                real_stmt_loc[wi] = Some((bb, si));
                            } else {
                                real_stmt_loc[wi] = None;
                            }
                        }
                    }
                }
            }
            if let Some(w) = crate::mir::terminator_writes(&blk.term) {
                let wi = w as usize;
                if wi < n {
                    term_defs[wi] = term_defs[wi].saturating_add(1);
                    if term_defs[wi] == 1
                        && let Term::Call { func, .. } = &blk.term
                    {
                        term_callee[wi] = Some(func);
                        term_bb[wi] = Some(bb);
                    } else {
                        term_callee[wi] = None;
                        term_bb[wi] = None;
                    }
                }
            }
        }

        // Ignore a single non-loop `_l = undefined` initialiser (whether in
        // `bb0` or an inlined callee's entry block) whenever it dominates a
        // single real definition (stmt or term) that strictly dominates every
        // reachable read of `_l`.
        let mut need_dom = false;
        for l in 0..n {
            if !is_param[l]
                && undef_count[l] == 1
                && undef_loc[l].is_some()
                && ((real_stmt_defs[l] == 1 && term_defs[l] == 0 && real_stmt_loc[l].is_some())
                    || (real_stmt_defs[l] == 0 && term_defs[l] == 1 && term_bb[l].is_some()))
            {
                need_dom = true;
                break;
            }
        }
        if need_dom {
            let idom = crate::mir::immediate_dominators(body);
            let in_loop = loop_blocks(body);
            let mut dom_ok = vec![false; n];
            for l in 0..n {
                if is_param[l] || undef_count[l] != 1 {
                    continue;
                }
                let Some((ubb, usi)) = undef_loc[l] else { continue };
                if ubb != 0 && in_loop.get(ubb as usize).copied().unwrap_or(true) {
                    continue;
                }
                if real_stmt_defs[l] == 1
                    && term_defs[l] == 0
                    && let Some((dbb, dsi)) = real_stmt_loc[l]
                {
                    dom_ok[l] = (ubb == dbb && usi < dsi)
                        || (ubb != dbb && crate::mir::dominates(&idom, ubb, dbb));
                } else if real_stmt_defs[l] == 0
                    && term_defs[l] == 1
                    && let Some(dbb) = term_bb[l]
                {
                    dom_ok[l] = ubb == dbb || crate::mir::dominates(&idom, ubb, dbb);
                }
            }
            for (bi, blk) in body.blocks.iter().enumerate() {
                let bb = bi as BlockId;
                if bb != 0 && idom.get(bi).copied().flatten().is_none() {
                    continue;
                }
                for (si, st) in blk.stmts.iter().enumerate() {
                    for r in crate::mir::statement_effects(&st.kind).0 {
                        let ri = r as usize;
                        if ri >= n || !dom_ok[ri] {
                            continue;
                        }
                        if real_stmt_defs[ri] == 1
                            && term_defs[ri] == 0
                            && let Some((dbb, dsi)) = real_stmt_loc[ri]
                        {
                            let ok = if dbb == bb {
                                dsi < si
                            } else {
                                crate::mir::dominates(&idom, dbb, bb)
                            };
                            if !ok {
                                dom_ok[ri] = false;
                            }
                        } else if real_stmt_defs[ri] == 0
                            && term_defs[ri] == 1
                            && let Some(dbb) = term_bb[ri]
                            && (dbb == bb || !crate::mir::dominates(&idom, dbb, bb))
                        {
                            dom_ok[ri] = false;
                        }
                    }
                }
                for r in crate::mir::terminator_reads(&blk.term) {
                    let ri = r as usize;
                    if ri >= n || !dom_ok[ri] {
                        continue;
                    }
                    if real_stmt_defs[ri] == 1
                        && term_defs[ri] == 0
                        && let Some((dbb, _)) = real_stmt_loc[ri]
                    {
                        if dbb != bb && !crate::mir::dominates(&idom, dbb, bb) {
                            dom_ok[ri] = false;
                        }
                    } else if real_stmt_defs[ri] == 0
                        && term_defs[ri] == 1
                        && let Some(dbb) = term_bb[ri]
                        && (dbb == bb || !crate::mir::dominates(&idom, dbb, bb))
                    {
                        dom_ok[ri] = false;
                    }
                }
            }
            for l in 0..n {
                if !is_param[l] && dom_ok[l] {
                    if real_stmt_defs[l] == 1 && term_defs[l] == 0 && real_stmt_loc[l].is_some() {
                        stmt_defs[l] = 1;
                        stmt_loc[l] = real_stmt_loc[l];
                    } else if real_stmt_defs[l] == 0 && term_defs[l] == 1 {
                        stmt_defs[l] = 0;
                        stmt_loc[l] = None;
                    }
                }
            }
        }

        Self { stmt_defs, stmt_loc, term_defs, term_callee, term_loc: term_bb }
    }

    fn resolve_copy(&self, body: &Body, mut op: Operand) -> Operand {
        for _ in 0..16 {
            let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = op else {
                break;
            };
            let li = l as usize;
            if li >= self.stmt_defs.len() || self.stmt_defs[li] != 1 || self.term_defs[li] != 0 {
                break;
            }
            let Some((b, i)) = self.stmt_loc[li] else { break };
            match &body.blocks[b as usize].stmts[i].kind {
                StmtKind::Assign(Place::Local(_), RValue::Use(inner))
                | StmtKind::Assign(Place::Local(_), RValue::Recast { value: inner, .. }) => {
                    op = inner.clone();
                }
                StmtKind::Assign(Place::Local(_), RValue::Load(Place::Local(src))) => {
                    op = Operand::Copy(Place::Local(*src));
                }
                _ => break,
            }
        }
        op
    }
}

fn body_uses_env_param(body: &Body) -> bool {
    body.blocks.iter().any(|blk| {
        blk.stmts.iter().any(|st| {
            matches!(
                &st.kind,
                StmtKind::Assign(
                    _,
                    RValue::Load(Place::Field { base: 0, owner: FieldOwner::Env(_), .. })
                )
            )
        })
    })
}

/// Returns `true` if `body` is a pass-through `ts.bind.*` thunk with no bound
/// `this` and no partial arguments (`env.len() == 1`, `partial == 0`), which
/// simply loads `env[0]` and forwards all parameters and `argc` unchanged.
fn is_passthrough_bind_body(body: &Body, envs: &[Vec<EnvSlot>]) -> bool {
    let bare = body.name.trim_start_matches('@');
    if !bare.starts_with("ts.bind.") || body.blocks.len() != 1 || body.is_async || body.is_generator
    {
        return false;
    }
    let Some(env_shape) = body.env_shape else {
        return false;
    };
    if envs.get(env_shape as usize).is_none_or(|s| s.len() != 1 || s[0].cell) {
        return false;
    }
    if body.params.len() < 2
        || body.params[0] != 0
        || body.argc != body.params.last().copied()
    {
        return false;
    }
    let argc_p = body.params[body.params.len() - 1];
    let user_params = &body.params[1..body.params.len() - 1];
    let defs = InitDefs::compute(body);
    let blk = &body.blocks[0];

    let mut env0_local: Option<LocalId> = None;
    let mut call_found: Option<(&Operand, &[Operand], Option<LocalId>)> = None;
    for st in &blk.stmts {
        match &st.kind {
            StmtKind::Assign(
                Place::Local(l),
                RValue::Load(Place::Field { base: 0, index: 0, owner: FieldOwner::Env(es) }),
            ) if *es == env_shape => {
                env0_local = Some(*l);
            }
            StmtKind::Assign(
                Place::Local(_),
                RValue::Binary(BinOp::Add, lhs, Operand::Const(Const::Int(0))),
            ) if defs.resolve_copy(body, lhs.clone()).local() == Some(argc_p) => {}
            StmtKind::Assign(Place::Local(_), RValue::Use(_))
            | StmtKind::StorageLive(_)
            | StmtKind::StorageDead(_) => {}
            StmtKind::Assign(Place::Local(dst), RValue::Call { func: Callee::Closure(op), args }) => {
                if call_found.is_some() {
                    return false;
                }
                call_found = Some((op, args.as_slice(), Some(*dst)));
            }
            StmtKind::Eval(RValue::Call { func: Callee::Closure(op), args }) => {
                if call_found.is_some() {
                    return false;
                }
                call_found = Some((op, args.as_slice(), None));
            }
            _ => return false,
        }
    }
    let Some(env0_l) = env0_local else {
        return false;
    };
    let Some((callee_op, call_args, call_dest)) = call_found else {
        return false;
    };
    if defs.resolve_copy(body, callee_op.clone()).local() != Some(env0_l) {
        return false;
    }
    if call_args.len() != user_params.len() + 1 {
        return false;
    }
    for (arg, &up) in call_args[..user_params.len()].iter().zip(user_params) {
        if defs.resolve_copy(body, arg.clone()).local() != Some(up) {
            return false;
        }
    }
    let last_arg = defs.resolve_copy(body, call_args[user_params.len()].clone());
    let argc_ok = match last_arg {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) if l == argc_p => true,
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            let li = l as usize;
            li < defs.stmt_defs.len()
                && defs.stmt_defs[li] == 1
                && defs.term_defs[li] == 0
                && defs.stmt_loc[li].is_some_and(|(b, i)| {
                    matches!(
                        &body.blocks[b as usize].stmts[i].kind,
                        StmtKind::Assign(
                            Place::Local(_),
                            RValue::Binary(BinOp::Add, lhs, Operand::Const(Const::Int(0)))
                        ) if defs.resolve_copy(body, lhs.clone()).local() == Some(argc_p)
                    )
                })
        }
        _ => false,
    };
    if !argc_ok {
        return false;
    }
    match (&blk.term, call_dest) {
        (Term::Return(None), None) => true,
        (Term::Return(Some(ret_op)), Some(dest_l)) => {
            defs.resolve_copy(body, ret_op.clone()).local() == Some(dest_l)
        }
        _ => false,
    }
}

/// If every reachable return of `body` produces a closure with the exact same
/// bare code function symbol (`Static | Fresh | Adapter` or `Member`), or calls
/// a single-closure factory returning that symbol, returns that symbol.
fn unique_returned_closure_rec(
    bodies: &[Body],
    by_name: &HashMap<&str, u32>,
    bid: u32,
    depth: u8,
    cache: &mut HashMap<u32, Option<String>>,
    visiting: &mut HashSet<u32>,
) -> Option<String> {
    if let Some(cached) = cache.get(&bid) {
        return cached.clone();
    }
    if depth >= 4 || !visiting.insert(bid) {
        return None;
    }
    let body = &bodies[bid as usize];
    let res = (|| {
        if body.blocks.is_empty()
            || body.is_async
            || body.is_generator
            || body.returns_bits
            || body.coroutine.is_some()
        {
            return None;
        }
        let defs = InitDefs::compute(body);
        let rpo = body.rpo();
        let mut found: Option<String> = None;
        for &bb in &rpo {
            match &body.blocks[bb as usize].term {
                Term::Return(None) => return None,
                Term::Return(Some(op)) => {
                    let resolved = defs.resolve_copy(body, op.clone());
                    let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) =
                        resolved
                    else {
                        return None;
                    };
                    let li = l as usize;
                    let func = if li < defs.stmt_defs.len()
                        && defs.stmt_defs[li] == 1
                        && defs.term_defs[li] == 0
                        && let Some((dbb, dsi)) = defs.stmt_loc[li]
                    {
                        match &body.blocks[dbb as usize].stmts[dsi].kind {
                            StmtKind::Assign(
                                Place::Local(_),
                                RValue::Closure {
                                    func,
                                    kind:
                                        ClosureKind::Static
                                        | ClosureKind::Fresh
                                        | ClosureKind::Adapter,
                                    ..
                                }
                                | RValue::Member { func, .. },
                            ) => func.trim_start_matches('@').to_string(),
                            StmtKind::Assign(
                                Place::Local(_),
                                RValue::Call {
                                    func: Callee::Static(c) | Callee::Lambda { func: c, .. },
                                    ..
                                },
                            ) => {
                                let &cid = by_name.get(c.trim_start_matches('@'))?;
                                unique_returned_closure_rec(
                                    bodies,
                                    by_name,
                                    cid,
                                    depth + 1,
                                    cache,
                                    visiting,
                                )?
                            }
                            _ => return None,
                        }
                    } else if li < defs.stmt_defs.len()
                        && defs.stmt_defs[li] == 0
                        && defs.term_defs[li] == 1
                        && let Some(Callee::Static(c) | Callee::Lambda { func: c, .. }) =
                            defs.term_callee[li]
                    {
                        let &cid = by_name.get(c.trim_start_matches('@'))?;
                        unique_returned_closure_rec(
                            bodies,
                            by_name,
                            cid,
                            depth + 1,
                            cache,
                            visiting,
                        )?
                    } else {
                        return None;
                    };
                    match &found {
                        None => found = Some(func),
                        Some(prev) if prev != &func => return None,
                        Some(_) => {}
                    }
                }
                _ => {}
            }
        }
        found
    })();
    visiting.remove(&bid);
    cache.insert(bid, res.clone());
    res
}

/// Maps every single-write module global initialized during module/entry init
/// to a known closure (`Static`, `Fresh`, `Adapter`, `Member`, or single-closure
/// factory return) — following transitive single-write `Place::Global` aliases
/// (e.g. `export const get = getUnsafe`) and zero-env pass-through `ts.bind.*`
/// wrappers — to that closure's bare target symbol.
fn collect_const_global_fns<'a>(
    bodies: &'a [Body],
    by_name: &HashMap<&str, u32>,
    envs: &[Vec<EnvSlot>],
) -> HashMap<String, String> {
    let mut write_count: HashMap<&'a str, u32> = HashMap::default();
    for body in bodies {
        if body.is_teardown {
            continue;
        }
        for blk in &body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(Place::Global(g), _) = &st.kind {
                    *write_count.entry(g.as_str()).or_insert(0) += 1;
                }
            }
            if let Term::Call { dest: Some(Place::Global(g)), .. }
            | Term::Await { dest: Some(Place::Global(g)), .. } = &blk.term
            {
                *write_count.entry(g.as_str()).or_insert(0) += 1;
            }
        }
    }

    let passthrough_binds: HashSet<&'a str> = bodies
        .iter()
        .filter(|b| is_passthrough_bind_body(b, envs))
        .map(|b| b.name.trim_start_matches('@'))
        .collect();
    let can_bypass_bind = |bind_bare: &str, target_bare: &str| -> bool {
        let Some(&b_bid) = by_name.get(bind_bare) else { return false };
        let Some(&t_bid) = by_name.get(target_bare) else { return false };
        let t_body = &bodies[t_bid as usize];
        !body_uses_env_param(t_body)
            && body_closure_abi(&bodies[b_bid as usize]) == body_closure_abi(t_body)
    };

    let mut ret_cache: HashMap<u32, Option<String>> = HashMap::default();
    let mut visiting: HashSet<u32> = HashSet::default();
    let mut callee_unique_closure = |callee_name: &str| -> Option<String> {
        let bare = callee_name.trim_start_matches('@');
        let &bid = by_name.get(bare)?;
        unique_returned_closure_rec(bodies, by_name, bid, 0, &mut ret_cache, &mut visiting)
    };

    let mut direct: HashMap<&'a str, String> = HashMap::default();
    let mut aliases: HashMap<&'a str, &'a str> = HashMap::default();
    let mut bind_aliases: Vec<(&'a str, &'a str, String)> = Vec::new();

    for body in bodies {
        if body.is_teardown || !(body.is_entry || body.is_module_init || body.lazy_init) {
            continue;
        }
        let defs = InitDefs::compute(body);
        let n = body.locals.len();

        let resolve_operand_to_source =
            |op: &Operand, callee_fn: &mut dyn FnMut(&str) -> Option<String>| -> Option<(Option<String>, Option<&'a str>)> {
                let r = defs.resolve_copy(body, op.clone());
                match r {
                    Operand::Copy(Place::Global(src)) | Operand::Move(Place::Global(src)) => {
                        let s = write_count.get_key_value(src.as_str()).and_then(|(k, &c)| (c == 1).then_some(*k));
                        s.map(|k| (None, Some(k)))
                    }
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                        let li = l as usize;
                        if li < n && defs.stmt_defs[li] == 1 && defs.term_defs[li] == 0 {
                            let (db, di) = defs.stmt_loc[li]?;
                            let StmtKind::Assign(Place::Local(_), rv) =
                                &body.blocks[db as usize].stmts[di].kind
                            else {
                                return None;
                            };
                            match rv {
                                RValue::Closure {
                                    func,
                                    kind:
                                        ClosureKind::Static
                                        | ClosureKind::Fresh
                                        | ClosureKind::Adapter,
                                    ..
                                }
                                | RValue::Member { func, .. } => {
                                    Some((Some(func.trim_start_matches('@').to_string()), None))
                                }
                                RValue::Call {
                                    func: Callee::Static(c) | Callee::Lambda { func: c, .. },
                                    ..
                                } => callee_fn(c).map(|f| (Some(f), None)),
                                RValue::Load(Place::Global(src)) => {
                                    let s = write_count
                                        .get_key_value(src.as_str())
                                        .and_then(|(k, &c)| (c == 1).then_some(*k));
                                    s.map(|k| (None, Some(k)))
                                }
                                _ => None,
                            }
                        } else if li < n
                            && defs.stmt_defs[li] == 0
                            && defs.term_defs[li] == 1
                            && let Some(Callee::Static(c) | Callee::Lambda { func: c, .. }) =
                                defs.term_callee[li]
                        {
                            callee_fn(c).map(|f| (Some(f), None))
                        } else {
                            None
                        }
                    }
                    _ => None,
                }
            };

        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(Place::Global(g), rv) = &st.kind else { continue };
                if write_count.get(g.as_str()).copied().unwrap_or(0) != 1 {
                    continue;
                }
                let mut cur_rv = rv;
                let mut seen: HashSet<LocalId> = HashSet::default();
                loop {
                    match cur_rv {
                        RValue::Closure {
                            func,
                            env,
                            kind: ClosureKind::Static | ClosureKind::Fresh | ClosureKind::Adapter,
                            ..
                        } => {
                            let bare = func.trim_start_matches('@');
                            if passthrough_binds.contains(bare)
                                && env.len() == 1
                                && let Some((direct_tgt, alias_src)) =
                                    resolve_operand_to_source(&env[0], &mut callee_unique_closure)
                            {
                                if let Some(tgt) = direct_tgt {
                                    if can_bypass_bind(bare, &tgt) {
                                        direct.insert(g.as_str(), tgt);
                                    } else {
                                        direct.insert(g.as_str(), bare.to_string());
                                    }
                                    break;
                                }
                                if let Some(src_g) = alias_src {
                                    bind_aliases.push((g.as_str(), src_g, bare.to_string()));
                                    direct.insert(g.as_str(), bare.to_string());
                                    break;
                                }
                            }
                            direct.insert(g.as_str(), bare.to_string());
                            break;
                        }
                        RValue::Member { func, .. } => {
                            direct.insert(g.as_str(), func.trim_start_matches('@').to_string());
                            break;
                        }
                        RValue::Call {
                            func: Callee::Static(c) | Callee::Lambda { func: c, .. },
                            ..
                        } => {
                            if let Some(func) = callee_unique_closure(c) {
                                direct.insert(g.as_str(), func);
                            }
                            break;
                        }
                        RValue::Load(Place::Global(src))
                        | RValue::Use(
                            Operand::Copy(Place::Global(src)) | Operand::Move(Place::Global(src)),
                        ) => {
                            if write_count.get(src.as_str()).copied().unwrap_or(0) == 1 {
                                aliases.insert(g.as_str(), src.as_str());
                            }
                            break;
                        }
                        RValue::Use(
                            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)),
                        )
                        | RValue::Load(Place::Local(l)) => {
                            if !seen.insert(*l) {
                                break;
                            }
                            let li = *l as usize;
                            if li < n && defs.stmt_defs[li] == 1 && defs.term_defs[li] == 0 {
                                let Some((db, di)) = defs.stmt_loc[li] else { break };
                                let StmtKind::Assign(Place::Local(_), next_rv) =
                                    &body.blocks[db as usize].stmts[di].kind
                                else {
                                    break;
                                };
                                cur_rv = next_rv;
                                continue;
                            }
                            if li < n
                                && defs.stmt_defs[li] == 0
                                && defs.term_defs[li] == 1
                                && let Some(
                                    Callee::Static(c) | Callee::Lambda { func: c, .. },
                                ) = defs.term_callee[li]
                                && let Some(func) = callee_unique_closure(c)
                            {
                                direct.insert(g.as_str(), func);
                            }
                            break;
                        }
                        _ => break,
                    }
                }
            }
            if let Term::Call {
                func: Callee::Static(c) | Callee::Lambda { func: c, .. },
                dest: Some(Place::Global(g)),
                ..
            } = &blk.term
                && write_count.get(g.as_str()).copied().unwrap_or(0) == 1
                && let Some(func) = callee_unique_closure(c)
            {
                direct.insert(g.as_str(), func);
            }
        }
    }

    let alias_pairs: Vec<(&'a str, &'a str)> = aliases.iter().map(|(&k, &v)| (k, v)).collect();
    for _ in 0..8 {
        let mut grew = false;
        for &(dst_g, src_g) in &alias_pairs {
            if let Some(func) = direct.get(src_g).cloned()
                && direct.get(dst_g).map(String::as_str) != Some(func.as_str())
            {
                direct.insert(dst_g, func);
                grew = true;
            }
        }
        for (dst_g, src_g, bind_bare) in &bind_aliases {
            if let Some(tgt) = direct.get(src_g).cloned()
                && can_bypass_bind(bind_bare, &tgt)
                && direct.get(dst_g).map(String::as_str) != Some(tgt.as_str())
            {
                direct.insert(*dst_g, tgt);
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }

    direct.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

#[derive(Clone, PartialEq, Eq, Hash)]
struct ConstClosureNode {
    func: String,
    env_shape: Option<u32>,
    env_children: Vec<Option<u32>>,
}

struct ConstClosureForest {
    nodes: Vec<ConstClosureNode>,
    globals: HashMap<String, u32>,
    global_def_body: HashMap<String, usize>,
    mutated_env_slots: HashSet<(u32, u32)>,
}

fn env_slot_layout_matches(envs: &[Vec<EnvSlot>], read_es: u32, node_es: u32, k: usize) -> bool {
    let Some(rs) = envs.get(read_es as usize) else {
        return false;
    };
    let Some(ns) = envs.get(node_es as usize) else {
        return false;
    };
    rs.len() == ns.len()
        && k < rs.len()
        && (rs.len() != 1
            || matches!(rs[0].ty.inner(), Ty::Fn(_)) == matches!(ns[0].ty.inner(), Ty::Fn(_)))
        && !rs[k].cell
        && !ns[k].cell
        && (0..=k).all(|i| rs[i].ll == ns[i].ll)
}

/// Builds a tree of statically constant closure allocations and their immutable
/// non-cell closure environment chains for every single-write module global
/// initialized in an entry/module/lazy init body (following single-write global
/// aliases like `export const get = getUnsafe`).
fn collect_const_global_closure_forest(
    bodies: &[Body],
    by_name: &HashMap<&str, u32>,
    envs: &[Vec<EnvSlot>],
) -> ConstClosureForest {
    let mut write_count: HashMap<&str, u32> = HashMap::default();
    let mut mutated_env_slots: HashSet<(u32, u32)> = HashSet::default();
    for body in bodies {
        if body.is_teardown {
            continue;
        }
        for blk in &body.blocks {
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(Place::Global(g), _) => {
                        *write_count.entry(g.as_str()).or_insert(0) += 1;
                    }
                    StmtKind::Assign(
                        Place::Field { owner: FieldOwner::Env(es), index, .. },
                        _,
                    ) => {
                        mutated_env_slots.insert((*es, *index));
                    }
                    _ => {}
                }
            }
            match &blk.term {
                Term::Call { dest: Some(Place::Global(g)), .. }
                | Term::Await { dest: Some(Place::Global(g)), .. } => {
                    *write_count.entry(g.as_str()).or_insert(0) += 1;
                }
                Term::Call {
                    dest: Some(Place::Field { owner: FieldOwner::Env(es), index, .. }),
                    ..
                }
                | Term::Await {
                    dest: Some(Place::Field { owner: FieldOwner::Env(es), index, .. }),
                    ..
                } => {
                    mutated_env_slots.insert((*es, *index));
                }
                _ => {}
            }
        }
    }

    let passthrough_binds: HashSet<&str> = bodies
        .iter()
        .filter(|b| is_passthrough_bind_body(b, envs))
        .map(|b| b.name.trim_start_matches('@'))
        .collect();
    let can_bypass_bind = |bind_bare: &str, target_bare: &str| -> bool {
        let Some(&b_bid) = by_name.get(bind_bare) else { return false };
        let Some(&t_bid) = by_name.get(target_bare) else { return false };
        let t_body = &bodies[t_bid as usize];
        !body_uses_env_param(t_body)
            && body_closure_abi(&bodies[b_bid as usize]) == body_closure_abi(t_body)
    };

    let mut nodes: Vec<ConstClosureNode> = Vec::new();
    let mut intern_map: HashMap<ConstClosureNode, u32> = HashMap::default();
    fn intern_node(
        nodes: &mut Vec<ConstClosureNode>,
        intern_map: &mut HashMap<ConstClosureNode, u32>,
        node: ConstClosureNode,
    ) -> u32 {
        if let Some(&id) = intern_map.get(&node) {
            return id;
        }
        let id = nodes.len() as u32;
        intern_map.insert(node.clone(), id);
        nodes.push(node);
        id
    }

    let init_bodies: Vec<(usize, InitDefs<'_>)> = bodies
        .iter()
        .enumerate()
        .filter(|(_, b)| !b.is_teardown && (b.is_entry || b.is_module_init || b.lazy_init))
        .map(|(bi, b)| (bi, InitDefs::compute(b)))
        .collect();

    let mut ret_cache: HashMap<u32, Option<String>> = HashMap::default();
    let mut visiting: HashSet<u32> = HashSet::default();
    let mut call_visiting: HashSet<u32> = HashSet::default();
    let mut globals: HashMap<String, u32> = HashMap::default();
    let mut global_def_body: HashMap<String, usize> = HashMap::default();

    type FactoryCallCache = HashMap<(u32, Option<u32>, Vec<Option<u32>>), Option<u32>>;

    struct ResolveCtx<'a, 'b> {
        bodies: &'a [Body],
        by_name: &'a HashMap<&'a str, u32>,
        envs: &'a [Vec<EnvSlot>],
        write_count: &'a HashMap<&'a str, u32>,
        mutated_env_slots: &'a HashSet<(u32, u32)>,
        passthrough_binds: &'a HashSet<&'a str>,
        can_bypass_bind: &'b dyn Fn(&str, &str) -> bool,
        nodes: &'b mut Vec<ConstClosureNode>,
        intern_map: &'b mut HashMap<ConstClosureNode, u32>,
        ret_cache: &'b mut HashMap<u32, Option<String>>,
        call_cache: &'b mut FactoryCallCache,
        visiting: &'b mut HashSet<u32>,
        call_visiting: &'b mut HashSet<u32>,
        globals: &'b HashMap<String, u32>,
    }

    struct CallFrame<'a> {
        param_nodes: &'a HashMap<LocalId, u32>,
        env_node: Option<u32>,
        call_depth: u8,
    }

    fn resolve_factory_call_node<'a>(
        rcx: &mut ResolveCtx<'a, '_>,
        cid: u32,
        callee_env_node: Option<u32>,
        arg_nodes: Vec<Option<u32>>,
        call_depth: u8,
    ) -> Option<u32> {
        let cache_key = (cid, callee_env_node, arg_nodes);
        if let Some(&cached) = rcx.call_cache.get(&cache_key) {
            return cached;
        }
        if call_depth >= 4 || !rcx.call_visiting.insert(cid) {
            return None;
        }
        let bodies: &'a [Body] = rcx.bodies;
        let callee = &bodies[cid as usize];
        let res = if callee.blocks.is_empty()
            || callee.is_async
            || callee.is_generator
            || callee.returns_bits
            || callee.coroutine.is_some()
        {
            None
        } else {
            let mut param_nodes: HashMap<LocalId, u32> = HashMap::default();
            let mut env_node = None;
            let mut ok_sig = true;
            if callee.env_shape.is_some() {
                if callee.params.first() != Some(&0) {
                    ok_sig = false;
                } else {
                    env_node = callee_env_node;
                    let user_args: &[Option<u32>] = if callee.argc.is_some() {
                        &cache_key.2
                    } else if !cache_key.2.is_empty() {
                        &cache_key.2[..cache_key.2.len() - 1]
                    } else {
                        &[]
                    };
                    for (&p, &arg_nid) in callee.params[1..].iter().zip(user_args.iter()) {
                        if let Some(nid) = arg_nid {
                            param_nodes.insert(p, nid);
                        }
                    }
                }
            } else {
                for (&p, &arg_nid) in callee.params.iter().zip(cache_key.2.iter()) {
                    if let Some(nid) = arg_nid {
                        param_nodes.insert(p, nid);
                    }
                }
            }
            if !ok_sig {
                None
            } else {
                let callee_defs = InitDefs::compute(callee);
                let callee_frame = CallFrame {
                    param_nodes: &param_nodes,
                    env_node,
                    call_depth: call_depth + 1,
                };
                let rpo = callee.rpo();
                let mut found: Option<u32> = None;
                let mut all_ok = true;
                for &bb in &rpo {
                    match &callee.blocks[bb as usize].term {
                        Term::Return(None) => {
                            all_ok = false;
                            break;
                        }
                        Term::Return(Some(op)) => {
                            let mut inner_seen = HashSet::default();
                            let Some(nid) = resolve_op_node(
                                rcx,
                                callee,
                                &callee_defs,
                                &callee_frame,
                                op,
                                0,
                                &mut inner_seen,
                            ) else {
                                all_ok = false;
                                break;
                            };
                            match found {
                                None => found = Some(nid),
                                Some(prev) if prev != nid => {
                                    all_ok = false;
                                    break;
                                }
                                Some(_) => {}
                            }
                        }
                        _ => {}
                    }
                }
                if all_ok { found } else { None }
            }
        };
        rcx.call_visiting.remove(&cid);
        rcx.call_cache.insert(cache_key, res);
        res
    }

    fn resolve_call_expr<'a>(
        rcx: &mut ResolveCtx<'a, '_>,
        body: &Body,
        defs: &InitDefs<'_>,
        frame: &CallFrame<'_>,
        func: &Callee,
        args: &[Operand],
        depth: u8,
        seen_locals: &mut HashSet<LocalId>,
    ) -> Option<u32> {
        let (cid, callee_env_node) = match func {
            Callee::Static(c) => (*rcx.by_name.get(c.trim_start_matches('@'))?, None),
            Callee::Lambda { func: c, closure } => {
                let &cid = rcx.by_name.get(c.trim_start_matches('@'))?;
                let env_nid =
                    resolve_op_node(rcx, body, defs, frame, closure, depth + 1, seen_locals);
                (cid, env_nid)
            }
            Callee::Closure(op) => {
                let clo_nid = resolve_op_node(rcx, body, defs, frame, op, depth + 1, seen_locals)?;
                let bare = rcx.nodes[clo_nid as usize].func.clone();
                let &cid = rcx.by_name.get(bare.as_str())?;
                (cid, Some(clo_nid))
            }
            _ => return None,
        };
        if frame.call_depth < 4 && rcx.bodies[cid as usize].blocks.len() <= 128 {
            let arg_nodes: Vec<Option<u32>> = args
                .iter()
                .map(|a| resolve_op_node(rcx, body, defs, frame, a, depth + 1, seen_locals))
                .collect();
            if let Some(nid) =
                resolve_factory_call_node(rcx, cid, callee_env_node, arg_nodes, frame.call_depth)
            {
                return Some(nid);
            }
        }
        let func_name = unique_returned_closure_rec(
            rcx.bodies,
            rcx.by_name,
            cid,
            0,
            rcx.ret_cache,
            rcx.visiting,
        )?;
        let node = ConstClosureNode { func: func_name, env_shape: None, env_children: Vec::new() };
        Some(intern_node(rcx.nodes, rcx.intern_map, node))
    }

    fn resolve_rv_node<'a>(
        rcx: &mut ResolveCtx<'a, '_>,
        body: &Body,
        defs: &InitDefs<'_>,
        frame: &CallFrame<'_>,
        rv: &RValue,
        depth: u8,
        seen_locals: &mut HashSet<LocalId>,
    ) -> Option<u32> {
        if depth >= 16 {
            return None;
        }
        match rv {
            RValue::Closure {
                func,
                env,
                env_shape,
                kind: ClosureKind::Static | ClosureKind::Fresh | ClosureKind::Adapter,
                ..
            } => {
                let bare = func.trim_start_matches('@');
                let slots = rcx.envs.get(*env_shape as usize);
                let mut env_children = Vec::with_capacity(env.len());
                for (k, op) in env.iter().enumerate() {
                    let slot_ok = slots
                        .and_then(|s| s.get(k))
                        .is_some_and(|s| !s.cell)
                        && !rcx.mutated_env_slots.contains(&(*env_shape, k as u32));
                    let child = if slot_ok {
                        resolve_op_node(rcx, body, defs, frame, op, depth + 1, seen_locals)
                    } else {
                        None
                    };
                    env_children.push(child);
                }
                if rcx.passthrough_binds.contains(bare)
                    && env_children.len() == 1
                    && let Some(child_id) = env_children[0]
                {
                    let child_func = rcx.nodes[child_id as usize].func.clone();
                    if (rcx.can_bypass_bind)(bare, &child_func) {
                        return Some(child_id);
                    }
                }
                let node = ConstClosureNode {
                    func: bare.to_string(),
                    env_shape: Some(*env_shape),
                    env_children,
                };
                Some(intern_node(rcx.nodes, rcx.intern_map, node))
            }
            RValue::Member { func, .. } => {
                let node = ConstClosureNode {
                    func: func.trim_start_matches('@').to_string(),
                    env_shape: None,
                    env_children: Vec::new(),
                };
                Some(intern_node(rcx.nodes, rcx.intern_map, node))
            }
            RValue::Call { func, args } => {
                resolve_call_expr(rcx, body, defs, frame, func, args, depth, seen_locals)
            }
            RValue::Load(Place::Field { base: 0, index: k, owner: FieldOwner::Env(read_es) }) => {
                if let Some(enid) = frame.env_node
                    && !rcx.mutated_env_slots.contains(&(*read_es, *k))
                {
                    let enode = &rcx.nodes[enid as usize];
                    if let Some(node_es) = enode.env_shape
                        && !rcx.mutated_env_slots.contains(&(node_es, *k))
                        && env_slot_layout_matches(rcx.envs, *read_es, node_es, *k as usize)
                    {
                        return enode.env_children.get(*k as usize).copied().flatten();
                    }
                }
                None
            }
            RValue::Load(Place::Global(src_g)) => {
                (rcx.write_count.get(src_g.as_str()).copied() == Some(1))
                    .then(|| rcx.globals.get(src_g).copied())
                    .flatten()
            }
            RValue::Use(op) | RValue::Recast { value: op, .. } => {
                resolve_op_node(rcx, body, defs, frame, op, depth + 1, seen_locals)
            }
            RValue::Load(Place::Local(l)) => {
                resolve_local_node(rcx, body, defs, frame, *l, depth + 1, seen_locals)
            }
            _ => None,
        }
    }

    fn resolve_op_node<'a>(
        rcx: &mut ResolveCtx<'a, '_>,
        body: &Body,
        defs: &InitDefs<'_>,
        frame: &CallFrame<'_>,
        op: &Operand,
        depth: u8,
        seen_locals: &mut HashSet<LocalId>,
    ) -> Option<u32> {
        if depth >= 16 {
            return None;
        }
        let r = defs.resolve_copy(body, op.clone());
        match r {
            Operand::Copy(Place::Global(src_g)) | Operand::Move(Place::Global(src_g)) => {
                (rcx.write_count.get(src_g.as_str()).copied() == Some(1))
                    .then(|| rcx.globals.get(&src_g).copied())
                    .flatten()
            }
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                resolve_local_node(rcx, body, defs, frame, l, depth, seen_locals)
            }
            _ => None,
        }
    }

    fn resolve_local_node<'a>(
        rcx: &mut ResolveCtx<'a, '_>,
        body: &Body,
        defs: &InitDefs<'_>,
        frame: &CallFrame<'_>,
        l: LocalId,
        depth: u8,
        seen_locals: &mut HashSet<LocalId>,
    ) -> Option<u32> {
        if depth >= 16 || !seen_locals.insert(l) {
            return None;
        }
        let li = l as usize;
        let res = if let Some(&pnid) = frame.param_nodes.get(&l) {
            Some(pnid)
        } else if li < defs.stmt_defs.len() && defs.stmt_defs[li] == 1 && defs.term_defs[li] == 0 {
            if let Some((db, di)) = defs.stmt_loc[li]
                && let StmtKind::Assign(Place::Local(_), rv) =
                    &body.blocks[db as usize].stmts[di].kind
            {
                resolve_rv_node(rcx, body, defs, frame, rv, depth, seen_locals)
            } else {
                None
            }
        } else if li < defs.stmt_defs.len()
            && defs.stmt_defs[li] == 0
            && defs.term_defs[li] == 1
            && let Some(tbb) = defs.term_loc[li]
            && let Term::Call { func, args, .. } = &body.blocks[tbb as usize].term
        {
            resolve_call_expr(rcx, body, defs, frame, func, args, depth, seen_locals)
        } else {
            None
        };
        seen_locals.remove(&l);
        res
    }

    let empty_params: HashMap<LocalId, u32> = HashMap::default();
    let empty_frame = CallFrame { param_nodes: &empty_params, env_node: None, call_depth: 0 };

    for _ in 0..8 {
        let mut call_cache: FactoryCallCache = HashMap::default();
        let mut updates: Vec<(String, u32, usize)> = Vec::new();
        for (bi, defs) in &init_bodies {
            let body = &bodies[*bi];
            for blk in &body.blocks {
                for st in &blk.stmts {
                    let StmtKind::Assign(Place::Global(g), rv) = &st.kind else { continue };
                    if write_count.get(g.as_str()).copied() != Some(1) {
                        continue;
                    }
                    let mut seen_locals = HashSet::default();
                    let mut rcx = ResolveCtx {
                        bodies,
                        by_name,
                        envs,
                        write_count: &write_count,
                        mutated_env_slots: &mutated_env_slots,
                        passthrough_binds: &passthrough_binds,
                        can_bypass_bind: &can_bypass_bind,
                        nodes: &mut nodes,
                        intern_map: &mut intern_map,
                        ret_cache: &mut ret_cache,
                        call_cache: &mut call_cache,
                        visiting: &mut visiting,
                        call_visiting: &mut call_visiting,
                        globals: &globals,
                    };
                    if let Some(nid) =
                        resolve_rv_node(&mut rcx, body, defs, &empty_frame, rv, 0, &mut seen_locals)
                        && globals.get(g) != Some(&nid)
                    {
                        updates.push((g.clone(), nid, *bi));
                    }
                }
                if let Term::Call { func, args, dest: Some(Place::Global(g)), .. } = &blk.term
                    && write_count.get(g.as_str()).copied() == Some(1)
                {
                    let mut seen_locals = HashSet::default();
                    let mut rcx = ResolveCtx {
                        bodies,
                        by_name,
                        envs,
                        write_count: &write_count,
                        mutated_env_slots: &mutated_env_slots,
                        passthrough_binds: &passthrough_binds,
                        can_bypass_bind: &can_bypass_bind,
                        nodes: &mut nodes,
                        intern_map: &mut intern_map,
                        ret_cache: &mut ret_cache,
                        call_cache: &mut call_cache,
                        visiting: &mut visiting,
                        call_visiting: &mut call_visiting,
                        globals: &globals,
                    };
                    if let Some(nid) = resolve_call_expr(
                        &mut rcx,
                        body,
                        defs,
                        &empty_frame,
                        func,
                        args,
                        0,
                        &mut seen_locals,
                    ) && globals.get(g) != Some(&nid)
                    {
                        updates.push((g.clone(), nid, *bi));
                    }
                }
            }
        }
        if updates.is_empty() {
            break;
        }
        for (g, nid, bi) in updates {
            global_def_body.entry(g.clone()).or_insert(bi);
            globals.insert(g, nid);
        }
    }

    ConstClosureForest { nodes, globals, global_def_body, mutated_env_slots }
}

fn target_abi_ctx(
    bodies: &[Body],
    by_name: &HashMap<&str, u32>,
    ctx: &DevirtCtx<'_>,
    bare: &str,
) -> Option<ClosureAbi> {
    if let Some(&bid) = by_name.get(bare) {
        return body_closure_abi(&bodies[bid as usize]);
    }
    if let Some(key) = bare.strip_prefix("ts.").and_then(|s| s.strip_suffix(".thunk"))
        && ctx.fn_thunks.contains(key)
        && let Some(sig) = ctx.analysis.fns.get(key)
    {
        let mut params = Vec::with_capacity(sig.params.len() + 3);
        params.push("ptr");
        if sig.receiver.is_some() {
            params.push("ptr");
        }
        for ty in &sig.params {
            params.push(if ty.is_num() { "double" } else { ty.ll() });
        }
        params.push("i64");
        let ret_ty = sig.call_result();
        let ret = if ret_ty.is_num() { "double" } else { ret_ty.ll_ret() };
        return Some(ClosureAbi { params, ret });
    }
    None
}

fn call_abi_ctx(
    body: &Body,
    ctx: &DevirtCtx<'_>,
    args: &[Operand],
    dest: Option<&Place>,
) -> Option<ClosureAbi> {
    if args.is_empty() {
        return None;
    }
    let place_ll = |place: &Place| -> Option<&'static str> {
        match place {
            Place::Local(l) => {
                let d = body.locals.get(*l as usize)?;
                Some(if d.boxed { "ptr" } else { d.ty.ll_repr(d.repr) })
            }
            Place::Cell(l) => {
                let d = body.locals.get(*l as usize)?;
                Some(d.ty.ll_repr(d.repr))
            }
            Place::Field { owner, index, .. } => match owner {
                FieldOwner::Class(c) => {
                    let info = ctx.analysis.classes.get(c)?;
                    match info.fields.get(*index as usize) {
                        Some(f) => Some(f.ty.ll_held(f.repr)),
                        None if *index < info.fields.len() as u32 + info.presence_words => Some("i32"),
                        None => Some("ptr"),
                    }
                }
                FieldOwner::Shape(i) | FieldOwner::Tuple(i) => {
                    let sh = ctx.analysis.shapes.get(*i as usize)?;
                    sh.fields.get(*index as usize).map(|f| f.ty.ll_held(f.repr))
                }
                FieldOwner::Env(e) => {
                    ctx.envs.get(*e as usize)?.get(*index as usize).map(|s| s.ll)
                }
                _ => None,
            },
            Place::Index { base, .. } => match body.locals.get(*base as usize)?.ty.inner() {
                Ty::Array(e) => Some(e.ll_repr(ctx.analysis.elem_repr(e))),
                Ty::TypedArray(p) if p.is_big() => Some("ptr"),
                Ty::TypedArray(p) => Some(p.store_repr().ll()),
                _ => Some("ptr"),
            },
            Place::Global(g) => ctx.global_types.get(g).map(Ty::ll),
        }
    };
    let operand_ll = |op: &Operand| -> Option<&'static str> {
        match op {
            Operand::Copy(p) | Operand::Move(p) => place_ll(p),
            Operand::Const(c) => Some(match c {
                Const::Int(_) | Const::FrameSize(_) => "i64",
                Const::F64(_) => "double",
                Const::Bool(_) => "i1",
                Const::Str(_)
                | Const::Null
                | Const::Undef
                | Const::FnRef(_)
                | Const::Global(_)
                | Const::ElemOps(_)
                | Const::ValueOps(_)
                | Const::CloneOf(_)
                | Const::ShareOf(_)
                | Const::PublishOf(_)
                | Const::AnyOps(_)
                | Const::BigIntSlot(_)
                | Const::IntlSlot(_) => "ptr",
            }),
        }
    };
    let mut params = Vec::with_capacity(args.len() + 1);
    params.push("ptr");
    let last = args.len() - 1;
    for (i, arg) in args.iter().enumerate() {
        let ll = operand_ll(arg)?;
        let want = if i == last {
            "i64"
        } else if ll == "i64" {
            "double"
        } else if ll == "void" {
            "ptr"
        } else {
            ll
        };
        params.push(want);
    }
    let ret = match dest {
        Some(p) => {
            let ty = match p {
                Place::Local(l) | Place::Cell(l) => body.locals.get(*l as usize)?.ty.clone(),
                Place::Field { owner, index, .. } => match owner {
                    FieldOwner::Class(c) => {
                        ctx.analysis.classes.get(c)?.fields.get(*index as usize)?.ty.clone()
                    }
                    FieldOwner::Shape(i) | FieldOwner::Tuple(i) => {
                        ctx.analysis.shapes.get(*i as usize)?.fields.get(*index as usize)?.ty.clone()
                    }
                    FieldOwner::Env(e) => ctx.envs.get(*e as usize)?.get(*index as usize)?.ty.clone(),
                    _ => return None,
                },
                Place::Global(g) => ctx.global_types.get(g)?.clone(),
                Place::Index { base, .. } => match body.locals.get(*base as usize)?.ty.inner() {
                    Ty::Array(e) | Ty::Dict(e) => (**e).clone(),
                    Ty::TypedArray(_) => Ty::Num,
                    Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Ty::Str,
                    _ => return None,
                },
            };
            if ty.is_num() { "double" } else { ty.ll_ret() }
        }
        None => "void",
    };
    Some(ClosureAbi { params, ret })
}

/// Propagates constant global closure trees through inlined closure-env chains.
///
/// Folds stale `branch_on_code` guards and devirtualises (or upgrades to
/// `.spec.`) nested calls whose runtime closure identity is statically fixed
/// by the global's init tree (`g.get -> env[0] -> env[0] -> ...`).
pub fn propagate_const_global_closure_trees(bodies: &mut [Body], ctx: &DevirtCtx<'_>) -> Vec<usize> {
    let mut hits = vec![0usize; bodies.len()];
    let (forest, planned_edits) = {
        let by_name: HashMap<&str, u32> = bodies
            .iter()
            .enumerate()
            .map(|(i, b)| (b.name.trim_start_matches('@'), i as u32))
            .collect();
        let forest = collect_const_global_closure_forest(bodies, &by_name, ctx.envs);
        if forest.globals.is_empty() {
            return hits;
        }

        struct TreeBodyEdits {
            call_rewrites: Vec<(CallLoc, String)>,
            bool_folds: Vec<(BlockId, usize, bool)>,
            if_folds: Vec<(BlockId, BlockId)>,
        }

        let callee_reads_const_global = |func: &Callee| -> bool {
            matches!(
                func,
                Callee::Closure(Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)))
                    | Callee::Lambda {
                        closure: Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)),
                        ..
                    }
                    if forest.globals.contains_key(g)
            )
        };

        let mut all_edits: Vec<Option<TreeBodyEdits>> = Vec::with_capacity(bodies.len());
        for (bi, body) in bodies.iter().enumerate() {
            if body.is_teardown || body.blocks.is_empty() {
                all_edits.push(None);
                continue;
            }
            let reads_const_global = body.blocks.iter().any(|blk| {
                matches!(&blk.term, Term::Call { func, .. } if callee_reads_const_global(func))
                    || blk.stmts.iter().any(|st| match &st.kind {
                        StmtKind::Assign(_, RValue::Load(Place::Global(g)))
                        | StmtKind::Assign(
                            _,
                            RValue::Use(
                                Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)),
                            ),
                        ) => forest.globals.contains_key(g),
                        StmtKind::Assign(_, RValue::Call { func, .. })
                        | StmtKind::Eval(RValue::Call { func, .. }) => {
                            callee_reads_const_global(func)
                        }
                        _ => false,
                    })
            });
            if !reads_const_global {
                all_edits.push(None);
                continue;
            }

            let defs = InitDefs::compute(body);
            let n = body.locals.len();
            let mut local_node: Vec<Option<u32>> = vec![None; n];
            let mut local_env_of: Vec<Option<u32>> = vec![None; n];
            let mut local_code_of: Vec<Option<u32>> = vec![None; n];

            for _ in 0..16 {
                let mut grew = false;
                for l in 0..n {
                    if defs.stmt_defs[l] != 1 || defs.term_defs[l] != 0 {
                        continue;
                    }
                    let d = &body.locals[l];
                    if d.boxed || d.cell {
                        continue;
                    }
                    let Some((bb, si)) = defs.stmt_loc[l] else { continue };
                    let StmtKind::Assign(Place::Local(_), rv) =
                        &body.blocks[bb as usize].stmts[si].kind
                    else {
                        continue;
                    };
                    match rv {
                        RValue::Load(Place::Global(g))
                        | RValue::Use(
                            Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)),
                        ) => {
                            if forest.global_def_body.get(g) != Some(&bi)
                                && let Some(&nid) = forest.globals.get(g)
                                && local_node[l] != Some(nid)
                            {
                                local_node[l] = Some(nid);
                                grew = true;
                            }
                        }
                        RValue::Use(
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                        )
                        | RValue::Recast {
                            value:
                                Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                            ..
                        }
                        | RValue::Load(Place::Local(src)) => {
                            let si_l = *src as usize;
                            if si_l < n {
                                if let Some(nid) = local_node[si_l]
                                    && local_node[l] != Some(nid)
                                {
                                    local_node[l] = Some(nid);
                                    grew = true;
                                }
                                if let Some(nid) = local_env_of[si_l]
                                    && local_env_of[l] != Some(nid)
                                {
                                    local_env_of[l] = Some(nid);
                                    grew = true;
                                }
                                if let Some(nid) = local_code_of[si_l]
                                    && local_code_of[l] != Some(nid)
                                {
                                    local_code_of[l] = Some(nid);
                                    grew = true;
                                }
                            }
                        }
                        RValue::Load(Place::Field {
                            base,
                            index: 1,
                            owner: FieldOwner::Closure,
                        }) => {
                            if let Some(nid) = local_node.get(*base as usize).copied().flatten()
                                && local_env_of[l] != Some(nid)
                            {
                                local_env_of[l] = Some(nid);
                                grew = true;
                            }
                        }
                        RValue::Load(Place::Field {
                            base,
                            index: 0,
                            owner: FieldOwner::Closure,
                        }) => {
                            if let Some(nid) = local_node.get(*base as usize).copied().flatten()
                                && local_code_of[l] != Some(nid)
                            {
                                local_code_of[l] = Some(nid);
                                grew = true;
                            }
                        }
                        RValue::Load(Place::Field {
                            base,
                            index: k,
                            owner: FieldOwner::Env(read_es),
                        }) => {
                            if let Some(nid) = local_env_of.get(*base as usize).copied().flatten()
                                && !forest.mutated_env_slots.contains(&(*read_es, *k))
                            {
                                let node = &forest.nodes[nid as usize];
                                if let Some(node_es) = node.env_shape
                                    && !forest.mutated_env_slots.contains(&(node_es, *k))
                                    && env_slot_layout_matches(
                                        ctx.envs,
                                        *read_es,
                                        node_es,
                                        *k as usize,
                                    )
                                    && let Some(Some(child_nid)) = node.env_children.get(*k as usize)
                                    && local_node[l] != Some(*child_nid)
                                {
                                    local_node[l] = Some(*child_nid);
                                    grew = true;
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if !grew {
                    break;
                }
            }

            let resolve_op_nid = |op: &Operand| -> Option<u32> {
                match op {
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                        local_node.get(*l as usize).copied().flatten()
                    }
                    Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)) => {
                        (forest.global_def_body.get(g) != Some(&bi))
                            .then(|| forest.globals.get(g).copied())
                            .flatten()
                    }
                    _ => None,
                }
            };

            let mut call_rewrites: Vec<(CallLoc, String)> = Vec::new();
            let mut bool_folds: Vec<(BlockId, usize, bool)> = Vec::new();
            let mut const_bools: HashMap<LocalId, bool> = HashMap::default();

            let check_callee = |callee: &Callee,
                                args: &[Operand],
                                dest: Option<&Place>|
             -> Option<String> {
                match callee {
                    Callee::Closure(op) => {
                        let nid = resolve_op_nid(op)?;
                        let bare = &forest.nodes[nid as usize].func;
                        let call_abi = call_abi_ctx(body, ctx, args, dest)?;
                        let tgt_abi = target_abi_ctx(bodies, &by_name, ctx, bare)?;
                        (tgt_abi == call_abi).then(|| bare.clone())
                    }
                    Callee::Lambda { func: old_func, closure: op } => {
                        let nid = resolve_op_nid(op)?;
                        let bare = &forest.nodes[nid as usize].func;
                        if old_func.trim_start_matches('@') == bare.as_str() {
                            return None;
                        }
                        let call_abi = call_abi_ctx(body, ctx, args, dest)?;
                        let tgt_abi = target_abi_ctx(bodies, &by_name, ctx, bare)?;
                        (tgt_abi == call_abi).then(|| bare.clone())
                    }
                    _ => None,
                }
            };

            for (blk_i, blk) in body.blocks.iter().enumerate() {
                let bb = blk_i as BlockId;
                for (si, st) in blk.stmts.iter().enumerate() {
                    match &st.kind {
                        StmtKind::Assign(dest, RValue::Call { func, args }) => {
                            if let Some(target) = check_callee(func, args, Some(dest)) {
                                call_rewrites.push((CallLoc::Stmt(bb, si), target));
                            }
                        }
                        StmtKind::Eval(RValue::Call { func, args }) => {
                            if let Some(target) = check_callee(func, args, None) {
                                call_rewrites.push((CallLoc::Stmt(bb, si), target));
                            }
                        }
                        StmtKind::Assign(
                            Place::Local(dst),
                            RValue::Binary(op @ (BinOp::Eq | BinOp::Ne), lhs, rhs),
                        ) => {
                            let check_pair = |a: &Operand, b: &Operand| -> Option<bool> {
                                let (Operand::Copy(Place::Local(cl)) | Operand::Move(Place::Local(cl))) =
                                    defs.resolve_copy(body, a.clone())
                                else {
                                    return None;
                                };
                                let nid = local_code_of.get(cl as usize).copied().flatten()?;
                                let Operand::Const(Const::FnRef(target)) =
                                    defs.resolve_copy(body, b.clone())
                                else {
                                    return None;
                                };
                                let eq = forest.nodes[nid as usize].func.trim_start_matches('@')
                                    == target.trim_start_matches('@');
                                Some(if *op == BinOp::Eq { eq } else { !eq })
                            };
                            if let Some(val) = check_pair(lhs, rhs).or_else(|| check_pair(rhs, lhs))
                            {
                                bool_folds.push((bb, si, val));
                                let di = *dst as usize;
                                if di < n && defs.stmt_defs[di] == 1 && defs.term_defs[di] == 0 {
                                    const_bools.insert(*dst, val);
                                }
                            }
                        }
                        StmtKind::Assign(Place::Local(dst), RValue::Unary(UnOp::Not, inner)) => {
                            let bval = match defs.resolve_copy(body, inner.clone()) {
                                Operand::Const(Const::Bool(v)) => Some(!v),
                                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                                    const_bools.get(&l).map(|v| !*v)
                                }
                                _ => None,
                            };
                            if let Some(val) = bval {
                                bool_folds.push((bb, si, val));
                                let di = *dst as usize;
                                if di < n && defs.stmt_defs[di] == 1 && defs.term_defs[di] == 0 {
                                    const_bools.insert(*dst, val);
                                }
                            }
                        }
                        _ => {}
                    }
                }
                if let Term::Call { func, args, dest, .. } = &blk.term
                    && let Some(target) = check_callee(func, args, dest.as_ref())
                {
                    call_rewrites.push((CallLoc::Term(bb), target));
                }
            }

            let mut if_folds: Vec<(BlockId, BlockId)> = Vec::new();
            if !const_bools.is_empty() {
                for (blk_i, blk) in body.blocks.iter().enumerate() {
                    if let Term::If { cond, then, else_ } = &blk.term {
                        let resolved = defs.resolve_copy(body, cond.clone());
                        let bval = match resolved {
                            Operand::Const(Const::Bool(v)) => Some(v),
                            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                                const_bools.get(&l).copied()
                            }
                            _ => None,
                        };
                        if let Some(v) = bval {
                            if_folds.push((blk_i as BlockId, if v { *then } else { *else_ }));
                        }
                    }
                }
            }

            if call_rewrites.is_empty() && bool_folds.is_empty() && if_folds.is_empty() {
                all_edits.push(None);
            } else {
                all_edits.push(Some(TreeBodyEdits { call_rewrites, bool_folds, if_folds }));
            }
        }
        (forest, all_edits)
    };
    let _ = forest;

    for (bi, edits_opt) in planned_edits.into_iter().enumerate() {
        let Some(edits) = edits_opt else { continue };
        let body = &mut bodies[bi];
        for (loc, target) in edits.call_rewrites {
            match loc {
                CallLoc::Stmt(bb, si) => match &mut body.blocks[bb as usize].stmts[si].kind {
                    StmtKind::Assign(_, RValue::Call { func, .. })
                    | StmtKind::Eval(RValue::Call { func, .. }) => match func {
                        Callee::Closure(op) => {
                            let clo = op.clone();
                            *func = Callee::Lambda { func: target, closure: clo };
                            hits[bi] += 1;
                        }
                        Callee::Lambda { func: f, .. } => {
                            *f = target;
                            hits[bi] += 1;
                        }
                        _ => {}
                    },
                    _ => {}
                },
                CallLoc::Term(bb) => {
                    if let Term::Call { func, .. } = &mut body.blocks[bb as usize].term {
                        match func {
                            Callee::Closure(op) => {
                                let clo = op.clone();
                                *func = Callee::Lambda { func: target, closure: clo };
                                hits[bi] += 1;
                            }
                            Callee::Lambda { func: f, .. } => {
                                *f = target;
                                hits[bi] += 1;
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        for (bb, si, val) in edits.bool_folds {
            if let StmtKind::Assign(_, rv) = &mut body.blocks[bb as usize].stmts[si].kind {
                *rv = RValue::Use(Operand::Const(Const::Bool(val)));
            }
        }
        if !edits.if_folds.is_empty() {
            let mut promoted_hot: Vec<BlockId> = Vec::new();
            for (bb, target) in edits.if_folds {
                if !body.blocks[bb as usize].unlikely {
                    promoted_hot.push(target);
                }
                body.blocks[bb as usize].term = Term::Goto(target);
                hits[bi] += 1;
            }
            crate::mir::clear_unreachable(body);
            if !promoted_hot.is_empty() {
                let preds = body.predecessors();
                let mut promoted: HashSet<BlockId> = HashSet::default();
                let mut work: Vec<BlockId> = Vec::new();
                for start in promoted_hot {
                    if (start as usize) < body.blocks.len()
                        && !body.blocks[start as usize].catches
                        && promoted.insert(start)
                    {
                        body.blocks[start as usize].unlikely = false;
                        work.push(start);
                    }
                }
                while let Some(cur) = work.pop() {
                    let mut nexts: Vec<(BlockId, bool)> = Vec::new();
                    match &body.blocks[cur as usize].term {
                        Term::Goto(t) => nexts.push((*t, true)),
                        Term::Call { ret, .. } => nexts.push((*ret, true)),
                        Term::If { then, else_, .. } => {
                            let tu = body.blocks.get(*then as usize).is_some_and(|b| b.unlikely);
                            let eu = body.blocks.get(*else_ as usize).is_some_and(|b| b.unlikely);
                            if tu == eu {
                                nexts.push((*then, tu));
                                nexts.push((*else_, eu));
                            }
                        }
                        _ => {}
                    }
                    for (nb, clear_unlikely) in nexts {
                        if (nb as usize) >= body.blocks.len()
                            || body.blocks[nb as usize].catches
                            || promoted.contains(&nb)
                        {
                            continue;
                        }
                        if preds.get(&nb).is_some_and(|ps| {
                            !ps.is_empty() && ps.iter().all(|p| promoted.contains(p))
                        }) {
                            if clear_unlikely {
                                body.blocks[nb as usize].unlikely = false;
                            }
                            promoted.insert(nb);
                            work.push(nb);
                        }
                    }
                }
            }
        }
    }

    hits
}

struct PointsTo<'a> {
    ctx: &'a DevirtCtx<'a>,
    bodies: &'a [Body],
    by_name: HashMap<&'a str, u32>,
    const_global_fns: HashMap<String, String>,
    local_base: Vec<u32>,
    local_elem: Vec<u32>,
    parent: Vec<u32>,
    rank: Vec<u8>,
    fns: Vec<HashSet<u32>>,
    reads_loose: Vec<bool>,
    to_loose: Vec<u32>,
    keys: HashMap<Key, u32>,
    names: Vec<String>,
    /// Resolved `(body_idx, param_offset)` for each symbol in `names`.
    /// Lifted lambdas (`env_shape.is_some()`) have `offset = 1`; thunks over
    /// top-level functions (`ts.<key>.thunk`) have `offset = 0`.
    name_body: Vec<Option<(u32, usize)>>,
    name_id: HashMap<String, u32>,
    closure_calls: Vec<ClosureCall>,
    runtime_callbacks: Vec<u32>,
    escaped_fnrefs: HashSet<String>,
    bound: HashSet<(u32, u32)>,
    slots: HashMap<(String, u32), (Vec<u32>, bool)>,
    witness_entries: HashMap<(u32, u32), (Vec<u32>, bool)>,
    witness_entries_any: HashMap<u32, (Vec<u32>, bool)>,
    slot_hubs: HashMap<SlotKey, SlotHub>,
    declaring: HashMap<(String, u32), String>,
    shape_group: Vec<u32>,
    sum_loose: Vec<bool>,
    iface_loose: HashSet<u32>,
    loose_by_abi: HashMap<ClosureAbi, Vec<(String, u8)>>,
    unbox_fallbacks: HashSet<String>,
}

impl<'a> PointsTo<'a> {
    fn new(bodies: &'a [Body], ctx: &'a DevirtCtx<'a>) -> Self {
        let a = ctx.analysis;
        let (sum_loose, iface_loose) = compute_loose(a, ctx.witnesses);
        let by_name: HashMap<&'a str, u32> = bodies
            .iter()
            .enumerate()
            .map(|(i, b)| (b.name.trim_start_matches('@'), i as u32))
            .collect();
        let mut local_base = Vec::with_capacity(bodies.len());
        let mut total = 0u32;
        for b in bodies {
            local_base.push(total);
            total += b.locals.len() as u32;
        }
        let const_global_fns = collect_const_global_fns(bodies, &by_name, ctx.envs);
        let mut pt = PointsTo {
            ctx,
            bodies,
            by_name,
            const_global_fns,
            local_base,
            local_elem: vec![NONE; total as usize],
            parent: Vec::new(),
            rank: Vec::new(),
            fns: Vec::new(),
            reads_loose: Vec::new(),
            to_loose: Vec::new(),
            keys: HashMap::default(),
            names: Vec::new(),
            name_body: Vec::new(),
            name_id: HashMap::default(),
            closure_calls: Vec::new(),
            runtime_callbacks: Vec::new(),
            escaped_fnrefs: HashSet::default(),
            bound: HashSet::default(),
            slots: HashMap::default(),
            witness_entries: HashMap::default(),
            witness_entries_any: HashMap::default(),
            slot_hubs: HashMap::default(),
            declaring: HashMap::default(),
            shape_group: Vec::new(),
            sum_loose,
            iface_loose,
            loose_by_abi: HashMap::default(),
            unbox_fallbacks: HashSet::default(),
        };
        let loose = pt.fresh();
        debug_assert_eq!(loose, LOOSE);
        for (bi, b) in bodies.iter().enumerate() {
            let bits = bits_locals(b);
            for (li, d) in b.locals.iter().enumerate() {
                let e = if bits.contains(&(li as LocalId)) {
                    LOOSE
                } else {
                    pt.elem_of(&d.ty)
                };
                pt.local_elem[pt.local_base[bi] as usize + li] = e;
            }
        }
        pt.build_tables();
        pt
    }

    fn is_loose(&self, ty: &Ty) -> bool {
        match ty.inner() {
            Ty::Unknown | Ty::Described => true,
            Ty::Sum(s) => self.sum_loose.get(*s as usize).copied().unwrap_or(true),
            Ty::Iface(v) => self.iface_loose.contains(v),
            _ => false,
        }
    }

    fn is_provably_fn_free_index_base(&self, ty: &Ty) -> bool {
        match ty.inner() {
            Ty::Str
            | Ty::StrLit(_)
            | Ty::StrSet(_)
            | Ty::TypedArray(_)
            | Ty::ArrayBuffer
            | Ty::SharedArrayBuffer
            | Ty::DataView => true,
            Ty::Array(e) | Ty::Dict(e) | Ty::Set(e) => !self.is_loose(e) && !fn_typed(e),
            _ => false,
        }
    }

    fn build_tables(&mut self) {
        let a = self.ctx.analysis;
        let mut descendants: HashMap<&str, Vec<&str>> = HashMap::default();
        for k in &a.class_order {
            let mut c = Some(k.as_str());
            for _ in 0..=a.classes.len() {
                let Some(name) = c else { break };
                descendants.entry(name).or_default().push(k.as_str());
                c = a.classes.get(name).and_then(|i| i.base.as_deref());
            }
        }
        for (class, info) in &a.classes {
            let subs = descendants.get(class.as_str()).map(Vec::as_slice).unwrap_or(&[]);
            for (slot, vslot) in info.vslots.iter().enumerate() {
                let mut impls = Vec::new();
                let mut has_ext = false;
                for &k in subs {
                    let Some(sub) = a.classes.get(k) else { continue };
                    if sub.abstract_members.contains(vslot) {
                        continue;
                    }
                    if let Some(symbol) = a.slot_impl(k, vslot) {
                        if let Some(&bid) = self.by_name.get(symbol.trim_start_matches('@')) {
                            impls.push(bid);
                        } else {
                            has_ext = true;
                        }
                    }
                }
                impls.sort_unstable();
                impls.dedup();
                if !impls.is_empty() || has_ext {
                    self.slots.insert((class.clone(), slot as u32 + 2), (impls, has_ext));
                }
            }
            for (i, fd) in info.fields.iter().enumerate() {
                let mut by = class.clone();
                for _ in 0..=a.classes.len() {
                    let Some(base) = a.classes.get(&by).and_then(|c| c.base.clone()) else { break };
                    if !a.classes.get(&base).and_then(|b| b.fields.get(i)).is_some_and(|g| g.name == fd.name) {
                        break;
                    }
                    by = base;
                }
                self.declaring.insert((class.clone(), i as u32), by);
            }
        }
        for table in self.ctx.witnesses.values() {
            for (slot, entry) in table.entries.iter().chain(&table.properties).enumerate() {
                let Some(e) = entry else { continue };
                let slot = slot as u32;
                let bid = self.by_name.get(e.trim_start_matches('@')).copied();
                if let Some(view) = table.view {
                    let dst = self.witness_entries.entry((view, slot)).or_default();
                    match bid {
                        Some(b) => dst.0.push(b),
                        None => dst.1 = true,
                    }
                }
                let any_dst = self.witness_entries_any.entry(slot).or_default();
                match bid {
                    Some(b) => any_dst.0.push(b),
                    None => any_dst.1 = true,
                }
            }
        }
        for (ids, _) in self.witness_entries.values_mut() {
            ids.sort_unstable();
            ids.dedup();
        }
        for (ids, _) in self.witness_entries_any.values_mut() {
            ids.sort_unstable();
            ids.dedup();
        }
        let n = a.shapes.len() as u32;
        let mut parent: Vec<u32> = (0..n).collect();
        fn root(parent: &mut [u32], x: u32) -> u32 {
            let mut r = x;
            while parent[r as usize] != r {
                r = parent[r as usize];
            }
            parent[x as usize] = r;
            r
        }
        let pairs = a
            .layout_twins
            .iter()
            .enumerate()
            .filter(|(i, ts)| ts.first() == Some(&(*i as u32)))
            .flat_map(|(i, ts)| ts.iter().map(move |t| (i as u32, *t)))
            .chain(a.widened.iter().flat_map(|(i, ws)| ws.iter().map(move |w| (*i, *w))));
        for (x, y) in pairs {
            if x < n && y < n {
                let (rx, ry) = (root(&mut parent, x), root(&mut parent, y));
                if rx != ry {
                    parent[rx.max(ry) as usize] = rx.min(ry);
                }
            }
        }
        self.shape_group = (0..n).map(|i| root(&mut parent, i)).collect();
    }

    fn fresh(&mut self) -> u32 {
        let n = self.parent.len() as u32;
        self.parent.push(n);
        self.rank.push(0);
        self.fns.push(HashSet::default());
        self.reads_loose.push(false);
        n
    }

    fn elem_of(&mut self, ty: &Ty) -> u32 {
        if self.is_loose(ty) {
            LOOSE
        } else if fn_typed(ty) {
            self.fresh()
        } else {
            NONE
        }
    }

    fn find(&mut self, x: u32) -> u32 {
        let mut r = x;
        while self.parent[r as usize] != r {
            r = self.parent[r as usize];
        }
        let mut cur = x;
        while self.parent[cur as usize] != r {
            let next = self.parent[cur as usize];
            self.parent[cur as usize] = r;
            cur = next;
        }
        r
    }

    fn find_const(&self, mut x: u32) -> u32 {
        while self.parent[x as usize] != x {
            x = self.parent[x as usize];
        }
        x
    }

    fn union(&mut self, x: u32, y: u32) {
        let (mut x, mut y) = (self.find(x), self.find(y));
        if x == y {
            return;
        }
        if self.rank[x as usize] < self.rank[y as usize] {
            std::mem::swap(&mut x, &mut y);
        }
        if self.rank[x as usize] == self.rank[y as usize] {
            self.rank[x as usize] += 1;
        }
        self.parent[y as usize] = x;
        let moved = std::mem::take(&mut self.fns[y as usize]);
        let into = &mut self.fns[x as usize];
        if moved.len() > into.len() {
            let prev = std::mem::replace(into, moved);
            into.extend(prev);
        } else {
            into.extend(moved);
        }
        self.reads_loose[x as usize] |= self.reads_loose[y as usize];
    }

    fn flow(&mut self, to: u32, from: u32) {
        if to == NONE || from == NONE || (to == LOOSE && from == LOOSE) {
            return;
        }
        if to == LOOSE {
            self.to_loose.push(from);
        } else if from == LOOSE {
            let r = self.find(to);
            self.reads_loose[r as usize] = true;
        } else {
            self.union(to, from);
        }
    }

    fn resolve_symbol(&self, bare: &str) -> Option<(u32, usize)> {
        if let Some(&bid) = self.by_name.get(bare) {
            let offset = usize::from(self.bodies[bid as usize].env_shape.is_some());
            return Some((bid, offset));
        }
        if let Some(key) = bare.strip_prefix("ts.").and_then(|s| s.strip_suffix(".thunk"))
            && let Some(sig) = self.ctx.analysis.fns.get(key)
            && let Some(&bid) = self.by_name.get(sig.ll_name.trim_start_matches('@'))
        {
            return Some((bid, 0));
        }
        None
    }

    fn func(&mut self, name: &str) -> u32 {
        let bare = name.trim_start_matches('@');
        if let Some(&i) = self.name_id.get(bare) {
            return i;
        }
        let i = self.names.len() as u32;
        let resolved = self.resolve_symbol(bare);
        self.names.push(bare.to_string());
        self.name_body.push(resolved);
        self.name_id.insert(bare.to_string(), i);
        i
    }

    fn make(&mut self, at: u32, func: u32) {
        let at = if at == NONE { LOOSE } else { at };
        let r = self.find(at);
        self.fns[r as usize].insert(func);
    }

    fn key(&mut self, k: Key, ty: Option<&Ty>) -> u32 {
        if let Some(&e) = self.keys.get(&k) {
            return e;
        }
        let e = match ty {
            Some(t) if self.is_loose(t) => LOOSE,
            _ => self.fresh(),
        };
        self.keys.insert(k, e);
        e
    }

    fn local(&self, b: usize, l: LocalId) -> u32 {
        self.local_elem
            .get(self.local_base[b] as usize + l as usize)
            .copied()
            .unwrap_or(NONE)
    }

    fn field_ty(&self, owner: &FieldOwner, index: u32) -> Option<Ty> {
        let pick = |fs: &[crate::infer::Field]| fs.get(index as usize).map(|f| f.ty.clone());
        match owner {
            FieldOwner::Class(c) => self.ctx.analysis.classes.get(c).and_then(|i| pick(&i.fields)),
            FieldOwner::Shape(i) | FieldOwner::Tuple(i) => {
                self.ctx.analysis.shapes.get(*i as usize).and_then(|s| pick(&s.fields))
            }
            FieldOwner::Env(e) => {
                self.ctx.envs.get(*e as usize).and_then(|s| s.get(index as usize)).map(|slot| slot.ty.clone())
            }
            _ => None,
        }
    }

    fn env_slot(&mut self, env_shape: u32, index: u32) -> u32 {
        let ty = self.field_ty(&FieldOwner::Env(env_shape), index);
        if ty.as_ref().is_some_and(|t| !self.is_loose(t) && !fn_typed(t)) {
            return NONE;
        }
        self.key(Key::Field(FieldOwner::Env(env_shape), index), ty.as_ref())
    }

    fn field(&mut self, owner: &FieldOwner, index: u32) -> u32 {
        if matches!(
            owner,
            FieldOwner::Closure
                | FieldOwner::Union(_)
                | FieldOwner::Sum(_)
                | FieldOwner::Unknown
                | FieldOwner::Cell(_)
        ) {
            return LOOSE;
        }
        let ty = self.field_ty(owner, index);
        if ty.as_ref().is_some_and(|t| !self.is_loose(t) && !fn_typed(t)) {
            return NONE;
        }
        let k = match owner {
            FieldOwner::Class(c) => {
                let by = self
                    .declaring
                    .get(&(c.clone(), index))
                    .cloned()
                    .unwrap_or_else(|| c.clone());
                Key::Field(FieldOwner::Class(by), index)
            }
            FieldOwner::Shape(i) | FieldOwner::Tuple(i) => Key::Field(
                FieldOwner::Shape(self.shape_group.get(*i as usize).copied().unwrap_or(*i)),
                index,
            ),
            FieldOwner::Env(e) => Key::Field(FieldOwner::Env(*e), index),
            FieldOwner::Frame(f) => Key::Field(FieldOwner::Frame(*f), index),
            FieldOwner::Closure
            | FieldOwner::Union(_)
            | FieldOwner::Sum(_)
            | FieldOwner::Unknown
            | FieldOwner::Cell(_) => unreachable!(),
        };
        self.key(k, ty.as_ref())
    }

    fn contents(&mut self, ty: &Ty) -> u32 {
        match ty.inner() {
            Ty::Array(e) | Ty::Dict(e) | Ty::Set(e) | Ty::Promise(e) | Ty::Iter(e) => {
                if !self.is_loose(e) && !fn_typed(e) {
                    return NONE;
                }
            }
            Ty::Map(_, v) => {
                if !self.is_loose(v) && !fn_typed(v) {
                    return NONE;
                }
            }
            Ty::ReadableStream(_)
            | Ty::StreamController(_)
            | Ty::WritableStream(_)
            | Ty::WritableController
            | Ty::EventTarget
            | Ty::StreamWrap => {}
            _ => return NONE,
        }
        let Some(c) = container(ty) else { return NONE };
        let held_ty = held(&c);
        self.key(Key::Contents(c), held_ty.as_ref())
    }

    fn cell(&mut self, ty: &Ty) -> u32 {
        let inner = ty.inner();
        if !self.is_loose(inner) && !fn_typed(inner) {
            return NONE;
        }
        self.key(Key::Cell(inner.clone()), Some(inner))
    }

    fn ret(&mut self, b: u32) -> u32 {
        let body = &self.bodies[b as usize];
        if body.is_async || body.is_generator || body.returns_bits {
            return LOOSE;
        }
        let ty = body.ret.0.clone();
        if !self.is_loose(&ty) && !fn_typed(&ty) {
            return NONE;
        }
        self.key(Key::Ret(b), Some(&ty))
    }

    fn local_ty(&self, b: usize, l: LocalId) -> Ty {
        self.bodies[b].locals[l as usize].ty.clone()
    }

    fn place(&mut self, b: usize, p: &Place) -> u32 {
        match p {
            Place::Local(l) => self.local(b, *l),
            Place::Field { owner, index, .. } => self.field(owner, *index),
            Place::Index { base, .. } => {
                let ty = self.local_ty(b, *base);
                let c = self.contents(&ty);
                if c != NONE {
                    c
                } else if self.is_provably_fn_free_index_base(&ty) {
                    NONE
                } else {
                    LOOSE
                }
            }
            Place::Cell(l) => {
                let d = &self.bodies[b].locals[*l as usize];
                match d.borrows {
                    Some(c) if !d.cell => {
                        let ty = self.local_ty(b, c);
                        let elem = self.contents(&ty);
                        if elem != NONE {
                            elem
                        } else if !self.is_loose(&d.ty) && !fn_typed(&d.ty) {
                            NONE
                        } else {
                            LOOSE
                        }
                    }
                    _ => {
                        let ty = d.ty.clone();
                        self.cell(&ty)
                    }
                }
            }
            Place::Global(name) => {
                if let Some(ty) = self.ctx.global_types.get(name) {
                    if !self.is_loose(ty) && !fn_typed(ty) {
                        return NONE;
                    }
                    self.key(Key::Global(name.clone()), Some(ty))
                } else {
                    self.key(Key::Global(name.clone()), None)
                }
            }
        }
    }

    fn place_readonly(&self, b: usize, p: &Place) -> u32 {
        match p {
            Place::Local(l) => self.local(b, *l),
            Place::Field { owner, index, .. } => {
                let k = match owner {
                    FieldOwner::Class(c) => {
                        let by = self
                            .declaring
                            .get(&(c.clone(), *index))
                            .cloned()
                            .unwrap_or_else(|| c.clone());
                        Key::Field(FieldOwner::Class(by), *index)
                    }
                    FieldOwner::Shape(i) | FieldOwner::Tuple(i) => Key::Field(
                        FieldOwner::Shape(self.shape_group.get(*i as usize).copied().unwrap_or(*i)),
                        *index,
                    ),
                    FieldOwner::Env(e) => Key::Field(FieldOwner::Env(*e), *index),
                    FieldOwner::Frame(f) => Key::Field(FieldOwner::Frame(*f), *index),
                    FieldOwner::Closure
                    | FieldOwner::Union(_)
                    | FieldOwner::Sum(_)
                    | FieldOwner::Unknown
                    | FieldOwner::Cell(_) => return LOOSE,
                };
                self.keys.get(&k).copied().unwrap_or(NONE)
            }
            Place::Index { base, .. } => {
                let ty = self.local_ty(b, *base);
                let Some(c) = container(&ty) else {
                    return if self.is_provably_fn_free_index_base(&ty) { NONE } else { LOOSE };
                };
                self.keys.get(&Key::Contents(c)).copied().unwrap_or(NONE)
            }
            Place::Cell(l) => {
                let d = &self.bodies[b].locals[*l as usize];
                match d.borrows {
                    Some(c) if !d.cell => {
                        let ty = self.local_ty(b, c);
                        let Some(cont) = container(&ty) else {
                            return if !self.is_loose(&d.ty) && !fn_typed(&d.ty) { NONE } else { LOOSE };
                        };
                        self.keys.get(&Key::Contents(cont)).copied().unwrap_or(NONE)
                    }
                    _ => self.keys.get(&Key::Cell(d.ty.inner().clone())).copied().unwrap_or(NONE),
                }
            }
            Place::Global(name) => self.keys.get(&Key::Global(name.clone())).copied().unwrap_or(NONE),
        }
    }

    fn place_ty_opt(&self, b: usize, p: &Place) -> Option<Ty> {
        match p {
            Place::Local(l) | Place::Cell(l) => Some(self.local_ty(b, *l)),
            Place::Field { owner, index, .. } => self.field_ty(owner, *index),
            Place::Global(name) => self.ctx.global_types.get(name).cloned(),
            Place::Index { base, .. } => match self.local_ty(b, *base).inner() {
                Ty::Array(e) | Ty::Dict(e) => Some((**e).clone()),
                Ty::TypedArray(_) => Some(Ty::Num),
                Ty::Str | Ty::StrLit(_) | Ty::StrSet(_) => Some(Ty::Str),
                _ => None,
            },
        }
    }

    fn place_ty(&self, b: usize, p: &Place) -> Ty {
        self.place_ty_opt(b, p).unwrap_or(Ty::Unknown)
    }

    fn operand(&mut self, b: usize, op: &Operand) -> u32 {
        match op {
            Operand::Copy(p) | Operand::Move(p) => {
                if let Place::Global(g) = p
                    && let Some(func_name) = self.const_global_fns.get(g).cloned()
                {
                    let e = self.fresh();
                    let f = self.func(&func_name);
                    self.make(e, f);
                    e
                } else {
                    self.place(b, p)
                }
            }
            Operand::Const(Const::FnRef(name)) => {
                self.escaped_fnrefs.insert(name.trim_start_matches('@').to_string());
                LOOSE
            }
            Operand::Const(_) => NONE,
        }
    }

    fn operand_readonly(&self, b: usize, op: &Operand) -> u32 {
        match op {
            Operand::Copy(p) | Operand::Move(p) => self.place_readonly(b, p),
            Operand::Const(Const::FnRef(_)) => LOOSE,
            Operand::Const(_) => NONE,
        }
    }

    fn operand_ty(&self, b: usize, op: &Operand) -> Ty {
        match op {
            Operand::Copy(p) | Operand::Move(p) => self.place_ty(b, p),
            _ => Ty::Unknown,
        }
    }

    fn bind(&mut self, args: &[u32], dest: u32, callee: u32, offset: usize) {
        let n_params = self.bodies[callee as usize].params.len();
        for (k, &arg) in args.iter().enumerate() {
            let idx = k + offset;
            if idx < n_params {
                let param_local = self.bodies[callee as usize].params[idx];
                let p = self.local(callee as usize, param_local);
                self.flow(p, arg);
            }
        }
        let ret = self.ret(callee);
        self.flow(dest, ret);
    }

    fn poison_body_params_and_ret(&mut self, callee: u32, offset: usize) {
        let n_params = self.bodies[callee as usize].params.len();
        for pi in offset..n_params {
            let param_local = self.bodies[callee as usize].params[pi];
            let p = self.local(callee as usize, param_local);
            self.flow(p, LOOSE);
        }
        let ret = self.ret(callee);
        self.flow(LOOSE, ret);
    }

    fn slot_targets(&self, key: &SlotKey) -> (&[u32], bool) {
        match key {
            SlotKey::Virtual(class, slot) => self
                .slots
                .get(&(class.clone(), *slot))
                .map(|(v, ext)| (v.as_slice(), *ext))
                .unwrap_or((&[], true)),
            SlotKey::Bound(Some(view), slot) => self
                .witness_entries
                .get(&(*view, *slot))
                .map(|(v, ext)| (v.as_slice(), *ext))
                .unwrap_or((&[], true)),
            SlotKey::Bound(None, slot) => self
                .witness_entries_any
                .get(slot)
                .map(|(v, ext)| (v.as_slice(), *ext))
                .unwrap_or((&[], true)),
        }
    }

    fn compute_slot_param(&mut self, key: &SlotKey, k: usize, offset: usize) -> (u32, bool) {
        let idx = k + offset;
        let (targets, has_ext) = self.slot_targets(key);
        let mut any_loose = has_ext;
        let mut typed = Vec::new();
        for &t in targets {
            let body = &self.bodies[t as usize];
            if idx < body.params.len() {
                let p = self.local(t as usize, body.params[idx]);
                if p == LOOSE {
                    any_loose = true;
                } else if p != NONE {
                    typed.push(p);
                }
            }
        }
        let mut typed_hub = NONE;
        for p in typed {
            if typed_hub == NONE {
                typed_hub = p;
            } else {
                self.union(typed_hub, p);
            }
        }
        (typed_hub, any_loose)
    }

    fn compute_slot_ret(&mut self, key: &SlotKey) -> (u32, bool) {
        let (targets, has_ext) = self.slot_targets(key);
        let targets: Vec<u32> = targets.to_vec();
        let mut any_loose = has_ext;
        let mut typed_hub = NONE;
        for t in targets {
            let r = self.ret(t);
            if r == LOOSE {
                any_loose = true;
            } else if r != NONE {
                if typed_hub == NONE {
                    typed_hub = r;
                } else {
                    self.union(typed_hub, r);
                }
            }
        }
        (typed_hub, any_loose)
    }

    fn bind_slot(&mut self, key: SlotKey, args: &[u32], dest: u32, offset: usize) {
        for (k, &arg) in args.iter().enumerate() {
            if arg == NONE {
                continue;
            }
            let cached = self
                .slot_hubs
                .get(&key)
                .and_then(|h| h.params.get(k))
                .and_then(|x| *x);
            let (typed_hub, any_loose) = match cached {
                Some(pair) => pair,
                None => {
                    let pair = self.compute_slot_param(&key, k, offset);
                    let hub = self.slot_hubs.entry(key.clone()).or_default();
                    if hub.params.len() <= k {
                        hub.params.resize(k + 1, None);
                    }
                    hub.params[k] = Some(pair);
                    pair
                }
            };
            if typed_hub != NONE {
                self.flow(typed_hub, arg);
            }
            if any_loose {
                self.flow(LOOSE, arg);
            }
        }
        if dest != NONE {
            let cached = self.slot_hubs.get(&key).and_then(|h| h.ret);
            let (typed_hub, any_loose) = match cached {
                Some(pair) => pair,
                None => {
                    let pair = self.compute_slot_ret(&key);
                    let hub = self.slot_hubs.entry(key.clone()).or_default();
                    hub.ret = Some(pair);
                    pair
                }
            };
            if typed_hub != NONE {
                self.flow(dest, typed_hub);
            }
            if any_loose {
                self.flow(dest, LOOSE);
            }
        }
    }

    fn rvalue(&mut self, b: usize, rv: &RValue, dst: u32, dst_ty: &Ty) {
        match rv {
            RValue::Use(op)
            | RValue::Cast { val: op, .. }
            | RValue::ViewOf { value: op, .. }
            | RValue::Recast { value: op, .. }
            | RValue::IfaceIdentity(op)
            | RValue::SumNew { value: op, .. }
            | RValue::SumGet { value: op, .. }
            | RValue::SumRetag { value: op, .. }
            | RValue::IfaceNew { value: op, .. }
            | RValue::Box(op, _)
            | RValue::Unbox(op, _)
            | RValue::FromBits(op, _)
            | RValue::ToBits(op) => {
                let s = self.operand(b, op);
                self.flow(dst, s);
            }
            RValue::Load(p) => {
                if let Place::Global(g) = p
                    && let Some(func_name) = self.const_global_fns.get(g).cloned()
                {
                    if dst != NONE {
                        let f = self.func(&func_name);
                        self.make(dst, f);
                    }
                } else {
                    let s = self.place(b, p);
                    self.flow(dst, s);
                }
            }
            RValue::New { class, args, ctor: true, .. } => {
                let mut nodes = vec![NONE];
                for x in args {
                    nodes.push(self.operand(b, x));
                }
                if let Some(&c) = self.by_name.get(format!("ts.{class}.ctor").as_str()) {
                    if nodes.iter().any(|&n| n != NONE) {
                        self.bind(&nodes, NONE, c, 0);
                    }
                } else {
                    for n in nodes {
                        self.flow(LOOSE, n);
                    }
                }
            }
            RValue::New { ctor: false, .. } => {}
            RValue::Array { elem, items, .. } => {
                let c = self.contents(&Ty::Array(Arc::new(elem.clone())));
                for x in items {
                    let s = self.operand(b, x);
                    self.flow(c, s);
                }
            }
            RValue::Object { shape, fields, .. } => {
                for (k, x) in fields.iter().enumerate() {
                    let key = self.field(&FieldOwner::Shape(*shape), k as u32);
                    let s = self.operand(b, x);
                    self.flow(key, s);
                }
            }
            RValue::Tuple { shape, items, .. } => {
                for (k, x) in items.iter().enumerate() {
                    let key = self.field(&FieldOwner::Tuple(*shape), k as u32);
                    let s = self.operand(b, x);
                    self.flow(key, s);
                }
            }
            RValue::Closure { func, env, env_shape, kind, .. } => {
                let f = self.func(func);
                self.make(dst, f);
                for (k, x) in env.iter().enumerate() {
                    let slot = self.env_slot(*env_shape, k as u32);
                    let s = self.operand(b, x);
                    self.flow(slot, s);
                }
                if *kind == ClosureKind::Class {
                    let self_slot = self.env_slot(*env_shape, 0);
                    self.make(self_slot, f);
                } else if *kind == ClosureKind::Founder {
                    let self_slot = self.env_slot(*env_shape, FAMILY_HEAD);
                    self.make(self_slot, f);
                }
            }
            RValue::Member { func, env_shape, slot, .. } => {
                let f = self.func(func);
                self.make(dst, f);
                let env_s = self.env_slot(*env_shape, *slot);
                self.make(env_s, f);
            }
            RValue::NewCell(op) => {
                let c = self.cell(dst_ty);
                let s = self.operand(b, op);
                self.flow(c, s);
            }
            RValue::Call { func, args } => self.call(b, func, args, dst, dst_ty),
            // Code-pointer equality checks (`branch_on_code`) compare against
            // `Const::FnRef` without escaping the function pointer.
            RValue::Binary(BinOp::Eq | BinOp::Ne, l, r) => {
                if !matches!(l, Operand::Const(Const::FnRef(_))) {
                    let _ = self.operand(b, l);
                }
                if !matches!(r, Operand::Const(Const::FnRef(_))) {
                    let _ = self.operand(b, r);
                }
            }
            RValue::Binary(_, l, r) => {
                let _ = self.operand(b, l);
                let _ = self.operand(b, r);
            }
            RValue::Integer { .. }
            | RValue::Unary(..)
            | RValue::Len(_)
            | RValue::IsInstance { .. }
            | RValue::IsExactClass { .. }
            | RValue::UnionTag { .. }
            | RValue::UnionIndex(_)
            | RValue::SumTag(_)
            | RValue::DescIs { .. }
            | RValue::DescWord(_)
            | RValue::DescId(_)
            | RValue::ConcatN(_)
            | RValue::AppendN(_) => {}
            RValue::NativeNew { .. } | RValue::FfiPool(_) | RValue::NapiExports(_) => {
                self.flow(dst, LOOSE);
            }
            RValue::NapiFrom(inner) => {
                let s = self.operand(b, &inner.0);
                self.flow(LOOSE, s);
                self.flow(dst, LOOSE);
            }
            RValue::NapiInto(inner) => {
                let s = self.operand(b, &inner.0);
                self.flow(LOOSE, s);
                self.flow(dst, LOOSE);
            }
            RValue::NapiCall(inner) => {
                let s0 = self.operand(b, &inner.0);
                let s1 = self.operand(b, &inner.1);
                self.flow(LOOSE, s0);
                self.flow(LOOSE, s1);
                for a in &inner.2 {
                    let sa = self.operand(b, a);
                    self.flow(LOOSE, sa);
                }
                self.flow(dst, LOOSE);
            }
            RValue::NapiNew(inner) => {
                let s0 = self.operand(b, &inner.0);
                self.flow(LOOSE, s0);
                for a in &inner.1 {
                    let sa = self.operand(b, a);
                    self.flow(LOOSE, sa);
                }
                self.flow(dst, LOOSE);
            }
        }
    }

    fn call(&mut self, b: usize, func: &Callee, args: &[Operand], dest: u32, dest_ty: &Ty) {
        let nodes: Vec<u32> = args.iter().map(|x| self.operand(b, x)).collect();
        match func {
            Callee::Static(name) => {
                let bare = name.trim_start_matches('@');
                if let Some(&t) = self.by_name.get(bare) {
                    if dest != NONE || nodes.iter().any(|&n| n != NONE) {
                        self.bind(&nodes, dest, t, 0);
                    }
                } else if let Some(row) = crate::rt::find(bare) {
                    self.helper(b, bare, args, &nodes, (dest, dest_ty), row.own);
                } else {
                    for &n in &nodes {
                        self.flow(LOOSE, n);
                    }
                    self.flow(dest, LOOSE);
                }
            }
            Callee::Virtual { class, slot, .. } => {
                if dest == NONE && nodes.iter().all(|&n| n == NONE) {
                    return;
                }
                let key = SlotKey::Virtual(class.clone(), *slot);
                let (targets, has_ext) = self.slot_targets(&key);
                if targets.is_empty() {
                    for &n in &nodes {
                        self.flow(LOOSE, n);
                    }
                    self.flow(dest, LOOSE);
                } else if targets.len() == 1 && !has_ext {
                    let t = targets[0];
                    self.bind(&nodes, dest, t, 0);
                } else {
                    self.bind_slot(key, &nodes, dest, 0);
                }
            }
            Callee::Bound { view, slot, .. } => {
                if *slot == WitnessTable::ALWAYS_NULL_SLOT {
                    return;
                }
                let user_nodes = &nodes[..nodes.len().saturating_sub(1)];
                if dest == NONE && user_nodes.iter().all(|&n| n == NONE) {
                    return;
                }
                let key = SlotKey::Bound(Some(*view), *slot);
                let (targets, has_ext) = self.slot_targets(&key);
                if targets.is_empty() {
                    for &n in user_nodes {
                        self.flow(LOOSE, n);
                    }
                    self.flow(dest, LOOSE);
                } else if targets.len() == 1 && !has_ext {
                    let t = targets[0];
                    self.bind(user_nodes, dest, t, 1);
                } else {
                    self.bind_slot(key, user_nodes, dest, 1);
                }
            }
            Callee::Lambda { func, .. } => {
                let user_nodes = &nodes[..nodes.len().saturating_sub(1)];
                if let Some((t, offset)) = self.resolve_symbol(func.trim_start_matches('@')) {
                    if dest != NONE || user_nodes.iter().any(|&n| n != NONE) {
                        self.bind(user_nodes, dest, t, offset);
                    }
                } else {
                    for &n in user_nodes {
                        self.flow(LOOSE, n);
                    }
                    self.flow(dest, LOOSE);
                }
            }
            Callee::Closure(op) => {
                let callee = self.operand(b, op);
                let user_nodes = &nodes[..nodes.len().saturating_sub(1)];
                if callee == NONE {
                    for &n in user_nodes {
                        self.flow(LOOSE, n);
                    }
                    self.flow(dest, LOOSE);
                } else {
                    self.closure_calls.push(ClosureCall {
                        callee,
                        args: user_nodes.to_vec(),
                        dest,
                    });
                }
            }
            Callee::Runtime(name) => {
                if let Some(row) = crate::rt::find(name) {
                    self.helper(b, name, args, &nodes, (dest, dest_ty), row.own);
                } else {
                    for &n in &nodes {
                        self.flow(LOOSE, n);
                    }
                    self.flow(dest, LOOSE);
                }
            }
            Callee::Native(_) | Callee::Foreign { .. } => {
                for &n in &nodes {
                    self.flow(LOOSE, n);
                }
                self.flow(dest, LOOSE);
            }
            Callee::Intrinsic(..) => {}
        }
    }

    fn methods(&mut self, ty: &Ty) -> Vec<u32> {
        let fields: Vec<(FieldOwner, usize)> = match ty.inner() {
            Ty::Shape(i) => self
                .ctx
                .analysis
                .shapes
                .get(*i as usize)
                .map_or(Vec::new(), |s| (0..s.fields.len()).map(|k| (FieldOwner::Shape(*i), k)).collect()),
            Ty::Class(c) => self
                .ctx
                .analysis
                .classes
                .get(c)
                .map_or(Vec::new(), |s| (0..s.fields.len()).map(|k| (FieldOwner::Class(c.clone()), k)).collect()),
            _ => Vec::new(),
        };
        let fns: Vec<(FieldOwner, usize)> = fields
            .into_iter()
            .filter(|(o, k)| self.field_ty(o, *k as u32).is_some_and(|t| fn_typed(&t)))
            .collect();
        fns.into_iter().map(|(o, k)| self.field(&o, k as u32)).collect()
    }

    fn helper(
        &mut self,
        b: usize,
        name: &str,
        args: &[Operand],
        nodes: &[u32],
        dest: (u32, &Ty),
        own: crate::rt::Own,
    ) {
        let (dest, dest_ty) = dest;
        let a = self.ctx.analysis;
        let tys: Vec<Ty> = args
            .iter()
            .map(|x| match self.operand_ty(b, x) {
                Ty::Class(c) if crate::infer::Infer::native_of(a, &c) == Some(Ty::EventTarget) => {
                    Ty::EventTarget
                }
                t => t,
            })
            .collect();
        let held_nodes: Vec<u32> = tys.iter().map(|t| self.contents(t)).collect();
        let keeps = |i: usize| match own.keeps {
            Keeps::Any => true,
            Keeps::Nothing => false,
            Keeps::Into(list) => list.iter().any(|k| *k as usize == i),
        };
        for (c, &held_c) in held_nodes.iter().enumerate() {
            if held_c == NONE || (matches!(own.keeps, Keeps::Into(_)) && c != 0) {
                continue;
            }
            for (j, &arg) in nodes.iter().enumerate() {
                if j != c && keeps(j) {
                    self.flow(held_c, arg);
                }
            }
        }
        let made = match own.answers {
            Answer::Fresh | Answer::From(_) => self.contents(dest_ty),
            _ => NONE,
        };
        for (c, held_c) in held_nodes
            .iter()
            .enumerate()
            .map(|(c, &h)| (Some(c), h))
            .chain(std::iter::once((None, made)))
        {
            if held_c == NONE {
                continue;
            }
            let ty = match c {
                Some(c) => &tys[c],
                None => dest_ty,
            };
            for (j, &arg) in nodes.iter().enumerate() {
                if Some(j) == c || !keeps(j) {
                    continue;
                }
                if c.is_none() {
                    self.flow(held_c, arg);
                }
                if holds_functions(ty) {
                    for m in self.methods(&tys[j]) {
                        self.flow(held_c, m);
                    }
                }
            }
        }
        if dest != NONE {
            match own.answers {
                Answer::Arg(i) => {
                    if let Some(&arg) = nodes.get(i as usize) {
                        self.flow(dest, arg);
                    } else {
                        self.flow(dest, LOOSE);
                    }
                }
                Answer::Slot(i) => {
                    if let Some(&h) = held_nodes.get(i as usize)
                        && h != NONE
                    {
                        self.flow(dest, h);
                    } else {
                        self.flow(dest, LOOSE);
                    }
                }
                Answer::From(k) => {
                    if let Some(&h) = held_nodes.get(k as usize)
                        && h != NONE
                    {
                        self.flow(dest, h);
                    } else {
                        self.flow(dest, LOOSE);
                    }
                }
                Answer::Fresh => {
                    // Sound conservative rule: a runtime helper returning a fresh
                    // function-typed or loose value may have obtained it outside
                    // MIR (e.g. a runtime-built closure or untyped table).
                    self.flow(dest, LOOSE);
                }
            }
        }
        if !is_non_invoking_rt(name, own.contents) {
            for (&n, t) in nodes.iter().zip(&tys) {
                if n != NONE && (fn_typed(t) || self.is_loose(t)) {
                    self.runtime_callbacks.push(n);
                }
            }
        }
    }

    fn read(&mut self) {
        for (b, body) in self.bodies.iter().enumerate() {
            for block in &body.blocks {
                for st in &block.stmts {
                    match &st.kind {
                        StmtKind::Assign(p, rv) => {
                            let ty = self.place_ty(b, p);
                            let dst = self.place(b, p);
                            self.rvalue(b, rv, dst, &ty);
                        }
                        StmtKind::Eval(rv) => self.rvalue(b, rv, NONE, &Ty::Void),
                        StmtKind::Dup(_)
                        | StmtKind::Drop(_)
                        | StmtKind::StorageLive(_)
                        | StmtKind::StorageDead(_) => {}
                    }
                }
                match &block.term {
                    Term::Call { func, args, dest, .. } => {
                        let dst = dest.as_ref().map_or(NONE, |p| self.place(b, p));
                        let ty = dest.as_ref().map_or(Ty::Void, |p| self.place_ty(b, p));
                        self.call(b, func, args, dst, &ty);
                    }
                    Term::Await { dest: Some(p), .. } => {
                        let dst = self.place(b, p);
                        self.flow(dst, LOOSE);
                    }
                    Term::Return(Some(op)) => {
                        let ret = self.ret(b as u32);
                        let s = self.operand(b, op);
                        self.flow(ret, s);
                    }
                    Term::Yield { value: op, .. } | Term::Throw { value: op, .. } => {
                        let s = self.operand(b, op);
                        self.flow(LOOSE, s);
                    }
                    Term::Goto(_)
                    | Term::If { .. }
                    | Term::Switch { .. }
                    | Term::Await { dest: None, .. }
                    | Term::Return(None)
                    | Term::Park
                    | Term::Resume
                    | Term::Unreachable => {}
                }
            }
        }
        let escaped: Vec<String> = self.escaped_fnrefs.iter().cloned().collect();
        for name in escaped {
            if let Some((t, offset)) = self.resolve_symbol(&name)
                && self.bodies[t as usize].coroutine.is_none()
            {
                self.poison_body_params_and_ret(t, offset);
            }
        }
    }

    fn loose_fns(&mut self) -> Vec<u32> {
        let root = self.find(LOOSE);
        let mut seen_roots: HashSet<u32> = HashSet::default();
        seen_roots.insert(root);
        let mut out: Vec<u32> = self.fns[root as usize].iter().copied().collect();
        let sources = self.to_loose.clone();
        for s in sources {
            let r = self.find(s);
            if seen_roots.insert(r) {
                out.extend(self.fns[r as usize].iter().copied());
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    fn settle(&mut self) {
        let mut bound_loose_calls: HashSet<u32> = HashSet::default();
        let mut poisoned_bodies: HashSet<u32> = HashSet::default();
        let mut any_loose_call = false;
        let mut seen_closure: Vec<(u32, usize)> = vec![(NONE, 0); self.closure_calls.len()];
        let mut seen_rt: Vec<(u32, usize)> = vec![(NONE, 0); self.runtime_callbacks.len()];
        loop {
            let mut grew = false;
            for (i, seen_entry) in seen_closure.iter_mut().enumerate() {
                let callee = self.closure_calls[i].callee;
                if callee == NONE {
                    continue;
                }
                let r = self.find(callee);
                if callee == LOOSE || self.reads_loose[r as usize] {
                    any_loose_call = true;
                    if bound_loose_calls.insert(i as u32) {
                        grew = true;
                        let (args, dest) =
                            (self.closure_calls[i].args.clone(), self.closure_calls[i].dest);
                        for arg in args {
                            self.flow(LOOSE, arg);
                        }
                        self.flow(dest, LOOSE);
                    }
                    continue;
                }
                let len = self.fns[r as usize].len();
                if len == 0 || *seen_entry == (r, len) {
                    continue;
                }
                *seen_entry = (r, len);
                let direct: Vec<u32> = self.fns[r as usize].iter().copied().collect();
                for f in direct {
                    match self.name_body[f as usize] {
                        Some((t, offset)) => {
                            if !self.bound.insert((i as u32, t)) {
                                continue;
                            }
                            grew = true;
                            let (args, dest) = (
                                self.closure_calls[i].args.clone(),
                                self.closure_calls[i].dest,
                            );
                            self.bind(&args, dest, t, offset);
                        }
                        None => {
                            if bound_loose_calls.insert(i as u32) {
                                grew = true;
                                let (args, dest) = (
                                    self.closure_calls[i].args.clone(),
                                    self.closure_calls[i].dest,
                                );
                                for arg in args {
                                    self.flow(LOOSE, arg);
                                }
                                self.flow(dest, LOOSE);
                            }
                        }
                    }
                }
            }
            for (i, seen_entry) in seen_rt.iter_mut().enumerate() {
                let e = self.runtime_callbacks[i];
                if e == NONE {
                    continue;
                }
                let r = self.find(e);
                if e == LOOSE || self.reads_loose[r as usize] {
                    any_loose_call = true;
                    continue;
                }
                let len = self.fns[r as usize].len();
                if len == 0 || *seen_entry == (r, len) {
                    continue;
                }
                *seen_entry = (r, len);
                let direct: Vec<u32> = self.fns[r as usize].iter().copied().collect();
                for f in direct {
                    if let Some((t, offset)) = self.name_body[f as usize]
                        && poisoned_bodies.insert(t)
                    {
                        grew = true;
                        self.poison_body_params_and_ret(t, offset);
                    }
                }
            }
            if any_loose_call {
                let loose_fns = self.loose_fns();
                for f in loose_fns {
                    if let Some((t, offset)) = self.name_body[f as usize]
                        && poisoned_bodies.insert(t)
                    {
                        grew = true;
                        self.poison_body_params_and_ret(t, offset);
                    }
                }
            }
            if !grew {
                break;
            }
        }
    }

    /// LLVM closure-entry ABI for a candidate devirtualisation target, or `None`
    /// if the symbol is not a callable closure entry in the emitted module.
    fn target_abi(&self, bare: &str) -> Option<ClosureAbi> {
        if let Some(&bid) = self.by_name.get(bare) {
            return body_closure_abi(&self.bodies[bid as usize]);
        }
        if let Some(key) = bare.strip_prefix("ts.").and_then(|s| s.strip_suffix(".thunk"))
            && self.ctx.fn_thunks.contains(key)
            && let Some(sig) = self.ctx.analysis.fns.get(key)
        {
            let mut params = Vec::with_capacity(sig.params.len() + 3);
            params.push("ptr");
            if sig.receiver.is_some() {
                params.push("ptr");
            }
            for ty in &sig.params {
                params.push(if ty.is_num() { "double" } else { ty.ll() });
            }
            params.push("i64");
            let ret_ty = sig.call_result();
            let ret = if ret_ty.is_num() { "double" } else { ret_ty.ll_ret() };
            return Some(ClosureAbi { params, ret });
        }
        None
    }

    fn place_ll(&self, body: &Body, place: &Place) -> Option<&'static str> {
        match place {
            Place::Local(l) => {
                let d = body.locals.get(*l as usize)?;
                Some(if d.boxed { "ptr" } else { d.ty.ll_repr(d.repr) })
            }
            Place::Cell(l) => {
                let d = body.locals.get(*l as usize)?;
                Some(d.ty.ll_repr(d.repr))
            }
            Place::Field { owner, index, .. } => match owner {
                FieldOwner::Class(c) => {
                    let info = self.ctx.analysis.classes.get(c)?;
                    match info.fields.get(*index as usize) {
                        Some(f) => Some(f.ty.ll_held(f.repr)),
                        None if *index < info.fields.len() as u32 + info.presence_words => Some("i32"),
                        None => Some("ptr"),
                    }
                }
                FieldOwner::Shape(i) | FieldOwner::Tuple(i) => {
                    let sh = self.ctx.analysis.shapes.get(*i as usize)?;
                    sh.fields.get(*index as usize).map(|f| f.ty.ll_held(f.repr))
                }
                FieldOwner::Env(e) => {
                    self.ctx.envs.get(*e as usize)?.get(*index as usize).map(|s| s.ll)
                }
                _ => None,
            },
            Place::Index { base, .. } => match body.locals.get(*base as usize)?.ty.inner() {
                Ty::Array(e) => Some(e.ll_repr(self.ctx.analysis.elem_repr(e))),
                Ty::TypedArray(p) if p.is_big() => Some("ptr"),
                Ty::TypedArray(p) => Some(p.store_repr().ll()),
                _ => Some("ptr"),
            },
            Place::Global(g) => self.ctx.global_types.get(g).map(Ty::ll),
        }
    }

    fn operand_ll(&self, body: &Body, op: &Operand) -> Option<&'static str> {
        match op {
            Operand::Copy(p) | Operand::Move(p) => self.place_ll(body, p),
            Operand::Const(c) => Some(match c {
                Const::Int(_) | Const::FrameSize(_) => "i64",
                Const::F64(_) => "double",
                Const::Bool(_) => "i1",
                Const::Str(_)
                | Const::Null
                | Const::Undef
                | Const::FnRef(_)
                | Const::Global(_)
                | Const::ElemOps(_)
                | Const::ValueOps(_)
                | Const::CloneOf(_)
                | Const::ShareOf(_)
                | Const::PublishOf(_)
                | Const::AnyOps(_)
                | Const::BigIntSlot(_)
                | Const::IntlSlot(_) => "ptr",
            }),
        }
    }

    fn call_abi(&self, b: usize, args: &[Operand], dest: Option<&Place>) -> Option<ClosureAbi> {
        if args.is_empty() {
            return None;
        }
        let body = &self.bodies[b];
        let mut params = Vec::with_capacity(args.len() + 1);
        params.push("ptr");
        let last = args.len() - 1;
        for (i, arg) in args.iter().enumerate() {
            let ll = self.operand_ll(body, arg)?;
            let want = if i == last {
                "i64"
            } else if ll == "i64" {
                "double"
            } else if ll == "void" {
                "ptr"
            } else {
                ll
            };
            params.push(want);
        }
        let ret = match dest {
            Some(p) => {
                let ty = self.place_ty_opt(b, p)?;
                if ty.is_num() { "double" } else { ty.ll_ret() }
            }
            None => "void",
        };
        Some(ClosureAbi { params, ret })
    }

    fn build_loose_by_abi(&mut self) {
        let bodies = self.bodies;
        let mut entry_constructed: HashSet<&str> = HashSet::default();
        let mut unbox_constructed: HashSet<&str> = HashSet::default();
        let mut non_unbox_constructed: HashSet<&str> = HashSet::default();
        for body in bodies {
            let is_entry = is_entry_init_body(body);
            let is_unbox = body.name.trim_start_matches('@').starts_with("ts.unbox.fn.");
            for block in &body.blocks {
                for st in &block.stmts {
                    let rv = match &st.kind {
                        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                        _ => continue,
                    };
                    if let RValue::Closure { func, .. } | RValue::Member { func, .. } = rv {
                        let bare = func.trim_start_matches('@');
                        if is_entry {
                            entry_constructed.insert(bare);
                        }
                        if is_unbox {
                            unbox_constructed.insert(bare);
                        } else {
                            non_unbox_constructed.insert(bare);
                        }
                    }
                }
            }
        }
        let unbox_fallbacks: HashSet<String> = unbox_constructed
            .into_iter()
            .filter(|bare| !non_unbox_constructed.contains(bare))
            .map(str::to_string)
            .collect();
        let loose_fids = self.loose_fns();
        let mut by_abi: HashMap<ClosureAbi, Vec<(String, u8)>> = HashMap::default();
        for fid in loose_fids {
            let bare = &self.names[fid as usize];
            let Some(abi) = self.target_abi(bare) else { continue };
            let is_unbox_fb = unbox_fallbacks.contains(bare.as_str());
            let small_body = self
                .by_name
                .get(bare.as_str())
                .is_some_and(|&bid| self.bodies[bid as usize].blocks.len() <= 16);
            let tier = if entry_constructed.contains(bare.as_str()) {
                0
            } else if !is_unbox_fb
                && small_body
                && !bare.starts_with("ts.fnadapt.")
                && !bare.starts_with("ts.api.")
                && !bare.ends_with(".bound")
            {
                1
            } else if !is_unbox_fb && small_body {
                2
            } else {
                3
            };
            by_abi.entry(abi).or_default().push((bare.clone(), tier));
        }
        for list in by_abi.values_mut() {
            list.sort_by(|a, b| a.1.cmp(&b.1).then_with(|| a.0.cmp(&b.0)));
            list.dedup_by(|a, b| a.0 == b.0);
        }
        self.unbox_fallbacks = unbox_fallbacks;
        self.loose_by_abi = by_abi;
    }

    fn plan_call(
        &self,
        b: usize,
        op: &Operand,
        args: &[Operand],
        dest: Option<&Place>,
        poly: PolyMode,
    ) -> Option<CallPlan> {
        if let Some(Place::Global(g)) = op.place()
            && let Some(bare) = self.const_global_fns.get(g)
        {
            let call_abi = self.call_abi(b, args, dest)?;
            let target_abi = self.target_abi(bare)?;
            if target_abi == call_abi {
                return Some(CallPlan::Mono(bare.clone()));
            }
            return None;
        }
        let e = self.operand_readonly(b, op);
        if e == NONE {
            return None;
        }
        let r = self.find_const(e);
        let is_loose = e == LOOSE || self.reads_loose[r as usize];
        if !is_loose {
            let set = &self.fns[r as usize];
            if set.is_empty() {
                return None;
            }
            let call_abi = self.call_abi(b, args, dest)?;
            if set.len() == 1 {
                let &fid = set.iter().next()?;
                let bare = &self.names[fid as usize];
                let target_abi = self.target_abi(bare)?;
                if target_abi == call_abi {
                    return Some(CallPlan::Mono(bare.clone()));
                }
                return None;
            }
            if poly != PolyMode::Off && set.len() <= MAX_TARGETS {
                let Some(Place::Local(l)) = op.place() else { return None };
                let decl = &self.bodies[b].locals[*l as usize];
                if decl.boxed || decl.cell {
                    return None;
                }
                let mut list: Vec<String> = Vec::with_capacity(set.len());
                for &fid in set {
                    let bare = &self.names[fid as usize];
                    let target_abi = self.target_abi(bare)?;
                    if target_abi != call_abi {
                        return None;
                    }
                    list.push(bare.clone());
                }
                list.sort();
                return Some(CallPlan::Poly(list));
            }
            return None;
        }
        if poly != PolyMode::Loose {
            return None;
        }
        let Some(Place::Local(l)) = op.place() else { return None };
        let decl = &self.bodies[b].locals[*l as usize];
        if decl.boxed || decl.cell {
            return None;
        }
        let call_abi = self.call_abi(b, args, dest)?;
        let caller_name = self.bodies[b].name.trim_start_matches('@');
        // Non-unbox-fallback local targets in this equivalence class. Fallback
        // adapters constructed only inside `ts.unbox.fn.*` are slow paths for
        // mismatched function descriptors and must not shadow entry-constructed
        // user callbacks flowing through `LOOSE`.
        let local_targets: Vec<String> = if e != LOOSE {
            let mut v: Vec<String> = self.fns[r as usize]
                .iter()
                .filter_map(|&fid| {
                    let bare = &self.names[fid as usize];
                    (!self.unbox_fallbacks.contains(bare.as_str())
                        && self.target_abi(bare).as_ref() == Some(&call_abi))
                    .then(|| bare.clone())
                })
                .collect();
            v.sort();
            v.dedup();
            v
        } else {
            Vec::new()
        };
        if let Some(candidates) = self.loose_by_abi.get(&call_abi) {
            let tier0: Vec<String> = candidates
                .iter()
                .take_while(|(_, tier)| *tier == 0)
                .filter(|(name, _)| name.as_str() != caller_name)
                .map(|(name, _)| name.clone())
                .collect();
            let tier01: Vec<String> = candidates
                .iter()
                .take_while(|(_, tier)| *tier <= 1)
                .filter(|(name, _)| name.as_str() != caller_name)
                .map(|(name, _)| name.clone())
                .collect();
            if !tier0.is_empty() && tier0.len() <= MAX_TARGETS {
                let mut picked = if !tier01.is_empty() && tier01.len() <= MAX_TARGETS {
                    tier01
                } else {
                    tier0
                };
                for t in &local_targets {
                    if !picked.contains(t) && picked.len() < MAX_TARGETS {
                        picked.push(t.clone());
                    }
                }
                return Some(CallPlan::Poly(picked));
            }
            if !local_targets.is_empty() && local_targets.len() <= MAX_TARGETS {
                return Some(CallPlan::Poly(local_targets));
            }
            if !candidates.is_empty() && candidates.len() <= MAX_TARGETS {
                return Some(CallPlan::Poly(
                    candidates.iter().map(|(name, _)| name.clone()).collect(),
                ));
            }
            if !tier01.is_empty() && tier01.len() <= MAX_TARGETS {
                return Some(CallPlan::Poly(tier01));
            }
            return None;
        }
        if !local_targets.is_empty() && local_targets.len() <= MAX_TARGETS {
            return Some(CallPlan::Poly(local_targets));
        }
        None
    }

    fn plan_body_edits(
        &self,
        bi: usize,
        guard_poly: bool,
        force_loose: bool,
        hot_loop_callees: &mut HashSet<usize>,
    ) -> BodyEdits {
        let body = &self.bodies[bi];
        let mut edits = BodyEdits::default();
        if !has_closure_call(body) {
            return edits;
        }
        let in_loop = if guard_poly && !body.small && !force_loose {
            Some(loop_blocks(body))
        } else {
            None
        };
        let mut note_hot = |target: &str| {
            if let Some(&tid) = self.by_name.get(target.trim_start_matches('@'))
                && tid as usize != bi
            {
                let tb = &self.bodies[tid as usize];
                if tb.env_shape.is_some()
                    && !tb.small
                    && tb.blocks.len() <= 8
                    && has_closure_call(tb)
                {
                    hot_loop_callees.insert(tid as usize);
                }
            }
        };
        for (block_idx, block) in body.blocks.iter().enumerate() {
            let block_in_loop = !force_loose && in_loop.as_ref().is_some_and(|v| v[block_idx]);
            let poly = if guard_poly && !body.small && !block.unlikely {
                if force_loose || block_in_loop {
                    PolyMode::Loose
                } else {
                    PolyMode::Exact
                }
            } else {
                PolyMode::Off
            };
            let bid = block_idx as BlockId;
            for (si, st) in block.stmts.iter().enumerate() {
                if block_in_loop
                    && let StmtKind::Assign(
                        _,
                        RValue::Call { func: Callee::Lambda { func: name, .. }, .. },
                    )
                    | StmtKind::Eval(RValue::Call { func: Callee::Lambda { func: name, .. }, .. }) =
                        &st.kind
                {
                    note_hot(name);
                }
                let call = match &st.kind {
                    StmtKind::Assign(dest, RValue::Call { func: Callee::Closure(op), args }) => {
                        Some((op, args.as_slice(), Some(dest)))
                    }
                    StmtKind::Eval(RValue::Call { func: Callee::Closure(op), args }) => {
                        Some((op, args.as_slice(), None))
                    }
                    _ => None,
                };
                let Some((op, args, dest)) = call else { continue };
                match self.plan_call(bi, op, args, dest, poly) {
                    Some(CallPlan::Mono(target)) => {
                        if block_in_loop {
                            note_hot(&target);
                        }
                        edits.mono.push(MonoEdit { loc: CallLoc::Stmt(bid, si), target });
                    }
                    Some(CallPlan::Poly(targets)) => {
                        if block_in_loop {
                            for t in &targets {
                                note_hot(t);
                            }
                        }
                        edits.poly.push(PolyGuard { loc: CallLoc::Stmt(bid, si), targets });
                    }
                    None => {}
                }
            }
            if block_in_loop
                && let Term::Call { func: Callee::Lambda { func: name, .. }, .. } = &block.term
            {
                note_hot(name);
            }
            if let Term::Call { func: Callee::Closure(op), args, dest, .. } = &block.term {
                match self.plan_call(bi, op, args, dest.as_ref(), poly) {
                    Some(CallPlan::Mono(target)) => {
                        if block_in_loop {
                            note_hot(&target);
                        }
                        edits.mono.push(MonoEdit { loc: CallLoc::Term(bid), target });
                    }
                    Some(CallPlan::Poly(targets)) => {
                        if block_in_loop {
                            for t in &targets {
                                note_hot(t);
                            }
                        }
                        edits.poly.push(PolyGuard { loc: CallLoc::Term(bid), targets });
                    }
                    None => {}
                }
            }
        }
        edits
    }

    fn plan_edits(&self, guard_poly: bool) -> Vec<BodyEdits> {
        let mut all = Vec::with_capacity(self.bodies.len());
        let mut hot_loop_callees: HashSet<usize> = HashSet::default();
        for bi in 0..self.bodies.len() {
            all.push(self.plan_body_edits(bi, guard_poly, false, &mut hot_loop_callees));
        }
        if guard_poly && !hot_loop_callees.is_empty() {
            let mut ignored = HashSet::default();
            for bi in hot_loop_callees {
                all[bi] = self.plan_body_edits(bi, true, true, &mut ignored);
            }
        }
        all
    }
}

fn apply_body_edits(body: &mut Body, edits: BodyEdits) -> usize {
    let mut hits = 0;
    for edit in edits.mono {
        match edit.loc {
            CallLoc::Stmt(bid, si) => {
                match &mut body.blocks[bid as usize].stmts[si].kind {
                    StmtKind::Assign(_, RValue::Call { func, .. })
                    | StmtKind::Eval(RValue::Call { func, .. }) => {
                        if let Callee::Closure(op) = func {
                            *func = Callee::Lambda { func: edit.target, closure: op.clone() };
                            hits += 1;
                        }
                    }
                    _ => {}
                }
            }
            CallLoc::Term(bid) => {
                if let Term::Call { func, .. } = &mut body.blocks[bid as usize].term
                    && let Callee::Closure(op) = func
                {
                    *func = Callee::Lambda { func: edit.target, closure: op.clone() };
                    hits += 1;
                }
            }
        }
    }
    if edits.poly.is_empty() {
        return hits;
    }
    // Group per-block guards so `Term` runs before `Stmt`s in reverse statement
    // order (splitting at higher statement indices preserves lower indices).
    let mut term_guards: Vec<(BlockId, Vec<String>)> = Vec::new();
    let mut stmt_guards: Vec<(BlockId, usize, Vec<String>)> = Vec::new();
    for g in edits.poly {
        match g.loc {
            CallLoc::Term(bid) => term_guards.push((bid, g.targets)),
            CallLoc::Stmt(bid, si) => stmt_guards.push((bid, si, g.targets)),
        }
    }
    for (bid, list) in term_guards {
        let closure = match &body.blocks[bid as usize].term {
            Term::Call { func: Callee::Closure(c), .. } => c.clone(),
            _ => continue,
        };
        let original = std::mem::replace(&mut body.blocks[bid as usize].term, Term::Unreachable);
        let Term::Call { func, args, dest, ret, unwind } = original else { unreachable!() };
        let (directs, fallback) = branch_on_code(body, bid, closure.clone(), &list);
        for (direct, target) in directs.into_iter().zip(list) {
            body.blocks[direct as usize].term = Term::Call {
                func: Callee::Lambda { func: target, closure: closure.clone() },
                args: args.clone(),
                dest: dest.clone(),
                ret,
                unwind,
            };
        }
        body.blocks[fallback as usize].term = Term::Call { func, args, dest, ret, unwind };
        hits += 1;
    }
    stmt_guards.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    for (bid, index, list) in stmt_guards {
        let closure = match &body.blocks[bid as usize].stmts[index].kind {
            StmtKind::Assign(_, RValue::Call { func: Callee::Closure(c), .. })
            | StmtKind::Eval(RValue::Call { func: Callee::Closure(c), .. }) => c.clone(),
            _ => continue,
        };
        let join = body.new_block();
        body.blocks[join as usize].stmts = body.blocks[bid as usize].stmts.split_off(index + 1);
        body.blocks[join as usize].term =
            std::mem::replace(&mut body.blocks[bid as usize].term, Term::Unreachable);
        let original = body.blocks[bid as usize].stmts.pop().expect("call statement");
        let (directs, fallback) = branch_on_code(body, bid, closure.clone(), &list);
        for (direct, target) in directs.into_iter().zip(list) {
            let mut specialized = original.clone();
            match &mut specialized.kind {
                StmtKind::Assign(_, RValue::Call { func, .. })
                | StmtKind::Eval(RValue::Call { func, .. }) => {
                    *func = Callee::Lambda { func: target, closure: closure.clone() };
                }
                _ => unreachable!(),
            }
            body.blocks[direct as usize].stmts.push(specialized);
            body.blocks[direct as usize].term = Term::Goto(join);
        }
        body.blocks[fallback as usize].stmts.push(original);
        body.blocks[fallback as usize].term = Term::Goto(join);
        hits += 1;
    }
    hits
}

/// Whole-program Steensgaard monomorphic closure devirtualisation.
///
/// Rewrites every `Callee::Closure` call whose points-to equivalence class
/// holds strictly one ABI-compatible target (and never reads from `LOOSE`) to
/// an unconditional `Callee::Lambda`. Also devirtualises `Callee::Bound` sites
/// whose witness comes from a local `IfaceNew` or whose `(view, slot)` has a
/// single unique non-null entry across all witness tables. When `guard_poly` is
/// true, also guards call sites with 2..=`MAX_TARGETS` exact targets in
/// non-cold/non-helper blocks. Returns the number of devirtualised call sites
/// per body.
pub fn run_whole_program(
    bodies: &mut [Body],
    ctx: &DevirtCtx<'_>,
    guard_poly: bool,
) -> Vec<usize> {
    if bodies.is_empty() {
        return Vec::new();
    }
    let mut total_hits = devirt_bound_bodies(bodies, ctx.witnesses);
    for (h, t) in total_hits.iter_mut().zip(propagate_const_global_closure_trees(bodies, ctx)) {
        *h += t;
    }
    if !bodies.iter().any(has_closure_call) {
        return total_hits;
    }
    let edits = {
        let mut pt = PointsTo::new(bodies, ctx);
        pt.read();
        pt.settle();
        if guard_poly {
            pt.build_loose_by_abi();
        }
        pt.plan_edits(guard_poly)
    };
    for (hits, (body, body_edits)) in total_hits.iter_mut().zip(bodies.iter_mut().zip(edits)) {
        *hits += apply_body_edits(body, body_edits);
    }
    total_hits
}

// ---------------------------------------------------------------------------
// Known-IfaceNew & whole-program monomorphic Callee::Bound devirtualisation
// ---------------------------------------------------------------------------

struct BoundEntrySig {
    params: Vec<&'static str>,
    ret: &'static str,
}

struct BodyDefInfo {
    def_count: Vec<u32>,
    def_stmt: Vec<Option<(BlockId, usize)>>,
    preds: HashMap<BlockId, Vec<BlockId>>,
    in_loop: HashSet<BlockId>,
}

impl BodyDefInfo {
    fn compute(body: &Body) -> Self {
        let n = body.locals.len();
        let mut def_count = vec![0u32; n];
        let mut def_stmt = vec![None; n];
        for &p in &body.params {
            def_count[p as usize] = 1;
        }
        for (bi, blk) in body.blocks.iter().enumerate() {
            let bb = bi as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                if let Some(w) = crate::mir::statement_effects(&st.kind).1 {
                    def_count[w as usize] = def_count[w as usize].saturating_add(1);
                    if def_count[w as usize] == 1 {
                        def_stmt[w as usize] = Some((bb, si));
                    } else {
                        def_stmt[w as usize] = None;
                    }
                }
            }
            if let Some(w) = crate::mir::terminator_writes(&blk.term) {
                def_count[w as usize] = def_count[w as usize].saturating_add(2);
                def_stmt[w as usize] = None;
            }
        }
        Self {
            def_count,
            def_stmt,
            preds: body.predecessors(),
            in_loop: crate::mir::blocks_on_a_cycle(body),
        }
    }

    fn resolve_copy(&self, body: &Body, mut op: Operand) -> Operand {
        for _ in 0..16 {
            let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = op else { break };
            if self.def_count[l as usize] != 1 {
                break;
            }
            let Some((b, i)) = self.def_stmt[l as usize] else { break };
            match &body.blocks[b as usize].stmts[i].kind {
                StmtKind::Assign(Place::Local(_), RValue::Use(inner)) => op = inner.clone(),
                StmtKind::Assign(Place::Local(_), RValue::Load(Place::Local(src))) => {
                    op = Operand::Copy(Place::Local(*src));
                }
                _ => break,
            }
        }
        op
    }

    fn unmodified_between(
        &self,
        body: &Body,
        local: LocalId,
        start_bb: BlockId,
        start_si: usize,
        end_bb: BlockId,
        end_si: usize,
    ) -> bool {
        if self.def_count[local as usize] == 1 {
            match self.def_stmt[local as usize] {
                None => return true,
                Some((sbb, _)) if !self.in_loop.contains(&sbb) => return true,
                _ => {}
            }
        }
        if start_bb == end_bb {
            if start_si >= end_si {
                return false;
            }
            return !body.blocks[start_bb as usize].stmts[(start_si + 1)..end_si]
                .iter()
                .any(|st| crate::mir::statement_effects(&st.kind).1 == Some(local));
        }
        // Walk backwards along a unique `Goto` chain from `end_bb` to `start_bb`.
        let mut chain = vec![end_bb];
        let mut seen = HashSet::default();
        seen.insert(end_bb);
        let mut cur = end_bb;
        let mut reached = false;
        for _ in 0..32 {
            let Some(ps) = self.preds.get(&cur) else { break };
            if ps.len() != 1 {
                break;
            }
            let p = ps[0];
            if !seen.insert(p) {
                break;
            }
            if !matches!(body.blocks[p as usize].term, Term::Goto(next) if next == cur) {
                break;
            }
            chain.push(p);
            if p == start_bb {
                reached = true;
                break;
            }
            cur = p;
        }
        if !reached {
            return false;
        }
        chain.reverse();
        for (idx, &bb) in chain.iter().enumerate() {
            let blk = &body.blocks[bb as usize];
            let (lo, hi) = if idx == 0 {
                (start_si + 1, blk.stmts.len())
            } else if idx + 1 == chain.len() {
                (0, end_si)
            } else {
                (0, blk.stmts.len())
            };
            if blk.stmts[lo..hi]
                .iter()
                .any(|st| crate::mir::statement_effects(&st.kind).1 == Some(local))
            {
                return false;
            }
            if idx + 1 < chain.len() && crate::mir::terminator_writes(&blk.term) == Some(local) {
                return false;
            }
        }
        true
    }
}

fn has_bound_call(body: &Body) -> bool {
    body.blocks.iter().any(|b| {
        matches!(
            b.term,
            Term::Call { func: Callee::Bound { slot, .. }, .. }
                if slot != WitnessTable::ALWAYS_NULL_SLOT
        ) || b.stmts.iter().any(|st| {
            matches!(
                st.kind,
                StmtKind::Assign(
                    _,
                    RValue::Call { func: Callee::Bound { slot, .. }, .. }
                ) | StmtKind::Eval(RValue::Call { func: Callee::Bound { slot, .. }, .. })
                    if slot != WitnessTable::ALWAYS_NULL_SLOT
            )
        })
    })
}

fn witness_slot_entry(table: &WitnessTable, slot: u32) -> Option<&str> {
    let idx = slot as usize;
    if idx < table.entries.len() {
        table.entries[idx].as_deref()
    } else {
        table.properties.get(idx - table.entries.len()).and_then(Option::as_deref)
    }
}

fn build_bound_entry_sigs(bodies: &[Body]) -> HashMap<String, BoundEntrySig> {
    let mut out = HashMap::default();
    for body in bodies {
        if body.env_shape.is_some()
            || body.is_entry
            || body.is_worker
            || body.is_teardown
            || body.coroutine.is_some()
            || body.returns_bits
        {
            continue;
        }
        let params: Vec<&'static str> = body
            .params
            .iter()
            .map(|&p| {
                let d = &body.locals[p as usize];
                if d.boxed || d.cell || d.ty == Ty::Void {
                    "ptr"
                } else {
                    d.ty.ll_repr(body.repr_of(p))
                }
            })
            .collect();
        let ret = body.ret.0.ll_ret_repr(body.ret.1);
        let bare = body.name.trim_start_matches('@');
        out.insert(
            bare.to_string(),
            BoundEntrySig { params, ret },
        );
    }
    out
}

fn simple_operand_ll(body: &Body, op: &Operand) -> Option<&'static str> {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            let d = body.locals.get(*l as usize)?;
            Some(if d.boxed || d.cell { "ptr" } else { d.ty.ll_repr(d.repr) })
        }
        Operand::Const(c) => Some(match c {
            Const::Int(_) | Const::FrameSize(_) => "i64",
            Const::F64(_) => "double",
            Const::Bool(_) => "i1",
            Const::Str(_)
            | Const::Null
            | Const::Undef
            | Const::FnRef(_)
            | Const::Global(_)
            | Const::ElemOps(_)
            | Const::ValueOps(_)
            | Const::CloneOf(_)
            | Const::ShareOf(_)
            | Const::PublishOf(_)
            | Const::AnyOps(_)
            | Const::BigIntSlot(_)
            | Const::IntlSlot(_) => "ptr",
        }),
        _ => None,
    }
}

fn dest_ret_ll(body: &Body, dest: Option<&Place>) -> Option<&'static str> {
    match dest {
        None => Some("void"),
        Some(Place::Local(l)) => {
            let d = body.locals.get(*l as usize)?;
            (!d.boxed && !d.cell).then(|| d.ty.ll_ret_repr(d.repr))
        }
        Some(_) => None,
    }
}

enum BoundDataSource {
    Direct(Operand),
}

enum BoundArg {
    Keep(Operand),
    IntToF64(Operand),
}

struct BoundEdit {
    loc: CallLoc,
    entry: String,
    data: BoundDataSource,
    args: Vec<BoundArg>,
}

fn match_bound_args_and_ret(
    body: &Body,
    args: &[Operand],
    dest: Option<&Place>,
    sig: &BoundEntrySig,
) -> Option<Vec<BoundArg>> {
    if sig.params.len() != 1 + args.len() || sig.params[0] != "ptr" {
        return None;
    }
    if dest_ret_ll(body, dest) != Some(sig.ret) {
        return None;
    }
    let last = args.len().saturating_sub(1);
    let mut out = Vec::with_capacity(args.len());
    for (i, arg) in args.iter().enumerate() {
        let want = sig.params[i + 1];
        let got = simple_operand_ll(body, arg)?;
        if got == want {
            out.push(BoundArg::Keep(arg.clone()));
        } else if i < last && got == "i64" && want == "double" {
            match arg {
                Operand::Const(Const::Int(n)) => {
                    out.push(BoundArg::Keep(Operand::Const(Const::F64((*n as f64).to_bits()))));
                }
                _ => out.push(BoundArg::IntToF64(arg.clone())),
            }
        } else {
            return None;
        }
    }
    Some(out)
}

#[expect(clippy::too_many_arguments)]
fn plan_bound_call(
    body: &Body,
    defs: &BodyDefInfo,
    witnesses: &BTreeMap<String, WitnessTable>,
    entry_sigs: &HashMap<String, BoundEntrySig>,
    bb: BlockId,
    si: usize,
    witness: &Operand,
    slot: u32,
    args: &[Operand],
    dest: Option<&Place>,
    loc: CallLoc,
) -> Option<BoundEdit> {
    if slot == WitnessTable::ALWAYS_NULL_SLOT || args.is_empty() {
        return None;
    }
    // Path A: witness resolves via single-def copy chain to `RValue::IfaceNew`.
    // Path B (`LoadIfaceData`) is retired in Phase 2 since `TS_OBJ_IFACE` no
    // longer exists at runtime; `emit.rs` Tier 1 handles monomorphic `Callee::Bound`.
    let resolved = defs.resolve_copy(body, witness.clone());
    if let Operand::Copy(Place::Local(wl)) | Operand::Move(Place::Local(wl)) = &resolved
        && defs.def_count[*wl as usize] == 1
        && let Some((iface_bb, iface_si)) = defs.def_stmt[*wl as usize]
        && let StmtKind::Assign(Place::Local(_), RValue::IfaceNew { value, vtable, .. }) =
            &body.blocks[iface_bb as usize].stmts[iface_si].kind
        && let Some(table) = witnesses.get(vtable)
        && let Some(entry_name) = witness_slot_entry(table, slot)
        && let Some(sig) = entry_sigs.get(entry_name.trim_start_matches('@'))
        && simple_operand_ll(body, value) == Some("ptr")
    {
        let data_ok = match value {
            Operand::Copy(Place::Local(v)) | Operand::Move(Place::Local(v)) => {
                let vd = &body.locals[*v as usize];
                !vd.boxed
                    && !vd.cell
                    && defs.unmodified_between(body, *v, iface_bb, iface_si, bb, si)
            }
            Operand::Const(_) => true,
            _ => false,
        };
        if data_ok && let Some(mapped_args) = match_bound_args_and_ret(body, args, dest, sig) {
            let data_op = match value {
                Operand::Copy(Place::Local(v)) | Operand::Move(Place::Local(v)) => {
                    Operand::Copy(Place::Local(*v))
                }
                other => other.clone(),
            };
            return Some(BoundEdit {
                loc,
                entry: entry_name.to_string(),
                data: BoundDataSource::Direct(data_op),
                args: mapped_args,
            });
        }
    }
    None
}

fn apply_bound_edits(body: &mut Body, edits: Vec<BoundEdit>) -> usize {
    if edits.is_empty() {
        return 0;
    }
    let mut term_edits = Vec::new();
    let mut stmt_edits = Vec::new();
    for e in edits {
        match e.loc {
            CallLoc::Term(bid) => term_edits.push((bid, e)),
            CallLoc::Stmt(bid, si) => stmt_edits.push((bid, si, e)),
        }
    }
    let mut hits = 0;
    let build_call = |body: &mut Body, edit: BoundEdit, span: oxc_span::Span| -> (Vec<Stmt>, String, Vec<Operand>) {
        let mut prep = Vec::new();
        let BoundDataSource::Direct(data_op) = edit.data;
        let mut call_args = Vec::with_capacity(1 + edit.args.len());
        call_args.push(data_op);
        for arg in edit.args {
            match arg {
                BoundArg::Keep(op) => call_args.push(op),
                BoundArg::IntToF64(op) => {
                    let tmp = body.new_temp(Ty::Num, Repr::F64);
                    prep.push(Stmt::new(
                        StmtKind::Assign(
                            Place::Local(tmp),
                            RValue::Cast { op: CastOp::IntToF64, val: op },
                        ),
                        span,
                    ));
                    call_args.push(Operand::Copy(Place::Local(tmp)));
                }
            }
        }
        (prep, edit.entry, call_args)
    };
    for (bid, edit) in term_edits {
        let span = body.blocks[bid as usize].span;
        let (prep, entry, call_args) = build_call(body, edit, span);
        body.blocks[bid as usize].stmts.extend(prep);
        if let Term::Call { func, args, .. } = &mut body.blocks[bid as usize].term {
            *func = Callee::Static(entry);
            *args = call_args;
            hits += 1;
        }
    }
    stmt_edits.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| b.1.cmp(&a.1)));
    for (bid, si, edit) in stmt_edits {
        let span = body.blocks[bid as usize].stmts[si].span;
        let (prep, entry, call_args) = build_call(body, edit, span);
        match &mut body.blocks[bid as usize].stmts[si].kind {
            StmtKind::Assign(_, RValue::Call { func, args })
            | StmtKind::Eval(RValue::Call { func, args }) => {
                *func = Callee::Static(entry);
                *args = call_args;
                hits += 1;
            }
            _ => continue,
        }
        if !prep.is_empty() {
            body.blocks[bid as usize].stmts.splice(si..si, prep);
        }
    }
    hits
}

/// Devirtualise `Callee::Bound` calls whose witness comes from a local
/// `RValue::IfaceNew` or whose `(view, slot)` resolves to a single unique
/// witness entry across all tables for that view.
pub fn devirt_bound_bodies(
    bodies: &mut [Body],
    witnesses: &BTreeMap<String, WitnessTable>,
) -> Vec<usize> {
    if bodies.is_empty() || witnesses.is_empty() || !bodies.iter().any(has_bound_call) {
        return vec![0; bodies.len()];
    }
    let entry_sigs = build_bound_entry_sigs(bodies);
    let mut hits = vec![0; bodies.len()];
    for (bi, body) in bodies.iter_mut().enumerate() {
        if !has_bound_call(body) {
            continue;
        }
        let defs = BodyDefInfo::compute(body);
        let mut edits = Vec::new();
        for (block_idx, blk) in body.blocks.iter().enumerate() {
            let bb = block_idx as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                let call = match &st.kind {
                    StmtKind::Assign(
                        dest,
                        RValue::Call { func: Callee::Bound { witness, slot, .. }, args },
                    ) => Some((witness, *slot, args.as_slice(), Some(dest))),
                    StmtKind::Eval(RValue::Call { func: Callee::Bound { witness, slot, .. }, args }) => {
                        Some((witness, *slot, args.as_slice(), None))
                    }
                    _ => None,
                };
                if let Some((witness, slot, args, dest)) = call
                    && let Some(edit) = plan_bound_call(
                        body,
                        &defs,
                        witnesses,
                        &entry_sigs,
                        bb,
                        si,
                        witness,
                        slot,
                        args,
                        dest,
                        CallLoc::Stmt(bb, si),
                    )
                {
                    edits.push(edit);
                }
            }
            if let Term::Call { func: Callee::Bound { witness, slot, .. }, args, dest, .. } = &blk.term
                && let Some(edit) = plan_bound_call(
                    body,
                    &defs,
                    witnesses,
                    &entry_sigs,
                    bb,
                    blk.stmts.len(),
                    witness,
                    *slot,
                    args,
                    dest.as_ref(),
                    CallLoc::Term(bb),
                )
            {
                edits.push(edit);
            }
        }
        hits[bi] = apply_bound_edits(body, edits);
    }
    hits
}

// ---------------------------------------------------------------------------
// MIR-level adapter-over-adapter collapse (`ts.fnadapt.*`)
// ---------------------------------------------------------------------------

type AdapterLookupKey = (FnTy, FnTy, usize, usize, Option<Ty>, Option<Ty>);

fn canonical_adapter_fn_key(sig: &FnTy) -> FnTy {
    fn norm_ty(ty: &Ty) -> Ty {
        match ty {
            Ty::Any => Ty::Unknown,
            Ty::StrLit(_) | Ty::StrSet(_) => Ty::Str,
            Ty::NumSet(_) => Ty::Num,
            Ty::BoolLit(_) => Ty::Bool,
            Ty::Opt(inner, n) => norm_ty(inner).opt_with(*n),
            Ty::Array(elem) => Ty::Array(Arc::new(norm_ty(elem))),
            Ty::Dict(val) => Ty::Dict(Arc::new(norm_ty(val))),
            _ => ty.clone(),
        }
    }
    let mut out = sig.clone();
    out.properties = None;
    out.overloads = None;
    out.any = false;
    let fixed = out.params.len().saturating_sub(usize::from(out.rest));
    for (i, p) in out.params.iter_mut().enumerate() {
        if out.rest && i == fixed && matches!(p.peel_opt(), Ty::Any) {
            continue;
        }
        *p = norm_ty(p);
    }
    out.ret = norm_ty(&out.ret);
    out
}

fn adapter_lookup_key(src: &FnTy, dst: &FnTy) -> AdapterLookupKey {
    let s = canonical_adapter_fn_key(src);
    let d = canonical_adapter_fn_key(dst);
    (
        s.clone(),
        d.clone(),
        s.min_args,
        d.min_args,
        s.this_param.as_deref().cloned(),
        d.this_param.as_deref().cloned(),
    )
}

fn can_skip_middle_adapter_sig(orig: &FnTy, mid: &FnTy, dst: &FnTy) -> bool {
    if orig.construct || mid.construct || dst.construct {
        return false;
    }
    let mid_fixed = mid.params.len().saturating_sub(usize::from(mid.rest));
    let mid_params_erased = mid.params[..mid_fixed]
        .iter()
        .all(|p| matches!(p, Ty::Unknown | Ty::Any))
        && (!mid.rest
            || mid.params.last().is_some_and(|p| match p {
                Ty::Any | Ty::Unknown => true,
                Ty::Array(elem) => matches!(elem.as_ref(), Ty::Unknown | Ty::Any),
                _ => false,
            }));
    if !mid_params_erased {
        return false;
    }
    let mid_ret_void = matches!(mid.ret, Ty::Void | Ty::Never);
    let orig_ret_void = matches!(orig.ret, Ty::Void | Ty::Never);
    let dst_ret_void = matches!(dst.ret, Ty::Void | Ty::Never);
    if mid_ret_void && !dst_ret_void && !orig_ret_void {
        return false;
    }
    if !matches!(mid.ret, Ty::Unknown | Ty::Any) && mid.ret != orig.ret && mid.ret != dst.ret {
        return false;
    }
    if !mid.rest && (orig.rest || orig.params.len() > mid.params.len()) {
        return false;
    }
    if mid.min_args > orig.min_args {
        return false;
    }
    match &mid.this_param {
        None => {
            if orig.this_param.is_some() && dst.this_param.is_some() {
                return false;
            }
        }
        Some(mt) => {
            let mt_erased = matches!(mt.as_ref(), Ty::Unknown | Ty::Any);
            if !mt_erased
                && orig.this_param.as_deref() != Some(mt.as_ref())
                && dst.this_param.as_deref() != Some(mt.as_ref())
            {
                return false;
            }
        }
    }
    true
}

fn is_construct_adapter_body(body: &Body) -> bool {
    body.blocks.iter().any(|blk| {
        blk.stmts.iter().any(|st| {
            matches!(
                &st.kind,
                StmtKind::Assign(_, RValue::Call { func: Callee::Runtime("ts_map_new_proto"), .. })
                    | StmtKind::Eval(RValue::Call { func: Callee::Runtime("ts_map_new_proto"), .. })
            )
        }) || matches!(
            &blk.term,
            Term::Call { func: Callee::Runtime("ts_map_new_proto"), .. }
        )
    })
}

/// Collapse nested `ts.fnadapt.*` closures exposed by MIR inlining/devirt.
///
/// When `c2 = Adapter(f2, [c1])` wraps `c1 = Adapter(f1, [orig])` and the
/// middle signature obeys the soundness invariants (no construct, erased mid
/// params/ret, no void/arg truncation, no `min_args` increase, no narrowing
/// `this_param`), either eliminates both adapters directly (`fn_abi_same`) or
/// rewrites `c2` to reuse an existing direct adapter `f3(orig_sig -> dst_sig)`.
pub fn collapse_mir_adapters(
    bodies: &mut [Body],
    envs: &[Vec<EnvSlot>],
    target: crate::target::Target,
) -> usize {
    struct AdapterInfo {
        src_sig: FnTy,
        env_shape: u32,
        param_count: usize,
        ret_ll: &'static str,
        is_construct: bool,
    }
    let mut adapters: HashMap<String, AdapterInfo> = HashMap::default();
    for body in bodies.iter() {
        let bare = body.name.trim_start_matches('@');
        if !bare.starts_with("ts.fnadapt.") {
            continue;
        }
        let Some(es) = body.env_shape else { continue };
        let Some(slots) = envs.get(es as usize) else { continue };
        if slots.len() != 1 || slots[0].cell {
            continue;
        }
        let Ty::Fn(src_sig) = &slots[0].ty else { continue };
        if body.argc.is_none() {
            continue;
        }
        let ret_ll = if body.ret.0.is_num() { "double" } else { body.ret.0.ll_ret_repr(body.ret.1) };
        adapters.insert(
            bare.to_string(),
            AdapterInfo {
                src_sig: (**src_sig).clone(),
                env_shape: es,
                param_count: body.params.len(),
                ret_ll,
                is_construct: is_construct_adapter_body(body),
            },
        );
    }
    if adapters.is_empty() {
        return 0;
    }

    // Infer `Ty::Fn` signatures of module globals from loads into typed locals
    // so adapters assigned directly to `Place::Global` (e.g. `@g.getUnsafe =
    // closure ts.fnadapt.XXX[...]`) can also collapse.
    let mut global_fn_sigs: HashMap<String, Option<FnTy>> = HashMap::default();
    for body in bodies.iter() {
        for blk in &body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(Place::Local(l), RValue::Load(Place::Global(g))) = &st.kind
                    && let Ty::Fn(sig) = body.locals[*l as usize].ty.inner()
                {
                    match global_fn_sigs.get_mut(g) {
                        None => {
                            global_fn_sigs.insert(g.clone(), Some((**sig).clone()));
                        }
                        Some(slot) if slot.as_ref().is_some_and(|prev| prev != sig.as_ref()) => {
                            *slot = None;
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    // Collect existing direct `(orig_sig -> dst_sig)` adapters so double
    // adapters whose endpoints still differ in ABI can collapse to one hop.
    let mut existing: HashMap<AdapterLookupKey, (String, u32)> = HashMap::default();
    for body in bodies.iter() {
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(
                    dest,
                    RValue::Closure { func, env, env_shape, kind: ClosureKind::Adapter, .. },
                ) = &st.kind
                else {
                    continue;
                };
                if env.len() != 1 {
                    continue;
                }
                let bare = func.trim_start_matches('@');
                let Some(info) = adapters.get(bare) else { continue };
                if info.is_construct || info.env_shape != *env_shape {
                    continue;
                }
                let dst_sig: &FnTy = match dest {
                    Place::Local(dst_l) => match body.locals[*dst_l as usize].ty.inner() {
                        Ty::Fn(s) => s,
                        _ => continue,
                    },
                    Place::Global(g) => match global_fn_sigs.get(g).and_then(Option::as_ref) {
                        Some(s) => s,
                        None => continue,
                    },
                    _ => continue,
                };
                if dst_sig.construct {
                    continue;
                }
                let expected_params =
                    1 + usize::from(dst_sig.this_param.is_some()) + dst_sig.params.len() + 1;
                let dst_ret_ll = if dst_sig.ret.is_num() { "double" } else { dst_sig.ret.ll_ret() };
                if info.param_count != expected_params || info.ret_ll != dst_ret_ll {
                    continue;
                }
                let key = adapter_lookup_key(&info.src_sig, dst_sig);
                existing.entry(key).or_insert_with(|| (func.clone(), *env_shape));
            }
        }
    }

    let mut total_hits = 0usize;
    for body in bodies.iter_mut() {
        for _ in 0..4 {
            let defs = BodyDefInfo::compute(body);
            let mut rewrites: Vec<(BlockId, usize, RValue)> = Vec::new();
            for (bi, blk) in body.blocks.iter().enumerate() {
                let b2 = bi as BlockId;
                for (s2, st) in blk.stmts.iter().enumerate() {
                    let StmtKind::Assign(
                        dest2,
                        RValue::Closure {
                            func: f2,
                            env: env2,
                            kind: ClosureKind::Adapter,
                            function_kind,
                            ..
                        },
                    ) = &st.kind
                    else {
                        continue;
                    };
                    if env2.len() != 1 {
                        continue;
                    }
                    let (dst_sig, dest_repr_ll): (&FnTy, Option<(Repr, &'static str)>) = match dest2 {
                        Place::Local(l2) => {
                            let d2 = &body.locals[*l2 as usize];
                            if d2.boxed || d2.cell {
                                continue;
                            }
                            let Ty::Fn(s) = d2.ty.inner() else { continue };
                            (s, Some((d2.repr, d2.ty.ll_repr(d2.repr))))
                        }
                        Place::Global(g) => {
                            let Some(Some(s)) = global_fn_sigs.get(g) else { continue };
                            (s, None)
                        }
                        _ => continue,
                    };
                    let bare_f2 = f2.trim_start_matches('@');
                    let Some(info2) = adapters.get(bare_f2) else { continue };
                    if info2.is_construct {
                        continue;
                    }
                    let c1_resolved = defs.resolve_copy(body, env2[0].clone());
                    let (Operand::Copy(Place::Local(c1)) | Operand::Move(Place::Local(c1))) =
                        c1_resolved
                    else {
                        continue;
                    };
                    if defs.def_count[c1 as usize] != 1 {
                        continue;
                    }
                    let Some((b1, s1)) = defs.def_stmt[c1 as usize] else { continue };
                    let StmtKind::Assign(
                        Place::Local(_),
                        RValue::Closure { func: f1, env: env1, kind: ClosureKind::Adapter, .. },
                    ) = &body.blocks[b1 as usize].stmts[s1].kind
                    else {
                        continue;
                    };
                    if env1.len() != 1 {
                        continue;
                    }
                    let bare_f1 = f1.trim_start_matches('@');
                    let Some(info1) = adapters.get(bare_f1) else { continue };
                    if info1.is_construct {
                        continue;
                    }
                    let (Operand::Copy(Place::Local(l0)) | Operand::Move(Place::Local(l0))) =
                        &env1[0]
                    else {
                        continue;
                    };
                    let d0 = &body.locals[*l0 as usize];
                    if d0.boxed || d0.cell || !matches!(d0.ty.inner(), Ty::Fn(_)) {
                        continue;
                    }
                    if !defs.unmodified_between(body, *l0, b1, s1, b2, s2) {
                        continue;
                    }
                    if !can_skip_middle_adapter_sig(&info1.src_sig, &info2.src_sig, dst_sig) {
                        continue;
                    }
                    if let Ty::Fn(c1_sig) = body.locals[c1 as usize].ty.inner()
                        && !can_skip_middle_adapter_sig(&info1.src_sig, c1_sig, dst_sig)
                    {
                        continue;
                    }
                    let direct_repr_ok = match dest_repr_ll {
                        Some((r2, ll2)) => d0.repr == r2 && d0.ty.ll_repr(d0.repr) == ll2,
                        None => d0.ty.ll_repr(d0.repr) == "ptr",
                    };
                    if crate::ty::fn_abi_same(&info1.src_sig, dst_sig, target) && direct_repr_ok {
                        rewrites.push((b2, s2, RValue::Use(Operand::Copy(Place::Local(*l0)))));
                    } else if let Some((f3, f3_es)) =
                        existing.get(&adapter_lookup_key(&info1.src_sig, dst_sig))
                        && f3.trim_start_matches('@') != bare_f2
                        && d0.ty.ll_repr(d0.repr) == "ptr"
                    {
                        rewrites.push((
                            b2,
                            s2,
                            RValue::Closure {
                                func: f3.clone(),
                                env: vec![Operand::Copy(Place::Local(*l0))],
                                env_shape: *f3_es,
                                kind: ClosureKind::Adapter,
                                function_kind: *function_kind,
                            },
                        ));
                    }
                }
            }
            if rewrites.is_empty() {
                break;
            }
            total_hits += rewrites.len();
            for (bb, si, new_rv) in rewrites {
                if let StmtKind::Assign(_, rv) = &mut body.blocks[bb as usize].stmts[si].kind {
                    *rv = new_rv;
                }
            }
        }
    }
    total_hits
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ty::FunctionKind;
    use oxc_span::Span;

    fn num_fn_ty() -> Ty {
        Ty::Fn(Arc::new(FnTy {
            params: vec![Ty::Num],
            ret: Ty::Num,
            min_args: 1,
            rest: false,
            overloads: None,
            any: false,
            construct: false,
            callable_constructor: false,
            abstract_construct: false,
            properties: None,
            this_param: None,
        }))
    }

    fn make_lambda(name: &str, env_shape: u32) -> Body {
        let mut b = Body::new(name.into(), (Ty::Num, Repr::F64));
        b.env_shape = Some(env_shape);
        let env = b.new_local(Ty::Undef, Repr::F64, None);
        let x = b.new_local(Ty::Num, Repr::F64, None);
        b.params.extend([env, x]);
        b.new_block();
        b.blocks[0].term = Term::Return(Some(Operand::Copy(Place::Local(x))));
        b
    }

    fn make_hof(name: &str, fn_ty: Ty) -> Body {
        let mut b = Body::new(name.into(), (Ty::Num, Repr::F64));
        let cb = b.new_local(fn_ty, Repr::F64, None);
        let x = b.new_local(Ty::Num, Repr::F64, None);
        let res = b.new_local(Ty::Num, Repr::F64, None);
        b.params.extend([cb, x]);
        let entry = b.new_block();
        let ret_bb = b.new_block();
        b.blocks[entry as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(cb))),
            args: vec![Operand::Copy(Place::Local(x)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(res)),
            ret: ret_bb,
            unwind: None,
        };
        b.blocks[ret_bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(res))));
        b
    }

    #[test]
    fn monomorphic_callback_across_function_boundary_devirtualises() {
        let fty = num_fn_ty();
        let lam = make_lambda("lam1", 0);
        let hof = make_hof("hof", fty.clone());
        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let clo = main.new_local(fty, Repr::F64, None);
        let out = main.new_local(Ty::Num, Repr::F64, None);
        let b0 = main.new_block();
        let b1 = main.new_block();
        main.blocks[b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(clo),
                RValue::Closure {
                    func: "lam1".into(),
                    env: Vec::new(),
                    env_shape: 0,
                    kind: ClosureKind::Static,
                    function_kind: FunctionKind::Arrow,
                },
            ),
            Span::default(),
        ));
        main.blocks[b0 as usize].term = Term::Call {
            func: Callee::Static("hof".into()),
            args: vec![Operand::Copy(Place::Local(clo)), Operand::Const(Const::F64(3.0f64.to_bits()))],
            dest: Some(Place::Local(out)),
            ret: b1,
            unwind: None,
        };
        main.blocks[b1 as usize].term = Term::Return(None);

        let mut bodies = vec![main, hof, lam];
        let analysis = Analysis::default();
        let witnesses = BTreeMap::new();
        let envs = vec![Vec::new()];
        let fn_thunks = BTreeSet::new();
        let global_types = HashMap::default();
        let ctx = DevirtCtx {
            analysis: &analysis,
            witnesses: &witnesses,
            envs: &envs,
            fn_thunks: &fn_thunks,
            global_types: &global_types,
        };
        let hits = run_whole_program(&mut bodies, &ctx, false);
        assert_eq!(hits[1], 1);
        assert!(matches!(
            &bodies[1].blocks[0].term,
            Term::Call { func: Callee::Lambda { func, .. }, .. } if func == "lam1"
        ));
    }

    #[test]
    fn polymorphic_callback_stays_indirect_without_guard_poly() {
        let fty = num_fn_ty();
        let lam1 = make_lambda("lam1", 0);
        let lam2 = make_lambda("lam2", 0);
        let hof = make_hof("hof", fty.clone());
        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let c1 = main.new_local(fty.clone(), Repr::F64, None);
        let c2 = main.new_local(fty, Repr::F64, None);
        let out = main.new_local(Ty::Num, Repr::F64, None);
        let b0 = main.new_block();
        let b1 = main.new_block();
        let b2 = main.new_block();
        main.blocks[b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(c1),
                RValue::Closure {
                    func: "lam1".into(),
                    env: Vec::new(),
                    env_shape: 0,
                    kind: ClosureKind::Static,
                    function_kind: FunctionKind::Arrow,
                },
            ),
            Span::default(),
        ));
        main.blocks[b0 as usize].term = Term::Call {
            func: Callee::Static("hof".into()),
            args: vec![Operand::Copy(Place::Local(c1)), Operand::Const(Const::F64(1.0f64.to_bits()))],
            dest: Some(Place::Local(out)),
            ret: b1,
            unwind: None,
        };
        main.blocks[b1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(c2),
                RValue::Closure {
                    func: "lam2".into(),
                    env: Vec::new(),
                    env_shape: 0,
                    kind: ClosureKind::Static,
                    function_kind: FunctionKind::Arrow,
                },
            ),
            Span::default(),
        ));
        main.blocks[b1 as usize].term = Term::Call {
            func: Callee::Static("hof".into()),
            args: vec![Operand::Copy(Place::Local(c2)), Operand::Const(Const::F64(2.0f64.to_bits()))],
            dest: Some(Place::Local(out)),
            ret: b2,
            unwind: None,
        };
        main.blocks[b2 as usize].term = Term::Return(None);

        let mut bodies = vec![main, hof, lam1, lam2];
        let analysis = Analysis::default();
        let witnesses = BTreeMap::new();
        let envs = vec![Vec::new()];
        let fn_thunks = BTreeSet::new();
        let global_types = HashMap::default();
        let ctx = DevirtCtx {
            analysis: &analysis,
            witnesses: &witnesses,
            envs: &envs,
            fn_thunks: &fn_thunks,
            global_types: &global_types,
        };
        let hits = run_whole_program(&mut bodies, &ctx, false);
        assert_eq!(hits[1], 0);
        assert!(matches!(&bodies[1].blocks[0].term, Term::Call { func: Callee::Closure(_), .. }));

        let poly_hits = run_whole_program(&mut bodies, &ctx, true);
        assert_eq!(poly_hits[1], 1);
    }

    #[test]
    fn env_slots_stay_distinct_per_slot_index() {
        let fty = num_fn_ty();
        let lam1 = make_lambda("lam1", 0);
        let lam2 = make_lambda("lam2", 0);

        // Wrapper lambda capturing both lam1 (slot 0) and lam2 (slot 1) in env_shape 1.
        let mut wrap = Body::new("wrap".into(), (Ty::Num, Repr::F64));
        wrap.env_shape = Some(1);
        let env = wrap.new_local(Ty::Undef, Repr::F64, None);
        let x = wrap.new_local(Ty::Num, Repr::F64, None);
        let f0 = wrap.new_local(fty.clone(), Repr::F64, None);
        let f1 = wrap.new_local(fty.clone(), Repr::F64, None);
        let r0 = wrap.new_local(Ty::Num, Repr::F64, None);
        let r1 = wrap.new_local(Ty::Num, Repr::F64, None);
        wrap.params.extend([env, x]);
        let b0 = wrap.new_block();
        let b1 = wrap.new_block();
        let b2 = wrap.new_block();
        wrap.blocks[b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(f0),
                RValue::Load(Place::Field { base: env, index: 0, owner: FieldOwner::Env(1) }),
            ),
            Span::default(),
        ));
        wrap.blocks[b0 as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(f0))),
            args: vec![Operand::Copy(Place::Local(x)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(r0)),
            ret: b1,
            unwind: None,
        };
        wrap.blocks[b1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(f1),
                RValue::Load(Place::Field { base: env, index: 1, owner: FieldOwner::Env(1) }),
            ),
            Span::default(),
        ));
        wrap.blocks[b1 as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(f1))),
            args: vec![Operand::Copy(Place::Local(r0)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(r1)),
            ret: b2,
            unwind: None,
        };
        wrap.blocks[b2 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(r1))));

        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let c1 = main.new_local(fty.clone(), Repr::F64, None);
        let c2 = main.new_local(fty.clone(), Repr::F64, None);
        let cw = main.new_local(fty.clone(), Repr::F64, None);
        let b0 = main.new_block();
        main.blocks[b0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(c1),
                    RValue::Closure {
                        func: "lam1".into(),
                        env: Vec::new(),
                        env_shape: 0,
                        kind: ClosureKind::Static,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(c2),
                    RValue::Closure {
                        func: "lam2".into(),
                        env: Vec::new(),
                        env_shape: 0,
                        kind: ClosureKind::Static,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cw),
                    RValue::Closure {
                        func: "wrap".into(),
                        env: vec![Operand::Copy(Place::Local(c1)), Operand::Copy(Place::Local(c2))],
                        env_shape: 1,
                        kind: ClosureKind::Fresh,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
        ]);
        main.blocks[b0 as usize].term = Term::Return(None);

        let mut bodies = vec![main, wrap, lam1, lam2];
        let analysis = Analysis::default();
        let witnesses = BTreeMap::new();
        let envs = vec![
            Vec::new(),
            vec![
                EnvSlot { ll: "ptr", ty: fty.clone(), cell: false },
                EnvSlot { ll: "ptr", ty: fty, cell: false },
            ],
        ];
        let fn_thunks = BTreeSet::new();
        let global_types = HashMap::default();
        let ctx = DevirtCtx {
            analysis: &analysis,
            witnesses: &witnesses,
            envs: &envs,
            fn_thunks: &fn_thunks,
            global_types: &global_types,
        };
        let hits = run_whole_program(&mut bodies, &ctx, false);
        assert_eq!(hits[1], 2);
        assert!(matches!(
            &bodies[1].blocks[0].term,
            Term::Call { func: Callee::Lambda { func, .. }, .. } if func == "lam1"
        ));
        assert!(matches!(
            &bodies[1].blocks[1].term,
            Term::Call { func: Callee::Lambda { func, .. }, .. } if func == "lam2"
        ));
    }

    #[test]
    fn loose_source_blocks_devirtualisation() {
        let fty = num_fn_ty();
        let lam = make_lambda("lam1", 0);
        let hof = make_hof("hof", fty.clone());
        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let clo = main.new_local(fty, Repr::F64, None);
        let unk = main.new_local(Ty::Unknown, Repr::F64, None);
        let out = main.new_local(Ty::Num, Repr::F64, None);
        let b0 = main.new_block();
        let b1 = main.new_block();
        main.blocks[b0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(clo),
                    RValue::Closure {
                        func: "lam1".into(),
                        env: Vec::new(),
                        env_shape: 0,
                        kind: ClosureKind::Static,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(clo), RValue::Use(Operand::Copy(Place::Local(unk)))),
                Span::default(),
            ),
        ]);
        main.blocks[b0 as usize].term = Term::Call {
            func: Callee::Static("hof".into()),
            args: vec![Operand::Copy(Place::Local(clo)), Operand::Const(Const::F64(3.0f64.to_bits()))],
            dest: Some(Place::Local(out)),
            ret: b1,
            unwind: None,
        };
        main.blocks[b1 as usize].term = Term::Return(None);

        let mut bodies = vec![main, hof, lam];
        let analysis = Analysis::default();
        let witnesses = BTreeMap::new();
        let envs = vec![Vec::new()];
        let fn_thunks = BTreeSet::new();
        let global_types = HashMap::default();
        let ctx = DevirtCtx {
            analysis: &analysis,
            witnesses: &witnesses,
            envs: &envs,
            fn_thunks: &fn_thunks,
            global_types: &global_types,
        };
        let hits = run_whole_program(&mut bodies, &ctx, true);
        assert_eq!(hits[1], 0);
    }

    #[test]
    fn loose_call_guarded_only_inside_loop() {
        let fty = num_fn_ty();
        let lam = make_lambda("lam1", 0);
        let hof_cold = make_hof("hof_cold", fty.clone());

        // Loop HOF: b0 -> b1 (head) -> b2 (body calling cb) -> b1, exit b3.
        let mut hof_loop = Body::new("hof_loop".into(), (Ty::Num, Repr::F64));
        let cb = hof_loop.new_local(fty.clone(), Repr::F64, None);
        let x = hof_loop.new_local(Ty::Num, Repr::F64, None);
        let cond = hof_loop.new_local(Ty::Bool, Repr::Int, None);
        let res = hof_loop.new_local(Ty::Num, Repr::F64, None);
        hof_loop.params.extend([cb, x, cond]);
        let b0 = hof_loop.new_block();
        let b1 = hof_loop.new_block();
        let b2 = hof_loop.new_block();
        let b3 = hof_loop.new_block();
        hof_loop.blocks[b0 as usize].term = Term::Goto(b1);
        hof_loop.blocks[b1 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(cond)), then: b2, else_: b3 };
        hof_loop.blocks[b2 as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(cb))),
            args: vec![Operand::Copy(Place::Local(x)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(res)),
            ret: b1,
            unwind: None,
        };
        hof_loop.blocks[b3 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(res))));

        // Entry constructs `lam1`, erases it through `Ty::Unknown`, and hands
        // the poisoned closure to both `hof_cold` and `hof_loop`.
        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let clo = main.new_local(fty.clone(), Repr::F64, None);
        let unk = main.new_local(Ty::Unknown, Repr::F64, None);
        let poisoned = main.new_local(fty, Repr::F64, None);
        let out = main.new_local(Ty::Num, Repr::F64, None);
        let m0 = main.new_block();
        let m1 = main.new_block();
        let m2 = main.new_block();
        main.blocks[m0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(clo),
                    RValue::Closure {
                        func: "lam1".into(),
                        env: Vec::new(),
                        env_shape: 0,
                        kind: ClosureKind::Static,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(unk), RValue::Use(Operand::Copy(Place::Local(clo)))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(poisoned),
                    RValue::Use(Operand::Copy(Place::Local(unk))),
                ),
                Span::default(),
            ),
        ]);
        main.blocks[m0 as usize].term = Term::Call {
            func: Callee::Static("hof_cold".into()),
            args: vec![
                Operand::Copy(Place::Local(poisoned)),
                Operand::Const(Const::F64(1.0f64.to_bits())),
            ],
            dest: Some(Place::Local(out)),
            ret: m1,
            unwind: None,
        };
        main.blocks[m1 as usize].term = Term::Call {
            func: Callee::Static("hof_loop".into()),
            args: vec![
                Operand::Copy(Place::Local(poisoned)),
                Operand::Const(Const::F64(2.0f64.to_bits())),
                Operand::Const(Const::Bool(true)),
            ],
            dest: Some(Place::Local(out)),
            ret: m2,
            unwind: None,
        };
        main.blocks[m2 as usize].term = Term::Return(None);

        let mut bodies = vec![main, hof_cold, hof_loop, lam];
        let analysis = Analysis::default();
        let witnesses = BTreeMap::new();
        let envs = vec![Vec::new()];
        let fn_thunks = BTreeSet::new();
        let global_types = HashMap::default();
        let ctx = DevirtCtx {
            analysis: &analysis,
            witnesses: &witnesses,
            envs: &envs,
            fn_thunks: &fn_thunks,
            global_types: &global_types,
        };

        // Without `guard_poly`, neither site is devirtualised.
        let mono_hits = run_whole_program(&mut bodies, &ctx, false);
        assert_eq!(mono_hits[1], 0);
        assert_eq!(mono_hits[2], 0);

        // With `guard_poly`, only the loop call gets a `branch_on_code` guard with fallback.
        let poly_hits = run_whole_program(&mut bodies, &ctx, true);
        assert_eq!(poly_hits[1], 0);
        assert_eq!(poly_hits[2], 1);
        assert!(matches!(
            &bodies[1].blocks[0].term,
            Term::Call { func: Callee::Closure(_), .. }
        ));
        let has_direct_lam = bodies[2].blocks.iter().any(|blk| {
            matches!(
                &blk.term,
                Term::Call { func: Callee::Lambda { func, .. }, .. } if func == "lam1"
            )
        });
        let has_indirect_fallback = bodies[2].blocks.iter().any(|blk| {
            blk.unlikely && matches!(&blk.term, Term::Call { func: Callee::Closure(_), .. })
        });
        assert!(has_direct_lam);
        assert!(has_indirect_fallback);
    }

    #[test]
    fn single_write_global_aliases_resolve_adapter_and_fresh_closures() {
        let fty = num_fn_ty();
        let lam_target = make_lambda("lam_get_unsafe", 0);
        let lam_other = make_lambda("lam_other", 0);

        // Module init writes `@g.getUnsafe = Adapter(lam_get_unsafe)` and
        // aliases `@g.get = @g.getUnsafe`, plus a multi-write `@g.mut` that
        // must NOT resolve.
        let mut init = Body::new("ts.init.file.1".into(), (Ty::Void, Repr::Int));
        init.is_module_init = true;
        let tmp_clo = init.new_local(fty.clone(), Repr::F64, None);
        let tmp_load = init.new_local(fty.clone(), Repr::F64, None);
        let tmp_other = init.new_local(fty.clone(), Repr::F64, None);
        init.new_block();
        init.blocks[0].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(tmp_clo),
                    RValue::Closure {
                        func: "lam_get_unsafe".into(),
                        env: Vec::new(),
                        env_shape: 0,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.getUnsafe".into()),
                    RValue::Use(Operand::Copy(Place::Local(tmp_clo))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(tmp_load),
                    RValue::Load(Place::Global("@g.getUnsafe".into())),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.get".into()),
                    RValue::Use(Operand::Copy(Place::Local(tmp_load))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.get2".into()),
                    RValue::Use(Operand::Copy(Place::Global("@g.get".into()))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(tmp_other),
                    RValue::Closure {
                        func: "lam_other".into(),
                        env: Vec::new(),
                        env_shape: 0,
                        kind: ClosureKind::Fresh,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.mut".into()),
                    RValue::Use(Operand::Copy(Place::Local(tmp_clo))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.mut".into()),
                    RValue::Use(Operand::Copy(Place::Local(tmp_other))),
                ),
                Span::default(),
            ),
        ]);
        init.blocks[0].term = Term::Return(None);

        // Caller calls `@g.get2` directly (should devirtualize even though
        // another local mixes `@g.getUnsafe` with `lam_other`) and `@g.mut`
        // (must stay indirect).
        let mut caller = Body::new("caller".into(), (Ty::Num, Repr::F64));
        let x = caller.new_local(Ty::Num, Repr::F64, None);
        let f_get = caller.new_local(fty.clone(), Repr::F64, None);
        let f_mix = caller.new_local(fty.clone(), Repr::F64, None);
        let f_mut = caller.new_local(fty.clone(), Repr::F64, None);
        let r1 = caller.new_local(Ty::Num, Repr::F64, None);
        let r2 = caller.new_local(Ty::Num, Repr::F64, None);
        caller.params.push(x);
        let b0 = caller.new_block();
        let b1 = caller.new_block();
        let b2 = caller.new_block();
        caller.blocks[b0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(f_get),
                    RValue::Load(Place::Global("@g.get2".into())),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(f_mix),
                    RValue::Load(Place::Global("@g.getUnsafe".into())),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(f_mix),
                    RValue::Closure {
                        func: "lam_other".into(),
                        env: Vec::new(),
                        env_shape: 0,
                        kind: ClosureKind::Fresh,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[b0 as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(f_get))),
            args: vec![Operand::Copy(Place::Local(x)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(r1)),
            ret: b1,
            unwind: None,
        };
        caller.blocks[b1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(f_mut), RValue::Load(Place::Global("@g.mut".into()))),
            Span::default(),
        ));
        caller.blocks[b1 as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(f_mut))),
            args: vec![Operand::Copy(Place::Local(r1)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(r2)),
            ret: b2,
            unwind: None,
        };
        caller.blocks[b2 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(r2))));

        let mut bodies = vec![init, caller, lam_target, lam_other];
        let analysis = Analysis::default();
        let witnesses = BTreeMap::new();
        let envs = vec![Vec::new()];
        let fn_thunks = BTreeSet::new();
        let mut global_types = HashMap::default();
        // Deliberately mark `@g.get` as `Ty::Unknown` to verify single-write
        // alias propagation is not poisoned by loose global typing.
        global_types.insert("@g.getUnsafe".into(), fty.clone());
        global_types.insert("@g.get".into(), Ty::Unknown);
        global_types.insert("@g.get2".into(), fty.clone());
        global_types.insert("@g.mut".into(), fty);
        let ctx = DevirtCtx {
            analysis: &analysis,
            witnesses: &witnesses,
            envs: &envs,
            fn_thunks: &fn_thunks,
            global_types: &global_types,
        };

        let hits = run_whole_program(&mut bodies, &ctx, false);
        assert_eq!(hits[1], 1);
        assert!(matches!(
            &bodies[1].blocks[0].term,
            Term::Call { func: Callee::Lambda { func, .. }, .. } if func == "lam_get_unsafe"
        ));
        assert!(matches!(
            &bodies[1].blocks[1].term,
            Term::Call { func: Callee::Closure(_), .. }
        ));
    }

    #[test]
    fn const_global_fns_resolves_factory_with_entry_undef_and_passthrough_bind() {
        let fty = num_fn_ty();
        let lam_zero = make_lambda("ts.fnadapt.261.spec.1", 0);

        // Factory `dual.spec.0` uses a `bb0: out = undef` entry initialiser before
        // returning `Adapter(ts.fnadapt.261.spec.1)`.
        let mut factory = Body::new("ts.dual.spec.0".into(), (fty.clone(), Repr::F64));
        let f_out = factory.new_local(fty.clone(), Repr::F64, None);
        let fb0 = factory.new_block();
        let fb1 = factory.new_block();
        factory.blocks[fb0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(f_out), RValue::Use(Operand::Const(Const::Undef))),
            Span::default(),
        ));
        factory.blocks[fb0 as usize].term = Term::Goto(fb1);
        factory.blocks[fb1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(f_out),
                RValue::Closure {
                    func: "ts.fnadapt.261.spec.1".into(),
                    env: Vec::new(),
                    env_shape: 0,
                    kind: ClosureKind::Adapter,
                    function_kind: FunctionKind::Ordinary,
                },
            ),
            Span::default(),
        ));
        factory.blocks[fb1 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(f_out))));

        // Pass-through `ts.bind.1.0.1` thunk with 1 env slot (no `this`, partial = 0).
        let mut bind_body = Body::new("ts.bind.1.0.1".into(), (Ty::Num, Repr::F64));
        bind_body.env_shape = Some(1);
        let b_env = bind_body.new_local(Ty::Unknown, Repr::Int, Some("env".into()));
        let b_x = bind_body.new_local(Ty::Num, Repr::F64, Some("x".into()));
        let b_argc = bind_body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
        bind_body.params = vec![b_env, b_x, b_argc];
        bind_body.argc = Some(b_argc);
        let b_callee = bind_body.new_temp(fty.clone(), Repr::F64);
        let b_passed = bind_body.new_temp(Ty::Num, Repr::Int);
        let b_res = bind_body.new_temp(Ty::Num, Repr::F64);
        bind_body.new_block();
        bind_body.blocks[0].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(b_callee),
                    RValue::Load(Place::Field {
                        base: b_env,
                        index: 0,
                        owner: FieldOwner::Env(1),
                    }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(b_passed),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(b_argc)),
                        Operand::Const(Const::Int(0)),
                    ),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(b_res),
                    RValue::Call {
                        func: Callee::Closure(Operand::Copy(Place::Local(b_callee))),
                        args: vec![
                            Operand::Copy(Place::Local(b_x)),
                            Operand::Copy(Place::Local(b_passed)),
                        ],
                    },
                ),
                Span::default(),
            ),
        ]);
        bind_body.blocks[0].term = Term::Return(Some(Operand::Copy(Place::Local(b_res))));

        // Module init with `bb0: tmp = undef` -> `Term::Call(ts.dual.spec.0)` ->
        // `@g.getUnsafe` -> `@g.get` -> `@g.bound = ts.bind.1.0.1 [@g.get]`.
        let mut init = Body::new("ts.init.file.1".into(), (Ty::Void, Repr::Int));
        init.is_module_init = true;
        let tmp_res = init.new_local(fty.clone(), Repr::F64, None);
        let tmp_g = init.new_local(fty.clone(), Repr::F64, None);
        let tmp_bind = init.new_local(fty.clone(), Repr::F64, None);
        let ib0 = init.new_block();
        let ib1 = init.new_block();
        let ib2 = init.new_block();
        init.blocks[ib0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(tmp_res), RValue::Use(Operand::Const(Const::Undef))),
            Span::default(),
        ));
        init.blocks[ib0 as usize].term = Term::Goto(ib1);
        init.blocks[ib1 as usize].term = Term::Call {
            func: Callee::Static("ts.dual.spec.0".into()),
            args: Vec::new(),
            dest: Some(Place::Local(tmp_res)),
            ret: ib2,
            unwind: None,
        };
        init.blocks[ib2 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.getUnsafe".into()),
                    RValue::Use(Operand::Copy(Place::Local(tmp_res))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.get".into()),
                    RValue::Load(Place::Global("@g.getUnsafe".into())),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(tmp_g),
                    RValue::Load(Place::Global("@g.get".into())),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(tmp_bind),
                    RValue::Closure {
                        func: "ts.bind.1.0.1".into(),
                        env: vec![Operand::Copy(Place::Local(tmp_g))],
                        env_shape: 1,
                        kind: ClosureKind::Fresh,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.bound".into()),
                    RValue::Use(Operand::Copy(Place::Local(tmp_bind))),
                ),
                Span::default(),
            ),
        ]);
        init.blocks[ib2 as usize].term = Term::Return(None);

        let mut caller = Body::new("caller_bound".into(), (Ty::Num, Repr::F64));
        let x = caller.new_local(Ty::Num, Repr::F64, None);
        let f_get = caller.new_local(fty.clone(), Repr::F64, None);
        let f_bound = caller.new_local(fty.clone(), Repr::F64, None);
        let r1 = caller.new_local(Ty::Num, Repr::F64, None);
        let r2 = caller.new_local(Ty::Num, Repr::F64, None);
        caller.params.push(x);
        let c0 = caller.new_block();
        let c1 = caller.new_block();
        let c2 = caller.new_block();
        caller.blocks[c0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(f_get), RValue::Load(Place::Global("@g.get".into()))),
            Span::default(),
        ));
        caller.blocks[c0 as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(f_get))),
            args: vec![Operand::Copy(Place::Local(x)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(r1)),
            ret: c1,
            unwind: None,
        };
        caller.blocks[c1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(f_bound),
                RValue::Load(Place::Global("@g.bound".into())),
            ),
            Span::default(),
        ));
        caller.blocks[c1 as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(f_bound))),
            args: vec![Operand::Copy(Place::Local(r1)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(r2)),
            ret: c2,
            unwind: None,
        };
        caller.blocks[c2 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(r2))));

        let mut bodies = vec![init, factory, bind_body, caller, lam_zero];
        let analysis = Analysis::default();
        let witnesses = BTreeMap::new();
        let envs = vec![
            Vec::new(),
            vec![EnvSlot { ll: "ptr", ty: fty.clone(), cell: false }],
        ];
        let fn_thunks = BTreeSet::new();
        let mut global_types = HashMap::default();
        global_types.insert("@g.getUnsafe".into(), fty.clone());
        global_types.insert("@g.get".into(), fty.clone());
        global_types.insert("@g.bound".into(), fty);
        let ctx = DevirtCtx {
            analysis: &analysis,
            witnesses: &witnesses,
            envs: &envs,
            fn_thunks: &fn_thunks,
            global_types: &global_types,
        };

        let hits = run_whole_program(&mut bodies, &ctx, false);
        // Both `@g.get` and `@g.bound` devirtualize directly to `ts.fnadapt.261.spec.1`.
        assert_eq!(hits[3], 2);
        assert!(matches!(
            &bodies[3].blocks[0].term,
            Term::Call { func: Callee::Lambda { func, .. }, .. } if func == "ts.fnadapt.261.spec.1"
        ));
        assert!(matches!(
            &bodies[3].blocks[1].term,
            Term::Call { func: Callee::Lambda { func, .. }, .. } if func == "ts.fnadapt.261.spec.1"
        ));
    }

    #[test]
    fn const_global_closure_tree_folds_stale_guard_and_devirtualizes_nested_env_call() {
        use crate::ty::FunctionKind;

        let fty = Ty::Fn(Arc::new(FnTy::new(vec![Ty::Num], Ty::Num)));

        // Leaf target `ts.fnadapt.261.spec.1(env, x, argc) -> number`
        let mut inner_spec = Body::new("ts.fnadapt.261.spec.1".into(), (Ty::Num, Repr::F64));
        inner_spec.env_shape = Some(0);
        let p_env = inner_spec.new_local(Ty::Undef, Repr::F64, None);
        let p_x = inner_spec.new_local(Ty::Num, Repr::F64, None);
        let p_argc = inner_spec.new_local(Ty::Num, Repr::Int, None);
        inner_spec.params.extend([p_env, p_x, p_argc]);
        inner_spec.argc = Some(p_argc);
        let b0 = inner_spec.new_block();
        inner_spec.blocks[b0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(p_x))));

        // Init body 1: builds `g.getUnsafe = fnadapt.262[fnadapt.60[lambda.18710.spec.1[ts.fnadapt.261.spec.1]]]`
        // Notice `lambda.18710.spec.1` uses specialized env shape `2`, while the inlined caller reads
        // through the original env shape `1` (identical slot layout).
        let mut init1 = Body::new("ts.init.g.2.55".into(), (Ty::Void, Repr::Int));
        init1.is_module_init = true;
        let l_inner = init1.new_local(fty.clone(), Repr::F64, None);
        let l_dual = init1.new_local(fty.clone(), Repr::F64, None);
        let l_a60 = init1.new_local(fty.clone(), Repr::F64, None);
        let l_a262 = init1.new_local(fty.clone(), Repr::F64, None);
        let i1b0 = init1.new_block();
        init1.blocks[i1b0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_inner),
                    RValue::Closure {
                        func: "ts.fnadapt.261.spec.1".into(),
                        env: Vec::new(),
                        env_shape: 0,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_dual),
                    RValue::Closure {
                        func: "lambda.18710.spec.1".into(),
                        env: vec![Operand::Copy(Place::Local(l_inner))],
                        env_shape: 2,
                        kind: ClosureKind::Fresh,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_a60),
                    RValue::Closure {
                        func: "ts.fnadapt.60".into(),
                        env: vec![Operand::Copy(Place::Local(l_dual))],
                        env_shape: 1,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_a262),
                    RValue::Closure {
                        func: "ts.fnadapt.262".into(),
                        env: vec![Operand::Copy(Place::Local(l_a60))],
                        env_shape: 1,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.getUnsafe".into()),
                    RValue::Use(Operand::Copy(Place::Local(l_a262))),
                ),
                Span::default(),
            ),
        ]);
        init1.blocks[i1b0 as usize].term = Term::Return(None);

        // Init body 2: `g.get = g.getUnsafe`
        let mut init2 = Body::new("ts.init.g.2.56".into(), (Ty::Void, Repr::Int));
        init2.is_module_init = true;
        let l_tmp = init2.new_local(fty.clone(), Repr::F64, None);
        let i2b0 = init2.new_block();
        init2.blocks[i2b0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(l_tmp), RValue::Load(Place::Global("@g.getUnsafe".into()))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.get".into()),
                    RValue::Use(Operand::Copy(Place::Local(l_tmp))),
                ),
                Span::default(),
            ),
        ]);
        init2.blocks[i2b0 as usize].term = Term::Return(None);

        // Caller (`lambda.18891` after Pass-1 inlined `ts.fnadapt.262 -> ts.fnadapt.60 -> lambda.18710`):
        // loads `@g.get`, guards `_a60.code == ts.bind.25` (with `unlikely` fallback), and in fallback
        // loads `_a60.env[0].env[0]` (through old env_shape `1`) and calls it via `Callee::Closure`.
        let mut caller = Body::new("lambda.18891".into(), (Ty::Num, Repr::F64));
        let cx = caller.new_local(Ty::Num, Repr::F64, None);
        let cg = caller.new_local(fty.clone(), Repr::F64, None);
        let ce262 = caller.new_local(Ty::Undef, Repr::F64, None);
        let ca60 = caller.new_local(fty.clone(), Repr::F64, None);
        let ccode = caller.new_local(Ty::Undef, Repr::F64, None);
        let cmatch = caller.new_local(Ty::Bool, Repr::Int, None);
        let ce60 = caller.new_local(Ty::Undef, Repr::F64, None);
        let cdual = caller.new_local(fty.clone(), Repr::F64, None);
        let cedual = caller.new_local(Ty::Undef, Repr::F64, None);
        let cbody = caller.new_local(fty.clone(), Repr::F64, None);
        let cres = caller.new_local(Ty::Num, Repr::F64, None);
        caller.params.push(cx);
        let cb_entry = caller.new_block();
        let cb_bind = caller.new_block();
        let cb_fallback = caller.new_block();
        let cb_join = caller.new_block();
        caller.blocks[cb_fallback as usize].unlikely = true;
        caller.blocks[cb_entry as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(cg), RValue::Load(Place::Global("@g.get".into()))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ce262),
                    RValue::Load(Place::Field { base: cg, index: 1, owner: FieldOwner::Closure }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ca60),
                    RValue::Load(Place::Field { base: ce262, index: 0, owner: FieldOwner::Env(1) }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ccode),
                    RValue::Load(Place::Field { base: ca60, index: 0, owner: FieldOwner::Closure }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cmatch),
                    RValue::Binary(
                        BinOp::Eq,
                        Operand::Copy(Place::Local(ccode)),
                        Operand::Const(Const::FnRef("ts.bind.25.0.156821".into())),
                    ),
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cb_entry as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(cmatch)),
            then: cb_bind,
            else_: cb_fallback,
        };
        caller.blocks[cb_bind as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(ca60))),
            args: vec![Operand::Copy(Place::Local(cx)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(cres)),
            ret: cb_join,
            unwind: None,
        };
        caller.blocks[cb_fallback as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ce60),
                    RValue::Load(Place::Field { base: ca60, index: 1, owner: FieldOwner::Closure }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cdual),
                    RValue::Load(Place::Field { base: ce60, index: 0, owner: FieldOwner::Env(1) }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cedual),
                    RValue::Load(Place::Field { base: cdual, index: 1, owner: FieldOwner::Closure }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cbody),
                    RValue::Load(Place::Field { base: cedual, index: 0, owner: FieldOwner::Env(1) }),
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cb_fallback as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(cbody))),
            args: vec![Operand::Copy(Place::Local(cx)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(cres)),
            ret: cb_join,
            unwind: None,
        };
        caller.blocks[cb_join as usize].term = Term::Return(Some(Operand::Copy(Place::Local(cres))));

        let mut bodies = vec![init1, init2, caller, inner_spec];
        let analysis = Analysis::default();
        let witnesses = BTreeMap::new();
        let envs = vec![
            Vec::new(),
            vec![EnvSlot { ll: "ptr", ty: fty.clone(), cell: false }],
            vec![EnvSlot { ll: "ptr", ty: fty.clone(), cell: false }],
        ];
        let fn_thunks = BTreeSet::new();
        let mut global_types = HashMap::default();
        global_types.insert("@g.getUnsafe".into(), fty.clone());
        global_types.insert("@g.get".into(), fty);
        let ctx = DevirtCtx {
            analysis: &analysis,
            witnesses: &witnesses,
            envs: &envs,
            fn_thunks: &fn_thunks,
            global_types: &global_types,
        };

        let hits = run_whole_program(&mut bodies, &ctx, false);
        assert!(hits[2] >= 2);
        let out = &bodies[2];
        assert!(crate::verify::verify(out).is_ok());
        // Stale `ts.bind.25` guard folded to unconditional `Goto(cb_fallback)` and `cb_bind` was pruned.
        assert!(matches!(out.blocks[0].term, Term::Goto(t) if t == cb_fallback));
        assert!(matches!(out.blocks[cb_bind as usize].term, Term::Unreachable));
        // `cb_fallback` is now hot (`unlikely == false`) and calls `ts.fnadapt.261.spec.1` directly!
        assert!(!out.blocks[cb_fallback as usize].unlikely);
        assert!(matches!(
            &out.blocks[cb_fallback as usize].term,
            Term::Call { func: Callee::Lambda { func, .. }, .. } if func == "ts.fnadapt.261.spec.1"
        ));
    }

    #[test]
    fn const_global_closure_tree_resolves_5_deep_factory_chain_and_inlined_undef() {
        let fty = Ty::Fn(Arc::new(FnTy::new(vec![Ty::Num], Ty::Num)));

        // Leaf body `lambda.18941`
        let leaf = make_lambda("lambda.18941", 0);

        // Inner specialized adapter `ts.fnadapt.inner.spec.1` wrapping `lambda.18941`
        let mut inner_spec = Body::new("ts.fnadapt.inner.spec.1".into(), (Ty::Num, Repr::F64));
        inner_spec.env_shape = Some(3);
        let is_env = inner_spec.new_local(Ty::Undef, Repr::F64, None);
        let is_x = inner_spec.new_local(Ty::Num, Repr::F64, None);
        let is_argc = inner_spec.new_local(Ty::Num, Repr::Int, None);
        inner_spec.params.extend([is_env, is_x, is_argc]);
        inner_spec.argc = Some(is_argc);
        let is_b0 = inner_spec.new_block();
        inner_spec.blocks[is_b0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(is_x))));

        // Factory `ts.dual.spec.0(body) -> ts.fnadapt.60[lambda.18710.spec.1[body]]`
        let mut dual_factory = Body::new("ts.dual.spec.0".into(), (fty.clone(), Repr::F64));
        let df_body = dual_factory.new_local(fty.clone(), Repr::F64, None);
        let df_dual = dual_factory.new_local(fty.clone(), Repr::F64, None);
        let df_a60 = dual_factory.new_local(fty.clone(), Repr::F64, None);
        dual_factory.params.push(df_body);
        let df_b0 = dual_factory.new_block();
        dual_factory.blocks[df_b0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(df_dual),
                    RValue::Closure {
                        func: "lambda.18710.spec.1".into(),
                        env: vec![Operand::Copy(Place::Local(df_body))],
                        env_shape: 2,
                        kind: ClosureKind::Fresh,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(df_a60),
                    RValue::Closure {
                        func: "ts.fnadapt.60".into(),
                        env: vec![Operand::Copy(Place::Local(df_dual))],
                        env_shape: 1,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                Span::default(),
            ),
        ]);
        dual_factory.blocks[df_b0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(df_a60))));

        // Lazy init `ts.init.g.2.55`: builds `leaf -> ts.fnadapt.inner.spec.1 -> dual_factory -> ts.fnadapt.262`
        // and stores into `@g.getUnsafe`.
        let mut init1 = Body::new("ts.init.g.2.55".into(), (Ty::Void, Repr::Int));
        init1.is_module_init = true;
        init1.lazy_init = true;
        let i1_leaf = init1.new_local(fty.clone(), Repr::F64, None);
        let i1_inner = init1.new_local(fty.clone(), Repr::F64, None);
        let i1_from_dual = init1.new_local(fty.clone(), Repr::F64, None);
        let i1_a262 = init1.new_local(fty.clone(), Repr::F64, None);
        let i1_b0 = init1.new_block();
        let i1_b1 = init1.new_block();
        init1.blocks[i1_b0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(i1_leaf),
                    RValue::Closure {
                        func: "lambda.18941".into(),
                        env: Vec::new(),
                        env_shape: 0,
                        kind: ClosureKind::Static,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(i1_inner),
                    RValue::Closure {
                        func: "ts.fnadapt.inner.spec.1".into(),
                        env: vec![Operand::Copy(Place::Local(i1_leaf))],
                        env_shape: 3,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                Span::default(),
            ),
        ]);
        init1.blocks[i1_b0 as usize].term = Term::Call {
            func: Callee::Static("ts.dual.spec.0".into()),
            args: vec![Operand::Copy(Place::Local(i1_inner))],
            dest: Some(Place::Local(i1_from_dual)),
            ret: i1_b1,
            unwind: None,
        };
        init1.blocks[i1_b1 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(i1_a262),
                    RValue::Closure {
                        func: "ts.fnadapt.262".into(),
                        env: vec![Operand::Copy(Place::Local(i1_from_dual))],
                        env_shape: 1,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.getUnsafe".into()),
                    RValue::Use(Operand::Copy(Place::Local(i1_a262))),
                ),
                Span::default(),
            ),
        ]);
        init1.blocks[i1_b1 as usize].term = Term::Return(None);

        // Lazy init `ts.init.g.2.56`: aliases `@g.get = @g.getUnsafe`
        let mut init2 = Body::new("ts.init.g.2.56".into(), (Ty::Void, Repr::Int));
        init2.is_module_init = true;
        init2.lazy_init = true;
        let i2_tmp = init2.new_local(fty.clone(), Repr::F64, None);
        let i2_b0 = init2.new_block();
        init2.blocks[i2_b0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(i2_tmp), RValue::Load(Place::Global("@g.getUnsafe".into()))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.get".into()),
                    RValue::Use(Operand::Copy(Place::Local(i2_tmp))),
                ),
                Span::default(),
            ),
        ]);
        init2.blocks[i2_b0 as usize].term = Term::Return(None);

        // Caller after Pass-1 inlining `ts.fnadapt.262 -> ts.fnadapt.60 -> lambda.18710`:
        // reads `@g.get` through 3 nested `env[0]` hops with an inlined non-`bb0`
        // `Const::Undef` initialiser on `cbody` and calls `Callee::Closure(cbody)`.
        let mut caller = Body::new("lambda.18891".into(), (Ty::Num, Repr::F64));
        let cx = caller.new_local(Ty::Num, Repr::F64, None);
        let cg = caller.new_local(fty.clone(), Repr::F64, None);
        let ce262 = caller.new_local(Ty::Undef, Repr::F64, None);
        let ca60 = caller.new_local(fty.clone(), Repr::F64, None);
        let ce60 = caller.new_local(Ty::Undef, Repr::F64, None);
        let cdual = caller.new_local(fty.clone(), Repr::F64, None);
        let cedual = caller.new_local(Ty::Undef, Repr::F64, None);
        let cbody = caller.new_local(fty.clone(), Repr::F64, None);
        let cres = caller.new_local(Ty::Num, Repr::F64, None);
        caller.params.push(cx);
        let cb0 = caller.new_block();
        let cb1 = caller.new_block();
        let cb2 = caller.new_block();
        let cb3 = caller.new_block();
        caller.blocks[cb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(cg), RValue::Load(Place::Global("@g.get".into()))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ce262),
                    RValue::Load(Place::Field { base: cg, index: 1, owner: FieldOwner::Closure }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ca60),
                    RValue::Load(Place::Field { base: ce262, index: 0, owner: FieldOwner::Env(1) }),
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cb0 as usize].term = Term::Goto(cb1);
        // Non-`bb0` entry undef from an inlined callee before the real env[0] load in `cb2`
        caller.blocks[cb1 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(cbody), RValue::Use(Operand::Const(Const::Undef))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(ce60),
                    RValue::Load(Place::Field { base: ca60, index: 1, owner: FieldOwner::Closure }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cdual),
                    RValue::Load(Place::Field { base: ce60, index: 0, owner: FieldOwner::Env(1) }),
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cb1 as usize].term = Term::Goto(cb2);
        caller.blocks[cb2 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cedual),
                    RValue::Load(Place::Field { base: cdual, index: 1, owner: FieldOwner::Closure }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cbody),
                    RValue::Load(Place::Field { base: cedual, index: 0, owner: FieldOwner::Env(1) }),
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cb2 as usize].term = Term::Call {
            func: Callee::Closure(Operand::Copy(Place::Local(cbody))),
            args: vec![Operand::Copy(Place::Local(cx)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(cres)),
            ret: cb3,
            unwind: None,
        };
        caller.blocks[cb3 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(cres))));

        let mut bodies = vec![init1, init2, dual_factory, caller, inner_spec, leaf];
        let analysis = Analysis::default();
        let witnesses = BTreeMap::new();
        let envs = vec![
            Vec::new(),
            vec![EnvSlot { ll: "ptr", ty: fty.clone(), cell: false }],
            vec![EnvSlot { ll: "ptr", ty: fty.clone(), cell: false }],
            vec![EnvSlot { ll: "ptr", ty: fty.clone(), cell: false }],
        ];
        let fn_thunks = BTreeSet::new();
        let mut global_types = HashMap::default();
        global_types.insert("@g.getUnsafe".into(), fty.clone());
        global_types.insert("@g.get".into(), fty);
        let ctx = DevirtCtx {
            analysis: &analysis,
            witnesses: &witnesses,
            envs: &envs,
            fn_thunks: &fn_thunks,
            global_types: &global_types,
        };

        let hits = propagate_const_global_closure_trees(&mut bodies, &ctx);
        assert_eq!(hits[3], 1);
        let out = &bodies[3];
        assert!(crate::verify::verify(out).is_ok());
        assert!(matches!(
            &out.blocks[cb2 as usize].term,
            Term::Call { func: Callee::Lambda { func, .. }, .. } if func == "ts.fnadapt.inner.spec.1"
        ));
    }
}
