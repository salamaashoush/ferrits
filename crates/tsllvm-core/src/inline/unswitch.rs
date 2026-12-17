use super::*;
use crate::ty::{Repr, Ty};

struct Candidate {
    statement: usize,
    invariant: RValue,
    varying: Operand,
    op: BinOp,
}

fn primitive(body: &Body, local: LocalId, ty: &Ty) -> bool {
    let decl = &body.locals[local as usize];
    decl.ty == *ty && !decl.boxed && !decl.cell && decl.borrows.is_none()
}

/// The graph a body's loops are read from, made once and again only after a
/// loop is copied: asking a long body for its predecessors and its ancestors
/// once per header was quadratic in its blocks, and a program's top level is
/// one body.
struct Loops {
    predecessors: HashMap<BlockId, Vec<BlockId>>,
    cycles: Vec<Vec<BlockId>>,
    cycle_of: HashMap<BlockId, usize>,
}

impl Loops {
    fn of(body: &Body) -> Self {
        let cycles = crate::mir::cycles(body);
        let cycle_of = cycles.iter().enumerate().flat_map(|(at, members)| members.iter().map(move |b| (*b, at))).collect();
        Loops { predecessors: body.predecessors(), cycles, cycle_of }
    }
}

/// The blocks of the loop `header` heads: those it reaches that reach it
/// back, which are its cycle's.
fn region_with_limits(
    body: &Body,
    loops: &Loops,
    header: BlockId,
    max_blocks: usize,
    max_stmts: usize,
) -> Option<Vec<BlockId>> {
    let predecessors = &loops.predecessors;
    let members = &loops.cycles[*loops.cycle_of.get(&header)?];
    if members.len() > max_blocks { return None; }
    let forward: HashSet<BlockId> = members.iter().copied().collect();
    if forward.contains(&ENTRY) { return None; }
    let mut external = false;
    let mut statements = 0;
    for &id in &forward {
        let block = &body.blocks[id as usize];
        if block.catches || matches!(block.term, Term::Await { .. } | Term::Yield { .. } | Term::Park) {
            return None;
        }
        statements += block.stmts.len();
        if statements > max_stmts { return None; }
        if let Some(previous) = predecessors.get(&id) {
            for from in previous {
                if !forward.contains(from) {
                    if id != header { return None; }
                    external = true;
                }
            }
        }
    }
    if !external { return None; }
    let mut blocks: Vec<_> = forward.into_iter().collect();
    blocks.sort_unstable();
    Some(blocks)
}

fn region(body: &Body, loops: &Loops, header: BlockId) -> Option<Vec<BlockId>> {
    region_with_limits(body, loops, header, 32, 128)
}

fn candidate(body: &Body, header: BlockId, blocks: &[BlockId], writes: &[usize], uninitialised: &HashSet<LocalId>) -> Option<Candidate> {
    let block = &body.blocks[header as usize];
    let Term::If { cond: Operand::Copy(Place::Local(cond)), .. } = &block.term else { return None; };
    if writes[*cond as usize] != 1 || !primitive(body, *cond, &Ty::Bool) { return None; }
    let (statement, op, left, right) = block.stmts.iter().enumerate().find_map(|(index, stmt)| {
        if let StmtKind::Assign(Place::Local(to), RValue::Binary(op @ (BinOp::BitOr | BinOp::BitAnd), a, b)) = &stmt.kind
            && to == cond
        { Some((index, *op, a, b)) } else { None }
    })?;
    let mut changed = HashSet::default();
    for &id in blocks {
        let block = &body.blocks[id as usize];
        for stmt in &block.stmts {
            if let Some(local) = crate::mir::statement_effects(&stmt.kind).1 { changed.insert(local); }
            if let StmtKind::StorageLive(local) | StmtKind::StorageDead(local) = stmt.kind { changed.insert(local); }
        }
        if let Some(local) = crate::mir::terminator_writes(&block.term) { changed.insert(local); }
    }
    let invariant_operand = |operand: &Operand| match operand {
        Operand::Const(Const::Int(_) | Const::F64(_)) => true,
        Operand::Copy(Place::Local(local)) => primitive(body, *local, &Ty::Num)
            && !changed.contains(local) && !uninitialised.contains(local),
        _ => false,
    };
    for (invariant, varying) in [(left, right), (right, left)] {
        let Operand::Copy(Place::Local(local)) = invariant else { continue; };
        let Operand::Copy(Place::Local(other)) = varying else { continue; };
        if writes[*local as usize] != 1 || !primitive(body, *local, &Ty::Bool)
            || !primitive(body, *other, &Ty::Bool)
        { continue; }
        for stmt in &block.stmts[..statement] {
            if let StmtKind::Assign(Place::Local(to), rv @ RValue::Binary(comparison, a, b)) = &stmt.kind
                && to == local
                && matches!(comparison, BinOp::Eq | BinOp::Ne | BinOp::Lt | BinOp::Le | BinOp::Gt | BinOp::Ge)
                && invariant_operand(a) && invariant_operand(b)
            {
                return Some(Candidate { statement, invariant: rv.clone(), varying: varying.clone(), op });
            }
        }
    }
    None
}

fn specialise(block: &mut Block, candidate: &Candidate, invariant: bool) {
    let constant = match candidate.op {
        BinOp::BitOr if invariant => Some(true),
        BinOp::BitAnd if !invariant => Some(false),
        _ => None,
    };
    let StmtKind::Assign(_, rv) = &mut block.stmts[candidate.statement].kind else { unreachable!() };
    *rv = RValue::Use(constant.map_or_else(|| candidate.varying.clone(), |value| Operand::Const(Const::Bool(value))));
    if let Some(value) = constant {
        let Term::If { then, else_, .. } = block.term else { unreachable!() };
        block.term = Term::Goto(if value { then } else { else_ });
    }
}

pub(super) fn run(body: &mut Body) {
    if body.blocks.is_empty() || body.is_async || body.is_generator || body.coroutine.is_some() { return; }
    let count = body.blocks.len();
    let reachable: HashSet<_> = body.rpo().into_iter().collect();
    let uninitialised = uninitialised_reads(body);
    let mut writes = vec![0; body.locals.len()];
    for block in &body.blocks {
        for stmt in &block.stmts {
            if let Some(local) = crate::mir::statement_effects(&stmt.kind).1 { writes[local as usize] += 1; }
        }
        if let Some(local) = crate::mir::terminator_writes(&block.term) { writes[local as usize] += 1; }
    }
    // A header off every cycle has no region, and asking `region` of each
    // branch in a long straight function was a walk of every block per branch.
    let mut loops = Loops::of(body);
    let mut processed = HashSet::default();
    for header in 0..count as BlockId {
        if !reachable.contains(&header) || processed.contains(&header) || !loops.cycle_of.contains_key(&header)
            || !matches!(body.blocks[header as usize].term, Term::If { .. })
        { continue; }
        let Some(blocks) = region(body, &loops, header) else { continue; };
        if blocks.iter().any(|id| *id as usize >= count || processed.contains(id)) { continue; }
        let Some(candidate) = candidate(body, header, &blocks, &writes, &uninitialised) else { continue; };
        let base = body.blocks.len() as BlockId;
        let copies: HashMap<_, _> = blocks.iter().enumerate().map(|(index, &id)| (id, base + index as BlockId)).collect();
        let mut cloned: Vec<_> = blocks.iter().map(|&id| body.blocks[id as usize].clone()).collect();
        for block in &mut cloned {
            for (&from, &to) in &copies { crate::mir::redirect(&mut block.term, from, to); }
        }
        specialise(&mut body.blocks[header as usize], &candidate, false);
        specialise(&mut cloned[(copies[&header] - base) as usize], &candidate, true);
        let preheader = base + cloned.len() as BlockId;
        for (index, block) in body.blocks.iter_mut().enumerate() {
            if !copies.contains_key(&(index as BlockId)) { crate::mir::redirect(&mut block.term, header, preheader); }
        }
        body.blocks.extend(cloned);
        let dispatch = body.new_block();
        debug_assert_eq!(dispatch, preheader);
        let local = body.new_temp(Ty::Bool, Repr::Int);
        let span = body.blocks[header as usize].span;
        body.blocks[dispatch as usize] = Block {
            stmts: vec![Stmt::new(StmtKind::Assign(Place::Local(local), candidate.invariant), span)],
            term: Term::If { cond: Operand::Copy(Place::Local(local)), then: copies[&header], else_: header },
            span,
            catches: false,
            unlikely: false,
        };
        processed.extend(blocks);
        loops = Loops::of(body);
    }
}

