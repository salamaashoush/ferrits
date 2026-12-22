use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::infer::{Analysis, FnSig, Infer, VSlot};
use crate::mir::*;
use crate::ty::{Repr, SumSlot, Ty};

mod unswitch;
#[cfg(test)]
mod tests;

const MAX_LOCALS: usize = 64;
const MAX_STATEMENTS: usize = 48;
const MAX_BLOCKS: usize = 32;
const SMALL_BODY_COST: usize = MAX_LOCALS + MAX_STATEMENTS + MAX_BLOCKS;
const MAX_CALLER_COST: usize = 4096;
const MAX_CALLER_GROWTH: usize = 2048;

struct Template {
    locals: Vec<LocalDecl>,
    params: Vec<LocalId>,
    /// The parameters the body never assigns, which a call may hand its own
    /// local for rather than a copy of it.
    fixed: Vec<bool>,
    stmts: Vec<Stmt>,
    result: Option<Operand>,
    ret: (Ty, Repr),
    is_lambda: bool,
    uses_env: bool,
    has_argc: bool,
}

struct Flow {
    locals: Vec<LocalDecl>,
    params: Vec<LocalId>,
    fixed: Vec<bool>,
    blocks: Vec<Block>,
    ret: (Ty, Repr),
    is_lambda: bool,
    is_adapter: bool,
    uses_env: bool,
    has_argc: bool,
    require_const_argc: bool,
}

struct PrunedFlow {
    locals: Vec<LocalDecl>,
    params: Vec<LocalId>,
    fixed: Vec<bool>,
    blocks: Vec<Block>,
}

#[derive(Clone, Copy)]
struct LambdaSig<'a> {
    locals: &'a [LocalDecl],
    params: &'a [LocalId],
    ret: &'a (Ty, Repr),
    uses_env: bool,
    has_argc: bool,
}

/// Which of `params` nothing in `blocks` assigns.
fn fixed_params(params: &[LocalId], blocks: &[Block]) -> Vec<bool> {
    let mut written: HashSet<LocalId> = HashSet::default();
    for block in blocks {
        for stmt in &block.stmts {
            if let StmtKind::Assign(Place::Local(l), _) = &stmt.kind { written.insert(*l); }
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. } = &block.term { written.insert(*l); }
    }
    params.iter().map(|p| !written.contains(p)).collect()
}

/// The temporaries of an inlined body that are only ever a copy of a parameter
/// nothing writes, folded into that parameter.
///
/// The builder evaluates an argument into a temporary before a call, so a body
/// passing its parameter on holds it twice, and once inlined the temporary is a
/// counted copy of the caller's local where the parameter is the local itself.
/// One assignment of a value nothing changes is that value wherever it is read,
/// in a loop or not.
fn fold_param_copies(locals: &[LocalDecl], params: &[LocalId], fixed: &[bool], blocks: &mut [Block]) {
    let mut defs: HashMap<LocalId, u32> = HashMap::default();
    for block in blocks.iter() {
        for stmt in &block.stmts {
            if let StmtKind::Assign(Place::Local(l), _) = &stmt.kind { *defs.entry(*l).or_default() += 1; }
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. } = &block.term { *defs.entry(*l).or_default() += 2; }
    }
    let fixed: HashSet<LocalId> = params.iter().zip(fixed).filter(|(_, f)| **f).map(|(p, _)| *p).collect();
    let mut alias: HashMap<LocalId, LocalId> = HashMap::default();
    loop {
        let mut grew = false;
        for block in blocks.iter() {
            for stmt in &block.stmts {
                let StmtKind::Assign(Place::Local(t), RValue::Use(Operand::Copy(Place::Local(from)))) = &stmt.kind else { continue };
                let root = alias.get(from).copied().unwrap_or(*from);
                if alias.contains_key(t) || params.contains(t) || defs.get(t) != Some(&1) || !fixed.contains(&root) {
                    continue;
                }
                let (decl, want) = (&locals[*t as usize], &locals[root as usize]);
                let same = decl.ty == want.ty || matches!((&decl.ty, &want.ty), (Ty::Class(_), Ty::Class(_)));
                if decl.boxed || decl.cell || decl.on_stack || !same { continue; }
                // A local that keeps another alive, or that another keeps,
                // is the name the relation is written against.
                if decl.borrows.is_some() || decl.region.is_some() || locals.iter().any(|d| d.borrows == Some(*t) || d.region == Some(*t)) {
                    continue;
                }
                alias.insert(*t, root);
                grew = true;
            }
        }
        if !grew { break; }
    }
    if alias.is_empty() { return; }
    fn subst_place(p: &mut Place, alias: &HashMap<LocalId, LocalId>) {
        match p {
            Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => {
                if let Some(&to) = alias.get(l) { *l = to; }
            }
            Place::Index { base, index } => {
                if let Some(&to) = alias.get(base) { *base = to; }
                subst_operand(index, alias);
            }
            Place::Global(_) => {}
        }
    }
    fn subst_operand(o: &mut Operand, alias: &HashMap<LocalId, LocalId>) {
        if let Operand::Copy(p) | Operand::Move(p) = o { subst_place(p, alias); }
    }
    for block in blocks.iter_mut() {
        block.stmts.retain(|stmt| !matches!(&stmt.kind,
            StmtKind::Assign(Place::Local(t), _) | StmtKind::StorageLive(t) | StmtKind::StorageDead(t) if alias.contains_key(t)));
        for stmt in &mut block.stmts {
            match &mut stmt.kind {
                StmtKind::Assign(p, rv) => {
                    subst_place(p, &alias);
                    operands(rv, |o| subst_operand(o, &alias));
                }
                StmtKind::Eval(rv) => { operands(rv, |o| subst_operand(o, &alias)); }
                _ => {}
            }
        }
        match &mut block.term {
            Term::If { cond, .. } => subst_operand(cond, &alias),
            Term::Switch { scrutinee, .. } => subst_operand(scrutinee, &alias),
            Term::Call { func, args, .. } => {
                callee_operand(func, |o| subst_operand(o, &alias));
                for arg in args { subst_operand(arg, &alias); }
            }
            Term::Return(Some(value)) | Term::Throw { value, .. } => subst_operand(value, &alias),
            _ => {}
        }
    }
}

/// Where each parameter of an inlined body lives in the caller: the caller's
/// own local where the body never writes the parameter and the argument is a
/// plain local the inlined code cannot change, and a fresh copy otherwise.
///
/// The copy was a counted local of its own, so an argument the callee only
/// borrowed took an increment at the call and a release where the inlined body
/// last read it, which a call left out of line never paid. Reading the
/// caller's local instead, the count is the caller's and liveness carries it.
/// A cell or a global may change under a call the inlined body makes, and an
/// argument of another type may be held another way, so those keep the copy.
fn bind_params(
    body: &Body,
    locals: &[LocalDecl],
    params: &[LocalId],
    fixed: &[bool],
    args: &[Operand],
    offset: LocalId,
) -> (HashMap<LocalId, LocalId>, Vec<(LocalId, Operand)>) {
    let mut subst = HashMap::default();
    let mut copies = Vec::new();
    for ((&param, arg), &fixed) in params.iter().zip(args).zip(fixed) {
        let shared = match arg {
            Operand::Copy(Place::Local(a)) if fixed => {
                let decl = &body.locals[*a as usize];
                let want = &locals[param as usize];
                let same = (decl.ty == want.ty || matches!((&decl.ty, &want.ty), (Ty::Class(_), Ty::Class(_))))
                    && decl.repr == want.repr;
                (!decl.boxed && !decl.cell && decl.borrows.is_none() && same).then_some(*a)
            }
            _ => None,
        };
        match shared {
            Some(a) => { subst.insert(param, a); }
            None => copies.push((param + offset, arg.clone())),
        }
    }
    (subst, copies)
}

fn is_vt_method_thunk(name: &str) -> bool {
    name.trim_start_matches('@').starts_with("vt.m.")
}

fn is_helper(name: &str) -> bool {
    let name = name.trim_start_matches('@');
    name.starts_with("ts.class.call.")
        || name.starts_with("ts.desc.call.")
        || name.starts_with("ts.desc.rest_get")
        || name.starts_with("ts.any.")
        || name.starts_with("ts.property.")
        || name.starts_with("ts.unknown.")
        || name.starts_with("ts.drop.")
        || name.starts_with("ts.inspect.")
        || name.starts_with("ts.clone.")
        || name.starts_with("ts.share.")
        || name.starts_with("ts.publish.")
        || name.starts_with("ts.unbox.")
        || name.starts_with("ts.stringify.")
        || (name.starts_with("ts.dynamic.call.") && name.ends_with(".fallback"))
        || (name.starts_with("vt.") && !name.starts_with("vt.m."))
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

/// Returns `Some(uses_env)` if a lambda body's environment parameter (`0`) is
/// either completely unused (`false`) or only read via `RValue::Load(Place::Field
/// { base: 0, owner: FieldOwner::Env(_), .. })` (`true`).
fn check_lambda_env(body: &Body) -> Option<bool> {
    if body.params.first() != Some(&0) {
        return None;
    }
    if let Some(argc) = body.argc
        && (argc == 0 || body.params.last() != Some(&argc))
    {
        return None;
    }
    let mut uses_env = false;
    for block in &body.blocks {
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::StorageLive(0) | StmtKind::StorageDead(0) => return None,
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                StmtKind::Dup(o) | StmtKind::Drop(o) => {
                    if operand_mentions(o, 0) {
                        return None;
                    }
                }
                StmtKind::Assign(
                    Place::Local(dest),
                    RValue::Load(Place::Field { base: 0, owner: FieldOwner::Env(_), .. }),
                ) if *dest != 0 => {
                    uses_env = true;
                }
                StmtKind::Assign(dest, rv) => {
                    if place_mentions(dest, 0) {
                        return None;
                    }
                    let mut bad = false;
                    crate::mir::rvalue_reads(rv, &mut |o| {
                        bad |= operand_mentions(o, 0);
                    });
                    if bad {
                        return None;
                    }
                }
                StmtKind::Eval(rv) => {
                    let mut bad = false;
                    crate::mir::rvalue_reads(rv, &mut |o| {
                        bad |= operand_mentions(o, 0);
                    });
                    if bad {
                        return None;
                    }
                }
            }
        }
        let term_bad = match &block.term {
            Term::Goto(_) | Term::Return(None) | Term::Park | Term::Resume | Term::Unreachable => false,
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
            return None;
        }
    }
    Some(uses_env)
}

fn is_fn_adapter(name: &str) -> bool {
    name.trim_start_matches('@').starts_with("ts.fnadapt.")
}

/// Identifies locals in a lambda body that hold an existing cell pointer loaded
/// strictly once from the closure's environment (`Place::Field { base: 0, owner:
/// FieldOwner::Env(_), .. }`) and never allocated via `RValue::NewCell`.
fn env_borrowed_cells(body: &Body) -> Vec<bool> {
    let n = body.locals.len();
    let mut result = vec![false; n];
    if body.env_shape.is_none() || body.params.first() != Some(&0) {
        return result;
    }
    let mut assign_count = vec![0u32; n];
    let mut env_load_count = vec![0u32; n];
    let mut saw_new_cell = vec![false; n];
    for block in &body.blocks {
        for stmt in &block.stmts {
            if let StmtKind::Assign(Place::Local(id), rv) = &stmt.kind {
                let idx = *id as usize;
                if idx < n {
                    assign_count[idx] = assign_count[idx].saturating_add(1);
                    match rv {
                        RValue::Load(Place::Field {
                            base: 0,
                            owner: FieldOwner::Env(_),
                            ..
                        }) => {
                            env_load_count[idx] = env_load_count[idx].saturating_add(1);
                        }
                        RValue::NewCell(_) => {
                            saw_new_cell[idx] = true;
                        }
                        _ => {}
                    }
                }
            }
        }
        if let Some(w) = crate::mir::terminator_writes(&block.term) {
            let idx = w as usize;
            if idx < n {
                assign_count[idx] = assign_count[idx].saturating_add(2);
            }
        }
    }
    for (idx, decl) in body.locals.iter().enumerate() {
        let id = idx as LocalId;
        if id != 0
            && !body.params.contains(&id)
            && decl.cell
            && decl.boxed
            && decl.borrows.is_none()
            && decl.group.is_none()
            && decl.region.is_none()
            && !decl.trusted
            && !saw_new_cell[idx]
            && assign_count[idx] == 1
            && env_load_count[idx] == 1
        {
            result[idx] = true;
        }
    }
    result
}

fn eligible(body: &Body, env_cells: &[bool]) -> bool {
    let max_locals = if (is_vt_method_thunk(&body.name) || is_fn_adapter(&body.name))
        && body.argc.is_some()
    {
        384
    } else if is_vt_method_thunk(&body.name) || is_fn_adapter(&body.name) {
        160
    } else {
        MAX_LOCALS
    };
    !body.is_entry && !body.is_worker && !body.is_teardown && !body.is_async && !body.is_generator
        && !body.returns_bits && !body.noinline && !body.is_module_init && !body.lazy_init
        && !body.small
        && (body.env_shape.is_none() || check_lambda_env(body).is_some())
        && body.coroutine.is_none()
        && !is_helper(&body.name)
        // Keep multi-arm `ts.desc.get.*` dispatchers outlined so callers keep
        // `Callee::Static` calls eligible for CSE and the emitter's 1-slot TLS
        // Field/Const IC without bloating hot loops.
        && !(body.name.trim_start_matches('@').starts_with("ts.desc.get.") && body.blocks.len() >= 6)
        && body.locals.len() <= max_locals
        && !body.params.iter().any(|&p| body.locals[p as usize].boxed)
        && !body.locals.iter().enumerate().any(|(idx, l)| {
            if env_cells.get(idx).copied().unwrap_or(false) {
                return false;
            }
            l.cell
                || (l.boxed && l.borrows.is_none())
                || l.group.is_some()
                || l.region.is_some()
                || l.trusted
        })
}

fn simple_place(place: &Place) -> bool {
    match place {
        Place::Local(_) | Place::Global(_) | Place::Field { .. } | Place::Cell(_) => true,
        Place::Index { index, .. } => simple(index),
    }
}

fn simple_dest(body: &Body, env_cells: &[bool], place: &Place) -> bool {
    match place {
        Place::Local(_) | Place::Field { .. } => true,
        Place::Index { index, .. } => simple(index),
        Place::Cell(l) => {
            env_cells.get(*l as usize).copied().unwrap_or(false)
                || body
                    .locals
                    .get(*l as usize)
                    .is_some_and(|d| !d.cell && d.borrows.is_some())
        }
        Place::Global(_) => false,
    }
}

fn simple(o: &Operand) -> bool {
    match o {
        Operand::Copy(p) | Operand::Move(p) => simple_place(p),
        Operand::Const(_) => true,
    }
}

fn rename_local(l: &mut LocalId, offset: LocalId, subst: &HashMap<LocalId, LocalId>) {
    *l = subst.get(l).copied().unwrap_or(*l + offset);
}

fn rename_place(place: &mut Place, offset: LocalId, subst: &HashMap<LocalId, LocalId>) {
    match place {
        Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => rename_local(l, offset, subst),
        Place::Index { base, index } => {
            rename_local(base, offset, subst);
            rename_operand(index, offset, subst);
        }
        Place::Global(_) => {}
    }
}

fn rename_operand(operand: &mut Operand, offset: LocalId, subst: &HashMap<LocalId, LocalId>) {
    if let Operand::Copy(place) | Operand::Move(place) = operand {
        rename_place(place, offset, subst);
    }
}

fn callee_operand(func: &mut Callee, mut visit: impl FnMut(&mut Operand)) -> bool {
    match func {
        Callee::Static(_) | Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..) => true,
        Callee::Virtual { recv, .. }
        | Callee::Closure(recv)
        | Callee::Bound { witness: recv, .. }
        | Callee::Lambda { closure: recv, .. } => {
            visit(recv);
            true
        }
        Callee::Foreign { .. } => false,
    }
}

fn is_throwing_rt_stmt(kind: &StmtKind) -> bool {
    match kind {
        StmtKind::Eval(RValue::Call { func: Callee::Runtime(name), .. })
        | StmtKind::Assign(Place::Local(_), RValue::Call { func: Callee::Runtime(name), .. }) => {
            !crate::rt::find(name).is_some_and(|r| r.flags.has(crate::rt::Flag::NOUNWIND))
        }
        _ => false,
    }
}

fn outer_unwind(body: &Body, unwind: Option<BlockId>) -> bool {
    unwind.is_none_or(|pad| {
        let pad = &body.blocks[pad as usize];
        pad.stmts.is_empty() && matches!(pad.term, Term::Resume)
    })
}

fn compact_flow_locals(
    locals: &[LocalDecl],
    params: &[LocalId],
    fixed: &[bool],
    mut blocks: Vec<Block>,
) -> (Vec<LocalDecl>, Vec<LocalId>, Vec<bool>, Vec<Block>) {
    let n = locals.len();
    let mut used = vec![false; n];
    for &p in params {
        if let Some(slot) = used.get_mut(p as usize) {
            *slot = true;
        }
    }
    for blk in &blocks {
        for st in &blk.stmts {
            let (reads, write) = crate::mir::statement_effects(&st.kind);
            for r in reads {
                if let Some(slot) = used.get_mut(r as usize) {
                    *slot = true;
                }
            }
            if let Some(w) = write
                && let Some(slot) = used.get_mut(w as usize)
            {
                *slot = true;
            }
            if let StmtKind::StorageLive(l) | StmtKind::StorageDead(l) = st.kind
                && let Some(slot) = used.get_mut(l as usize)
            {
                *slot = true;
            }
        }
        for r in crate::mir::terminator_reads(&blk.term) {
            if let Some(slot) = used.get_mut(r as usize) {
                *slot = true;
            }
        }
        if let Some(w) = crate::mir::terminator_writes(&blk.term)
            && let Some(slot) = used.get_mut(w as usize)
        {
            *slot = true;
        }
    }
    loop {
        let mut grew = false;
        for (i, decl) in locals.iter().enumerate() {
            if !used[i] {
                continue;
            }
            for dep in [decl.borrows, decl.region].into_iter().flatten() {
                if let Some(slot) = used.get_mut(dep as usize)
                    && !*slot
                {
                    *slot = true;
                    grew = true;
                }
            }
        }
        if !grew {
            break;
        }
    }
    if used.iter().all(|&u| u) {
        return (locals.to_vec(), params.to_vec(), fixed.to_vec(), blocks);
    }
    let mut map: HashMap<LocalId, LocalId> = HashMap::default();
    let mut new_locals = Vec::new();
    for (old_idx, &keep) in used.iter().enumerate() {
        if keep {
            let new_id = new_locals.len() as LocalId;
            map.insert(old_idx as LocalId, new_id);
            new_locals.push(locals[old_idx].clone());
        }
    }
    for decl in &mut new_locals {
        if let Some(b) = &mut decl.borrows {
            remap_local_id(b, &map);
        }
        if let Some(r) = &mut decl.region {
            remap_local_id(r, &map);
        }
    }
    let new_params: Vec<LocalId> = params.iter().map(|p| map[p]).collect();
    for blk in &mut blocks {
        remap_block_locals(blk, &map);
    }
    (new_locals, new_params, fixed.to_vec(), blocks)
}

fn flow(body: &Body) -> Option<Flow> {
    let is_adapter = is_fn_adapter(&body.name);
    let is_vt_m = is_vt_method_thunk(&body.name);
    let base_max_blocks = if is_adapter || is_vt_m { 64 } else { MAX_BLOCKS };
    let base_max_stmts = if is_adapter || is_vt_m { 128 } else { MAX_STATEMENTS };
    let (is_lambda, uses_env) = if body.env_shape.is_some() {
        (true, check_lambda_env(body)?)
    } else {
        (false, false)
    };
    let has_argc = body.argc.is_some()
        && body.params.last() == body.argc.as_ref()
        && (is_lambda || is_vt_m);
    let (max_blocks, max_stmts) = if is_vt_m && has_argc {
        (200, 512)
    } else if is_adapter && has_argc {
        (256, 512)
    } else {
        (base_max_blocks, base_max_stmts)
    };
    let env_cells = env_borrowed_cells(body);
    let total_stmts: usize = body.blocks.iter().map(|b| b.stmts.len()).sum();
    if !eligible(body, &env_cells) || body.blocks.len() > max_blocks || total_stmts > max_stmts {
        return None;
    }
    let base_max_locals = if is_adapter {
        160
    } else if is_vt_m {
        256
    } else {
        MAX_LOCALS
    };
    let require_const_argc = body.blocks.len() > base_max_blocks
        || total_stmts > base_max_stmts
        || body.locals.len() > base_max_locals;
    let mut blocks = body.blocks.clone();
    for block in &mut blocks {
        if block.catches { return None; }
        for stmt in &mut block.stmts {
            let splittable_dest = matches!(&stmt.kind, StmtKind::Eval(_) | StmtKind::Assign(Place::Local(_), _));
            let rv = match &mut stmt.kind {
                StmtKind::Assign(dest, rv) if simple_dest(body, &env_cells, dest) => rv,
                StmtKind::Eval(rv) => rv,
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => continue,
                _ => return None,
            };
            let mut valid = true;
            if !operands(rv, |o| valid &= simple(o)) || !valid { return None; }
            if let RValue::Call { func: Callee::Runtime(name), .. } = rv
                && !crate::rt::find(name).is_some_and(|r| r.flags.has(crate::rt::Flag::NOUNWIND))
                && !splittable_dest
            { return None; }
            if let RValue::Call { func: Callee::Native(sig), .. } = rv
                && sig.unwinds()
            { return None; }
        }
        match &mut block.term {
            Term::Goto(_) | Term::Resume | Term::Unreachable => {}
            Term::Return(value) if value.as_ref().is_none_or(simple) => {}
            Term::If { cond, .. } if simple(cond) => {}
            Term::Switch { scrutinee, .. } if simple(scrutinee) => {}
            Term::Call { func, args, dest, unwind, .. }
                if !matches!(func, Callee::Closure(_))
                    || block.unlikely
                    || body.argc.is_some()
                    || is_adapter =>
            {
                let mut valid = true;
                if !callee_operand(func, |o| valid &= simple(o))
                    || !valid
                    || !args.iter().all(simple)
                    || !dest.as_ref().is_none_or(|p| matches!(p, Place::Local(_)))
                    || !outer_unwind(body, *unwind)
                {
                    return None;
                }
            }
            Term::Throw { value, unwind } if simple(value) && outer_unwind(body, *unwind) => {}
            _ => return None,
        }
    }
    let fixed = fixed_params(&body.params, &blocks);
    fold_param_copies(&body.locals, &body.params, &fixed, &mut blocks);
    let (locals, params, fixed, blocks) = compact_flow_locals(&body.locals, &body.params, &fixed, blocks);
    Some(Flow {
        locals,
        params,
        fixed,
        blocks,
        ret: body.ret.clone(),
        is_lambda,
        is_adapter,
        uses_env,
        has_argc,
        require_const_argc,
    })
}

fn operands(rv: &mut RValue, mut visit: impl FnMut(&mut Operand)) -> bool {
    match rv {
        RValue::Use(o)
        | RValue::Unary(_, o)
        | RValue::Cast { val: o, .. }
        | RValue::Len(o)
        // A view or tagged-box operation over one value: inlined, the caller
        // sees the underlying local and `fold` / devirt can collapse it.
        | RValue::SumNew { value: o, .. }
        | RValue::SumGet { value: o, .. }
        | RValue::SumTag(o)
        | RValue::SumRetag { value: o, .. }
        | RValue::DescIs { value: o, .. }
        | RValue::DescWord(o)
        | RValue::DescId(o)
        | RValue::IsInstance { value: o, .. }
        | RValue::IsExactClass { value: o, .. }
        | RValue::UnionTag { value: o, .. }
        | RValue::UnionIndex(o)
        | RValue::IfaceNew { value: o, .. }
        | RValue::Recast { value: o, .. }
        | RValue::ViewOf { value: o, .. }
        | RValue::IfaceIdentity(o)
        | RValue::Box(o, _)
        | RValue::Unbox(o, _)
        | RValue::ToBits(o)
        | RValue::FromBits(o, _) => visit(o),
        RValue::Load(place) => {
            let mut operand = Operand::Copy(place.clone());
            visit(&mut operand);
            let Operand::Copy(renamed) = operand else { unreachable!() };
            *place = renamed;
        }
        RValue::Binary(_, a, b) => { visit(a); visit(b); }
        RValue::Integer { args, .. }
        | RValue::Array { items: args, .. }
        | RValue::ConcatN(args)
        | RValue::Call { func: Callee::Static(_) | Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..), args } => {
            for arg in args { visit(arg); }
        }
        RValue::Call { func: Callee::Lambda { closure, .. }, args } => {
            visit(closure);
            for arg in args { visit(arg); }
        }
        RValue::Tuple { items, length, .. } => {
            visit(length);
            for item in items { visit(item); }
        }
        // Constructors that can run user code need a separate call with its own unwind edge.
        RValue::New { args, ctor: false, .. } if args.is_empty() => {}
        // A record built a field at a time, which the caller may take apart
        // once it is the caller's.
        RValue::Object { fields, spread, .. } => {
            for field in fields { visit(field); }
            for (word, _) in spread { visit(word); }
        }
        RValue::Closure {
            env,
            kind: ClosureKind::Static | ClosureKind::Fresh | ClosureKind::Adapter,
            ..
        } => {
            for arg in env { visit(arg); }
        }
        _ => return false,
    }
    true
}

fn template(body: &Body) -> Option<Template> {
    let env_cells = env_borrowed_cells(body);
    if !eligible(body, &env_cells) { return None; }
    let (is_lambda, uses_env) = if body.env_shape.is_some() {
        (true, check_lambda_env(body)?)
    } else {
        (false, false)
    };
    let has_argc = is_lambda && body.argc.is_some();
    let first = body.blocks.first()?;
    let Term::Return(result) = &first.term else { return None };
    if first.stmts.len() > MAX_STATEMENTS { return None; }
    if result.as_ref().is_some_and(|o| !simple(o)) { return None; }
    let mut stmts = first.stmts.clone();
    for stmt in &mut stmts {
        let rv = match &mut stmt.kind {
            StmtKind::Assign(dest, rv) if simple_dest(body, &env_cells, dest) => rv,
            StmtKind::Eval(rv) => rv,
            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => continue,
            _ => return None,
        };
        let mut valid = true;
        if !operands(rv, |o| valid &= simple(o)) || !valid { return None; }
        if let RValue::Call { func: Callee::Runtime(name), .. } = rv
            && !crate::rt::find(name).is_some_and(|r| r.flags.has(crate::rt::Flag::NOUNWIND))
        { return None; }
        if let RValue::Call { func: Callee::Native(sig), .. } = rv
            && sig.unwinds()
        { return None; }
    }
    let fixed = fixed_params(&body.params, std::slice::from_ref(first));
    let mut block = first.clone();
    block.stmts = stmts;
    block.term = Term::Return(result.clone());
    fold_param_copies(&body.locals, &body.params, &fixed, std::slice::from_mut(&mut block));
    let Term::Return(result) = block.term else { unreachable!() };
    Some(Template {
        locals: body.locals.clone(),
        params: body.params.clone(),
        fixed,
        stmts: block.stmts,
        result,
        ret: body.ret.clone(),
        is_lambda,
        uses_env,
        has_argc,
    })
}

fn operand_ty_repr(body: &Body, op: &Operand) -> Option<(Ty, Repr)> {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            let d = body.locals.get(*l as usize)?;
            (!d.boxed && !d.cell).then(|| (d.ty.clone(), d.repr))
        }
        Operand::Const(Const::Int(_)) => Some((Ty::Num, Repr::Int)),
        Operand::Const(Const::F64(_)) => Some((Ty::Num, Repr::F64)),
        Operand::Const(Const::Bool(_)) => Some((Ty::Bool, Repr::Int)),
        Operand::Const(Const::Null) => Some((Ty::Null, Repr::F64)),
        Operand::Const(Const::Undef) => Some((Ty::Undef, Repr::F64)),
        Operand::Const(Const::Str(_)) => Some((Ty::Str, Repr::F64)),
        _ => None,
    }
}

fn inline_ty_equiv(got: &Ty, want: &Ty) -> bool {
    if got == want {
        return true;
    }
    match (got, want) {
        (Ty::Any | Ty::Unknown, Ty::Any | Ty::Unknown) => true,
        (Ty::Array(a), Ty::Array(b)) | (Ty::Dict(a), Ty::Dict(b)) => inline_ty_equiv(a, b),
        (Ty::Opt(a, na), Ty::Opt(b, nb)) => na == nb && inline_ty_equiv(a, b),
        _ => {
            (got.is_num() && want.is_num())
                || (got.is_bool() && want.is_bool())
                || (got.is_str() && want.is_str())
        }
    }
}

fn inline_ty_compatible(got: &Ty, got_repr: Repr, want: &Ty, want_repr: Repr) -> bool {
    if got.is_num() && want.is_num() {
        return true;
    }
    if got.ll_repr(got_repr) != want.ll_repr(want_repr) {
        return false;
    }
    inline_ty_equiv(got, want)
        || matches!((got.inner(), want.inner()), (Ty::Class(_), Ty::Class(_)))
        || (matches!(got, Ty::Null | Ty::Undef) && matches!(want, Ty::Opt(..)))
}

fn lambda_call_compatible(
    body: &Body,
    closure: &Operand,
    args: &[Operand],
    dest: Option<&Place>,
    sig: LambdaSig<'_>,
) -> Option<LocalId> {
    let expected_args = if sig.has_argc {
        sig.params.len().checked_sub(1)?
    } else {
        sig.params.len()
    };
    if args.is_empty() || args.len() != expected_args {
        return None;
    }
    let Some(Place::Local(clo_local)) = closure.place() else { return None };
    let clo_decl = body.locals.get(*clo_local as usize)?;
    if clo_decl.boxed || clo_decl.cell {
        return None;
    }
    if !sig.uses_env && !matches!(clo_decl.ty, Ty::Fn(_)) {
        return None;
    }
    match dest {
        None => {
            if sig.ret.0 != Ty::Void {
                return None;
            }
        }
        Some(Place::Local(d)) => {
            let dd = body.locals.get(*d as usize)?;
            if dd.boxed || dd.cell {
                return None;
            }
            if !inline_ty_compatible(&sig.ret.0, sig.ret.1, &dd.ty, dd.repr) {
                return None;
            }
        }
        Some(_) => return None,
    }
    let user_args = if sig.has_argc { args } else { &args[..args.len() - 1] };
    let user_params = sig.params.get(1..)?;
    if user_args.len() != user_params.len() {
        return None;
    }
    for (&param, arg) in user_params.iter().zip(user_args) {
        let want = sig.locals.get(param as usize)?;
        if want.boxed || want.cell {
            return None;
        }
        let (arg_ty, arg_repr) = operand_ty_repr(body, arg)?;
        if !inline_ty_compatible(&arg_ty, arg_repr, &want.ty, want.repr) {
            return None;
        }
    }
    Some(*clo_local)
}

