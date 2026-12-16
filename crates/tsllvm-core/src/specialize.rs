//! Constant-argument HOF and closure-factory specialization.
//!
//! Two complementary, strictly bounded specializations:
//!
//! - **Case A (Constant scalar controlling branch)**: when a callee `F` has a
//!   fixed parameter `p_i` that flows into a `Term::Switch` or `Term::If` and a
//!   call site passes a constant scalar (`Int | F64 | Bool | Str`, or a
//!   single-def `SumNew` over one), clones `F -> F.spec.N`, substitutes `p_i`,
//!   runs `fold::run` to prune dead arms (e.g., `dual(2, body)`), and rewrites
//!   the call site to `F.spec.N`.
//! - **Case B (Closure-factory specialization)**: when a factory `F` (or
//!   `F.spec.N`) returns a `ClosureKind::Fresh` closure `H` capturing a
//!   parameter `p_j` that the call site supplies as a known `ClosureKind::Static`
//!   closure `g`, clones `H -> H.spec.M` (preserving `fn_meta`), replaces
//!   `Load(Field(env, k))` in `H.spec.M` with `Closure { func: g, env: [], kind:
//!   Static }`, runs `devirt::run_local` on `H.spec.M`, and shrinks `H.spec.M`
//!   to an empty env layout when no env loads remain. Each distinct factory call
//!   site gets its own `H.spec.M` clone, and non-init or looped call sites keep
//!   `ClosureKind::Fresh` so JavaScript `===` function identity is preserved.

use std::collections::BTreeMap;

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::mir::*;
use crate::ty::{FunctionKind, Repr, SumSlot, Ty};

const MAX_SPEC_CLONES: usize = 256;
const MAX_PER_BASE: usize = 16;
const MAX_SPEC_COST: usize = 256;

fn body_cost(body: &Body) -> usize {
    body.locals.len()
        + body.blocks.len()
        + body.blocks.iter().map(|b| b.stmts.len()).sum::<usize>()
}

fn is_internal_helper(name: &str) -> bool {
    let bare = name.trim_start_matches('@');
    bare.starts_with("ts.class.call.")
        || bare.starts_with("ts.desc.call.")
        || bare.starts_with("ts.any.")
        || bare.starts_with("ts.property.")
        || bare.starts_with("ts.unknown.")
        || bare.starts_with("ts.drop.")
        || bare.starts_with("ts.inspect.")
        || bare.starts_with("ts.clone.")
        || bare.starts_with("ts.share.")
        || bare.starts_with("ts.publish.")
        || bare.starts_with("ts.unbox.")
        || bare.starts_with("ts.stringify.")
        || bare.starts_with("ts.dynamic.call.")
        || bare.starts_with("vt.")
}

fn spec_eligible_fn(body: &Body, idx: usize, cyclic: &[bool]) -> bool {
    !cyclic.get(idx).copied().unwrap_or(true)
        && !body.is_entry
        && !body.is_worker
        && !body.is_teardown
        && !body.is_async
        && !body.is_generator
        && body.coroutine.is_none()
        && !body.returns_bits
        && !body.noinline
        && !body.is_module_init
        && !body.lazy_init
        && !body.small
        && body.env_shape.is_none()
        && !body.blocks.is_empty()
        && !body.blocks.iter().any(|b| b.catches)
        && !is_internal_helper(&body.name)
        && body_cost(body) <= MAX_SPEC_COST
}

fn place_mentions(p: &Place, target: LocalId) -> bool {
    match p {
        Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => *l == target,
        Place::Index { base, index } => *base == target || operand_mentions(index, target),
        Place::Global(_) => false,
    }
}

fn operand_mentions(o: &Operand, target: LocalId) -> bool {
    o.place().is_some_and(|p| place_mentions(p, target))
}

fn callee_mentions(func: &Callee, target: LocalId) -> bool {
    match func {
        Callee::Static(_) | Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..) => false,
        Callee::Virtual { recv, .. }
        | Callee::Closure(recv)
        | Callee::Bound { witness: recv, .. }
        | Callee::Lambda { closure: recv, .. }
        | Callee::Foreign { ptr: recv, .. } => operand_mentions(recv, target),
    }
}

/// Verifies that env parameter `0` is only ever used as the base of
/// `RValue::Load(Place::Field { base: 0, owner: FieldOwner::Env(_), .. })`.
fn closure_env_clean(body: &Body) -> bool {
    if body.params.first() != Some(&0) {
        return false;
    }
    for blk in &body.blocks {
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::StorageLive(0) | StmtKind::StorageDead(0) => return false,
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                StmtKind::Dup(o) | StmtKind::Drop(o) => {
                    if operand_mentions(o, 0) {
                        return false;
                    }
                }
                StmtKind::Assign(
                    Place::Local(dest),
                    RValue::Load(Place::Field { base: 0, owner: FieldOwner::Env(_), .. }),
                ) if *dest != 0 => {}
                StmtKind::Assign(dest, rv) => {
                    if place_mentions(dest, 0) {
                        return false;
                    }
                    let mut bad = false;
                    crate::mir::rvalue_reads(rv, &mut |o| {
                        bad |= operand_mentions(o, 0);
                    });
                    if bad {
                        return false;
                    }
                }
                StmtKind::Eval(rv) => {
                    let mut bad = false;
                    crate::mir::rvalue_reads(rv, &mut |o| {
                        bad |= operand_mentions(o, 0);
                    });
                    if bad {
                        return false;
                    }
                }
            }
        }
        let term_bad = match &blk.term {
            Term::Goto(_) | Term::Return(None) | Term::Park | Term::Resume | Term::Unreachable => {
                false
            }
            Term::If { cond, .. } => operand_mentions(cond, 0),
            Term::Switch { scrutinee, .. } => operand_mentions(scrutinee, 0),
            Term::Call { func, args, dest, .. } => {
                callee_mentions(func, 0)
                    || args.iter().any(|a| operand_mentions(a, 0))
                    || dest.as_ref().is_some_and(|p| place_mentions(p, 0))
            }
            Term::Await { promise, dest, .. } => {
                operand_mentions(promise, 0)
                    || dest.as_ref().is_some_and(|p| place_mentions(p, 0))
            }
            Term::Return(Some(o)) | Term::Yield { value: o, .. } | Term::Throw { value: o, .. } => {
                operand_mentions(o, 0)
            }
        };
        if term_bad {
            return false;
        }
    }
    true
}