/// A loop reading `a[x & mask]` asks once, before it starts, whether the
/// array is longer than the mask. `x & mask` is never negative and never past
/// the mask, so where it is, every index the loop can make is in range and a
/// copy of the loop with each test of that index answered runs instead. Only
/// a copy that cannot change the array's length qualifies, which is a copy
/// with no call left in it: a store at the masked index grows the array only
/// through the call its own answered test now skips.
pub(super) fn masked(body: &mut Body) {
    if body.blocks.is_empty() || body.is_async || body.is_generator || body.coroutine.is_some() { return; }
    let count = body.blocks.len();
    let reachable: HashSet<_> = body.rpo().into_iter().collect();
    let mut loops = Loops::of(body);
    let mut processed = HashSet::default();
    for header in 0..count as BlockId {
        if !reachable.contains(&header) || processed.contains(&header) || !loops.cycle_of.contains_key(&header) { continue; }
        let Some(blocks) = region(body, &loops, header) else { continue; };
        if blocks.iter().any(|id| *id as usize >= count || processed.contains(id)) { continue; }
        let Some(found) = masked_checks(body, header, &blocks) else { continue; };
        version(body, header, &blocks, found);
        processed.extend(blocks);
        loops = Loops::of(body);
    }
}

struct Masked {
    /// The tests the copy passes: each is the upper or the lower bound of an
    /// index `x & mask`.
    checks: Vec<BlockId>,
    array: Operand,
    mask: i64,
}

/// Whether evaluating this can change an array's length: a call can, through
/// any alias it holds, unless the runtime says it reads nothing.
fn quiet(rv: &RValue) -> bool {
    match rv {
        RValue::Call { func: Callee::Runtime(name), .. } => {
            crate::rt::find(name).is_some_and(|r| r.flags.has(crate::rt::Flag::PURE))
        }
        RValue::Call { func: Callee::Native(sig), .. } => {
            sig.flags.has(crate::ty::NativeFlags::PURE)
                || sig.flags.has(crate::ty::NativeFlags::READONLY)
        }
        RValue::Call { func: Callee::Intrinsic(..), .. } => true,
        // An allocation touches no array but its own; a constructor is a call.
        RValue::New { ctor, .. } => !ctor,
        RValue::Call { .. } | RValue::NapiFrom(_) | RValue::NapiInto(_) | RValue::NapiCall(_)
        | RValue::NapiNew(_) | RValue::NapiExports(_) => false,
        _ => true,
    }
}

type Definitions<'b> = HashMap<LocalId, Option<&'b RValue>>;

/// The mask of an index that is `x & mask` for a whole number the 32-bit
/// form of which is not negative, through the truncations `&` is lowered to.
fn mask_of(index: &Operand, defs: &Definitions<'_>, depth: u32) -> Option<i64> {
    let Operand::Copy(Place::Local(l)) = index else { return None; };
    match defs.get(l)? {
        Some(RValue::Unary(UnOp::Trunc32, inner)) if depth < 4 => mask_of(inner, defs, depth + 1),
        Some(RValue::Binary(BinOp::BitAnd, a, b)) => [a, b].into_iter().find_map(|o| constant_of(o, defs, 0)),
        _ => None,
    }
}

fn constant_of(operand: &Operand, defs: &Definitions<'_>, depth: u32) -> Option<i64> {
    let value = match operand {
        Operand::Const(Const::Int(n)) => *n,
        Operand::Copy(Place::Local(l)) if depth < 4 => match defs.get(l)? {
            Some(RValue::Use(inner)) => constant_of(inner, defs, depth + 1)?,
            Some(RValue::Unary(UnOp::Trunc32, inner)) => i64::from(constant_of(inner, defs, depth + 1)? as i32),
            _ => return None,
        },
        _ => return None,
    };
    (0..=i64::from(i32::MAX)).contains(&value).then_some(value)
}

/// What the loop's array is before the loop starts: a local or a module
/// binding nothing in the loop writes, reached through the copies the loop
/// makes of it.
fn invariant(array: &Operand, defs: &Definitions<'_>, globals: &HashSet<String>, depth: u32) -> Option<Operand> {
    match array {
        Operand::Copy(Place::Global(g)) if !globals.contains(g) => Some(array.clone()),
        Operand::Copy(Place::Local(l)) => match defs.get(l) {
            None => Some(array.clone()),
            Some(Some(RValue::Use(inner))) if depth < 4 => invariant(inner, defs, globals, depth + 1),
            Some(Some(RValue::Load(place @ Place::Global(_)))) => {
                invariant(&Operand::Copy(place.clone()), defs, globals, depth + 1)
            }
            _ => None,
        },
        _ => None,
    }
}

fn masked_checks(body: &Body, header: BlockId, blocks: &[BlockId]) -> Option<Masked> {
    let mut defs: Definitions<'_> = HashMap::default();
    let mut globals = HashSet::default();
    for &id in blocks {
        let block = &body.blocks[id as usize];
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::Assign(Place::Local(l), rv) => {
                    defs.entry(*l).and_modify(|d| *d = None).or_insert(Some(rv));
                }
                StmtKind::Assign(Place::Global(g), _) => {
                    globals.insert(g.clone());
                }
                StmtKind::Assign(Place::Cell(_), _) => return None,
                _ => {}
            }
        }
        if matches!(block.term, Term::Await { .. } | Term::Yield { .. } | Term::Park) {
            return None;
        }
        if let Some(l) = crate::mir::terminator_writes(&block.term) {
            defs.insert(l, None);
        }
    }
    let mut found: Option<(Operand, i64)> = None;
    let mut checks = Vec::new();
    for &id in blocks {
        // Whatever the other arm does, trapping under `--unchecked-index` or
        // answering `undefined` otherwise, the copy never takes it.
        let Term::If { cond: Operand::Copy(Place::Local(c)), .. } = &body.blocks[id as usize].term else {
            continue;
        };
        if in_range(*c, &defs, &globals, &mut found, 0) {
            checks.push(id);
        }
    }
    let (array, mask) = found?;
    // What the copy can reach once its tests are answered has to leave the
    // length alone; what only an answered test's other arm reached, the call
    // that grows an array for a store past its end among them, is not in it.
    let inside: HashSet<BlockId> = blocks.iter().copied().collect();
    let mut reached = HashSet::default();
    let mut work = vec![header];
    while let Some(id) = work.pop() {
        if !inside.contains(&id) || !reached.insert(id) { continue; }
        let block = &body.blocks[id as usize];
        for stmt in &block.stmts {
            if let StmtKind::Assign(_, rv) | StmtKind::Eval(rv) = &stmt.kind
                && !quiet(rv)
            {
                return None;
            }
        }
        match &block.term {
            Term::Call { .. } | Term::Throw { .. } => return None,
            Term::If { then, .. } if checks.contains(&id) => work.push(*then),
            term => work.extend(term.successors()),
        }
    }
    Some(Masked { checks, array, mask })
}