/// Prune unreachable branches of a flow when the caller passes a constant
/// argument count `const_argc` and/or known-length unmutated `RValue::Array`
/// rest arguments (`const_arg_lens`), so dead `argc < N` / `argc >= N` /
/// `rest.length` arms are never cloned or charged against `MAX_CALLER_GROWTH`.
/// Also substitutes known constant integers/booleans into kept blocks, strips
/// dead constant-comparison statements, merges linear single-predecessor `Goto`
/// chains, and compacts dead non-parameter locals.
fn prune_const_argc_flow(
    flow: &Flow,
    const_argc: Option<i64>,
    const_arg_lens: &[(usize, i64)],
) -> Option<PrunedFlow> {
    let has_const_argc = const_argc.is_some()
        && flow.has_argc
        && flow.fixed.last().copied().unwrap_or(false);
    if !has_const_argc && const_arg_lens.is_empty() {
        return None;
    }
    let n = flow.locals.len();
    let mut def_count = vec![0u32; n];
    for (&p, &f) in flow.params.iter().zip(&flow.fixed) {
        def_count[p as usize] = if f { 1 } else { 2 };
    }
    for blk in &flow.blocks {
        for st in &blk.stmts {
            if let Some(w) = crate::mir::statement_effects(&st.kind).1 {
                def_count[w as usize] = def_count[w as usize].saturating_add(1);
            }
        }
        if let Some(w) = crate::mir::terminator_writes(&blk.term) {
            def_count[w as usize] = def_count[w as usize].saturating_add(2);
        }
    }
    let mut known_int: Vec<Option<i64>> = vec![None; n];
    let mut known_bool: Vec<Option<bool>> = vec![None; n];
    let mut known_arr_len: Vec<Option<i64>> = vec![None; n];
    if has_const_argc
        && let Some(&argc_local) = flow.params.last()
    {
        known_int[argc_local as usize] = const_argc;
    }
    for &(pidx, len) in const_arg_lens {
        if flow.fixed.get(pidx).copied().unwrap_or(false)
            && let Some(&pl) = flow.params.get(pidx)
        {
            known_arr_len[pl as usize] = Some(len);
        }
    }
    let eval_int = |op: &Operand, ki: &[Option<i64>]| -> Option<i64> {
        match op {
            Operand::Const(Const::Int(v)) => Some(*v),
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => ki[*l as usize],
            _ => None,
        }
    };
    let eval_bool = |op: &Operand, kb: &[Option<bool>]| -> Option<bool> {
        match op {
            Operand::Const(Const::Bool(b)) => Some(*b),
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => kb[*l as usize],
            _ => None,
        }
    };
    for _ in 0..8 {
        let mut grew = false;
        for blk in &flow.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
                if def_count[*l as usize] != 1 {
                    continue;
                }
                match rv {
                    RValue::Use(o) => {
                        if known_int[*l as usize].is_none()
                            && let Some(v) = eval_int(o, &known_int)
                        {
                            known_int[*l as usize] = Some(v);
                            grew = true;
                        }
                        if known_bool[*l as usize].is_none()
                            && let Some(b) = eval_bool(o, &known_bool)
                        {
                            known_bool[*l as usize] = Some(b);
                            grew = true;
                        }
                        if known_arr_len[*l as usize].is_none()
                            && let Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) = o
                            && let Some(len) = known_arr_len[*src as usize]
                        {
                            known_arr_len[*l as usize] = Some(len);
                            grew = true;
                        }
                    }
                    RValue::Load(Place::Local(src)) => {
                        if known_int[*l as usize].is_none()
                            && let Some(v) = known_int[*src as usize]
                        {
                            known_int[*l as usize] = Some(v);
                            grew = true;
                        }
                        if known_bool[*l as usize].is_none()
                            && let Some(b) = known_bool[*src as usize]
                        {
                            known_bool[*l as usize] = Some(b);
                            grew = true;
                        }
                        if known_arr_len[*l as usize].is_none()
                            && let Some(len) = known_arr_len[*src as usize]
                        {
                            known_arr_len[*l as usize] = Some(len);
                            grew = true;
                        }
                    }
                    RValue::Call {
                        func: Callee::Runtime("ts_array_own_rest" | "ts_array_lend"),
                        args,
                    } if args.len() == 1 => {
                        if known_arr_len[*l as usize].is_none()
                            && let Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) =
                                &args[0]
                            && let Some(len) = known_arr_len[*src as usize]
                        {
                            known_arr_len[*l as usize] = Some(len);
                            grew = true;
                        }
                    }
                    RValue::Len(arr_op) => {
                        if known_int[*l as usize].is_none()
                            && let Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) =
                                arr_op
                            && let Some(len) = known_arr_len[*src as usize]
                        {
                            known_int[*l as usize] = Some(len);
                            grew = true;
                        }
                    }
                    RValue::Unary(UnOp::Not, o) => {
                        if known_bool[*l as usize].is_none()
                            && let Some(b) = eval_bool(o, &known_bool)
                        {
                            known_bool[*l as usize] = Some(!b);
                            grew = true;
                        }
                    }
                    RValue::Binary(op, a, b) => {
                        if let (Some(av), Some(bv)) = (eval_int(a, &known_int), eval_int(b, &known_int)) {
                            match op {
                                BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge | BinOp::Eq | BinOp::Ne => {
                                    if known_bool[*l as usize].is_none() {
                                        let res = match op {
                                            BinOp::Lt => av < bv,
                                            BinOp::Le => av <= bv,
                                            BinOp::Gt => av > bv,
                                            BinOp::Ge => av >= bv,
                                            BinOp::Eq => av == bv,
                                            BinOp::Ne => av != bv,
                                            _ => unreachable!(),
                                        };
                                        known_bool[*l as usize] = Some(res);
                                        grew = true;
                                    }
                                }
                                BinOp::Add | BinOp::Sub => {
                                    if known_int[*l as usize].is_none()
                                        && let Some(res) = if *op == BinOp::Add {
                                            av.checked_add(bv)
                                        } else {
                                            av.checked_sub(bv)
                                        }
                                    {
                                        known_int[*l as usize] = Some(res);
                                        grew = true;
                                    }
                                }
                                _ => {}
                            }
                        } else if let (Some(av), Some(bv)) =
                            (eval_bool(a, &known_bool), eval_bool(b, &known_bool))
                            && known_bool[*l as usize].is_none()
                        {
                            let res = match op {
                                BinOp::BitAnd => Some(av && bv),
                                BinOp::BitOr => Some(av || bv),
                                BinOp::BitXor => Some(av ^ bv),
                                BinOp::Eq => Some(av == bv),
                                BinOp::Ne => Some(av != bv),
                                _ => None,
                            };
                            if let Some(res) = res {
                                known_bool[*l as usize] = Some(res);
                                grew = true;
                            }
                        }
                    }
                    _ => {}
                }
            }
        }
        if !grew {
            break;
        }
    }

    // Fast reachability pre-scan over `&flow.blocks` before cloning any block.
    let folded_target = |term: &Term| -> Option<BlockId> {
        match term {
            Term::If { cond, then, else_ } => {
                eval_bool(cond, &known_bool).map(|b| if b { *then } else { *else_ })
            }
            Term::Switch { scrutinee, arms, default } => {
                if arms.iter().all(|(c, _)| matches!(c, Const::Int(_)))
                    && let Some(v) = eval_int(scrutinee, &known_int)
                {
                    let target = arms
                        .iter()
                        .find_map(|(c, t)| matches!(c, Const::Int(val) if *val == v).then_some(*t))
                        .unwrap_or(*default);
                    Some(target)
                } else {
                    None
                }
            }
            _ => None,
        }
    };

    let mut remap: Vec<Option<BlockId>> = vec![None; flow.blocks.len()];
    let mut order: Vec<BlockId> = Vec::new();
    let mut work = vec![ENTRY];
    let mut folded_any = false;
    remap[ENTRY as usize] = Some(0);
    order.push(ENTRY);
    while let Some(b) = work.pop() {
        let term = &flow.blocks[b as usize].term;
        if let Some(target) = folded_target(term) {
            folded_any = true;
            if remap[target as usize].is_none() {
                let id = order.len() as BlockId;
                remap[target as usize] = Some(id);
                order.push(target);
                work.push(target);
            }
        } else {
            for s in term.successors() {
                if remap[s as usize].is_none() {
                    let id = order.len() as BlockId;
                    remap[s as usize] = Some(id);
                    order.push(s);
                    work.push(s);
                }
            }
        }
    }
    if !folded_any {
        return None;
    }

    let mut kept = Vec::with_capacity(order.len());
    for old in order {
        let mut blk = flow.blocks[old as usize].clone();
        if let Some(target) = folded_target(&blk.term) {
            blk.term = Term::Goto(remap[target as usize].expect("reachable target remapped"));
        } else {
            let map_id = |b: &mut BlockId| {
                *b = remap[*b as usize].expect("reachable successor remapped");
            };
            match &mut blk.term {
                Term::Goto(next) => map_id(next),
                Term::If { then, else_, .. } => {
                    map_id(then);
                    map_id(else_);
                }
                Term::Switch { arms, default, .. } => {
                    for (_, t) in arms {
                        map_id(t);
                    }
                    map_id(default);
                }
                Term::Call { ret, unwind, .. } | Term::Await { ret, unwind, .. } => {
                    map_id(ret);
                    if let Some(pad) = unwind {
                        map_id(pad);
                    }
                }
                Term::Yield { ret, .. } => map_id(ret),
                Term::Throw { unwind: Some(pad), .. } => map_id(pad),
                _ => {}
            }
        }
        kept.push(blk);
    }

    // Substitute known constant i64 / bool reads inside kept blocks so nested
    // calls receive literal `argc` and dead pure computations are stripped.
    let const_for_local = |l: LocalId| -> Option<Const> {
        let li = l as usize;
        let d = flow.locals.get(li)?;
        if d.boxed || d.cell {
            return None;
        }
        if let Some(v) = known_int[li]
            && d.ty.is_num()
            && d.repr == Repr::Int
        {
            return Some(Const::Int(v));
        }
        if let Some(b) = known_bool[li]
            && d.ty.is_bool()
        {
            return Some(Const::Bool(b));
        }
        None
    };
    fn subst_const_op(op: &mut Operand, const_for: &dyn Fn(LocalId) -> Option<Const>) {
        match op {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                if let Some(c) = const_for(*l) {
                    *op = Operand::Const(c);
                }
            }
            Operand::Copy(Place::Index { index, .. }) | Operand::Move(Place::Index { index, .. }) => {
                subst_const_op(index, const_for);
            }
            _ => {}
        }
    }
    for blk in &mut kept {
        for st in &mut blk.stmts {
            match &mut st.kind {
                StmtKind::Assign(dest, rv) => {
                    if let Place::Index { index, .. } = dest {
                        subst_const_op(index, &const_for_local);
                    }
                    match rv {
                        RValue::Load(Place::Local(l)) => {
                            if let Some(c) = const_for_local(*l) {
                                *rv = RValue::Use(Operand::Const(c));
                            }
                        }
                        RValue::Load(Place::Index { index, .. }) => {
                            subst_const_op(index, &const_for_local);
                        }
                        RValue::Load(_) => {}
                        other => {
                            let _ = operands(other, |o| subst_const_op(o, &const_for_local));
                        }
                    }
                }
                StmtKind::Eval(rv) => match rv {
                    RValue::Load(Place::Local(l)) => {
                        if let Some(c) = const_for_local(*l) {
                            *rv = RValue::Use(Operand::Const(c));
                        }
                    }
                    RValue::Load(Place::Index { index, .. }) => {
                        subst_const_op(index, &const_for_local);
                    }
                    RValue::Load(_) => {}
                    other => {
                        let _ = operands(other, |o| subst_const_op(o, &const_for_local));
                    }
                },
                StmtKind::StorageLive(_)
                | StmtKind::StorageDead(_)
                | StmtKind::Dup(_)
                | StmtKind::Drop(_) => {}
            }
        }
        match &mut blk.term {
            Term::If { cond, .. } => subst_const_op(cond, &const_for_local),
            Term::Switch { scrutinee, .. } => subst_const_op(scrutinee, &const_for_local),
            Term::Call { func, args, dest, .. } => {
                let _ = callee_operand(func, |o| subst_const_op(o, &const_for_local));
                for a in args {
                    subst_const_op(a, &const_for_local);
                }
                if let Some(Place::Index { index, .. }) = dest {
                    subst_const_op(index, &const_for_local);
                }
            }
            Term::Return(Some(o)) | Term::Throw { value: o, .. } => {
                subst_const_op(o, &const_for_local);
            }
            _ => {}
        }
    }

    let compact_blocks = |blocks: &[Block]| -> Vec<Block> {
        let mut remap: Vec<Option<BlockId>> = vec![None; blocks.len()];
        let mut order: Vec<BlockId> = Vec::new();
        let mut work = vec![ENTRY];
        remap[ENTRY as usize] = Some(0);
        order.push(ENTRY);
        while let Some(b) = work.pop() {
            for s in blocks[b as usize].term.successors() {
                if remap[s as usize].is_none() {
                    let id = order.len() as BlockId;
                    remap[s as usize] = Some(id);
                    order.push(s);
                    work.push(s);
                }
            }
        }
        let mut out = Vec::with_capacity(order.len());
        for old in order {
            let mut blk = blocks[old as usize].clone();
            let map_id = |b: &mut BlockId| {
                *b = remap[*b as usize].expect("reachable successor remapped");
            };
            match &mut blk.term {
                Term::Goto(next) => map_id(next),
                Term::If { then, else_, .. } => {
                    map_id(then);
                    map_id(else_);
                }
                Term::Switch { arms, default, .. } => {
                    for (_, t) in arms {
                        map_id(t);
                    }
                    map_id(default);
                }
                Term::Call { ret, unwind, .. } | Term::Await { ret, unwind, .. } => {
                    map_id(ret);
                    if let Some(pad) = unwind {
                        map_id(pad);
                    }
                }
                Term::Yield { ret, .. } => map_id(ret),
                Term::Throw { unwind: Some(pad), .. } => map_id(pad),
                _ => {}
            }
            out.push(blk);
        }
        out
    };

    // Strip dead pure assignments to locals whose constant values only fed folded branches.
    for _ in 0..4 {
        let mut read_count = vec![0u32; n];
        for blk in &kept {
            for st in &blk.stmts {
                for r in crate::mir::statement_effects(&st.kind).0 {
                    read_count[r as usize] = read_count[r as usize].saturating_add(1);
                }
            }
            for r in crate::mir::terminator_reads(&blk.term) {
                read_count[r as usize] = read_count[r as usize].saturating_add(1);
            }
        }
        let mut removed = false;
        for blk in &mut kept {
            let before = blk.stmts.len();
            blk.stmts.retain(|st| {
                !matches!(
                    &st.kind,
                    StmtKind::Assign(Place::Local(l), rv)
                        if !flow.params.contains(l)
                            && read_count[*l as usize] == 0
                            && (known_int[*l as usize].is_some() || known_bool[*l as usize].is_some())
                            && matches!(
                                rv,
                                RValue::Use(_)
                                    | RValue::Load(Place::Local(_))
                                    | RValue::Len(_)
                                    | RValue::Unary(_, _)
                                    | RValue::Binary(_, _, _)
                            )
                )
            });
            if blk.stmts.len() != before {
                removed = true;
            }
        }
        if !removed {
            break;
        }
    }

    // Collapse trivial linear single-predecessor `Goto` chains (e.g. pruned `argc > N` ladders).
    let mut merged_any = false;
    loop {
        let mut pred_count = vec![0u32; kept.len()];
        for blk in &kept {
            for s in blk.term.successors() {
                pred_count[s as usize] = pred_count[s as usize].saturating_add(1);
            }
        }
        let mut merged_pass = false;
        for a in 0..kept.len() {
            let Term::Goto(b) = kept[a].term else { continue };
            let bi = b as usize;
            if b == ENTRY
                || bi == a
                || pred_count[bi] != 1
                || kept[a].catches
                || kept[bi].catches
            {
                continue;
            }
            let next_stmts = std::mem::take(&mut kept[bi].stmts);
            let next_term = std::mem::replace(&mut kept[bi].term, Term::Unreachable);
            kept[a].stmts.extend(next_stmts);
            kept[a].term = next_term;
            pred_count[bi] = 0;
            merged_pass = true;
            merged_any = true;
        }
        if !merged_pass {
            break;
        }
    }
    if merged_any {
        kept = compact_blocks(&kept);
    }

    let (locals, params, fixed, blocks) = compact_flow_locals(&flow.locals, &flow.params, &flow.fixed, kept);
    Some(PrunedFlow { locals, params, fixed, blocks })
}

#[cfg(test)]
fn expand_flow(body: &mut Body, index: usize, flow: &Flow, out: &mut Vec<Stmt>) {
    expand_flow_with(body, index, flow, None, None, out);
}

fn expand_flow_with(
    body: &mut Body,
    index: usize,
    flow: &Flow,
    closure: Option<LocalId>,
    pruned: Option<&PrunedFlow>,
    out: &mut Vec<Stmt>,
) {
    let Term::Call { args, dest, ret, unwind, .. } = body.blocks[index].term.clone() else { unreachable!() };
    let span = body.blocks[index].span;
    let (flow_locals, flow_params, flow_fixed, flow_blocks): (&[LocalDecl], &[LocalId], &[bool], &[Block]) =
        match pruned {
            Some(p) => (&p.locals, &p.params, &p.fixed, &p.blocks),
            None => (&flow.locals, &flow.params, &flow.fixed, &flow.blocks),
        };
    let env_local = if flow.is_lambda && flow.uses_env {
        let clo = closure.expect("lambda flow has closure local");
        let env = body.new_temp(Ty::Undef, Repr::F64);
        body.locals[env as usize].borrows = Some(clo);
        out.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(env),
                RValue::Load(Place::Field { base: clo, index: 1, owner: FieldOwner::Closure }),
            ),
            span,
        ));
        Some(env)
    } else {
        None
    };
    let offset = body.locals.len() as LocalId;
    let entry = body.blocks.len() as BlockId;
    let (mut subst, copies) = if flow.is_lambda {
        let user_args = if flow.has_argc { &args[..] } else { &args[..args.len() - 1] };
        bind_params(body, flow_locals, &flow_params[1..], &flow_fixed[1..], user_args, offset)
    } else {
        bind_params(body, flow_locals, flow_params, flow_fixed, &args, offset)
    };
    if let Some(env) = env_local {
        subst.insert(flow_params[0], env);
    }
    body.locals.extend(flow_locals.iter().cloned());
    for decl in &mut body.locals[offset as usize..] {
        for r in [&mut decl.region, &mut decl.borrows].into_iter().flatten() {
            rename_local(r, offset, &subst);
        }
    }
    let rename = |o: &mut Operand| rename_operand(o, offset, &subst);
    for (local, arg) in copies {
        out.push(Stmt::new(StmtKind::Assign(Place::Local(local), RValue::Use(arg)), span));
    }
    let mut extra_blocks: Vec<Block> = Vec::new();
    let flow_len = flow_blocks.len() as BlockId;
    for mut block in flow_blocks.iter().cloned() {
        for stmt in &mut block.stmts {
            match &mut stmt.kind {
                StmtKind::Assign(place, rv) => { rename_place(place, offset, &subst); operands(rv, rename); }
                StmtKind::Eval(rv) => { operands(rv, rename); }
                StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => rename_local(l, offset, &subst),
                _ => unreachable!(),
            }
        }
        match &mut block.term {
            Term::Goto(next) => *next += entry,
            Term::If { cond, then, else_ } => { rename(cond); *then += entry; *else_ += entry; }
            Term::Switch { scrutinee, arms, default } => {
                rename(scrutinee);
                for (_, next) in arms { *next += entry; }
                *default += entry;
            }
            Term::Call { func, args, dest, ret, unwind: pad } => {
                callee_operand(func, rename);
                for arg in args { rename(arg); }
                if let Some(Place::Local(l)) = dest { rename_local(l, offset, &subst); }
                *ret += entry;
                // The callee has no handler of its own. Counting has not run
                // yet, so the caller's unwind edge will release both frames'
                // live locals after they become one frame.
                if pad.is_some() { *pad = unwind; }
            }
            Term::Return(value) => {
                if let (Some(dest), Some(value)) = (dest.clone(), value) {
                    rename(value);
                    block.stmts.push(Stmt::new(StmtKind::Assign(dest, RValue::Use(value.clone())), block.span));
                }
                block.term = Term::Goto(ret);
            }
            Term::Throw { value, unwind: pad } => {
                rename(value);
                *pad = unwind;
            }
            Term::Resume => block.term = Term::Unreachable,
            Term::Unreachable => {}
            _ => unreachable!(),
        }
        // Any statement-level throwing runtime helper (e.g. `ts_array_unknown_at`
        // or a cold `ts_unknown_cast` trap) must inherit the caller's unwind edge
        // so `try/catch` and cleanup drops fire identically to the out-of-line call.
        if unwind.is_some()
            && block.stmts.iter().any(|st| is_throwing_rt_stmt(&st.kind))
        {
            let mut cur = block;
            let mut first = true;
            loop {
                let Some(pos) = cur.stmts.iter().position(|st| is_throwing_rt_stmt(&st.kind)) else {
                    if first {
                        body.blocks.push(cur);
                    } else {
                        extra_blocks.push(cur);
                    }
                    break;
                };
                let tail_stmts = cur.stmts.split_off(pos + 1);
                let call_stmt = cur.stmts.pop().expect("checked pos");
                let (call_dest, func, args) = match call_stmt.kind {
                    StmtKind::Eval(RValue::Call { func, args }) => (None, func, args),
                    StmtKind::Assign(dest, RValue::Call { func, args }) => (Some(dest), func, args),
                    _ => unreachable!(),
                };
                let cont_id = entry + flow_len + (extra_blocks.len() + usize::from(!first)) as BlockId;
                let orig_term = std::mem::replace(
                    &mut cur.term,
                    Term::Call {
                        func,
                        args,
                        dest: call_dest,
                        ret: cont_id,
                        unwind,
                    },
                );
                let cont = Block {
                    stmts: tail_stmts,
                    term: orig_term,
                    span: cur.span,
                    catches: false,
                    unlikely: cur.unlikely,
                };
                if first {
                    body.blocks.push(cur);
                    first = false;
                } else {
                    extra_blocks.push(cur);
                }
                cur = cont;
            }
        } else {
            body.blocks.push(block);
        }
    }
    body.blocks.extend(extra_blocks);
    body.blocks[index].term = Term::Goto(entry);
}

fn expand(
    body: &mut Body,
    template: &Template,
    closure: Option<LocalId>,
    args: &[Operand],
    dest: Option<Place>,
    span: oxc_span::Span,
) -> Vec<Stmt> {
    let mut out = Vec::new();
    let env_local = if template.is_lambda && template.uses_env {
        let clo = closure.expect("lambda template has closure local");
        let env = body.new_temp(Ty::Undef, Repr::F64);
        body.locals[env as usize].borrows = Some(clo);
        out.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(env),
                RValue::Load(Place::Field { base: clo, index: 1, owner: FieldOwner::Closure }),
            ),
            span,
        ));
        Some(env)
    } else {
        None
    };
    let offset = body.locals.len() as LocalId;
    let (mut subst, copies) = if template.is_lambda {
        let user_args = if template.has_argc { args } else { &args[..args.len() - 1] };
        bind_params(body, &template.locals, &template.params[1..], &template.fixed[1..], user_args, offset)
    } else {
        bind_params(body, &template.locals, &template.params, &template.fixed, args, offset)
    };
    if let Some(env) = env_local {
        subst.insert(template.params[0], env);
    }
    body.locals.extend(template.locals.iter().cloned());
    for decl in &mut body.locals[offset as usize..] {
        for r in [&mut decl.region, &mut decl.borrows].into_iter().flatten() {
            rename_local(r, offset, &subst);
        }
    }
    let rename = |o: &mut Operand| rename_operand(o, offset, &subst);
    for (local, arg) in copies {
        out.push(Stmt::new(StmtKind::Assign(Place::Local(local), RValue::Use(arg)), span));
    }
    for mut stmt in template.stmts.clone() {
        match &mut stmt.kind {
            StmtKind::Assign(place, rv) => { rename_place(place, offset, &subst); operands(rv, rename); }
            StmtKind::Eval(rv) => { operands(rv, rename); }
            StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => rename_local(l, offset, &subst),
            _ => unreachable!(),
        }
        out.push(stmt);
    }
    if let (Some(dest), Some(mut value)) = (dest, template.result.clone()) {
        rename(&mut value);
        out.push(Stmt::new(StmtKind::Assign(dest, RValue::Use(value)), span));
    }
    out
}

fn cost(body: &Body) -> usize {
    body.locals.len() + body.blocks.len() + body.blocks.iter().map(|block| block.stmts.len()).sum::<usize>()
}

fn template_cost(template: &Template, destination: bool, replaces_statement: bool) -> usize {
    (template.locals.len() + template.params.len() + template.stmts.len()
        + usize::from(destination && template.result.is_some())
        + 2 * usize::from(template.uses_env)).saturating_sub(usize::from(replaces_statement))
}

fn flow_blocks_cost(flow: &Flow, pruned: Option<&PrunedFlow>, destination: bool) -> usize {
    let (locals_len, params_len, blocks) = match pruned {
        Some(p) => (p.locals.len(), p.params.len(), p.blocks.as_slice()),
        None => (flow.locals.len(), flow.params.len(), flow.blocks.as_slice()),
    };
    locals_len + params_len + blocks.len()
        + 2 * usize::from(flow.uses_env)
        + blocks.iter().map(|block|
            block.stmts.len() + usize::from(destination && matches!(block.term, Term::Return(Some(_))))).sum::<usize>()
}

/// Ensures a `Callee::Static` call never copies a non-RC local (such as a
/// `Ty::Undef` witness data temp) into an RC-managed callee parameter.
fn static_call_params_compatible(
    body: &Body,
    callee_locals: &[LocalDecl],
    params: &[LocalId],
    args: &[Operand],
) -> bool {
    if params.len() != args.len() {
        return false;
    }
    for (&param, arg) in params.iter().zip(args) {
        let Some(want) = callee_locals.get(param as usize) else { return false };
        if !crate::mir::rc_managed(&want.ty) {
            continue;
        }
        if let Operand::Copy(Place::Local(a)) | Operand::Move(Place::Local(a)) = arg {
            let Some(got) = body.locals.get(*a as usize) else { return false };
            if !crate::mir::rc_managed(&got.ty)
                && !matches!((&got.ty, &want.ty), (Ty::Null | Ty::Undef, Ty::Opt(..)))
            {
                return false;
            }
        }
    }
    true
}

struct SweepSite<'a> {
    body: &'a Body,
    cur_bb: BlockId,
    out: &'a [Stmt],
    rest: &'a [Stmt],
    is_term_call: bool,
    call_dest: Option<LocalId>,
}

/// Finds the unique defining statement of a non-parameter, non-boxed/cell local
/// outside `site.cur_bb` (ensuring `l` is written strictly once across the
/// entire body, including `site.out`, `site.rest`, and all terminators).
fn unique_def_in_sweep<'a>(
    site: &SweepSite<'a>,
    l: LocalId,
) -> Option<(BlockId, usize, &'a RValue)> {
    if site.call_dest == Some(l) || site.body.params.contains(&l) {
        return None;
    }
    let d = site.body.locals.get(l as usize)?;
    if d.boxed || d.cell {
        return None;
    }
    let mut count = 0u32;
    let mut found: Option<(BlockId, usize, &'a RValue)> = None;
    let mut check_stmt = |bb: BlockId, si: usize, st: &'a Stmt| {
        if crate::mir::statement_effects(&st.kind).1 == Some(l) {
            count = count.saturating_add(1);
            if count == 1
                && bb != site.cur_bb
                && let StmtKind::Assign(Place::Local(dst), rv) = &st.kind
                && *dst == l
            {
                found = Some((bb, si, rv));
            } else {
                found = None;
            }
        }
    };
    for (si, st) in site.out.iter().enumerate() {
        check_stmt(site.cur_bb, si, st);
    }
    for (si, st) in site.rest.iter().enumerate() {
        check_stmt(site.cur_bb, site.out.len() + si, st);
    }
    if crate::mir::terminator_writes(&site.body.blocks[site.cur_bb as usize].term) == Some(l) {
        return None;
    }
    for (bi, blk) in site.body.blocks.iter().enumerate() {
        let bb = bi as BlockId;
        if bb == site.cur_bb {
            continue;
        }
        for (si, st) in blk.stmts.iter().enumerate() {
            check_stmt(bb, si, st);
        }
        if crate::mir::terminator_writes(&blk.term) == Some(l) {
            return None;
        }
    }
    if count == 1 { found } else { None }
}

/// Verifies that an `RValue::Array` local `arr_l` (defined at `(def_bb, def_si)`)
/// and its copy/`ts_array_lend`/`ts_array_own_rest` aliases are never mutated or
/// escaped anywhere in `site.body` other than the current call site being inlined.
fn sweep_array_unmutated(
    site: &SweepSite<'_>,
    arr_l: LocalId,
    def_bb: BlockId,
    def_si: usize,
) -> bool {
    if site.body.params.contains(&arr_l) {
        return false;
    }
    let mut tracked: HashSet<LocalId> = HashSet::default();
    tracked.insert(arr_l);
    let track_stmt = |st: &Stmt, tracked: &mut HashSet<LocalId>| -> bool {
        match &st.kind {
            StmtKind::Assign(
                Place::Local(dst),
                RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
                | RValue::Load(Place::Local(src)),
            ) if tracked.contains(src) && tracked.insert(*dst) => true,
            StmtKind::Assign(
                Place::Local(dst),
                RValue::Call { func: Callee::Runtime("ts_array_own_rest" | "ts_array_lend"), args },
            ) if args.len() == 1
                && matches!(
                    &args[0],
                    Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))
                        if tracked.contains(src)
                )
                && tracked.insert(*dst) =>
            {
                true
            }
            _ => false,
        }
    };
    loop {
        let mut grew = false;
        for st in site.out {
            grew |= track_stmt(st, &mut tracked);
        }
        for st in site.rest {
            grew |= track_stmt(st, &mut tracked);
        }
        for (bi, blk) in site.body.blocks.iter().enumerate() {
            if bi as BlockId == site.cur_bb {
                continue;
            }
            for st in &blk.stmts {
                grew |= track_stmt(st, &mut tracked);
            }
        }
        if !grew {
            break;
        }
    }
    if site.body.params.iter().any(|p| tracked.contains(p)) {
        return false;
    }
    if site.call_dest.is_some_and(|d| tracked.contains(&d)) {
        return false;
    }
    for (si, st) in site.out.iter().enumerate() {
        if site.cur_bb == def_bb && si == def_si {
            continue;
        }
        if !stmt_safe_for_tracked(st, &tracked) {
            return false;
        }
    }
    for (si, st) in site.rest.iter().enumerate() {
        if site.cur_bb == def_bb && site.out.len() + si == def_si {
            continue;
        }
        if !stmt_safe_for_tracked(st, &tracked) {
            return false;
        }
    }
    if !site.is_term_call && !term_safe_for_tracked(&site.body.blocks[site.cur_bb as usize].term, &tracked) {
        return false;
    }
    for (bi, blk) in site.body.blocks.iter().enumerate() {
        let bb = bi as BlockId;
        if bb == site.cur_bb {
            continue;
        }
        for (si, st) in blk.stmts.iter().enumerate() {
            if bb == def_bb && si == def_si {
                continue;
            }
            if !stmt_safe_for_tracked(st, &tracked) {
                return false;
            }
        }
        if !term_safe_for_tracked(&blk.term, &tracked) {
            return false;
        }
    }
    true
}

/// Resolves the constant length of an unmutated `RValue::Array` operand
/// (supporting both same-block and cross-block single-def arrays, copy chains,
/// and `ts_array_lend` / `ts_array_own_rest` wrappers).
fn const_array_len_of(
    site: &SweepSite<'_>,
    mut in_cur_block: bool,
    mut limit_in_out: usize,
    op: &Operand,
) -> Option<i64> {
    let mut cur_op = op.clone();
    for _ in 0..6 {
        let (Operand::Copy(Place::Local(al)) | Operand::Move(Place::Local(al))) = cur_op else {
            return None;
        };
        let d = site.body.locals.get(al as usize)?;
        if d.boxed || d.cell {
            return None;
        }
        let (def_bb, def_si, rv) = if in_cur_block {
            if let Some((asi, opt_rv)) =
                site.out[..limit_in_out].iter().enumerate().rev().find_map(|(si, st)| {
                    if crate::mir::statement_effects(&st.kind).1 == Some(al) {
                        match &st.kind {
                            StmtKind::Assign(Place::Local(dst), rv) if *dst == al => {
                                Some((si, Some(rv)))
                            }
                            _ => Some((si, None)),
                        }
                    } else {
                        None
                    }
                })
            {
                (site.cur_bb, asi, opt_rv?)
            } else {
                unique_def_in_sweep(site, al)?
            }
        } else {
            unique_def_in_sweep(site, al)?
        };
        match rv {
            RValue::Array { items, .. } => {
                return sweep_array_unmutated(site, al, def_bb, def_si)
                    .then_some(items.len() as i64);
            }
            RValue::Use(inner) => {
                cur_op = inner.clone();
                if def_bb == site.cur_bb {
                    in_cur_block = true;
                    limit_in_out = def_si;
                } else {
                    in_cur_block = false;
                }
            }
            RValue::Load(Place::Local(src)) => {
                cur_op = Operand::Copy(Place::Local(*src));
                if def_bb == site.cur_bb {
                    in_cur_block = true;
                    limit_in_out = def_si;
                } else {
                    in_cur_block = false;
                }
            }
            RValue::Call {
                func: Callee::Runtime("ts_array_own_rest" | "ts_array_lend"),
                args,
            } if args.len() == 1 => {
                cur_op = args[0].clone();
                if def_bb == site.cur_bb {
                    in_cur_block = true;
                    limit_in_out = def_si;
                } else {
                    in_cur_block = false;
                }
            }
            _ => return None,
        }
    }
    None
}

/// Resolves a constant integer `argc` operand at the current sweep call site.
/// Handles direct `Const::Int`, same-block or cross-block single-def copy/load
/// chains, `Add`/`Sub` of constants, and `Len` of an unmutated `RValue::Array`
/// (e.g. `dual`'s `_9 = len _8; _10 = _9 Add 0` across split branch blocks).
fn const_argc_of(site: &SweepSite<'_>, op: &Operand) -> Option<i64> {
    fn resolve(
        site: &SweepSite<'_>,
        in_cur_block: bool,
        limit_in_out: usize,
        op: &Operand,
        depth: u8,
    ) -> Option<i64> {
        if depth > 6 {
            return None;
        }
        match op {
            Operand::Const(Const::Int(k)) => Some(*k),
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                let d = site.body.locals.get(*l as usize)?;
                if d.boxed || d.cell {
                    return None;
                }
                let (def_bb, def_si, rv) = if in_cur_block {
                    if let Some((si, opt_rv)) =
                        site.out[..limit_in_out].iter().enumerate().rev().find_map(|(si, st)| {
                            if crate::mir::statement_effects(&st.kind).1 == Some(*l) {
                                match &st.kind {
                                    StmtKind::Assign(Place::Local(dst), rv) if dst == l => {
                                        Some((si, Some(rv)))
                                    }
                                    _ => Some((si, None)),
                                }
                            } else {
                                None
                            }
                        })
                    {
                        (site.cur_bb, si, opt_rv?)
                    } else {
                        unique_def_in_sweep(site, *l)?
                    }
                } else {
                    unique_def_in_sweep(site, *l)?
                };
                let next_in_cur = def_bb == site.cur_bb;
                let next_lim = if next_in_cur { def_si } else { 0 };
                match rv {
                    RValue::Use(inner) => resolve(site, next_in_cur, next_lim, inner, depth + 1),
                    RValue::Load(Place::Local(src)) => resolve(
                        site,
                        next_in_cur,
                        next_lim,
                        &Operand::Copy(Place::Local(*src)),
                        depth + 1,
                    ),
                    RValue::Binary(BinOp::Add | BinOp::Sub, a, b) => {
                        let av = resolve(site, next_in_cur, next_lim, a, depth + 1)?;
                        let bv = resolve(site, next_in_cur, next_lim, b, depth + 1)?;
                        if matches!(rv, RValue::Binary(BinOp::Add, ..)) {
                            av.checked_add(bv)
                        } else {
                            av.checked_sub(bv)
                        }
                    }
                    RValue::Len(arr_op) => const_array_len_of(site, next_in_cur, next_lim, arr_op),
                    _ => None,
                }
            }
            _ => None,
        }
    }
    if let Operand::Const(Const::Int(k)) = op {
        return Some(*k);
    }
    resolve(site, true, site.out.len(), op, 0)
}

fn try_prune_flow(site: &SweepSite<'_>, flow: &Flow, args: &[Operand]) -> Option<PrunedFlow> {
    let const_argc = if flow.has_argc {
        args.last().and_then(|a| const_argc_of(site, a))
    } else {
        None
    };
    let mut const_arg_lens: Vec<(usize, i64)> = Vec::new();
    if flow.is_adapter {
        let param_offset = usize::from(flow.is_lambda);
        let user_args = if flow.is_lambda && !flow.has_argc {
            &args[..args.len().saturating_sub(1)]
        } else {
            args
        };
        for (i, arg) in user_args.iter().enumerate() {
            let pidx = param_offset + i;
            if flow.has_argc && pidx + 1 == flow.params.len() {
                continue;
            }
            if !flow.fixed.get(pidx).copied().unwrap_or(false) {
                continue;
            }
            let Some(&pl) = flow.params.get(pidx) else { continue };
            if matches!(flow.locals.get(pl as usize).map(|d| d.ty.inner()), Some(Ty::Array(_)))
                && let Some(len) = const_array_len_of(site, true, site.out.len(), arg)
            {
                const_arg_lens.push((pidx, len));
            }
        }
    }
    if const_argc.is_none() && const_arg_lens.is_empty() {
        return None;
    }
    prune_const_argc_flow(flow, const_argc, &const_arg_lens)
}

fn spend(budget: &mut usize, cost: usize) -> bool {
    if cost > *budget { return false; }
    *budget -= cost;
    true
}

fn static_calls(body: &Body) -> impl Iterator<Item = &str> {
    body.blocks.iter().flat_map(|block| {
        block.stmts.iter().filter_map(|stmt| match &stmt.kind {
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(name) | Callee::Lambda { func: name, .. }, .. })
            | StmtKind::Eval(RValue::Call { func: Callee::Static(name) | Callee::Lambda { func: name, .. }, .. }) => Some(name.as_str()),
            _ => None,
        }).chain(match &block.term {
            Term::Call { func: Callee::Static(name) | Callee::Lambda { func: name, .. }, .. } => Some(name.as_str()),
            _ => None,
        })
    }).map(|name| name.trim_start_matches('@'))
}

fn flow_blocks_can_throw(blocks: &[Block]) -> bool {
    blocks.iter().any(|b| {
        matches!(b.term, Term::Throw { .. })
            || b.stmts.iter().any(|st| {
                is_throwing_rt_stmt(&st.kind)
                    || matches!(
                        &st.kind,
                        StmtKind::Eval(RValue::Call { func: Callee::Native(sig), .. })
                            | StmtKind::Assign(_, RValue::Call { func: Callee::Native(sig), .. })
                            if sig.unwinds()
                    )
            })
            || matches!(
                &b.term,
                Term::Call { func: Callee::Runtime(name), .. }
                    if !crate::rt::find(name).is_some_and(|r| r.flags.has(crate::rt::Flag::NOUNWIND))
            )
            || matches!(
                &b.term,
                Term::Call { func: Callee::Native(sig), .. } if sig.unwinds()
            )
            || matches!(
                &b.term,
                Term::Call {
                    func: Callee::Static(_)
                        | Callee::Virtual { .. }
                        | Callee::Closure(_)
                        | Callee::Bound { .. }
                        | Callee::Lambda { .. },
                    ..
                }
            )
    })
}

fn pruned_flow_within_limits(pruned: &PrunedFlow, is_adapter: bool) -> bool {
    let (max_blocks, max_stmts, max_locals) = if is_adapter {
        (64, 128, 160)
    } else {
        (MAX_BLOCKS, MAX_STATEMENTS, MAX_LOCALS)
    };
    pruned.blocks.len() <= max_blocks
        && pruned.locals.len() <= max_locals
        && pruned.blocks.iter().map(|b| b.stmts.len()).sum::<usize>() <= max_stmts
}

