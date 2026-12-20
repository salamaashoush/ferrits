//! Constant-argument HOF and closure-factory specialization.
//!
//! Three complementary, strictly bounded specializations:
//!
//! - **Case A (Constant scalar controlling branch)**: when a callee `F` has a
//!   fixed parameter `p_i` that flows into a `Term::Switch` or `Term::If` and a
//!   call site passes a constant scalar (`Int | F64 | Bool | Str`, or a
//!   single-def `SumNew` over one), clones `F -> F.spec.N`, substitutes `p_i`,
//!   runs `fold::run` to prune dead arms (e.g., `dual(2, body)`), and rewrites
//!   the call site to `F.spec.N`.
//! - **Case B (Closure-factory specialization)**: when a factory `F` (or
//!   `F.spec.N`) returns a `ClosureKind::Fresh` closure `H` capturing a
//!   parameter `p_j` that the call site supplies as a known `ClosureKind::Static`,
//!   zero-capture `ClosureKind::Fresh`, or `ClosureKind::Adapter` closure `g`,
//!   clones `H -> H.spec.M` (preserving `fn_meta`), substitutes `Static` slots or
//!   devirtualizes `Fresh`/`Adapter` slots via `devirt_env_slot_calls`, runs
//!   `devirt::run_local` on `H.spec.M`, and shrinks `H.spec.M` to an empty env
//!   layout when no env loads remain. Each distinct factory call site gets its
//!   own `H.spec.M` clone, and non-init or looped call sites keep
//!   `ClosureKind::Fresh` so JavaScript `===` function identity is preserved.
//! - **Case C (Direct constant-env closure specialization in init bodies)**:
//!   when an init body directly constructs a non-loop `ClosureKind::Fresh` or
//!   `ClosureKind::Adapter` closure `H` flowing (through 0–2 outer adapters) into
//!   a single-write `Place::Global(g)` and capturing a known `Static`,
//!   zero-capture `Fresh`, or `Adapter`-over-(known `Static`/zero-capture `Fresh`)
//!   closure that `H` calls, specializes any inner adapter, `H`, and wrapping
//!   outer adapters with fresh env shapes so whole-program devirtualisation and
//!   inlining collapse the full chain.

use std::collections::BTreeMap;

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::mir::*;
use crate::ty::{FunctionKind, Repr, SumSlot, Ty};

const MAX_SPEC_CLONES: usize = 512;
const MAX_PER_BASE: usize = 128;
const MAX_SPEC_COST: usize = 256;
const MAX_BRANCH_SPEC_COST: usize = 1024;
const MAX_ADAPTER_CLOSURE_COST: usize = 512;
const MAX_VT_SPEC_COST: usize = 4096;

fn body_cost(body: &Body) -> usize {
    body.locals.len()
        + body.blocks.len()
        + body.blocks.iter().map(|b| b.stmts.len()).sum::<usize>()
}

fn is_vt_method_thunk(name: &str) -> bool {
    name.trim_start_matches('@').starts_with("vt.m.")
}

fn is_fn_adapter(name: &str) -> bool {
    name.trim_start_matches('@').starts_with("ts.fnadapt.")
}

fn is_bind_thunk(name: &str) -> bool {
    name.trim_start_matches('@').starts_with("ts.bind.")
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
        || (bare.starts_with("vt.") && !bare.starts_with("vt.m."))
}