fn spec_eligible_closure(body: &Body, idx: usize, cyclic: &[bool]) -> bool {
    !cyclic.get(idx).copied().unwrap_or(true)
        && !body.is_entry
        && !body.is_worker
        && !body.is_teardown
        && !body.is_async
        && !body.is_generator
        && body.coroutine.is_none()
        && !body.returns_bits
        && !body.noinline
        && !body.is_module_init
        && !body.lazy_init
        && !body.small
        && body.env_shape.is_some()
        && !body.blocks.is_empty()
        && !body.blocks.iter().any(|b| b.catches)
        && !is_internal_helper(&body.name)
        && body_cost(body) <= MAX_SPEC_COST
        && closure_env_clean(body)
}

#[derive(Clone)]
struct StaticClosureInfo {
    func: String,
    env_shape: u32,
    function_kind: FunctionKind,
}

struct StaticGlobalInfo {
    closure: StaticClosureInfo,
    def_body: usize,
    def_bb: BlockId,
    def_si: usize,
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum ScalarVal {
    Int(i64),
    F64(u64),
    Bool(bool),
    Str(u32),
}

impl ScalarVal {
    fn to_const(&self) -> Const {
        match self {
            ScalarVal::Int(v) => Const::Int(*v),
            ScalarVal::F64(v) => Const::F64(*v),
            ScalarVal::Bool(v) => Const::Bool(*v),
            ScalarVal::Str(v) => Const::Str(*v),
        }
    }
}

fn sum_slot_code(slot: SumSlot) -> u8 {
    match slot {
        SumSlot::Ptr => 0,
        SumSlot::Bool => 1,
        SumSlot::Null => 2,
        SumSlot::Box => 3,
        SumSlot::Desc => 4,
    }
}

#[derive(Clone, PartialEq, Eq)]
enum ScalarSpec {
    Direct(ScalarVal),
    SumConst {
        tag: u8,
        slot: SumSlot,
        val: ScalarVal,
    },
}

#[derive(Clone, PartialEq, Eq, Hash)]
enum ScalarKey {
    Direct(ScalarVal),
    SumConst {
        tag: u8,
        slot_code: u8,
        val: ScalarVal,
    },
}

impl ScalarSpec {
    fn key(&self) -> ScalarKey {
        match self {
            ScalarSpec::Direct(v) => ScalarKey::Direct(v.clone()),
            ScalarSpec::SumConst { tag, slot, val } => ScalarKey::SumConst {
                tag: *tag,
                slot_code: sum_slot_code(*slot),
                val: val.clone(),
            },
        }
    }
}

struct SimpleDefs {
    def_count: Vec<u32>,
    def_stmt: Vec<Option<(BlockId, usize)>>,
}

impl SimpleDefs {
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
        Self { def_count, def_stmt }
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
}

fn collect_static_closure_globals(bodies: &[Body]) -> HashMap<String, StaticGlobalInfo> {
    let mut writes: HashMap<String, usize> = HashMap::default();
    for body in bodies {
        if body.is_teardown {
            continue;
        }
        for blk in &body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(Place::Global(g), _) = &st.kind {
                    *writes.entry(g.clone()).or_default() += 1;
                }
            }
            if let Term::Call { dest: Some(Place::Global(g)), .. }
            | Term::Await { dest: Some(Place::Global(g)), .. } = &blk.term
            {
                *writes.entry(g.clone()).or_default() += 1;
            }
        }
    }
    let mut out = HashMap::default();
    for (bi, body) in bodies.iter().enumerate() {
        if !(body.is_entry || body.is_module_init || body.lazy_init) || body.is_teardown {
            continue;
        }
        let defs = SimpleDefs::compute(body);
        for (blk_idx, blk) in body.blocks.iter().enumerate() {
            let bb = blk_idx as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                let StmtKind::Assign(Place::Global(g), rv) = &st.kind else { continue };
                if writes.get(g) != Some(&1) {
                    continue;
                }
                let clo = match rv {
                    RValue::Closure { func, env, env_shape, kind: ClosureKind::Static, function_kind }
                        if env.is_empty() =>
                    {
                        Some(StaticClosureInfo {
                            func: func.clone(),
                            env_shape: *env_shape,
                            function_kind: *function_kind,
                        })
                    }
                    RValue::Use(op) => {
                        let r = defs.resolve_copy(body, op.clone());
                        if let Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) = r
                            && defs.def_count[l as usize] == 1
                            && let Some((cb, ci)) = defs.def_stmt[l as usize]
                            && let StmtKind::Assign(
                                Place::Local(_),
                                RValue::Closure {
                                    func,
                                    env,
                                    env_shape,
                                    kind: ClosureKind::Static,
                                    function_kind,
                                },
                            ) = &body.blocks[cb as usize].stmts[ci].kind
                            && env.is_empty()
                        {
                            Some(StaticClosureInfo {
                                func: func.clone(),
                                env_shape: *env_shape,
                                function_kind: *function_kind,
                            })
                        } else {
                            None
                        }
                    }
                    _ => None,
                };
                if let Some(closure) = clo {
                    out.insert(
                        g.clone(),
                        StaticGlobalInfo { closure, def_body: bi, def_bb: bb, def_si: si },
                    );
                }
            }
        }
    }
    out
}