fn sweep(body: &mut Body, templates: &HashMap<String, Template>, flows: &HashMap<String, Flow>, budget: &mut usize) -> bool {
    let mut changed = false;
    let caller_has_catches = body.blocks.iter().any(|b| b.catches);
    for index in 0..body.blocks.len() {
        let stmts = std::mem::take(&mut body.blocks[index].stmts);
        let mut out = Vec::new();
        let mut split_flow = false;
        let mut iter = stmts.into_iter();
        while let Some(stmt) = iter.next() {
            let call = match &stmt.kind {
                StmtKind::Assign(dest, RValue::Call { func, args }) => Some((func, args, Some(dest.clone()))),
                StmtKind::Eval(RValue::Call { func, args }) => Some((func, args, None)),
                _ => None,
            };
            let mut inlined = false;
            if let Some((func, args, dest)) = call {
                let dest_is_local = dest.as_ref().is_none_or(|p| matches!(p, Place::Local(_)));
                match func {
                    Callee::Static(name) => {
                        let bare = name.trim_start_matches('@');
                        if let Some(template) = templates.get(bare)
                            && !template.is_lambda
                            && static_call_params_compatible(body, &template.locals, &template.params, args)
                            && spend(budget, template_cost(template, dest.is_some(), true))
                        {
                            out.extend(expand(body, template, None, args, dest, stmt.span));
                            changed = true;
                            inlined = true;
                        } else if dest_is_local
                            && let Some(flow) = flows.get(bare)
                            && !flow.is_lambda
                            && static_call_params_compatible(body, &flow.locals, &flow.params, args)
                        {
                            let site = SweepSite {
                                body,
                                cur_bb: index as BlockId,
                                out: &out,
                                rest: iter.as_slice(),
                                is_term_call: false,
                                call_dest: match &dest {
                                    Some(Place::Local(d)) => Some(*d),
                                    _ => None,
                                },
                            };
                            let pruned = try_prune_flow(&site, flow, args);
                            let prune_ok = !flow.require_const_argc
                                || pruned.as_ref().is_some_and(|p| pruned_flow_within_limits(p, flow.is_adapter));
                            let active = pruned.as_ref().map_or(flow.blocks.as_slice(), |p| p.blocks.as_slice());
                            if prune_ok
                                && (!caller_has_catches || !flow_blocks_can_throw(active))
                                && spend(budget, flow_blocks_cost(flow, pruned.as_ref(), dest.is_some()))
                            {
                                let cont = body.new_block();
                                body.blocks[cont as usize].stmts = iter.collect();
                                body.blocks[cont as usize].span = body.blocks[index].span;
                                body.blocks[cont as usize].unlikely = body.blocks[index].unlikely;
                                body.blocks[cont as usize].term = std::mem::replace(
                                    &mut body.blocks[index].term,
                                    Term::Call {
                                        func: func.clone(),
                                        args: args.clone(),
                                        dest,
                                        ret: cont,
                                        unwind: None,
                                    },
                                );
                                expand_flow_with(body, index, flow, None, pruned.as_ref(), &mut out);
                                changed = true;
                                split_flow = true;
                                break;
                            }
                        }
                    }
                    Callee::Lambda { func: name, closure } => {
                        let bare = name.trim_start_matches('@');
                        if let Some(template) = templates.get(bare)
                            && template.is_lambda
                            && let Some(clo) = lambda_call_compatible(
                                body,
                                closure,
                                args,
                                dest.as_ref(),
                                LambdaSig {
                                    locals: &template.locals,
                                    params: &template.params,
                                    ret: &template.ret,
                                    uses_env: template.uses_env,
                                    has_argc: template.has_argc,
                                },
                            )
                            && spend(budget, template_cost(template, dest.is_some(), true))
                        {
                            out.extend(expand(body, template, Some(clo), args, dest, stmt.span));
                            changed = true;
                            inlined = true;
                        } else if dest_is_local
                            && let Some(flow) = flows.get(bare)
                            && flow.is_lambda
                            && let Some(clo) = lambda_call_compatible(
                                body,
                                closure,
                                args,
                                dest.as_ref(),
                                LambdaSig {
                                    locals: &flow.locals,
                                    params: &flow.params,
                                    ret: &flow.ret,
                                    uses_env: flow.uses_env,
                                    has_argc: flow.has_argc,
                                },
                            )
                        {
                            let site = SweepSite {
                                body,
                                cur_bb: index as BlockId,
                                out: &out,
                                rest: iter.as_slice(),
                                is_term_call: false,
                                call_dest: match &dest {
                                    Some(Place::Local(d)) => Some(*d),
                                    _ => None,
                                },
                            };
                            let pruned = try_prune_flow(&site, flow, args);
                            let prune_ok = !flow.require_const_argc
                                || pruned.as_ref().is_some_and(|p| pruned_flow_within_limits(p, flow.is_adapter));
                            let active = pruned.as_ref().map_or(flow.blocks.as_slice(), |p| p.blocks.as_slice());
                            if prune_ok
                                && (!caller_has_catches || !flow_blocks_can_throw(active))
                                && spend(budget, flow_blocks_cost(flow, pruned.as_ref(), dest.is_some()))
                            {
                                let cont = body.new_block();
                                body.blocks[cont as usize].stmts = iter.collect();
                                body.blocks[cont as usize].span = body.blocks[index].span;
                                body.blocks[cont as usize].unlikely = body.blocks[index].unlikely;
                                body.blocks[cont as usize].term = std::mem::replace(
                                    &mut body.blocks[index].term,
                                    Term::Call {
                                        func: func.clone(),
                                        args: args.clone(),
                                        dest,
                                        ret: cont,
                                        unwind: None,
                                    },
                                );
                                expand_flow_with(body, index, flow, Some(clo), pruned.as_ref(), &mut out);
                                changed = true;
                                split_flow = true;
                                break;
                            }
                        }
                    }
                    _ => {}
                }
            }
            if !inlined {
                out.push(stmt);
            }
        }
        if !split_flow {
            match &body.blocks[index].term {
            Term::Call { func: Callee::Static(name), args, dest, ret, .. } => {
                let bare = name.trim_start_matches('@');
                if let Some(template) = templates.get(bare)
                    && !template.is_lambda
                    && static_call_params_compatible(body, &template.locals, &template.params, args)
                    && spend(budget, template_cost(template, dest.is_some(), false))
                {
                    let (args, dest, ret) = (args.clone(), dest.clone(), *ret);
                    out.extend(expand(body, template, None, &args, dest, body.blocks[index].span));
                    body.blocks[index].term = Term::Goto(ret);
                    changed = true;
                } else if let Some(flow) = flows.get(bare)
                    && !flow.is_lambda
                    && static_call_params_compatible(body, &flow.locals, &flow.params, args)
                {
                    let site = SweepSite {
                        body,
                        cur_bb: index as BlockId,
                        out: &out,
                        rest: &[],
                        is_term_call: true,
                        call_dest: match dest {
                            Some(Place::Local(d)) => Some(*d),
                            _ => None,
                        },
                    };
                    let pruned = try_prune_flow(&site, flow, args);
                    let prune_ok = !flow.require_const_argc
                        || pruned.as_ref().is_some_and(|p| pruned_flow_within_limits(p, flow.is_adapter));
                    if prune_ok && spend(budget, flow_blocks_cost(flow, pruned.as_ref(), dest.is_some())) {
                        expand_flow_with(body, index, flow, None, pruned.as_ref(), &mut out);
                        changed = true;
                    }
                }
            }
            Term::Call { func: Callee::Lambda { func: name, closure }, args, dest, ret, .. } => {
                let bare = name.trim_start_matches('@');
                if let Some(template) = templates.get(bare)
                    && template.is_lambda
                    && let Some(clo) = lambda_call_compatible(
                        body,
                        closure,
                        args,
                        dest.as_ref(),
                        LambdaSig {
                            locals: &template.locals,
                            params: &template.params,
                            ret: &template.ret,
                            uses_env: template.uses_env,
                            has_argc: template.has_argc,
                        },
                    )
                    && spend(budget, template_cost(template, dest.is_some(), false))
                {
                    let (args, dest, ret) = (args.clone(), dest.clone(), *ret);
                    out.extend(expand(body, template, Some(clo), &args, dest, body.blocks[index].span));
                    body.blocks[index].term = Term::Goto(ret);
                    changed = true;
                } else if let Some(flow) = flows.get(bare)
                    && flow.is_lambda
                    && let Some(clo) = lambda_call_compatible(
                        body,
                        closure,
                        args,
                        dest.as_ref(),
                        LambdaSig {
                            locals: &flow.locals,
                            params: &flow.params,
                            ret: &flow.ret,
                            uses_env: flow.uses_env,
                            has_argc: flow.has_argc,
                        },
                    )
                {
                    let site = SweepSite {
                        body,
                        cur_bb: index as BlockId,
                        out: &out,
                        rest: &[],
                        is_term_call: true,
                        call_dest: match dest {
                            Some(Place::Local(d)) => Some(*d),
                            _ => None,
                        },
                    };
                    let pruned = try_prune_flow(&site, flow, args);
                    let prune_ok = !flow.require_const_argc
                        || pruned.as_ref().is_some_and(|p| pruned_flow_within_limits(p, flow.is_adapter));
                    if prune_ok && spend(budget, flow_blocks_cost(flow, pruned.as_ref(), dest.is_some())) {
                        expand_flow_with(body, index, flow, Some(clo), pruned.as_ref(), &mut out);
                        changed = true;
                    }
                }
            }
            _ => {}
        }
        }
        body.blocks[index].stmts = out;
    }
    changed
}

#[derive(Clone)]
enum TargetCallee {
    Static(String),
    Virtual { class: String, slot: u32 },
}

#[derive(Clone)]
struct MethodTarget {
    mname: String,
    callee: TargetCallee,
    sig: FnSig,
}

struct BodySig {
    params: Vec<(Ty, Repr)>,
    ret: (Ty, Repr),
}

struct ClassCallTable {
    by_class_key: HashMap<(String, u32), MethodTarget>,
    class_callers: HashMap<String, String>,
    desc_callers: HashMap<String, u32>,
    body_sigs: HashMap<String, BodySig>,
}

impl ClassCallTable {
    fn build(bodies: &[Body], analysis: &Analysis) -> Self {
        let mut by_class_key = HashMap::default();
        let mut class_callers = HashMap::default();
        let mut desc_callers = HashMap::default();
        let mut body_sigs = HashMap::default();

        for body in bodies {
            let bare = body.name.trim_start_matches('@');
            if body.env_shape.is_none() && !body.is_entry && !body.is_worker {
                let params = body
                    .params
                    .iter()
                    .map(|&p| (body.locals[p as usize].ty.clone(), body.locals[p as usize].repr))
                    .collect();
                body_sigs.insert(bare.to_string(), BodySig { params, ret: body.ret.clone() });
            }
            if bare.starts_with("ts.desc.call.") {
                'scan_desc: for block in &body.blocks {
                    if let Term::Call { func: Callee::Static(f), args, .. } = &block.term
                        && f.trim_start_matches('@') == "ts.any.call_fallback"
                        && let Some(Operand::Const(Const::Str(str_id))) = args.get(1)
                    {
                        desc_callers.insert(bare.to_string(), *str_id);
                        break 'scan_desc;
                    }
                }
                continue;
            }
            if !bare.starts_with("ts.class.call.") || body.params.len() != 6 || body.blocks.is_empty() {
                continue;
            }
            let Ty::Class(cls) = &body.locals[body.params[0] as usize].ty else { continue };
            let Some(ci) = analysis.classes.get(cls) else { continue };
            let key_l = body.params[2];
            class_callers.insert(bare.to_string(), cls.clone());

            let mut cur: BlockId = 0;
            let mut visited_chain = HashSet::default();
            while visited_chain.insert(cur) && (cur as usize) < body.blocks.len() {
                let blk = &body.blocks[cur as usize];
                let Some((eq_l, str_id)) = blk.stmts.iter().find_map(|st| {
                    if let StmtKind::Assign(
                        Place::Local(eq_l),
                        RValue::Call { func: Callee::Runtime("ts_str_eq"), args },
                    ) = &st.kind
                        && args.len() == 2
                        && args[0] == Operand::Copy(Place::Local(key_l))
                        && let Operand::Const(Const::Str(str_id)) = &args[1]
                    {
                        Some((*eq_l, *str_id))
                    } else {
                        None
                    }
                }) else {
                    break;
                };
                let Term::If {
                    cond: Operand::Copy(Place::Local(cond_l)),
                    then: hit,
                    else_: next,
                } = &blk.term
                else {
                    break;
                };
                let (cond_l, hit, next) = (*cond_l, *hit, *next);
                if cond_l != eq_l {
                    break;
                }
                // Find the unique dispatched method call inside the `hit` subgraph.
                let mut stack = vec![hit];
                let mut seen = HashSet::default();
                seen.insert(next);
                let mut found_call: Option<TargetCallee> = None;
                let mut ambiguous = false;
                while let Some(b) = stack.pop() {
                    if !seen.insert(b) || (b as usize) >= body.blocks.len() {
                        continue;
                    }
                    let term = &body.blocks[b as usize].term;
                    if let Term::Call { func, .. } = term {
                        match func {
                            Callee::Runtime(_) | Callee::Native(_) => {}
                            Callee::Static(sym) if sym.trim_start_matches('@') == "ts.any.call_fallback" => {}
                            Callee::Static(sym) => {
                                if found_call.is_some() {
                                    ambiguous = true;
                                } else {
                                    found_call = Some(TargetCallee::Static(sym.clone()));
                                }
                            }
                            Callee::Virtual { class, slot, .. } => {
                                if found_call.is_some() {
                                    ambiguous = true;
                                } else {
                                    found_call = Some(TargetCallee::Virtual {
                                        class: class.clone(),
                                        slot: *slot,
                                    });
                                }
                            }
                            _ => {
                                ambiguous = true;
                            }
                        }
                    }
                    for succ in term.successors() {
                        if !seen.contains(&succ) {
                            stack.push(succ);
                        }
                    }
                }
                if !ambiguous && let Some(callee) = found_call {
                    let resolved: Option<(String, FnSig)> = match &callee {
                        TargetCallee::Virtual { slot, .. } => {
                            ci.vslots.get(*slot as usize).and_then(|vs| match vs {
                                VSlot::Method(mname) => {
                                    ci.methods.get(mname).map(|sig| (mname.clone(), sig.clone()))
                                }
                                _ => None,
                            })
                        }
                        TargetCallee::Static(sym) => {
                            let bare_sym = sym.trim_start_matches('@');
                            let stem = bare_sym.strip_suffix(".void").unwrap_or(bare_sym);
                            ci.methods
                                .iter()
                                .find(|(_, sig)| sig.ll_name.trim_start_matches('@') == stem)
                                .map(|(m, sig)| (m.clone(), sig.clone()))
                                .or_else(|| {
                                    ci.methods.iter().find_map(|(m, sig)| {
                                        let impls = Infer::method_impls(
                                            analysis,
                                            cls,
                                            &VSlot::Method(m.clone()),
                                        );
                                        (impls.len() == 1
                                            && impls[0].trim_start_matches('@') == stem)
                                            .then(|| (m.clone(), sig.clone()))
                                    })
                                })
                        }
                    };
                    if let Some((mname, sig)) = resolved
                        && ci.field(&mname).is_none()
                        && !ci.getters.contains_key(&mname)
                    {
                        by_class_key.insert(
                            (cls.clone(), str_id),
                            MethodTarget { mname, callee, sig },
                        );
                    }
                }
                cur = next;
            }
        }

        ClassCallTable { by_class_key, class_callers, desc_callers, body_sigs }
    }
}

fn resolve_copy_op(
    body: &Body,
    def_count: &[u32],
    def_stmt: &[Option<(BlockId, usize)>],
    mut op: Operand,
) -> Operand {
    for _ in 0..16 {
        let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = op else { break };
        if def_count[l as usize] != 1 {
            break;
        }
        let Some((b, i)) = def_stmt[l as usize] else { break };
        match &body.blocks[b as usize].stmts[i].kind {
            StmtKind::Assign(Place::Local(_), RValue::Use(inner)) => op = inner.clone(),
            StmtKind::Assign(Place::Local(_), RValue::Load(Place::Local(src))) => {
                op = Operand::Copy(Place::Local(*src));
            }
            StmtKind::Assign(
                Place::Local(_),
                RValue::Call { func: Callee::Runtime("ts_array_own_rest" | "ts_array_lend"), args },
            ) if args.len() == 1 => {
                op = args[0].clone();
            }
            _ => break,
        }
    }
    op
}

fn linear_chain_to(body: &Body, preds: &HashMap<BlockId, Vec<BlockId>>, end: BlockId) -> Vec<BlockId> {
    let mut chain = vec![end];
    let mut seen = HashSet::default();
    seen.insert(end);
    let mut cur = end;
    for _ in 0..32 {
        let Some(ps) = preds.get(&cur) else { break };
        if ps.len() != 1 {
            break;
        }
        let p = ps[0];
        if !seen.insert(p) {
            break;
        }
        if matches!(body.blocks[p as usize].term, Term::Goto(next) if next == cur) {
            chain.push(p);
            cur = p;
        } else {
            break;
        }
    }
    chain.reverse();
    chain
}

fn local_unmodified_after(
    body: &Body,
    def_count: &[u32],
    local: LocalId,
    start_bb: BlockId,
    start_stmt: usize,
    chain: &[BlockId],
) -> bool {
    if def_count[local as usize] == 1 {
        return true;
    }
    let Some(pos) = chain.iter().position(|&b| b == start_bb) else {
        return false;
    };
    for stmt in &body.blocks[start_bb as usize].stmts[(start_stmt + 1)..] {
        if crate::mir::statement_effects(&stmt.kind).1 == Some(local) {
            return false;
        }
    }
    if crate::mir::terminator_writes(&body.blocks[start_bb as usize].term) == Some(local) {
        return false;
    }
    for &bb in &chain[(pos + 1)..] {
        let blk = &body.blocks[bb as usize];
        for stmt in &blk.stmts {
            if crate::mir::statement_effects(&stmt.kind).1 == Some(local) {
                return false;
            }
        }
        if crate::mir::terminator_writes(&blk.term) == Some(local) {
            return false;
        }
    }
    true
}

fn array_never_mutated(
    body: &Body,
    arr_l: LocalId,
    def_bb: BlockId,
    def_idx: usize,
    call_bb: BlockId,
    loop_blocks: &[BlockId],
) -> bool {
    // Collect any single-def copy aliases of `arr_l` so mutations through copies
    // are caught as well.
    let mut tracked = HashSet::default();
    tracked.insert(arr_l);
    loop {
        let mut grew = false;
        for blk in &body.blocks {
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(
                        Place::Local(dst),
                        RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
                        | RValue::Load(Place::Local(src)),
                    ) if tracked.contains(src) && tracked.insert(*dst) => {
                        grew = true;
                    }
                    StmtKind::Assign(
                        Place::Local(dst),
                        RValue::Call { func: Callee::Runtime("ts_array_own_rest" | "ts_array_lend"), args },
                    ) if args.len() == 1
                        && matches!(
                            &args[0],
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))
                                if tracked.contains(src)
                        )
                        && tracked.insert(*dst) =>
                    {
                        grew = true;
                    }
                    _ => {}
                }
            }
        }
        if !grew {
            break;
        }
    }
    for (bi, blk) in body.blocks.iter().enumerate() {
        let bb = bi as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            if bb == def_bb && si == def_idx {
                continue;
            }
            match &st.kind {
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => continue,
                StmtKind::Assign(Place::Local(dst), RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))))
                | StmtKind::Assign(Place::Local(dst), RValue::Load(Place::Local(src)))
                    if tracked.contains(src) && tracked.contains(dst) =>
                {
                    continue;
                }
                StmtKind::Assign(
                    Place::Local(dst),
                    RValue::Call { func: Callee::Runtime("ts_array_own_rest" | "ts_array_lend"), args },
                ) if args.len() == 1
                    && tracked.contains(dst)
                    && matches!(
                        &args[0],
                        Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))
                            if tracked.contains(src)
                    ) =>
                {
                    continue;
                }
                StmtKind::Assign(Place::Local(_), RValue::Len(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))))
                    if tracked.contains(src) =>
                {
                    continue;
                }
                StmtKind::Assign(
                    Place::Local(_),
                    RValue::Load(Place::Index { base, index }),
                ) if tracked.contains(base) && loop_blocks.contains(&bb) => {
                    let mut index_hits = false;
                    if let Some(p) = index.place() {
                        match p {
                            Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => {
                                index_hits = tracked.contains(l);
                            }
                            Place::Index { base: b2, .. } => index_hits = tracked.contains(b2),
                            Place::Global(_) => {}
                        }
                    }
                    if index_hits {
                        return false;
                    }
                    continue;
                }
                _ => {}
            }
            let (reads, write) = crate::mir::statement_effects(&st.kind);
            if write.is_some_and(|w| tracked.contains(&w))
                || reads.iter().any(|r| tracked.contains(r))
            {
                return false;
            }
        }
        if bb == call_bb {
            if let Term::Call { args, .. } = &blk.term {
                // Allowed only as the args-array operand of this call.
                let mut allowed_reads = false;
                for arg in args {
                    if let Some(l) = arg.local() && tracked.contains(&l) {
                        allowed_reads = true;
                    }
                }
                if !allowed_reads && crate::mir::terminator_reads(&blk.term).iter().any(|r| tracked.contains(r)) {
                    return false;
                }
            }
            continue;
        }
        if crate::mir::terminator_reads(&blk.term).iter().any(|r| tracked.contains(r))
            || crate::mir::terminator_writes(&blk.term).is_some_and(|w| tracked.contains(&w))
        {
            return false;
        }
    }
    true
}

fn count_matches_array(
    body: &Body,
    def_count: &[u32],
    def_stmt: &[Option<(BlockId, usize)>],
    count_op: &Operand,
    arr_l: LocalId,
    expected_len: Option<usize>,
) -> bool {
    let resolved = resolve_copy_op(body, def_count, def_stmt, count_op.clone());
    if let (Some(n), Operand::Const(Const::Int(c))) = (expected_len, &resolved) {
        return *c == n as i64;
    }
    let (Operand::Copy(Place::Local(cl)) | Operand::Move(Place::Local(cl))) = resolved else {
        return false;
    };
    if def_count[cl as usize] != 1 {
        return false;
    }
    let Some((b, i)) = def_stmt[cl as usize] else { return false };
    let is_len_of = |op: &Operand| -> bool {
        let r = resolve_copy_op(body, def_count, def_stmt, op.clone());
        if let Operand::Copy(Place::Local(ll)) | Operand::Move(Place::Local(ll)) = r
            && def_count[ll as usize] == 1
            && let Some((lb, li)) = def_stmt[ll as usize]
            && let StmtKind::Assign(Place::Local(_), RValue::Len(src)) = &body.blocks[lb as usize].stmts[li].kind
        {
            let src = resolve_copy_op(body, def_count, def_stmt, src.clone());
            matches!(src, Operand::Copy(Place::Local(a)) | Operand::Move(Place::Local(a)) if a == arr_l)
        } else {
            false
        }
    };
    match &body.blocks[b as usize].stmts[i].kind {
        StmtKind::Assign(Place::Local(_), RValue::Len(src)) => {
            let src = resolve_copy_op(body, def_count, def_stmt, src.clone());
            matches!(src, Operand::Copy(Place::Local(a)) | Operand::Move(Place::Local(a)) if a == arr_l)
        }
        StmtKind::Assign(Place::Local(_), RValue::Binary(BinOp::Add, a, b_op)) => {
            (is_len_of(a) && matches!(b_op, Operand::Const(Const::Int(0))))
                || (is_len_of(b_op) && matches!(a, Operand::Const(Const::Int(0))))
        }
        _ => false,
    }
}

struct SpreadCopyLoop {
    bb_init: BlockId,
    bb_exit: BlockId,
    src_l: LocalId,
    loop_blocks: Vec<BlockId>,
}

/// Recognize the array-copy loop emitted by `walk_array_value_from` + `push_array`
/// for `this.context[method](...args)` when `packed_l` is dead after the call.
fn match_spread_copy_loop(
    body: &Body,
    preds: &HashMap<BlockId, Vec<BlockId>>,
    def_count: &[u32],
    def_stmt: &[Option<(BlockId, usize)>],
    packed_l: LocalId,
    bb_init: BlockId,
    call_bb: BlockId,
) -> Option<SpreadCopyLoop> {
    let Term::Goto(bb_head) = &body.blocks[bb_init as usize].term else { return None };
    let bb_head = *bb_head;
    // `bb_init` must initialize `idx_l = 0` after creating `packed_l = []`.
    let idx_l = body.blocks[bb_init as usize].stmts.iter().rev().find_map(|st| match &st.kind {
        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => None,
        StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Const(Const::Int(0)))) => Some(*l),
        _ => None,
    })?;
    let head_blk = &body.blocks[bb_head as usize];
    let Term::If {
        cond: Operand::Copy(Place::Local(cond_l)),
        then: bb_loop,
        else_: bb_exit,
    } = &head_blk.term
    else {
        return None;
    };
    let (cond_l, bb_loop, bb_exit) = (*cond_l, *bb_loop, *bb_exit);
    if bb_exit != call_bb
        && !matches!(body.blocks[bb_exit as usize].term, Term::Goto(t) if t == call_bb)
    {
        return None;
    }
    // `bb_head` must only compute `len_l = Len(src_l)` and `cond_l = idx_l < len_l`.
    let mut len_l = None;
    let mut src_l = None;
    let mut saw_cmp = false;
    for st in &head_blk.stmts {
        match &st.kind {
            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
            StmtKind::Assign(Place::Local(l), RValue::Len(Operand::Copy(Place::Local(s))))
                if len_l.is_none() =>
            {
                len_l = Some(*l);
                src_l = Some(*s);
            }
            StmtKind::Assign(
                Place::Local(c),
                RValue::Binary(
                    BinOp::Lt,
                    Operand::Copy(Place::Local(i)),
                    Operand::Copy(Place::Local(ln)),
                ),
            ) if *c == cond_l && *i == idx_l && Some(*ln) == len_l && !saw_cmp => {
                saw_cmp = true;
            }
            _ => return None,
        }
    }
    let (len_l, src_l) = (len_l?, src_l?);
    if !saw_cmp {
        return None;
    }
    // `bb_loop` must have sole predecessor `bb_head`.
    if preds.get(&bb_loop).is_none_or(|ps| ps.as_slice() != [bb_head]) {
        return None;
    }
    let mut loop_locals: HashSet<LocalId> = [idx_l, len_l, cond_l].into_iter().collect();
    let loop_blk = &body.blocks[bb_loop as usize];
    let mut item_l: Option<LocalId> = None;
    let mut pushed_l: Option<LocalId> = None;
    let mut slot_l: Option<LocalId> = None;
    let mut wrote_slot = false;
    let mut bumped_idx = false;
    for st in &loop_blk.stmts {
        match &st.kind {
            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
            StmtKind::Assign(
                Place::Local(l),
                RValue::Load(Place::Index { base, index }),
            ) if *base == src_l
                && **index == Operand::Copy(Place::Local(idx_l))
                && item_l.is_none() =>
            {
                item_l = Some(*l);
                pushed_l = Some(*l);
                loop_locals.insert(*l);
            }
            StmtKind::Assign(
                Place::Local(l),
                RValue::Use(Operand::Copy(Place::Local(p)))
                | RValue::Cast { val: Operand::Copy(Place::Local(p)), .. }
                | RValue::SumNew { value: Operand::Copy(Place::Local(p)), .. },
            ) if Some(*p) == pushed_l && slot_l.is_none() => {
                pushed_l = Some(*l);
                loop_locals.insert(*l);
            }
            StmtKind::Assign(
                Place::Local(sl),
                RValue::Call { func: Callee::Runtime("ts_array_push_slot"), args },
            ) if args.as_slice() == [Operand::Copy(Place::Local(packed_l))] && slot_l.is_none() => {
                slot_l = Some(*sl);
                loop_locals.insert(*sl);
            }
            StmtKind::Assign(
                Place::Cell(sl),
                RValue::Use(Operand::Copy(Place::Local(v))),
            ) if Some(*sl) == slot_l && Some(*v) == pushed_l && !wrote_slot => {
                wrote_slot = true;
            }
            StmtKind::Assign(
                Place::Local(i),
                RValue::Binary(
                    BinOp::Add,
                    Operand::Copy(Place::Local(i2)),
                    Operand::Const(Const::Int(1)),
                ),
            ) if *i == idx_l && *i2 == idx_l && wrote_slot && !bumped_idx => {
                bumped_idx = true;
            }
            _ => return None,
        }
    }
    let (loop_blocks, loop_back_bb) = if wrote_slot && bumped_idx {
        if !matches!(loop_blk.term, Term::Goto(t) if t == bb_head) {
            return None;
        }
        (vec![bb_head, bb_loop], bb_loop)
    } else if !wrote_slot
        && slot_l.is_none()
        && let Some(pv) = pushed_l
        && let Term::Call {
            func: Callee::Runtime("ts_array_push_unknown"),
            args,
            dest: None,
            ret: bb_loop_end,
            ..
        } = &loop_blk.term
        && args.as_slice() == [Operand::Copy(Place::Local(packed_l)), Operand::Copy(Place::Local(pv))]
    {
        if preds.get(bb_loop_end).is_none_or(|ps| ps.as_slice() != [bb_loop]) {
            return None;
        }
        let end_blk = &body.blocks[*bb_loop_end as usize];
        if !matches!(end_blk.term, Term::Goto(t) if t == bb_head) {
            return None;
        }
        let mut ok_inc = false;
        for st in &end_blk.stmts {
            match &st.kind {
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                StmtKind::Assign(
                    Place::Local(i),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(i2)),
                        Operand::Const(Const::Int(1)),
                    ),
                ) if *i == idx_l && *i2 == idx_l && !ok_inc => ok_inc = true,
                _ => return None,
            }
        }
        if !ok_inc {
            return None;
        }
        (vec![bb_head, bb_loop, *bb_loop_end], *bb_loop_end)
    } else {
        return None;
    };

    // `bb_head` must have ONLY `bb_init` and `loop_back_bb` as predecessors.
    let head_preds = preds.get(&bb_head)?;
    if head_preds.len() != 2
        || !(head_preds.contains(&bb_init) && head_preds.contains(&loop_back_bb))
    {
        return None;
    }

    // Verify `loop_locals` are never read outside `{bb_init} U loop_blocks`,
    // and `packed_l` is never read/written outside its def, the loop push,
    // `Len(packed_l)` in `bb_exit`/`call_bb`, and `call_bb`'s terminator.
    let (_, packed_def_idx) = def_stmt[packed_l as usize]?;
    for (bi, blk) in body.blocks.iter().enumerate() {
        let bb = bi as BlockId;
        let in_loop = loop_blocks.contains(&bb);
        for (si, st) in blk.stmts.iter().enumerate() {
            let (reads, write) = crate::mir::statement_effects(&st.kind);
            if !in_loop
                && bb != bb_init
                && (reads.iter().any(|r| loop_locals.contains(r))
                    || write.is_some_and(|w| loop_locals.contains(&w)))
            {
                return None;
            }
            if bb == bb_init && si == packed_def_idx {
                continue;
            }
            if in_loop {
                continue;
            }
            let ok_packed_stmt = (bb == bb_exit || bb == call_bb)
                && matches!(
                    &st.kind,
                    StmtKind::Assign(
                        Place::Local(_),
                        RValue::Len(Operand::Copy(Place::Local(p)) | Operand::Move(Place::Local(p))),
                    ) if *p == packed_l
                );
            if !ok_packed_stmt
                && (reads.contains(&packed_l) || write == Some(packed_l))
            {
                return None;
            }
        }
        if !in_loop
            && bb != bb_init
            && (crate::mir::terminator_reads(&blk.term).iter().any(|r| loop_locals.contains(r))
                || crate::mir::terminator_writes(&blk.term).is_some_and(|w| loop_locals.contains(&w)))
        {
            return None;
        }
        if !in_loop
            && bb != call_bb
            && (crate::mir::terminator_reads(&blk.term).contains(&packed_l)
                || crate::mir::terminator_writes(&blk.term) == Some(packed_l))
        {
            return None;
        }
    }
    let _ = def_count;
    Some(SpreadCopyLoop { bb_init, bb_exit, src_l, loop_blocks })
}

#[expect(clippy::too_many_arguments)]
fn operand_matches_param(
    body: &Body,
    analysis: &Analysis,
    def_count: &[u32],
    def_stmt: &[Option<(BlockId, usize)>],
    op: &Operand,
    def_bb: BlockId,
    def_idx: usize,
    chain: &[BlockId],
    pty: &Ty,
    pr: Repr,
) -> Option<Operand> {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            if !local_unmodified_after(body, def_count, *l, def_bb, def_idx, chain) {
                return None;
            }
            let decl = &body.locals[*l as usize];
            if decl.boxed || decl.cell {
                return None;
            }
            let ty_matches = decl.ty == *pty
                || (matches!(decl.ty, Ty::Unknown | Ty::Any) && matches!(pty, Ty::Unknown | Ty::Any));
            let repr_ok = !pty.is_num() || decl.repr == pr;
            let exact = ty_matches && repr_ok;
            let num_same = decl.ty.is_num() && pty.is_num() && decl.repr == pr;
            let class_sub = matches!((&decl.ty, pty), (Ty::Class(sub), Ty::Class(base))
                if sub == base || Infer::derives_from(analysis, sub, base));
            let non_boxed_opt = matches!(pty, Ty::Opt(inner, _)
                if !crate::ty::opt_boxed(inner) && (decl.ty == **inner
                    || matches!((&decl.ty, inner.as_ref()), (Ty::Class(sub), Ty::Class(base))
                        if sub == base || Infer::derives_from(analysis, sub, base))));
            if exact || num_same || class_sub || non_boxed_opt {
                return Some(Operand::Copy(Place::Local(*l)));
            }
            // Recover exact `i64` before `IntToF64` when parameter expects `Repr::Int`.
            if decl.ty.is_num()
                && pty.is_num()
                && decl.repr == Repr::F64
                && pr == Repr::Int
                && def_count[*l as usize] == 1
                && let Some((cb, ci)) = def_stmt[*l as usize]
                && let StmtKind::Assign(
                    Place::Local(_),
                    RValue::Cast { op: CastOp::IntToF64, val },
                ) = &body.blocks[cb as usize].stmts[ci].kind
            {
                return operand_matches_param(
                    body, analysis, def_count, def_stmt, val, cb, ci, chain, pty, pr,
                );
            }
            None
        }
        Operand::Const(c) => match (c, pty, pr) {
            (Const::F64(_), ty, Repr::F64) if ty.is_num() => Some(op.clone()),
            (Const::Int(_), ty, Repr::Int) if ty.is_num() => Some(op.clone()),
            (Const::Int(n), ty, Repr::F64) if ty.is_num() => {
                Some(Operand::Const(Const::F64((*n as f64).to_bits())))
            }
            (Const::Bool(_), Ty::Bool, _) => Some(op.clone()),
            (Const::Str(_), Ty::Str, _) => Some(op.clone()),
            (Const::Null, ty, _) if ty.is_opt() && !crate::ty::opt_boxed(ty.inner()) => {
                Some(op.clone())
            }
            (Const::Undef, ty, _) if ty.is_opt() && !crate::ty::opt_boxed(ty.inner()) => {
                Some(op.clone())
            }
            _ => None,
        },
        _ => None,
    }
}

#[expect(clippy::too_many_arguments)]
fn unbox_item_for_param(
    body: &Body,
    analysis: &Analysis,
    def_count: &[u32],
    def_stmt: &[Option<(BlockId, usize)>],
    arr_elem: &Ty,
    item: &Operand,
    arr_bb: BlockId,
    arr_idx: usize,
    chain: &[BlockId],
    pty: &Ty,
    pr: Repr,
) -> Option<Operand> {
    if *arr_elem != Ty::Unknown {
        return operand_matches_param(
            body, analysis, def_count, def_stmt, item, arr_bb, arr_idx, chain, pty, pr,
        );
    }
    if matches!(pty, Ty::Unknown | Ty::Any) {
        return operand_matches_param(
            body, analysis, def_count, def_stmt, item, arr_bb, arr_idx, chain, pty, pr,
        );
    }
    let resolved = resolve_copy_op(body, def_count, def_stmt, item.clone());
    let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = resolved else {
        return None;
    };
    if def_count[l as usize] != 1 {
        return None;
    }
    let (sbb, sidx) = def_stmt[l as usize]?;
    let StmtKind::Assign(Place::Local(_), RValue::SumNew { value, .. }) =
        &body.blocks[sbb as usize].stmts[sidx].kind
    else {
        return None;
    };
    operand_matches_param(body, analysis, def_count, def_stmt, value, sbb, sidx, chain, pty, pr)
}

fn missing_arg_for_param(sig: &FnSig, pty: &Ty, pr: Repr) -> Option<Operand> {
    if let Ty::Opt(inner, n) = pty
        && inner.is_num()
    {
        return Some(Operand::Const(Const::F64(crate::ty::opt_num_absent(*n))));
    }
    if pty.is_opt() && !crate::ty::opt_boxed(pty.inner()) {
        return Some(Operand::Const(Const::Undef));
    }
    if !sig.takes_argc() {
        return None;
    }
    if pty.is_num() {
        return Some(if pr == Repr::Int {
            Operand::Const(Const::Int(0))
        } else {
            Operand::Const(Const::F64(0.0_f64.to_bits()))
        });
    }
    if *pty == Ty::Bool {
        return Some(Operand::Const(Const::Bool(false)));
    }
    if pty.is_ptr() && !matches!(pty, Ty::Unknown | Ty::Any | Ty::Sum(_)) {
        return Some(Operand::Const(Const::Null));
    }
    None
}

fn box_to_unknown_rv(analysis: &Analysis, ret_ty: &Ty, ret_repr: Repr, local: LocalId) -> Option<RValue> {
    let members = analysis.tagged_members(&Ty::Unknown)?;
    let slots = crate::ty::sum_slots(&members)?;
    let val = Operand::Copy(Place::Local(local));
    match ret_ty {
        Ty::Num if ret_repr == Repr::F64 => {
            let (_, slot, tag) = slots.iter().find(|(m, _, _)| *m == Ty::Num)?;
            Some(RValue::SumNew { tag: *tag, slot: *slot, value: val, desc: None, on_stack: false })
        }
        Ty::Str => {
            let (_, slot, tag) = slots.iter().find(|(m, _, _)| *m == Ty::Str)?;
            Some(RValue::SumNew { tag: *tag, slot: *slot, value: val, desc: None, on_stack: false })
        }
        Ty::Bool => {
            let (_, slot, tag) = slots.iter().find(|(m, _, _)| *m == Ty::Bool)?;
            Some(RValue::SumNew { tag: *tag, slot: *slot, value: val, desc: None, on_stack: false })
        }
        Ty::Null => {
            let (_, slot, tag) = slots.iter().find(|(m, _, _)| *m == Ty::Null)?;
            Some(RValue::SumNew { tag: *tag, slot: *slot, value: val, desc: None, on_stack: false })
        }
        Ty::Array(e) if **e == Ty::Unknown => {
            let (_, slot, tag) = slots.iter().find(|(m, _, _)| m == ret_ty)?;
            Some(RValue::SumNew { tag: *tag, slot: *slot, value: val, desc: None, on_stack: false })
        }
        Ty::Dict(e) if **e == Ty::Unknown => {
            let (_, slot, tag) = slots.iter().find(|(m, _, _)| m == ret_ty)?;
            Some(RValue::SumNew { tag: *tag, slot: *slot, value: val, desc: None, on_stack: false })
        }
        Ty::Class(_) | Ty::Fn(_) | Ty::Shape(_) | Ty::Tuple(_)
            if analysis.described.contains(ret_ty) =>
        {
            let (_, slot, tag) = slots.iter().find(|(m, _, _)| *m == Ty::Described)?;
            debug_assert_eq!(*slot, SumSlot::Desc);
            Some(RValue::SumNew {
                tag: *tag,
                slot: *slot,
                value: val,
                desc: Some(ret_ty.clone()),
                on_stack: false,
            })
        }
        _ => None,
    }
}