/// Whether a test is true of every index `x & mask` once the array is longer
/// than the mask: the index's upper bound against that array's length, its
/// lower bound against zero, or both at once, which is how a read that may
/// answer `undefined` is written. The first upper bound settles which array
/// and mask the copy is for, and an upper bound on any other is not one.
fn in_range(
    test: LocalId,
    defs: &Definitions<'_>,
    globals: &HashSet<String>,
    found: &mut Option<(Operand, i64)>,
    depth: u32,
) -> bool {
    match defs.get(&test) {
        Some(Some(RValue::Binary(BinOp::Lt, index, Operand::Copy(Place::Local(len))))) => {
            let Some(mask) = mask_of(index, defs, 0) else { return false };
            let Some(Some(RValue::Len(array))) = defs.get(len) else { return false };
            let Some(array) = invariant(array, defs, globals, 0) else { return false };
            match found {
                Some(known) => *known == (array, mask),
                None => {
                    *found = Some((array, mask));
                    true
                }
            }
        }
        Some(Some(RValue::Binary(BinOp::Ge, index, Operand::Const(Const::Int(0))))) => mask_of(index, defs, 0).is_some(),
        Some(Some(RValue::Binary(BinOp::BitAnd, Operand::Copy(Place::Local(a)), Operand::Copy(Place::Local(b)))))
            if depth < 4 =>
        {
            let before = found.clone();
            let both = in_range(*a, defs, globals, found, depth + 1) && in_range(*b, defs, globals, found, depth + 1);
            if !both {
                *found = before;
            }
            both
        }
        _ => false,
    }
}

fn version(body: &mut Body, header: BlockId, blocks: &[BlockId], found: Masked) {
    let base = body.blocks.len() as BlockId;
    let copies: HashMap<_, _> = blocks.iter().enumerate().map(|(index, &id)| (id, base + index as BlockId)).collect();
    let mut cloned: Vec<_> = blocks.iter().map(|&id| body.blocks[id as usize].clone()).collect();
    for block in &mut cloned {
        for (&from, &to) in &copies { crate::mir::redirect(&mut block.term, from, to); }
    }
    for check in &found.checks {
        let block = &mut cloned[(copies[check] - base) as usize];
        let Term::If { then, .. } = block.term else { unreachable!("a check is a branch") };
        block.term = Term::Goto(then);
    }
    // The array may not be there yet, a module binding a function reads
    // before the module has run to it, so its length is asked only once it is.
    let present = base + cloned.len() as BlockId;
    let long = present + 1;
    for (index, block) in body.blocks.iter_mut().enumerate() {
        if !copies.contains_key(&(index as BlockId)) { crate::mir::redirect(&mut block.term, header, present); }
    }
    body.blocks.extend(cloned);
    let span = body.blocks[header as usize].span;
    let there = body.new_temp(Ty::Bool, Repr::Int);
    let len = body.new_temp(Ty::Num, Repr::Int);
    let holds = body.new_temp(Ty::Bool, Repr::Int);
    let assign = |to: LocalId, rv: RValue| Stmt::new(StmtKind::Assign(Place::Local(to), rv), span);
    body.blocks.push(Block {
        stmts: vec![assign(there, RValue::Binary(BinOp::Ne, found.array.clone(), Operand::Const(Const::Null)))],
        term: Term::If { cond: Operand::Copy(Place::Local(there)), then: long, else_: header },
        span,
        catches: false,
        unlikely: false,
    });
    body.blocks.push(Block {
        stmts: vec![
            assign(len, RValue::Len(found.array)),
            assign(holds, RValue::Binary(BinOp::Lt, Operand::Const(Const::Int(found.mask)), Operand::Copy(Place::Local(len)))),
        ],
        term: Term::If { cond: Operand::Copy(Place::Local(holds)), then: copies[&header], else_: header },
        span,
        catches: false,
        unlikely: false,
    });
}

const CLOSURE_GUARD_MAX_BLOCKS: usize = 48;
const CLOSURE_GUARD_MAX_STMTS: usize = 160;
const MAX_CLOSURE_GUARDS_PER_LOOP: usize = 2;

#[derive(Clone, PartialEq, Eq)]
enum GuardSource {
    /// Loop-invariant closure local (param or defined outside the loop).
    Direct(LocalId),
    /// Closure loaded inside the loop from a loop-invariant env pointer.
    FromInvariantEnv {
        env_local: LocalId,
        env_shape: u32,
        slot: u32,
        clo_ty: Ty,
        clo_repr: Repr,
    },
    /// Closure loaded inside the loop via `outer_clo -> env -> slot`.
    FromClosureEnv {
        outer_clo: LocalId,
        env_shape: u32,
        slot: u32,
        clo_ty: Ty,
        clo_repr: Repr,
    },
}

impl GuardSource {
    fn priority(&self) -> u8 {
        match self {
            GuardSource::Direct(_) => 0,
            GuardSource::FromInvariantEnv { .. } => 1,
            GuardSource::FromClosureEnv { .. } => 2,
        }
    }
}

struct ClosureGuard {
    source: GuardSource,
    target: String,
    branches: Vec<(BlockId, BinOp)>,
}

fn block_has_fnref_cmp(block: &Block) -> bool {
    block.stmts.iter().any(|st| {
        matches!(
            &st.kind,
            StmtKind::Assign(
                Place::Local(_),
                RValue::Binary(BinOp::Eq | BinOp::Ne, Operand::Const(Const::FnRef(_)), _)
                    | RValue::Binary(BinOp::Eq | BinOp::Ne, _, Operand::Const(Const::FnRef(_))),
            )
        )
    })
}

fn is_already_guard_fallback(
    body: &Body,
    loops: &Loops,
    header: BlockId,
    blocks: &[BlockId],
) -> bool {
    let inside: HashSet<BlockId> = blocks.iter().copied().collect();
    let Some(preds) = loops.predecessors.get(&header) else {
        return false;
    };
    preds.iter().any(|&p| {
        !inside.contains(&p)
            && matches!(body.blocks[p as usize].term, Term::If { else_, .. } if else_ == header)
            && block_has_fnref_cmp(&body.blocks[p as usize])
    })
}