/// Which parameters of `body` are fixed (never written, non-boxed/cell, never
/// used as a field/index/cell base) and flow into a `Term::Switch` or `Term::If`.
fn branch_controlling_params(body: &Body) -> Vec<bool> {
    let mut written: HashSet<LocalId> = HashSet::default();
    let mut used_as_base: HashSet<LocalId> = HashSet::default();
    let mut note_place_base = |p: &Place| match p {
        Place::Field { base, .. } | Place::Index { base, .. } | Place::Cell(base) => {
            used_as_base.insert(*base);
        }
        Place::Local(_) | Place::Global(_) => {}
    };
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let Some(w) = crate::mir::statement_effects(&st.kind).1 {
                written.insert(w);
            }
            match &st.kind {
                StmtKind::Assign(p, rv) => {
                    note_place_base(p);
                    if let RValue::Load(lp) = rv {
                        note_place_base(lp);
                    }
                    crate::mir::rvalue_reads(rv, &mut |o| {
                        if let Some(op) = o.place() {
                            note_place_base(op);
                        }
                    });
                }
                StmtKind::Eval(rv) => {
                    if let RValue::Load(lp) = rv {
                        note_place_base(lp);
                    }
                    crate::mir::rvalue_reads(rv, &mut |o| {
                        if let Some(op) = o.place() {
                            note_place_base(op);
                        }
                    });
                }
                StmtKind::Dup(o) | StmtKind::Drop(o) => {
                    if let Some(op) = o.place() {
                        note_place_base(op);
                    }
                }
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
            }
        }
        if let Some(w) = crate::mir::terminator_writes(&blk.term) {
            written.insert(w);
        }
        match &blk.term {
            Term::If { cond: o, .. }
            | Term::Switch { scrutinee: o, .. }
            | Term::Return(Some(o))
            | Term::Throw { value: o, .. }
            | Term::Yield { value: o, .. } => {
                if let Some(op) = o.place() {
                    note_place_base(op);
                }
            }
            Term::Call { func, args, dest, .. } => {
                if let Some(d) = dest {
                    note_place_base(d);
                }
                for a in args {
                    if let Some(op) = a.place() {
                        note_place_base(op);
                    }
                }
                match func {
                    Callee::Virtual { recv, .. }
                    | Callee::Closure(recv)
                    | Callee::Bound { witness: recv, .. }
                    | Callee::Lambda { closure: recv, .. }
                    | Callee::Foreign { ptr: recv, .. } => {
                        if let Some(op) = recv.place() {
                            note_place_base(op);
                        }
                    }
                    _ => {}
                }
            }
            Term::Await { promise, dest, .. } => {
                if let Some(op) = promise.place() {
                    note_place_base(op);
                }
                if let Some(d) = dest {
                    note_place_base(d);
                }
            }
            Term::Goto(_) | Term::Return(None) | Term::Park | Term::Resume | Term::Unreachable => {}
        }
    }

    body.params
        .iter()
        .map(|&p| {
            let d = &body.locals[p as usize];
            if written.contains(&p) || used_as_base.contains(&p) || d.boxed || d.cell {
                return false;
            }
            let mut tainted = HashSet::default();
            tainted.insert(p);
            for _ in 0..8 {
                let mut grew = false;
                for blk in &body.blocks {
                    for st in &blk.stmts {
                        let StmtKind::Assign(Place::Local(dst), rv) = &st.kind else { continue };
                        if tainted.contains(dst) {
                            continue;
                        }
                        let flows = match rv {
                            RValue::Use(o)
                            | RValue::Unary(_, o)
                            | RValue::Cast { val: o, .. }
                            | RValue::SumTag(o)
                            | RValue::SumGet { value: o, .. }
                            | RValue::DescIs { value: o, .. } => {
                                o.local().is_some_and(|l| tainted.contains(&l))
                            }
                            RValue::Load(Place::Local(s)) => tainted.contains(s),
                            RValue::Binary(_, a, b) => {
                                a.local().is_some_and(|l| tainted.contains(&l))
                                    || b.local().is_some_and(|l| tainted.contains(&l))
                            }
                            RValue::Call { func: Callee::Runtime("ts_str_eq"), args } => {
                                args.iter().any(|a| a.local().is_some_and(|l| tainted.contains(&l)))
                            }
                            _ => false,
                        };
                        if flows {
                            tainted.insert(*dst);
                            grew = true;
                        }
                    }
                }
                if !grew {
                    break;
                }
            }
            body.blocks.iter().any(|blk| match &blk.term {
                Term::If { cond, .. } => cond.local().is_some_and(|l| tainted.contains(&l)),
                Term::Switch { scrutinee, .. } => {
                    scrutinee.local().is_some_and(|l| tainted.contains(&l))
                }
                _ => false,
            })
        })
        .collect()
}

fn subst_operand_param(o: &mut Operand, param: LocalId, repl: &Operand) {
    match o {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) if *l == param => {
            *o = repl.clone();
        }
        Operand::Copy(Place::Index { index, .. }) | Operand::Move(Place::Index { index, .. }) => {
            subst_operand_param(index, param, repl);
        }
        _ => {}
    }
}

fn subst_place_param(p: &mut Place, param: LocalId, repl: &Operand) {
    if let Place::Index { index, .. } = p {
        subst_operand_param(index, param, repl);
    }
}