fn operand_abi_matches(body: &Body, analysis: &Analysis, op: &Operand, want: &(Ty, Repr)) -> bool {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            let decl = &body.locals[*l as usize];
            if decl.boxed || decl.cell {
                return false;
            }
            let ty_same = decl.ty == want.0
                || (matches!(decl.ty, Ty::Unknown | Ty::Any) && matches!(want.0, Ty::Unknown | Ty::Any))
                || (decl.ty.is_num() && want.0.is_num());
            let repr_ok = !want.0.is_num() || decl.repr == want.1;
            (ty_same && repr_ok)
                || matches!((&decl.ty, &want.0), (Ty::Class(a), Ty::Class(b))
                    if a == b || Infer::derives_from(analysis, a, b))
                || matches!(&want.0, Ty::Opt(inner, _) if !crate::ty::opt_boxed(inner)
                    && (decl.ty == **inner
                        || matches!((&decl.ty, inner.as_ref()), (Ty::Class(a), Ty::Class(b))
                            if a == b || Infer::derives_from(analysis, a, b))))
        }
        Operand::Const(c) => match (c, &want.0, want.1) {
            (Const::Int(_), ty, Repr::Int) if ty.is_num() => true,
            (Const::F64(_), ty, Repr::F64) if ty.is_num() => true,
            (Const::F64(_), Ty::Opt(inner, _), Repr::F64) if inner.is_num() => true,
            (Const::Bool(_), Ty::Bool, _) => true,
            (Const::Str(_), Ty::Str, _) => true,
            (Const::Null | Const::Undef, ty, _) if ty.is_ptr() => true,
            _ => false,
        },
        _ => false,
    }
}

fn devirt_const_key_calls_step(body: &mut Body, table: &ClassCallTable, analysis: &Analysis) -> bool {
    let n = body.locals.len();
    let mut def_count = vec![0u32; n];
    let mut def_stmt: Vec<Option<(BlockId, usize)>> = vec![None; n];
    let mut use_count = vec![0u32; n];
    for &p in &body.params {
        def_count[p as usize] = 1;
    }
    for (bi, blk) in body.blocks.iter().enumerate() {
        let bb = bi as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            let (reads, write) = crate::mir::statement_effects(&st.kind);
            for r in reads {
                use_count[r as usize] = use_count[r as usize].saturating_add(1);
            }
            if let Some(w) = write {
                def_count[w as usize] = def_count[w as usize].saturating_add(1);
                if def_count[w as usize] == 1 {
                    def_stmt[w as usize] = Some((bb, si));
                } else {
                    def_stmt[w as usize] = None;
                }
            }
        }
        for r in crate::mir::terminator_reads(&blk.term) {
            use_count[r as usize] = use_count[r as usize].saturating_add(1);
        }
        if let Some(w) = crate::mir::terminator_writes(&blk.term) {
            def_count[w as usize] = def_count[w as usize].saturating_add(2);
            def_stmt[w as usize] = None;
        }
    }
    let preds = body.predecessors();

    for bi in 0..body.blocks.len() {
        let bb = bi as BlockId;
        let Term::Call { func: Callee::Static(callee_name), args, dest, ret, unwind } =
            &body.blocks[bi].term
        else {
            continue;
        };
        let bare = callee_name.trim_start_matches('@');
        enum Site<'a> {
            Any { recv: &'a Operand, key: &'a Operand, arr: &'a Operand, count: &'a Operand },
            Class { cls: &'a str, obj: &'a Operand, key: &'a Operand, arr: &'a Operand, count: &'a Operand },
            Desc { str_id: u32, recv: &'a Operand, arr: &'a Operand, count: &'a Operand },
        }
        let site = if bare == "ts.any.call_method" && args.len() == 5 {
            Site::Any { recv: &args[0], key: &args[1], arr: &args[2], count: &args[3] }
        } else if let Some(cls) = table.class_callers.get(bare) && args.len() == 6 {
            Site::Class { cls: cls.as_str(), obj: &args[0], key: &args[2], arr: &args[3], count: &args[4] }
        } else if let Some(&str_id) = table.desc_callers.get(bare) && args.len() == 4 {
            Site::Desc { str_id, recv: &args[0], arr: &args[1], count: &args[2] }
        } else {
            continue;
        };

        let (arr_op, count_op) = match site {
            Site::Any { arr, count, .. }
            | Site::Class { arr, count, .. }
            | Site::Desc { arr, count, .. } => (arr.clone(), count.clone()),
        };

        // Resolve the arguments array (either direct `RValue::Array` or spread copy-loop).
        let arr_resolved = resolve_copy_op(body, &def_count, &def_stmt, arr_op.clone());
        let (Operand::Copy(Place::Local(arr_l)) | Operand::Move(Place::Local(arr_l))) = arr_resolved
        else {
            continue;
        };
        if def_count[arr_l as usize] != 1 {
            continue;
        }
        let Some((arr_def_bb, arr_def_idx)) = def_stmt[arr_l as usize] else { continue };
        let StmtKind::Assign(Place::Local(_), RValue::Array { elem, items, .. }) =
            &body.blocks[arr_def_bb as usize].stmts[arr_def_idx].kind
        else {
            continue;
        };

        let (orig_arr_l, orig_arr_bb, orig_arr_idx, arr_elem, items_vec, copy_loop, full_chain) =
            if items.is_empty()
                && let Some(spread_loop) = match_spread_copy_loop(
                    body, &preds, &def_count, &def_stmt, arr_l, arr_def_bb, bb,
                )
            {
                if !count_matches_array(body, &def_count, &def_stmt, &count_op, arr_l, None) {
                    continue;
                }
                let src_resolved = resolve_copy_op(
                    body,
                    &def_count,
                    &def_stmt,
                    Operand::Copy(Place::Local(spread_loop.src_l)),
                );
                let (Operand::Copy(Place::Local(src_arr_l)) | Operand::Move(Place::Local(src_arr_l))) =
                    src_resolved
                else {
                    continue;
                };
                if def_count[src_arr_l as usize] != 1 {
                    continue;
                }
                let Some((sbb, sidx)) = def_stmt[src_arr_l as usize] else { continue };
                let StmtKind::Assign(Place::Local(_), RValue::Array { elem: se, items: si, .. }) =
                    &body.blocks[sbb as usize].stmts[sidx].kind
                else {
                    continue;
                };
                if !array_never_mutated(body, src_arr_l, sbb, sidx, bb, &spread_loop.loop_blocks) {
                    continue;
                }
                let mut chain = linear_chain_to(body, &preds, spread_loop.bb_init);
                chain.extend(spread_loop.loop_blocks.iter().copied());
                if spread_loop.bb_exit != bb {
                    chain.push(spread_loop.bb_exit);
                }
                chain.push(bb);
                (src_arr_l, sbb, sidx, se.clone(), si.clone(), Some(spread_loop), chain)
            } else {
                if !count_matches_array(
                    body,
                    &def_count,
                    &def_stmt,
                    &count_op,
                    arr_l,
                    Some(items.len()),
                ) {
                    continue;
                }
                if !array_never_mutated(body, arr_l, arr_def_bb, arr_def_idx, bb, &[]) {
                    continue;
                }
                let chain = linear_chain_to(body, &preds, bb);
                (arr_l, arr_def_bb, arr_def_idx, elem.clone(), items.clone(), None, chain)
            };
        let _ = orig_arr_l;

        // Resolve receiver class and unboxed receiver operand.
        let (cls, orig_recv): (String, Operand) = match site {
            Site::Class { cls, obj, .. } => {
                let r = resolve_copy_op(body, &def_count, &def_stmt, obj.clone());
                let (Operand::Copy(Place::Local(ol)) | Operand::Move(Place::Local(ol))) = r else {
                    continue;
                };
                if !matches!(
                    &body.locals[ol as usize].ty,
                    Ty::Class(actual) if actual == cls || Infer::derives_from(analysis, actual, cls)
                ) {
                    continue;
                }
                (cls.to_string(), Operand::Copy(Place::Local(ol)))
            }
            Site::Any { recv, .. } | Site::Desc { recv, .. } => {
                let r = resolve_copy_op(body, &def_count, &def_stmt, recv.clone());
                let (Operand::Copy(Place::Local(rl)) | Operand::Move(Place::Local(rl))) = r else {
                    continue;
                };
                if def_count[rl as usize] != 1 {
                    continue;
                }
                let Some((rbb, ridx)) = def_stmt[rl as usize] else { continue };
                let StmtKind::Assign(
                    Place::Local(_),
                    RValue::SumNew { desc: Some(Ty::Class(cls)), value, .. },
                ) = &body.blocks[rbb as usize].stmts[ridx].kind
                else {
                    continue;
                };
                let (Operand::Copy(Place::Local(ol)) | Operand::Move(Place::Local(ol))) = value
                else {
                    continue;
                };
                if body.locals[*ol as usize].ty != Ty::Class(cls.clone())
                    || !local_unmodified_after(body, &def_count, *ol, rbb, ridx, &full_chain)
                {
                    continue;
                }
                (cls.clone(), Operand::Copy(Place::Local(*ol)))
            }
        };

        // Resolve constant method key.
        let str_id = match site {
            Site::Desc { str_id, .. } => str_id,
            Site::Any { key, .. } | Site::Class { key, .. } => {
                match resolve_copy_op(body, &def_count, &def_stmt, key.clone()) {
                    Operand::Const(Const::Str(id)) => id,
                    _ => continue,
                }
            }
        };

        let Some(target) = table.by_class_key.get(&(cls.clone(), str_id)) else { continue };
        let sig = &target.sig;
        if sig.rest || sig.is_async || sig.is_generator {
            continue;
        }
        let Some(ci) = analysis.classes.get(&cls) else { continue };
        if ci.field(&target.mname).is_some() || ci.getters.contains_key(&target.mname) {
            continue;
        }
        if ci.polymorphic {
            let sub_ok = analysis.classes.iter().all(|(sub_name, sub_ci)| {
                if sub_name == &cls || !Infer::derives_from(analysis, sub_name, &cls) {
                    return true;
                }
                if sub_ci.field(&target.mname).is_some() || sub_ci.getters.contains_key(&target.mname) {
                    return false;
                }
                match sub_ci.methods.get(&target.mname) {
                    Some(sub_sig) => {
                        sub_sig.params == sig.params
                            && sub_sig.param_repr == sig.param_repr
                            && sub_sig.rest == sig.rest
                            && sub_sig.takes_argc() == sig.takes_argc()
                            && sub_sig.ret == sig.ret
                            && sub_sig.ret_repr == sig.ret_repr
                    }
                    None => true,
                }
            });
            if !sub_ok {
                continue;
            }
        }

        // Unbox each packed argument into the target method's parameter ABI.
        let mut call_args = Vec::with_capacity(1 + sig.params.len() + usize::from(sig.takes_argc()));
        call_args.push(orig_recv.clone());
        let mut args_ok = true;
        for (idx, pty) in sig.params.iter().enumerate() {
            let pr = sig.param_repr.get(idx).copied().unwrap_or(Repr::F64);
            let mapped = if idx < items_vec.len() {
                unbox_item_for_param(
                    body,
                    analysis,
                    &def_count,
                    &def_stmt,
                    &arr_elem,
                    &items_vec[idx],
                    orig_arr_bb,
                    orig_arr_idx,
                    &full_chain,
                    pty,
                    pr,
                )
            } else {
                missing_arg_for_param(sig, pty, pr)
            };
            match mapped {
                Some(op) => call_args.push(op),
                None => {
                    args_ok = false;
                    break;
                }
            }
        }
        if !args_ok {
            continue;
        }
        if sig.takes_argc() {
            call_args.push(Operand::Const(Const::Int(items_vec.len() as i64)));
        }

        let ret_blk = *ret;
        let unwind_blk = *unwind;
        let orig_dest = dest.clone();
        let mut dead_eval_idx: Option<usize> = None;
        let dest_unused = match &orig_dest {
            None => true,
            Some(Place::Local(d)) if use_count[*d as usize] == 0 => true,
            Some(Place::Local(d))
                if use_count[*d as usize] == 1
                    && preds.get(&ret_blk).is_some_and(|ps| ps.as_slice() == [bb])
                    && body.locals[*d as usize].group.is_none() =>
            {
                dead_eval_idx = body.blocks[ret_blk as usize].stmts.iter().position(|st| {
                    matches!(
                        &st.kind,
                        StmtKind::Eval(RValue::Use(
                            Operand::Copy(Place::Local(u)) | Operand::Move(Place::Local(u))
                        )) if u == d
                    )
                });
                dead_eval_idx.is_some()
            }
            _ => false,
        };

        // Pick the concrete callee symbol (preferring `.void` when the result is
        // unused, and recovering the non-void twin when a `.void` call was
        // recorded in `ts.class.call.*` for a chainable method whose result is used).
        let (chosen_callee, check_sig_name, ret_ty, ret_repr) = match &target.callee {
            TargetCallee::Static(sym) => {
                let bare = sym.trim_start_matches('@');
                if let Some(stem) = bare.strip_suffix(".void") {
                    if dest_unused {
                        (
                            Callee::Static(sym.clone()),
                            bare.to_string(),
                            Ty::Void,
                            Repr::Int,
                        )
                    } else {
                        (
                            Callee::Static(stem.to_string()),
                            stem.to_string(),
                            sig.call_result(),
                            sig.ret_repr,
                        )
                    }
                } else if dest_unused && table.body_sigs.contains_key(&format!("{bare}.void")) {
                    let void_name = format!("{bare}.void");
                    (
                        Callee::Static(void_name.clone()),
                        void_name,
                        Ty::Void,
                        Repr::Int,
                    )
                } else {
                    (
                        Callee::Static(sym.clone()),
                        bare.to_string(),
                        sig.call_result(),
                        sig.ret_repr,
                    )
                }
            }
            TargetCallee::Virtual { class, slot } => (
                Callee::Virtual { recv: orig_recv, class: class.clone(), slot: *slot },
                sig.ll_name.trim_start_matches('@').to_string(),
                sig.call_result(),
                sig.ret_repr,
            ),
        };
        // Verify the call ABI directly against the concrete MIR body signature.
        let Some(bsig) = table.body_sigs.get(check_sig_name.as_str()) else { continue };
        let ret_same = bsig.ret.0 == ret_ty
            || (matches!(bsig.ret.0, Ty::Unknown | Ty::Any) && matches!(ret_ty, Ty::Unknown | Ty::Any));
        let ret_repr_ok = !ret_ty.is_num() || bsig.ret.1 == ret_repr;
        if bsig.params.len() != call_args.len()
            || !ret_same
            || !ret_repr_ok
            || !call_args
                .iter()
                .zip(&bsig.params)
                .all(|(arg, want)| operand_abi_matches(body, analysis, arg, want))
        {
            continue;
        }

        let (new_dest, box_stmt): (Option<Place>, Option<Stmt>) = if dest_unused {
            if ret_ty == Ty::Void {
                (None, None)
            } else {
                let tmp = body.new_temp(ret_ty, ret_repr);
                (Some(Place::Local(tmp)), None)
            }
        } else if let Some(Place::Local(d)) = orig_dest {
            if matches!(ret_ty, Ty::Unknown | Ty::Any) {
                (Some(Place::Local(d)), None)
            } else if preds.get(&ret_blk).is_some_and(|ps| ps.as_slice() == [bb]) {
                let next_tmp = body.locals.len() as LocalId;
                let Some(box_rv) = box_to_unknown_rv(analysis, &ret_ty, ret_repr, next_tmp) else {
                    continue;
                };
                let tmp = body.new_temp(ret_ty, ret_repr);
                debug_assert_eq!(tmp, next_tmp);
                let span = body.blocks[bi].span;
                (Some(Place::Local(tmp)), Some(Stmt::new(StmtKind::Assign(Place::Local(d), box_rv), span)))
            } else {
                continue;
            }
        } else {
            continue;
        };

        let new_callee = chosen_callee;

        if let Some(ev_idx) = dead_eval_idx {
            body.blocks[ret_blk as usize].stmts.remove(ev_idx);
        }
        if let Some(st) = box_stmt {
            body.blocks[ret_blk as usize].stmts.insert(0, st);
        }
        body.blocks[bi].term = Term::Call {
            func: new_callee,
            args: call_args,
            dest: new_dest,
            ret: ret_blk,
            unwind: unwind_blk,
        };
        if let Some(spread_loop) = copy_loop {
            body.blocks[spread_loop.bb_init as usize].term = Term::Goto(spread_loop.bb_exit);
            crate::mir::clear_unreachable(body);
        }
        return true;
    }
    false
}

fn devirt_const_key_calls(body: &mut Body, table: &ClassCallTable, analysis: &Analysis) -> bool {
    if table.by_class_key.is_empty()
        || body.is_async
        || body.is_generator
        || body.coroutine.is_some()
    {
        return false;
    }
    let has_candidate = body.blocks.iter().any(|blk| {
        if let Term::Call { func: Callee::Static(name), .. } = &blk.term {
            let bare = name.trim_start_matches('@');
            bare == "ts.any.call_method"
                || table.class_callers.contains_key(bare)
                || table.desc_callers.contains_key(bare)
        } else {
            false
        }
    });
    if !has_candidate {
        return false;
    }
    let mut changed = false;
    let limit = body.blocks.len().max(1);
    for _ in 0..limit {
        if !devirt_const_key_calls_step(body, table, analysis) {
            break;
        }
        changed = true;
    }
    changed
}

// ---------------------------------------------------------------------------
// 3D: Local closure env-load forwarding + constant-index array forwarding
// 3E: Constant-length unmutated array-loop unrolling
// 3F: Direct `ts.dynamic.call.*` resolution
// ---------------------------------------------------------------------------

struct LocalDefs {
    def_count: Vec<u32>,
    def_stmt: Vec<Option<(BlockId, usize)>>,
    total_writes: Vec<u32>,
    single_write_bb: Vec<Option<BlockId>>,
    preds: HashMap<BlockId, Vec<BlockId>>,
    in_loop: HashSet<BlockId>,
}

impl LocalDefs {
    fn compute(body: &Body) -> Self {
        let n = body.locals.len();
        let mut def_count = vec![0u32; n];
        let mut def_stmt = vec![None; n];
        let mut total_writes = vec![0u32; n];
        let mut single_write_bb = vec![None; n];
        for &p in &body.params {
            def_count[p as usize] = 1;
            total_writes[p as usize] = 1;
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
                    total_writes[w as usize] = total_writes[w as usize].saturating_add(1);
                    if total_writes[w as usize] == 1 {
                        single_write_bb[w as usize] = Some(bb);
                    } else {
                        single_write_bb[w as usize] = None;
                    }
                }
            }
            if let Some(w) = crate::mir::terminator_writes(&blk.term) {
                def_count[w as usize] = def_count[w as usize].saturating_add(2);
                def_stmt[w as usize] = None;
                total_writes[w as usize] = total_writes[w as usize].saturating_add(1);
                if total_writes[w as usize] == 1 {
                    single_write_bb[w as usize] = Some(bb);
                } else {
                    single_write_bb[w as usize] = None;
                }
            }
        }
        Self {
            def_count,
            def_stmt,
            total_writes,
            single_write_bb,
            preds: body.predecessors(),
            in_loop: crate::mir::blocks_on_a_cycle(body),
        }
    }

    fn resolve_copy(&self, body: &Body, op: Operand) -> Operand {
        resolve_copy_op(body, &self.def_count, &self.def_stmt, op)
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
        if self.total_writes[local as usize] == 1 {
            match self.single_write_bb[local as usize] {
                None => return true,
                Some(wbb) if !self.in_loop.contains(&wbb) => {
                    if wbb != start_bb {
                        return true;
                    }
                    let blk = &body.blocks[start_bb as usize];
                    let written_after = blk.stmts[(start_si + 1)..]
                        .iter()
                        .any(|st| crate::mir::statement_effects(&st.kind).1 == Some(local))
                        || crate::mir::terminator_writes(&blk.term) == Some(local);
                    if !written_after {
                        return true;
                    }
                }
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

fn forward_local_compatible(body: &Body, src: LocalId, dst: LocalId) -> bool {
    let sd = &body.locals[src as usize];
    let dd = &body.locals[dst as usize];
    if sd.boxed || sd.cell || dd.boxed || dd.cell {
        return false;
    }
    if sd.repr != dd.repr || sd.ty.ll_repr(sd.repr) != dd.ty.ll_repr(sd.repr) {
        return false;
    }
    if crate::mir::rc_managed(&sd.ty) != crate::mir::rc_managed(&dd.ty) {
        return false;
    }
    inline_ty_compatible(&sd.ty, sd.repr, &dd.ty, dd.repr)
        || matches!((sd.ty.inner(), dd.ty.inner()), (Ty::Fn(_), Ty::Fn(_)))
}

fn forward_const_compatible(body: &Body, op: &Operand, dst: LocalId) -> bool {
    let dd = &body.locals[dst as usize];
    if dd.boxed || dd.cell {
        return false;
    }
    let Operand::Const(c) = op else { return false };
    match (c, &dd.ty, dd.repr) {
        (Const::Int(_), ty, Repr::Int) if ty.is_num() => true,
        (Const::F64(_), ty, Repr::F64) if ty.is_num() => true,
        (Const::Bool(_), ty, _) if ty.is_bool() => true,
        (Const::Str(_), ty, _) if ty.is_str() => true,
        (Const::Null, ty, _) if *ty == Ty::Null || (ty.is_opt() && !crate::ty::opt_boxed(ty.inner())) => true,
        (Const::Undef, ty, _) if *ty == Ty::Undef || (ty.is_opt() && !crate::ty::opt_boxed(ty.inner())) => true,
        _ => false,
    }
}

fn collect_array_aliases(body: &Body, arr_l: LocalId) -> HashSet<LocalId> {
    let mut tracked = HashSet::default();
    tracked.insert(arr_l);
    loop {
        let mut grew = false;
        for blk in &body.blocks {
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(
                        Place::Local(dst),
                        RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
                        | RValue::Load(Place::Local(src)),
                    ) if tracked.contains(src) && tracked.insert(*dst) => {
                        grew = true;
                    }
                    StmtKind::Assign(
                        Place::Local(dst),
                        RValue::Call { func: Callee::Runtime("ts_array_own_rest" | "ts_array_lend"), args },
                    ) if args.len() == 1
                        && matches!(
                            &args[0],
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))
                                if tracked.contains(src)
                        )
                        && tracked.insert(*dst) =>
                    {
                        grew = true;
                    }
                    _ => {}
                }
            }
        }
        if !grew {
            break;
        }
    }
    tracked
}

fn stmt_safe_for_tracked(st: &Stmt, tracked: &HashSet<LocalId>) -> bool {
    match &st.kind {
        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => return true,
        StmtKind::Assign(
            Place::Local(dst),
            RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))),
        )
        | StmtKind::Assign(Place::Local(dst), RValue::Load(Place::Local(src)))
            if tracked.contains(src) && tracked.contains(dst) =>
        {
            return true;
        }
        StmtKind::Assign(
            Place::Local(dst),
            RValue::Call { func: Callee::Runtime("ts_array_own_rest" | "ts_array_lend"), args },
        ) if args.len() == 1
            && tracked.contains(dst)
            && matches!(
                &args[0],
                Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))
                    if tracked.contains(src)
            ) =>
        {
            return true;
        }
        StmtKind::Assign(
            Place::Local(_),
            RValue::Len(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))),
        ) if tracked.contains(src) => {
            return true;
        }
        StmtKind::Assign(Place::Local(_), RValue::Load(Place::Index { base, index }))
            if tracked.contains(base) =>
        {
            return !tracked.iter().any(|&t| operand_mentions(index, t));
        }
        StmtKind::Assign(
            Place::Local(dst),
            RValue::Call { func: Callee::Runtime("ts_array_unknown_at"), args },
        ) if args.len() == 2
            && !tracked.contains(dst)
            && matches!(
                &args[0],
                Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))
                    if tracked.contains(src)
            ) =>
        {
            return !tracked.iter().any(|&t| operand_mentions(&args[1], t));
        }
        StmtKind::Assign(
            Place::Local(_),
            RValue::Binary(BinOp::Eq | BinOp::Ne, a, b),
        ) if (matches!(a, Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) if tracked.contains(l))
            && matches!(b, Operand::Const(Const::Null | Const::Undef)))
            || (matches!(b, Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) if tracked.contains(l))
                && matches!(a, Operand::Const(Const::Null | Const::Undef))) =>
        {
            return true;
        }
        _ => {}
    }
    let (reads, write) = crate::mir::statement_effects(&st.kind);
    !write.is_some_and(|w| tracked.contains(&w)) && !reads.iter().any(|r| tracked.contains(r))
}

fn term_safe_for_tracked(term: &Term, tracked: &HashSet<LocalId>) -> bool {
    if let Term::Call { func: Callee::Runtime("ts_array_unknown_at"), args, dest, .. } = term
        && args.len() == 2
        && matches!(
            &args[0],
            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))
                if tracked.contains(src)
        )
        && !tracked.iter().any(|&t| operand_mentions(&args[1], t))
        && dest
            .as_ref()
            .is_none_or(|p| !tracked.iter().any(|&t| place_mentions(p, t)))
    {
        return true;
    }
    !crate::mir::terminator_reads(term).iter().any(|r| tracked.contains(r))
        && !crate::mir::terminator_writes(term).is_some_and(|w| tracked.contains(&w))
}

fn array_never_mutated_anywhere(
    body: &Body,
    arr_l: LocalId,
    def_bb: BlockId,
    def_idx: usize,
) -> bool {
    if body.params.contains(&arr_l) {
        return false;
    }
    let tracked = collect_array_aliases(body, arr_l);
    if body.params.iter().any(|p| tracked.contains(p)) {
        return false;
    }
    for (bi, blk) in body.blocks.iter().enumerate() {
        let bb = bi as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            if bb == def_bb && si == def_idx {
                continue;
            }
            if !stmt_safe_for_tracked(st, &tracked) {
                return false;
            }
        }
        if !term_safe_for_tracked(&blk.term, &tracked) {
            return false;
        }
    }
    true
}

/// Path-sensitive check: verifies that `arr_l` (and its aliases) are never
/// mutated or escaped on any path from `(def_bb, def_idx)` to `(use_bb, use_si)`,
/// even if a disjoint branch elsewhere in the function escapes `arr_l`.
fn array_never_mutated_before(
    body: &Body,
    defs: &LocalDefs,
    arr_l: LocalId,
    def_bb: BlockId,
    def_idx: usize,
    use_bb: BlockId,
    use_si: usize,
) -> bool {
    if body.params.contains(&arr_l) {
        return false;
    }
    let tracked = collect_array_aliases(body, arr_l);
    if body.params.iter().any(|p| tracked.contains(p)) {
        return false;
    }
    if use_bb == def_bb {
        if use_si <= def_idx {
            return false;
        }
        return body.blocks[def_bb as usize].stmts[(def_idx + 1)..use_si]
            .iter()
            .all(|st| stmt_safe_for_tracked(st, &tracked));
    }
    let mut can_reach: HashSet<BlockId> = HashSet::default();
    let mut work: Vec<BlockId> = Vec::new();
    if let Some(ps) = defs.preds.get(&use_bb) {
        for &p in ps {
            if can_reach.insert(p) {
                work.push(p);
            }
        }
    }
    while let Some(b) = work.pop() {
        if b == def_bb {
            continue;
        }
        if b == ENTRY {
            return false;
        }
        if let Some(ps) = defs.preds.get(&b) {
            for &p in ps {
                if can_reach.insert(p) {
                    work.push(p);
                }
            }
        }
    }
    if !can_reach.contains(&def_bb) {
        return false;
    }
    let def_blk = &body.blocks[def_bb as usize];
    if !def_blk.stmts[(def_idx + 1)..]
        .iter()
        .all(|st| stmt_safe_for_tracked(st, &tracked))
        || !term_safe_for_tracked(&def_blk.term, &tracked)
    {
        return false;
    }
    let use_blk = &body.blocks[use_bb as usize];
    if can_reach.contains(&use_bb) {
        if !use_blk.stmts.iter().all(|st| stmt_safe_for_tracked(st, &tracked))
            || !term_safe_for_tracked(&use_blk.term, &tracked)
        {
            return false;
        }
    } else if !use_blk.stmts[..use_si.min(use_blk.stmts.len())]
        .iter()
        .all(|st| stmt_safe_for_tracked(st, &tracked))
    {
        return false;
    }
    for &b in &can_reach {
        if b == def_bb || b == use_bb {
            continue;
        }
        let blk = &body.blocks[b as usize];
        if !blk.stmts.iter().all(|st| stmt_safe_for_tracked(st, &tracked))
            || !term_safe_for_tracked(&blk.term, &tracked)
        {
            return false;
        }
    }
    true
}

fn operand_matches_array_elem(
    body: &Body,
    op: &Operand,
    elem: &Ty,
    elem_repr: Repr,
    unknown_only: bool,
) -> bool {
    if unknown_only {
        if !matches!(elem, Ty::Unknown | Ty::Any) {
            return false;
        }
        return match op {
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                body.locals.get(*l as usize).is_some_and(|d| {
                    !d.boxed && !d.cell && matches!(d.ty, Ty::Unknown | Ty::Any)
                })
            }
            Operand::Const(Const::Null | Const::Undef) => true,
            _ => false,
        };
    }
    if *elem == Ty::Void {
        return false;
    }
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            body.locals.get(*l as usize).is_some_and(|d| {
                !d.boxed
                    && !d.cell
                    && d.ty.ll_repr(d.repr) == elem.ll_repr(elem_repr)
                    && crate::mir::rc_managed(&d.ty) == crate::mir::rc_managed(elem)
                    && (d.ty == *elem
                        || (matches!(d.ty, Ty::Unknown | Ty::Any)
                            && matches!(elem, Ty::Unknown | Ty::Any))
                        || (d.ty.is_num() && elem.is_num() && d.repr == elem_repr))
            })
        }
        Operand::Const(c) => match c {
            Const::Int(_) => elem.is_num() && elem_repr == Repr::Int,
            Const::F64(_) => elem.is_num() && elem_repr == Repr::F64,
            Const::Bool(_) => elem.is_bool(),
            Const::Str(_) => elem.is_str(),
            Const::Null | Const::Undef => elem.ll_repr(elem_repr) == "ptr",
            _ => false,
        },
        _ => false,
    }
}

fn push_operand_as_copy(op: &Operand) -> Operand {
    match op {
        Operand::Move(Place::Local(l)) => Operand::Copy(Place::Local(*l)),
        other => other.clone(),
    }
}

fn stmt_mentions_local(st: &Stmt, target: LocalId) -> bool {
    let (reads, write) = crate::mir::statement_effects(&st.kind);
    write == Some(target)
        || reads.contains(&target)
        || matches!(st.kind, StmtKind::StorageLive(l) | StmtKind::StorageDead(l) if l == target)
}

fn term_mentions_local(term: &Term, target: LocalId) -> bool {
    crate::mir::terminator_writes(term) == Some(target)
        || crate::mir::terminator_reads(term).contains(&target)
}