fn spec_eligible_fn(body: &Body, idx: usize, cyclic: &[bool]) -> bool {
    let env_ok = match body.env_shape {
        None => true,
        Some(_) => {
            body.params.first() == Some(&0)
                && body.argc.is_none_or(|argc| argc != 0 && body.params.last() == Some(&argc))
        }
    };
    let max_cost = if is_vt_method_thunk(&body.name) && body.argc.is_some() {
        MAX_VT_SPEC_COST
    } else {
        MAX_BRANCH_SPEC_COST
    };
    !cyclic.get(idx).copied().unwrap_or(true)
        && !body.name.contains(".spec.")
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
        && env_ok
        && !body.blocks.is_empty()
        && !body.blocks.iter().any(|b| b.catches)
        && !is_internal_helper(&body.name)
        && body_cost(body) <= max_cost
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
    let max_cost = if is_fn_adapter(&body.name) || is_bind_thunk(&body.name) {
        MAX_ADAPTER_CLOSURE_COST
    } else {
        MAX_SPEC_COST
    };
    !cyclic.get(idx).copied().unwrap_or(true)
        && !body.name.contains(".spec.")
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
        && (!body.small || is_bind_thunk(&body.name))
        && body.env_shape.is_some()
        && !body.blocks.is_empty()
        && !body.blocks.iter().any(|b| b.catches)
        && !is_internal_helper(&body.name)
        && body_cost(body) <= max_cost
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

#[derive(Clone)]
struct KnownGlobalClosure {
    func: String,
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

    fn as_sum_const<'a>(&self, strings: &'a [String]) -> Option<crate::fold::SumConst<'a>> {
        match self {
            ScalarVal::Int(v) => Some(crate::fold::SumConst::Int(*v)),
            ScalarVal::F64(v) => Some(crate::fold::SumConst::F64(*v)),
            ScalarVal::Bool(v) => Some(crate::fold::SumConst::Bool(*v)),
            ScalarVal::Str(id) => {
                strings.get(*id as usize).map(|s| crate::fold::SumConst::Str(s.as_str()))
            }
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
        let mut is_param = vec![false; n];
        let mut def_count = vec![0u32; n];
        let mut def_stmt = vec![None; n];
        let mut entry_undef = vec![false; n];
        let mut real_count = vec![0u32; n];
        let mut real_stmt = vec![None; n];
        for &p in &body.params {
            is_param[p as usize] = true;
            def_count[p as usize] = 1;
        }
        for (bi, blk) in body.blocks.iter().enumerate() {
            let bb = bi as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                if let Some(w) = crate::mir::statement_effects(&st.kind).1 {
                    let wi = w as usize;
                    def_count[wi] = def_count[wi].saturating_add(1);
                    if def_count[wi] == 1 {
                        def_stmt[wi] = Some((bb, si));
                    } else {
                        def_stmt[wi] = None;
                    }
                    let is_entry_undef = bb == 0
                        && matches!(
                            &st.kind,
                            StmtKind::Assign(
                                Place::Local(_),
                                RValue::Use(Operand::Const(Const::Undef))
                            )
                        );
                    if is_entry_undef {
                        entry_undef[wi] = true;
                    } else {
                        real_count[wi] = real_count[wi].saturating_add(1);
                        if real_count[wi] == 1 {
                            real_stmt[wi] = Some((bb, si));
                        } else {
                            real_stmt[wi] = None;
                        }
                    }
                }
            }
            if let Some(w) = crate::mir::terminator_writes(&blk.term) {
                let wi = w as usize;
                def_count[wi] = def_count[wi].saturating_add(2);
                def_stmt[wi] = None;
                real_count[wi] = real_count[wi].saturating_add(2);
                real_stmt[wi] = None;
            }
        }
        // Ignore `bb0: _l = undefined` entry initialisers whenever `_l` has
        // one real definition that strictly dominates every reachable read.
        let mut candidates = Vec::new();
        for l in 0..n {
            if !is_param[l] && entry_undef[l] && real_count[l] == 1 && real_stmt[l].is_some() {
                candidates.push(l as LocalId);
            }
        }
        if !candidates.is_empty() {
            let idom = crate::mir::immediate_dominators(body);
            let mut dominated_ok = vec![true; n];
            for (bi, blk) in body.blocks.iter().enumerate() {
                let bb = bi as BlockId;
                if bb != 0 && idom.get(bi).copied().flatten().is_none() {
                    continue;
                }
                for (si, st) in blk.stmts.iter().enumerate() {
                    for r in crate::mir::statement_effects(&st.kind).0 {
                        let ri = r as usize;
                        if let Some((def_bb, def_si)) = real_stmt[ri]
                            && entry_undef[ri]
                            && real_count[ri] == 1
                        {
                            let ok = if def_bb == bb {
                                def_si < si
                            } else {
                                crate::mir::dominates(&idom, def_bb, bb)
                            };
                            if !ok {
                                dominated_ok[ri] = false;
                            }
                        }
                    }
                }
                for r in crate::mir::terminator_reads(&blk.term) {
                    let ri = r as usize;
                    if let Some((def_bb, _)) = real_stmt[ri]
                        && entry_undef[ri]
                        && real_count[ri] == 1
                    {
                        let ok = def_bb == bb || crate::mir::dominates(&idom, def_bb, bb);
                        if !ok {
                            dominated_ok[ri] = false;
                        }
                    }
                }
            }
            for l in candidates {
                let li = l as usize;
                if dominated_ok[li] {
                    def_count[li] = 1;
                    def_stmt[li] = real_stmt[li];
                }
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

fn count_global_writes(bodies: &[Body]) -> HashMap<String, usize> {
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
    writes
}

fn single_def_term_calls(body: &Body) -> Vec<Option<&Callee>> {
    let n = body.locals.len();
    let mut is_param = vec![false; n];
    let mut real_stmt_defs = vec![0u32; n];
    let mut term_defs = vec![0u32; n];
    let mut term_callee: Vec<Option<&Callee>> = vec![None; n];
    let mut term_bb: Vec<Option<BlockId>> = vec![None; n];
    let mut entry_undef = vec![false; n];
    for &p in &body.params {
        if (p as usize) < n {
            is_param[p as usize] = true;
        }
    }
    for (bi, blk) in body.blocks.iter().enumerate() {
        let bb = bi as BlockId;
        for st in &blk.stmts {
            if let Some(w) = crate::mir::statement_effects(&st.kind).1 {
                let wi = w as usize;
                if wi < n {
                    let is_entry_undef = bb == 0
                        && matches!(
                            &st.kind,
                            StmtKind::Assign(
                                Place::Local(_),
                                RValue::Use(Operand::Const(Const::Undef))
                            )
                        );
                    if is_entry_undef {
                        entry_undef[wi] = true;
                    } else {
                        real_stmt_defs[wi] = real_stmt_defs[wi].saturating_add(1);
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
    let mut need_dom = false;
    for l in 0..n {
        if is_param[l] || real_stmt_defs[l] != 0 || term_defs[l] != 1 {
            term_callee[l] = None;
        } else if entry_undef[l] && term_callee[l].is_some() {
            need_dom = true;
        }
    }
    if need_dom {
        let idom = crate::mir::immediate_dominators(body);
        for (bi, blk) in body.blocks.iter().enumerate() {
            let bb = bi as BlockId;
            if bb != 0 && idom.get(bi).copied().flatten().is_none() {
                continue;
            }
            for st in &blk.stmts {
                for r in crate::mir::statement_effects(&st.kind).0 {
                    let ri = r as usize;
                    if ri < n
                        && entry_undef[ri]
                        && let Some(def_bb) = term_bb[ri]
                        && (def_bb == bb || !crate::mir::dominates(&idom, def_bb, bb))
                    {
                        term_callee[ri] = None;
                    }
                }
            }
            for r in crate::mir::terminator_reads(&blk.term) {
                let ri = r as usize;
                if ri < n
                    && entry_undef[ri]
                    && let Some(def_bb) = term_bb[ri]
                    && (def_bb == bb || !crate::mir::dominates(&idom, def_bb, bb))
                {
                    term_callee[ri] = None;
                }
            }
        }
    }
    term_callee
}

fn unique_returned_closure_rec(
    bodies: &[Body],
    by_name: &HashMap<String, usize>,
    bid: usize,
    depth: u8,
    cache: &mut HashMap<usize, Option<String>>,
    visiting: &mut HashSet<usize>,
) -> Option<String> {
    if let Some(cached) = cache.get(&bid) {
        return cached.clone();
    }
    if depth >= 4 || !visiting.insert(bid) {
        return None;
    }
    let body = &bodies[bid];
    let res = (|| {
        if body.blocks.is_empty()
            || body.is_async
            || body.is_generator
            || body.returns_bits
            || body.coroutine.is_some()
        {
            return None;
        }
        let defs = SimpleDefs::compute(body);
        let term_calls = single_def_term_calls(body);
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
                    let func = if defs.def_count[l as usize] == 1
                        && let Some((dbb, dsi)) = defs.def_stmt[l as usize]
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
                            ) => func.clone(),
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
                    } else if let Some(
                        Callee::Static(c) | Callee::Lambda { func: c, .. },
                    ) = term_calls.get(l as usize).copied().flatten()
                    {
                        let &cid = by_name.get(c.trim_start_matches('@'))?;
                        unique_returned_closure_rec(bodies, by_name, cid, depth + 1, cache, visiting)?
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

fn collect_static_closure_globals(
    bodies: &[Body],
    by_name: &HashMap<String, usize>,
    writes: &HashMap<String, usize>,
) -> (HashMap<String, StaticGlobalInfo>, HashMap<String, KnownGlobalClosure>) {
    let mut static_out = HashMap::default();
    let mut known_out: HashMap<String, KnownGlobalClosure> = HashMap::default();
    let mut global_aliases: Vec<(String, String, usize, BlockId, usize)> = Vec::new();
    let mut ret_cache: HashMap<usize, Option<String>> = HashMap::default();
    let mut visiting: HashSet<usize> = HashSet::default();

    for (bi, body) in bodies.iter().enumerate() {
        if !(body.is_entry || body.is_module_init || body.lazy_init) || body.is_teardown {
            continue;
        }
        let defs = SimpleDefs::compute(body);
        let term_calls = single_def_term_calls(body);
        for (blk_idx, blk) in body.blocks.iter().enumerate() {
            let bb = blk_idx as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                let StmtKind::Assign(Place::Global(g), rv) = &st.kind else { continue };
                if writes.get(g) != Some(&1) {
                    continue;
                }
                let mut static_clo: Option<StaticClosureInfo> = None;
                let mut known_func: Option<String> = None;
                match rv {
                    RValue::Closure {
                        func,
                        env,
                        env_shape,
                        kind: ClosureKind::Static,
                        function_kind,
                    } if env.is_empty() => {
                        static_clo = Some(StaticClosureInfo {
                            func: func.clone(),
                            env_shape: *env_shape,
                            function_kind: *function_kind,
                        });
                        known_func = Some(func.clone());
                    }
                    RValue::Closure {
                        func,
                        kind: ClosureKind::Fresh | ClosureKind::Adapter,
                        ..
                    }
                    | RValue::Member { func, .. } => {
                        known_func = Some(func.clone());
                    }
                    RValue::Call {
                        func: Callee::Static(c) | Callee::Lambda { func: c, .. },
                        ..
                    } => {
                        if let Some(&cid) = by_name.get(c.trim_start_matches('@')) {
                            known_func = unique_returned_closure_rec(
                                bodies,
                                by_name,
                                cid,
                                0,
                                &mut ret_cache,
                                &mut visiting,
                            );
                        }
                    }
                    RValue::Load(Place::Global(src_g)) if writes.get(src_g) == Some(&1) => {
                        global_aliases.push((g.clone(), src_g.clone(), bi, bb, si));
                    }
                    RValue::Use(op) => {
                        let r = defs.resolve_copy(body, op.clone());
                        match r {
                            Operand::Copy(Place::Global(src_g))
                            | Operand::Move(Place::Global(src_g))
                                if writes.get(&src_g) == Some(&1) =>
                            {
                                global_aliases.push((g.clone(), src_g, bi, bb, si));
                            }
                            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                                if defs.def_count[l as usize] == 1
                                    && let Some((cb, ci)) = defs.def_stmt[l as usize]
                                {
                                    match &body.blocks[cb as usize].stmts[ci].kind {
                                        StmtKind::Assign(
                                            Place::Local(_),
                                            RValue::Closure {
                                                func,
                                                env,
                                                env_shape,
                                                kind: ClosureKind::Static,
                                                function_kind,
                                            },
                                        ) if env.is_empty() => {
                                            static_clo = Some(StaticClosureInfo {
                                                func: func.clone(),
                                                env_shape: *env_shape,
                                                function_kind: *function_kind,
                                            });
                                            known_func = Some(func.clone());
                                        }
                                        StmtKind::Assign(
                                            Place::Local(_),
                                            RValue::Closure {
                                                func,
                                                kind: ClosureKind::Fresh | ClosureKind::Adapter,
                                                ..
                                            }
                                            | RValue::Member { func, .. },
                                        ) => {
                                            known_func = Some(func.clone());
                                        }
                                        StmtKind::Assign(
                                            Place::Local(_),
                                            RValue::Call {
                                                func:
                                                    Callee::Static(c)
                                                    | Callee::Lambda { func: c, .. },
                                                ..
                                            },
                                        ) => {
                                            if let Some(&cid) =
                                                by_name.get(c.trim_start_matches('@'))
                                            {
                                                known_func = unique_returned_closure_rec(
                                                    bodies,
                                                    by_name,
                                                    cid,
                                                    0,
                                                    &mut ret_cache,
                                                    &mut visiting,
                                                );
                                            }
                                        }
                                        StmtKind::Assign(
                                            Place::Local(_),
                                            RValue::Load(Place::Global(src_g)),
                                        ) if writes.get(src_g) == Some(&1) => {
                                            global_aliases.push((
                                                g.clone(),
                                                src_g.clone(),
                                                bi,
                                                bb,
                                                si,
                                            ));
                                        }
                                        _ => {}
                                    }
                                } else if let Some(
                                    Callee::Static(c) | Callee::Lambda { func: c, .. },
                                ) = term_calls.get(l as usize).copied().flatten()
                                    && let Some(&cid) = by_name.get(c.trim_start_matches('@'))
                                {
                                    known_func = unique_returned_closure_rec(
                                        bodies,
                                        by_name,
                                        cid,
                                        0,
                                        &mut ret_cache,
                                        &mut visiting,
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                    _ => {}
                }
                if let Some(closure) = static_clo {
                    static_out.insert(
                        g.clone(),
                        StaticGlobalInfo { closure, def_body: bi, def_bb: bb, def_si: si },
                    );
                }
                if let Some(func) = known_func {
                    known_out.insert(
                        g.clone(),
                        KnownGlobalClosure { func, def_body: bi, def_bb: bb, def_si: si },
                    );
                }
            }
            if let Term::Call {
                func: Callee::Static(c) | Callee::Lambda { func: c, .. },
                dest: Some(Place::Global(g)),
                ..
            } = &blk.term
                && writes.get(g) == Some(&1)
                && let Some(&cid) = by_name.get(c.trim_start_matches('@'))
                && let Some(func) = unique_returned_closure_rec(
                    bodies,
                    by_name,
                    cid,
                    0,
                    &mut ret_cache,
                    &mut visiting,
                )
            {
                known_out.insert(
                    g.clone(),
                    KnownGlobalClosure {
                        func,
                        def_body: bi,
                        def_bb: bb,
                        def_si: blk.stmts.len(),
                    },
                );
            }
        }
    }
    for _ in 0..8 {
        let mut grew = false;
        for (dst_g, src_g, bi, bb, si) in &global_aliases {
            if !static_out.contains_key(dst_g)
                && let Some(src_info) = static_out.get(src_g)
            {
                let closure = src_info.closure.clone();
                static_out.insert(
                    dst_g.clone(),
                    StaticGlobalInfo { closure, def_body: *bi, def_bb: *bb, def_si: *si },
                );
                grew = true;
            }
            if !known_out.contains_key(dst_g)
                && let Some(src_info) = known_out.get(src_g)
            {
                let func = src_info.func.clone();
                known_out.insert(
                    dst_g.clone(),
                    KnownGlobalClosure { func, def_body: *bi, def_bb: *bb, def_si: *si },
                );
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    (static_out, known_out)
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

    let is_lambda = body.env_shape.is_some();
    body.params
        .iter()
        .enumerate()
        .map(|(pidx, &p)| {
            if is_lambda && pidx == 0 {
                return false;
            }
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
                            RValue::Call {
                                func:
                                    Callee::Runtime(
                                        "ts_str_eq" | "ts_sum_eq" | "ts_sum_eq_num" | "ts_sum_eq_str",
                                    ),
                                args,
                            } => args.iter().any(|a| a.local().is_some_and(|l| tainted.contains(&l))),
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

#[derive(Clone)]
enum KnownClosureArg {
    Static(StaticClosureInfo),
    /// Zero-capture `ClosureKind::Fresh`: devirtualizable via
    /// `devirt_env_slot_calls` while preserving `ClosureKind::Fresh` at its
    /// allocation site so JS `===` pointer identity stays intact.
    Fresh { func: String },
    Adapter { func: String },
}

fn resolve_static_closure_info(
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
    match resolved {
        Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)) => {
            let info = const_globals.get(&g)?;
            if info.def_body != caller_idx {
                return Some(info.closure.clone());
            }
            let dominates_call = (info.def_bb == call_bb && info.def_si < call_si)
                || (info.def_bb != call_bb && crate::mir::dominates(idom, info.def_bb, call_bb));
            dominates_call.then(|| info.closure.clone())
        }
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            if defs.def_count[l as usize] != 1 {
                return None;
            }
            let (dbb, dsi) = defs.def_stmt[l as usize]?;
            match &caller.blocks[dbb as usize].stmts[dsi].kind {
                StmtKind::Assign(
                    Place::Local(_),
                    RValue::Closure {
                        func,
                        env,
                        env_shape,
                        kind: ClosureKind::Static,
                        function_kind,
                    },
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
                        || (info.def_bb != call_bb
                            && crate::mir::dominates(idom, info.def_bb, call_bb));
                    dominates_call.then(|| info.closure.clone())
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn resolve_known_global_closure(
    caller: &Body,
    caller_idx: usize,
    defs: &SimpleDefs,
    idom: &[Option<BlockId>],
    known_globals: &HashMap<String, KnownGlobalClosure>,
    arg: &Operand,
    call_at: (BlockId, usize),
) -> Option<String> {
    let (call_bb, call_si) = call_at;
    let resolved = defs.resolve_copy(caller, arg.clone());
    let global_name: &str = match &resolved {
        Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)) => g.as_str(),
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            if defs.def_count[*l as usize] != 1 {
                return None;
            }
            let (dbb, dsi) = defs.def_stmt[*l as usize]?;
            let StmtKind::Assign(Place::Local(_), RValue::Load(Place::Global(g))) =
                &caller.blocks[dbb as usize].stmts[dsi].kind
            else {
                return None;
            };
            g.as_str()
        }
        _ => return None,
    };
    let info = known_globals.get(global_name)?;
    if info.def_body != caller_idx {
        return Some(info.func.clone());
    }
    let dominates_call = (info.def_bb == call_bb && info.def_si < call_si)
        || (info.def_bb != call_bb && crate::mir::dominates(idom, info.def_bb, call_bb));
    dominates_call.then(|| info.func.clone())
}

fn resolve_closure_arg(
    caller: &Body,
    caller_idx: usize,
    defs: &SimpleDefs,
    idom: &[Option<BlockId>],
    const_globals: &HashMap<String, StaticGlobalInfo>,
    known_globals: &HashMap<String, KnownGlobalClosure>,
    arg: &Operand,
    call_at: (BlockId, usize),
) -> Option<KnownClosureArg> {
    if let Some(info) =
        resolve_static_closure_info(caller, caller_idx, defs, idom, const_globals, arg, call_at)
    {
        return Some(KnownClosureArg::Static(info));
    }
    if let Some(func) =
        resolve_known_global_closure(caller, caller_idx, defs, idom, known_globals, arg, call_at)
    {
        return Some(KnownClosureArg::Adapter { func });
    }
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
            RValue::Closure { func, env, kind: ClosureKind::Fresh, .. },
        ) if env.is_empty() => Some(KnownClosureArg::Fresh { func: func.clone() }),
        StmtKind::Assign(
            Place::Local(_),
            RValue::Closure { func, kind: ClosureKind::Adapter, .. },
        ) => Some(KnownClosureArg::Adapter { func: func.clone() }),
        _ => None,
    }
}

struct OuterAdapter {
    bb: BlockId,
    si: usize,
    func: String,
    env_op: Operand,
    env_shape: u32,
    fn_kind: FunctionKind,
}

struct FactoryReturn {
    clo_bb: BlockId,
    clo_si: usize,
    h_name: String,
    h_env_ops: Vec<Operand>,
    h_env_shape: u32,
    h_fn_kind: FunctionKind,
    /// Single-slot `ClosureKind::Adapter` wrappers peeled around `h`, ordered
    /// innermost-first (e.g., `ts.fnadapt.80[closure lambda.18705[body]]`).
    outer_adapters: Vec<OuterAdapter>,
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
    let mut clo_l = returned_clo?;
    // Peel outer single-slot `ClosureKind::Adapter` wrappers around the
    // factory's `ClosureKind::Fresh` closure (e.g., `Function.dual` returning
    // `ts.fnadapt.80[closure lambda.18705[body]]`).
    let mut outer_adapters: Vec<OuterAdapter> = Vec::new();
    for _ in 0..2 {
        if defs.def_count[clo_l as usize] != 1 {
            return None;
        }
        let (bb, si) = defs.def_stmt[clo_l as usize]?;
        if let StmtKind::Assign(
            Place::Local(_),
            RValue::Closure {
                func,
                env,
                env_shape,
                kind: ClosureKind::Adapter,
                function_kind,
            },
        ) = &body.blocks[bb as usize].stmts[si].kind
            && env.len() == 1
        {
            let inner = defs.resolve_copy(body, env[0].clone());
            let (Operand::Copy(Place::Local(inner_l)) | Operand::Move(Place::Local(inner_l))) =
                inner
            else {
                return None;
            };
            outer_adapters.push(OuterAdapter {
                bb,
                si,
                func: func.clone(),
                env_op: env[0].clone(),
                env_shape: *env_shape,
                fn_kind: *function_kind,
            });
            clo_l = inner_l;
        } else {
            break;
        }
    }
    outer_adapters.reverse();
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

    let is_lambda = body.env_shape.is_some();
    let mut param_captures = Vec::new();
    for (k, op) in h_env_ops.iter().enumerate() {
        let r = defs.resolve_copy(body, op.clone());
        if let Operand::Copy(Place::Local(pl)) | Operand::Move(Place::Local(pl)) = r
            && defs.def_count[pl as usize] == 1
            && defs.def_stmt[pl as usize].is_none()
            && let Some(pidx) = body.params.iter().position(|&p| p == pl)
            && !(is_lambda && pidx == 0)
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
        outer_adapters,
        param_captures,
    })
}

fn lambda_expected_args(body: &Body) -> Option<usize> {
    if body.env_shape.is_none() || body.params.first() != Some(&0) {
        return None;
    }
    if let Some(argc) = body.argc {
        if argc == 0 || body.params.last() != Some(&argc) {
            return None;
        }
        body.params.len().checked_sub(1)
    } else {
        Some(body.params.len())
    }
}

fn simple_op_ll(body: &Body, op: &Operand) -> Option<&'static str> {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            let d = body.locals.get(*l as usize)?;
            Some(if d.boxed { "ptr" } else { d.ty.ll_repr(d.repr) })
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

fn lambda_call_abi_matches(
    caller: &Body,
    args: &[Operand],
    dest: Option<&Place>,
    callee: &Body,
) -> bool {
    if callee.env_shape.is_none()
        || callee.coroutine.is_some()
        || callee.is_entry
        || callee.is_worker
        || callee.is_teardown
        || callee.returns_bits
    {
        return false;
    }
    let Some(expected) = lambda_expected_args(callee) else {
        return false;
    };
    if args.is_empty() || args.len() != expected {
        return false;
    }
    let mut target_params: Vec<&'static str> = callee
        .params
        .iter()
        .skip(1)
        .map(|&p| {
            let d = &callee.locals[p as usize];
            if callee.argc == Some(p) {
                "i64"
            } else if d.ty.is_num() {
                "double"
            } else if d.boxed || d.cell || d.ty == Ty::Void {
                "ptr"
            } else {
                d.ty.ll_repr(callee.repr_of(p))
            }
        })
        .collect();
    if callee.argc.is_none() {
        target_params.push("i64");
    }
    if target_params.len() != args.len() {
        return false;
    }
    let last = args.len() - 1;
    for (i, (arg, &want)) in args.iter().zip(&target_params).enumerate() {
        let Some(ll) = simple_op_ll(caller, arg) else {
            return false;
        };
        let got = if i == last {
            "i64"
        } else if ll == "i64" {
            "double"
        } else if ll == "void" {
            "ptr"
        } else {
            ll
        };
        if got != want {
            return false;
        }
    }
    let target_ret = if callee.ret.0.is_num() {
        "double"
    } else {
        callee.ret.0.ll_ret_repr(callee.ret.1)
    };
    let call_ret = match dest {
        None => "void",
        Some(Place::Local(d)) => {
            let Some(dd) = caller.locals.get(*d as usize) else {
                return false;
            };
            if dd.ty.is_num() { "double" } else { dd.ty.ll_ret() }
        }
        Some(_) => return false,
    };
    call_ret == target_ret
}

fn single_def_env_slot_locals(h_body: &Body, env_shape: u32, slot: u32) -> HashSet<LocalId> {
    let defs = SimpleDefs::compute(h_body);
    let mut loaded: HashSet<LocalId> = HashSet::default();
    for (li, &cnt) in defs.def_count.iter().enumerate() {
        if cnt != 1 {
            continue;
        }
        let Some((bb, si)) = defs.def_stmt[li] else { continue };
        if let StmtKind::Assign(
            Place::Local(dst),
            RValue::Load(Place::Field { base: 0, index, owner: FieldOwner::Env(es) }),
        ) = &h_body.blocks[bb as usize].stmts[si].kind
            && *es == env_shape
            && *index == slot
        {
            let dd = &h_body.locals[*dst as usize];
            if !dd.boxed && !dd.cell && matches!(dd.ty.inner(), Ty::Fn(_)) {
                loaded.insert(*dst);
            }
        }
    }
    if loaded.is_empty() {
        return loaded;
    }
    for _ in 0..6 {
        let mut grew = false;
        for (li, &cnt) in defs.def_count.iter().enumerate() {
            let l = li as LocalId;
            if cnt != 1 || loaded.contains(&l) {
                continue;
            }
            let Some((bb, si)) = defs.def_stmt[li] else { continue };
            if let StmtKind::Assign(
                Place::Local(_),
                RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)))
                | RValue::Load(Place::Local(s)),
            ) = &h_body.blocks[bb as usize].stmts[si].kind
                && loaded.contains(s)
            {
                loaded.insert(l);
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    loaded
}

fn adapter_target_compatible(h_body: &Body, env_shape: u32, slot: u32, target: &Body) -> bool {
    let loaded = single_def_env_slot_locals(h_body, env_shape, slot);
    if loaded.is_empty() {
        return false;
    }
    let mut saw_call = false;
    for blk in &h_body.blocks {
        for st in &blk.stmts {
            let call = match &st.kind {
                StmtKind::Assign(
                    dest,
                    RValue::Call {
                        func: Callee::Closure(op) | Callee::Lambda { closure: op, .. },
                        args,
                    },
                ) => Some((op, args.as_slice(), Some(dest))),
                StmtKind::Eval(RValue::Call {
                    func: Callee::Closure(op) | Callee::Lambda { closure: op, .. },
                    args,
                }) => Some((op, args.as_slice(), None)),
                _ => None,
            };
            if let Some((op, args, dest)) = call
                && op.local().is_some_and(|l| loaded.contains(&l))
            {
                if !lambda_call_abi_matches(h_body, args, dest, target) {
                    return false;
                }
                saw_call = true;
            }
        }
        if let Term::Call {
            func: Callee::Closure(op) | Callee::Lambda { closure: op, .. },
            args,
            dest,
            ..
        } = &blk.term
            && op.local().is_some_and(|l| loaded.contains(&l))
        {
            if !lambda_call_abi_matches(h_body, args, dest.as_ref(), target) {
                return false;
            }
            saw_call = true;
        }
    }
    saw_call
}

/// Returns true if at least one call on `env[slot]` in `h_body` is still an
/// indirect `Callee::Closure` or a `Callee::Lambda` pointing at a different
/// symbol than `target_bare` (e.g. an unspecialized base before `.spec.N`).
fn env_slot_calls_need_retarget(
    h_body: &Body,
    env_shape: u32,
    slot: u32,
    target_bare: &str,
) -> bool {
    let loaded = single_def_env_slot_locals(h_body, env_shape, slot);
    if loaded.is_empty() {
        return false;
    }
    let callee_needs = |callee: &Callee| -> bool {
        match callee {
            Callee::Closure(op) => op.local().is_some_and(|l| loaded.contains(&l)),
            Callee::Lambda { func, closure: op } => {
                op.local().is_some_and(|l| loaded.contains(&l))
                    && func.trim_start_matches('@') != target_bare
            }
            _ => false,
        }
    };
    h_body.blocks.iter().any(|blk| {
        matches!(&blk.term, Term::Call { func, .. } if callee_needs(func))
            || blk.stmts.iter().any(|st| {
                matches!(
                    &st.kind,
                    StmtKind::Assign(_, RValue::Call { func, .. })
                        | StmtKind::Eval(RValue::Call { func, .. })
                        if callee_needs(func)
                )
            })
    })
}

fn devirt_env_slot_calls(h_body: &mut Body, env_shape: u32, slot: u32, target_func: &str) {
    let loaded = single_def_env_slot_locals(h_body, env_shape, slot);
    if loaded.is_empty() {
        return;
    }
    let rewrite = |func: &mut Callee| match func {
        Callee::Closure(op) if op.local().is_some_and(|l| loaded.contains(&l)) => {
            *func = Callee::Lambda {
                func: target_func.to_string(),
                closure: op.clone(),
            };
        }
        Callee::Lambda { func: old, closure: op }
            if op.local().is_some_and(|l| loaded.contains(&l)) =>
        {
            *old = target_func.to_string();
        }
        _ => {}
    };
    for blk in &mut h_body.blocks {
        for st in &mut blk.stmts {
            match &mut st.kind {
                StmtKind::Assign(_, RValue::Call { func, .. })
                | StmtKind::Eval(RValue::Call { func, .. }) => rewrite(func),
                _ => {}
            }
        }
        if let Term::Call { func, .. } = &mut blk.term {
            rewrite(func);
        }
    }
}

fn rewrite_env_shape_in_body(body: &mut Body, old_shape: u32, new_shape: u32) {
    for blk in &mut body.blocks {
        for st in &mut blk.stmts {
            if let StmtKind::Assign(
                _,
                RValue::Load(Place::Field { base: 0, owner: FieldOwner::Env(es), .. }),
            ) = &mut st.kind
                && *es == old_shape
            {
                *es = new_shape;
            }
        }
    }
}

/// Returns true if `h_body` loads `FieldOwner::Env(env_shape)` slot `slot` into
/// a non-boxed/cell `Ty::Fn` local that reaches a `Callee::Closure` or
/// `Callee::Lambda` call.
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
        matches!(
            &blk.term,
            Term::Call { func: Callee::Closure(op) | Callee::Lambda { closure: op, .. }, .. }
                if op.local().is_some_and(|l| loaded.contains(&l))
        ) || blk.stmts.iter().any(|st| {
            matches!(
                &st.kind,
                StmtKind::Assign(
                    _,
                    RValue::Call {
                        func: Callee::Closure(op) | Callee::Lambda { closure: op, .. },
                        ..
                    }
                ) | StmtKind::Eval(RValue::Call {
                    func: Callee::Closure(op) | Callee::Lambda { closure: op, .. },
                    ..
                }) if op.local().is_some_and(|l| loaded.contains(&l))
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

fn scalar_as_f64(v: &ScalarVal) -> Option<f64> {
    match v {
        ScalarVal::F64(bits) => Some(f64::from_bits(*bits)),
        ScalarVal::Int(n) => Some(*n as f64),
        _ => None,
    }
}

fn fold_sum_eq_in_body(body: &mut Body, strings: &[String]) {
    let defs = SimpleDefs::compute(body);
    let mut sum_consts: HashMap<LocalId, (u8, SumSlot, ScalarVal)> = HashMap::default();
    for (li, &cnt) in defs.def_count.iter().enumerate() {
        if cnt != 1 {
            continue;
        }
        let Some((bb, si)) = defs.def_stmt[li] else { continue };
        if let StmtKind::Assign(
            Place::Local(dst),
            RValue::SumNew { tag, slot, value, desc: None, .. },
        ) = &body.blocks[bb as usize].stmts[si].kind
        {
            let val = match defs.resolve_copy(body, value.clone()) {
                Operand::Const(Const::Int(v)) => ScalarVal::Int(v),
                Operand::Const(Const::F64(v)) => ScalarVal::F64(v),
                Operand::Const(Const::Bool(v)) => ScalarVal::Bool(v),
                Operand::Const(Const::Str(v)) => ScalarVal::Str(v),
                _ => continue,
            };
            sum_consts.insert(*dst, (*tag, *slot, val));
        }
    }
    if sum_consts.is_empty() {
        return;
    }
    let resolve_sum = |op: &Operand| -> Option<(u8, SumSlot, ScalarVal)> {
        let r = defs.resolve_copy(body, op.clone());
        let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = r else {
            return None;
        };
        sum_consts.get(&l).cloned()
    };
    let resolve_int = |op: &Operand| -> Option<i64> {
        match defs.resolve_copy(body, op.clone()) {
            Operand::Const(Const::Int(v)) => Some(v),
            _ => None,
        }
    };
    let mut replacements: Vec<(usize, usize, bool)> = Vec::new();
    for (bi, blk) in body.blocks.iter().enumerate() {
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(_), RValue::Call { func: Callee::Runtime(name), args }) =
                &st.kind
            else {
                continue;
            };
            let folded = match (*name, args.as_slice()) {
                ("ts_sum_eq", [a, b, sa, sb, mode]) => {
                    if let (Some(va), Some(vb), Some(sa), Some(sb), Some(mode)) = (
                        resolve_sum(a),
                        resolve_sum(b),
                        resolve_int(sa),
                        resolve_int(sb),
                        resolve_int(mode),
                    ) && let (Some(ca), Some(cb)) =
                        (va.2.as_sum_const(strings), vb.2.as_sum_const(strings))
                    {
                        crate::fold::eval_const_sum_eq((va.0, va.1, ca), (vb.0, vb.1, cb), sa, sb, mode)
                    } else {
                        None
                    }
                }
                ("ts_sum_eq_num", [u, d, tag]) => {
                    if let (Some(vu), Some(tag)) = (resolve_sum(u), resolve_int(tag)) {
                        let d_val = match defs.resolve_copy(body, d.clone()) {
                            Operand::Const(Const::F64(bits)) => Some(f64::from_bits(bits)),
                            Operand::Const(Const::Int(v)) => Some(v as f64),
                            _ => None,
                        };
                        if vu.0 as i64 != tag {
                            Some(false)
                        } else if let (Some(p), Some(q)) = (scalar_as_f64(&vu.2), d_val) {
                            Some(p == q)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                ("ts_sum_eq_str", [u, s, tag]) => {
                    if let (Some(vu), Some(tag)) = (resolve_sum(u), resolve_int(tag))
                        && let Operand::Const(Const::Str(s_id)) = defs.resolve_copy(body, s.clone())
                    {
                        if vu.0 as i64 != tag {
                            Some(false)
                        } else if let ScalarVal::Str(u_id) = vu.2 {
                            strings
                                .get(u_id as usize)
                                .zip(strings.get(s_id as usize))
                                .map(|(a, b)| a == b)
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                }
                _ => None,
            };
            if let Some(res) = folded {
                replacements.push((bi, si, res));
            }
        }
    }
    for (bi, si, res) in replacements {
        if let StmtKind::Assign(_, rv) = &mut body.blocks[bi].stmts[si].kind {
            *rv = RValue::Use(Operand::Const(Const::Bool(res)));
        }
    }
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
    fold_sum_eq_in_body(body, strings);
    crate::fold::run(body, strings, ptr_bytes);
    if crate::inline::fold_const_array_pushes(body) {
        crate::fold::run(body, strings, ptr_bytes);
    }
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum SiteKind {
    Static,
    Lambda,
    ClosureToLambda,
}

fn is_entry_init(body: &Body) -> bool {
    body.is_entry || body.name == "ts.init.file.0" || body.name.starts_with("ts.init.file.0.")
}

fn prioritize_callers(bodies: &[Body]) -> Vec<usize> {
    let by_name: HashMap<&str, usize> = bodies
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.trim_start_matches('@'), i))
        .collect();

    // Seed entry globals from `is_entry_init` bodies and any closures directly
    // constructed inside them (e.g., `Effect.gen(function*() { ... })`).
    let mut entry_bodies: HashSet<usize> = HashSet::default();
    for (i, body) in bodies.iter().enumerate() {
        if is_entry_init(body) {
            entry_bodies.insert(i);
            for blk in &body.blocks {
                for st in &blk.stmts {
                    if let StmtKind::Assign(_, RValue::Closure { func, .. }) = &st.kind
                        && let Some(&ci) = by_name.get(func.trim_start_matches('@'))
                    {
                        entry_bodies.insert(ci);
                    }
                }
            }
        }
    }

    let mut entry_globals: HashSet<String> = HashSet::default();
    let mut runtime_globals: HashSet<String> = HashSet::default();
    let mut init_info: Vec<(usize, Vec<String>, Vec<String>)> = Vec::new();
    for (i, body) in bodies.iter().enumerate() {
        if body.is_teardown {
            continue;
        }
        let is_init = body.is_module_init || body.lazy_init;
        if is_init {
            let mut loads = Vec::new();
            let mut stores = Vec::new();
            for blk in &body.blocks {
                for st in &blk.stmts {
                    match &st.kind {
                        StmtKind::Assign(Place::Global(g), rv) => {
                            stores.push(g.clone());
                            if let RValue::Load(Place::Global(src)) = rv {
                                loads.push(src.clone());
                            }
                        }
                        StmtKind::Assign(_, RValue::Load(Place::Global(g))) => {
                            loads.push(g.clone());
                        }
                        _ => {}
                    }
                }
            }
            if !stores.is_empty() {
                init_info.push((i, loads, stores));
            }
        }
        let in_entry = entry_bodies.contains(&i);
        let in_runtime = !is_init && !is_internal_helper(&body.name);
        if in_entry || in_runtime {
            for blk in &body.blocks {
                for st in &blk.stmts {
                    if let StmtKind::Assign(_, RValue::Load(Place::Global(g))) = &st.kind {
                        if in_entry {
                            entry_globals.insert(g.clone());
                        }
                        if in_runtime {
                            runtime_globals.insert(g.clone());
                        }
                    }
                }
            }
        }
    }

    // Transitively expand both global sets backwards through re-export / init
    // chains (e.g., `@g.map.10 -> @g.map.7`, `@g.get -> @g.getUnsafe`).
    let expand_globals = |set: &mut HashSet<String>| {
        for _ in 0..8 {
            let mut grew = false;
            for (_, loads, stores) in &init_info {
                if stores.iter().any(|s| set.contains(s)) {
                    for l in loads {
                        if set.insert(l.clone()) {
                            grew = true;
                        }
                    }
                }
            }
            if !grew {
                break;
            }
        }
    };
    expand_globals(&mut entry_globals);
    expand_globals(&mut runtime_globals);

    let mut entry_init_set: HashSet<usize> = HashSet::default();
    let mut runtime_init_set: HashSet<usize> = HashSet::default();
    for (i, _, stores) in &init_info {
        if stores.iter().any(|s| entry_globals.contains(s)) {
            entry_init_set.insert(*i);
        } else if stores.iter().any(|s| runtime_globals.contains(s)) {
            runtime_init_set.insert(*i);
        }
    }

    let mut tier0 = Vec::new();
    let mut tier1 = Vec::new();
    let mut tier2 = Vec::new();
    for (i, body) in bodies.iter().enumerate() {
        if is_entry_init(body) || entry_init_set.contains(&i) {
            tier0.push(i);
        } else if runtime_init_set.contains(&i) {
            tier1.push(i);
        } else {
            tier2.push(i);
        }
    }
    tier0.extend(tier1);
    tier0.extend(tier2);
    tier0
}

fn static_vt_arg0_rc_ok(caller: &Body, callee: &Body, args: &[Operand]) -> bool {
    let Some(&p0) = callee.params.first() else { return true };
    let Some(arg0) = args.first() else { return true };
    let want = &callee.locals[p0 as usize];
    if !crate::mir::rc_managed(&want.ty) {
        return true;
    }
    if let Operand::Copy(Place::Local(a)) | Operand::Move(Place::Local(a)) = arg0 {
        let Some(got) = caller.locals.get(*a as usize) else { return false };
        if !crate::mir::rc_managed(&got.ty)
            && !matches!((&got.ty, &want.ty), (Ty::Null | Ty::Undef, Ty::Opt(..)))
        {
            return false;
        }
    }
    true
}

struct SpecCtx<'a> {
    bodies: &'a [Body],
    by_name: &'a HashMap<String, usize>,
    cyclic: &'a [bool],
    envs: &'a mut Vec<Vec<EnvSlot>>,
    fn_meta: &'a mut BTreeMap<String, crate::build::FnMeta>,
    per_base: &'a mut HashMap<String, usize>,
    per_base_closure: &'a mut HashMap<String, usize>,
    total_clones: &'a mut usize,
    max_clones: usize,
    new_bodies: &'a mut Vec<Body>,
    new_by_name: &'a mut HashMap<String, usize>,
}

#[derive(Clone, Copy)]
enum TargetBody {
    Orig(usize),
    New(usize),
}

fn specialize_single_adapter(
    ctx: &mut SpecCtx<'_>,
    adapter: &OuterAdapter,
    target_name: &str,
    target_body: TargetBody,
) -> Option<(String, usize, RValue)> {
    let bare_a = adapter.func.trim_start_matches('@');
    let a_count = ctx.per_base_closure.get(bare_a).copied().unwrap_or(0);
    if *ctx.total_clones >= ctx.max_clones || a_count >= MAX_PER_BASE {
        return None;
    }
    let &a_idx = ctx.by_name.get(bare_a)?;
    if !spec_eligible_closure(&ctx.bodies[a_idx], a_idx, ctx.cyclic)
        || ctx.bodies[a_idx].env_shape != Some(adapter.env_shape)
    {
        return None;
    }
    let a_env_slots = ctx.envs.get(adapter.env_shape as usize).cloned()?;
    if a_env_slots.len() != 1
        || a_env_slots[0].cell
        || !closure_calls_env_slot(&ctx.bodies[a_idx], adapter.env_shape, 0)
    {
        return None;
    }
    let tgt = match target_body {
        TargetBody::Orig(i) => &ctx.bodies[i],
        TargetBody::New(i) => &ctx.new_bodies[i],
    };
    if !adapter_target_compatible(&ctx.bodies[a_idx], adapter.env_shape, 0, tgt)
        || !env_slot_calls_need_retarget(
            &ctx.bodies[a_idx],
            adapter.env_shape,
            0,
            target_name.trim_start_matches('@'),
        )
    {
        return None;
    }
    let a_id = *ctx.per_base.get(bare_a).unwrap_or(&0);
    let a_spec_name = format!("{bare_a}.spec.{a_id}");
    *ctx.per_base.entry(bare_a.to_string()).or_default() += 1;
    *ctx.per_base_closure.entry(bare_a.to_string()).or_default() += 1;
    *ctx.total_clones += 1;
    if let Some(meta) = ctx.fn_meta.get(bare_a).cloned() {
        ctx.fn_meta.insert(a_spec_name.clone(), meta);
    }
    let mut a_clone = ctx.bodies[a_idx].clone();
    a_clone.name = a_spec_name.clone();
    a_clone.small = false;
    devirt_env_slot_calls(&mut a_clone, adapter.env_shape, 0, target_name);
    let a_fresh_shape = ctx.envs.len() as u32;
    ctx.envs.push(a_env_slots);
    rewrite_env_shape_in_body(&mut a_clone, adapter.env_shape, a_fresh_shape);
    a_clone.env_shape = Some(a_fresh_shape);
    let rv = RValue::Closure {
        func: a_spec_name.clone(),
        env: vec![adapter.env_op.clone()],
        env_shape: a_fresh_shape,
        kind: ClosureKind::Adapter,
        function_kind: adapter.fn_kind,
    };
    let a_pos = ctx.new_bodies.len();
    ctx.new_by_name.insert(a_spec_name.clone(), a_pos);
    ctx.new_bodies.push(a_clone);
    Some((a_spec_name, a_pos, rv))
}

/// Specializes a chain of single-slot `ClosureKind::Adapter` wrappers (ordered
/// innermost-first) around a newly created closure clone, giving each adapter a
/// fresh env shape and devirtualized inner call. Returns `(bb, si, new_rv)`
/// rewrites for the enclosing body.
fn specialize_outer_adapters(
    ctx: &mut SpecCtx<'_>,
    outer_adapters: &[OuterAdapter],
    init_target_name: String,
    init_target_pos: usize,
) -> Vec<(BlockId, usize, RValue)> {
    let mut rewrites = Vec::new();
    let mut cur_target_name = init_target_name;
    let mut cur_target_pos = init_target_pos;
    for outer in outer_adapters {
        if let Some((a_spec_name, a_pos, rv)) = specialize_single_adapter(
            ctx,
            outer,
            &cur_target_name,
            TargetBody::New(cur_target_pos),
        ) {
            rewrites.push((outer.bb, outer.si, rv));
            cur_target_name = a_spec_name;
            cur_target_pos = a_pos;
        } else {
            break;
        }
    }
    rewrites
}

struct CaseCCandidate {
    clo_bb: BlockId,
    clo_si: usize,
    h_name: String,
    h_env_ops: Vec<Operand>,
    h_env_shape: u32,
    h_kind: ClosureKind,
    h_fn_kind: FunctionKind,
    /// Innermost-first single-slot outer adapters wrapping `H`.
    outer_adapters: Vec<OuterAdapter>,
}

enum CaseCSlotPlan {
    Static(StaticClosureInfo),
    Devirt { func: String },
    InnerAdapter {
        adapter: OuterAdapter,
        b_func: String,
        b_idx: usize,
    },
}

enum CaseCResolvedSlot {
    Static(StaticClosureInfo),
    Devirt(String),
}

fn is_peelable_inner_closure(
    body: &Body,
    defs: &SimpleDefs,
    in_loop: &HashSet<BlockId>,
    l: LocalId,
) -> bool {
    if defs.def_count[l as usize] != 1 {
        return false;
    }
    let Some((bb, si)) = defs.def_stmt[l as usize] else { return false };
    if in_loop.contains(&bb) {
        return false;
    }
    matches!(
        &body.blocks[bb as usize].stmts[si].kind,
        StmtKind::Assign(
            Place::Local(_),
            RValue::Closure {
                env,
                kind: ClosureKind::Fresh | ClosureKind::Adapter,
                ..
            },
        ) if !env.is_empty()
    )
}

fn inspect_case_c_global_store(
    caller: &Body,
    defs: &SimpleDefs,
    in_loop: &HashSet<BlockId>,
    store_bb: BlockId,
    store_si: usize,
) -> Option<CaseCCandidate> {
    let StmtKind::Assign(Place::Global(_), rv) =
        &caller.blocks[store_bb as usize].stmts[store_si].kind
    else {
        return None;
    };
    let mut outer_adapters = Vec::new();
    let mut clo_l = match rv {
        RValue::Closure {
            func,
            env,
            env_shape,
            kind: kind @ (ClosureKind::Fresh | ClosureKind::Adapter),
            function_kind,
        } if !env.is_empty() && !in_loop.contains(&store_bb) => {
            if *kind == ClosureKind::Adapter
                && env.len() == 1
                && let Operand::Copy(Place::Local(inner_l)) | Operand::Move(Place::Local(inner_l)) =
                    defs.resolve_copy(caller, env[0].clone())
                && is_peelable_inner_closure(caller, defs, in_loop, inner_l)
            {
                outer_adapters.push(OuterAdapter {
                    bb: store_bb,
                    si: store_si,
                    func: func.clone(),
                    env_op: env[0].clone(),
                    env_shape: *env_shape,
                    fn_kind: *function_kind,
                });
                inner_l
            } else {
                return Some(CaseCCandidate {
                    clo_bb: store_bb,
                    clo_si: store_si,
                    h_name: func.clone(),
                    h_env_ops: env.clone(),
                    h_env_shape: *env_shape,
                    h_kind: *kind,
                    h_fn_kind: *function_kind,
                    outer_adapters: Vec::new(),
                });
            }
        }
        RValue::Use(op) => {
            let resolved = defs.resolve_copy(caller, op.clone());
            let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = resolved else {
                return None;
            };
            l
        }
        _ => return None,
    };
    for _ in 0..2 {
        if defs.def_count[clo_l as usize] != 1 {
            return None;
        }
        let (bb, si) = defs.def_stmt[clo_l as usize]?;
        if in_loop.contains(&bb) {
            return None;
        }
        if let StmtKind::Assign(
            Place::Local(_),
            RValue::Closure {
                func,
                env,
                env_shape,
                kind: ClosureKind::Adapter,
                function_kind,
            },
        ) = &caller.blocks[bb as usize].stmts[si].kind
            && env.len() == 1
            && let Operand::Copy(Place::Local(inner_l)) | Operand::Move(Place::Local(inner_l)) =
                defs.resolve_copy(caller, env[0].clone())
            && is_peelable_inner_closure(caller, defs, in_loop, inner_l)
        {
            outer_adapters.push(OuterAdapter {
                bb,
                si,
                func: func.clone(),
                env_op: env[0].clone(),
                env_shape: *env_shape,
                fn_kind: *function_kind,
            });
            clo_l = inner_l;
        } else {
            break;
        }
    }
    outer_adapters.reverse();
    if defs.def_count[clo_l as usize] != 1 {
        return None;
    }
    let (clo_bb, clo_si) = defs.def_stmt[clo_l as usize]?;
    if in_loop.contains(&clo_bb) {
        return None;
    }
    let StmtKind::Assign(
        Place::Local(_),
        RValue::Closure {
            func: h_name,
            env: h_env_ops,
            env_shape: h_env_shape,
            kind: h_kind @ (ClosureKind::Fresh | ClosureKind::Adapter),
            function_kind: h_fn_kind,
        },
    ) = &caller.blocks[clo_bb as usize].stmts[clo_si].kind
    else {
        return None;
    };
    if h_env_ops.is_empty() {
        return None;
    }
    Some(CaseCCandidate {
        clo_bb,
        clo_si,
        h_name: h_name.clone(),
        h_env_ops: h_env_ops.clone(),
        h_env_shape: *h_env_shape,
        h_kind: *h_kind,
        h_fn_kind: *h_fn_kind,
        outer_adapters,
    })
}

struct CallerFlow<'a> {
    idx: usize,
    defs: &'a SimpleDefs,
    idom: &'a [Option<BlockId>],
    in_loop: &'a HashSet<BlockId>,
    const_globals: &'a HashMap<String, StaticGlobalInfo>,
    known_globals: &'a HashMap<String, KnownGlobalClosure>,
    global_writes: &'a HashMap<String, usize>,
}

fn run_case_c_for_caller(
    ctx: &mut SpecCtx<'_>,
    flow: &CallerFlow<'_>,
) -> (Vec<(BlockId, usize, RValue)>, usize) {
    let bodies = ctx.bodies;
    let caller = &bodies[flow.idx];
    let mut rewrites: Vec<(BlockId, usize, RValue)> = Vec::new();
    let mut rewritten_stmts: HashSet<(BlockId, usize)> = HashSet::default();
    let mut inner_adapter_cache: HashMap<(BlockId, usize), (String, usize)> = HashMap::default();
    let mut hits = 0usize;

    let mut candidates: Vec<CaseCCandidate> = Vec::new();
    for (bi, blk) in caller.blocks.iter().enumerate() {
        let bb = bi as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            if let StmtKind::Assign(Place::Global(g), _) = &st.kind
                && flow.global_writes.get(g) == Some(&1)
                && let Some(cand) =
                    inspect_case_c_global_store(caller, flow.defs, flow.in_loop, bb, si)
            {
                candidates.push(cand);
            }
        }
    }

    for cand in candidates {
        if *ctx.total_clones >= ctx.max_clones {
            break;
        }
        if rewritten_stmts.contains(&(cand.clo_bb, cand.clo_si)) {
            continue;
        }
        let bare_h = cand.h_name.trim_start_matches('@');
        let Some(&h_idx) = ctx.by_name.get(bare_h) else { continue };
        if !spec_eligible_closure(&ctx.bodies[h_idx], h_idx, ctx.cyclic)
            || ctx.bodies[h_idx].env_shape != Some(cand.h_env_shape)
        {
            continue;
        }
        let Some(env_slots) = ctx.envs.get(cand.h_env_shape as usize).cloned() else { continue };
        if env_slots.len() != cand.h_env_ops.len() {
            continue;
        }
        let h_count = ctx.per_base_closure.get(bare_h).copied().unwrap_or(0);
        if h_count >= MAX_PER_BASE {
            continue;
        }

        let mut slot_plans: Vec<(u32, CaseCSlotPlan)> = Vec::new();
        for (k, op) in cand.h_env_ops.iter().enumerate() {
            let slot = k as u32;
            if env_slots[k].cell {
                continue;
            }
            if !closure_calls_env_slot(&ctx.bodies[h_idx], cand.h_env_shape, slot) {
                continue;
            }
            if let Some(info) = resolve_static_closure_info(
                caller,
                flow.idx,
                flow.defs,
                flow.idom,
                flow.const_globals,
                op,
                (cand.clo_bb, cand.clo_si),
            ) {
                if cand.h_kind == ClosureKind::Fresh {
                    slot_plans.push((slot, CaseCSlotPlan::Static(info)));
                } else {
                    let bare_g = info.func.trim_start_matches('@');
                    if let Some(&g_idx) = ctx.by_name.get(bare_g)
                        && adapter_target_compatible(
                            &ctx.bodies[h_idx],
                            cand.h_env_shape,
                            slot,
                            &ctx.bodies[g_idx],
                        )
                        && env_slot_calls_need_retarget(
                            &ctx.bodies[h_idx],
                            cand.h_env_shape,
                            slot,
                            bare_g,
                        )
                    {
                        slot_plans.push((slot, CaseCSlotPlan::Devirt { func: info.func }));
                    }
                }
                continue;
            }
            if let Some(g_func) = resolve_known_global_closure(
                caller,
                flow.idx,
                flow.defs,
                flow.idom,
                flow.known_globals,
                op,
                (cand.clo_bb, cand.clo_si),
            ) {
                let bare_g = g_func.trim_start_matches('@');
                if let Some(&g_idx) = ctx.by_name.get(bare_g)
                    && adapter_target_compatible(
                        &ctx.bodies[h_idx],
                        cand.h_env_shape,
                        slot,
                        &ctx.bodies[g_idx],
                    )
                    && env_slot_calls_need_retarget(
                        &ctx.bodies[h_idx],
                        cand.h_env_shape,
                        slot,
                        bare_g,
                    )
                {
                    slot_plans.push((slot, CaseCSlotPlan::Devirt { func: g_func }));
                }
                continue;
            }
            let resolved = flow.defs.resolve_copy(caller, op.clone());
            let (Operand::Copy(Place::Local(al)) | Operand::Move(Place::Local(al))) = resolved
            else {
                continue;
            };
            if flow.defs.def_count[al as usize] != 1 {
                continue;
            }
            let Some((a_bb, a_si)) = flow.defs.def_stmt[al as usize] else { continue };
            match &caller.blocks[a_bb as usize].stmts[a_si].kind {
                StmtKind::Assign(
                    Place::Local(_),
                    RValue::Closure { func, env, kind: ClosureKind::Fresh, .. },
                ) if env.is_empty() => {
                    let bare_g = func.trim_start_matches('@');
                    if let Some(&g_idx) = ctx.by_name.get(bare_g)
                        && adapter_target_compatible(
                            &ctx.bodies[h_idx],
                            cand.h_env_shape,
                            slot,
                            &ctx.bodies[g_idx],
                        )
                        && env_slot_calls_need_retarget(
                            &ctx.bodies[h_idx],
                            cand.h_env_shape,
                            slot,
                            bare_g,
                        )
                    {
                        slot_plans.push((slot, CaseCSlotPlan::Devirt { func: func.clone() }));
                    }
                }
                StmtKind::Assign(
                    Place::Local(_),
                    RValue::Closure {
                        func: a_func,
                        env: a_env,
                        env_shape: a_shape,
                        kind: ClosureKind::Adapter,
                        function_kind: a_fn_kind,
                    },
                ) if a_env.len() == 1 && !flow.in_loop.contains(&a_bb) => {
                    if let Some((cached_name, cached_pos)) = inner_adapter_cache.get(&(a_bb, a_si))
                    {
                        if adapter_target_compatible(
                            &ctx.bodies[h_idx],
                            cand.h_env_shape,
                            slot,
                            &ctx.new_bodies[*cached_pos],
                        ) && env_slot_calls_need_retarget(
                            &ctx.bodies[h_idx],
                            cand.h_env_shape,
                            slot,
                            cached_name.trim_start_matches('@'),
                        ) {
                            slot_plans.push((
                                slot,
                                CaseCSlotPlan::Devirt { func: cached_name.clone() },
                            ));
                        }
                        continue;
                    }
                    let bare_a = a_func.trim_start_matches('@');
                    let Some(&a_idx) = ctx.by_name.get(bare_a) else { continue };
                    if !adapter_target_compatible(
                        &ctx.bodies[h_idx],
                        cand.h_env_shape,
                        slot,
                        &ctx.bodies[a_idx],
                    ) {
                        continue;
                    }
                    if bare_a.contains(".spec.") {
                        if env_slot_calls_need_retarget(
                            &ctx.bodies[h_idx],
                            cand.h_env_shape,
                            slot,
                            bare_a,
                        ) {
                            slot_plans.push((slot, CaseCSlotPlan::Devirt { func: a_func.clone() }));
                        }
                        continue;
                    }
                    let Some(inner_arg) = resolve_closure_arg(
                        caller,
                        flow.idx,
                        flow.defs,
                        flow.idom,
                        flow.const_globals,
                        flow.known_globals,
                        &a_env[0],
                        (a_bb, a_si),
                    ) else {
                        continue;
                    };
                    let b_func = match inner_arg {
                        KnownClosureArg::Static(info) => info.func,
                        KnownClosureArg::Fresh { func } => func,
                        KnownClosureArg::Adapter { .. } => continue,
                    };
                    let bare_b = b_func.trim_start_matches('@');
                    let Some(&b_idx) = ctx.by_name.get(bare_b) else { continue };
                    let a_count = ctx.per_base_closure.get(bare_a).copied().unwrap_or(0);
                    if a_count < MAX_PER_BASE
                        && spec_eligible_closure(&ctx.bodies[a_idx], a_idx, ctx.cyclic)
                        && ctx.bodies[a_idx].env_shape == Some(*a_shape)
                        && let Some(a_env_slots) = ctx.envs.get(*a_shape as usize)
                        && a_env_slots.len() == 1
                        && !a_env_slots[0].cell
                        && closure_calls_env_slot(&ctx.bodies[a_idx], *a_shape, 0)
                        && adapter_target_compatible(
                            &ctx.bodies[a_idx],
                            *a_shape,
                            0,
                            &ctx.bodies[b_idx],
                        )
                        && env_slot_calls_need_retarget(&ctx.bodies[a_idx], *a_shape, 0, bare_b)
                    {
                        slot_plans.push((
                            slot,
                            CaseCSlotPlan::InnerAdapter {
                                adapter: OuterAdapter {
                                    bb: a_bb,
                                    si: a_si,
                                    func: a_func.clone(),
                                    env_op: a_env[0].clone(),
                                    env_shape: *a_shape,
                                    fn_kind: *a_fn_kind,
                                },
                                b_func,
                                b_idx,
                            },
                        ));
                    }
                }
                _ => {}
            }
        }

        if slot_plans.is_empty() {
            continue;
        }
        let mut unique_inner: HashSet<(BlockId, usize)> = HashSet::default();
        for (_, plan) in &slot_plans {
            if let CaseCSlotPlan::InnerAdapter { adapter, .. } = plan {
                unique_inner.insert((adapter.bb, adapter.si));
            }
        }
        if *ctx.total_clones + unique_inner.len() + 1 > ctx.max_clones {
            continue;
        }

        let mut resolved_slots: Vec<(u32, CaseCResolvedSlot)> = Vec::new();
        for (slot, plan) in slot_plans {
            match plan {
                CaseCSlotPlan::Static(info) => {
                    resolved_slots.push((slot, CaseCResolvedSlot::Static(info)));
                }
                CaseCSlotPlan::Devirt { func } => {
                    resolved_slots.push((slot, CaseCResolvedSlot::Devirt(func)));
                }
                CaseCSlotPlan::InnerAdapter { adapter, b_func, b_idx } => {
                    if let Some((cached_name, _)) =
                        inner_adapter_cache.get(&(adapter.bb, adapter.si))
                    {
                        resolved_slots.push((slot, CaseCResolvedSlot::Devirt(cached_name.clone())));
                    } else if let Some((a_spec_name, a_pos, a_rv)) =
                        specialize_single_adapter(ctx, &adapter, &b_func, TargetBody::Orig(b_idx))
                    {
                        rewrites.push((adapter.bb, adapter.si, a_rv));
                        rewritten_stmts.insert((adapter.bb, adapter.si));
                        inner_adapter_cache
                            .insert((adapter.bb, adapter.si), (a_spec_name.clone(), a_pos));
                        resolved_slots.push((slot, CaseCResolvedSlot::Devirt(a_spec_name)));
                    }
                }
            }
        }
        if resolved_slots.is_empty() {
            continue;
        }

        let h_id = *ctx.per_base.get(bare_h).unwrap_or(&0);
        let h_spec_name = format!("{bare_h}.spec.{h_id}");
        *ctx.per_base.entry(bare_h.to_string()).or_default() += 1;
        *ctx.per_base_closure.entry(bare_h.to_string()).or_default() += 1;
        *ctx.total_clones += 1;
        if let Some(meta) = ctx.fn_meta.get(bare_h).cloned() {
            ctx.fn_meta.insert(h_spec_name.clone(), meta);
        }

        let mut h_clone = ctx.bodies[h_idx].clone();
        h_clone.name = h_spec_name.clone();
        h_clone.small = false;
        if cand.h_kind == ClosureKind::Fresh {
            for (slot, res) in &resolved_slots {
                if let CaseCResolvedSlot::Static(g_info) = res {
                    devirt_env_slot_calls(&mut h_clone, cand.h_env_shape, *slot, &g_info.func);
                }
            }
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
                        && *es == cand.h_env_shape
                        && let Some((_, CaseCResolvedSlot::Static(g_info))) =
                            resolved_slots.iter().find(|(k, _)| k == index)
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
                        h_clone.locals[dst_l as usize].borrowed = false;
                        h_clone.locals[dst_l as usize].borrows = None;
                    }
                }
            }
        }
        for (slot, res) in &resolved_slots {
            if let CaseCResolvedSlot::Devirt(target_func) = res {
                devirt_env_slot_calls(&mut h_clone, cand.h_env_shape, *slot, target_func);
            }
        }
        crate::devirt::run_local(&mut h_clone);

        let (new_env, new_env_shape, new_kind) =
            if cand.h_kind == ClosureKind::Fresh && !body_uses_env_param(&h_clone) {
                let empty_shape =
                    ctx.envs.iter().position(|e| e.is_empty()).unwrap_or_else(|| {
                        let id = ctx.envs.len();
                        ctx.envs.push(Vec::new());
                        id
                    }) as u32;
                h_clone.env_shape = Some(empty_shape);
                (Vec::new(), empty_shape, ClosureKind::Static)
            } else {
                let fresh_shape = ctx.envs.len() as u32;
                ctx.envs.push(env_slots);
                rewrite_env_shape_in_body(&mut h_clone, cand.h_env_shape, fresh_shape);
                h_clone.env_shape = Some(fresh_shape);
                (cand.h_env_ops.clone(), fresh_shape, cand.h_kind)
            };

        let h_pos = ctx.new_bodies.len();
        ctx.new_by_name.insert(h_spec_name.clone(), h_pos);
        ctx.new_bodies.push(h_clone);

        rewrites.push((
            cand.clo_bb,
            cand.clo_si,
            RValue::Closure {
                func: h_spec_name.clone(),
                env: new_env,
                env_shape: new_env_shape,
                kind: new_kind,
                function_kind: cand.h_fn_kind,
            },
        ));
        rewritten_stmts.insert((cand.clo_bb, cand.clo_si));

        let outer_rewrites =
            specialize_outer_adapters(ctx, &cand.outer_adapters, h_spec_name, h_pos);
        for (bb, si, rv) in outer_rewrites {
            if rewritten_stmts.insert((bb, si)) {
                rewrites.push((bb, si, rv));
            }
        }
        hits += 1;
    }

    (rewrites, hits)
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
    run_with_budget(bodies, envs, fn_meta, strings, ptr_bytes, MAX_SPEC_CLONES)
}

/// Runs specialization with an explicit maximum clone budget `max_clones`,
/// safe to invoke multiple times across pipeline stages without `.spec.N` name
/// collisions.
pub fn run_with_budget(
    bodies: &mut Vec<Body>,
    envs: &mut Vec<Vec<EnvSlot>>,
    fn_meta: &mut BTreeMap<String, crate::build::FnMeta>,
    strings: &mut Vec<String>,
    ptr_bytes: u64,
    max_clones: usize,
) -> usize {
    if bodies.is_empty() || max_clones == 0 {
        return 0;
    }

    let by_name: HashMap<String, usize> = bodies
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.trim_start_matches('@').to_string(), i))
        .collect();
    let cyclic = compute_cyclic_bodies(bodies);
    let global_writes = count_global_writes(bodies);
    let (const_globals, known_globals) =
        collect_static_closure_globals(bodies, &by_name, &global_writes);

    // Precompute which parameters of each eligible function control a branch.
    // Callees above `MAX_SPEC_COST` are only eligible when they have at least
    // one branch-controlling parameter whose constant folding prunes the body.
    let mut branch_params: HashMap<usize, Vec<bool>> = HashMap::default();
    let mut has_eligible_lambda = false;
    for (idx, body) in bodies.iter().enumerate() {
        if spec_eligible_fn(body, idx, &cyclic) {
            let ctrl = branch_controlling_params(body);
            if body_cost(body) > MAX_SPEC_COST && !ctrl.iter().any(|&c| c) {
                continue;
            }
            if body.env_shape.is_some() {
                has_eligible_lambda = true;
            }
            branch_params.insert(idx, ctrl);
        }
    }

    let caller_order = prioritize_callers(bodies);

    let mut total_clones = 0usize;
    let mut per_base: HashMap<String, usize> = HashMap::default();
    for body in bodies.iter() {
        let bare = body.name.trim_start_matches('@');
        if let Some((base, num_str)) = bare.rsplit_once(".spec.")
            && let Ok(num) = num_str.parse::<usize>()
        {
            let entry = per_base.entry(base.to_string()).or_default();
            *entry = (*entry).max(num + 1);
        }
    }
    let mut per_base_case_b: HashMap<String, usize> = HashMap::default();
    let mut per_base_case_a: HashMap<String, usize> = HashMap::default();
    let mut case_a_cache: HashMap<(String, Vec<(usize, ScalarKey)>), String> = HashMap::default();
    let mut specialized_sites = 0usize;
    let mut new_bodies: Vec<Body> = Vec::new();
    let mut new_by_name: HashMap<String, usize> = HashMap::default();

    for caller_idx in caller_order {
        if total_clones >= max_clones {
            break;
        }
        let caller = &bodies[caller_idx];
        if caller.small || caller.is_teardown || is_internal_helper(&caller.name) {
            continue;
        }
        let callee_matches = |func: &Callee| -> bool {
            match func {
                Callee::Static(n) | Callee::Lambda { func: n, .. } => by_name
                    .get(n.trim_start_matches('@'))
                    .is_some_and(|i| branch_params.contains_key(i)),
                Callee::Closure(_) => has_eligible_lambda,
                _ => false,
            }
        };
        let caller_is_init = caller.is_entry || caller.is_module_init || caller.lazy_init;
        let has_case_c_candidate = caller_is_init
            && caller.blocks.iter().any(|blk| {
                blk.stmts.iter().any(|st| {
                    matches!(
                        &st.kind,
                        StmtKind::Assign(Place::Global(g), _) if global_writes.get(g) == Some(&1)
                    )
                })
            });
        // Quick skip if caller has neither calls to eligible functions nor Case C candidates.
        let has_eligible_call = caller.blocks.iter().any(|blk| {
            let term_hit = matches!(&blk.term, Term::Call { func, .. } if callee_matches(func));
            term_hit
                || blk.stmts.iter().any(|st| {
                    matches!(
                        &st.kind,
                        StmtKind::Assign(_, RValue::Call { func, .. })
                            | StmtKind::Eval(RValue::Call { func, .. })
                            if callee_matches(func)
                    )
                })
        });
        if !has_eligible_call && !has_case_c_candidate {
            continue;
        }

        let defs = SimpleDefs::compute(caller);
        let idom = crate::mir::immediate_dominators(caller);
        let in_loop = crate::mir::blocks_on_a_cycle(caller);

        let mut sites: Vec<(CallSiteLoc, BlockId, usize, SiteKind, String, Vec<Operand>)> =
            Vec::new();
        if has_eligible_call {
            let mut push_site = |loc: CallSiteLoc,
                                 bb: BlockId,
                                 si: usize,
                                 func: &Callee,
                                 args: &[Operand],
                                 dest: Option<&Place>| match func {
                Callee::Static(n) => {
                    sites.push((loc, bb, si, SiteKind::Static, n.clone(), args.to_vec()));
                }
                Callee::Lambda { func: n, .. } => {
                    sites.push((loc, bb, si, SiteKind::Lambda, n.clone(), args.to_vec()));
                }
                Callee::Closure(op) if has_eligible_lambda => {
                    if let Some(info) = resolve_static_closure_info(
                        caller,
                        caller_idx,
                        &defs,
                        &idom,
                        &const_globals,
                        op,
                        (bb, si),
                    ) {
                        sites.push((
                            loc,
                            bb,
                            si,
                            SiteKind::ClosureToLambda,
                            info.func,
                            args.to_vec(),
                        ));
                    } else if let Some(func) = resolve_known_global_closure(
                        caller,
                        caller_idx,
                        &defs,
                        &idom,
                        &known_globals,
                        op,
                        (bb, si),
                    ) && let Some(&f_idx) = by_name.get(func.trim_start_matches('@'))
                        && branch_params.contains_key(&f_idx)
                        && lambda_call_abi_matches(caller, args, dest, &bodies[f_idx])
                    {
                        sites.push((
                            loc,
                            bb,
                            si,
                            SiteKind::ClosureToLambda,
                            func,
                            args.to_vec(),
                        ));
                    }
                }
                _ => {}
            };
            for (bi, blk) in caller.blocks.iter().enumerate() {
                let bb = bi as BlockId;
                for (si, st) in blk.stmts.iter().enumerate() {
                    match &st.kind {
                        StmtKind::Assign(dest, RValue::Call { func, args }) => {
                            push_site(CallSiteLoc::Stmt(bb, si), bb, si, func, args, Some(dest));
                        }
                        StmtKind::Eval(RValue::Call { func, args }) => {
                            push_site(CallSiteLoc::Stmt(bb, si), bb, si, func, args, None);
                        }
                        _ => {}
                    }
                }
                if let Term::Call { func, args, dest, .. } = &blk.term {
                    push_site(
                        CallSiteLoc::Term(bb),
                        bb,
                        blk.stmts.len(),
                        func,
                        args,
                        dest.as_ref(),
                    );
                }
            }
        }

        let mut rewrites: Vec<(CallSiteLoc, SiteKind, String)> = Vec::new();
        for (loc, call_bb, call_si, site_kind, callee_name, args) in sites {
            if total_clones >= max_clones {
                break;
            }
            let bare_f = callee_name.trim_start_matches('@');
            let Some(&f_idx) = by_name.get(bare_f) else { continue };
            let Some(ctrl_params) = branch_params.get(&f_idx) else { continue };
            let f_body = &bodies[f_idx];
            let is_lambda = f_body.env_shape.is_some();
            if is_lambda != (site_kind != SiteKind::Static) {
                continue;
            }
            let (param_offset, user_args): (usize, &[Operand]) = if !is_lambda {
                if args.len() != f_body.params.len() {
                    continue;
                }
                if is_vt_method_thunk(bare_f)
                    && !static_vt_arg0_rc_ok(&bodies[caller_idx], f_body, &args)
                {
                    continue;
                }
                (0, &args[..])
            } else {
                let Some(expected) = lambda_expected_args(f_body) else { continue };
                if args.is_empty() || args.len() != expected {
                    continue;
                }
                let ua = if f_body.argc.is_some() {
                    &args[..]
                } else {
                    &args[..args.len() - 1]
                };
                if ua.len() + 1 != f_body.params.len() {
                    continue;
                }
                (1, ua)
            };

            // Collect Case A constant scalar arguments controlling branches.
            let mut scalar_specs: Vec<(usize, ScalarSpec)> = Vec::new();
            for (pidx, &controls) in ctrl_params.iter().enumerate() {
                if !controls || pidx < param_offset {
                    continue;
                }
                let p_local = f_body.params[pidx];
                let p_decl = &f_body.locals[p_local as usize];
                if let Some(spec) = resolve_scalar_arg(
                    &bodies[caller_idx],
                    &defs,
                    &user_args[pidx - param_offset],
                    p_decl,
                ) {
                    scalar_specs.push((pidx, spec));
                }
            }

            let f_cost = body_cost(f_body);
            if f_cost > MAX_SPEC_COST {
                if scalar_specs.is_empty() {
                    continue;
                }
                if is_vt_method_thunk(bare_f)
                    && f_cost > MAX_BRANCH_SPEC_COST
                    && let Some(argc_local) = f_body.argc
                {
                    let has_const_argc = f_body
                        .params
                        .iter()
                        .position(|&p| p == argc_local)
                        .is_some_and(|ai| scalar_specs.iter().any(|(pi, _)| *pi == ai));
                    if !has_const_argc {
                        continue;
                    }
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
                    let folded_cost = body_cost(&clone);
                    if f_cost > MAX_SPEC_COST
                        && folded_cost > MAX_SPEC_COST
                        && folded_cost * 2 > f_cost
                    {
                        continue;
                    }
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
                    && let Some(env_slots) = envs.get(factory.h_env_shape as usize).cloned()
                {
                    let mut spec_slots: Vec<(u32, KnownClosureArg)> = Vec::new();
                    for &(slot, pidx) in &factory.param_captures {
                        if pidx < param_offset {
                            continue;
                        }
                        if env_slots.get(slot as usize).is_none_or(|s| s.cell) {
                            continue;
                        }
                        if !closure_calls_env_slot(&bodies[h_idx], factory.h_env_shape, slot) {
                            continue;
                        }
                        let Some(arg_kind) = resolve_closure_arg(
                            &bodies[caller_idx],
                            caller_idx,
                            &defs,
                            &idom,
                            &const_globals,
                            &known_globals,
                            &user_args[pidx - param_offset],
                            (call_bb, call_si),
                        ) else {
                            continue;
                        };
                        match &arg_kind {
                            KnownClosureArg::Static(_) => spec_slots.push((slot, arg_kind)),
                            KnownClosureArg::Fresh { func } | KnownClosureArg::Adapter { func } => {
                                let bare_g = func.trim_start_matches('@');
                                if let Some(&g_idx) = by_name.get(bare_g)
                                    && adapter_target_compatible(
                                        &bodies[h_idx],
                                        factory.h_env_shape,
                                        slot,
                                        &bodies[g_idx],
                                    )
                                    && env_slot_calls_need_retarget(
                                        &bodies[h_idx],
                                        factory.h_env_shape,
                                        slot,
                                        bare_g,
                                    )
                                {
                                    spec_slots.push((slot, arg_kind));
                                }
                            }
                        }
                    }

                    let f_b_count = per_base_case_b.get(bare_f).copied().unwrap_or(0);
                    let h_b_count = per_base_case_b.get(bare_h).copied().unwrap_or(0);
                    if !spec_slots.is_empty()
                        && total_clones + 2 <= max_clones
                        && f_b_count < MAX_PER_BASE
                        && h_b_count < MAX_PER_BASE
                    {
                        let h_id = *per_base.get(bare_h).unwrap_or(&0);
                        let f_id = *per_base.get(bare_f).unwrap_or(&0);
                        let h_spec_name = format!("{bare_h}.spec.{h_id}");
                        let f_spec_name = format!("{bare_f}.spec.{f_id}");
                        *per_base.entry(bare_h.to_string()).or_default() += 1;
                        *per_base.entry(bare_f.to_string()).or_default() += 1;
                        *per_base_case_b.entry(bare_h.to_string()).or_default() += 1;
                        *per_base_case_b.entry(bare_f.to_string()).or_default() += 1;
                        total_clones += 2;

                        if let Some(meta) = fn_meta.get(bare_h).cloned() {
                            fn_meta.insert(h_spec_name.clone(), meta);
                        }
                        if let Some(meta) = fn_meta.get(bare_f).cloned() {
                            fn_meta.insert(f_spec_name.clone(), meta);
                        }

                        let mut h_clone = bodies[h_idx].clone();
                        h_clone.name = h_spec_name.clone();
                        h_clone.small = false;
                        for (slot, arg_kind) in &spec_slots {
                            if let KnownClosureArg::Static(g_info) = arg_kind {
                                devirt_env_slot_calls(
                                    &mut h_clone,
                                    factory.h_env_shape,
                                    *slot,
                                    &g_info.func,
                                );
                            }
                        }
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
                                    && let Some((_, KnownClosureArg::Static(g_info))) =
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
                                    h_clone.locals[dst_l as usize].borrowed = false;
                                    h_clone.locals[dst_l as usize].borrows = None;
                                }
                            }
                        }
                        for (slot, arg_kind) in &spec_slots {
                            if let KnownClosureArg::Fresh { func }
                            | KnownClosureArg::Adapter { func } = arg_kind
                            {
                                devirt_env_slot_calls(
                                    &mut h_clone,
                                    factory.h_env_shape,
                                    *slot,
                                    func,
                                );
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
                            // Give the specialized closure its own env shape so
                            // `devirt::run_whole_program` keeps its env slots
                            // distinct from the unspecialized closure.
                            let fresh_shape = envs.len() as u32;
                            envs.push(env_slots);
                            rewrite_env_shape_in_body(
                                &mut h_clone,
                                factory.h_env_shape,
                                fresh_shape,
                            );
                            h_clone.env_shape = Some(fresh_shape);
                            (factory.h_env_ops.clone(), fresh_shape, ClosureKind::Fresh)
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

                        // Specialize any single-slot `ClosureKind::Adapter` peeled
                        // around `h` (e.g., `ts.fnadapt.80[lambda.18705.spec.K]`)
                        // with its own fresh env shape and devirtualised inner
                        // call so `devirt::run_whole_program` and `inline::run`
                        // can collapse the full outer->inner adapter chain.
                        let h_pos = new_bodies.len();
                        new_by_name.insert(h_spec_name.clone(), h_pos);
                        new_bodies.push(h_clone);

                        let outer_rewrites = {
                            let mut ctx = SpecCtx {
                                bodies,
                                by_name: &by_name,
                                cyclic: &cyclic,
                                envs,
                                fn_meta,
                                per_base: &mut per_base,
                                per_base_closure: &mut per_base_case_b,
                                total_clones: &mut total_clones,
                                max_clones,
                                new_bodies: &mut new_bodies,
                                new_by_name: &mut new_by_name,
                            };
                            specialize_outer_adapters(
                                &mut ctx,
                                &factory.outer_adapters,
                                h_spec_name,
                                h_pos,
                            )
                        };
                        for (bb, si, rv) in outer_rewrites {
                            if let StmtKind::Assign(_, dst_rv) =
                                &mut f_clone.blocks[bb as usize].stmts[si].kind
                            {
                                *dst_rv = rv;
                            }
                        }

                        crate::fold::run(&mut f_clone, strings, ptr_bytes);

                        let f_pos = new_bodies.len();
                        new_by_name.insert(f_spec_name.clone(), f_pos);
                        new_bodies.push(f_clone);

                        rewrites.push((loc, site_kind, f_spec_name));
                        specialized_sites += 1;
                        did_case_b = true;
                    }
                }
            }

            // Pure Case A fallback when Case B did not trigger.
            if !did_case_b && let Some(mut f_clone) = folded_case_a {
                let cache_key = (bare_f.to_string(), scalar_key);
                if let Some(cached_name) = case_a_cache.get(&cache_key) {
                    rewrites.push((loc, site_kind, cached_name.clone()));
                    specialized_sites += 1;
                } else {
                    let f_a_count = per_base_case_a.get(bare_f).copied().unwrap_or(0);
                    if total_clones < max_clones && f_a_count < MAX_PER_BASE {
                        let f_id = *per_base.get(bare_f).unwrap_or(&0);
                        let f_spec_name = format!("{bare_f}.spec.{f_id}");
                        *per_base.entry(bare_f.to_string()).or_default() += 1;
                        *per_base_case_a.entry(bare_f.to_string()).or_default() += 1;
                        total_clones += 1;
                        if let Some(meta) = fn_meta.get(bare_f).cloned() {
                            fn_meta.insert(f_spec_name.clone(), meta);
                        }
                        f_clone.name = f_spec_name.clone();
                        let f_pos = new_bodies.len();
                        new_by_name.insert(f_spec_name.clone(), f_pos);
                        new_bodies.push(f_clone);
                        case_a_cache.insert(cache_key, f_spec_name.clone());
                        rewrites.push((loc, site_kind, f_spec_name));
                        specialized_sites += 1;
                    }
                }
            }
        }

        let case_c_rewrites = if has_case_c_candidate && total_clones < max_clones {
            let mut ctx = SpecCtx {
                bodies,
                by_name: &by_name,
                cyclic: &cyclic,
                envs,
                fn_meta,
                per_base: &mut per_base,
                per_base_closure: &mut per_base_case_b,
                total_clones: &mut total_clones,
                max_clones,
                new_bodies: &mut new_bodies,
                new_by_name: &mut new_by_name,
            };
            let flow = CallerFlow {
                idx: caller_idx,
                defs: &defs,
                idom: &idom,
                in_loop: &in_loop,
                const_globals: &const_globals,
                known_globals: &known_globals,
                global_writes: &global_writes,
            };
            let (c_rewrites, c_hits) = run_case_c_for_caller(&mut ctx, &flow);
            specialized_sites += c_hits;
            c_rewrites
        } else {
            Vec::new()
        };

        for (loc, site_kind, target_name) in rewrites {
            let rewrite_callee = |func: &mut Callee| match (site_kind, func) {
                (SiteKind::Static, f) => *f = Callee::Static(target_name.clone()),
                (SiteKind::Lambda, Callee::Lambda { func: f, .. }) => *f = target_name.clone(),
                (SiteKind::ClosureToLambda, f) => {
                    if let Callee::Closure(op) = f {
                        let closure = op.clone();
                        *f = Callee::Lambda { func: target_name.clone(), closure };
                    }
                }
                _ => {}
            };
            match loc {
                CallSiteLoc::Stmt(bb, si) => {
                    match &mut bodies[caller_idx].blocks[bb as usize].stmts[si].kind {
                        StmtKind::Assign(_, RValue::Call { func, .. })
                        | StmtKind::Eval(RValue::Call { func, .. }) => rewrite_callee(func),
                        _ => {}
                    }
                }
                CallSiteLoc::Term(bb) => {
                    if let Term::Call { func, .. } = &mut bodies[caller_idx].blocks[bb as usize].term
                    {
                        rewrite_callee(func);
                    }
                }
            }
        }

        for (bb, si, rv) in case_c_rewrites {
            if let StmtKind::Assign(_, dst_rv) =
                &mut bodies[caller_idx].blocks[bb as usize].stmts[si].kind
            {
                *dst_rv = rv;
            }
        }
    }

    let first_new = bodies.len();
    bodies.extend(new_bodies);

    // Case B/C closure specialization may change a factory's returned closure
    // from `H` to a shrunk-env `H.spec.N`; revert any pre-existing
    // `Callee::Lambda { func: H, .. }` back to `Callee::Closure` so the
    // following whole-program devirtualization pass re-binds each call site to
    // its actual specialized target (or leaves polymorphic sites indirect).
    if !per_base_case_b.is_empty() {
        let reset_callee = |func: &mut Callee| {
            if let Callee::Lambda { func: target, closure } = func
                && per_base_case_b.contains_key(target.trim_start_matches('@'))
            {
                let op = closure.clone();
                *func = Callee::Closure(op);
            }
        };
        for body in bodies.iter_mut() {
            for blk in &mut body.blocks {
                for st in &mut blk.stmts {
                    match &mut st.kind {
                        StmtKind::Assign(_, RValue::Call { func, .. })
                        | StmtKind::Eval(RValue::Call { func, .. }) => reset_callee(func),
                        _ => {}
                    }
                }
                if let Term::Call { func, .. } = &mut blk.term {
                    reset_callee(func);
                }
            }
        }
    }

    // Second-stage Case A specialization over newly created `vt.m.*.spec.*`
    // clones (e.g., `vt.m.27.spec.0` forwarding constant `argc = 2` to `vt.m.30`).
    if first_new < bodies.len() && total_clones < max_clones {
        let mut stage2_new: Vec<Body> = Vec::new();
        for caller_idx in first_new..bodies.len() {
            if total_clones >= max_clones {
                break;
            }
            if !is_vt_method_thunk(&bodies[caller_idx].name) {
                continue;
            }
            let defs = SimpleDefs::compute(&bodies[caller_idx]);
            let mut sites: Vec<(CallSiteLoc, String, Vec<Operand>)> = Vec::new();
            for (bi, blk) in bodies[caller_idx].blocks.iter().enumerate() {
                let bb = bi as BlockId;
                for (si, st) in blk.stmts.iter().enumerate() {
                    match &st.kind {
                        StmtKind::Assign(_, RValue::Call { func: Callee::Static(n), args })
                        | StmtKind::Eval(RValue::Call { func: Callee::Static(n), args })
                            if is_vt_method_thunk(n) =>
                        {
                            sites.push((CallSiteLoc::Stmt(bb, si), n.clone(), args.clone()));
                        }
                        _ => {}
                    }
                }
                if let Term::Call { func: Callee::Static(n), args, .. } = &blk.term
                    && is_vt_method_thunk(n)
                {
                    sites.push((CallSiteLoc::Term(bb), n.clone(), args.clone()));
                }
            }
            let mut rewrites: Vec<(CallSiteLoc, String)> = Vec::new();
            for (loc, callee_name, args) in sites {
                if total_clones >= max_clones {
                    break;
                }
                let bare_f = callee_name.trim_start_matches('@');
                let Some(&f_idx) = by_name.get(bare_f) else { continue };
                let Some(ctrl_params) = branch_params.get(&f_idx) else { continue };
                let f_body = &bodies[f_idx];
                if f_body.env_shape.is_some()
                    || args.len() != f_body.params.len()
                    || !static_vt_arg0_rc_ok(&bodies[caller_idx], f_body, &args)
                {
                    continue;
                }
                let mut scalar_specs: Vec<(usize, ScalarSpec)> = Vec::new();
                for (pidx, &controls) in ctrl_params.iter().enumerate() {
                    if !controls {
                        continue;
                    }
                    let p_local = f_body.params[pidx];
                    let p_decl = &f_body.locals[p_local as usize];
                    if let Some(spec) =
                        resolve_scalar_arg(&bodies[caller_idx], &defs, &args[pidx], p_decl)
                    {
                        scalar_specs.push((pidx, spec));
                    }
                }
                if scalar_specs.is_empty() {
                    continue;
                }
                let f_cost = body_cost(f_body);
                if f_cost > MAX_BRANCH_SPEC_COST
                    && let Some(argc_local) = f_body.argc
                {
                    let has_const_argc = f_body
                        .params
                        .iter()
                        .position(|&p| p == argc_local)
                        .is_some_and(|ai| scalar_specs.iter().any(|(pi, _)| *pi == ai));
                    if !has_const_argc {
                        continue;
                    }
                }
                let scalar_key: Vec<(usize, ScalarKey)> =
                    scalar_specs.iter().map(|(i, s)| (*i, s.key())).collect();
                let cache_key = (bare_f.to_string(), scalar_key);
                if let Some(cached_name) = case_a_cache.get(&cache_key) {
                    rewrites.push((loc, cached_name.clone()));
                    specialized_sites += 1;
                } else {
                    let f_a_count = per_base_case_a.get(bare_f).copied().unwrap_or(0);
                    if total_clones < max_clones && f_a_count < MAX_PER_BASE {
                        let mut f_clone = f_body.clone();
                        apply_scalar_specs(&mut f_clone, &scalar_specs, strings, ptr_bytes);
                        let folded_cost = body_cost(&f_clone);
                        if f_cost > MAX_SPEC_COST
                            && folded_cost > MAX_SPEC_COST
                            && folded_cost * 2 > f_cost
                        {
                            continue;
                        }
                        let f_id = *per_base.get(bare_f).unwrap_or(&0);
                        let f_spec_name = format!("{bare_f}.spec.{f_id}");
                        *per_base.entry(bare_f.to_string()).or_default() += 1;
                        *per_base_case_a.entry(bare_f.to_string()).or_default() += 1;
                        total_clones += 1;
                        if let Some(meta) = fn_meta.get(bare_f).cloned() {
                            fn_meta.insert(f_spec_name.clone(), meta);
                        }
                        f_clone.name = f_spec_name.clone();
                        stage2_new.push(f_clone);
                        case_a_cache.insert(cache_key, f_spec_name.clone());
                        rewrites.push((loc, f_spec_name));
                        specialized_sites += 1;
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
                        if let Term::Call { func, .. } =
                            &mut bodies[caller_idx].blocks[bb as usize].term
                        {
                            *func = Callee::Static(target_name);
                        }
                    }
                }
            }
        }
        bodies.extend(stage2_new);
    }

    specialized_sites
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::ty::FnTy;

    fn make_forwarding_closure(name: &str, env_shape: u32, fn_ty: Ty) -> Body {
        let mut body = Body::new(name.into(), (Ty::Num, Repr::F64));
        body.env_shape = Some(env_shape);
        let env_p = body.new_local(Ty::Unknown, Repr::Int, Some("env".into()));
        let x_p = body.new_local(Ty::Num, Repr::F64, Some("x".into()));
        let argc_p = body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
        body.params = vec![env_p, x_p, argc_p];
        body.argc = Some(argc_p);

        let b0 = body.new_block();
        let callee = body.new_temp(fn_ty, Repr::Int);
        let res = body.new_temp(Ty::Num, Repr::F64);
        body.blocks[b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(callee),
                RValue::Load(Place::Field {
                    base: env_p,
                    index: 0,
                    owner: FieldOwner::Env(env_shape),
                }),
            ),
            oxc_span::Span::default(),
        ));
        body.blocks[b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(res),
                RValue::Call {
                    func: Callee::Closure(Operand::Copy(Place::Local(callee))),
                    args: vec![
                        Operand::Copy(Place::Local(x_p)),
                        Operand::Copy(Place::Local(argc_p)),
                    ],
                },
            ),
            oxc_span::Span::default(),
        ));
        body.blocks[b0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(res))));
        body
    }

    #[test]
    fn case_c_specializes_adapter_fresh_adapter_fresh_chain_to_global() {
        let fn_ty = Ty::Fn(Arc::new(FnTy::new(vec![Ty::Num], Ty::Num)));
        let slot = EnvSlot { ll: "ptr", ty: fn_ty.clone(), cell: false };
        let mut envs: Vec<Vec<EnvSlot>> = vec![
            Vec::new(),        // 0: empty env for B
            vec![slot.clone()], // 1: inner adapter A
            vec![slot.clone()], // 2: dual body H
            vec![slot],         // 3: outer adapter A_outer
        ];

        // B: zero-capture leaf lambda.
        let mut b_body = Body::new("lambda.b".into(), (Ty::Num, Repr::F64));
        b_body.env_shape = Some(0);
        let b_env = b_body.new_local(Ty::Unknown, Repr::Int, Some("env".into()));
        let b_x = b_body.new_local(Ty::Num, Repr::F64, Some("x".into()));
        let b_argc = b_body.new_local(Ty::Num, Repr::Int, Some("argc".into()));
        b_body.params = vec![b_env, b_x, b_argc];
        b_body.argc = Some(b_argc);
        let bb0 = b_body.new_block();
        b_body.blocks[bb0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(b_x))));

        // Inner adapter A, dual wrapper H, and outer adapter A_outer.
        let a_inner = make_forwarding_closure("ts.fnadapt.inner", 1, fn_ty.clone());
        let h_body = make_forwarding_closure("lambda.dual2", 2, fn_ty.clone());
        let a_outer = make_forwarding_closure("ts.fnadapt.outer", 3, fn_ty.clone());

        // Init body building Adapter(Fresh(H, [Adapter(A, [Fresh(B, [])])])) -> Global(g).
        let mut init = Body::new("ts.init.g.getUnsafe".into(), (Ty::Void, Repr::Int));
        init.lazy_init = true;
        let ib0 = init.new_block();
        let l_b = init.new_temp(fn_ty.clone(), Repr::Int);
        let l_a0 = init.new_temp(fn_ty.clone(), Repr::Int);
        let l_h = init.new_temp(fn_ty.clone(), Repr::Int);
        let l_a1 = init.new_temp(fn_ty, Repr::Int);
        init.blocks[ib0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(l_b),
                RValue::Closure {
                    func: "lambda.b".into(),
                    env: Vec::new(),
                    env_shape: 0,
                    kind: ClosureKind::Fresh,
                    function_kind: FunctionKind::Arrow,
                },
            ),
            oxc_span::Span::default(),
        ));
        init.blocks[ib0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(l_a0),
                RValue::Closure {
                    func: "ts.fnadapt.inner".into(),
                    env: vec![Operand::Copy(Place::Local(l_b))],
                    env_shape: 1,
                    kind: ClosureKind::Adapter,
                    function_kind: FunctionKind::Ordinary,
                },
            ),
            oxc_span::Span::default(),
        ));
        init.blocks[ib0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(l_h),
                RValue::Closure {
                    func: "lambda.dual2".into(),
                    env: vec![Operand::Copy(Place::Local(l_a0))],
                    env_shape: 2,
                    kind: ClosureKind::Fresh,
                    function_kind: FunctionKind::Ordinary,
                },
            ),
            oxc_span::Span::default(),
        ));
        init.blocks[ib0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(l_a1),
                RValue::Closure {
                    func: "ts.fnadapt.outer".into(),
                    env: vec![Operand::Copy(Place::Local(l_h))],
                    env_shape: 3,
                    kind: ClosureKind::Adapter,
                    function_kind: FunctionKind::Ordinary,
                },
            ),
            oxc_span::Span::default(),
        ));
        init.blocks[ib0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Global("@g.getUnsafe".into()),
                RValue::Use(Operand::Copy(Place::Local(l_a1))),
            ),
            oxc_span::Span::default(),
        ));
        init.blocks[ib0 as usize].term = Term::Return(None);

        let mut bodies = vec![b_body, a_inner, h_body, a_outer, init];
        let mut fn_meta = BTreeMap::new();
        for name in ["ts.fnadapt.inner", "lambda.dual2", "ts.fnadapt.outer"] {
            fn_meta.insert(
                name.to_string(),
                crate::build::FnMeta {
                    name: 0,
                    length: 1,
                    kind: crate::build::FnKind::Plain,
                    base: None,
                },
            );
        }
        let mut strings = Vec::new();

        let hits = run_with_budget(&mut bodies, &mut envs, &mut fn_meta, &mut strings, 8, 64);
        assert_eq!(hits, 1);

        // Verify init body statements:
        // - b0 stays ClosureKind::Fresh (preserving JS `===` pointer identity)
        // - a0, d0, a1 point to their `.spec.0` clones with distinct fresh env shapes.
        let init_stmts = &bodies[4].blocks[0].stmts;
        assert!(matches!(
            &init_stmts[0].kind,
            StmtKind::Assign(_, RValue::Closure { func, kind: ClosureKind::Fresh, env, .. })
                if func == "lambda.b" && env.is_empty()
        ));
        assert!(matches!(
            &init_stmts[1].kind,
            StmtKind::Assign(_, RValue::Closure { func, kind: ClosureKind::Adapter, env_shape, .. })
                if func == "ts.fnadapt.inner.spec.0" && *env_shape != 1
        ));
        assert!(matches!(
            &init_stmts[2].kind,
            StmtKind::Assign(_, RValue::Closure { func, kind: ClosureKind::Fresh, env_shape, .. })
                if func == "lambda.dual2.spec.0" && *env_shape != 2
        ));
        assert!(matches!(
            &init_stmts[3].kind,
            StmtKind::Assign(_, RValue::Closure { func, kind: ClosureKind::Adapter, env_shape, .. })
                if func == "ts.fnadapt.outer.spec.0" && *env_shape != 3
        ));

        // Verify each specialized body devirtualized its env-slot call to the next link.
        let find_body = |name: &str| bodies.iter().find(|b| b.name == name).expect("spec body");
        let check_lambda_call = |body: &Body, expected_callee: &str| {
            assert!(
                body.blocks[0].stmts.iter().any(|st| matches!(
                    &st.kind,
                    StmtKind::Assign(_, RValue::Call { func: Callee::Lambda { func, .. }, .. })
                        if func == expected_callee
                )),
                "expected {} to devirtualize call to {}",
                body.name,
                expected_callee
            );
        };
        check_lambda_call(find_body("ts.fnadapt.inner.spec.0"), "lambda.b");
        check_lambda_call(find_body("lambda.dual2.spec.0"), "ts.fnadapt.inner.spec.0");
        check_lambda_call(find_body("ts.fnadapt.outer.spec.0"), "lambda.dual2.spec.0");

        // Verify fn_meta was cloned for all three specialized bodies.
        assert!(fn_meta.contains_key("ts.fnadapt.inner.spec.0"));
        assert!(fn_meta.contains_key("lambda.dual2.spec.0"));
        assert!(fn_meta.contains_key("ts.fnadapt.outer.spec.0"));
    }

    #[test]
    fn case_c_resolves_transitive_global_aliases_and_bind_thunk() {
        let fn_ty = Ty::Fn(Arc::new(FnTy::new(vec![Ty::Num], Ty::Num)));
        let slot = EnvSlot { ll: "ptr", ty: fn_ty.clone(), cell: false };
        let mut envs: Vec<Vec<EnvSlot>> = vec![
            Vec::new(),        // 0: empty env for leaf
            vec![slot.clone()], // 1: specialized dual adapter
            vec![slot],        // 2: ts.bind.any wrapper (marked `small = true`)
        ];

        let mut leaf = Body::new("lambda.leaf".into(), (Ty::Num, Repr::F64));
        leaf.env_shape = Some(0);
        let l_env = leaf.new_local(Ty::Unknown, Repr::Int, Some("env".into()));
        let l_x = leaf.new_local(Ty::Num, Repr::F64, Some("x".into()));
        let l_argc = leaf.new_local(Ty::Num, Repr::Int, Some("argc".into()));
        leaf.params = vec![l_env, l_x, l_argc];
        leaf.argc = Some(l_argc);
        let lbb = leaf.new_block();
        leaf.blocks[lbb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(l_x))));

        let dual_spec = make_forwarding_closure("ts.fnadapt.261.spec.1", 1, fn_ty.clone());
        let mut bind_thunk = make_forwarding_closure("ts.bind.any.0.0.0", 2, fn_ty.clone());
        bind_thunk.small = true;

        // Module init 1: `@g.getUnsafe = Adapter(ts.fnadapt.261.spec.1 [leaf])`,
        // followed by a transitive alias chain `@g.alias1 = @g.getUnsafe`,
        // `@g.alias2 = @g.alias1`, and `@g.get = ts.bind.any.0.0.0 [@g.alias2]`.
        let mut init1 = Body::new("ts.init.g.getUnsafe".into(), (Ty::Void, Repr::Int));
        init1.lazy_init = true;
        let ib1 = init1.new_block();
        let t_leaf = init1.new_temp(fn_ty.clone(), Repr::Int);
        let t_dual = init1.new_temp(fn_ty.clone(), Repr::Int);
        init1.blocks[ib1 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(t_leaf),
                    RValue::Closure {
                        func: "lambda.leaf".into(),
                        env: Vec::new(),
                        env_shape: 0,
                        kind: ClosureKind::Fresh,
                        function_kind: FunctionKind::Arrow,
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(t_dual),
                    RValue::Closure {
                        func: "ts.fnadapt.261.spec.1".into(),
                        env: vec![Operand::Copy(Place::Local(t_leaf))],
                        env_shape: 1,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::Ordinary,
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.getUnsafe".into()),
                    RValue::Use(Operand::Copy(Place::Local(t_dual))),
                ),
                oxc_span::Span::default(),
            ),
        ]);
        init1.blocks[ib1 as usize].term = Term::Return(None);

        let mut init2 = Body::new("ts.init.g.get".into(), (Ty::Void, Repr::Int));
        init2.lazy_init = true;
        let ib2 = init2.new_block();
        let t_a1 = init2.new_temp(fn_ty.clone(), Repr::Int);
        let t_a2 = init2.new_temp(fn_ty.clone(), Repr::Int);
        let t_bind = init2.new_temp(fn_ty, Repr::Int);
        init2.blocks[ib2 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(t_a1),
                    RValue::Load(Place::Global("@g.getUnsafe".into())),
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.alias1".into()),
                    RValue::Use(Operand::Copy(Place::Local(t_a1))),
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.alias2".into()),
                    RValue::Use(Operand::Copy(Place::Global("@g.alias1".into()))),
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(t_a2),
                    RValue::Load(Place::Global("@g.alias2".into())),
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(t_bind),
                    RValue::Closure {
                        func: "ts.bind.any.0.0.0".into(),
                        env: vec![Operand::Copy(Place::Local(t_a2))],
                        env_shape: 2,
                        kind: ClosureKind::Fresh,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.get".into()),
                    RValue::Use(Operand::Copy(Place::Local(t_bind))),
                ),
                oxc_span::Span::default(),
            ),
        ]);
        init2.blocks[ib2 as usize].term = Term::Return(None);

        let mut bodies = vec![leaf, dual_spec, bind_thunk, init1, init2];
        let mut fn_meta = BTreeMap::new();
        let mut strings = Vec::new();
        let hits = run_with_budget(&mut bodies, &mut envs, &mut fn_meta, &mut strings, 8, 64);
        assert_eq!(hits, 1);

        let spec_bind = bodies
            .iter()
            .find(|b| b.name == "ts.bind.any.0.0.0.spec.0")
            .expect("expected specialized ts.bind.any.0.0.0.spec.0");
        assert!(!spec_bind.small, "specialized bind clone must be inline-eligible");
        assert!(spec_bind.blocks[0].stmts.iter().any(|st| matches!(
            &st.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Lambda { func, .. }, .. })
                if func == "ts.fnadapt.261.spec.1"
        )));
        for b in &bodies {
            assert!(crate::verify::verify(b).is_ok(), "verify failed on {}", b.name);
        }
    }

    #[test]
    fn case_c_retargets_outer_adapters_already_devirtualized_to_base_lambda() {
        let fn_ty = Ty::Fn(Arc::new(FnTy::new(vec![Ty::Num], Ty::Num)));
        let mut envs: Vec<Vec<EnvSlot>> = vec![
            Vec::new(),
            vec![EnvSlot { ll: "ptr", ty: fn_ty.clone(), cell: false }],
            vec![EnvSlot { ll: "ptr", ty: fn_ty.clone(), cell: false }],
            vec![EnvSlot { ll: "ptr", ty: fn_ty.clone(), cell: false }],
            vec![EnvSlot { ll: "ptr", ty: fn_ty.clone(), cell: false }],
        ];

        // Leaf: `lambda.leaf(env, x, argc) -> x`
        let mut leaf = Body::new("lambda.leaf".into(), (Ty::Num, Repr::F64));
        leaf.env_shape = Some(0);
        let l_env = leaf.new_local(Ty::Undef, Repr::F64, None);
        let l_x = leaf.new_local(Ty::Num, Repr::F64, None);
        let l_argc = leaf.new_local(Ty::Num, Repr::Int, None);
        leaf.params.extend([l_env, l_x, l_argc]);
        leaf.argc = Some(l_argc);
        let lb0 = leaf.new_block();
        leaf.blocks[lb0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(l_x))));

        let make_lambda_adapter =
            |name: &str, env_shape: u32, cur_target: Option<&str>, fty: Ty| -> Body {
                let mut b = Body::new(name.into(), (Ty::Num, Repr::F64));
                b.env_shape = Some(env_shape);
                let env = b.new_local(Ty::Undef, Repr::F64, None);
                let x = b.new_local(Ty::Num, Repr::F64, None);
                let argc = b.new_local(Ty::Num, Repr::Int, None);
                let f = b.new_local(fty, Repr::Int, None);
                let res = b.new_local(Ty::Num, Repr::F64, None);
                b.params.extend([env, x, argc]);
                b.argc = Some(argc);
                let b0 = b.new_block();
                let callee = match cur_target {
                    Some(t) => Callee::Lambda {
                        func: t.into(),
                        closure: Operand::Copy(Place::Local(f)),
                    },
                    None => Callee::Closure(Operand::Copy(Place::Local(f))),
                };
                b.blocks[b0 as usize].stmts.extend([
                    Stmt::new(
                        StmtKind::Assign(
                            Place::Local(f),
                            RValue::Load(Place::Field {
                                base: env,
                                index: 0,
                                owner: FieldOwner::Env(env_shape),
                            }),
                        ),
                        oxc_span::Span::default(),
                    ),
                    Stmt::new(
                        StmtKind::Assign(
                            Place::Local(res),
                            RValue::Call {
                                func: callee,
                                args: vec![
                                    Operand::Copy(Place::Local(x)),
                                    Operand::Copy(Place::Local(argc)),
                                ],
                            },
                        ),
                        oxc_span::Span::default(),
                    ),
                ]);
                b.blocks[b0 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(res))));
                b
            };

        // Inner adapter (`ts.fnadapt.inner`, indirect), dual (`lambda.dual2`, indirect),
        // outer adapter #1 (`ts.fnadapt.60`, already devirtualized in Pass 1 to `Callee::Lambda("lambda.dual2")`),
        // outer adapter #2 (`ts.fnadapt.262`, already devirtualized to `Callee::Lambda("ts.fnadapt.60")`).
        let a_inner = make_lambda_adapter("ts.fnadapt.inner", 1, None, fn_ty.clone());
        let h_dual = make_lambda_adapter("lambda.dual2", 2, None, fn_ty.clone());
        let a_outer1 =
            make_lambda_adapter("ts.fnadapt.60", 3, Some("lambda.dual2"), fn_ty.clone());
        let a_outer2 =
            make_lambda_adapter("ts.fnadapt.262", 4, Some("ts.fnadapt.60"), fn_ty.clone());

        let mut init = Body::new("ts.init.g.getUnsafe".into(), (Ty::Void, Repr::Int));
        init.lazy_init = true;
        let ib0 = init.new_block();
        let l_leaf = init.new_temp(fn_ty.clone(), Repr::Int);
        let l_in = init.new_temp(fn_ty.clone(), Repr::Int);
        let l_dual = init.new_temp(fn_ty.clone(), Repr::Int);
        let l_o1 = init.new_temp(fn_ty.clone(), Repr::Int);
        let l_o2 = init.new_temp(fn_ty, Repr::Int);
        init.blocks[ib0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_leaf),
                    RValue::Closure {
                        func: "lambda.leaf".into(),
                        env: Vec::new(),
                        env_shape: 0,
                        kind: ClosureKind::Fresh,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_in),
                    RValue::Closure {
                        func: "ts.fnadapt.inner".into(),
                        env: vec![Operand::Copy(Place::Local(l_leaf))],
                        env_shape: 1,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_dual),
                    RValue::Closure {
                        func: "lambda.dual2".into(),
                        env: vec![Operand::Copy(Place::Local(l_in))],
                        env_shape: 2,
                        kind: ClosureKind::Fresh,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_o1),
                    RValue::Closure {
                        func: "ts.fnadapt.60".into(),
                        env: vec![Operand::Copy(Place::Local(l_dual))],
                        env_shape: 3,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(l_o2),
                    RValue::Closure {
                        func: "ts.fnadapt.262".into(),
                        env: vec![Operand::Copy(Place::Local(l_o1))],
                        env_shape: 4,
                        kind: ClosureKind::Adapter,
                        function_kind: FunctionKind::NonConstructor,
                    },
                ),
                oxc_span::Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("@g.getUnsafe".into()),
                    RValue::Use(Operand::Copy(Place::Local(l_o2))),
                ),
                oxc_span::Span::default(),
            ),
        ]);
        init.blocks[ib0 as usize].term = Term::Return(None);

        let mut bodies = vec![leaf, a_inner, h_dual, a_outer1, a_outer2, init];
        let mut fn_meta = BTreeMap::new();
        let mut strings = Vec::new();
        let hits = run_with_budget(&mut bodies, &mut envs, &mut fn_meta, &mut strings, 8, 64);
        assert_eq!(hits, 1);

        let o1_spec = bodies
            .iter()
            .find(|b| b.name == "ts.fnadapt.60.spec.0")
            .expect("expected outer adapter #1 specialized even when already Callee::Lambda");
        assert!(o1_spec.blocks[0].stmts.iter().any(|st| matches!(
            &st.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Lambda { func, .. }, .. })
                if func == "lambda.dual2.spec.0"
        )));
        let o2_spec = bodies
            .iter()
            .find(|b| b.name == "ts.fnadapt.262.spec.0")
            .expect("expected outer adapter #2 specialized across the chain");
        assert!(o2_spec.blocks[0].stmts.iter().any(|st| matches!(
            &st.kind,
            StmtKind::Assign(_, RValue::Call { func: Callee::Lambda { func, .. }, .. })
                if func == "ts.fnadapt.60.spec.0"
        )));
        for b in &bodies {
            assert!(crate::verify::verify(b).is_ok(), "verify failed on {}", b.name);
        }

        // Re-running must be a strict fixed point (no redundant no-op clones).
        let hits_again = run_with_budget(&mut bodies, &mut envs, &mut fn_meta, &mut strings, 8, 64);
        assert_eq!(hits_again, 0);
    }
}