fn subst_callee_param(func: &mut Callee, param: LocalId, repl: &Operand) {
    match func {
        Callee::Static(_) | Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..) => {}
        Callee::Virtual { recv, .. }
        | Callee::Closure(recv)
        | Callee::Bound { witness: recv, .. }
        | Callee::Lambda { closure: recv, .. }
        | Callee::Foreign { ptr: recv, .. } => subst_operand_param(recv, param, repl),
    }
}

fn subst_rvalue_param(rv: &mut RValue, param: LocalId, repl: &Operand) {
    match rv {
        RValue::Use(o)
        | RValue::Unary(_, o)
        | RValue::Cast { val: o, .. }
        | RValue::Len(o)
        | RValue::Member { of: o, .. }
        | RValue::NewCell(o)
        | RValue::Box(o, _)
        | RValue::Unbox(o, _)
        | RValue::ToBits(o)
        | RValue::FromBits(o, _)
        | RValue::IsInstance { value: o, .. }
        | RValue::IsExactClass { value: o, .. }
        | RValue::UnionTag { value: o, .. }
        | RValue::UnionIndex(o)
        | RValue::SumNew { value: o, .. }
        | RValue::SumTag(o)
        | RValue::DescIs { value: o, .. }
        | RValue::DescWord(o)
        | RValue::DescId(o)
        | RValue::IfaceNew { value: o, .. }
        | RValue::ViewOf { value: o, .. }
        | RValue::Recast { value: o, .. }
        | RValue::IfaceIdentity(o)
        | RValue::SumGet { value: o, .. }
        | RValue::SumRetag { value: o, .. } => subst_operand_param(o, param, repl),
        RValue::Binary(_, a, b) => {
            subst_operand_param(a, param, repl);
            subst_operand_param(b, param, repl);
        }
        RValue::Integer { args, .. }
        | RValue::New { args, .. }
        | RValue::Array { items: args, .. }
        | RValue::Closure { env: args, .. }
        | RValue::ConcatN(args)
        | RValue::AppendN(args) => {
            for a in args {
                subst_operand_param(a, param, repl);
            }
        }
        RValue::Object { fields, spread, .. } => {
            for f in fields {
                subst_operand_param(f, param, repl);
            }
            for (w, _) in spread {
                subst_operand_param(w, param, repl);
            }
        }
        RValue::Tuple { items, length, .. } => {
            subst_operand_param(length, param, repl);
            for item in items {
                subst_operand_param(item, param, repl);
            }
        }
        RValue::Load(Place::Local(l)) if *l == param => {
            *rv = RValue::Use(repl.clone());
        }
        RValue::Load(p) => subst_place_param(p, param, repl),
        RValue::Call { func, args } => {
            subst_callee_param(func, param, repl);
            for a in args {
                subst_operand_param(a, param, repl);
            }
        }
        RValue::NapiFrom(inner) => {
            subst_operand_param(&mut inner.0, param, repl);
            subst_operand_param(&mut inner.3, param, repl);
        }
        RValue::NapiInto(inner) => subst_operand_param(&mut inner.0, param, repl),
        RValue::NapiCall(inner) => {
            subst_operand_param(&mut inner.0, param, repl);
            subst_operand_param(&mut inner.1, param, repl);
            for a in &mut inner.2 {
                subst_operand_param(a, param, repl);
            }
            subst_operand_param(&mut inner.3, param, repl);
        }
        RValue::NapiNew(inner) => {
            subst_operand_param(&mut inner.0, param, repl);
            for a in &mut inner.1 {
                subst_operand_param(a, param, repl);
            }
            subst_operand_param(&mut inner.2, param, repl);
        }
        RValue::NativeNew { .. } | RValue::FfiPool(_) | RValue::NapiExports(_) => {}
    }
}

fn substitute_param_in_body(body: &mut Body, param: LocalId, repl: &Operand) {
    for blk in &mut body.blocks {
        for st in &mut blk.stmts {
            match &mut st.kind {
                StmtKind::Assign(p, rv) => {
                    subst_place_param(p, param, repl);
                    subst_rvalue_param(rv, param, repl);
                }
                StmtKind::Eval(rv) => subst_rvalue_param(rv, param, repl),
                StmtKind::Dup(o) | StmtKind::Drop(o) => subst_operand_param(o, param, repl),
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
            }
        }
        match &mut blk.term {
            Term::Goto(_) | Term::Return(None) | Term::Park | Term::Resume | Term::Unreachable => {}
            Term::If { cond, .. } => subst_operand_param(cond, param, repl),
            Term::Switch { scrutinee, .. } => subst_operand_param(scrutinee, param, repl),
            Term::Call { func, args, dest, .. } => {
                subst_callee_param(func, param, repl);
                for a in args {
                    subst_operand_param(a, param, repl);
                }
                if let Some(d) = dest {
                    subst_place_param(d, param, repl);
                }
            }
            Term::Await { promise, dest, .. } => {
                subst_operand_param(promise, param, repl);
                if let Some(d) = dest {
                    subst_place_param(d, param, repl);
                }
            }
            Term::Return(Some(o)) | Term::Yield { value: o, .. } | Term::Throw { value: o, .. } => {
                subst_operand_param(o, param, repl);
            }
        }
    }
}