fn fold_const_array_pushes_step(body: &mut Body) -> bool {
    const MAX_FOLD_ITEMS: usize = 8;

    #[derive(Clone)]
    enum PushKind {
        TermUnknown { bb: BlockId, val: Operand, ret: BlockId, span: oxc_span::Span },
        StmtUnknown { bb: BlockId, si: usize, val: Operand },
        SlotPush { bb: BlockId, si: usize, slot: LocalId, val: Operand },
    }

    impl PushKind {
        fn bb(&self) -> BlockId {
            match self {
                PushKind::TermUnknown { bb, .. }
                | PushKind::StmtUnknown { bb, .. }
                | PushKind::SlotPush { bb, .. } => *bb,
            }
        }
        fn start_pos(&self, body: &Body) -> usize {
            match self {
                PushKind::TermUnknown { bb, .. } => body.blocks[*bb as usize].stmts.len(),
                PushKind::StmtUnknown { si, .. } | PushKind::SlotPush { si, .. } => *si,
            }
        }
        fn end_pos(&self, body: &Body) -> usize {
            match self {
                PushKind::TermUnknown { bb, .. } => body.blocks[*bb as usize].stmts.len(),
                PushKind::StmtUnknown { si, .. } => *si,
                PushKind::SlotPush { si, .. } => *si + 1,
            }
        }
        fn val(&self) -> &Operand {
            match self {
                PushKind::TermUnknown { val, .. }
                | PushKind::StmtUnknown { val, .. }
                | PushKind::SlotPush { val, .. } => val,
            }
        }
        fn slot_local(&self) -> Option<LocalId> {
            match self {
                PushKind::SlotPush { slot, .. } => Some(*slot),
                _ => None,
            }
        }
    }

    let rpo = body.rpo();
    let mut rpo_pos: Vec<Option<usize>> = vec![None; body.blocks.len()];
    for (idx, &bb) in rpo.iter().enumerate() {
        rpo_pos[bb as usize] = Some(idx);
    }
    let idom = crate::mir::immediate_dominators(body);
    let in_loop = crate::mir::blocks_on_a_cycle(body);
    let n = body.locals.len();

    let mut def_count = vec![0u32; n];
    let mut def_stmt: Vec<Option<(BlockId, usize)>> = vec![None; n];
    let mut use_count = vec![0u32; n];
    for &p in &body.params {
        def_count[p as usize] = 1;
    }
    for &bb in &rpo {
        let blk = &body.blocks[bb as usize];
        for (si, st) in blk.stmts.iter().enumerate() {
            let (reads, write) = crate::mir::statement_effects(&st.kind);
            for r in reads {
                use_count[r as usize] = use_count[r as usize].saturating_add(1);
            }
            if let Some(w) = write {
                def_count[w as usize] = def_count[w as usize].saturating_add(1);
                if def_count[w as usize] == 1 {
                    def_stmt[w as usize] = Some((bb, si));
                } else {
                    def_stmt[w as usize] = None;
                }
            }
        }
        for r in crate::mir::terminator_reads(&blk.term) {
            use_count[r as usize] = use_count[r as usize].saturating_add(1);
        }
        if let Some(w) = crate::mir::terminator_writes(&blk.term) {
            def_count[w as usize] = def_count[w as usize].saturating_add(2);
            def_stmt[w as usize] = None;
        }
    }

    let site_dominates = |a: (BlockId, usize), b: (BlockId, usize)| -> bool {
        if a.0 == b.0 {
            a.1 < b.1
        } else {
            crate::mir::dominates(&idom, a.0, b.0)
        }
    };

    for arr_i in 0..n {
        let arr_l = arr_i as LocalId;
        if def_count[arr_i] != 1 || body.params.contains(&arr_l) {
            continue;
        }
        let ad = &body.locals[arr_i];
        if ad.boxed || ad.cell || ad.group.is_some() || ad.region.is_some() || ad.borrows.is_some() {
            continue;
        }
        let Some((init_bb, init_si)) = def_stmt[arr_i] else { continue };
        if in_loop.contains(&init_bb) {
            continue;
        }
        let (tmp_def, elem, elem_repr, init_items) = match &body.blocks[init_bb as usize].stmts[init_si].kind {
            StmtKind::Assign(
                Place::Local(_),
                RValue::Array { elem, elem_repr, items, on_stack: false },
            ) if items.len() < MAX_FOLD_ITEMS => {
                (None, elem.clone(), *elem_repr, items.clone())
            }
            StmtKind::Assign(
                Place::Local(_),
                RValue::Use(Operand::Copy(Place::Local(tmp)) | Operand::Move(Place::Local(tmp))),
            ) if *tmp != arr_l
                && def_count[*tmp as usize] == 1
                && use_count[*tmp as usize] == 1
                && !body.params.contains(tmp) =>
            {
                let td = &body.locals[*tmp as usize];
                if td.boxed || td.cell || td.group.is_some() || td.region.is_some() || td.borrows.is_some() {
                    continue;
                }
                if body.locals.iter().any(|l| l.borrows == Some(*tmp) || l.region == Some(*tmp)) {
                    continue;
                }
                let Some((tbb, tsi)) = def_stmt[*tmp as usize] else { continue };
                if tbb != init_bb || tsi >= init_si {
                    continue;
                }
                let StmtKind::Assign(
                    Place::Local(_),
                    RValue::Array { elem, elem_repr, items, on_stack: false },
                ) = &body.blocks[tbb as usize].stmts[tsi].kind
                else {
                    continue;
                };
                if items.len() >= MAX_FOLD_ITEMS {
                    continue;
                }
                // Initial items must not be modified between `tsi` and `init_si`.
                let init_item_clobbered = body.blocks[init_bb as usize].stmts[(tsi + 1)..init_si]
                    .iter()
                    .any(|st| {
                        let w = crate::mir::statement_effects(&st.kind).1;
                        let dead = match st.kind {
                            StmtKind::StorageDead(l) => Some(l),
                            _ => None,
                        };
                        items.iter().any(|it| {
                            it.local().is_some_and(|l| w == Some(l) || dead == Some(l))
                        })
                    });
                if init_item_clobbered {
                    continue;
                }
                (Some((*tmp, tbb, tsi)), elem.clone(), *elem_repr, items.clone())
            }
            _ => continue,
        };

        if body.locals.iter().any(|l| l.region == Some(arr_l)) {
            continue;
        }

        // Classify all reachable references to `arr_l` into pushes vs non-push uses.
        let mut pushes: Vec<PushKind> = Vec::new();
        let mut other_uses: Vec<(BlockId, usize)> = Vec::new();
        let mut abort = false;

        'scan_blocks: for &bb in &rpo {
            let blk = &body.blocks[bb as usize];
            let mut si = 0usize;
            while si < blk.stmts.len() {
                if bb == init_bb && si == init_si {
                    si += 1;
                    continue;
                }
                let st = &blk.stmts[si];
                if !stmt_mentions_local(st, arr_l) {
                    si += 1;
                    continue;
                }
                match &st.kind {
                    StmtKind::Eval(RValue::Call {
                        func: Callee::Runtime("ts_array_push_unknown"),
                        args,
                    }) if args.len() == 2
                        && matches!(
                            &args[0],
                            Operand::Copy(Place::Local(a)) | Operand::Move(Place::Local(a))
                                if *a == arr_l
                        )
                        && !operand_mentions(&args[1], arr_l)
                        && operand_matches_array_elem(body, &args[1], &elem, elem_repr, true) =>
                    {
                        pushes.push(PushKind::StmtUnknown { bb, si, val: args[1].clone() });
                        si += 1;
                        continue;
                    }
                    StmtKind::Assign(
                        Place::Local(slot),
                        RValue::Call { func: Callee::Runtime("ts_array_push_slot"), args },
                    ) if args.len() == 1
                        && matches!(
                            &args[0],
                            Operand::Copy(Place::Local(a)) | Operand::Move(Place::Local(a))
                                if *a == arr_l
                        )
                        && *slot != arr_l
                        && def_count[*slot as usize] == 1
                        && !body.params.contains(slot)
                        && !body.locals[*slot as usize].cell
                        && si + 1 < blk.stmts.len() =>
                    {
                        if let StmtKind::Assign(Place::Cell(c), RValue::Use(val)) =
                            &blk.stmts[si + 1].kind
                            && c == slot
                            && !operand_mentions(val, arr_l)
                            && !operand_mentions(val, *slot)
                            && operand_matches_array_elem(body, val, &elem, elem_repr, false)
                        {
                            // Verify `slot` is NEVER referenced anywhere else in the reachable CFG.
                            let slot_only_here = rpo.iter().all(|&rb| {
                                let rblk = &body.blocks[rb as usize];
                                !term_mentions_local(&rblk.term, *slot)
                                    && rblk.stmts.iter().enumerate().all(|(rsi, rst)| {
                                        (rb == bb && (rsi == si || rsi == si + 1))
                                            || !stmt_mentions_local(rst, *slot)
                                    })
                            });
                            if slot_only_here {
                                pushes.push(PushKind::SlotPush {
                                    bb,
                                    si,
                                    slot: *slot,
                                    val: val.clone(),
                                });
                                si += 2;
                                continue;
                            }
                        }
                        other_uses.push((bb, si));
                        si += 1;
                        continue;
                    }
                    _ => {
                        other_uses.push((bb, si));
                        si += 1;
                    }
                }
            }
            if term_mentions_local(&blk.term, arr_l) {
                match &blk.term {
                    Term::Call {
                        func: Callee::Runtime("ts_array_push_unknown"),
                        args,
                        dest: None,
                        ret,
                        ..
                    } if args.len() == 2
                        && matches!(
                            &args[0],
                            Operand::Copy(Place::Local(a)) | Operand::Move(Place::Local(a))
                                if *a == arr_l
                        )
                        && !operand_mentions(&args[1], arr_l)
                        && operand_matches_array_elem(body, &args[1], &elem, elem_repr, true) =>
                    {
                        pushes.push(PushKind::TermUnknown {
                            bb,
                            val: args[1].clone(),
                            ret: *ret,
                            span: blk.span,
                        });
                    }
                    _ => {
                        other_uses.push((bb, blk.stmts.len()));
                    }
                }
            }
            if pushes.len() + init_items.len() > MAX_FOLD_ITEMS {
                abort = true;
                break 'scan_blocks;
            }
        }
        if abort || pushes.is_empty() || pushes.len() + init_items.len() > MAX_FOLD_ITEMS {
            continue;
        }
        if pushes.iter().any(|p| in_loop.contains(&p.bb())) {
            continue;
        }
        // Only the matched `SlotPush` temporaries (or dead unreferenced locals
        // left over from pruned branches) may carry `borrows == Some(arr_l)`.
        let slot_set: HashSet<LocalId> = pushes.iter().filter_map(PushKind::slot_local).collect();
        if body.locals.iter().enumerate().any(|(li, d)| {
            d.borrows == Some(arr_l)
                && !slot_set.contains(&(li as LocalId))
                && (def_count[li] > 0 || use_count[li] > 0)
        }) {
            continue;
        }

        pushes.sort_by_key(|p| (rpo_pos[p.bb() as usize].unwrap_or(usize::MAX), p.start_pos(body)));

        // Every push must form a strictly ordered chain from `init`, and the last
        // push must dominate every non-push use of `arr_l`.
        let last_push = pushes.last().expect("non-empty pushes");
        let last_end = (last_push.bb(), last_push.end_pos(body));
        if !other_uses.iter().all(|&u| site_dominates(last_end, u)) {
            continue;
        }

        let push_positions: Vec<(BlockId, usize, usize)> = pushes
            .iter()
            .map(|p| (p.bb(), p.start_pos(body), p.end_pos(body)))
            .collect();
        let other_use_set: HashSet<(BlockId, usize)> = other_uses.iter().copied().collect();

        // Walk each segment `prev -> next`, verifying no skipped push, no early
        // non-push use of `arr_l`, and no normal return, while collecting all
        // locals modified or StorageDead'd in that segment.
        let mut seg_written: Vec<HashSet<LocalId>> = Vec::with_capacity(pushes.len());
        let mut chain_ok = true;
        for i in 0..pushes.len() {
            let prev = if i == 0 {
                (init_bb, init_si)
            } else {
                (push_positions[i - 1].0, push_positions[i - 1].2)
            };
            let next = (push_positions[i].0, push_positions[i].1);
            if !site_dominates(prev, next) {
                chain_ok = false;
                break;
            }
            let mut written: HashSet<LocalId> = HashSet::default();
            let note_stmt = |bb: BlockId, si: usize, written: &mut HashSet<LocalId>| -> bool {
                if (bb == init_bb && si == init_si)
                    || tmp_def.is_some_and(|(_, tb, ts)| bb == tb && si == ts)
                    || other_use_set.contains(&(bb, si))
                    || push_positions
                        .iter()
                        .enumerate()
                        .any(|(j, &(pb, ps, pe))| j != i && pb == bb && si >= ps && si <= pe)
                {
                    return false;
                }
                let st = &body.blocks[bb as usize].stmts[si];
                if let Some(w) = crate::mir::statement_effects(&st.kind).1 {
                    written.insert(w);
                }
                if let StmtKind::StorageDead(l) = st.kind {
                    written.insert(l);
                }
                true
            };

            if prev.0 == next.0 {
                for si in (prev.1 + 1)..next.1 {
                    if !note_stmt(prev.0, si, &mut written) {
                        chain_ok = false;
                        break;
                    }
                }
                if !chain_ok {
                    break;
                }
            } else {
                let prev_blk = &body.blocks[prev.0 as usize];
                let prev_len = prev_blk.stmts.len();
                if prev.1 < prev_len {
                    for si in (prev.1 + 1)..prev_len {
                        if !note_stmt(prev.0, si, &mut written) {
                            chain_ok = false;
                            break;
                        }
                    }
                    if !chain_ok {
                        break;
                    }
                    if other_use_set.contains(&(prev.0, prev_len))
                        || matches!(prev_blk.term, Term::Return(_))
                        || push_positions
                            .iter()
                            .enumerate()
                            .any(|(j, &(pb, ps, _))| j != i && pb == prev.0 && ps == prev_len)
                    {
                        chain_ok = false;
                        break;
                    }
                    if let Some(w) = crate::mir::terminator_writes(&prev_blk.term) {
                        written.insert(w);
                    }
                }
                let mut visited: HashSet<BlockId> = HashSet::default();
                let mut stack: Vec<BlockId> = prev_blk.term.successors();
                while let Some(b) = stack.pop() {
                    if !visited.insert(b) {
                        continue;
                    }
                    let blk = &body.blocks[b as usize];
                    if b == next.0 {
                        for si in 0..next.1 {
                            if !note_stmt(b, si, &mut written) {
                                chain_ok = false;
                                break;
                            }
                        }
                        if !chain_ok {
                            break;
                        }
                        continue;
                    }
                    let blen = blk.stmts.len();
                    for si in 0..blen {
                        if !note_stmt(b, si, &mut written) {
                            chain_ok = false;
                            break;
                        }
                    }
                    if !chain_ok {
                        break;
                    }
                    if other_use_set.contains(&(b, blen))
                        || matches!(blk.term, Term::Return(_))
                        || push_positions
                            .iter()
                            .enumerate()
                            .any(|(j, &(pb, ps, _))| j != i && pb == b && ps == blen)
                    {
                        chain_ok = false;
                        break;
                    }
                    if let Some(w) = crate::mir::terminator_writes(&blk.term) {
                        written.insert(w);
                    }
                    for s in blk.term.successors() {
                        if !visited.contains(&s) {
                            stack.push(s);
                        }
                    }
                }
                if !chain_ok {
                    break;
                }
            }
            seg_written.push(written);
        }
        if !chain_ok {
            continue;
        }

        // Verify initial items and pushed values stay live and unmodified until `last_push`.
        let tmp_local = tmp_def.map(|(t, ..)| t);
        let init_vals_ok = init_items.iter().all(|it| match it.local() {
            Some(vl) => {
                vl != arr_l
                    && tmp_local != Some(vl)
                    && !seg_written.iter().any(|w| w.contains(&vl))
            }
            None => true,
        });
        if !init_vals_ok {
            continue;
        }
        let push_vals_ok = pushes.iter().enumerate().all(|(i, p)| match p.val().local() {
            Some(vl) => {
                vl != arr_l
                    && tmp_local != Some(vl)
                    && !slot_set.contains(&vl)
                    && !seg_written[(i + 1)..].iter().any(|w| w.contains(&vl))
            }
            None => true,
        });
        if !push_vals_ok {
            continue;
        }

        // Build the combined `RValue::Array` and apply all edits cleanly.
        let mut all_items: Vec<Operand> = init_items.iter().map(push_operand_as_copy).collect();
        for p in &pushes {
            all_items.push(push_operand_as_copy(p.val()));
        }
        let new_rv = RValue::Array { elem, elem_repr, items: all_items, on_stack: false };

        for &slot in &slot_set {
            body.locals[slot as usize].boxed = false;
            body.locals[slot as usize].borrowed = false;
            body.locals[slot as usize].borrows = None;
        }

        let mut deletions: HashMap<BlockId, Vec<usize>> = HashMap::default();
        deletions.entry(init_bb).or_default().push(init_si);
        if let Some((_, tbb, tsi)) = tmp_def {
            deletions.entry(tbb).or_default().push(tsi);
        }

        let last_idx = pushes.len() - 1;
        for (i, p) in pushes.iter().enumerate() {
            let is_last = i == last_idx;
            match p {
                PushKind::TermUnknown { bb, ret, span, .. } => {
                    if is_last {
                        body.blocks[*bb as usize].stmts.push(Stmt::new(
                            StmtKind::Assign(Place::Local(arr_l), new_rv.clone()),
                            *span,
                        ));
                    }
                    body.blocks[*bb as usize].term = Term::Goto(*ret);
                }
                PushKind::StmtUnknown { bb, si, .. } => {
                    if is_last {
                        body.blocks[*bb as usize].stmts[*si].kind =
                            StmtKind::Assign(Place::Local(arr_l), new_rv.clone());
                    } else {
                        deletions.entry(*bb).or_default().push(*si);
                    }
                }
                PushKind::SlotPush { bb, si, .. } => {
                    if is_last {
                        body.blocks[*bb as usize].stmts[*si].kind =
                            StmtKind::Assign(Place::Local(arr_l), new_rv.clone());
                        deletions.entry(*bb).or_default().push(*si + 1);
                    } else {
                        let d = deletions.entry(*bb).or_default();
                        d.push(*si);
                        d.push(*si + 1);
                    }
                }
            }
        }

        for (bb, mut idxs) in deletions {
            idxs.sort_unstable();
            idxs.dedup();
            for si in idxs.into_iter().rev() {
                body.blocks[bb as usize].stmts.remove(si);
            }
        }

        crate::mir::clear_unreachable(body);
        return true;
    }
    false
}

/// Folds `arr = []; ts_array_push_unknown(arr, v0); ...` and
/// `arr = []; *ts_array_push_slot(arr) = v0; ...` chains into a single
/// `arr = RValue::Array { items: [v0, ...] }` when the pushes are strictly
/// ordered from initialization to all reads of `arr`.
pub(crate) fn fold_const_array_pushes(body: &mut Body) -> bool {
    if body.blocks.is_empty() || body.is_async || body.is_generator || body.coroutine.is_some() {
        return false;
    }
    let has_push = body.blocks.iter().any(|blk| {
        matches!(
            &blk.term,
            Term::Call { func: Callee::Runtime("ts_array_push_unknown"), .. }
        ) || blk.stmts.iter().any(|st| {
            matches!(
                &st.kind,
                StmtKind::Eval(RValue::Call {
                    func: Callee::Runtime("ts_array_push_unknown"),
                    ..
                }) | StmtKind::Assign(
                    Place::Local(_),
                    RValue::Call { func: Callee::Runtime("ts_array_push_slot"), .. }
                )
            )
        })
    });
    if !has_push {
        return false;
    }
    let mut changed = false;
    for _ in 0..16 {
        if !fold_const_array_pushes_step(body) {
            break;
        }
        changed = true;
    }
    changed
}

/// Fold the lazy `arguments` initialisation diamond (`arr = null; if arr == null { arr = ts_array_own_rest(rest) }`)
/// before constant-array forwarding and loop unrolling so `arr` becomes a single-def
/// alias of `rest` (e.g., `Pipeable.pipe` calling `pipeArguments(this, arguments)`).
fn simplify_lazy_arguments_init(body: &mut Body) -> bool {
    if body.blocks.is_empty() || body.is_async || body.is_generator || body.coroutine.is_some() {
        return false;
    }
    let preds = body.predecessors();
    let mut use_count = vec![0u32; body.locals.len()];
    for blk in &body.blocks {
        for st in &blk.stmts {
            for r in crate::mir::statement_effects(&st.kind).0 {
                use_count[r as usize] = use_count[r as usize].saturating_add(1);
            }
        }
        for r in crate::mir::terminator_reads(&blk.term) {
            use_count[r as usize] = use_count[r as usize].saturating_add(1);
        }
    }
    let mut changed = false;
    for bi in 0..body.blocks.len() {
        let bb = bi as BlockId;
        let Term::If { cond, then: build_b, else_: done_b } = &body.blocks[bi].term else {
            continue;
        };
        let (build_b, done_b) = (*build_b, *done_b);
        if build_b == bb || build_b == done_b {
            continue;
        }
        let (Operand::Copy(Place::Local(cond_l)) | Operand::Move(Place::Local(cond_l))) = cond else {
            continue;
        };
        let cond_l = *cond_l;
        if use_count[cond_l as usize] != 1 {
            continue;
        }
        if preds.get(&build_b).is_none_or(|ps| ps.as_slice() != [bb]) {
            continue;
        }
        if !matches!(body.blocks[build_b as usize].term, Term::Goto(t) if t == done_b) {
            continue;
        }
        let stmts = &body.blocks[bi].stmts;
        let Some((cond_si, arr)) = stmts.iter().enumerate().rev().find_map(|(si, st)| {
            if let StmtKind::Assign(Place::Local(dst), RValue::Binary(BinOp::Eq, a, b)) = &st.kind
                && *dst == cond_l
            {
                match (a, b) {
                    (
                        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)),
                        Operand::Const(Const::Null),
                    )
                    | (
                        Operand::Const(Const::Null),
                        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)),
                    ) => Some((si, *l)),
                    _ => None,
                }
            } else {
                None
            }
        }) else {
            continue;
        };
        let ad = &body.locals[arr as usize];
        if ad.boxed || ad.cell || body.params.contains(&arr) {
            continue;
        }
        // `arr` must not be written after `cond_si` in `bb`.
        if stmts[(cond_si + 1)..]
            .iter()
            .any(|st| crate::mir::statement_effects(&st.kind).1 == Some(arr))
        {
            continue;
        }
        // Find the last write to `arr` before `cond_si`; it must assign `Const::Null`
        // (either directly or via a single-block temp assigned `Const::Null`).
        let Some(null_si) = stmts[..cond_si]
            .iter()
            .enumerate()
            .rev()
            .find_map(|(si, st)| (crate::mir::statement_effects(&st.kind).1 == Some(arr)).then_some(si))
        else {
            continue;
        };
        let assigns_null = match &stmts[null_si].kind {
            StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Const(Const::Null))) if *l == arr => {
                true
            }
            StmtKind::Assign(
                Place::Local(l),
                RValue::Use(Operand::Copy(Place::Local(tmp)) | Operand::Move(Place::Local(tmp))),
            ) if *l == arr => stmts[..null_si]
                .iter()
                .rev()
                .find(|st| crate::mir::statement_effects(&st.kind).1 == Some(*tmp))
                .is_some_and(|st| {
                    matches!(
                        &st.kind,
                        StmtKind::Assign(Place::Local(t), RValue::Use(Operand::Const(Const::Null)))
                            if t == tmp
                    )
                }),
            _ => false,
        };
        if !assigns_null {
            continue;
        }
        // `arr` must not be read between `null_si` and `cond_si`.
        if stmts[(null_si + 1)..cond_si]
            .iter()
            .any(|st| crate::mir::statement_effects(&st.kind).0.contains(&arr))
        {
            continue;
        }
        // `build_b` must overwrite `arr` with `ts_array_own_rest(rest)` without reading `arr`.
        let build_stmts = &body.blocks[build_b as usize].stmts;
        let build_reads_arr = build_stmts
            .iter()
            .any(|st| crate::mir::statement_effects(&st.kind).0.contains(&arr));
        if build_reads_arr {
            continue;
        }
        let build_writes_own_rest = build_stmts.iter().any(|st| {
            matches!(
                &st.kind,
                StmtKind::Assign(
                    Place::Local(dst),
                    RValue::Call { func: Callee::Runtime("ts_array_own_rest"), args },
                ) if *dst == arr && args.len() == 1
            )
        });
        if !build_writes_own_rest {
            continue;
        }
        body.blocks[bi].stmts.remove(cond_si);
        body.blocks[bi].stmts.remove(null_si);
        body.blocks[bi].term = Term::Goto(build_b);
        changed = true;
    }
    if changed {
        crate::mir::clear_unreachable(body);
    }
    changed
}

fn resolve_const_array_at(
    body: &Body,
    defs: &LocalDefs,
    unmutated_cache: &mut HashMap<LocalId, bool>,
    bb: BlockId,
    si: usize,
    dst: LocalId,
    arr_op: &Operand,
    idx_op: &Operand,
    require_unknown_elem: bool,
) -> Option<RValue> {
    let idx_resolved = defs.resolve_copy(body, idx_op.clone());
    let Operand::Const(Const::Int(j)) = idx_resolved else { return None };
    if j < 0 {
        return None;
    }
    let arr_resolved = defs.resolve_copy(body, arr_op.clone());
    let (Operand::Copy(Place::Local(arr_l)) | Operand::Move(Place::Local(arr_l))) = arr_resolved
    else {
        return None;
    };
    if defs.def_count[arr_l as usize] != 1 {
        return None;
    }
    let (abb, asi) = defs.def_stmt[arr_l as usize]?;
    let StmtKind::Assign(Place::Local(_), RValue::Array { elem, items, .. }) =
        &body.blocks[abb as usize].stmts[asi].kind
    else {
        return None;
    };
    if require_unknown_elem && !matches!(elem, Ty::Unknown | Ty::Any) {
        return None;
    }
    let item = items.get(j as usize)?;
    let unmut = *unmutated_cache
        .entry(arr_l)
        .or_insert_with(|| array_never_mutated_anywhere(body, arr_l, abb, asi));
    if !unmut && !array_never_mutated_before(body, defs, arr_l, abb, asi, bb, si) {
        return None;
    }
    match item {
        Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) => {
            if defs.unmodified_between(body, *src, abb, asi, bb, si)
                && forward_local_compatible(body, *src, dst)
            {
                Some(RValue::Use(Operand::Copy(Place::Local(*src))))
            } else {
                None
            }
        }
        Operand::Const(_) if forward_const_compatible(body, item, dst) => {
            Some(RValue::Use(item.clone()))
        }
        _ => None,
    }
}

fn forward_closure_envs_and_const_arrays(body: &mut Body) -> bool {
    if body.blocks.is_empty() || body.is_async || body.is_generator || body.coroutine.is_some() {
        return false;
    }
    let mut written_env_slots: HashSet<(u32, u32)> = HashSet::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(
                Place::Field { owner: FieldOwner::Env(es), index, .. },
                _,
            ) = &st.kind
            {
                written_env_slots.insert((*es, *index));
            }
        }
        if let Term::Call {
            dest: Some(Place::Field { owner: FieldOwner::Env(es), index, .. }),
            ..
        }
        | Term::Await {
            dest: Some(Place::Field { owner: FieldOwner::Env(es), index, .. }),
            ..
        } = &blk.term
        {
            written_env_slots.insert((*es, *index));
        }
    }

    let defs = LocalDefs::compute(body);
    let mut unmutated_cache: HashMap<LocalId, bool> = HashMap::default();
    let mut rewrites: Vec<(BlockId, usize, LocalId, RValue, bool)> = Vec::new();
    let mut term_rewrites: Vec<(BlockId, LocalId, RValue, BlockId)> = Vec::new();

    for (bi, blk) in body.blocks.iter().enumerate() {
        let bb = bi as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(dst), rv) = &st.kind else { continue };
            let dd = &body.locals[*dst as usize];
            if dd.boxed || dd.cell {
                continue;
            }
            match rv {
                // Closure env-load forwarding
                RValue::Load(Place::Field { base: env_l, index: k, owner: FieldOwner::Env(es) }) => {
                    if written_env_slots.contains(&(*es, *k)) {
                        continue;
                    }
                    let env_resolved = defs.resolve_copy(body, Operand::Copy(Place::Local(*env_l)));
                    let (Operand::Copy(Place::Local(el)) | Operand::Move(Place::Local(el))) =
                        env_resolved
                    else {
                        continue;
                    };
                    if defs.def_count[el as usize] != 1 {
                        continue;
                    }
                    let Some((ebb, esi)) = defs.def_stmt[el as usize] else { continue };
                    let StmtKind::Assign(
                        Place::Local(_),
                        RValue::Load(Place::Field { base: clo_l, index: 1, owner: FieldOwner::Closure }),
                    ) = &body.blocks[ebb as usize].stmts[esi].kind
                    else {
                        continue;
                    };
                    let clo_resolved = defs.resolve_copy(body, Operand::Copy(Place::Local(*clo_l)));
                    let (Operand::Copy(Place::Local(cl)) | Operand::Move(Place::Local(cl))) =
                        clo_resolved
                    else {
                        continue;
                    };
                    if defs.def_count[cl as usize] != 1 {
                        continue;
                    }
                    let Some((cbb, csi)) = defs.def_stmt[cl as usize] else { continue };
                    let StmtKind::Assign(
                        Place::Local(_),
                        RValue::Closure {
                            env,
                            kind: ClosureKind::Fresh | ClosureKind::Adapter,
                            ..
                        },
                    ) = &body.blocks[cbb as usize].stmts[csi].kind
                    else {
                        continue;
                    };
                    let Some(captured) = env.get(*k as usize) else { continue };
                    match captured {
                        Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) => {
                            if defs.unmodified_between(body, *src, cbb, csi, bb, si)
                                && forward_local_compatible(body, *src, *dst)
                            {
                                rewrites.push((
                                    bb,
                                    si,
                                    *dst,
                                    RValue::Use(Operand::Copy(Place::Local(*src))),
                                    true,
                                ));
                            }
                        }
                        Operand::Const(_) if forward_const_compatible(body, captured, *dst) => {
                            rewrites.push((bb, si, *dst, RValue::Use(captured.clone()), true));
                        }
                        _ => {}
                    }
                }
                // Constant-index `RValue::Array` forwarding
                RValue::Load(Place::Index { base: arr_base, index }) => {
                    if let Some(new_rv) = resolve_const_array_at(
                        body,
                        &defs,
                        &mut unmutated_cache,
                        bb,
                        si,
                        *dst,
                        &Operand::Copy(Place::Local(*arr_base)),
                        index,
                        false,
                    ) {
                        rewrites.push((bb, si, *dst, new_rv, true));
                    }
                }
                // Constant-index `ts_array_unknown_at` forwarding on unmutated unknown/any arrays
                RValue::Call { func: Callee::Runtime("ts_array_unknown_at"), args }
                    if args.len() == 2 =>
                {
                    if let Some(new_rv) = resolve_const_array_at(
                        body,
                        &defs,
                        &mut unmutated_cache,
                        bb,
                        si,
                        *dst,
                        &args[0],
                        &args[1],
                        true,
                    ) {
                        rewrites.push((bb, si, *dst, new_rv, true));
                    }
                }
                // Constant-length `RValue::Len` folding for unmutated array literals
                RValue::Len(arr_op) if dd.ty.is_num() && dd.repr == Repr::Int => {
                    let arr_resolved = defs.resolve_copy(body, arr_op.clone());
                    let (Operand::Copy(Place::Local(arr_l)) | Operand::Move(Place::Local(arr_l))) =
                        arr_resolved
                    else {
                        continue;
                    };
                    if defs.def_count[arr_l as usize] != 1 {
                        continue;
                    }
                    let Some((abb, asi)) = defs.def_stmt[arr_l as usize] else { continue };
                    let StmtKind::Assign(Place::Local(_), RValue::Array { items, .. }) =
                        &body.blocks[abb as usize].stmts[asi].kind
                    else {
                        continue;
                    };
                    let unmut = *unmutated_cache
                        .entry(arr_l)
                        .or_insert_with(|| array_never_mutated_anywhere(body, arr_l, abb, asi));
                    if unmut {
                        rewrites.push((
                            bb,
                            si,
                            *dst,
                            RValue::Use(Operand::Const(Const::Int(items.len() as i64))),
                            false,
                        ));
                    }
                }
                _ => {}
            }
        }
        if let Term::Call {
            func: Callee::Runtime("ts_array_unknown_at"),
            args,
            dest: Some(Place::Local(dst)),
            ret,
            ..
        } = &blk.term
            && args.len() == 2
        {
            let dd = &body.locals[*dst as usize];
            if !dd.boxed
                && !dd.cell
                && let Some(new_rv) = resolve_const_array_at(
                    body,
                    &defs,
                    &mut unmutated_cache,
                    bb,
                    blk.stmts.len(),
                    *dst,
                    &args[0],
                    &args[1],
                    true,
                )
            {
                term_rewrites.push((bb, *dst, new_rv, *ret));
            }
        }
    }

    if rewrites.is_empty() && term_rewrites.is_empty() {
        return false;
    }
    for (bb, si, dst, new_rv, clear_borrows) in rewrites {
        if let StmtKind::Assign(_, rv) = &mut body.blocks[bb as usize].stmts[si].kind {
            *rv = new_rv;
        }
        if clear_borrows {
            body.locals[dst as usize].borrowed = false;
            body.locals[dst as usize].borrows = None;
        }
    }
    let rewrote_term = !term_rewrites.is_empty();
    for (bb, dst, new_rv, ret) in term_rewrites {
        let span = body.blocks[bb as usize].span;
        body.blocks[bb as usize]
            .stmts
            .push(Stmt::new(StmtKind::Assign(Place::Local(dst), new_rv), span));
        body.blocks[bb as usize].term = Term::Goto(ret);
        body.locals[dst as usize].borrowed = false;
        body.locals[dst as usize].borrows = None;
    }
    if rewrote_term {
        crate::mir::clear_unreachable(body);
    }
    true
}

fn remap_local_id(l: &mut LocalId, map: &HashMap<LocalId, LocalId>) {
    if let Some(&to) = map.get(l) {
        *l = to;
    }
}

fn remap_place_locals(p: &mut Place, map: &HashMap<LocalId, LocalId>) {
    match p {
        Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => remap_local_id(l, map),
        Place::Index { base, index } => {
            remap_local_id(base, map);
            remap_operand_locals(index, map);
        }
        Place::Global(_) => {}
    }
}

fn remap_operand_locals(o: &mut Operand, map: &HashMap<LocalId, LocalId>) {
    if let Operand::Copy(p) | Operand::Move(p) = o {
        remap_place_locals(p, map);
    }
}

fn remap_callee_locals(func: &mut Callee, map: &HashMap<LocalId, LocalId>) {
    match func {
        Callee::Static(_) | Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..) => {}
        Callee::Virtual { recv, .. }
        | Callee::Closure(recv)
        | Callee::Bound { witness: recv, .. }
        | Callee::Lambda { closure: recv, .. }
        | Callee::Foreign { ptr: recv, .. } => remap_operand_locals(recv, map),
    }
}

fn remap_rvalue_locals(rv: &mut RValue, map: &HashMap<LocalId, LocalId>) {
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
        | RValue::SumRetag { value: o, .. } => remap_operand_locals(o, map),
        RValue::Binary(_, a, b) => {
            remap_operand_locals(a, map);
            remap_operand_locals(b, map);
        }
        RValue::Integer { args, .. }
        | RValue::New { args, .. }
        | RValue::Array { items: args, .. }
        | RValue::Closure { env: args, .. }
        | RValue::ConcatN(args)
        | RValue::AppendN(args) => {
            for a in args {
                remap_operand_locals(a, map);
            }
        }
        RValue::Object { fields, spread, .. } => {
            for f in fields {
                remap_operand_locals(f, map);
            }
            for (w, _) in spread {
                remap_operand_locals(w, map);
            }
        }
        RValue::Tuple { items, length, .. } => {
            remap_operand_locals(length, map);
            for item in items {
                remap_operand_locals(item, map);
            }
        }
        RValue::Load(p) => remap_place_locals(p, map),
        RValue::Call { func, args } => {
            remap_callee_locals(func, map);
            for a in args {
                remap_operand_locals(a, map);
            }
        }
        RValue::NapiFrom(inner) => {
            remap_operand_locals(&mut inner.0, map);
            remap_operand_locals(&mut inner.3, map);
        }
        RValue::NapiInto(inner) => remap_operand_locals(&mut inner.0, map),
        RValue::NapiCall(inner) => {
            remap_operand_locals(&mut inner.0, map);
            remap_operand_locals(&mut inner.1, map);
            for a in &mut inner.2 {
                remap_operand_locals(a, map);
            }
            remap_operand_locals(&mut inner.3, map);
        }
        RValue::NapiNew(inner) => {
            remap_operand_locals(&mut inner.0, map);
            for a in &mut inner.1 {
                remap_operand_locals(a, map);
            }
            remap_operand_locals(&mut inner.2, map);
        }
        RValue::NativeNew { .. } | RValue::FfiPool(_) | RValue::NapiExports(_) => {}
    }
}

fn remap_block_locals(blk: &mut Block, map: &HashMap<LocalId, LocalId>) {
    if map.is_empty() {
        return;
    }
    for st in &mut blk.stmts {
        match &mut st.kind {
            StmtKind::Assign(p, rv) => {
                remap_place_locals(p, map);
                remap_rvalue_locals(rv, map);
            }
            StmtKind::Eval(rv) => remap_rvalue_locals(rv, map),
            StmtKind::Dup(o) | StmtKind::Drop(o) => remap_operand_locals(o, map),
            StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => remap_local_id(l, map),
        }
    }
    match &mut blk.term {
        Term::Goto(_) | Term::Return(None) | Term::Park | Term::Resume | Term::Unreachable => {}
        Term::If { cond, .. } => remap_operand_locals(cond, map),
        Term::Switch { scrutinee, .. } => remap_operand_locals(scrutinee, map),
        Term::Call { func, args, dest, .. } => {
            remap_callee_locals(func, map);
            for a in args {
                remap_operand_locals(a, map);
            }
            if let Some(d) = dest {
                remap_place_locals(d, map);
            }
        }
        Term::Await { promise, dest, .. } => {
            remap_operand_locals(promise, map);
            if let Some(d) = dest {
                remap_place_locals(d, map);
            }
        }
        Term::Return(Some(o)) | Term::Yield { value: o, .. } | Term::Throw { value: o, .. } => {
            remap_operand_locals(o, map);
        }
    }
}

fn is_dag_subset(body: &Body, nodes: &HashSet<BlockId>) -> bool {
    let mut color: HashMap<BlockId, u8> = HashMap::default();
    for &start in nodes {
        if color.get(&start).copied().unwrap_or(0) != 0 {
            continue;
        }
        let mut stack: Vec<(BlockId, usize, Vec<BlockId>)> = Vec::new();
        color.insert(start, 1);
        let succs: Vec<BlockId> = body.blocks[start as usize]
            .term
            .successors()
            .into_iter()
            .filter(|s| nodes.contains(s))
            .collect();
        stack.push((start, 0, succs));
        while let Some((u, idx, succs)) = stack.last_mut() {
            if *idx < succs.len() {
                let v = succs[*idx];
                *idx += 1;
                match color.get(&v).copied().unwrap_or(0) {
                    1 => return false,
                    0 => {
                        color.insert(v, 1);
                        let vs: Vec<BlockId> = body.blocks[v as usize]
                            .term
                            .successors()
                            .into_iter()
                            .filter(|s| nodes.contains(s))
                            .collect();
                        stack.push((v, 0, vs));
                    }
                    _ => {}
                }
            } else {
                let done = *u;
                color.insert(done, 2);
                stack.pop();
            }
        }
    }
    true
}

fn topo_order_subset(body: &Body, start: BlockId, nodes: &HashSet<BlockId>) -> Vec<BlockId> {
    let mut visited = HashSet::default();
    let mut post = Vec::new();
    let mut stack: Vec<(BlockId, usize, Vec<BlockId>)> = Vec::new();
    visited.insert(start);
    let s0: Vec<BlockId> = body.blocks[start as usize]
        .term
        .successors()
        .into_iter()
        .filter(|s| nodes.contains(s))
        .collect();
    stack.push((start, 0, s0));
    while let Some((u, idx, succs)) = stack.last_mut() {
        if *idx < succs.len() {
            let v = succs[*idx];
            *idx += 1;
            if visited.insert(v) {
                let vs: Vec<BlockId> = body.blocks[v as usize]
                    .term
                    .successors()
                    .into_iter()
                    .filter(|s| nodes.contains(s))
                    .collect();
                stack.push((v, 0, vs));
            }
        } else {
            post.push(*u);
            stack.pop();
        }
    }
    post.reverse();
    post
}