fn preceding_guard_depth(
    body: &Body,
    loops: &Loops,
    header: BlockId,
    blocks: &[BlockId],
) -> usize {
    let inside: HashSet<BlockId> = blocks.iter().copied().collect();
    let mut depth = 0usize;
    let mut cur = header;
    let mut seen = HashSet::default();
    seen.insert(cur);
    for _ in 0..16 {
        let Some(preds) = loops.predecessors.get(&cur) else {
            break;
        };
        let ext: Vec<BlockId> = preds.iter().copied().filter(|p| !inside.contains(p)).collect();
        if ext.len() != 1 {
            break;
        }
        let p = ext[0];
        if !seen.insert(p) {
            break;
        }
        if matches!(body.blocks[p as usize].term, Term::If { then, .. } if then == cur)
            && block_has_fnref_cmp(&body.blocks[p as usize])
        {
            depth += 1;
        }
        cur = p;
    }
    depth
}

fn peel_loop_op(mut op: Operand, loop_defs: &Definitions<'_>) -> Operand {
    for _ in 0..6 {
        let (Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = &op else {
            break;
        };
        match loop_defs.get(l) {
            Some(Some(RValue::Use(inner))) => op = inner.clone(),
            Some(Some(RValue::Load(Place::Local(src)))) => {
                op = Operand::Copy(Place::Local(*src));
            }
            _ => break,
        }
    }
    op
}

fn peel_loop_local(mut l: LocalId, loop_defs: &Definitions<'_>) -> LocalId {
    for _ in 0..6 {
        match loop_defs.get(&l) {
            Some(Some(RValue::Use(
                Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
            )))
            | Some(Some(RValue::Load(Place::Local(src)))) => l = *src,
            _ => break,
        }
    }
    l
}

fn find_closure_guard(
    body: &Body,
    blocks: &[BlockId],
    uninitialised: &HashSet<LocalId>,
) -> Option<ClosureGuard> {
    let mut changed = HashSet::default();
    let mut loop_defs: Definitions<'_> = HashMap::default();
    let mut written_env_slots: HashSet<(u32, u32)> = HashSet::default();
    for &id in blocks {
        let block = &body.blocks[id as usize];
        for stmt in &block.stmts {
            if let Some(l) = crate::mir::statement_effects(&stmt.kind).1 {
                changed.insert(l);
            }
            match &stmt.kind {
                StmtKind::Assign(Place::Local(l), rv) => {
                    loop_defs.entry(*l).and_modify(|d| *d = None).or_insert(Some(rv));
                }
                StmtKind::Assign(Place::Field { owner: FieldOwner::Env(es), index, .. }, _) => {
                    written_env_slots.insert((*es, *index));
                }
                StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => {
                    changed.insert(*l);
                }
                _ => {}
            }
        }
        if let Some(l) = crate::mir::terminator_writes(&block.term) {
            changed.insert(l);
            loop_defs.insert(l, None);
        }
        if let Term::Call {
            dest: Some(Place::Field { owner: FieldOwner::Env(es), index, .. }),
            ..
        }
        | Term::Await {
            dest: Some(Place::Field { owner: FieldOwner::Env(es), index, .. }),
            ..
        } = &block.term
        {
            written_env_slots.insert((*es, *index));
        }
    }

    let is_invariant_fn = |l: LocalId| -> bool {
        if changed.contains(&l) || uninitialised.contains(&l) {
            return false;
        }
        let d = &body.locals[l as usize];
        !d.boxed && !d.cell && matches!(d.ty.inner(), Ty::Fn(_)) && d.ty.ll_repr(d.repr) == "ptr"
    };
    let is_invariant_env = |l: LocalId, es: u32| -> bool {
        if changed.contains(&l) || uninitialised.contains(&l) {
            return false;
        }
        let d = &body.locals[l as usize];
        if d.boxed || d.cell || d.ty.ll_repr(d.repr) != "ptr" {
            return false;
        }
        (l == 0 && body.env_shape == Some(es)) || d.borrows.is_some()
    };

    let mut found: Vec<(BlockId, BinOp, GuardSource, String)> = Vec::new();
    let mut direct_guarded: HashSet<LocalId> = HashSet::default();

    for &bb in blocks {
        let Term::If { cond, then, else_ } = &body.blocks[bb as usize].term else {
            continue;
        };
        if then == else_ {
            continue;
        }
        let (Operand::Copy(Place::Local(cond_l)) | Operand::Move(Place::Local(cond_l))) =
            peel_loop_op(cond.clone(), &loop_defs)
        else {
            continue;
        };
        let Some(Some(RValue::Binary(op @ (BinOp::Eq | BinOp::Ne), lhs, rhs))) =
            loop_defs.get(&cond_l)
        else {
            continue;
        };
        let l_op = peel_loop_op(lhs.clone(), &loop_defs);
        let r_op = peel_loop_op(rhs.clone(), &loop_defs);
        let (code_l, target) = match (&l_op, &r_op) {
            (
                Operand::Copy(Place::Local(c)) | Operand::Move(Place::Local(c)),
                Operand::Const(Const::FnRef(t)),
            )
            | (
                Operand::Const(Const::FnRef(t)),
                Operand::Copy(Place::Local(c)) | Operand::Move(Place::Local(c)),
            ) => (*c, t.clone()),
            _ => continue,
        };
        let Some(Some(RValue::Load(Place::Field {
            base: clo_l,
            index: 0,
            owner: FieldOwner::Closure,
        }))) = loop_defs.get(&code_l)
        else {
            continue;
        };
        let base_clo = peel_loop_local(*clo_l, &loop_defs);
        let source = if is_invariant_fn(base_clo) {
            direct_guarded.insert(base_clo);
            GuardSource::Direct(base_clo)
        } else if let Some(Some(RValue::Load(Place::Field {
            base: env_l,
            index: slot,
            owner: FieldOwner::Env(es),
        }))) = loop_defs.get(&base_clo)
        {
            let cd = &body.locals[base_clo as usize];
            if cd.boxed
                || cd.cell
                || !matches!(cd.ty.inner(), Ty::Fn(_))
                || cd.ty.ll_repr(cd.repr) != "ptr"
                || written_env_slots.contains(&(*es, *slot))
            {
                continue;
            }
            let base_env = peel_loop_local(*env_l, &loop_defs);
            if is_invariant_env(base_env, *es) {
                GuardSource::FromInvariantEnv {
                    env_local: base_env,
                    env_shape: *es,
                    slot: *slot,
                    clo_ty: cd.ty.clone(),
                    clo_repr: cd.repr,
                }
            } else if let Some(Some(RValue::Load(Place::Field {
                base: outer_l,
                index: 1,
                owner: FieldOwner::Closure,
            }))) = loop_defs.get(&base_env)
            {
                let base_outer = peel_loop_local(*outer_l, &loop_defs);
                if !is_invariant_fn(base_outer) {
                    continue;
                }
                GuardSource::FromClosureEnv {
                    outer_clo: base_outer,
                    env_shape: *es,
                    slot: *slot,
                    clo_ty: cd.ty.clone(),
                    clo_repr: cd.repr,
                }
            } else {
                continue;
            }
        } else {
            continue;
        };
        found.push((bb, *op, source, target));
    }

    // Never hoist an env-slot load off `outer_clo` while `outer_clo` itself
    // still has an un-folded `FnRef` guard inside this loop (otherwise `outer_clo`
    // could be a different closure with an incompatible env layout).
    found.retain(|(_, _, src, _)| {
        !matches!(src, GuardSource::FromClosureEnv { outer_clo, .. } if direct_guarded.contains(outer_clo))
    });

    let best_idx = found
        .iter()
        .enumerate()
        .min_by_key(|(idx, (_, _, src, _))| (src.priority(), *idx))
        .map(|(idx, _)| idx)?;
    let (_, _, best_source, best_target) = found[best_idx].clone();
    let branches: Vec<(BlockId, BinOp)> = found
        .into_iter()
        .filter(|(_, _, src, tgt)| *src == best_source && *tgt == best_target)
        .map(|(bb, op, _, _)| (bb, op))
        .collect();
    Some(ClosureGuard { source: best_source, target: best_target, branches })
}

fn nonnull_ptr_stmts(
    body: &mut Body,
    ptr_local: LocalId,
    span: oxc_span::Span,
) -> (Vec<Stmt>, LocalId) {
    let nz = body.new_temp(Ty::Bool, Repr::Int);
    let nn = body.new_temp(Ty::Bool, Repr::Int);
    let ok = body.new_temp(Ty::Bool, Repr::Int);
    let stmts = vec![
        Stmt::new(
            StmtKind::Assign(
                Place::Local(nz),
                RValue::Binary(BinOp::Ne, Operand::Copy(Place::Local(ptr_local)), Operand::Const(Const::Undef)),
            ),
            span,
        ),
        Stmt::new(
            StmtKind::Assign(
                Place::Local(nn),
                RValue::Binary(BinOp::Ne, Operand::Copy(Place::Local(ptr_local)), Operand::Const(Const::Null)),
            ),
            span,
        ),
        Stmt::new(
            StmtKind::Assign(
                Place::Local(ok),
                RValue::Binary(BinOp::BitAnd, Operand::Copy(Place::Local(nz)), Operand::Copy(Place::Local(nn))),
            ),
            span,
        ),
    ];
    (stmts, ok)
}

fn unswitch_closure_guard(
    body: &mut Body,
    header: BlockId,
    blocks: &[BlockId],
    guard: &ClosureGuard,
) -> BlockId {
    let base = body.blocks.len() as BlockId;
    let copies: HashMap<BlockId, BlockId> = blocks
        .iter()
        .enumerate()
        .map(|(index, &id)| (id, base + index as BlockId))
        .collect();
    let fast_header = copies[&header];
    let mut cloned: Vec<_> = blocks.iter().map(|&id| body.blocks[id as usize].clone()).collect();
    for block in &mut cloned {
        for (&from, &to) in &copies {
            crate::mir::redirect(&mut block.term, from, to);
        }
    }
    for &(check_bb, op) in &guard.branches {
        let block = &mut cloned[(copies[&check_bb] - base) as usize];
        let Term::If { then, else_, .. } = block.term else {
            unreachable!("closure guard must terminate in Term::If");
        };
        block.term = Term::Goto(if op == BinOp::Eq { then } else { else_ });
    }

    let preheader = base + cloned.len() as BlockId;
    for (index, block) in body.blocks.iter_mut().enumerate() {
        if !copies.contains_key(&(index as BlockId)) {
            crate::mir::redirect(&mut block.term, header, preheader);
        }
    }
    let span = body.blocks[header as usize].span;
    body.blocks.extend(cloned);
    debug_assert_eq!(body.blocks.len() as BlockId, preheader);

    let push_code_check = |body: &mut Body, clo_local: LocalId| {
        let code = body.new_temp(Ty::Undef, Repr::F64);
        let matches = body.new_temp(Ty::Bool, Repr::Int);
        body.blocks.push(Block {
            stmts: vec![
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(code),
                        RValue::Load(Place::Field {
                            base: clo_local,
                            index: 0,
                            owner: FieldOwner::Closure,
                        }),
                    ),
                    span,
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(matches),
                        RValue::Binary(
                            BinOp::Eq,
                            Operand::Copy(Place::Local(code)),
                            Operand::Const(Const::FnRef(guard.target.clone())),
                        ),
                    ),
                    span,
                ),
            ],
            term: Term::If {
                cond: Operand::Copy(Place::Local(matches)),
                then: fast_header,
                else_: header,
            },
            span,
            catches: false,
            unlikely: false,
        });
    };

    match &guard.source {
        GuardSource::Direct(clo) => {
            let b_code = preheader + 1;
            let (stmts, ok) = nonnull_ptr_stmts(body, *clo, span);
            body.blocks.push(Block {
                stmts,
                term: Term::If { cond: Operand::Copy(Place::Local(ok)), then: b_code, else_: header },
                span,
                catches: false,
                unlikely: false,
            });
            push_code_check(body, *clo);
        }
        GuardSource::FromInvariantEnv { env_local, env_shape, slot, clo_ty, clo_repr } => {
            let b_load_clo = preheader + 1;
            let b_code = preheader + 2;
            let (env_stmts, env_ok) = nonnull_ptr_stmts(body, *env_local, span);
            body.blocks.push(Block {
                stmts: env_stmts,
                term: Term::If {
                    cond: Operand::Copy(Place::Local(env_ok)),
                    then: b_load_clo,
                    else_: header,
                },
                span,
                catches: false,
                unlikely: false,
            });
            let clo_tmp = body.new_temp(clo_ty.clone(), *clo_repr);
            let mut clo_stmts = vec![Stmt::new(
                StmtKind::Assign(
                    Place::Local(clo_tmp),
                    RValue::Load(Place::Field {
                        base: *env_local,
                        index: *slot,
                        owner: FieldOwner::Env(*env_shape),
                    }),
                ),
                span,
            )];
            let (check_stmts, clo_ok) = nonnull_ptr_stmts(body, clo_tmp, span);
            clo_stmts.extend(check_stmts);
            body.blocks.push(Block {
                stmts: clo_stmts,
                term: Term::If {
                    cond: Operand::Copy(Place::Local(clo_ok)),
                    then: b_code,
                    else_: header,
                },
                span,
                catches: false,
                unlikely: false,
            });
            push_code_check(body, clo_tmp);
        }
        GuardSource::FromClosureEnv { outer_clo, env_shape, slot, clo_ty, clo_repr } => {
            let b_load_env = preheader + 1;
            let b_load_clo = preheader + 2;
            let b_code = preheader + 3;
            let (outer_stmts, outer_ok) = nonnull_ptr_stmts(body, *outer_clo, span);
            body.blocks.push(Block {
                stmts: outer_stmts,
                term: Term::If {
                    cond: Operand::Copy(Place::Local(outer_ok)),
                    then: b_load_env,
                    else_: header,
                },
                span,
                catches: false,
                unlikely: false,
            });
            let env_tmp = body.new_temp(Ty::Undef, Repr::F64);
            body.locals[env_tmp as usize].borrows = Some(*outer_clo);
            let mut env_stmts = vec![Stmt::new(
                StmtKind::Assign(
                    Place::Local(env_tmp),
                    RValue::Load(Place::Field {
                        base: *outer_clo,
                        index: 1,
                        owner: FieldOwner::Closure,
                    }),
                ),
                span,
            )];
            let (env_check, env_ok) = nonnull_ptr_stmts(body, env_tmp, span);
            env_stmts.extend(env_check);
            body.blocks.push(Block {
                stmts: env_stmts,
                term: Term::If {
                    cond: Operand::Copy(Place::Local(env_ok)),
                    then: b_load_clo,
                    else_: header,
                },
                span,
                catches: false,
                unlikely: false,
            });
            let clo_tmp = body.new_temp(clo_ty.clone(), *clo_repr);
            let mut clo_stmts = vec![Stmt::new(
                StmtKind::Assign(
                    Place::Local(clo_tmp),
                    RValue::Load(Place::Field {
                        base: env_tmp,
                        index: *slot,
                        owner: FieldOwner::Env(*env_shape),
                    }),
                ),
                span,
            )];
            let (clo_check, clo_ok) = nonnull_ptr_stmts(body, clo_tmp, span);
            clo_stmts.extend(clo_check);
            body.blocks.push(Block {
                stmts: clo_stmts,
                term: Term::If {
                    cond: Operand::Copy(Place::Local(clo_ok)),
                    then: b_code,
                    else_: header,
                },
                span,
                catches: false,
                unlikely: false,
            });
            push_code_check(body, clo_tmp);
        }
    }

    fast_header
}