fn resolve_scalar_arg(
    caller: &Body,
    defs: &SimpleDefs,
    arg: &Operand,
    param_decl: &LocalDecl,
) -> Option<ScalarSpec> {
    let resolved = defs.resolve_copy(caller, arg.clone());
    match resolved {
        Operand::Const(Const::Int(v))
            if param_decl.ty.is_num() && param_decl.repr == Repr::Int =>
        {
            Some(ScalarSpec::Direct(ScalarVal::Int(v)))
        }
        Operand::Const(Const::F64(v))
            if param_decl.ty.is_num() && param_decl.repr == Repr::F64 =>
        {
            Some(ScalarSpec::Direct(ScalarVal::F64(v)))
        }
        Operand::Const(Const::Bool(v)) if param_decl.ty.is_bool() => {
            Some(ScalarSpec::Direct(ScalarVal::Bool(v)))
        }
        Operand::Const(Const::Str(v)) if param_decl.ty.is_str() => {
            Some(ScalarSpec::Direct(ScalarVal::Str(v)))
        }
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))
            if defs.def_count[l as usize] == 1
                && caller.locals[l as usize].ty == param_decl.ty
                && matches!(param_decl.ty, Ty::Sum(_) | Ty::Unknown | Ty::Any) =>
        {
            let (sbb, ssi) = defs.def_stmt[l as usize]?;
            let StmtKind::Assign(
                Place::Local(_),
                RValue::SumNew { tag, slot, value, desc: None, .. },
            ) = &caller.blocks[sbb as usize].stmts[ssi].kind
            else {
                return None;
            };
            let val = match defs.resolve_copy(caller, value.clone()) {
                Operand::Const(Const::Int(v)) => ScalarVal::Int(v),
                Operand::Const(Const::F64(v)) => ScalarVal::F64(v),
                Operand::Const(Const::Bool(v)) => ScalarVal::Bool(v),
                Operand::Const(Const::Str(v)) => ScalarVal::Str(v),
                _ => return None,
            };
            Some(ScalarSpec::SumConst { tag: *tag, slot: *slot, val })
        }
        _ => None,
    }
}

fn resolve_static_closure_arg(
    caller: &Body,
    caller_idx: usize,
    defs: &SimpleDefs,
    idom: &[Option<BlockId>],
    const_globals: &HashMap<String, StaticGlobalInfo>,
    arg: &Operand,
    call_at: (BlockId, usize),
) -> Option<StaticClosureInfo> {
    let (call_bb, call_si) = call_at;
    let resolved = defs.resolve_copy(caller, arg.clone());
    let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = resolved else {
        return None;
    };
    if defs.def_count[l as usize] != 1 {
        return None;
    }
    let (dbb, dsi) = defs.def_stmt[l as usize]?;
    match &caller.blocks[dbb as usize].stmts[dsi].kind {
        StmtKind::Assign(
            Place::Local(_),
            RValue::Closure { func, env, env_shape, kind: ClosureKind::Static, function_kind },
        ) if env.is_empty() => Some(StaticClosureInfo {
            func: func.clone(),
            env_shape: *env_shape,
            function_kind: *function_kind,
        }),
        StmtKind::Assign(Place::Local(_), RValue::Load(Place::Global(g))) => {
            let info = const_globals.get(g)?;
            if info.def_body != caller_idx {
                return Some(info.closure.clone());
            }
            let dominates_call = (info.def_bb == call_bb && info.def_si < call_si)
                || (info.def_bb != call_bb && crate::mir::dominates(idom, info.def_bb, call_bb));
            dominates_call.then(|| info.closure.clone())
        }
        _ => None,
    }
}

struct FactoryReturn {
    clo_bb: BlockId,
    clo_si: usize,
    h_name: String,
    h_env_ops: Vec<Operand>,
    h_env_shape: u32,
    h_fn_kind: FunctionKind,
    /// `(env_slot_index, factory_param_index)` pairs where `env[k]` is a fixed
    /// parameter `p_j` of the factory.
    param_captures: Vec<(u32, usize)>,
}

fn inspect_closure_factory(body: &Body) -> Option<FactoryReturn> {
    let defs = SimpleDefs::compute(body);
    let rpo = body.rpo();
    let mut returned_clo: Option<LocalId> = None;
    for &b in &rpo {
        match &body.blocks[b as usize].term {
            Term::Return(None) => return None,
            Term::Return(Some(op)) => {
                let r = defs.resolve_copy(body, op.clone());
                let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = r else {
                    return None;
                };
                if let Some(prev) = returned_clo {
                    if prev != l {
                        return None;
                    }
                } else {
                    returned_clo = Some(l);
                }
            }
            _ => {}
        }
    }
    let clo_l = returned_clo?;
    if defs.def_count[clo_l as usize] != 1 {
        return None;
    }
    let (clo_bb, clo_si) = defs.def_stmt[clo_l as usize]?;
    let StmtKind::Assign(
        Place::Local(_),
        RValue::Closure {
            func: h_name,
            env: h_env_ops,
            env_shape: h_env_shape,
            kind: ClosureKind::Fresh,
            function_kind: h_fn_kind,
        },
    ) = &body.blocks[clo_bb as usize].stmts[clo_si].kind
    else {
        return None;
    };
    if h_env_ops.is_empty() {
        return None;
    }

    let mut param_captures = Vec::new();
    for (k, op) in h_env_ops.iter().enumerate() {
        let r = defs.resolve_copy(body, op.clone());
        if let Operand::Copy(Place::Local(pl)) | Operand::Move(Place::Local(pl)) = r
            && defs.def_count[pl as usize] == 1
            && defs.def_stmt[pl as usize].is_none()
            && let Some(pidx) = body.params.iter().position(|&p| p == pl)
        {
            let pd = &body.locals[pl as usize];
            if !pd.boxed && !pd.cell {
                param_captures.push((k as u32, pidx));
            }
        }
    }
    if param_captures.is_empty() {
        return None;
    }
    Some(FactoryReturn {
        clo_bb,
        clo_si,
        h_name: h_name.clone(),
        h_env_ops: h_env_ops.clone(),
        h_env_shape: *h_env_shape,
        h_fn_kind: *h_fn_kind,
        param_captures,
    })
}