fn unroll_const_array_loops_step(body: &mut Body) -> bool {
    let defs = LocalDefs::compute(body);
    let cycles = crate::mir::cycles(body);

    for members in cycles {
        if members.len() > 16 || members.contains(&ENTRY) {
            continue;
        }
        let member_set: HashSet<BlockId> = members.iter().copied().collect();
        let mut header: Option<BlockId> = None;
        let mut ext_preds: Vec<BlockId> = Vec::new();
        let mut multi_entry = false;
        let mut total_stmts = 0usize;
        let mut bad_block = false;

        for &b in &members {
            let blk = &body.blocks[b as usize];
            if blk.catches
                || matches!(blk.term, Term::Await { .. } | Term::Yield { .. } | Term::Park)
            {
                bad_block = true;
                break;
            }
            if let Term::Call { unwind: Some(pad), .. } | Term::Throw { unwind: Some(pad), .. } =
                &blk.term
                && member_set.contains(pad)
            {
                bad_block = true;
                break;
            }
            total_stmts += blk.stmts.len();
            if total_stmts > 32 {
                bad_block = true;
                break;
            }
            if let Some(ps) = defs.preds.get(&b) {
                for &p in ps {
                    if !member_set.contains(&p) {
                        if let Some(h) = header
                            && h != b
                        {
                            multi_entry = true;
                            break;
                        }
                        header = Some(b);
                        ext_preds.push(p);
                    }
                }
            }
            if multi_entry {
                break;
            }
        }
        if bad_block || multi_entry || ext_preds.len() != 1 {
            continue;
        }
        let Some(header) = header else { continue };
        let preheader = ext_preds[0];
        if !matches!(body.blocks[preheader as usize].term, Term::Goto(t) if t == header) {
            continue;
        }

        // Single back-edge to header, and body_blocks must be a DAG (no nested loops).
        let back_edges: Vec<BlockId> = members
            .iter()
            .copied()
            .filter(|&u| body.blocks[u as usize].term.successors().contains(&header))
            .collect();
        if back_edges.len() != 1 {
            continue;
        }
        let latch = back_edges[0];
        if latch == header || !matches!(body.blocks[latch as usize].term, Term::Goto(t) if t == header) {
            continue;
        }
        let body_set: HashSet<BlockId> =
            members.iter().copied().filter(|&b| b != header).collect();
        if !is_dag_subset(body, &body_set) {
            continue;
        }

        // Match header: `cond = Lt(idx, bound); if cond { goto body_start } else { goto exit_bb }`.
        let head_blk = &body.blocks[header as usize];
        let Term::If { cond, then: body_start, else_: exit_bb } = &head_blk.term else {
            continue;
        };
        let (body_start, exit_bb) = (*body_start, *exit_bb);
        if !body_set.contains(&body_start) || member_set.contains(&exit_bb) {
            continue;
        }
        let (Operand::Copy(Place::Local(cond_l)) | Operand::Move(Place::Local(cond_l))) = cond
        else {
            continue;
        };
        let cond_l = *cond_l;

        // Verify all statements in `header` are pure and their written locals are not read outside `header`.
        let mut head_defs: HashMap<LocalId, &RValue> = HashMap::default();
        let mut head_pure = true;
        for st in &head_blk.stmts {
            match &st.kind {
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                StmtKind::Assign(Place::Local(l), rv)
                    if matches!(
                        rv,
                        RValue::Use(_)
                            | RValue::Load(Place::Local(_))
                            | RValue::Len(_)
                            | RValue::Cast { .. }
                            | RValue::Binary(BinOp::Lt, _, _)
                    ) =>
                {
                    head_defs.insert(*l, rv);
                }
                _ => {
                    head_pure = false;
                    break;
                }
            }
        }
        if !head_pure {
            continue;
        }
        let head_written_escapes = body.blocks.iter().enumerate().any(|(bi, blk)| {
            if bi as BlockId == header {
                return false;
            }
            blk.stmts.iter().any(|st| {
                crate::mir::statement_effects(&st.kind)
                    .0
                    .iter()
                    .any(|r| head_defs.contains_key(r))
            }) || crate::mir::terminator_reads(&blk.term)
                .iter()
                .any(|r| head_defs.contains_key(r))
        });
        if head_written_escapes {
            continue;
        }
        let Some(RValue::Binary(BinOp::Lt, lhs, rhs)) = head_defs.get(&cond_l).copied() else {
            continue;
        };
        let (Operand::Copy(Place::Local(idx_l)) | Operand::Move(Place::Local(idx_l))) = lhs else {
            continue;
        };
        let idx_l = *idx_l;
        if head_defs.contains_key(&idx_l) {
            continue;
        }
        let idx_decl = &body.locals[idx_l as usize];
        if !idx_decl.ty.is_num() || idx_decl.boxed || idx_decl.cell {
            continue;
        }
        let idx_repr = idx_decl.repr;
        let is_zero = |c: &Const| match (idx_repr, c) {
            (Repr::Int, Const::Int(0)) => true,
            (Repr::F64, Const::F64(b)) => f64::from_bits(*b) == 0.0,
            _ => false,
        };
        let is_one = |o: &Operand| match (idx_repr, o) {
            (Repr::Int, Operand::Const(Const::Int(1))) => true,
            (Repr::F64, Operand::Const(Const::F64(b))) => f64::from_bits(*b) == 1.0,
            _ => false,
        };
        let make_idx_const = |n: usize| -> Const {
            if idx_repr == Repr::Int {
                Const::Int(n as i64)
            } else {
                Const::F64((n as f64).to_bits())
            }
        };

        // Preheader must initialize `idx_l = 0` as its last write to `idx_l`.
        if crate::mir::terminator_writes(&body.blocks[preheader as usize].term) == Some(idx_l) {
            continue;
        }
        let pre_init_ok = body.blocks[preheader as usize]
            .stmts
            .iter()
            .rev()
            .find(|st| crate::mir::statement_effects(&st.kind).1 == Some(idx_l))
            .is_some_and(|st| {
                matches!(
                    &st.kind,
                    StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Const(c)))
                        if *l == idx_l && is_zero(c)
                )
            });
        if !pre_init_ok {
            continue;
        }

        // Verify `idx_l` is written ONCE in `body_set`: in `latch` as `idx = idx + 1`.
        let mut idx_writes = 0usize;
        let mut inc_stmt_idx: Option<usize> = None;
        let mut idx_term_written = false;
        for &b in &body_set {
            let blk = &body.blocks[b as usize];
            if crate::mir::terminator_writes(&blk.term) == Some(idx_l) {
                idx_term_written = true;
                break;
            }
            for (si, st) in blk.stmts.iter().enumerate() {
                if crate::mir::statement_effects(&st.kind).1 == Some(idx_l) {
                    idx_writes += 1;
                    if b == latch {
                        inc_stmt_idx = Some(si);
                    }
                }
            }
        }
        if idx_term_written || idx_writes != 1 {
            continue;
        }
        let Some(inc_si) = inc_stmt_idx else { continue };
        let latch_blk = &body.blocks[latch as usize];
        let is_idx_inc_bin = |rv: &RValue| -> bool {
            matches!(
                rv,
                RValue::Binary(BinOp::Add, a, b)
                    if (matches!(a, Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) if *l == idx_l)
                        && is_one(b))
                        || (matches!(b, Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) if *l == idx_l)
                            && is_one(a))
            )
        };
        let inc_ok = match &latch_blk.stmts[inc_si].kind {
            StmtKind::Assign(Place::Local(l), rv) if *l == idx_l && is_idx_inc_bin(rv) => true,
            StmtKind::Assign(
                Place::Local(l),
                RValue::Use(Operand::Copy(Place::Local(tmp)) | Operand::Move(Place::Local(tmp))),
            ) if *l == idx_l => {
                latch_blk.stmts[..inc_si]
                    .iter()
                    .rev()
                    .find(|st| crate::mir::statement_effects(&st.kind).1 == Some(*tmp))
                    .is_some_and(|st| {
                        matches!(&st.kind, StmtKind::Assign(Place::Local(t), rv) if t == tmp && is_idx_inc_bin(rv))
                    })
            }
            _ => false,
        };
        if !inc_ok {
            continue;
        }

        // Collect `idx_l` copies / `F64ToInt` aliases within `body_set` before `latch` increment.
        let mut idx_aliases: HashSet<LocalId> = HashSet::default();
        idx_aliases.insert(idx_l);
        for _ in 0..4 {
            let mut grew = false;
            for &b in &body_set {
                for st in &body.blocks[b as usize].stmts {
                    if let StmtKind::Assign(Place::Local(dst), rv) = &st.kind
                        && defs.def_count[*dst as usize] == 1
                        && !idx_aliases.contains(dst)
                    {
                        let matches_idx = match rv {
                            RValue::Use(Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)))
                            | RValue::Load(Place::Local(s))
                            | RValue::Cast {
                                op: CastOp::F64ToInt,
                                val: Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)),
                            } => idx_aliases.contains(s),
                            _ => false,
                        };
                        if matches_idx {
                            idx_aliases.insert(*dst);
                            grew = true;
                        }
                    }
                }
            }
            if !grew {
                break;
            }
        }

        // Resolve `arr_l` (from `Len(arr)` in header or from matching `Index(arr, idx)` when bound is a const).
        let mut bound_arr: Option<LocalId> = None;
        let mut bound_const_len: Option<usize> = None;
        {
            let mut cur = rhs.clone();
            for _ in 0..8 {
                match cur {
                    Operand::Const(Const::Int(n)) if n >= 0 => {
                        bound_const_len = Some(n as usize);
                        break;
                    }
                    Operand::Const(Const::F64(bits)) => {
                        let v = f64::from_bits(bits);
                        if v.is_finite() && v.fract() == 0.0 && (0.0..=16.0).contains(&v) {
                            bound_const_len = Some(v as usize);
                        }
                        break;
                    }
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                        if let Some(rv) = head_defs.get(&l).copied() {
                            match rv {
                                RValue::Len(op) => {
                                    let r = defs.resolve_copy(body, op.clone());
                                    if let Operand::Copy(Place::Local(a)) | Operand::Move(Place::Local(a)) = r {
                                        bound_arr = Some(a);
                                    }
                                    break;
                                }
                                RValue::Use(inner) | RValue::Cast { op: CastOp::IntToF64, val: inner } => {
                                    cur = inner.clone();
                                    continue;
                                }
                                RValue::Load(Place::Local(s)) => {
                                    cur = Operand::Copy(Place::Local(*s));
                                    continue;
                                }
                                _ => break,
                            }
                        } else if defs.def_count[l as usize] == 1
                            && let Some((db, di)) = defs.def_stmt[l as usize]
                        {
                            match &body.blocks[db as usize].stmts[di].kind {
                                StmtKind::Assign(Place::Local(_), RValue::Len(op)) => {
                                    let r = defs.resolve_copy(body, op.clone());
                                    if let Operand::Copy(Place::Local(a)) | Operand::Move(Place::Local(a)) = r {
                                        bound_arr = Some(a);
                                    }
                                    break;
                                }
                                StmtKind::Assign(Place::Local(_), RValue::Use(inner))
                                | StmtKind::Assign(
                                    Place::Local(_),
                                    RValue::Cast { op: CastOp::IntToF64, val: inner },
                                ) => {
                                    cur = inner.clone();
                                    continue;
                                }
                                StmtKind::Assign(Place::Local(_), RValue::Load(Place::Local(s))) => {
                                    cur = Operand::Copy(Place::Local(*s));
                                    continue;
                                }
                                _ => break,
                            }
                        } else {
                            break;
                        }
                    }
                    _ => break,
                }
            }
        }

        if bound_arr.is_none()
            && let Some(k) = bound_const_len
            && k <= 16
        {
            'find_arr: for &b in &body_set {
                for st in &body.blocks[b as usize].stmts {
                    if let StmtKind::Assign(
                        Place::Local(_),
                        RValue::Load(Place::Index { base, index }),
                    ) = &st.kind
                        && matches!(
                            index.as_ref(),
                            Operand::Copy(Place::Local(il)) | Operand::Move(Place::Local(il))
                                if idx_aliases.contains(il)
                        )
                    {
                        let r = defs.resolve_copy(body, Operand::Copy(Place::Local(*base)));
                        if let Operand::Copy(Place::Local(a)) | Operand::Move(Place::Local(a)) = r
                            && defs.def_count[a as usize] == 1
                            && let Some((abb, asi)) = defs.def_stmt[a as usize]
                            && !member_set.contains(&abb)
                            && let StmtKind::Assign(Place::Local(_), RValue::Array { items, .. }) =
                                &body.blocks[abb as usize].stmts[asi].kind
                            && items.len() == k
                        {
                            bound_arr = Some(a);
                            break 'find_arr;
                        }
                    }
                }
            }
        }

        let Some(arr_l) = bound_arr else { continue };
        if defs.def_count[arr_l as usize] != 1 {
            continue;
        }
        let Some((arr_bb, arr_si)) = defs.def_stmt[arr_l as usize] else { continue };
        if member_set.contains(&arr_bb) {
            continue;
        }
        let StmtKind::Assign(Place::Local(_), RValue::Array { items, .. }) =
            &body.blocks[arr_bb as usize].stmts[arr_si].kind
        else {
            continue;
        };
        let items = items.clone();
        let k = items.len();
        if k > 16 || k * total_stmts > 256 {
            continue;
        }
        if !array_never_mutated_anywhere(body, arr_l, arr_bb, arr_si) {
            continue;
        }

        // Verify all `items[j]` locals are unmodified before and inside the loop.
        let mut loop_written: HashSet<LocalId> = HashSet::default();
        for &b in &member_set {
            let blk = &body.blocks[b as usize];
            for st in &blk.stmts {
                if let Some(w) = crate::mir::statement_effects(&st.kind).1 {
                    loop_written.insert(w);
                }
            }
            if let Some(w) = crate::mir::terminator_writes(&blk.term) {
                loop_written.insert(w);
            }
        }
        let pre_end = body.blocks[preheader as usize].stmts.len();
        let items_safe = items.iter().all(|item| match item {
            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)) => {
                let sd = &body.locals[*src as usize];
                !sd.boxed
                    && !sd.cell
                    && !loop_written.contains(src)
                    && defs.unmodified_between(body, *src, arr_bb, arr_si, preheader, pre_end)
            }
            Operand::Const(_) => true,
            _ => false,
        });
        if !items_safe {
            continue;
        }

        let arr_aliases = collect_array_aliases(body, arr_l);

        // Unroll!
        if k == 0 {
            body.blocks[preheader as usize].term = Term::Goto(exit_bb);
            crate::mir::clear_unreachable(body);
            return true;
        }

        // Determine loop-only locals that are always written before read on
        // every path inside `body_set` so each unrolled iteration gets fresh
        // SSA-like temporaries (enabling per-iteration devirtualisation).
        let mut referenced_outside: HashSet<LocalId> = body.params.iter().copied().collect();
        referenced_outside.insert(idx_l);
        for (li, d) in body.locals.iter().enumerate() {
            if d.boxed || d.cell || d.borrows.is_some() || d.region.is_some() || d.group.is_some() {
                referenced_outside.insert(li as LocalId);
            }
            if let Some(b) = d.borrows {
                referenced_outside.insert(b);
            }
            if let Some(r) = d.region {
                referenced_outside.insert(r);
            }
        }
        for (bi, blk) in body.blocks.iter().enumerate() {
            if body_set.contains(&(bi as BlockId)) {
                continue;
            }
            for st in &blk.stmts {
                let (rs, w) = crate::mir::statement_effects(&st.kind);
                referenced_outside.extend(rs);
                if let Some(w) = w {
                    referenced_outside.insert(w);
                }
                if let StmtKind::StorageLive(l) | StmtKind::StorageDead(l) = st.kind {
                    referenced_outside.insert(l);
                }
            }
            referenced_outside.extend(crate::mir::terminator_reads(&blk.term));
            if let Some(w) = crate::mir::terminator_writes(&blk.term) {
                referenced_outside.insert(w);
            }
        }
        let mut clonable: HashSet<LocalId> = HashSet::default();
        for &b in &body_set {
            let blk = &body.blocks[b as usize];
            for st in &blk.stmts {
                if let Some(w) = crate::mir::statement_effects(&st.kind).1
                    && !referenced_outside.contains(&w)
                {
                    clonable.insert(w);
                }
            }
            if let Some(w) = crate::mir::terminator_writes(&blk.term)
                && !referenced_outside.contains(&w)
            {
                clonable.insert(w);
            }
        }
        let topo = topo_order_subset(body, body_start, &body_set);
        let mut uninit_out: HashMap<BlockId, HashSet<LocalId>> = HashMap::default();
        for &b in &topo {
            let mut cur: HashSet<LocalId> = if b == body_start {
                clonable.clone()
            } else {
                let mut u = HashSet::default();
                if let Some(ps) = defs.preds.get(&b) {
                    for &p in ps {
                        if let Some(po) = uninit_out.get(&p) {
                            u.extend(po.iter().copied());
                        }
                    }
                }
                u
            };
            let blk = &body.blocks[b as usize];
            for st in &blk.stmts {
                let (rs, w) = crate::mir::statement_effects(&st.kind);
                for r in rs {
                    if cur.contains(&r) {
                        clonable.remove(&r);
                    }
                }
                if let Some(w) = w {
                    cur.remove(&w);
                }
            }
            for r in crate::mir::terminator_reads(&blk.term) {
                if cur.contains(&r) {
                    clonable.remove(&r);
                }
            }
            if let Some(w) = crate::mir::terminator_writes(&blk.term) {
                cur.remove(&w);
            }
            uninit_out.insert(b, cur);
        }
        let mut clonable_sorted: Vec<LocalId> = clonable.into_iter().collect();
        clonable_sorted.sort_unstable();

        let body_blocks_orig: Vec<BlockId> = {
            let mut v = vec![body_start];
            let mut rest: Vec<BlockId> =
                body_set.iter().copied().filter(|&b| b != body_start).collect();
            rest.sort_unstable();
            v.extend(rest);
            v
        };
        let span_head = body.blocks[header as usize].span;
        let mut iter_local_maps: Vec<HashMap<LocalId, LocalId>> = Vec::with_capacity(k);
        let mut iter_block_maps: Vec<HashMap<BlockId, BlockId>> = Vec::with_capacity(k);
        let mut iter_starts: Vec<BlockId> = Vec::with_capacity(k);

        for _ in 0..k {
            let mut lmap = HashMap::default();
            for &old_l in &clonable_sorted {
                let decl = body.locals[old_l as usize].clone();
                let new_l = body.locals.len() as LocalId;
                body.locals.push(decl);
                lmap.insert(old_l, new_l);
            }
            let mut bmap = HashMap::default();
            for &orig_b in &body_blocks_orig {
                let nb = body.new_block();
                bmap.insert(orig_b, nb);
            }
            iter_starts.push(bmap[&body_start]);
            iter_local_maps.push(lmap);
            iter_block_maps.push(bmap);
        }

        let orig_blocks_snapshot: Vec<(BlockId, Block)> = body_blocks_orig
            .iter()
            .map(|&b| (b, body.blocks[b as usize].clone()))
            .collect();

        for j in 0..k {
            let lmap = &iter_local_maps[j];
            let bmap = &iter_block_maps[j];
            let iter_idx_aliases: HashSet<LocalId> = idx_aliases
                .iter()
                .map(|l| lmap.get(l).copied().unwrap_or(*l))
                .collect();
            for (orig_b, orig_blk) in &orig_blocks_snapshot {
                let mut cloned = orig_blk.clone();
                if *orig_b == latch {
                    cloned.stmts.remove(inc_si);
                }
                remap_block_locals(&mut cloned, lmap);
                for st in &mut cloned.stmts {
                    let StmtKind::Assign(Place::Local(dst), rv) = &mut st.kind else { continue };
                    let dst = *dst;
                    let index_hit = matches!(
                        rv,
                        RValue::Load(Place::Index { base, index })
                            if arr_aliases.contains(base)
                                && matches!(
                                    index.as_ref(),
                                    Operand::Copy(Place::Local(il)) | Operand::Move(Place::Local(il))
                                        if iter_idx_aliases.contains(il)
                                )
                    );
                    if index_hit {
                        let item = &items[j];
                        let replacement = match item {
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))
                                if forward_local_compatible(body, *src, dst) =>
                            {
                                Some(RValue::Use(Operand::Copy(Place::Local(*src))))
                            }
                            Operand::Const(_) if forward_const_compatible(body, item, dst) => {
                                Some(RValue::Use(item.clone()))
                            }
                            _ => None,
                        };
                        if let Some(new_rv) = replacement {
                            *rv = new_rv;
                            body.locals[dst as usize].borrowed = false;
                            body.locals[dst as usize].borrows = None;
                        } else if let RValue::Load(Place::Index { index, .. }) = rv {
                            **index = Operand::Const(Const::Int(j as i64));
                        }
                    } else if matches!(
                        &*rv,
                        RValue::Len(Operand::Copy(Place::Local(a)) | Operand::Move(Place::Local(a)))
                            if arr_aliases.contains(a)
                    ) && body.locals[dst as usize].ty.is_num()
                        && body.locals[dst as usize].repr == Repr::Int
                    {
                        *rv = RValue::Use(Operand::Const(Const::Int(k as i64)));
                    }
                }
                if *orig_b == body_start {
                    cloned.stmts.insert(
                        0,
                        Stmt::new(
                            StmtKind::Assign(
                                Place::Local(idx_l),
                                RValue::Use(Operand::Const(make_idx_const(j))),
                            ),
                            span_head,
                        ),
                    );
                }
                if *orig_b == latch {
                    let next_bb = if j + 1 < k {
                        iter_starts[j + 1]
                    } else {
                        cloned.stmts.push(Stmt::new(
                            StmtKind::Assign(
                                Place::Local(idx_l),
                                RValue::Use(Operand::Const(make_idx_const(k))),
                            ),
                            span_head,
                        ));
                        exit_bb
                    };
                    cloned.term = Term::Goto(next_bb);
                } else {
                    for (&from, &to) in bmap {
                        crate::mir::redirect(&mut cloned.term, from, to);
                    }
                }
                body.blocks[bmap[orig_b] as usize] = cloned;
            }
        }

        body.blocks[preheader as usize].term = Term::Goto(iter_starts[0]);
        crate::mir::clear_unreachable(body);
        return true;
    }
    false
}

fn unroll_const_array_loops(body: &mut Body) -> bool {
    if body.blocks.is_empty() || body.is_async || body.is_generator || body.coroutine.is_some() {
        return false;
    }
    let mut changed = false;
    for _ in 0..8 {
        if !unroll_const_array_loops_step(body) {
            break;
        }
        changed = true;
    }
    changed
}

fn unbox_dynamic_arg(
    body: &Body,
    analysis: &Analysis,
    defs: &LocalDefs,
    arg_op: &Operand,
    call_at: (BlockId, usize),
    chain: &[BlockId],
    pty: &Ty,
) -> Option<Operand> {
    let (call_bb, call_si) = call_at;
    let local_matches_f64_param = |l: LocalId| -> bool {
        let decl = &body.locals[l as usize];
        if decl.boxed || decl.cell {
            return false;
        }
        let ty_matches = decl.ty == *pty
            || (matches!(decl.ty, Ty::Unknown | Ty::Any) && matches!(pty, Ty::Unknown | Ty::Any))
            || (decl.ty.is_num() && pty.is_num());
        let class_sub = matches!((&decl.ty, pty), (Ty::Class(sub), Ty::Class(base))
            if sub == base || Infer::derives_from(analysis, sub, base));
        let non_boxed_opt = matches!(pty, Ty::Opt(inner, _)
            if !crate::ty::opt_boxed(inner) && (decl.ty == **inner
                || matches!((&decl.ty, inner.as_ref()), (Ty::Class(sub), Ty::Class(base))
                    if sub == base || Infer::derives_from(analysis, sub, base))));
        let fn_compat = matches!((&decl.ty, pty), (Ty::Fn(a), Ty::Fn(b))
            if crate::ty::fn_abi_same(a, b, analysis.target));
        ty_matches || class_sub || non_boxed_opt || fn_compat
    };
    match arg_op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            if local_matches_f64_param(*l) {
                return Some(Operand::Copy(Place::Local(*l)));
            }
            if !matches!(body.locals[*l as usize].ty, Ty::Unknown | Ty::Any) {
                return None;
            }
            let resolved = defs.resolve_copy(body, arg_op.clone());
            let (Operand::Copy(Place::Local(rl)) | Operand::Move(Place::Local(rl))) = resolved
            else {
                return None;
            };
            if defs.def_count[rl as usize] != 1 {
                return None;
            }
            let (sbb, sidx) = defs.def_stmt[rl as usize]?;
            let StmtKind::Assign(Place::Local(_), RValue::SumNew { value, .. }) =
                &body.blocks[sbb as usize].stmts[sidx].kind
            else {
                return None;
            };
            match value {
                Operand::Copy(Place::Local(v)) | Operand::Move(Place::Local(v)) => {
                    if local_matches_f64_param(*v)
                        && (defs.unmodified_between(body, *v, sbb, sidx, call_bb, call_si)
                            || local_unmodified_after(body, &defs.def_count, *v, sbb, sidx, chain))
                    {
                        Some(Operand::Copy(Place::Local(*v)))
                    } else {
                        None
                    }
                }
                Operand::Const(_) => operand_matches_param(
                    body,
                    analysis,
                    &defs.def_count,
                    &defs.def_stmt,
                    value,
                    sbb,
                    sidx,
                    chain,
                    pty,
                    Repr::F64,
                ),
                _ => None,
            }
        }
        Operand::Const(c) => match (c, pty) {
            (Const::F64(_), ty) if ty.is_num() => Some(arg_op.clone()),
            (Const::Int(n), ty) if ty.is_num() => {
                Some(Operand::Const(Const::F64((*n as f64).to_bits())))
            }
            (Const::Bool(_), Ty::Bool) => Some(arg_op.clone()),
            (Const::Str(_), Ty::Str) => Some(arg_op.clone()),
            (Const::Null | Const::Undef, ty) if ty.is_opt() && !crate::ty::opt_boxed(ty.inner()) => {
                Some(arg_op.clone())
            }
            _ => None,
        },
        _ => None,
    }
}

#[derive(Clone)]
struct ConstGlobalFnArray {
    sig: std::sync::Arc<crate::ty::FnTy>,
    slot: SumSlot,
    unique_lambda: Option<String>,
    len: usize,
    may_be_undef: bool,
}

#[derive(Default)]
struct GlobalConstFnArrays {
    arrays: HashMap<String, ConstGlobalFnArray>,
    fallbacks: HashSet<String>,
}

fn place_mentions_global(p: &Place, target: &str) -> bool {
    match p {
        Place::Global(g) => g == target,
        Place::Index { index, .. } => operand_mentions_global(index, target),
        Place::Local(_) | Place::Field { .. } | Place::Cell(_) => false,
    }
}

fn operand_mentions_global(o: &Operand, target: &str) -> bool {
    o.place().is_some_and(|p| place_mentions_global(p, target))
}

fn callee_mentions_global(func: &Callee, target: &str) -> bool {
    match func {
        Callee::Static(_) | Callee::Runtime(_) | Callee::Native(_) | Callee::Intrinsic(..) => false,
        Callee::Virtual { recv, .. }
        | Callee::Closure(recv)
        | Callee::Bound { witness: recv, .. }
        | Callee::Lambda { closure: recv, .. }
        | Callee::Foreign { ptr: recv, .. } => operand_mentions_global(recv, target),
    }
}

fn stmt_mentions_global(st: &Stmt, target: &str) -> bool {
    match &st.kind {
        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => false,
        StmtKind::Dup(o) | StmtKind::Drop(o) => operand_mentions_global(o, target),
        StmtKind::Assign(p, rv) => {
            if place_mentions_global(p, target) {
                return true;
            }
            let mut hit = false;
            crate::mir::rvalue_reads(rv, &mut |o| {
                hit |= operand_mentions_global(o, target);
            });
            if let RValue::Load(lp) = rv {
                hit |= place_mentions_global(lp, target);
            }
            hit
        }
        StmtKind::Eval(rv) => {
            let mut hit = false;
            crate::mir::rvalue_reads(rv, &mut |o| {
                hit |= operand_mentions_global(o, target);
            });
            if let RValue::Load(lp) = rv {
                hit |= place_mentions_global(lp, target);
            }
            hit
        }
    }
}

fn term_mentions_global(term: &Term, target: &str) -> bool {
    match term {
        Term::Goto(_) | Term::Return(None) | Term::Park | Term::Resume | Term::Unreachable => false,
        Term::If { cond, .. } => operand_mentions_global(cond, target),
        Term::Switch { scrutinee, .. } => operand_mentions_global(scrutinee, target),
        Term::Return(Some(o)) | Term::Yield { value: o, .. } | Term::Throw { value: o, .. } => {
            operand_mentions_global(o, target)
        }
        Term::Await { promise, dest, .. } => {
            operand_mentions_global(promise, target)
                || dest.as_ref().is_some_and(|p| place_mentions_global(p, target))
        }
        Term::Call { func, args, dest, .. } => {
            callee_mentions_global(func, target)
                || args.iter().any(|a| operand_mentions_global(a, target))
                || dest.as_ref().is_some_and(|p| place_mentions_global(p, target))
        }
    }
}

fn lambda_matches_fn_sig(body: &Body, sig: &crate::ty::FnTy) -> bool {
    if body.env_shape.is_none()
        || body.is_async
        || body.is_generator
        || body.coroutine.is_some()
        || body.returns_bits
    {
        return false;
    }
    let has_argc = body.argc.is_some();
    if body.params.len() != 1 + sig.params.len() + usize::from(has_argc) {
        return false;
    }
    if has_argc && body.params.last().copied() != body.argc {
        return false;
    }
    if !inline_ty_compatible(&body.ret.0, body.ret.1, &sig.ret, Repr::F64) {
        return false;
    }
    for (idx, pty) in sig.params.iter().enumerate() {
        let p = body.params[1 + idx];
        let Some(pd) = body.locals.get(p as usize) else { return false };
        if pd.boxed || pd.cell || !inline_ty_compatible(&pd.ty, pd.repr, pty, Repr::F64) {
            return false;
        }
    }
    true
}

/// Resolves a single-def (ignoring optional entry `Const::Undef`) local in
/// `body` through copy chains to either its defining statement `(bb, si)` or
/// defining terminator `bb`.
struct SimpleDefIndex {
    stmt_def: Vec<Option<(BlockId, usize)>>,
    term_def: Vec<Option<BlockId>>,
}

impl SimpleDefIndex {
    fn compute(body: &Body) -> Self {
        let n = body.locals.len();
        let mut real_stmt_count = vec![0u32; n];
        let mut stmt_loc = vec![None; n];
        let mut term_count = vec![0u32; n];
        let mut term_loc = vec![None; n];
        let mut non_entry_undef = vec![false; n];
        for &p in &body.params {
            if (p as usize) < n {
                real_stmt_count[p as usize] = 2;
            }
        }
        for (bi, blk) in body.blocks.iter().enumerate() {
            let bb = bi as BlockId;
            for (si, st) in blk.stmts.iter().enumerate() {
                if let Some(w) = crate::mir::statement_effects(&st.kind).1 {
                    let wi = w as usize;
                    if wi >= n {
                        continue;
                    }
                    let is_undef = matches!(
                        &st.kind,
                        StmtKind::Assign(
                            Place::Local(_),
                            RValue::Use(Operand::Const(Const::Undef))
                        )
                    );
                    if is_undef && bb == ENTRY {
                        continue;
                    }
                    if is_undef {
                        non_entry_undef[wi] = true;
                    }
                    real_stmt_count[wi] = real_stmt_count[wi].saturating_add(1);
                    stmt_loc[wi] = if real_stmt_count[wi] == 1 { Some((bb, si)) } else { None };
                }
            }
            if let Some(w) = crate::mir::terminator_writes(&blk.term) {
                let wi = w as usize;
                if wi < n {
                    term_count[wi] = term_count[wi].saturating_add(1);
                    term_loc[wi] = if term_count[wi] == 1 { Some(bb) } else { None };
                }
            }
        }
        let mut stmt_def = vec![None; n];
        let mut term_def = vec![None; n];
        for i in 0..n {
            if non_entry_undef[i] {
                continue;
            }
            if real_stmt_count[i] == 1 && term_count[i] == 0 {
                stmt_def[i] = stmt_loc[i];
            } else if real_stmt_count[i] == 0 && term_count[i] == 1 {
                term_def[i] = term_loc[i];
            }
        }
        Self { stmt_def, term_def }
    }

    fn resolve_copy_local(&self, body: &Body, mut l: LocalId) -> LocalId {
        let mut steps = 0usize;
        while steps < 16 {
            steps += 1;
            let Some((bb, si)) = self.stmt_def.get(l as usize).copied().flatten() else { break };
            match &body.blocks[bb as usize].stmts[si].kind {
                StmtKind::Assign(
                    Place::Local(_),
                    RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))),
                )
                | StmtKind::Assign(Place::Local(_), RValue::Load(Place::Local(src)))
                    if *src != l
                        && !body.locals[l as usize].boxed
                        && !body.locals[l as usize].cell
                        && !body.locals[*src as usize].boxed
                        && !body.locals[*src as usize].cell =>
                {
                    l = *src;
                }
                _ => break,
            }
        }
        l
    }
}

