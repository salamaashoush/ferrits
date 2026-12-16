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
    uses_env: bool,
    has_argc: bool,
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

fn is_helper(name: &str) -> bool {
    let name = name.trim_start_matches('@');
    name.starts_with("ts.class.call.")
        || name.starts_with("ts.desc.call.")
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
        || name.starts_with("vt.")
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

fn eligible(body: &Body) -> bool {
    !body.is_entry && !body.is_worker && !body.is_teardown && !body.is_async && !body.is_generator
        && !body.returns_bits && !body.noinline && !body.is_module_init && !body.lazy_init
        && !body.small
        && (body.env_shape.is_none() || check_lambda_env(body).is_some())
        && body.coroutine.is_none()
        && !is_helper(&body.name)
        && body.locals.len() <= MAX_LOCALS
        && !body.params.iter().any(|&p| body.locals[p as usize].boxed)
        && !body.locals.iter().any(|l| {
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

fn simple_dest(place: &Place) -> bool {
    match place {
        Place::Local(_) | Place::Field { .. } => true,
        Place::Index { index, .. } => simple(index),
        Place::Global(_) | Place::Cell(_) => false,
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

fn flow(body: &Body) -> Option<Flow> {
    if !eligible(body) || body.blocks.len() > MAX_BLOCKS
        || body.blocks.iter().map(|b| b.stmts.len()).sum::<usize>() > MAX_STATEMENTS
    { return None; }
    let (is_lambda, uses_env) = if body.env_shape.is_some() {
        (true, check_lambda_env(body)?)
    } else {
        (false, false)
    };
    let has_argc = is_lambda && body.argc.is_some();
    let mut blocks = body.blocks.clone();
    for block in &mut blocks {
        if block.catches { return None; }
        let is_unreachable = matches!(block.term, Term::Unreachable);
        let stmt_count = block.stmts.len();
        for (si, stmt) in block.stmts.iter_mut().enumerate() {
            let is_trap_last = is_unreachable
                && si + 1 == stmt_count
                && matches!(&stmt.kind, StmtKind::Eval(_) | StmtKind::Assign(Place::Local(_), _));
            let rv = match &mut stmt.kind {
                StmtKind::Assign(dest, rv) if simple_dest(dest) => rv,
                StmtKind::Eval(rv) => rv,
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => continue,
                _ => return None,
            };
            let mut valid = true;
            if !operands(rv, |o| valid &= simple(o)) || !valid { return None; }
            if let RValue::Call { func: Callee::Runtime(name), .. } = rv
                && !crate::rt::find(name).is_some_and(|r| r.flags.has(crate::rt::Flag::NOUNWIND))
                && !is_trap_last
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
                if !matches!(func, Callee::Closure(_)) || block.unlikely =>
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
    Some(Flow {
        locals: body.locals.clone(),
        params: body.params.clone(),
        fixed,
        blocks,
        ret: body.ret.clone(),
        is_lambda,
        uses_env,
        has_argc,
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
        _ => return false,
    }
    true
}

fn template(body: &Body) -> Option<Template> {
    if !eligible(body) { return None; }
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
            StmtKind::Assign(dest, rv) if simple_dest(dest) => rv,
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

fn inline_ty_compatible(got: &Ty, got_repr: Repr, want: &Ty, want_repr: Repr) -> bool {
    if got.is_num() && want.is_num() {
        return true;
    }
    if got.ll_repr(got_repr) != want.ll_repr(want_repr) {
        return false;
    }
    got == want
        || (got.is_bool() && want.is_bool())
        || (got.is_str() && want.is_str())
        || matches!((got, want), (Ty::Any | Ty::Unknown, Ty::Any | Ty::Unknown))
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

#[cfg(test)]
fn expand_flow(body: &mut Body, index: usize, flow: &Flow, out: &mut Vec<Stmt>) {
    expand_flow_with(body, index, flow, None, out);
}

fn expand_flow_with(body: &mut Body, index: usize, flow: &Flow, closure: Option<LocalId>, out: &mut Vec<Stmt>) {
    let Term::Call { args, dest, ret, unwind, .. } = body.blocks[index].term.clone() else { unreachable!() };
    let span = body.blocks[index].span;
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
        bind_params(body, &flow.locals, &flow.params[1..], &flow.fixed[1..], user_args, offset)
    } else {
        bind_params(body, &flow.locals, &flow.params, &flow.fixed, &args, offset)
    };
    if let Some(env) = env_local {
        subst.insert(flow.params[0], env);
    }
    body.locals.extend(flow.locals.iter().cloned());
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
    let flow_len = flow.blocks.len() as BlockId;
    for mut block in flow.blocks.clone() {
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
            Term::Unreachable => {
                // A cold trap calling a throwing runtime helper (e.g. `ts_unknown_cast`)
                // before `Unreachable` must inherit the caller's unwind edge so `try/catch`
                // and cleanup drops fire identically to the out-of-line call.
                if unwind.is_some()
                    && block.stmts.last().is_some_and(|st| is_throwing_rt_stmt(&st.kind))
                {
                    let last = block.stmts.pop().expect("checked last statement");
                    let (call_dest, func, args) = match last.kind {
                        StmtKind::Eval(RValue::Call { func, args }) => (None, func, args),
                        StmtKind::Assign(dest, RValue::Call { func, args }) => (Some(dest), func, args),
                        _ => unreachable!(),
                    };
                    let unreach_id = entry + flow_len + extra_blocks.len() as BlockId;
                    extra_blocks.push(Block {
                        stmts: Vec::new(),
                        term: Term::Unreachable,
                        span: block.span,
                        catches: false,
                        unlikely: true,
                    });
                    block.term = Term::Call {
                        func,
                        args,
                        dest: call_dest,
                        ret: unreach_id,
                        unwind,
                    };
                }
            }
            _ => unreachable!(),
        }
        body.blocks.push(block);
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

fn flow_cost(flow: &Flow, destination: bool) -> usize {
    flow.locals.len() + flow.params.len() + flow.blocks.len()
        + 2 * usize::from(flow.uses_env)
        + flow.blocks.iter().map(|block|
            block.stmts.len() + usize::from(destination && matches!(block.term, Term::Return(Some(_))))).sum::<usize>()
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

fn sweep(body: &mut Body, templates: &HashMap<String, Template>, flows: &HashMap<String, Flow>, budget: &mut usize) -> bool {
    let mut changed = false;
    for index in 0..body.blocks.len() {
        let stmts = std::mem::take(&mut body.blocks[index].stmts);
        let mut out = Vec::new();
        for stmt in stmts {
            let call = match &stmt.kind {
                StmtKind::Assign(dest, RValue::Call { func, args }) => Some((func, args, Some(dest.clone()))),
                StmtKind::Eval(RValue::Call { func, args }) => Some((func, args, None)),
                _ => None,
            };
            let mut inlined = false;
            if let Some((func, args, dest)) = call {
                match func {
                    Callee::Static(name) => {
                        if let Some(template) = templates.get(name.trim_start_matches('@'))
                            && !template.is_lambda
                            && args.len() == template.params.len()
                            && spend(budget, template_cost(template, dest.is_some(), true))
                        {
                            out.extend(expand(body, template, None, args, dest, stmt.span));
                            changed = true;
                            inlined = true;
                        }
                    }
                    Callee::Lambda { func: name, closure } => {
                        if let Some(template) = templates.get(name.trim_start_matches('@'))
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
                        }
                    }
                    _ => {}
                }
            }
            if !inlined {
                out.push(stmt);
            }
        }
        match &body.blocks[index].term {
            Term::Call { func: Callee::Static(name), args, dest, ret, .. } => {
                let bare = name.trim_start_matches('@');
                if let Some(template) = templates.get(bare)
                    && !template.is_lambda
                    && args.len() == template.params.len()
                    && spend(budget, template_cost(template, dest.is_some(), false))
                {
                    let (args, dest, ret) = (args.clone(), dest.clone(), *ret);
                    out.extend(expand(body, template, None, &args, dest, body.blocks[index].span));
                    body.blocks[index].term = Term::Goto(ret);
                    changed = true;
                } else if let Some(flow) = flows.get(bare)
                    && !flow.is_lambda
                    && args.len() == flow.params.len()
                    && spend(budget, flow_cost(flow, dest.is_some()))
                {
                    expand_flow_with(body, index, flow, None, &mut out);
                    changed = true;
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
                    && spend(budget, flow_cost(flow, dest.is_some()))
                {
                    expand_flow_with(body, index, flow, Some(clo), &mut out);
                    changed = true;
                }
            }
            _ => {}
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
        Ty::Class(_) if analysis.described.contains(ret_ty) => {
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

#[cfg(test)]
fn expand_bodies(bodies: &mut [Body]) {
    expand_bodies_with(bodies, None);
}

fn expand_bodies_with(bodies: &mut [Body], analysis: Option<&Analysis>) {
    let class_calls = analysis.map(|a| ClassCallTable::build(bodies, a));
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
    let mut templates = HashMap::default();
    let mut flows = HashMap::default();
    while let Some(index) = ready.pop() {
        let body = &mut bodies[index];
        if !body.small && !is_helper(&body.name) {
            // At most double the original MIR (capped at MAX_CALLER_GROWTH) plus
            // two existing small-body envelopes; giant callers are skipped.
            // Only completed acyclic callees are copied, including zero-growth wrappers.
            let initial = cost(body);
            if initial <= MAX_CALLER_COST {
                let allowance = initial.min(MAX_CALLER_GROWTH) + 2 * SMALL_BODY_COST;
                let mut budget = allowance;
                while sweep(body, &templates, &flows, &mut budget) {}
                debug_assert!(cost(body) <= initial + allowance - budget);
                if let (Some(table), Some(a)) = (&class_calls, analysis)
                    && devirt_const_key_calls(body, table, a)
                {
                    while sweep(body, &templates, &flows, &mut budget) {}
                }
            }
        }
        if !cyclic[index] && (!callers[index].is_empty() || devirt_targets[index]) {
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
        unswitch::masked(body);
    }
    let union_members = crate::own::scalar::UnionMembers::new(analysis);
    for body in bodies {
        if body.small || is_helper(&body.name) { continue; }
        crate::own::scalar::run_with(body, analysis, &union_members);
    }
}