/// Returns true if `h_body` loads `FieldOwner::Env(env_shape)` slot `slot` into
/// a non-boxed/cell `Ty::Fn` local that reaches a `Callee::Closure` call.
fn closure_calls_env_slot(h_body: &Body, env_shape: u32, slot: u32) -> bool {
    let mut loaded: HashSet<LocalId> = HashSet::default();
    for blk in &h_body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(
                Place::Local(dst),
                RValue::Load(Place::Field { base: 0, index, owner: FieldOwner::Env(es) }),
            ) = &st.kind
                && *es == env_shape
                && *index == slot
            {
                let dd = &h_body.locals[*dst as usize];
                if !dd.boxed && !dd.cell && matches!(dd.ty.inner(), Ty::Fn(_)) {
                    loaded.insert(*dst);
                } else {
                    // Slot loaded into a non-Fn or boxed/cell local: decline.
                    return false;
                }
            }
        }
    }
    if loaded.is_empty() {
        return false;
    }
    for _ in 0..6 {
        let mut grew = false;
        for blk in &h_body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(
                    Place::Local(dst),
                    RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)))
                    | RValue::Load(Place::Local(s)),
                ) = &st.kind
                    && loaded.contains(s)
                    && loaded.insert(*dst)
                {
                    grew = true;
                }
            }
        }
        if !grew {
            break;
        }
    }
    h_body.blocks.iter().any(|blk| {
        matches!(&blk.term, Term::Call { func: Callee::Closure(op), .. } if op.local().is_some_and(|l| loaded.contains(&l)))
            || blk.stmts.iter().any(|st| {
                matches!(
                    &st.kind,
                    StmtKind::Assign(_, RValue::Call { func: Callee::Closure(op), .. })
                        | StmtKind::Eval(RValue::Call { func: Callee::Closure(op), .. })
                        if op.local().is_some_and(|l| loaded.contains(&l))
                )
            })
    })
}

fn body_uses_env_param(body: &Body) -> bool {
    body.blocks.iter().any(|blk| {
        blk.stmts.iter().any(|st| {
            matches!(
                &st.kind,
                StmtKind::Assign(_, RValue::Load(Place::Field { base: 0, owner: FieldOwner::Env(_), .. }))
            )
        })
    })
}

fn apply_scalar_specs(
    body: &mut Body,
    specs: &[(usize, ScalarSpec)],
    strings: &mut Vec<String>,
    ptr_bytes: u64,
) {
    let entry_span = body.blocks[0].span;
    for (pidx, spec) in specs {
        let param = body.params[*pidx];
        match spec {
            ScalarSpec::Direct(val) => {
                substitute_param_in_body(body, param, &Operand::Const(val.to_const()));
            }
            ScalarSpec::SumConst { tag, slot, val } => {
                let p_ty = body.locals[param as usize].ty.clone();
                let p_repr = body.locals[param as usize].repr;
                let tmp = body.new_temp(p_ty, p_repr);
                substitute_param_in_body(body, param, &Operand::Copy(Place::Local(tmp)));
                body.blocks[0].stmts.insert(
                    0,
                    Stmt::new(
                        StmtKind::Assign(
                            Place::Local(tmp),
                            RValue::SumNew {
                                tag: *tag,
                                slot: *slot,
                                value: Operand::Const(val.to_const()),
                                desc: None,
                                on_stack: false,
                            },
                        ),
                        entry_span,
                    ),
                );
            }
        }
    }
    crate::fold::run(body, strings, ptr_bytes);
}

fn compute_cyclic_bodies(bodies: &[Body]) -> Vec<bool> {
    let names: HashMap<&str, usize> = bodies
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.trim_start_matches('@'), i))
        .collect();
    let edges: Vec<Vec<usize>> = bodies
        .iter()
        .map(|b| {
            let mut out = Vec::new();
            for blk in &b.blocks {
                for st in &blk.stmts {
                    match &st.kind {
                        StmtKind::Assign(
                            _,
                            RValue::Call { func: Callee::Static(n) | Callee::Lambda { func: n, .. }, .. },
                        )
                        | StmtKind::Eval(RValue::Call {
                            func: Callee::Static(n) | Callee::Lambda { func: n, .. },
                            ..
                        }) => {
                            if let Some(&ti) = names.get(n.trim_start_matches('@')) {
                                out.push(ti);
                            }
                        }
                        _ => {}
                    }
                }
                if let Term::Call {
                    func: Callee::Static(n) | Callee::Lambda { func: n, .. },
                    ..
                } = &blk.term
                    && let Some(&ti) = names.get(n.trim_start_matches('@'))
                {
                    out.push(ti);
                }
            }
            out
        })
        .collect();
    crate::own::cycles::cyclic_nodes(&edges)
}

#[derive(Clone, Copy)]
enum CallSiteLoc {
    Stmt(BlockId, usize),
    Term(BlockId),
}