fn unique_returned_lambda_rec(
    bodies: &[Body],
    by_name: &HashMap<&str, usize>,
    bid: usize,
    depth: usize,
    visiting: &mut HashSet<usize>,
) -> Option<String> {
    if depth > 4 || !visiting.insert(bid) {
        return None;
    }
    let body = &bodies[bid];
    if body.is_async || body.is_generator || body.coroutine.is_some() {
        visiting.remove(&bid);
        return None;
    }
    let defs = SimpleDefIndex::compute(body);
    let mut found: Option<String> = None;
    for blk in &body.blocks {
        let Term::Return(ret_op) = &blk.term else { continue };
        let Some(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = ret_op else {
            visiting.remove(&bid);
            return None;
        };
        let rl = defs.resolve_copy_local(body, *l);
        let cand = if let Some((dbb, dsi)) = defs.stmt_def.get(rl as usize).copied().flatten() {
            match &body.blocks[dbb as usize].stmts[dsi].kind {
                StmtKind::Assign(
                    Place::Local(_),
                    RValue::Closure {
                        func,
                        kind: ClosureKind::Static | ClosureKind::Fresh | ClosureKind::Adapter,
                        ..
                    },
                ) => Some(func.trim_start_matches('@').to_string()),
                StmtKind::Assign(
                    Place::Local(_),
                    RValue::Call { func: Callee::Static(c) | Callee::Lambda { func: c, .. }, .. },
                ) => {
                    let cb = *by_name.get(c.trim_start_matches('@'))?;
                    unique_returned_lambda_rec(bodies, by_name, cb, depth + 1, visiting)
                }
                _ => None,
            }
        } else if let Some(tbb) = defs.term_def.get(rl as usize).copied().flatten() {
            match &body.blocks[tbb as usize].term {
                Term::Call { func: Callee::Static(c) | Callee::Lambda { func: c, .. }, .. } => {
                    let cb = *by_name.get(c.trim_start_matches('@'))?;
                    unique_returned_lambda_rec(bodies, by_name, cb, depth + 1, visiting)
                }
                _ => None,
            }
        } else {
            None
        };
        let Some(cand) = cand else {
            visiting.remove(&bid);
            return None;
        };
        match &found {
            None => found = Some(cand),
            Some(prev) if *prev == cand => {}
            Some(_) => {
                visiting.remove(&bid);
                return None;
            }
        }
    }
    visiting.remove(&bid);
    found
}

fn resolve_local_to_unique_lambda(
    bodies: &[Body],
    by_name: &HashMap<&str, usize>,
    body: &Body,
    defs: &SimpleDefIndex,
    fl: LocalId,
    sig: &crate::ty::FnTy,
) -> Option<String> {
    let rl = defs.resolve_copy_local(body, fl);
    let raw = if let Some((dbb, dsi)) = defs.stmt_def.get(rl as usize).copied().flatten() {
        match &body.blocks[dbb as usize].stmts[dsi].kind {
            StmtKind::Assign(
                Place::Local(_),
                RValue::Closure {
                    func,
                    kind: ClosureKind::Static | ClosureKind::Fresh | ClosureKind::Adapter,
                    ..
                },
            ) => Some(func.trim_start_matches('@').to_string()),
            StmtKind::Assign(
                Place::Local(_),
                RValue::Call { func: Callee::Static(c) | Callee::Lambda { func: c, .. }, .. },
            ) => {
                let &cb = by_name.get(c.trim_start_matches('@'))?;
                let mut visiting = HashSet::default();
                unique_returned_lambda_rec(bodies, by_name, cb, 0, &mut visiting)
            }
            _ => None,
        }
    } else if let Some(tbb) = defs.term_def.get(rl as usize).copied().flatten() {
        match &body.blocks[tbb as usize].term {
            Term::Call { func: Callee::Static(c) | Callee::Lambda { func: c, .. }, .. } => {
                let &cb = by_name.get(c.trim_start_matches('@'))?;
                let mut visiting = HashSet::default();
                unique_returned_lambda_rec(bodies, by_name, cb, 0, &mut visiting)
            }
            _ => None,
        }
    } else {
        None
    }?;
    let &lam_idx = by_name.get(raw.as_str())?;
    lambda_matches_fn_sig(&bodies[lam_idx], sig).then_some(raw)
}

impl GlobalConstFnArrays {
    fn build(bodies: &[Body]) -> Self {
        let mut fallbacks: HashSet<String> = HashSet::default();
        let mut by_name: HashMap<&str, usize> = HashMap::default();
        let mut write_count: HashMap<&str, u32> = HashMap::default();

        for (bi, body) in bodies.iter().enumerate() {
            let bare = body.name.trim_start_matches('@');
            by_name.insert(bare, bi);
            if bare.starts_with("ts.dynamic.call.") && bare.ends_with(".fallback") {
                fallbacks.insert(bare.to_string());
            }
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

        struct Candidate {
            global: String,
            init_body: usize,
            init_loc: (BlockId, usize),
            arr_local: Option<LocalId>,
            arr_def_loc: Option<(BlockId, usize)>,
            info: ConstGlobalFnArray,
        }

        let mut candidates: Vec<Candidate> = Vec::new();
        for (bi, body) in bodies.iter().enumerate() {
            if body.is_teardown || !(body.is_entry || body.is_module_init || body.lazy_init) {
                continue;
            }
            let has_single_global_write = body.blocks.iter().any(|blk| {
                blk.stmts.iter().any(|st| {
                    matches!(
                        &st.kind,
                        StmtKind::Assign(Place::Global(g), _)
                            if write_count.get(g.as_str()).copied() == Some(1)
                    )
                })
            });
            if !has_single_global_write {
                continue;
            }
            let defs = SimpleDefIndex::compute(body);
            let in_loop = crate::mir::blocks_on_a_cycle(body);
            for (blk_idx, blk) in body.blocks.iter().enumerate() {
                let bb = blk_idx as BlockId;
                if in_loop.contains(&bb) {
                    continue;
                }
                for (si, st) in blk.stmts.iter().enumerate() {
                    let StmtKind::Assign(Place::Global(g), rv) = &st.kind else { continue };
                    if write_count.get(g.as_str()).copied() != Some(1) {
                        continue;
                    }
                    let (arr_local, arr_def_loc, elem_ty, items) = match rv {
                        RValue::Array { elem, items, .. } => (None, None, elem, items.as_slice()),
                        RValue::Use(
                            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)),
                        )
                        | RValue::Load(Place::Local(l)) => {
                            let al = defs.resolve_copy_local(body, *l);
                            let Some((abb, asi)) = defs.stmt_def.get(al as usize).copied().flatten()
                            else {
                                continue;
                            };
                            if in_loop.contains(&abb) {
                                continue;
                            }
                            let StmtKind::Assign(
                                Place::Local(_),
                                RValue::Array { elem, items, .. },
                            ) = &body.blocks[abb as usize].stmts[asi].kind
                            else {
                                continue;
                            };
                            (Some(al), Some((abb, asi)), elem, items.as_slice())
                        }
                        _ => continue,
                    };
                    if items.is_empty() || !matches!(elem_ty, Ty::Unknown | Ty::Any) {
                        continue;
                    }

                    let mut common_sig: Option<std::sync::Arc<crate::ty::FnTy>> = None;
                    let mut common_slot: Option<SumSlot> = None;
                    let mut common_lambda: Option<Option<String>> = None;
                    let mut may_be_undef = false;
                    let mut all_ok = true;
                    for item in items {
                        let (Operand::Copy(Place::Local(il)) | Operand::Move(Place::Local(il))) =
                            item
                        else {
                            all_ok = false;
                            break;
                        };
                        let el = defs.resolve_copy_local(body, *il);
                        let def_loc = if let Some(loc) = defs.stmt_def.get(el as usize).copied().flatten() {
                            Some(loc)
                        } else if !body.params.contains(&el) {
                            // `convert(fn -> any)` commonly wraps the `SumNew` in a null-check
                            // diamond whose absent arm writes `Const::Undef` and present arm
                            // writes `RValue::SumNew`. Accept that pattern with `may_be_undef = true`.
                            let mut found_loc: Option<(BlockId, usize)> = None;
                            let mut ok = true;
                            'scan: for (sbb_i, sblk) in body.blocks.iter().enumerate() {
                                if crate::mir::terminator_writes(&sblk.term) == Some(el) {
                                    ok = false;
                                    break;
                                }
                                for (ssi, sst) in sblk.stmts.iter().enumerate() {
                                    if crate::mir::statement_effects(&sst.kind).1 != Some(el) {
                                        continue;
                                    }
                                    match &sst.kind {
                                        StmtKind::Assign(
                                            Place::Local(_),
                                            RValue::Use(Operand::Const(Const::Undef)),
                                        ) => {
                                            if sbb_i as BlockId != ENTRY {
                                                may_be_undef = true;
                                            }
                                        }
                                        StmtKind::Assign(Place::Local(_), RValue::SumNew { .. }) => {
                                            if found_loc.is_some() {
                                                ok = false;
                                                break 'scan;
                                            }
                                            found_loc = Some((sbb_i as BlockId, ssi));
                                        }
                                        _ => {
                                            ok = false;
                                            break 'scan;
                                        }
                                    }
                                }
                            }
                            if ok { found_loc } else { None }
                        } else {
                            None
                        };
                        let Some((ebb, esi)) = def_loc else {
                            all_ok = false;
                            break;
                        };
                        let StmtKind::Assign(
                            Place::Local(_),
                            RValue::SumNew {
                                slot,
                                desc: Some(Ty::Fn(sig)),
                                value: Operand::Copy(Place::Local(fl))
                                    | Operand::Move(Place::Local(fl)),
                                ..
                            },
                        ) = &body.blocks[ebb as usize].stmts[esi].kind
                        else {
                            all_ok = false;
                            break;
                        };
                        if sig.rest
                            || sig.construct
                            || sig.this_param.is_some()
                            || !matches!(slot, SumSlot::Desc | SumSlot::Ptr)
                        {
                            all_ok = false;
                            break;
                        }
                        let fd = &body.locals[*fl as usize];
                        if fd.boxed || fd.cell || !matches!(&fd.ty, Ty::Fn(s) if *s == *sig) {
                            all_ok = false;
                            break;
                        }
                        match &common_sig {
                            None => {
                                common_sig = Some(std::sync::Arc::clone(sig));
                                common_slot = Some(*slot);
                            }
                            Some(prev) if *prev == *sig && common_slot == Some(*slot) => {}
                            Some(_) => {
                                all_ok = false;
                                break;
                            }
                        }
                        let lam =
                            resolve_local_to_unique_lambda(bodies, &by_name, body, &defs, *fl, sig);
                        common_lambda = match common_lambda {
                            None => Some(lam),
                            Some(Some(prev)) if lam.as_deref() == Some(prev.as_str()) => {
                                Some(Some(prev))
                            }
                            Some(_) => Some(None),
                        };
                    }
                    if !all_ok {
                        continue;
                    }
                    let (Some(sig), Some(slot)) = (common_sig, common_slot) else { continue };
                    candidates.push(Candidate {
                        global: g.clone(),
                        init_body: bi,
                        init_loc: (bb, si),
                        arr_local,
                        arr_def_loc,
                        info: ConstGlobalFnArray {
                            sig,
                            slot,
                            unique_lambda: common_lambda.flatten(),
                            len: items.len(),
                            may_be_undef,
                        },
                    });
                }
            }
        }

        let mut arrays: HashMap<String, ConstGlobalFnArray> = HashMap::default();
        'cand: for cand in candidates {
            for (bi, body) in bodies.iter().enumerate() {
                if body.is_teardown {
                    continue;
                }
                let mut tracked: HashSet<LocalId> = HashSet::default();
                if bi == cand.init_body
                    && let Some(al) = cand.arr_local
                {
                    tracked.insert(al);
                }
                for blk in &body.blocks {
                    for st in &blk.stmts {
                        match &st.kind {
                            StmtKind::Assign(
                                Place::Local(dst),
                                RValue::Load(Place::Global(g)),
                            )
                            | StmtKind::Assign(
                                Place::Local(dst),
                                RValue::Use(
                                    Operand::Copy(Place::Global(g))
                                        | Operand::Move(Place::Global(g)),
                                ),
                            ) if *g == cand.global => {
                                tracked.insert(*dst);
                            }
                            _ => {}
                        }
                    }
                }
                // Propagate local aliases of the array within `body`.
                loop {
                    let mut grew = false;
                    for blk in &body.blocks {
                        for st in &blk.stmts {
                            match &st.kind {
                                StmtKind::Assign(
                                    Place::Local(dst),
                                    RValue::Use(
                                        Operand::Copy(Place::Local(src))
                                            | Operand::Move(Place::Local(src)),
                                    ),
                                )
                                | StmtKind::Assign(Place::Local(dst), RValue::Load(Place::Local(src)))
                                    if tracked.contains(src) =>
                                {
                                    grew |= tracked.insert(*dst);
                                }
                                StmtKind::Assign(
                                    Place::Local(dst),
                                    RValue::Call {
                                        func: Callee::Runtime("ts_array_own_rest" | "ts_array_lend"),
                                        args,
                                    },
                                ) if args.len() == 1
                                    && matches!(
                                        &args[0],
                                        Operand::Copy(Place::Local(src))
                                            | Operand::Move(Place::Local(src))
                                            if tracked.contains(src)
                                    ) =>
                                {
                                    grew |= tracked.insert(*dst);
                                }
                                _ => {}
                            }
                        }
                    }
                    if !grew {
                        break;
                    }
                }
                if tracked.iter().any(|&l| {
                    body.params.contains(&l)
                        || body.locals.get(l as usize).is_none_or(|d| d.boxed || d.cell)
                }) {
                    continue 'cand;
                }
                for (blk_idx, blk) in body.blocks.iter().enumerate() {
                    let bb = blk_idx as BlockId;
                    for (si, st) in blk.stmts.iter().enumerate() {
                        if bi == cand.init_body && (bb, si) == cand.init_loc {
                            continue;
                        }
                        if bi == cand.init_body && cand.arr_def_loc == Some((bb, si)) {
                            continue;
                        }
                        let is_allowed_global_read = match &st.kind {
                            StmtKind::Assign(
                                Place::Local(dst),
                                RValue::Load(Place::Global(g)),
                            )
                            | StmtKind::Assign(
                                Place::Local(dst),
                                RValue::Use(
                                    Operand::Copy(Place::Global(g))
                                        | Operand::Move(Place::Global(g)),
                                ),
                            ) if *g == cand.global && tracked.contains(dst) => true,
                            StmtKind::Assign(
                                Place::Local(dst),
                                RValue::Len(
                                    Operand::Copy(Place::Global(g))
                                        | Operand::Move(Place::Global(g)),
                                ),
                            ) if *g == cand.global && !tracked.contains(dst) => true,
                            _ => false,
                        };
                        if is_allowed_global_read {
                            continue;
                        }
                        if stmt_mentions_global(st, &cand.global) {
                            continue 'cand;
                        }
                        if !tracked.is_empty() && !stmt_safe_for_tracked(st, &tracked) {
                            continue 'cand;
                        }
                    }
                    if term_mentions_global(&blk.term, &cand.global) {
                        continue 'cand;
                    }
                    if !tracked.is_empty() && !term_safe_for_tracked(&blk.term, &tracked) {
                        continue 'cand;
                    }
                }
            }
            arrays.insert(cand.global, cand.info);
        }

        Self { arrays, fallbacks }
    }
}

fn resolve_op_to_global(body: &Body, defs: &LocalDefs, op: &Operand) -> Option<String> {
    match defs.resolve_copy(body, op.clone()) {
        Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)) => Some(g),
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            if defs.def_count[l as usize] != 1 {
                return None;
            }
            let (bb, si) = defs.def_stmt[l as usize]?;
            match &body.blocks[bb as usize].stmts[si].kind {
                StmtKind::Assign(Place::Local(_), RValue::Load(Place::Global(g)))
                | StmtKind::Assign(
                    Place::Local(_),
                    RValue::Use(
                        Operand::Copy(Place::Global(g)) | Operand::Move(Place::Global(g)),
                    ),
                ) => Some(g.clone()),
                _ => None,
            }
        }
        _ => None,
    }
}

fn resolve_global_fn_array_from_base<'a>(
    body: &Body,
    defs: &LocalDefs,
    global_fn_arrays: &'a GlobalConstFnArrays,
    base: LocalId,
) -> Option<&'a ConstGlobalFnArray> {
    let op = Operand::Copy(Place::Local(base));
    let g = resolve_op_to_global(body, defs, &op)?;
    global_fn_arrays.arrays.get(&g)
}