/// Hoist loop-invariant closure `code == @target` devirt guards out of hot
/// loops into a preheader, versioning a fast copy of the loop with the guard
/// folded directly to the matching arm and keeping the original loop as the
/// fallback. Caps at 2 hoisted guards per loop (linear chain of at most 3 loop
/// copies) so nested inlined callbacks (e.g. `Array.map` calling an inlined
/// `Stream.map` lambda whose env holds the user's callback) both hoist cleanly.
pub(super) fn closure_guards(body: &mut Body) -> usize {
    if body.blocks.is_empty() || body.is_async || body.is_generator || body.coroutine.is_some() {
        return 0;
    }
    if !body.blocks.iter().any(block_has_fnref_cmp) {
        return 0;
    }
    let count = body.blocks.len();
    let reachable: HashSet<_> = body.rpo().into_iter().collect();
    let mut pads = crate::mir::pad_blocks(body);
    let mut uninitialised = uninitialised_reads(body);
    let mut loops = Loops::of(body);
    let mut processed = HashSet::default();
    let mut total = 0usize;

    for orig_header in 0..count as BlockId {
        if !reachable.contains(&orig_header)
            || processed.contains(&orig_header)
            || pads.contains(&orig_header)
            || !loops.cycle_of.contains_key(&orig_header)
        {
            continue;
        }
        let Some(orig_blocks) = region_with_limits(
            body,
            &loops,
            orig_header,
            CLOSURE_GUARD_MAX_BLOCKS,
            CLOSURE_GUARD_MAX_STMTS,
        ) else {
            continue;
        };
        if orig_blocks.iter().any(|id| *id as usize >= count || processed.contains(id)) {
            continue;
        }
        if is_already_guard_fallback(body, &loops, orig_header, &orig_blocks) {
            processed.extend(orig_blocks);
            continue;
        }
        let existing_depth = preceding_guard_depth(body, &loops, orig_header, &orig_blocks);
        if existing_depth >= MAX_CLOSURE_GUARDS_PER_LOOP {
            processed.extend(orig_blocks);
            continue;
        }
        processed.extend(&orig_blocks);

        let mut cur_header = orig_header;
        let mut cur_blocks = orig_blocks;
        for step in existing_depth..MAX_CLOSURE_GUARDS_PER_LOOP {
            let Some(guard) = find_closure_guard(body, &cur_blocks, &uninitialised) else {
                break;
            };
            let fast_header = unswitch_closure_guard(body, cur_header, &cur_blocks, &guard);
            crate::mir::clear_unreachable(body);
            total += 1;
            loops = Loops::of(body);
            pads = crate::mir::pad_blocks(body);
            uninitialised = uninitialised_reads(body);
            if step + 1 < MAX_CLOSURE_GUARDS_PER_LOOP && !pads.contains(&fast_header) {
                let Some(next_blocks) = region_with_limits(
                    body,
                    &loops,
                    fast_header,
                    CLOSURE_GUARD_MAX_BLOCKS,
                    CLOSURE_GUARD_MAX_STMTS,
                ) else {
                    break;
                };
                cur_header = fast_header;
                cur_blocks = next_blocks;
            } else {
                break;
            }
        }
    }
    total
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn local(id: LocalId) -> Operand { Operand::Copy(Place::Local(id)) }

    fn assign(body: &mut Body, block: BlockId, to: LocalId, value: RValue) {
        body.blocks[block as usize].stmts.push(Stmt::new(StmtKind::Assign(Place::Local(to), value), Default::default()));
    }

    fn example(op: BinOp) -> Body {
        let mut body = Body::new("Salama".into(), (Ty::Num, Repr::Int));
        let limit = body.new_local(Ty::Num, Repr::F64, None);
        let index = body.new_local(Ty::Num, Repr::Int, None);
        let varying = body.new_temp(Ty::Bool, Repr::Int);
        let invariant = body.new_temp(Ty::Bool, Repr::Int);
        let condition = body.new_temp(Ty::Bool, Repr::Int);
        body.params.push(limit);
        for _ in 0..4 { body.new_block(); }
        assign(&mut body, 0, index, RValue::Use(Operand::Const(Const::Int(0))));
        body.blocks[0].term = Term::Goto(1);
        assign(&mut body, 1, varying, RValue::Binary(BinOp::Lt, local(index), Operand::Const(Const::Int(3))));
        assign(&mut body, 1, invariant, RValue::Binary(BinOp::Gt, local(limit), Operand::Const(Const::F64(8.0_f64.to_bits()))));
        assign(&mut body, 1, condition, RValue::Binary(op, local(varying), local(invariant)));
        body.blocks[1].term = Term::If { cond: local(condition), then: 2, else_: 3 };
        assign(&mut body, 2, index, RValue::Binary(BinOp::Add, local(index), Operand::Const(Const::Int(1))));
        body.blocks[2].term = Term::Goto(1);
        body.blocks[3].term = Term::Return(Some(local(index)));
        body
    }

    #[test]
    fn specialises_boolean_versions_without_renaming_locals() {
        for op in [BinOp::BitOr, BinOp::BitAnd] {
            let mut body = example(op);
            run(&mut body);
            assert_eq!(body.blocks.len(), 7);
            assert_eq!(body.locals.len(), 6);
            assert!(matches!(body.blocks[0].term, Term::Goto(6)));
            assert!(matches!(body.blocks[6].term, Term::If { then: 4, else_: 1, .. }));
            assert!(matches!(body.blocks[2].term, Term::Goto(1)));
            assert!(matches!(body.blocks[5].term, Term::Goto(4)));
            assert!(matches!(body.blocks[1].stmts[1].kind, StmtKind::Assign(Place::Local(3), RValue::Binary(BinOp::Gt, ..))));
            assert!(matches!(body.blocks[4].stmts[1].kind, StmtKind::Assign(Place::Local(3), RValue::Binary(BinOp::Gt, ..))));
            if op == BinOp::BitOr {
                assert!(matches!(body.blocks[1].term, Term::If { then: 2, else_: 3, .. }));
                assert!(matches!(body.blocks[4].term, Term::Goto(5)));
            } else {
                assert!(matches!(body.blocks[1].term, Term::Goto(3)));
                assert!(matches!(body.blocks[4].term, Term::If { then: 5, else_: 3, .. }));
            }
        }
    }

    #[test]
    fn rejects_mutable_captured_uninitialised_and_multiple_entries() {
        for case in 0..5 {
            let mut body = example(BinOp::BitOr);
            match case {
                0 => assign(&mut body, 2, 0, RValue::Use(Operand::Const(Const::Int(1)))),
                1 => body.locals[0].boxed = true,
                2 => body.locals[0].cell = true,
                3 => body.params.clear(),
                _ => body.blocks[0].term = Term::If { cond: Operand::Const(Const::Bool(true)), then: 1, else_: 2 },
            }
            run(&mut body);
            assert_eq!(body.blocks.len(), 4);
        }
    }

    /// `for (i = 0; i < n; i++) a[i & mask]`, with the two bounds tests the
    /// builder writes around the read.
    fn masked_loop(mask: i64) -> Body {
        let mut body = Body::new("Salama".into(), (Ty::Num, Repr::Int));
        let array = body.new_local(Ty::Array(Arc::new(Ty::Num)), Repr::F64, None);
        let n = body.new_local(Ty::Num, Repr::Int, None);
        let i = body.new_local(Ty::Num, Repr::Int, None);
        let more = body.new_temp(Ty::Bool, Repr::Int);
        let index = body.new_temp(Ty::Num, Repr::Int);
        let len = body.new_temp(Ty::Num, Repr::Int);
        let below = body.new_temp(Ty::Bool, Repr::Int);
        let above = body.new_temp(Ty::Bool, Repr::Int);
        let element = body.new_temp(Ty::Num, Repr::Int);
        body.params.extend([array, n]);
        for _ in 0..7 { body.new_block(); }
        assign(&mut body, 0, i, RValue::Use(Operand::Const(Const::Int(0))));
        body.blocks[0].term = Term::Goto(1);
        assign(&mut body, 1, more, RValue::Binary(BinOp::Lt, local(i), local(n)));
        body.blocks[1].term = Term::If { cond: local(more), then: 2, else_: 6 };
        assign(&mut body, 2, index, RValue::Binary(BinOp::BitAnd, local(i), Operand::Const(Const::Int(mask))));
        assign(&mut body, 2, len, RValue::Len(local(array)));
        assign(&mut body, 2, below, RValue::Binary(BinOp::Lt, local(index), local(len)));
        assign(&mut body, 2, above, RValue::Binary(BinOp::Ge, local(index), Operand::Const(Const::Int(0))));
        body.blocks[2].term = Term::If { cond: local(above), then: 3, else_: 5 };
        body.blocks[3].term = Term::If { cond: local(below), then: 4, else_: 5 };
        assign(&mut body, 4, element, RValue::Load(Place::Index { base: array, index: Box::new(local(index)) }));
        assign(&mut body, 4, i, RValue::Binary(BinOp::Add, local(i), Operand::Const(Const::Int(1))));
        body.blocks[4].term = Term::Goto(1);
        body.blocks[5].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call { func: Callee::Runtime("ts_oob"), args: vec![local(index), local(len)] }),
            Default::default(),
        ));
        body.blocks[5].term = Term::Unreachable;
        body.blocks[6].term = Term::Return(Some(local(i)));
        body
    }

    #[test]
    fn versions_a_masked_read_on_the_array_holding_the_mask() {
        let mut body = masked_loop(7);
        masked(&mut body);
        assert_eq!(body.blocks.len(), 13);
        assert!(matches!(body.blocks[0].term, Term::Goto(11)));
        assert!(matches!(body.blocks[11].term, Term::If { then: 12, else_: 1, .. }));
        assert!(matches!(body.blocks[12].term, Term::If { then: 7, else_: 1, .. }));
        assert!(matches!(
            body.blocks[12].stmts[1].kind,
            StmtKind::Assign(_, RValue::Binary(BinOp::Lt, Operand::Const(Const::Int(7)), _))
        ));
        assert!(matches!(body.blocks[8].term, Term::Goto(9)));
        assert!(matches!(body.blocks[9].term, Term::Goto(10)));
        assert!(matches!(body.blocks[10].term, Term::Goto(7)));
        assert!(matches!(body.blocks[2].term, Term::If { then: 3, else_: 5, .. }));
        assert!(matches!(body.blocks[3].term, Term::If { then: 4, else_: 5, .. }));
    }

    #[test]
    fn versions_a_masked_store_whose_growth_only_the_answered_test_reached() {
        let mut body = masked_loop(7);
        let grow = body.new_block();
        body.blocks[3].term = Term::If { cond: local(6), then: 4, else_: grow };
        body.blocks[grow as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call { func: Callee::Runtime("ts_array_ensure"), args: vec![local(0), local(4)] }),
            Default::default(),
        ));
        body.blocks[grow as usize].term = Term::Goto(4);
        body.blocks[4].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Index { base: 0, index: Box::new(local(4)) }, RValue::Use(local(8))),
            Default::default(),
        ));
        masked(&mut body);
        assert_eq!(body.blocks.len(), 8 + 5 + 2);
    }

    #[test]
    fn keeps_the_test_where_the_length_may_change_or_the_mask_is_negative() {
        for case in 0..4 {
            let mut body = if case == 0 { masked_loop(-1) } else { masked_loop(7) };
            match case {
                1 => body.blocks[4].stmts.push(Stmt::new(
                    StmtKind::Eval(RValue::Call { func: Callee::Runtime("ts_array_ensure"), args: vec![local(0), local(2)] }),
                    Default::default(),
                )),
                2 => body.blocks[4].term = Term::Call {
                    func: Callee::Static("Salama".into()), args: vec![local(0)], dest: None, ret: 1, unwind: None,
                },
                3 => assign(&mut body, 4, 0, RValue::Use(local(0))),
                _ => {}
            }
            masked(&mut body);
            assert_eq!(body.blocks.len(), 7, "case {case}");
        }
    }

    #[test]
    fn preserves_unwind_exit_and_rejects_internal_catches() {
        let mut body = example(BinOp::BitOr);
        body.blocks[2].term = Term::Call {
            func: Callee::Static("Salama".into()), args: vec![local(1)], dest: None, ret: 1, unwind: Some(3),
        };
        let mut catches = example(BinOp::BitOr);
        catches.blocks[2].term = body.blocks[2].term.clone();
        catches.blocks[2].catches = true;
        run(&mut catches);
        assert_eq!(catches.blocks.len(), 4);
        run(&mut body);
        assert!(matches!(body.blocks[2].term, Term::Call { ret: 1, unwind: Some(3), .. }));
        assert!(matches!(body.blocks[5].term, Term::Call { ret: 4, unwind: Some(3), .. }));
    }

    #[test]
    fn hoists_nested_closure_guards_preserves_unwind_and_is_idempotent() {
        let fty = Ty::Fn(Arc::new(crate::ty::FnTy {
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
        let mut body = Body::new("map_loop".into(), (Ty::Num, Repr::Int));
        let cb = body.new_local(fty.clone(), Repr::F64, None);
        let n = body.new_local(Ty::Num, Repr::Int, None);
        let i = body.new_local(Ty::Num, Repr::Int, None);
        let more = body.new_temp(Ty::Bool, Repr::Int);
        let code1 = body.new_temp(Ty::Undef, Repr::F64);
        let eq1 = body.new_temp(Ty::Bool, Repr::Int);
        let env1 = body.new_temp(Ty::Undef, Repr::F64);
        body.locals[env1 as usize].borrows = Some(cb);
        let inner_f = body.new_temp(fty, Repr::F64);
        let code2 = body.new_temp(Ty::Undef, Repr::F64);
        let eq2 = body.new_temp(Ty::Bool, Repr::Int);
        let res = body.new_temp(Ty::Num, Repr::F64);
        body.params.extend([cb, n]);

        // bb0: init, bb1: header, bb2: guard1, bb3: direct1 + guard2,
        // bb4: direct2, bb5: fallback2, bb6: fallback1, bb7: latch,
        // bb8: exit, bb9: unwind pad.
        for _ in 0..10 {
            body.new_block();
        }
        assign(&mut body, 0, i, RValue::Use(Operand::Const(Const::Int(0))));
        body.blocks[0].term = Term::Goto(1);

        assign(&mut body, 1, more, RValue::Binary(BinOp::Lt, local(i), local(n)));
        body.blocks[1].term = Term::If { cond: local(more), then: 2, else_: 8 };

        assign(&mut body, 2, code1, RValue::Load(Place::Field { base: cb, index: 0, owner: FieldOwner::Closure }));
        assign(&mut body, 2, eq1, RValue::Binary(BinOp::Eq, local(code1), Operand::Const(Const::FnRef("lam_outer".into()))));
        body.blocks[2].term = Term::If { cond: local(eq1), then: 3, else_: 6 };

        assign(&mut body, 3, env1, RValue::Load(Place::Field { base: cb, index: 1, owner: FieldOwner::Closure }));
        assign(&mut body, 3, inner_f, RValue::Load(Place::Field { base: env1, index: 0, owner: FieldOwner::Env(0) }));
        assign(&mut body, 3, code2, RValue::Load(Place::Field { base: inner_f, index: 0, owner: FieldOwner::Closure }));
        assign(&mut body, 3, eq2, RValue::Binary(BinOp::Eq, local(code2), Operand::Const(Const::FnRef("lam_inner".into()))));
        body.blocks[3].term = Term::If { cond: local(eq2), then: 4, else_: 5 };

        body.blocks[4].term = Term::Call {
            func: Callee::Lambda { func: "lam_inner".into(), closure: local(inner_f) },
            args: vec![Operand::Const(Const::F64(1.0f64.to_bits())), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(res)),
            ret: 7,
            unwind: Some(9),
        };
        body.blocks[5].unlikely = true;
        body.blocks[5].term = Term::Call {
            func: Callee::Closure(local(inner_f)),
            args: vec![Operand::Const(Const::F64(1.0f64.to_bits())), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(res)),
            ret: 7,
            unwind: Some(9),
        };
        body.blocks[6].unlikely = true;
        body.blocks[6].term = Term::Call {
            func: Callee::Closure(local(cb)),
            args: vec![Operand::Const(Const::F64(1.0f64.to_bits())), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(res)),
            ret: 7,
            unwind: Some(9),
        };
        assign(&mut body, 7, i, RValue::Binary(BinOp::Add, local(i), Operand::Const(Const::Int(1))));
        body.blocks[7].term = Term::Goto(1);
        body.blocks[8].term = Term::Return(Some(local(i)));
        body.blocks[9].term = Term::Resume;

        assert!(crate::verify::verify(&body).is_ok());
        let hits = closure_guards(&mut body);
        assert_eq!(hits, 2, "must hoist both outer and inner env-loaded closure guards");
        assert!(crate::verify::verify(&body).is_ok());
        // Second invocation must be idempotent.
        assert_eq!(closure_guards(&mut body), 0);
        // External unwind edge (bb9) must be preserved on every call in the cloned loops.
        let calls_with_pad = body
            .blocks
            .iter()
            .filter(|b| matches!(b.term, Term::Call { unwind: Some(9), .. }))
            .count();
        assert!(calls_with_pad >= 3);
    }

    #[test]
    fn hoists_ne_closure_guard_folding_to_else_arm() {
        let fty = Ty::Fn(Arc::new(crate::ty::FnTy {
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
        let mut body = Body::new("ne_loop".into(), (Ty::Num, Repr::Int));
        let cb = body.new_local(fty, Repr::F64, None);
        let n = body.new_local(Ty::Num, Repr::Int, None);
        let i = body.new_local(Ty::Num, Repr::Int, None);
        let more = body.new_temp(Ty::Bool, Repr::Int);
        let code = body.new_temp(Ty::Undef, Repr::F64);
        let ne = body.new_temp(Ty::Bool, Repr::Int);
        let res = body.new_temp(Ty::Num, Repr::F64);
        body.params.extend([cb, n]);

        for _ in 0..7 {
            body.new_block();
        }
        assign(&mut body, 0, i, RValue::Use(Operand::Const(Const::Int(0))));
        body.blocks[0].term = Term::Goto(1);
        assign(&mut body, 1, more, RValue::Binary(BinOp::Lt, local(i), local(n)));
        body.blocks[1].term = Term::If { cond: local(more), then: 2, else_: 6 };
        assign(&mut body, 2, code, RValue::Load(Place::Field { base: cb, index: 0, owner: FieldOwner::Closure }));
        assign(&mut body, 2, ne, RValue::Binary(BinOp::Ne, local(code), Operand::Const(Const::FnRef("lam_fast".into()))));
        body.blocks[2].term = Term::If { cond: local(ne), then: 4, else_: 3 };
        body.blocks[3].term = Term::Call {
            func: Callee::Lambda { func: "lam_fast".into(), closure: local(cb) },
            args: vec![Operand::Const(Const::F64(1.0f64.to_bits())), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(res)),
            ret: 5,
            unwind: None,
        };
        body.blocks[4].term = Term::Call {
            func: Callee::Closure(local(cb)),
            args: vec![Operand::Const(Const::F64(1.0f64.to_bits())), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(res)),
            ret: 5,
            unwind: None,
        };
        assign(&mut body, 5, i, RValue::Binary(BinOp::Add, local(i), Operand::Const(Const::Int(1))));
        body.blocks[5].term = Term::Goto(1);
        body.blocks[6].term = Term::Return(Some(local(i)));

        assert!(crate::verify::verify(&body).is_ok());
        assert_eq!(closure_guards(&mut body), 1);
        assert!(crate::verify::verify(&body).is_ok());
        // In the cloned fast loop, bb2's clone (bb8) must fold to `Goto(bb9)` (the else_ arm).
        assert!(matches!(body.blocks[8].term, Term::Goto(9)));
    }
}