/// Runs bounded constant-argument HOF and closure-factory specialization across
/// the program's MIR bodies. Returns the number of call sites specialized.
pub fn run(
    bodies: &mut Vec<Body>,
    envs: &mut Vec<Vec<EnvSlot>>,
    fn_meta: &mut BTreeMap<String, crate::build::FnMeta>,
    strings: &mut Vec<String>,
    ptr_bytes: u64,
) -> usize {
    let orig_count = bodies.len();
    if orig_count == 0 {
        return 0;
    }

    let by_name: HashMap<String, usize> = bodies
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.trim_start_matches('@').to_string(), i))
        .collect();
    let cyclic = compute_cyclic_bodies(bodies);
    let const_globals = collect_static_closure_globals(bodies);

    // Precompute which parameters of each eligible function control a branch.
    let mut branch_params: HashMap<usize, Vec<bool>> = HashMap::default();
    for (idx, body) in bodies.iter().enumerate() {
        if spec_eligible_fn(body, idx, &cyclic) {
            branch_params.insert(idx, branch_controlling_params(body));
        }
    }

    let mut total_clones = 0usize;
    let mut per_base: HashMap<String, usize> = HashMap::default();
    let mut case_a_cache: HashMap<(String, Vec<(usize, ScalarKey)>), String> = HashMap::default();
    let mut specialized_sites = 0usize;
    let mut new_bodies: Vec<Body> = Vec::new();
    let mut new_by_name: HashMap<String, usize> = HashMap::default();

    for caller_idx in 0..orig_count {
        if total_clones >= MAX_SPEC_CLONES {
            break;
        }
        let caller = &bodies[caller_idx];
        if caller.small || caller.is_teardown || is_internal_helper(&caller.name) {
            continue;
        }
        // Quick skip if caller has no static calls to eligible functions.
        let has_eligible_call = caller.blocks.iter().any(|blk| {
            let term_hit = matches!(
                &blk.term,
                Term::Call { func: Callee::Static(n), .. }
                    if by_name
                        .get(n.trim_start_matches('@'))
                        .is_some_and(|i| branch_params.contains_key(i))
            );
            term_hit
                || blk.stmts.iter().any(|st| {
                    matches!(
                        &st.kind,
                        StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), .. })
                            | StmtKind::Eval(RValue::Call { func: Callee::Static(n), .. })
                            if by_name
                                .get(n.trim_start_matches('@'))
                                .is_some_and(|i| branch_params.contains_key(i))
                    )
                })
        });
        if !has_eligible_call {
            continue;
        }

        let defs = SimpleDefs::compute(caller);
        let idom = crate::mir::immediate_dominators(caller);
        let in_loop = crate::mir::blocks_on_a_cycle(caller);
        let caller_is_init = caller.is_entry || caller.is_module_init || caller.lazy_init;

        let mut sites: Vec<(CallSiteLoc, BlockId, usize, String, Vec<Operand>)> = Vec::new();
        for (bi, blk) in caller.blocks.iter().enumerate() {
            let bb = bi as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                match &st.kind {
                    StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), args })
                    | StmtKind::Eval(RValue::Call { func: Callee::Static(n), args }) => {
                        sites.push((CallSiteLoc::Stmt(bb, si), bb, si, n.clone(), args.clone()));
                    }
                    _ => {}
                }
            }
            if let Term::Call { func: Callee::Static(n), args, .. } = &blk.term {
                sites.push((CallSiteLoc::Term(bb), bb, blk.stmts.len(), n.clone(), args.clone()));
            }
        }

        let mut rewrites: Vec<(CallSiteLoc, String)> = Vec::new();
        for (loc, call_bb, call_si, callee_name, args) in sites {
            if total_clones >= MAX_SPEC_CLONES {
                break;
            }
            let bare_f = callee_name.trim_start_matches('@');
            let Some(&f_idx) = by_name.get(bare_f) else { continue };
            let Some(ctrl_params) = branch_params.get(&f_idx) else { continue };
            let f_body = &bodies[f_idx];
            if args.len() != f_body.params.len() {
                continue;
            }

            // Collect Case A constant scalar arguments controlling branches.
            let mut scalar_specs: Vec<(usize, ScalarSpec)> = Vec::new();
            for (pidx, &controls) in ctrl_params.iter().enumerate() {
                if !controls {
                    continue;
                }
                let p_local = f_body.params[pidx];
                let p_decl = &f_body.locals[p_local as usize];
                if let Some(spec) = resolve_scalar_arg(&bodies[caller_idx], &defs, &args[pidx], p_decl)
                {
                    scalar_specs.push((pidx, spec));
                }
            }

            // Prepare candidate body (either Case A folded clone or original `f_body`).
            let mut folded_case_a: Option<Body> = None;
            let scalar_key: Vec<(usize, ScalarKey)> =
                scalar_specs.iter().map(|(i, s)| (*i, s.key())).collect();
            if !scalar_specs.is_empty() {
                if let Some(cached_name) =
                    case_a_cache.get(&(bare_f.to_string(), scalar_key.clone()))
                    && let Some(&nb_idx) = new_by_name.get(cached_name)
                {
                    folded_case_a = Some(new_bodies[nb_idx].clone());
                }
                if folded_case_a.is_none() {
                    let mut clone = f_body.clone();
                    apply_scalar_specs(&mut clone, &scalar_specs, strings, ptr_bytes);
                    folded_case_a = Some(clone);
                }
            }

            // Check Case B on `base_candidate` (`folded_case_a` if present, else `f_body`).
            let base_candidate: &Body = folded_case_a.as_ref().unwrap_or(f_body);
            let mut did_case_b = false;
            if let Some(factory) = inspect_closure_factory(base_candidate) {
                let bare_h = factory.h_name.trim_start_matches('@');
                if let Some(&h_idx) = by_name.get(bare_h)
                    && spec_eligible_closure(&bodies[h_idx], h_idx, &cyclic)
                    && bodies[h_idx].env_shape == Some(factory.h_env_shape)
                    && let Some(env_slots) = envs.get(factory.h_env_shape as usize)
                {
                    let mut spec_slots: Vec<(u32, StaticClosureInfo)> = Vec::new();
                    for &(slot, pidx) in &factory.param_captures {
                        if env_slots.get(slot as usize).is_none_or(|s| s.cell) {
                            continue;
                        }
                        if !closure_calls_env_slot(&bodies[h_idx], factory.h_env_shape, slot) {
                            continue;
                        }
                        if let Some(g_info) = resolve_static_closure_arg(
                            &bodies[caller_idx],
                            caller_idx,
                            &defs,
                            &idom,
                            &const_globals,
                            &args[pidx],
                            (call_bb, call_si),
                        ) {
                            spec_slots.push((slot, g_info));
                        }
                    }

                    let f_count = per_base.get(bare_f).copied().unwrap_or(0);
                    let h_count = per_base.get(bare_h).copied().unwrap_or(0);
                    if !spec_slots.is_empty()
                        && total_clones + 2 <= MAX_SPEC_CLONES
                        && f_count < MAX_PER_BASE
                        && h_count < MAX_PER_BASE
                    {
                        let h_spec_name = format!("{bare_h}.spec.{h_count}");
                        let f_spec_name = format!("{bare_f}.spec.{f_count}");
                        *per_base.entry(bare_h.to_string()).or_default() += 1;
                        *per_base.entry(bare_f.to_string()).or_default() += 1;
                        total_clones += 2;

                        if let Some(meta) = fn_meta.get(bare_h).cloned() {
                            fn_meta.insert(h_spec_name.clone(), meta);
                        }

                        let mut h_clone = bodies[h_idx].clone();
                        h_clone.name = h_spec_name.clone();
                        for blk in &mut h_clone.blocks {
                            for st in &mut blk.stmts {
                                if let StmtKind::Assign(
                                    Place::Local(dst),
                                    RValue::Load(Place::Field {
                                        base: 0,
                                        index,
                                        owner: FieldOwner::Env(es),
                                    }),
                                ) = &st.kind
                                    && *es == factory.h_env_shape
                                    && let Some((_, g_info)) =
                                        spec_slots.iter().find(|(k, _)| k == index)
                                {
                                    let dst_l = *dst;
                                    st.kind = StmtKind::Assign(
                                        Place::Local(dst_l),
                                        RValue::Closure {
                                            func: g_info.func.clone(),
                                            env: Vec::new(),
                                            env_shape: g_info.env_shape,
                                            kind: ClosureKind::Static,
                                            function_kind: g_info.function_kind,
                                        },
                                    );
                                    h_clone.locals[dst_l as usize].borrows = None;
                                }
                            }
                        }
                        crate::devirt::run_local(&mut h_clone);

                        let (new_env, new_env_shape, new_kind) = if !body_uses_env_param(&h_clone) {
                            let empty_shape =
                                envs.iter().position(|e| e.is_empty()).unwrap_or_else(|| {
                                    let id = envs.len();
                                    envs.push(Vec::new());
                                    id
                                }) as u32;
                            h_clone.env_shape = Some(empty_shape);
                            let single_exec = caller_is_init && !in_loop.contains(&call_bb);
                            let kind = if single_exec {
                                ClosureKind::Static
                            } else {
                                ClosureKind::Fresh
                            };
                            (Vec::new(), empty_shape, kind)
                        } else {
                            (factory.h_env_ops.clone(), factory.h_env_shape, ClosureKind::Fresh)
                        };

                        let mut f_clone = base_candidate.clone();
                        f_clone.name = f_spec_name.clone();
                        if let StmtKind::Assign(_, rv) = &mut f_clone.blocks[factory.clo_bb as usize]
                            .stmts[factory.clo_si]
                            .kind
                        {
                            *rv = RValue::Closure {
                                func: h_spec_name.clone(),
                                env: new_env,
                                env_shape: new_env_shape,
                                kind: new_kind,
                                function_kind: factory.h_fn_kind,
                            };
                        }
                        crate::fold::run(&mut f_clone, strings, ptr_bytes);

                        let h_pos = new_bodies.len();
                        new_by_name.insert(h_spec_name, h_pos);
                        new_bodies.push(h_clone);
                        let f_pos = new_bodies.len();
                        new_by_name.insert(f_spec_name.clone(), f_pos);
                        new_bodies.push(f_clone);

                        rewrites.push((loc, f_spec_name));
                        specialized_sites += 1;
                        did_case_b = true;
                    }
                }
            }

            // Pure Case A fallback when Case B did not trigger.
            if !did_case_b && let Some(mut f_clone) = folded_case_a {
                let cache_key = (bare_f.to_string(), scalar_key);
                if let Some(cached_name) = case_a_cache.get(&cache_key) {
                    rewrites.push((loc, cached_name.clone()));
                    specialized_sites += 1;
                } else {
                    let f_count = per_base.get(bare_f).copied().unwrap_or(0);
                    if total_clones < MAX_SPEC_CLONES && f_count < MAX_PER_BASE {
                        let f_spec_name = format!("{bare_f}.spec.{f_count}");
                        *per_base.entry(bare_f.to_string()).or_default() += 1;
                        total_clones += 1;
                        f_clone.name = f_spec_name.clone();
                        let f_pos = new_bodies.len();
                        new_by_name.insert(f_spec_name.clone(), f_pos);
                        new_bodies.push(f_clone);
                        case_a_cache.insert(cache_key, f_spec_name.clone());
                        rewrites.push((loc, f_spec_name));
                        specialized_sites += 1;
                    }
                }
            }
        }

        for (loc, target_name) in rewrites {
            match loc {
                CallSiteLoc::Stmt(bb, si) => {
                    match &mut bodies[caller_idx].blocks[bb as usize].stmts[si].kind {
                        StmtKind::Assign(_, RValue::Call { func, .. })
                        | StmtKind::Eval(RValue::Call { func, .. }) => {
                            *func = Callee::Static(target_name);
                        }
                        _ => {}
                    }
                }
                CallSiteLoc::Term(bb) => {
                    if let Term::Call { func, .. } = &mut bodies[caller_idx].blocks[bb as usize].term
                    {
                        *func = Callee::Static(target_name);
                    }
                }
            }
        }
    }

    bodies.extend(new_bodies);
    specialized_sites
}