fn resolve_global_fn_array_from_rv<'a>(
    body: &Body,
    defs: &LocalDefs,
    global_fn_arrays: &'a GlobalConstFnArrays,
    rv: &RValue,
) -> Option<(&'a ConstGlobalFnArray, bool)> {
    match rv {
        RValue::Load(Place::Index { base, .. }) => {
            resolve_global_fn_array_from_base(body, defs, global_fn_arrays, *base)
                .map(|info| (info, info.may_be_undef))
        }
        RValue::Call { func: Callee::Runtime("ts_array_unknown_at"), args } if args.len() == 2 => {
            let g = resolve_op_to_global(body, defs, &args[0])?;
            global_fn_arrays.arrays.get(&g).map(|info| (info, true))
        }
        RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
        | RValue::Load(Place::Local(src)) => {
            let resolved = defs.resolve_copy(body, Operand::Copy(Place::Local(*src)));
            let (Operand::Copy(Place::Local(rl)) | Operand::Move(Place::Local(rl))) = resolved
            else {
                return None;
            };
            if defs.def_count[rl as usize] != 1 {
                return None;
            }
            let (sbb, ssi) = defs.def_stmt[rl as usize]?;
            let StmtKind::Assign(Place::Local(_), inner_rv) =
                &body.blocks[sbb as usize].stmts[ssi].kind
            else {
                return None;
            };
            match inner_rv {
                RValue::Load(Place::Index { base, .. }) => {
                    resolve_global_fn_array_from_base(body, defs, global_fn_arrays, *base)
                        .map(|info| (info, info.may_be_undef))
                }
                RValue::Call { func: Callee::Runtime("ts_array_unknown_at"), args }
                    if args.len() == 2 =>
                {
                    let g = resolve_op_to_global(body, defs, &args[0])?;
                    global_fn_arrays.arrays.get(&g).map(|info| (info, true))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

fn resolve_global_fn_array_callee(
    body: &Body,
    defs: &LocalDefs,
    global_fn_arrays: &GlobalConstFnArrays,
    rl: LocalId,
) -> Option<(ConstGlobalFnArray, bool)> {
    if global_fn_arrays.arrays.is_empty() || body.params.contains(&rl) {
        return None;
    }
    let decl = body.locals.get(rl as usize)?;
    if decl.boxed || decl.cell {
        return None;
    }
    if defs.def_count[rl as usize] == 1
        && let Some((rbb, ridx)) = defs.def_stmt[rl as usize]
    {
        let StmtKind::Assign(Place::Local(_), rv) = &body.blocks[rbb as usize].stmts[ridx].kind
        else {
            return None;
        };
        return resolve_global_fn_array_from_rv(body, defs, global_fn_arrays, rv)
            .map(|(info, guard)| (info.clone(), guard));
    }
    if defs.total_writes[rl as usize] == 1
        && let Some(tbb) = defs.single_write_bb[rl as usize]
        && let Term::Call {
            func: Callee::Runtime("ts_array_unknown_at"),
            args,
            dest: Some(Place::Local(d)),
            ..
        } = &body.blocks[tbb as usize].term
        && *d == rl
        && args.len() == 2
    {
        let g = resolve_op_to_global(body, defs, &args[0])?;
        return global_fn_arrays.arrays.get(&g).map(|info| (info.clone(), true));
    }
    if defs.total_writes[rl as usize] < 2 {
        return None;
    }
    // Multi-def case (e.g. bounds-checked `any[]` indexing diamond: `have: out = arr[i]` / `missing: out = undef`).
    let mut merged: Option<ConstGlobalFnArray> = None;
    let mut needs_guard = false;
    for blk in &body.blocks {
        if crate::mir::terminator_writes(&blk.term) == Some(rl) {
            return None;
        }
        for st in &blk.stmts {
            if crate::mir::statement_effects(&st.kind).1 != Some(rl) {
                continue;
            }
            let StmtKind::Assign(Place::Local(_), rv) = &st.kind else {
                return None;
            };
            if matches!(rv, RValue::Use(Operand::Const(Const::Undef))) {
                needs_guard = true;
                continue;
            }
            let (info, g) = resolve_global_fn_array_from_rv(body, defs, global_fn_arrays, rv)?;
            needs_guard |= g;
            match &mut merged {
                None => merged = Some(info.clone()),
                Some(prev) if prev.sig == info.sig && prev.slot == info.slot => {
                    if prev.unique_lambda != info.unique_lambda {
                        prev.unique_lambda = None;
                    }
                }
                Some(_) => return None,
            }
        }
    }
    merged.map(|info| (info, needs_guard))
}

fn fold_const_global_array_lens(body: &mut Body, global_fn_arrays: &GlobalConstFnArrays) -> bool {
    if global_fn_arrays.arrays.is_empty()
        || body.blocks.is_empty()
        || body.is_async
        || body.is_generator
        || body.coroutine.is_some()
    {
        return false;
    }
    let has_len = body.blocks.iter().any(|blk| {
        blk.stmts.iter().any(|st| {
            matches!(&st.kind, StmtKind::Assign(Place::Local(_), RValue::Len(_)))
        })
    });
    if !has_len {
        return false;
    }
    let defs = LocalDefs::compute(body);
    let mut rewrites: Vec<(BlockId, usize, i64)> = Vec::new();
    for (bi, blk) in body.blocks.iter().enumerate() {
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(dst), RValue::Len(op)) = &st.kind else { continue };
            let dd = &body.locals[*dst as usize];
            if dd.boxed || dd.cell || !dd.ty.is_num() || dd.repr != Repr::Int {
                continue;
            }
            if let Some(g) = resolve_op_to_global(body, &defs, op)
                && let Some(info) = global_fn_arrays.arrays.get(&g)
            {
                rewrites.push((bi as BlockId, si, info.len as i64));
            }
        }
    }
    if rewrites.is_empty() {
        return false;
    }
    for (bb, si, len) in rewrites {
        if let StmtKind::Assign(_, rv) = &mut body.blocks[bb as usize].stmts[si].kind {
            *rv = RValue::Use(Operand::Const(Const::Int(len)));
        }
    }
    true
}

fn resolve_dynamic_calls_step(
    body: &mut Body,
    analysis: &Analysis,
    global_fn_arrays: &GlobalConstFnArrays,
) -> bool {
    let n = body.locals.len();
    let defs = LocalDefs::compute(body);
    let mut use_count = vec![0u32; n];
    for blk in &body.blocks {
        for st in &blk.stmts {
            for r in crate::mir::statement_effects(&st.kind).0 {
                use_count[r as usize] = use_count[r as usize].saturating_add(1);
            }
        }
        for r in crate::mir::terminator_reads(&blk.term) {
            use_count[r as usize] = use_count[r as usize].saturating_add(1);
        }
    }

    enum ResolvedCallee {
        DirectLocal {
            fl: LocalId,
            sig: std::sync::Arc<crate::ty::FnTy>,
        },
        GlobalArray {
            info: ConstGlobalFnArray,
            needs_undef_guard: bool,
        },
    }

    // Lift resolvable statement-form `ts.dynamic.call.*` calls (the normal form
    // outside `try/catch`) into `Term::Call` so the single resolution path below
    // handles both statement calls and `Term::Call` identically.
    for bi in 0..body.blocks.len() {
        let found = body.blocks[bi].stmts.iter().enumerate().find_map(|(si, st)| {
            let (dest, name, args) = match &st.kind {
                StmtKind::Assign(dest, RValue::Call { func: Callee::Static(name), args }) => {
                    (Some(dest.clone()), name.as_str(), args.as_slice())
                }
                StmtKind::Eval(RValue::Call { func: Callee::Static(name), args }) => {
                    (None, name.as_str(), args.as_slice())
                }
                _ => return None,
            };
            let bare = name.trim_start_matches('@');
            if !bare.starts_with("ts.dynamic.call.") || bare.ends_with(".fallback") || args.len() < 2 {
                return None;
            }
            let callee_resolved = defs.resolve_copy(body, args[0].clone());
            let (Operand::Copy(Place::Local(rl)) | Operand::Move(Place::Local(rl))) = callee_resolved
            else {
                return None;
            };
            let is_direct = defs.def_count[rl as usize] == 1
                && defs.def_stmt[rl as usize].is_some_and(|(rbb, ridx)| {
                    matches!(
                        &body.blocks[rbb as usize].stmts[ridx].kind,
                        StmtKind::Assign(
                            Place::Local(_),
                            RValue::SumNew { desc: Some(Ty::Fn(_)), .. }
                        )
                    )
                });
            let is_global_arr =
                resolve_global_fn_array_callee(body, &defs, global_fn_arrays, rl).is_some();
            if is_direct || is_global_arr {
                Some((si, dest, name.to_string(), args.to_vec(), st.span))
            } else {
                None
            }
        });
        if let Some((si, dest, name, args, st_span)) = found {
            let tail_bb = body.new_block();
            let tail_stmts = body.blocks[bi].stmts.split_off(si + 1);
            body.blocks[bi].stmts.pop();
            let old_term = std::mem::replace(
                &mut body.blocks[bi].term,
                Term::Call {
                    func: Callee::Static(name),
                    args,
                    dest,
                    ret: tail_bb,
                    unwind: None,
                },
            );
            body.blocks[tail_bb as usize].stmts = tail_stmts;
            body.blocks[tail_bb as usize].term = old_term;
            body.blocks[tail_bb as usize].span = st_span;
            return true;
        }
    }

    for bi in 0..body.blocks.len() {
        let bb = bi as BlockId;
        let Term::Call { func: Callee::Static(name), args, dest, ret, unwind } =
            &body.blocks[bi].term
        else {
            continue;
        };
        let bare = name.trim_start_matches('@');
        if !bare.starts_with("ts.dynamic.call.") || bare.ends_with(".fallback") || args.len() < 2 {
            continue;
        }
        let argc_op = args.last().expect("args.len() >= 2");
        let argc_ok = match argc_op {
            Operand::Const(Const::Int(_)) => true,
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => body
                .locals
                .get(*l as usize)
                .is_some_and(|d| d.ty.is_num() && d.repr == Repr::Int && !d.boxed && !d.cell),
            _ => false,
        };
        if !argc_ok {
            continue;
        }
        let callee_resolved = defs.resolve_copy(body, args[0].clone());
        let (Operand::Copy(Place::Local(rl)) | Operand::Move(Place::Local(rl))) = callee_resolved
        else {
            continue;
        };

        let call_si = body.blocks[bi].stmts.len();
        let chain = linear_chain_to(body, &defs.preds, bb);

        let direct_local = if defs.def_count[rl as usize] == 1
            && let Some((rbb, ridx)) = defs.def_stmt[rl as usize]
            && let StmtKind::Assign(
                Place::Local(_),
                RValue::SumNew {
                    desc: Some(Ty::Fn(sig)),
                    value: Operand::Copy(Place::Local(fl)) | Operand::Move(Place::Local(fl)),
                    ..
                },
            ) = &body.blocks[rbb as usize].stmts[ridx].kind
            && !sig.rest
            && !sig.construct
            && sig.this_param.is_none()
            && {
                let fd = &body.locals[*fl as usize];
                !fd.boxed && !fd.cell && matches!(&fd.ty, Ty::Fn(s) if *s == *sig)
            }
            && (defs.unmodified_between(body, *fl, rbb, ridx, bb, call_si)
                || local_unmodified_after(body, &defs.def_count, *fl, rbb, ridx, &chain))
        {
            Some(ResolvedCallee::DirectLocal { fl: *fl, sig: std::sync::Arc::clone(sig) })
        } else {
            None
        };

        let resolved = match direct_local {
            Some(r) => r,
            None => {
                let Some((info, needs_undef_guard)) =
                    resolve_global_fn_array_callee(body, &defs, global_fn_arrays, rl)
                else {
                    continue;
                };
                ResolvedCallee::GlobalArray { info, needs_undef_guard }
            }
        };

        let sig = match &resolved {
            ResolvedCallee::DirectLocal { sig, .. } => std::sync::Arc::clone(sig),
            ResolvedCallee::GlobalArray { info, .. } => std::sync::Arc::clone(&info.sig),
        };
        let needs_undef_guard = matches!(
            resolved,
            ResolvedCallee::GlobalArray { needs_undef_guard: true, .. }
        );

        let provided = args.len() - 2;
        if sig.params.len() > provided {
            continue;
        }
        let mut call_args = Vec::with_capacity(sig.params.len() + 1);
        let mut args_ok = true;
        for (idx, pty) in sig.params.iter().enumerate() {
            match unbox_dynamic_arg(body, analysis, &defs, &args[1 + idx], (bb, call_si), &chain, pty) {
                Some(op) => call_args.push(op),
                None => {
                    args_ok = false;
                    break;
                }
            }
        }
        if !args_ok {
            continue;
        }
        call_args.push(match argc_op {
            Operand::Move(Place::Local(l)) => Operand::Copy(Place::Local(*l)),
            other => other.clone(),
        });

        let ret_blk = *ret;
        let unwind_blk = *unwind;
        let orig_dest = dest.clone();
        let orig_name = name.clone();
        let orig_args: Vec<Operand> = args
            .iter()
            .map(|a| match a {
                Operand::Move(p) => Operand::Copy(p.clone()),
                other => other.clone(),
            })
            .collect();
        let callee_op = orig_args[0].clone();
        let span = body.blocks[bi].span;

        let mut dead_eval_idx: Option<usize> = None;
        let dest_unused = match &orig_dest {
            None => true,
            Some(Place::Local(d)) if use_count[*d as usize] == 0 => true,
            Some(Place::Local(d))
                if use_count[*d as usize] == 1
                    && defs.preds.get(&ret_blk).is_some_and(|ps| ps.as_slice() == [bb])
                    && body.locals[*d as usize].group.is_none() =>
            {
                dead_eval_idx = body.blocks[ret_blk as usize].stmts.iter().position(|st| {
                    matches!(
                        &st.kind,
                        StmtKind::Eval(RValue::Use(
                            Operand::Copy(Place::Local(u)) | Operand::Move(Place::Local(u))
                        )) if u == d
                    )
                });
                dead_eval_idx.is_some()
            }
            _ => false,
        };

        let (new_dest, box_stmt): (Option<Place>, Option<Stmt>) = if dest_unused {
            if matches!(sig.ret, Ty::Void | Ty::Never) {
                (None, None)
            } else {
                let tmp = body.new_temp(sig.ret.clone(), Repr::F64);
                (Some(Place::Local(tmp)), None)
            }
        } else if let Some(Place::Local(d)) = orig_dest {
            let dd = &body.locals[d as usize];
            if dd.boxed || dd.cell {
                continue;
            }
            if (sig.ret == dd.ty
                || (matches!(sig.ret, Ty::Unknown | Ty::Any) && matches!(dd.ty, Ty::Unknown | Ty::Any)))
                && (!dd.ty.is_num() || dd.repr == Repr::F64)
            {
                (Some(Place::Local(d)), None)
            } else if matches!(dd.ty, Ty::Unknown | Ty::Any)
                && (needs_undef_guard
                    || defs.preds.get(&ret_blk).is_some_and(|ps| ps.as_slice() == [bb]))
            {
                if matches!(sig.ret, Ty::Void | Ty::Never) {
                    (
                        None,
                        Some(Stmt::new(
                            StmtKind::Assign(
                                Place::Local(d),
                                RValue::Use(Operand::Const(Const::Undef)),
                            ),
                            span,
                        )),
                    )
                } else {
                    let next_tmp = body.locals.len() as LocalId;
                    let Some(box_rv) = box_to_unknown_rv(analysis, &sig.ret, Repr::F64, next_tmp)
                    else {
                        continue;
                    };
                    let tmp = body.new_temp(sig.ret.clone(), Repr::F64);
                    debug_assert_eq!(tmp, next_tmp);
                    (Some(Place::Local(tmp)), Some(Stmt::new(StmtKind::Assign(Place::Local(d), box_rv), span)))
                }
            } else {
                continue;
            }
        } else {
            continue;
        };

        if let Some(ev_idx) = dead_eval_idx {
            body.blocks[ret_blk as usize].stmts.remove(ev_idx);
        }

        match resolved {
            ResolvedCallee::DirectLocal { fl, .. } => {
                if let Some(st) = box_stmt {
                    body.blocks[ret_blk as usize].stmts.insert(0, st);
                }
                body.blocks[bi].term = Term::Call {
                    func: Callee::Closure(Operand::Copy(Place::Local(fl))),
                    args: call_args,
                    dest: new_dest,
                    ret: ret_blk,
                    unwind: unwind_blk,
                };
            }
            ResolvedCallee::GlobalArray { info, needs_undef_guard: false } => {
                if let Some(st) = box_stmt {
                    body.blocks[ret_blk as usize].stmts.insert(0, st);
                }
                let fn_ty = Ty::Fn(std::sync::Arc::clone(&info.sig));
                let unboxed = body.new_temp(fn_ty.clone(), Repr::F64);
                body.blocks[bi].stmts.push(Stmt::new(
                    StmtKind::Assign(
                        Place::Local(unboxed),
                        RValue::SumGet { value: callee_op, ty: fn_ty, slot: info.slot },
                    ),
                    span,
                ));
                let func = match info.unique_lambda {
                    Some(lam) => Callee::Lambda {
                        func: lam,
                        closure: Operand::Copy(Place::Local(unboxed)),
                    },
                    None => Callee::Closure(Operand::Copy(Place::Local(unboxed))),
                };
                body.blocks[bi].term = Term::Call {
                    func,
                    args: call_args,
                    dest: new_dest,
                    ret: ret_blk,
                    unwind: unwind_blk,
                };
            }
            ResolvedCallee::GlobalArray { info, needs_undef_guard: true } => {
                let is_present = body.new_temp(Ty::Bool, Repr::Int);
                body.blocks[bi].stmts.push(Stmt::new(
                    StmtKind::Assign(
                        Place::Local(is_present),
                        RValue::Binary(
                            BinOp::Ne,
                            callee_op.clone(),
                            Operand::Const(Const::Undef),
                        ),
                    ),
                    span,
                ));
                let fast_bb = body.new_block();
                let miss_bb = body.new_block();
                let fast_ret = if let Some(st) = box_stmt {
                    let b = body.new_block();
                    body.blocks[b as usize].span = span;
                    body.blocks[b as usize].stmts.push(st);
                    body.blocks[b as usize].term = Term::Goto(ret_blk);
                    b
                } else {
                    ret_blk
                };
                let fn_ty = Ty::Fn(std::sync::Arc::clone(&info.sig));
                let unboxed = body.new_temp(fn_ty.clone(), Repr::F64);
                body.blocks[fast_bb as usize].span = span;
                body.blocks[fast_bb as usize].stmts.push(Stmt::new(
                    StmtKind::Assign(
                        Place::Local(unboxed),
                        RValue::SumGet { value: callee_op, ty: fn_ty, slot: info.slot },
                    ),
                    span,
                ));
                let fast_func = match info.unique_lambda {
                    Some(lam) => Callee::Lambda {
                        func: lam,
                        closure: Operand::Copy(Place::Local(unboxed)),
                    },
                    None => Callee::Closure(Operand::Copy(Place::Local(unboxed))),
                };
                body.blocks[fast_bb as usize].term = Term::Call {
                    func: fast_func,
                    args: call_args,
                    dest: new_dest,
                    ret: fast_ret,
                    unwind: unwind_blk,
                };

                let fb_bare = format!("{}.fallback", orig_name.trim_start_matches('@'));
                let miss_func = if global_fn_arrays.fallbacks.contains(&fb_bare) {
                    Callee::Static(fb_bare)
                } else {
                    Callee::Static(orig_name)
                };
                // `miss_bb` is only reached when `callee_op == undefined`, so
                // passing `Const::Undef` avoids promoting `callee_op` to Owned
                // in `own::count`, and calling `undefined(...)` always throws
                // (never returning to `ret_blk`), letting LLVM keep loop-carried
                // XMM accumulators in registers with zero stack spills.
                let dead_bb = body.new_block();
                body.blocks[dead_bb as usize].span = span;
                body.blocks[dead_bb as usize].term = Term::Unreachable;
                let mut miss_args = orig_args;
                miss_args[0] = Operand::Const(Const::Undef);
                body.blocks[miss_bb as usize].span = span;
                body.blocks[miss_bb as usize].unlikely = true;
                body.blocks[miss_bb as usize].term = Term::Call {
                    func: miss_func,
                    args: miss_args,
                    dest: None,
                    ret: dead_bb,
                    unwind: unwind_blk,
                };

                body.blocks[bi].term = Term::If {
                    cond: Operand::Copy(Place::Local(is_present)),
                    then: fast_bb,
                    else_: miss_bb,
                };
            }
        }
        return true;
    }
    false
}

fn resolve_dynamic_calls(
    body: &mut Body,
    analysis: &Analysis,
    global_fn_arrays: &GlobalConstFnArrays,
) -> bool {
    if body.is_async || body.is_generator || body.coroutine.is_some() {
        return false;
    }
    let has_candidate = body.blocks.iter().any(|blk| {
        if let Term::Call { func: Callee::Static(name), .. } = &blk.term {
            let bare = name.trim_start_matches('@');
            bare.starts_with("ts.dynamic.call.") && !bare.ends_with(".fallback")
        } else {
            false
        }
    });
    if !has_candidate {
        return false;
    }
    let mut changed = false;
    let limit = body.blocks.len().max(1);
    for _ in 0..limit {
        if !resolve_dynamic_calls_step(body, analysis, global_fn_arrays) {
            break;
        }
        changed = true;
    }
    changed
}

/// Fold `sumtag (sum K <- x)`, constant `Term::Switch`/`Term::If` over known
/// sum tags, and matching `sumget (sum K <- x)` exposed by inlining converters
/// (`ts.convert.*`, `ts.fnadapt.*`) so downstream passes see the direct payload.
fn fold_known_sum_switches(body: &mut Body) -> bool {
    if body.blocks.is_empty() || body.coroutine.is_some() {
        return false;
    }
    let has_sum_op = body.blocks.iter().any(|blk| {
        blk.stmts.iter().any(|st| {
            matches!(
                &st.kind,
                StmtKind::Assign(Place::Local(_), RValue::SumTag(_) | RValue::SumGet { .. })
            )
        })
    });
    if !has_sum_op {
        return false;
    }
    let defs = LocalDefs::compute(body);
    let mut known_int: HashMap<LocalId, i64> = HashMap::default();
    let mut known_bool: HashMap<LocalId, bool> = HashMap::default();
    let mut stmt_rewrites: Vec<(BlockId, usize, LocalId, RValue, bool)> = Vec::new();

    for (bi, blk) in body.blocks.iter().enumerate() {
        let bb = bi as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(Place::Local(dst), rv) = &st.kind else { continue };
            let dd = &body.locals[*dst as usize];
            if dd.boxed || dd.cell {
                continue;
            }
            match rv {
                RValue::SumTag(op) => {
                    let r = defs.resolve_copy(body, op.clone());
                    if let Operand::Copy(Place::Local(sl)) | Operand::Move(Place::Local(sl)) = r
                        && defs.def_count[sl as usize] == 1
                        && let Some((sbb, ssi)) = defs.def_stmt[sl as usize]
                        && let StmtKind::Assign(Place::Local(_), RValue::SumNew { tag, .. }) =
                            &body.blocks[sbb as usize].stmts[ssi].kind
                    {
                        let tv = i64::from(*tag);
                        if defs.def_count[*dst as usize] == 1 {
                            known_int.insert(*dst, tv);
                        }
                        stmt_rewrites.push((
                            bb,
                            si,
                            *dst,
                            RValue::Use(Operand::Const(Const::Int(tv))),
                            false,
                        ));
                    }
                }
                RValue::SumGet { value, slot: get_slot, .. } => {
                    let r = defs.resolve_copy(body, value.clone());
                    if let Operand::Copy(Place::Local(sl)) | Operand::Move(Place::Local(sl)) = r
                        && defs.def_count[sl as usize] == 1
                        && let Some((sbb, ssi)) = defs.def_stmt[sl as usize]
                        && let StmtKind::Assign(
                            Place::Local(_),
                            RValue::SumNew { slot: new_slot, value: inner, .. },
                        ) = &body.blocks[sbb as usize].stmts[ssi].kind
                        && *new_slot == *get_slot
                    {
                        match inner {
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src))
                                if defs.unmodified_between(body, *src, sbb, ssi, bb, si)
                                    && {
                                        let sd = &body.locals[*src as usize];
                                        !sd.boxed && !sd.cell && sd.ty == dd.ty && sd.repr == dd.repr
                                    } =>
                            {
                                stmt_rewrites.push((
                                    bb,
                                    si,
                                    *dst,
                                    RValue::Use(Operand::Copy(Place::Local(*src))),
                                    true,
                                ));
                            }
                            Operand::Const(_) if forward_const_compatible(body, inner, *dst) => {
                                stmt_rewrites.push((
                                    bb,
                                    si,
                                    *dst,
                                    RValue::Use(inner.clone()),
                                    true,
                                ));
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }

    if !known_int.is_empty() {
        let eval_int = |op: &Operand, ki: &HashMap<LocalId, i64>| -> Option<i64> {
            match defs.resolve_copy(body, op.clone()) {
                Operand::Const(Const::Int(v)) => Some(v),
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => ki.get(&l).copied(),
                _ => None,
            }
        };
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(Place::Local(dst), RValue::Binary(op, a, b)) = &st.kind else {
                    continue;
                };
                if defs.def_count[*dst as usize] != 1
                    || body.locals[*dst as usize].boxed
                    || body.locals[*dst as usize].cell
                {
                    continue;
                }
                if let (Some(av), Some(bv)) = (eval_int(a, &known_int), eval_int(b, &known_int)) {
                    let res = match op {
                        BinOp::Eq => Some(av == bv),
                        BinOp::Ne => Some(av != bv),
                        BinOp::Lt => Some(av < bv),
                        BinOp::Le => Some(av <= bv),
                        BinOp::Gt => Some(av > bv),
                        BinOp::Ge => Some(av >= bv),
                        _ => None,
                    };
                    if let Some(res) = res {
                        known_bool.insert(*dst, res);
                    }
                }
            }
        }
    }

    let mut term_rewrites: Vec<(BlockId, BlockId)> = Vec::new();
    for (bi, blk) in body.blocks.iter().enumerate() {
        let bb = bi as BlockId;
        match &blk.term {
            Term::Switch { scrutinee, arms, default }
                if arms.iter().all(|(c, _)| matches!(c, Const::Int(_))) =>
            {
                let v = match defs.resolve_copy(body, scrutinee.clone()) {
                    Operand::Const(Const::Int(v)) => Some(v),
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                        known_int.get(&l).copied()
                    }
                    _ => None,
                };
                if let Some(v) = v {
                    let target = arms
                        .iter()
                        .find_map(|(c, t)| matches!(c, Const::Int(n) if *n == v).then_some(*t))
                        .unwrap_or(*default);
                    term_rewrites.push((bb, target));
                }
            }
            Term::If { cond, then, else_ } => {
                let b = match defs.resolve_copy(body, cond.clone()) {
                    Operand::Const(Const::Bool(b)) => Some(b),
                    Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
                        known_bool.get(&l).copied()
                    }
                    _ => None,
                };
                if let Some(b) = b {
                    term_rewrites.push((bb, if b { *then } else { *else_ }));
                }
            }
            _ => {}
        }
    }

    if stmt_rewrites.is_empty() && term_rewrites.is_empty() {
        return false;
    }
    for (bb, si, dst, new_rv, clear_borrows) in stmt_rewrites {
        if let StmtKind::Assign(_, rv) = &mut body.blocks[bb as usize].stmts[si].kind {
            *rv = new_rv;
        }
        if clear_borrows {
            body.locals[dst as usize].borrowed = false;
            body.locals[dst as usize].borrows = None;
        }
    }
    let folded_term = !term_rewrites.is_empty();
    for (bb, target) in term_rewrites {
        body.blocks[bb as usize].term = Term::Goto(target);
    }
    if folded_term {
        crate::mir::clear_unreachable(body);
    }
    true
}

#[cfg(test)]
fn expand_bodies(bodies: &mut [Body]) {
    expand_bodies_with(bodies, None);
}

fn expand_bodies_with(bodies: &mut [Body], analysis: Option<&Analysis>) {
    let class_calls = analysis.map(|a| ClassCallTable::build(bodies, a));
    let global_fn_arrays = GlobalConstFnArrays::build(bodies);
    let names: HashMap<&str, usize> = bodies.iter().enumerate()
        .map(|(index, body)| (body.name.as_str(), index)).collect();
    // `body.small` and `is_helper` bodies are never inserted into `templates`
    // or `flows`, so they can never participate in an inlining cycle.
    // Excluding them from the dependency graph prevents dispatch hubs like
    // `ts.class.call.*` -> `ts.any.call_fallback` -> `ts.property.get.*` from
    // forming a giant false SCC that suppresses inlining of small user wrappers.
    let edges: Vec<Vec<usize>> = bodies.iter().map(|body| {
        if body.small || is_helper(&body.name) {
            return Vec::new();
        }
        static_calls(body)
            .filter(|name| !is_helper(name))
            .filter_map(|name| names.get(name).copied())
            .filter(|&idx| !bodies[idx].small)
            .collect()
    }).collect();
    let mut devirt_targets = vec![false; bodies.len()];
    if let Some(table) = &class_calls {
        for target in table.by_class_key.values() {
            if let TargetCallee::Static(name) = &target.callee
                && let Some(&idx) = names.get(name.trim_start_matches('@'))
            {
                devirt_targets[idx] = true;
            }
        }
    }
    let cyclic = crate::own::cycles::cyclic_nodes(&edges);
    let mut pending = vec![0; bodies.len()];
    let mut callers = vec![Vec::new(); bodies.len()];
    for (caller, callees) in edges.iter().enumerate() {
        for &callee in callees.iter().filter(|&&callee| !cyclic[callee]) {
            pending[caller] += 1;
            callers[callee].push(caller);
        }
    }
    let mut ready: Vec<_> = pending.iter().enumerate().filter_map(|(index, &count)| (count == 0).then_some(index)).collect();
    // Process lifted lambdas and `ts.fnadapt.*` bodies before ordinary callers
    // so newly-devirtualised `Callee::Lambda` calls find their templates/flows
    // already registered.
    ready.sort_by_key(|&idx| usize::from(bodies[idx].env_shape.is_some()));
    let mut templates = HashMap::default();
    let mut flows = HashMap::default();
    while let Some(index) = ready.pop() {
        let body = &mut bodies[index];
        if !body.small && !is_helper(&body.name) {
            // Fold `[] + push` chains before measuring/sweeping so `vt.m.*` and
            // `ts.fnadapt.*` rest-packing wrappers become plain `RValue::Array`
            // bodies eligible for inlining and constant-array forwarding.
            fold_const_array_pushes(body);
            // Resolve known `ts.dynamic.call.*` sites (including elements of
            // immutable module-global closure arrays) BEFORE the first sweep so
            // `sweep` inlines the resolved lambda rather than the multi-arm
            // dynamic dispatcher.
            fold_const_global_array_lens(body, &global_fn_arrays);
            if let Some(a) = analysis {
                resolve_dynamic_calls(body, a, &global_fn_arrays);
            }
            // At most double the original MIR (capped at MAX_CALLER_GROWTH) plus
            // two existing small-body envelopes; giant callers are skipped.
            // Only completed acyclic callees are copied, including zero-growth wrappers.
            let initial = cost(body);
            if initial <= MAX_CALLER_COST {
                let has_loop = !crate::mir::blocks_on_a_cycle(body).is_empty();
                let floor = if has_loop { 1024 } else { 0 };
                let allowance = initial.max(floor).min(MAX_CALLER_GROWTH) + 2 * SMALL_BODY_COST;
                let mut budget = allowance;
                while sweep(body, &templates, &flows, &mut budget) {}
                debug_assert!(cost(body) <= initial + allowance - budget);
                for _ in 0..6 {
                    let mut progress = false;
                    progress |= fold_known_sum_switches(body);
                    progress |= fold_const_array_pushes(body);
                    progress |= simplify_lazy_arguments_init(body);
                    progress |= forward_closure_envs_and_const_arrays(body);
                    progress |= unroll_const_array_loops(body);
                    progress |= fold_const_global_array_lens(body, &global_fn_arrays);
                    if let (Some(table), Some(a)) = (&class_calls, analysis) {
                        progress |= devirt_const_key_calls(body, table, a);
                        progress |= resolve_dynamic_calls(body, a, &global_fn_arrays);
                    }
                    progress |= crate::devirt::run_local(body) > 0;
                    if !progress {
                        break;
                    }
                    while sweep(body, &templates, &flows, &mut budget) {}
                }
            }
        }
        if !cyclic[index]
            && (!callers[index].is_empty()
                || devirt_targets[index]
                || body.env_shape.is_some()
                || is_vt_method_thunk(&body.name))
        {
            if let Some(template) = template(body) { templates.insert(body.name.clone(), template); }
            if let Some(flow) = flow(body) { flows.insert(body.name.clone(), flow); }
        }
        for &caller in &callers[index] {
            pending[caller] -= 1;
            if pending[caller] == 0 { ready.push(caller); }
        }
    }
    debug_assert!(pending.iter().all(|&count| count == 0));
}

pub fn run(bodies: &mut [Body], analysis: &crate::infer::Analysis) {
    expand_bodies_with(bodies, Some(analysis));
    for body in bodies.iter_mut() {
        if body.small || is_helper(&body.name) { continue; }
        unswitch::run(body);
        unswitch::closure_guards(body);
        unswitch::masked(body);
    }
    let union_members = crate::own::scalar::UnionMembers::new(analysis);
    for body in bodies {
        if body.small || is_helper(&body.name) { continue; }
        crate::own::scalar::run_with(body, analysis, &union_members);
    }
}

#[cfg(test)]
mod env_cell_tests {
    use super::*;
    use crate::ty::FnTy;
    use oxc_span::Span;
    use std::sync::Arc;

    fn make_counter_lambda(name: &str) -> Body {
        let mut lam = Body::new(name.into(), (Ty::Num, Repr::F64));
        lam.env_shape = Some(0);
        let env = lam.new_local(Ty::Undef, Repr::F64, None);
        let x = lam.new_local(Ty::Num, Repr::F64, None);
        let cell_i = lam.new_local(Ty::Num, Repr::F64, None);
        lam.locals[cell_i as usize].boxed = true;
        lam.locals[cell_i as usize].cell = true;
        let old_i = lam.new_temp(Ty::Num, Repr::F64);
        let next_i = lam.new_temp(Ty::Num, Repr::F64);
        let sum = lam.new_temp(Ty::Num, Repr::F64);
        lam.params.extend([env, x]);
        lam.new_block();
        lam.blocks[0].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(cell_i),
                    RValue::Load(Place::Field { base: env, index: 0, owner: FieldOwner::Env(0) }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(old_i), RValue::Load(Place::Cell(cell_i))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(next_i),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(old_i)),
                        Operand::Const(Const::F64(1.0f64.to_bits())),
                    ),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Cell(cell_i), RValue::Use(Operand::Copy(Place::Local(next_i)))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sum),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(x)),
                        Operand::Copy(Place::Local(old_i)),
                    ),
                ),
                Span::default(),
            ),
        ]);
        lam.blocks[0].term = Term::Return(Some(Operand::Copy(Place::Local(sum))));
        lam
    }

    #[test]
    fn inlines_lambda_with_env_captured_cell_and_preserves_cell_flags() {
        let lam = make_counter_lambda("lam_counter");
        assert!(template(&lam).is_some());
        assert!(flow(&lam).is_some());

        let fn_ty = Ty::Fn(Arc::new(FnTy {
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
        }));
        let mut caller = Body::new("caller".into(), (Ty::Num, Repr::F64));
        let clo = caller.new_local(fn_ty, Repr::F64, None);
        let arg = caller.new_local(Ty::Num, Repr::F64, None);
        let out = caller.new_local(Ty::Num, Repr::F64, None);
        caller.params.extend([clo, arg]);
        let b0 = caller.new_block();
        let b1 = caller.new_block();
        caller.blocks[b0 as usize].term = Term::Call {
            func: Callee::Lambda {
                func: "lam_counter".into(),
                closure: Operand::Copy(Place::Local(clo)),
            },
            args: vec![Operand::Copy(Place::Local(arg)), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(out)),
            ret: b1,
            unwind: None,
        };
        caller.blocks[b1 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));

        let mut bodies = vec![caller, lam];
        expand_bodies(&mut bodies);

        let caller = &bodies[0];
        assert_eq!(static_calls(caller).count(), 0);
        let has_cloned_cell = caller
            .locals
            .iter()
            .any(|d| d.cell && d.boxed && d.borrows.is_none());
        assert!(has_cloned_cell, "cloned env cell must preserve cell && boxed");
        let has_cell_store = caller.blocks.iter().any(|b| {
            b.stmts
                .iter()
                .any(|s| matches!(s.kind, StmtKind::Assign(Place::Cell(_), _)))
        });
        assert!(has_cell_store, "inlined cell increment store must be preserved");
        assert!(crate::verify::verify(caller).is_ok());
    }

    #[test]
    fn rejects_lambda_that_allocates_new_cell() {
        let mut lam = make_counter_lambda("lam_newcell");
        lam.blocks[0].stmts[0].kind = StmtKind::Assign(
            Place::Local(2),
            RValue::NewCell(Operand::Const(Const::F64(0.0f64.to_bits()))),
        );
        assert!(template(&lam).is_none());
        assert!(flow(&lam).is_none());
    }

    #[test]
    fn fold_known_sum_switches_runs_on_pre_lowered_generator_body() {
        let mut body = Body::new("gen_fold".into(), (Ty::Void, Repr::Int));
        body.is_generator = true;
        let x = body.new_local(Ty::Str, Repr::F64, None);
        let sum = body.new_temp(Ty::Unknown, Repr::F64);
        let tag = body.new_temp(Ty::Num, Repr::Int);
        let got = body.new_temp(Ty::Str, Repr::F64);
        body.params.push(x);

        let bb0 = body.new_block();
        let bb_arm = body.new_block();
        let bb_dead = body.new_block();
        let bb_after_yield = body.new_block();

        body.blocks[bb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sum),
                    RValue::SumNew {
                        tag: 2,
                        slot: SumSlot::Ptr,
                        value: Operand::Copy(Place::Local(x)),
                        desc: None,
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(tag),
                    RValue::SumTag(Operand::Copy(Place::Local(sum))),
                ),
                Span::default(),
            ),
        ]);
        body.blocks[bb0 as usize].term = Term::Switch {
            scrutinee: Operand::Copy(Place::Local(tag)),
            arms: vec![(Const::Int(2), bb_arm)],
            default: bb_dead,
        };
        body.blocks[bb_arm as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(got),
                RValue::SumGet {
                    value: Operand::Copy(Place::Local(sum)),
                    ty: Ty::Str,
                    slot: SumSlot::Ptr,
                },
            ),
            Span::default(),
        ));
        body.blocks[bb_arm as usize].term = Term::Yield {
            value: Operand::Copy(Place::Local(got)),
            ret: bb_after_yield,
        };
        body.blocks[bb_dead as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Use(Operand::Copy(Place::Local(x)))),
            Span::default(),
        ));
        body.blocks[bb_dead as usize].term = Term::Return(None);
        body.blocks[bb_after_yield as usize].term = Term::Return(None);

        assert!(fold_known_sum_switches(&mut body));
        assert!(matches!(body.blocks[bb0 as usize].term, Term::Goto(t) if t == bb_arm));
        assert!(body.blocks[bb_dead as usize].stmts.is_empty());
        assert!(matches!(body.blocks[bb_dead as usize].term, Term::Unreachable));
        assert!(matches!(
            &body.blocks[bb_arm as usize].stmts[0].kind,
            StmtKind::Assign(Place::Local(d), RValue::Use(Operand::Copy(Place::Local(s))))
                if *d == got && *s == x
        ));
        assert!(crate::verify::verify(&body).is_ok());
    }

    #[test]
    fn fold_known_sum_switches_respects_await_dest_write_in_async_body() {
        let mut body = Body::new("async_await_def".into(), (Ty::Num, Repr::Int));
        body.is_async = true;
        let prom = body.new_local(Ty::Unknown, Repr::F64, None);
        let x = body.new_local(Ty::Str, Repr::F64, None);
        let sum = body.new_local(Ty::Unknown, Repr::F64, None);
        let tag = body.new_temp(Ty::Num, Repr::Int);
        body.params.extend([prom, x]);

        let bb0 = body.new_block();
        let bb1 = body.new_block();
        let bb_arm = body.new_block();
        let bb_else = body.new_block();

        body.blocks[bb0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(sum),
                RValue::SumNew {
                    tag: 2,
                    slot: SumSlot::Ptr,
                    value: Operand::Copy(Place::Local(x)),
                    desc: None,
                    on_stack: false,
                },
            ),
            Span::default(),
        ));
        // `Term::Await` overwrites `sum`, so `sum` MUST NOT be treated as a single-def SumNew!
        body.blocks[bb0 as usize].term = Term::Await {
            promise: Operand::Copy(Place::Local(prom)),
            dest: Some(Place::Local(sum)),
            ret: bb1,
            unwind: None,
        };
        body.blocks[bb1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(tag),
                RValue::SumTag(Operand::Copy(Place::Local(sum))),
            ),
            Span::default(),
        ));
        body.blocks[bb1 as usize].term = Term::Switch {
            scrutinee: Operand::Copy(Place::Local(tag)),
            arms: vec![(Const::Int(2), bb_arm)],
            default: bb_else,
        };
        body.blocks[bb_arm as usize].term = Term::Return(Some(Operand::Const(Const::Int(1))));
        body.blocks[bb_else as usize].term = Term::Return(Some(Operand::Const(Const::Int(0))));

        assert!(!fold_known_sum_switches(&mut body));
        assert!(matches!(body.blocks[bb1 as usize].term, Term::Switch { .. }));
        assert!(crate::verify::verify(&body).is_ok());
    }

    #[test]
    fn prunes_and_inlines_oversized_rest_adapter_with_cross_block_array_len_and_any_array() {
        // Build an oversized `ts.fnadapt.261.spec.1(env, args: unknown[], argc: i64) -> unknown`
        // that exceeds the unpruned adapter limits (> 64 blocks, > 128 stmts, > 160 locals)
        // because of dead `argc < 1` / `argc < 2` / `ts_fn_length` / `ts_fn_missing_arg` arms,
        // while the live `argc == 2` slice simply loads `args[0]` and `args[1]` and returns `args[0]`.
        let mut adapt = Body::new("ts.fnadapt.261.spec.1".into(), (Ty::Unknown, Repr::F64));
        adapt.env_shape = Some(1);
        let a_env = adapt.new_local(Ty::Undef, Repr::F64, Some("env".into()));
        let a_rest = adapt.new_local(Ty::Array(Arc::new(Ty::Unknown)), Repr::F64, Some("args".into()));
        let a_argc = adapt.new_local(Ty::Num, Repr::Int, Some("argc".into()));
        adapt.params.extend([a_env, a_rest, a_argc]);
        adapt.argc = Some(a_argc);

        let a_callee = adapt.new_temp(Ty::Unknown, Repr::F64);
        let a_has0 = adapt.new_temp(Ty::Bool, Repr::Int);
        let a_has1 = adapt.new_temp(Ty::Bool, Repr::Int);
        let a_len = adapt.new_temp(Ty::Num, Repr::Int);
        let a_len_ok = adapt.new_temp(Ty::Bool, Repr::Int);
        let a_v0 = adapt.new_temp(Ty::Unknown, Repr::F64);
        let a_v1 = adapt.new_temp(Ty::Unknown, Repr::F64);

        let bb_entry = adapt.new_block();
        let bb_present0 = adapt.new_block();
        let bb_present1 = adapt.new_block();
        let bb_live_ret = adapt.new_block();

        // Build a 70-block dead chain for `argc <= 0` so unpruned adapter exceeds
        // `base_max_blocks = 64`, `base_max_stmts = 128`, and `base_max_locals = 160`.
        let mut dead0_blocks = Vec::new();
        for _ in 0..70 {
            dead0_blocks.push(adapt.new_block());
        }
        let bb_dead1 = adapt.new_block();
        let bb_dead_len = adapt.new_block();

        for i in 0..70 {
            let t0 = adapt.new_temp(Ty::Num, Repr::Int);
            let t1 = adapt.new_temp(Ty::Num, Repr::Int);
            let t2 = adapt.new_temp(Ty::Num, Repr::Int);
            adapt.blocks[dead0_blocks[i] as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Assign(Place::Local(t0), RValue::Use(Operand::Const(Const::Int(i as i64)))),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(t1),
                        RValue::Binary(BinOp::Add, Operand::Copy(Place::Local(t0)), Operand::Const(Const::Int(1))),
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(Place::Local(t2), RValue::Use(Operand::Copy(Place::Local(t1)))),
                    Span::default(),
                ),
            ]);
            adapt.blocks[dead0_blocks[i] as usize].term = if i + 1 < 70 {
                Term::Goto(dead0_blocks[i + 1])
            } else {
                Term::Return(Some(Operand::Const(Const::Undef)))
            };
        }
        adapt.blocks[bb_dead1 as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_fn_missing_arg"),
                args: Vec::new(),
            }),
            Span::default(),
        ));
        adapt.blocks[bb_dead1 as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));
        adapt.blocks[bb_dead_len as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));

        adapt.blocks[bb_entry as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(a_callee),
                    RValue::Load(Place::Field { base: a_env, index: 0, owner: FieldOwner::Env(1) }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(a_has0),
                    RValue::Binary(
                        BinOp::Gt,
                        Operand::Copy(Place::Local(a_argc)),
                        Operand::Const(Const::Int(0)),
                    ),
                ),
                Span::default(),
            ),
        ]);
        adapt.blocks[bb_entry as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(a_has0)),
            then: bb_present0,
            else_: dead0_blocks[0],
        };
        adapt.blocks[bb_present0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(a_v0),
                    RValue::Load(Place::Index {
                        base: a_rest,
                        index: Box::new(Operand::Const(Const::Int(0))),
                    }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(a_has1),
                    RValue::Binary(
                        BinOp::Gt,
                        Operand::Copy(Place::Local(a_argc)),
                        Operand::Const(Const::Int(1)),
                    ),
                ),
                Span::default(),
            ),
        ]);
        adapt.blocks[bb_present0 as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(a_has1)),
            then: bb_present1,
            else_: bb_dead1,
        };
        adapt.blocks[bb_present1 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(a_len),
                    RValue::Len(Operand::Copy(Place::Local(a_rest))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(a_len_ok),
                    RValue::Binary(
                        BinOp::Ge,
                        Operand::Copy(Place::Local(a_len)),
                        Operand::Const(Const::Int(2)),
                    ),
                ),
                Span::default(),
            ),
        ]);
        adapt.blocks[bb_present1 as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(a_len_ok)),
            then: bb_live_ret,
            else_: bb_dead_len,
        };
        adapt.blocks[bb_live_ret as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(a_v1),
                RValue::Load(Place::Index {
                    base: a_rest,
                    index: Box::new(Operand::Const(Const::Int(1))),
                }),
            ),
            Span::default(),
        ));
        adapt.blocks[bb_live_ret as usize].term = Term::Return(Some(Operand::Copy(Place::Local(a_v0))));

        // Confirm unpruned adapter requires const-argc pruning (`> 64` blocks, `> 160` locals).
        let fl = flow(&adapt).expect("oversized rest adapter must be eligible for pruned Flow");
        assert!(fl.require_const_argc);

        // Caller builds `arr: any[] = [ctx, tag]` and `len = Len(arr)` in `bb0`, branches
        // into `bb1` (cross-block!), and calls `Callee::Lambda("ts.fnadapt.261.spec.1")(arr, len)`.
        let fn_ty = Ty::Fn(Arc::new(FnTy::new(vec![Ty::Array(Arc::new(Ty::Any))], Ty::Unknown)));
        let mut caller = Body::new("lambda.18891".into(), (Ty::Unknown, Repr::F64));
        let c_clo = caller.new_local(fn_ty, Repr::F64, None);
        let c_ctx = caller.new_local(Ty::Unknown, Repr::F64, None);
        let c_tag = caller.new_local(Ty::Unknown, Repr::F64, None);
        let c_flag = caller.new_local(Ty::Bool, Repr::Int, None);
        caller.params.extend([c_clo, c_ctx, c_tag, c_flag]);
        let c_arr = caller.new_temp(Ty::Array(Arc::new(Ty::Any)), Repr::F64);
        let c_len = caller.new_temp(Ty::Num, Repr::Int);
        let c_res = caller.new_temp(Ty::Unknown, Repr::F64);

        let cb0 = caller.new_block();
        let cb1 = caller.new_block();
        let cb_other = caller.new_block();
        let cb_ret = caller.new_block();
        caller.blocks[cb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(c_arr),
                    RValue::Array {
                        elem: Ty::Any,
                        elem_repr: Repr::F64,
                        items: vec![
                            Operand::Copy(Place::Local(c_ctx)),
                            Operand::Copy(Place::Local(c_tag)),
                        ],
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(c_len),
                    RValue::Len(Operand::Copy(Place::Local(c_arr))),
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cb0 as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(c_flag)),
            then: cb1,
            else_: cb_other,
        };
        caller.blocks[cb1 as usize].term = Term::Call {
            func: Callee::Lambda {
                func: "ts.fnadapt.261.spec.1".into(),
                closure: Operand::Copy(Place::Local(c_clo)),
            },
            args: vec![
                Operand::Copy(Place::Local(c_arr)),
                Operand::Copy(Place::Local(c_len)),
            ],
            dest: Some(Place::Local(c_res)),
            ret: cb_ret,
            unwind: None,
        };
        caller.blocks[cb_other as usize].term = Term::Return(Some(Operand::Const(Const::Undef)));
        caller.blocks[cb_ret as usize].term = Term::Return(Some(Operand::Copy(Place::Local(c_res))));

        let mut bodies = vec![caller, adapt];
        expand_bodies(&mut bodies);

        let out = &bodies[0];
        assert!(crate::verify::verify(out).is_ok());
        // `ts.fnadapt.261.spec.1` was pruned and inlined completely.
        assert_eq!(static_calls(out).count(), 0);
        // None of the dead `ts_fn_missing_arg` blocks were spliced in.
        assert!(!out.blocks.iter().any(|b| {
            b.stmts.iter().any(|st| {
                matches!(
                    &st.kind,
                    StmtKind::Eval(RValue::Call { func: Callee::Runtime("ts_fn_missing_arg"), .. })
                )
            })
        }));
        // Constant-array forwarding eliminated `Place::Index` loads from `c_arr`.
        assert!(!out.blocks.iter().any(|b| {
            b.stmts.iter().any(|st| {
                matches!(&st.kind, StmtKind::Assign(_, RValue::Load(Place::Index { .. })))
            })
        }));
    }

    #[test]
    fn never_inlines_dynamic_call_fallback() {
        let mut fb = Body::new("ts.dynamic.call.0.fallback".into(), (Ty::Num, Repr::F64));
        let recv = fb.new_local(Ty::Unknown, Repr::F64, None);
        let arg = fb.new_local(Ty::Num, Repr::F64, None);
        let argc = fb.new_local(Ty::Num, Repr::Int, None);
        fb.params.extend([recv, arg, argc]);
        let fbb = fb.new_block();
        fb.blocks[fbb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(arg))));

        assert!(template(&fb).is_none(), "ts.dynamic.call.*.fallback must not build an inline template");
        assert!(flow(&fb).is_none(), "ts.dynamic.call.*.fallback must not build an inline flow");

        let mut dyn_call = Body::new("ts.dynamic.call.0".into(), (Ty::Num, Repr::F64));
        let dr = dyn_call.new_local(Ty::Unknown, Repr::F64, None);
        let da = dyn_call.new_local(Ty::Num, Repr::F64, None);
        let dc = dyn_call.new_local(Ty::Num, Repr::Int, None);
        let out = dyn_call.new_local(Ty::Num, Repr::F64, None);
        dyn_call.params.extend([dr, da, dc]);
        let b0 = dyn_call.new_block();
        let b1 = dyn_call.new_block();
        dyn_call.blocks[b0 as usize].term = Term::Call {
            func: Callee::Static("ts.dynamic.call.0.fallback".into()),
            args: vec![
                Operand::Copy(Place::Local(dr)),
                Operand::Copy(Place::Local(da)),
                Operand::Copy(Place::Local(dc)),
            ],
            dest: Some(Place::Local(out)),
            ret: b1,
            unwind: None,
        };
        dyn_call.blocks[b1 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(out))));

        let mut bodies = vec![dyn_call, fb];
        expand_bodies(&mut bodies);

        assert!(
            static_calls(&bodies[0]).any(|s| s == "ts.dynamic.call.0.fallback"),
            "ts.dynamic.call.0 must keep its outlined call to ts.dynamic.call.0.fallback"
        );
        assert!(crate::verify::verify(&bodies[0]).is_ok());
    }

    fn make_num_to_num_sig() -> Arc<FnTy> {
        Arc::new(FnTy {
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
        })
    }

    fn make_offset_lambda(name: &str) -> Body {
        let mut lam = Body::new(name.into(), (Ty::Num, Repr::F64));
        lam.env_shape = Some(0);
        let env = lam.new_local(Ty::Undef, Repr::F64, None);
        let n = lam.new_local(Ty::Num, Repr::F64, None);
        let val = lam.new_temp(Ty::Num, Repr::F64);
        let res = lam.new_temp(Ty::Num, Repr::F64);
        lam.params.extend([env, n]);
        let bb = lam.new_block();
        lam.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(val),
                    RValue::Load(Place::Field { base: env, index: 0, owner: FieldOwner::Env(0) }),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(res),
                    RValue::Binary(
                        BinOp::Add,
                        Operand::Copy(Place::Local(n)),
                        Operand::Copy(Place::Local(val)),
                    ),
                ),
                Span::default(),
            ),
        ]);
        lam.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(res))));
        lam
    }

    #[test]
    fn resolves_dynamic_call_from_immutable_global_any_array_and_inlines_lambda() {
        let sig = make_num_to_num_sig();
        let fn_ty = Ty::Fn(Arc::clone(&sig));
        let arr_ty = Ty::Array(Arc::new(Ty::Any));

        // 1. Lifted lambda `lambda.offset`: `(env, n) => n + env[0]`
        let lam = make_offset_lambda("lambda.offset");

        // 2. Factory `offset(value) => Closure(lambda.offset, [value])`
        let mut offset = Body::new("offset".into(), (fn_ty.clone(), Repr::F64));
        let v = offset.new_local(Ty::Num, Repr::F64, None);
        let clo = offset.new_temp(fn_ty.clone(), Repr::F64);
        offset.params.push(v);
        let ob = offset.new_block();
        offset.blocks[ob as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(clo),
                RValue::Closure {
                    func: "lambda.offset".into(),
                    env: vec![Operand::Copy(Place::Local(v))],
                    env_shape: 0,
                    kind: ClosureKind::Fresh,
                    function_kind: crate::ty::FunctionKind::Arrow,
                },
            ),
            Span::default(),
        ));
        offset.blocks[ob as usize].term = Term::Return(Some(Operand::Copy(Place::Local(clo))));

        // 3. Entry `main`: `g.functions = [SumNew(offset(0.25)), SumNew(offset(0.5))]`
        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let f0 = main.new_temp(fn_ty.clone(), Repr::F64);
        let b0 = main.new_temp(Ty::Any, Repr::F64);
        let f1 = main.new_temp(fn_ty.clone(), Repr::F64);
        let b1 = main.new_temp(Ty::Any, Repr::F64);
        let arr = main.new_temp(arr_ty.clone(), Repr::F64);
        let m0 = main.new_block();
        let m1 = main.new_block();
        let m2 = main.new_block();
        main.blocks[m0 as usize].term = Term::Call {
            func: Callee::Static("offset".into()),
            args: vec![Operand::Const(Const::F64(0.25f64.to_bits()))],
            dest: Some(Place::Local(f0)),
            ret: m1,
            unwind: None,
        };
        main.blocks[m1 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(b0),
                RValue::SumNew {
                    tag: 5,
                    slot: SumSlot::Desc,
                    value: Operand::Copy(Place::Local(f0)),
                    desc: Some(fn_ty.clone()),
                    on_stack: false,
                },
            ),
            Span::default(),
        ));
        main.blocks[m1 as usize].term = Term::Call {
            func: Callee::Static("offset".into()),
            args: vec![Operand::Const(Const::F64(0.5f64.to_bits()))],
            dest: Some(Place::Local(f1)),
            ret: m2,
            unwind: None,
        };
        main.blocks[m2 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(b1),
                    RValue::SumNew {
                        tag: 5,
                        slot: SumSlot::Desc,
                        value: Operand::Copy(Place::Local(f1)),
                        desc: Some(fn_ty),
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(arr),
                    RValue::Array {
                        elem: Ty::Any,
                        elem_repr: Repr::F64,
                        items: vec![
                            Operand::Copy(Place::Local(b0)),
                            Operand::Copy(Place::Local(b1)),
                        ],
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("g.functions".into()),
                    RValue::Use(Operand::Copy(Place::Local(arr))),
                ),
                Span::default(),
            ),
        ]);
        main.blocks[m2 as usize].term = Term::Return(None);

        // 4. Fallback `ts.dynamic.call.0.fallback`
        let mut fb = Body::new("ts.dynamic.call.0.fallback".into(), (Ty::Num, Repr::F64));
        fb.cold = true;
        fb.noinline = true;
        let fr = fb.new_local(Ty::Unknown, Repr::F64, None);
        let fa = fb.new_local(Ty::Num, Repr::F64, None);
        let fc = fb.new_local(Ty::Num, Repr::Int, None);
        fb.params.extend([fr, fa, fc]);
        let fbb = fb.new_block();
        fb.blocks[fbb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(fa))));

        // 5. `kernel(idx, x)`: bounds-checked diamond load from `g.functions` -> `ts.dynamic.call.0`
        let mut kernel = Body::new("kernel".into(), (Ty::Num, Repr::F64));
        let idx = kernel.new_local(Ty::Num, Repr::Int, None);
        let x = kernel.new_local(Ty::Num, Repr::F64, None);
        kernel.params.extend([idx, x]);
        let k_arr = kernel.new_temp(arr_ty, Repr::F64);
        let k_len = kernel.new_temp(Ty::Num, Repr::Int);
        let k_ok = kernel.new_temp(Ty::Bool, Repr::Int);
        let k_elem = kernel.new_temp(Ty::Any, Repr::F64);
        let k_res = kernel.new_temp(Ty::Num, Repr::F64);
        let kb0 = kernel.new_block();
        let kb_have = kernel.new_block();
        let kb_miss = kernel.new_block();
        let kb_join = kernel.new_block();
        let kb_ret = kernel.new_block();
        kernel.blocks[kb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(k_arr), RValue::Load(Place::Global("g.functions".into()))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(k_len), RValue::Len(Operand::Copy(Place::Local(k_arr)))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(k_ok),
                    RValue::Binary(
                        BinOp::Lt,
                        Operand::Copy(Place::Local(idx)),
                        Operand::Copy(Place::Local(k_len)),
                    ),
                ),
                Span::default(),
            ),
        ]);
        kernel.blocks[kb0 as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(k_ok)),
            then: kb_have,
            else_: kb_miss,
        };
        kernel.blocks[kb_have as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(k_elem),
                RValue::Load(Place::Index {
                    base: k_arr,
                    index: Box::new(Operand::Copy(Place::Local(idx))),
                }),
            ),
            Span::default(),
        ));
        kernel.blocks[kb_have as usize].term = Term::Goto(kb_join);
        kernel.blocks[kb_miss as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(k_elem), RValue::Use(Operand::Const(Const::Undef))),
            Span::default(),
        ));
        kernel.blocks[kb_miss as usize].term = Term::Goto(kb_join);
        kernel.blocks[kb_join as usize].term = Term::Call {
            func: Callee::Static("ts.dynamic.call.0".into()),
            args: vec![
                Operand::Copy(Place::Local(k_elem)),
                Operand::Copy(Place::Local(x)),
                Operand::Const(Const::Int(1)),
            ],
            dest: Some(Place::Local(k_res)),
            ret: kb_ret,
            unwind: None,
        };
        kernel.blocks[kb_ret as usize].term = Term::Return(Some(Operand::Copy(Place::Local(k_res))));

        let analysis = Analysis::default();
        let mut bodies = vec![kernel, main, offset, lam, fb];
        expand_bodies_with(&mut bodies, Some(&analysis));

        let out = &bodies[0];
        assert!(crate::verify::verify(out).is_ok());
        // `ts.dynamic.call.0` was resolved away; only the cold fallback remains on the undef branch.
        assert!(
            !static_calls(out).any(|s| s == "ts.dynamic.call.0"),
            "ts.dynamic.call.0 must be eliminated on immutable global closure array"
        );
        assert!(
            static_calls(out).any(|s| s == "ts.dynamic.call.0.fallback"),
            "undef branch must still call ts.dynamic.call.0.fallback"
        );
        // `lambda.offset` was devirtualized and inlined directly into `kernel` (loading env field 0).
        let inlined_env_load = out.blocks.iter().any(|b| {
            b.stmts.iter().any(|st| {
                matches!(
                    &st.kind,
                    StmtKind::Assign(
                        Place::Local(_),
                        RValue::Load(Place::Field { owner: FieldOwner::Env(0), index: 0, .. })
                    )
                )
            })
        });
        assert!(inlined_env_load, "lambda.offset body must be inlined into kernel's fast path");
        // `Len(g.functions)` was folded to `2`.
        let folded_len = out.blocks[0].stmts.iter().any(|st| {
            matches!(
                &st.kind,
                StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Const(Const::Int(2))))
                    if *l == k_len
            )
        });
        assert!(folded_len, "Len(g.functions) must fold to constant 2");
    }

    #[test]
    fn refuses_dynamic_call_resolution_when_global_any_array_is_mutated() {
        let sig = make_num_to_num_sig();
        let fn_ty = Ty::Fn(Arc::clone(&sig));
        let arr_ty = Ty::Array(Arc::new(Ty::Any));
        let lam = make_offset_lambda("lambda.offset");

        // `main` initializes `g.mut_fns` and then mutates it via `ts_array_push`.
        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let f0 = main.new_temp(fn_ty.clone(), Repr::F64);
        let b0 = main.new_temp(Ty::Any, Repr::F64);
        let arr = main.new_temp(arr_ty.clone(), Repr::F64);
        let m0 = main.new_block();
        main.blocks[m0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(f0),
                    RValue::Closure {
                        func: "lambda.offset".into(),
                        env: vec![Operand::Const(Const::F64(1.0f64.to_bits()))],
                        env_shape: 0,
                        kind: ClosureKind::Fresh,
                        function_kind: crate::ty::FunctionKind::Arrow,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(b0),
                    RValue::SumNew {
                        tag: 5,
                        slot: SumSlot::Desc,
                        value: Operand::Copy(Place::Local(f0)),
                        desc: Some(fn_ty),
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(arr),
                    RValue::Array {
                        elem: Ty::Any,
                        elem_repr: Repr::F64,
                        items: vec![Operand::Copy(Place::Local(b0))],
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("g.mut_fns".into()),
                    RValue::Use(Operand::Copy(Place::Local(arr))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Runtime("ts_array_push"),
                    args: vec![
                        Operand::Copy(Place::Local(arr)),
                        Operand::Const(Const::Undef),
                    ],
                }),
                Span::default(),
            ),
        ]);
        main.blocks[m0 as usize].term = Term::Return(None);

        let mut caller = Body::new("caller".into(), (Ty::Num, Repr::F64));
        let idx = caller.new_local(Ty::Num, Repr::Int, None);
        let x = caller.new_local(Ty::Num, Repr::F64, None);
        caller.params.extend([idx, x]);
        let c_arr = caller.new_temp(arr_ty, Repr::F64);
        let c_elem = caller.new_temp(Ty::Any, Repr::F64);
        let c_res = caller.new_temp(Ty::Num, Repr::F64);
        let cb0 = caller.new_block();
        let cb1 = caller.new_block();
        caller.blocks[cb0 as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(Place::Local(c_arr), RValue::Load(Place::Global("g.mut_fns".into()))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(c_elem),
                    RValue::Load(Place::Index {
                        base: c_arr,
                        index: Box::new(Operand::Copy(Place::Local(idx))),
                    }),
                ),
                Span::default(),
            ),
        ]);
        caller.blocks[cb0 as usize].term = Term::Call {
            func: Callee::Static("ts.dynamic.call.0".into()),
            args: vec![
                Operand::Copy(Place::Local(c_elem)),
                Operand::Copy(Place::Local(x)),
                Operand::Const(Const::Int(1)),
            ],
            dest: Some(Place::Local(c_res)),
            ret: cb1,
            unwind: None,
        };
        caller.blocks[cb1 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(c_res))));

        let analysis = Analysis::default();
        let mut bodies = vec![caller, main, lam];
        expand_bodies_with(&mut bodies, Some(&analysis));

        assert!(
            static_calls(&bodies[0]).any(|s| s == "ts.dynamic.call.0"),
            "mutated global array must NOT resolve ts.dynamic.call.0"
        );
        assert!(crate::verify::verify(&bodies[0]).is_ok());
    }
}
