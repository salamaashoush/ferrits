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
    let mut body_lens: HashMap<LocalId, Option<Operand>> = HashMap::default();
    for blk in &body.blocks {
        for stmt in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), rv) = &stmt.kind {
                let len_arr = match rv {
                    RValue::Len(arr) => Some(arr.clone()),
                    _ => None,
                };
                body_lens
                    .entry(*l)
                    .and_modify(|entry| *entry = None)
                    .or_insert(len_arr);
            }
        }
        if let Some(l) = crate::mir::terminator_writes(&blk.term) {
            body_lens.insert(l, None);
        }
    }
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
        if in_range(*c, &defs, &body_lens, &globals, &mut found, 0) {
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
    body_lens: &HashMap<LocalId, Option<Operand>>,
    globals: &HashSet<String>,
    found: &mut Option<(Operand, i64)>,
    depth: u32,
) -> bool {
    match defs.get(&test) {
        Some(Some(RValue::Binary(BinOp::Lt, index, Operand::Copy(Place::Local(len))))) => {
            let Some(mask) = mask_of(index, defs, 0) else { return false };
            let array_op = match defs.get(len) {
                Some(Some(RValue::Len(array))) => Some(array),
                Some(Some(RValue::Use(
                    Operand::Copy(Place::Local(h)) | Operand::Move(Place::Local(h)),
                ))) => body_lens.get(h).and_then(|o| o.as_ref()),
                None => body_lens.get(len).and_then(|o| o.as_ref()),
                _ => None,
            };
            let Some(array) = array_op else { return false };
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
            let both = in_range(*a, defs, body_lens, globals, found, depth + 1)
                && in_range(*b, defs, body_lens, globals, found, depth + 1);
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

const CLOSURE_GUARD_MAX_BLOCKS: usize = 96;
const CLOSURE_GUARD_MAX_STMTS: usize = 320;
const MAX_CLOSURE_GUARDS_PER_LOOP: usize = 2;
const MAX_DIRECT_CLOSURE_TARGETS: usize = 2;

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

struct GuardTarget {
    target: String,
    branches: Vec<(BlockId, BinOp)>,
}

struct ClosureGuard {
    source: GuardSource,
    targets: Vec<GuardTarget>,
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
    let (_, _, best_source, _) = found[best_idx].clone();
    let max_targets = if matches!(best_source, GuardSource::Direct(_)) {
        MAX_DIRECT_CLOSURE_TARGETS
    } else {
        1
    };
    let mut target_order: Vec<String> = Vec::new();
    let mut branches_by_target: HashMap<String, Vec<(BlockId, BinOp)>> = HashMap::default();
    for (bb, op, src, tgt) in found {
        if src != best_source {
            continue;
        }
        if !branches_by_target.contains_key(&tgt) {
            if target_order.len() >= max_targets {
                continue;
            }
            target_order.push(tgt.clone());
        }
        branches_by_target.entry(tgt).or_default().push((bb, op));
    }
    let targets: Vec<GuardTarget> = target_order
        .into_iter()
        .map(|target| {
            let branches = branches_by_target.remove(&target).unwrap_or_default();
            GuardTarget { target, branches }
        })
        .collect();
    if targets.is_empty() {
        return None;
    }
    Some(ClosureGuard { source: best_source, targets })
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
) -> Vec<BlockId> {
    let span = body.blocks[header as usize].span;
    let orig_len = body.blocks.len();
    let inside: HashSet<BlockId> = blocks.iter().copied().collect();
    let mut fast_headers = Vec::with_capacity(guard.targets.len());
    let mut all_cloned: Vec<Block> = Vec::with_capacity(blocks.len() * guard.targets.len());

    for (t_idx, tgt) in guard.targets.iter().enumerate() {
        let base = (orig_len + all_cloned.len()) as BlockId;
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
        // Earlier targets in the preheader chain tested false to reach this version.
        for prev in &guard.targets[..t_idx] {
            for &(check_bb, op) in &prev.branches {
                let block = &mut cloned[(copies[&check_bb] - base) as usize];
                let Term::If { then, else_, .. } = block.term else {
                    unreachable!("closure guard must terminate in Term::If");
                };
                block.term = Term::Goto(if op == BinOp::Eq { else_ } else { then });
            }
        }
        // This target tested true in the preheader.
        for &(check_bb, op) in &tgt.branches {
            let block = &mut cloned[(copies[&check_bb] - base) as usize];
            let Term::If { then, else_, .. } = block.term else {
                unreachable!("closure guard must terminate in Term::If");
            };
            block.term = Term::Goto(if op == BinOp::Eq { then } else { else_ });
        }
        fast_headers.push(fast_header);
        all_cloned.extend(cloned);
    }

    let preheader = (orig_len + all_cloned.len()) as BlockId;
    for (index, block) in body.blocks.iter_mut().enumerate() {
        if !inside.contains(&(index as BlockId)) {
            crate::mir::redirect(&mut block.term, header, preheader);
        }
    }
    body.blocks.extend(all_cloned);
    debug_assert_eq!(body.blocks.len() as BlockId, preheader);

    let push_code_checks = |body: &mut Body, clo_local: LocalId| {
        let code = body.new_temp(Ty::Undef, Repr::F64);
        let first_check_bb = body.blocks.len() as BlockId;
        for (i, (tgt, &fast_header)) in guard.targets.iter().zip(&fast_headers).enumerate() {
            let matches = body.new_temp(Ty::Bool, Repr::Int);
            let mut stmts = Vec::with_capacity(2);
            if i == 0 {
                stmts.push(Stmt::new(
                    StmtKind::Assign(
                        Place::Local(code),
                        RValue::Load(Place::Field {
                            base: clo_local,
                            index: 0,
                            owner: FieldOwner::Closure,
                        }),
                    ),
                    span,
                ));
            }
            stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(matches),
                    RValue::Binary(
                        BinOp::Eq,
                        Operand::Copy(Place::Local(code)),
                        Operand::Const(Const::FnRef(tgt.target.clone())),
                    ),
                ),
                span,
            ));
            let next_else = if i + 1 < guard.targets.len() {
                first_check_bb + (i as BlockId) + 1
            } else {
                header
            };
            body.blocks.push(Block {
                stmts,
                term: Term::If {
                    cond: Operand::Copy(Place::Local(matches)),
                    then: fast_header,
                    else_: next_else,
                },
                span,
                catches: false,
                unlikely: false,
            });
        }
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
            push_code_checks(body, *clo);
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
            push_code_checks(body, clo_tmp);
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
            push_code_checks(body, clo_tmp);
        }
    }

    fast_headers
}

/// Hoist loop-invariant closure `code == @target` devirt guards out of hot
/// loops into a preheader, versioning fast copies of the loop with the guard
/// folded directly to each matching arm and keeping the original loop as the
/// fallback. Supports up to 2 targets on a `Direct(clo)` guard (emitting a
/// 2-way chained preheader) and caps nesting at 2 hoisted guard levels per
/// loop so nested inlined callbacks both hoist cleanly on every fast copy.
///
/// Afterwards, also runs loop-carried `Unknown` `f64` accumulator unboxing and
/// loop-invariant array length hoisting on the resulting specialized loops.
pub(super) fn closure_guards(body: &mut Body) -> usize {
    if body.blocks.is_empty() || body.is_async || body.is_generator || body.coroutine.is_some() {
        return 0;
    }
    let mut total = 0usize;
    if body.blocks.iter().any(block_has_fnref_cmp) {
        let count = body.blocks.len();
        let reachable: HashSet<_> = body.rpo().into_iter().collect();
        let mut pads = crate::mir::pad_blocks(body);
        let mut uninitialised = uninitialised_reads(body);
        let mut loops = Loops::of(body);
        let mut processed = HashSet::default();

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

            let mut work: Vec<(BlockId, usize)> = vec![(orig_header, existing_depth)];
            while let Some((cur_header, depth)) = work.pop() {
                if depth >= MAX_CLOSURE_GUARDS_PER_LOOP || pads.contains(&cur_header) {
                    continue;
                }
                let Some(cur_blocks) = region_with_limits(
                    body,
                    &loops,
                    cur_header,
                    CLOSURE_GUARD_MAX_BLOCKS,
                    CLOSURE_GUARD_MAX_STMTS,
                ) else {
                    continue;
                };
                let Some(guard) = find_closure_guard(body, &cur_blocks, &uninitialised) else {
                    continue;
                };
                let fast_headers = unswitch_closure_guard(body, cur_header, &cur_blocks, &guard);
                crate::mir::clear_unreachable(body);
                total += fast_headers.len();
                loops = Loops::of(body);
                pads = crate::mir::pad_blocks(body);
                uninitialised = uninitialised_reads(body);
                if depth + 1 < MAX_CLOSURE_GUARDS_PER_LOOP {
                    for fh in fast_headers.into_iter().rev() {
                        work.push((fh, depth + 1));
                    }
                }
            }
        }
    }

    unbox_f64_accumulators(body);
    hoist_invariant_lens(body);
    total
}

fn operand_local_id(op: &Operand) -> Option<LocalId> {
    match op {
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => Some(*l),
        _ => None,
    }
}

fn place_mentions_any(p: &Place, set: &HashSet<LocalId>) -> bool {
    match p {
        Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => set.contains(l),
        Place::Index { base, index } => set.contains(base) || operand_mentions_any(index, set),
        Place::Global(_) => false,
    }
}

fn operand_mentions_any(o: &Operand, set: &HashSet<LocalId>) -> bool {
    o.place().is_some_and(|p| place_mentions_any(p, set))
}

fn rvalue_mentions_any(rv: &RValue, set: &HashSet<LocalId>) -> bool {
    let mut hit = false;
    crate::mir::rvalue_reads(rv, &mut |o| {
        if operand_mentions_any(o, set) {
            hit = true;
        }
    });
    hit
}

fn is_numeric_operand(body: &Body, op: &Operand) -> bool {
    match op {
        Operand::Const(Const::F64(_) | Const::Int(_)) => true,
        Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => {
            body.locals.get(*l as usize).is_some_and(|d| d.ty.is_num() && !d.boxed && !d.cell)
        }
        _ => false,
    }
}

fn is_pure_resume_pad(body: &Body, pad: BlockId) -> bool {
    body.blocks
        .get(pad as usize)
        .is_some_and(|b| b.stmts.is_empty() && matches!(b.term, Term::Resume))
}

fn block_has_sumtag(block: &Block) -> bool {
    block.stmts.iter().any(|st| {
        matches!(&st.kind, StmtKind::Assign(Place::Local(_), RValue::SumTag(_)))
    })
}

fn is_already_unbox_fallback(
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
            && block_has_sumtag(&body.blocks[p as usize])
    })
}

struct F64Accumulator {
    acc: LocalId,
    num_tag: u8,
    tracked: Vec<LocalId>,
    folded_terms: HashMap<BlockId, BlockId>,
    fast_reachable: HashSet<BlockId>,
}

fn compute_sum_folded_terms(
    body: &Body,
    blocks: &[BlockId],
    tracked: &HashSet<LocalId>,
    num_tag: u8,
) -> HashMap<BlockId, BlockId> {
    let mut loop_defs: Definitions<'_> = HashMap::default();
    for &bb in blocks {
        let blk = &body.blocks[bb as usize];
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), rv) = &st.kind {
                loop_defs.entry(*l).and_modify(|d| *d = None).or_insert(Some(rv));
            }
        }
        if let Some(l) = crate::mir::terminator_writes(&blk.term) {
            loop_defs.insert(l, None);
        }
    }

    let mut known_int: HashMap<LocalId, i64> = HashMap::default();
    let mut known_bool: HashMap<LocalId, bool> = HashMap::default();

    for (&l, def) in &loop_defs {
        let Some(rv) = def else { continue };
        match rv {
            RValue::SumTag(op) if operand_local_id(op).is_some_and(|s| tracked.contains(&s)) => {
                known_int.insert(l, i64::from(num_tag));
            }
            RValue::Binary(op @ (BinOp::Eq | BinOp::Ne), a, b) => {
                let matches_tracked_null =
                    (operand_local_id(a).is_some_and(|s| tracked.contains(&s))
                        && matches!(b, Operand::Const(Const::Null | Const::Undef)))
                        || (operand_local_id(b).is_some_and(|s| tracked.contains(&s))
                            && matches!(a, Operand::Const(Const::Null | Const::Undef)));
                if matches_tracked_null {
                    known_bool.insert(l, *op == BinOp::Ne);
                }
            }
            _ => {}
        }
    }

    let eval_int = |op: &Operand, ki: &HashMap<LocalId, i64>| -> Option<i64> {
        match op {
            Operand::Const(Const::Int(v)) => Some(*v),
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => ki.get(l).copied(),
            _ => None,
        }
    };
    let eval_bool = |op: &Operand, kb: &HashMap<LocalId, bool>| -> Option<bool> {
        match op {
            Operand::Const(Const::Bool(b)) => Some(*b),
            Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) => kb.get(l).copied(),
            _ => None,
        }
    };

    for _ in 0..4 {
        let mut grew = false;
        for (&l, def) in &loop_defs {
            let Some(rv) = def else { continue };
            match rv {
                RValue::Use(o) => {
                    if !known_int.contains_key(&l)
                        && let Some(v) = eval_int(o, &known_int)
                    {
                        known_int.insert(l, v);
                        grew = true;
                    }
                    if !known_bool.contains_key(&l)
                        && let Some(b) = eval_bool(o, &known_bool)
                    {
                        known_bool.insert(l, b);
                        grew = true;
                    }
                }
                RValue::Load(Place::Local(src)) => {
                    if !known_int.contains_key(&l)
                        && let Some(&v) = known_int.get(src)
                    {
                        known_int.insert(l, v);
                        grew = true;
                    }
                    if !known_bool.contains_key(&l)
                        && let Some(&b) = known_bool.get(src)
                    {
                        known_bool.insert(l, b);
                        grew = true;
                    }
                }
                RValue::Unary(UnOp::Not, o) if !known_bool.contains_key(&l) => {
                    if let Some(b) = eval_bool(o, &known_bool) {
                        known_bool.insert(l, !b);
                        grew = true;
                    }
                }
                RValue::Binary(op, a, b) if !known_bool.contains_key(&l) => {
                    if let (Some(av), Some(bv)) =
                        (eval_int(a, &known_int), eval_int(b, &known_int))
                    {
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
                            known_bool.insert(l, res);
                            grew = true;
                        }
                    } else {
                        let ab = eval_bool(a, &known_bool);
                        let bb_val = eval_bool(b, &known_bool);
                        let res = match (op, ab, bb_val) {
                            (BinOp::BitAnd, Some(false), _) | (BinOp::BitAnd, _, Some(false)) => {
                                Some(false)
                            }
                            (BinOp::BitAnd, Some(true), Some(true)) => Some(true),
                            (BinOp::BitOr, Some(true), _) | (BinOp::BitOr, _, Some(true)) => {
                                Some(true)
                            }
                            (BinOp::BitOr, Some(false), Some(false)) => Some(false),
                            (BinOp::BitXor, Some(x), Some(y)) => Some(x ^ y),
                            (BinOp::Eq, Some(x), Some(y)) => Some(x == y),
                            (BinOp::Ne, Some(x), Some(y)) => Some(x != y),
                            _ => None,
                        };
                        if let Some(res) = res {
                            known_bool.insert(l, res);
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

    let mut folded = HashMap::default();
    for &bb in blocks {
        match &body.blocks[bb as usize].term {
            Term::If { cond, then, else_ } => {
                if let Some(b) = eval_bool(cond, &known_bool) {
                    folded.insert(bb, if b { *then } else { *else_ });
                }
            }
            Term::Switch { scrutinee, arms, default }
                if arms.iter().all(|(c, _)| matches!(c, Const::Int(_))) =>
            {
                if let Some(v) = eval_int(scrutinee, &known_int) {
                    let target = arms
                        .iter()
                        .find_map(|(c, t)| matches!(c, Const::Int(n) if *n == v).then_some(*t))
                        .unwrap_or(*default);
                    folded.insert(bb, target);
                }
            }
            _ => {}
        }
    }
    folded
}

fn find_f64_accumulator(
    body: &Body,
    header: BlockId,
    blocks: &[BlockId],
    uninitialised: &HashSet<LocalId>,
    pads: &std::collections::BTreeSet<BlockId>,
) -> Option<F64Accumulator> {
    let inside: HashSet<BlockId> = blocks.iter().copied().collect();
    let mut borrowed_locals: HashSet<LocalId> = HashSet::default();
    for d in &body.locals {
        if let Some(b) = d.borrows {
            borrowed_locals.insert(b);
        }
        if let Some(r) = d.region {
            borrowed_locals.insert(r);
        }
    }

    let mut num_tags: Vec<u8> = Vec::new();
    let mut written_in_loop: Vec<LocalId> = Vec::new();
    let mut storage_locals: HashSet<LocalId> = HashSet::default();
    for &bb in blocks {
        let blk = &body.blocks[bb as usize];
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::Assign(Place::Local(l), rv) => {
                    written_in_loop.push(*l);
                    if let RValue::SumNew { tag, slot: SumSlot::Box, desc: None, .. } = rv
                        && *tag != 0
                        && !num_tags.contains(tag)
                    {
                        num_tags.push(*tag);
                    }
                }
                StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => {
                    storage_locals.insert(*l);
                }
                _ => {}
            }
        }
    }
    if num_tags.is_empty() {
        return None;
    }
    num_tags.sort_unstable();
    written_in_loop.sort_unstable();
    written_in_loop.dedup();

    let mut outside_reads: HashSet<LocalId> = HashSet::default();
    let mut outside_writes: HashSet<LocalId> = HashSet::default();
    for (bi, blk) in body.blocks.iter().enumerate() {
        if inside.contains(&(bi as BlockId)) {
            continue;
        }
        for st in &blk.stmts {
            let (reads, write) = crate::mir::statement_effects(&st.kind);
            outside_reads.extend(reads);
            if let Some(w) = write {
                outside_writes.insert(w);
            }
        }
        outside_reads.extend(crate::mir::terminator_reads(&blk.term));
        if let Some(w) = crate::mir::terminator_writes(&blk.term) {
            outside_writes.insert(w);
        }
        if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term {
            match p {
                Place::Field { base, .. } | Place::Cell(base) => {
                    outside_reads.insert(*base);
                }
                Place::Index { base, index } => {
                    outside_reads.insert(*base);
                    if let Some(l) = index.local() {
                        outside_reads.insert(l);
                    }
                }
                Place::Local(_) | Place::Global(_) => {}
            }
        }
    }

    let clean_sum_local = |l: LocalId| -> bool {
        let Some(d) = body.locals.get(l as usize) else {
            return false;
        };
        matches!(d.ty, Ty::Unknown | Ty::Any | Ty::Sum(_))
            && !d.boxed
            && !d.cell
            && !d.on_stack
            && !d.pinned
            && d.borrows.is_none()
            && d.region.is_none()
            && !borrowed_locals.contains(&l)
    };

    for &acc in &written_in_loop {
        if !clean_sum_local(acc)
            || uninitialised.contains(&acc)
            || storage_locals.contains(&acc)
        {
            continue;
        }
        for &num_tag in &num_tags {
            if let Some(found) = try_f64_accumulator(
                body,
                header,
                blocks,
                &inside,
                acc,
                num_tag,
                &outside_reads,
                &outside_writes,
                &clean_sum_local,
                pads,
            ) {
                return Some(found);
            }
        }
    }
    None
}

#[expect(clippy::too_many_arguments)]
fn try_f64_accumulator(
    body: &Body,
    header: BlockId,
    blocks: &[BlockId],
    inside: &HashSet<BlockId>,
    acc: LocalId,
    num_tag: u8,
    outside_reads: &HashSet<LocalId>,
    outside_writes: &HashSet<LocalId>,
    clean_sum_local: &impl Fn(LocalId) -> bool,
    pads: &std::collections::BTreeSet<BlockId>,
) -> Option<F64Accumulator> {
    let mut tracked: HashSet<LocalId> = HashSet::default();
    tracked.insert(acc);

    let grow_tracked = |scope: &[BlockId], tracked: &mut HashSet<LocalId>| -> bool {
        let mut defs_by_local: HashMap<LocalId, Vec<&RValue>> = HashMap::default();
        let mut term_written: HashSet<LocalId> = HashSet::default();
        for &bb in scope {
            let blk = &body.blocks[bb as usize];
            for st in &blk.stmts {
                if let StmtKind::Assign(Place::Local(l), rv) = &st.kind {
                    defs_by_local.entry(*l).or_default().push(rv);
                }
            }
            if let Some(w) = crate::mir::terminator_writes(&blk.term) {
                term_written.insert(w);
            }
        }
        let mut grew_any = false;
        loop {
            let mut grew = false;
            for (&l, rvs) in &defs_by_local {
                if tracked.contains(&l)
                    || body.params.contains(&l)
                    || outside_reads.contains(&l)
                    || outside_writes.contains(&l)
                    || term_written.contains(&l)
                    || !clean_sum_local(l)
                {
                    continue;
                }
                let all_ok = rvs.iter().all(|rv| match rv {
                    RValue::SumNew { tag, slot: SumSlot::Box, value, desc: None, .. } => {
                        *tag == num_tag && is_numeric_operand(body, value)
                    }
                    RValue::Use(op) => operand_local_id(op).is_some_and(|s| tracked.contains(&s)),
                    RValue::Load(Place::Local(s)) => tracked.contains(s),
                    _ => false,
                });
                if all_ok {
                    tracked.insert(l);
                    grew = true;
                    grew_any = true;
                }
            }
            if !grew {
                break;
            }
        }
        grew_any
    };

    grow_tracked(blocks, &mut tracked);

    let mut folded_terms = HashMap::default();
    let mut fast_reachable: HashSet<BlockId> = HashSet::default();
    for _ in 0..3 {
        folded_terms = compute_sum_folded_terms(body, blocks, &tracked, num_tag);
        fast_reachable.clear();
        let mut work = vec![header];
        while let Some(bb) = work.pop() {
            if !inside.contains(&bb) || !fast_reachable.insert(bb) {
                continue;
            }
            if let Some(&target) = folded_terms.get(&bb) {
                if inside.contains(&target) {
                    work.push(target);
                }
            } else {
                for succ in body.blocks[bb as usize].term.successors() {
                    if inside.contains(&succ) {
                        work.push(succ);
                    }
                }
            }
        }
        let scope_vec: Vec<BlockId> = fast_reachable.iter().copied().collect();
        if !grow_tracked(&scope_vec, &mut tracked) {
            break;
        }
    }

    // Fast path must still contain a back-edge to `header`.
    let has_backedge = fast_reachable.iter().any(|&bb| {
        if let Some(&target) = folded_terms.get(&bb) {
            target == header
        } else {
            body.blocks[bb as usize].term.successors().contains(&header)
        }
    });
    if !has_backedge {
        return None;
    }

    // Verify every reachable block in the fast loop obeys the unboxing invariants.
    let mut has_acc_write = false;
    let mut has_sum_new = false;
    let mut has_sum_read = false;

    for &bb in &fast_reachable {
        let blk = &body.blocks[bb as usize];
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => {
                    if *l == acc {
                        return None;
                    }
                }
                StmtKind::Dup(o) | StmtKind::Drop(o) => {
                    if operand_mentions_any(o, &tracked) {
                        return None;
                    }
                }
                StmtKind::Eval(rv) => {
                    if rvalue_mentions_any(rv, &tracked) {
                        return None;
                    }
                }
                StmtKind::Assign(place, rv) => {
                    if let Place::Local(dst) = place
                        && tracked.contains(dst)
                    {
                        if *dst == acc {
                            has_acc_write = true;
                        }
                        match rv {
                            RValue::SumNew { tag, slot: SumSlot::Box, value, desc: None, .. }
                                if *tag == num_tag
                                    && is_numeric_operand(body, value)
                                    && !operand_mentions_any(value, &tracked) =>
                            {
                                has_sum_new = true;
                            }
                            RValue::Use(op)
                                if operand_local_id(op).is_some_and(|s| tracked.contains(&s)) => {}
                            RValue::Load(Place::Local(s)) if tracked.contains(s) => {}
                            _ => return None,
                        }
                    } else {
                        if place_mentions_any(place, &tracked) {
                            return None;
                        }
                        if rvalue_mentions_any(rv, &tracked) {
                            match rv {
                                RValue::SumTag(op)
                                    if operand_local_id(op).is_some_and(|s| tracked.contains(&s)) =>
                                {
                                    has_sum_read = true;
                                }
                                RValue::SumGet { value, ty, slot: SumSlot::Box }
                                    if operand_local_id(value)
                                        .is_some_and(|s| tracked.contains(&s))
                                        && ty.is_num() =>
                                {
                                    let Place::Local(gd) = place else {
                                        return None;
                                    };
                                    let gd_decl = body.locals.get(*gd as usize)?;
                                    if !gd_decl.ty.is_num()
                                        || gd_decl.repr != Repr::F64
                                        || gd_decl.boxed
                                        || gd_decl.cell
                                        || gd_decl.borrows.is_some()
                                    {
                                        return None;
                                    }
                                    has_sum_read = true;
                                }
                                RValue::Binary(BinOp::Eq | BinOp::Ne, a, b)
                                    if (operand_local_id(a).is_some_and(|s| tracked.contains(&s))
                                        && matches!(b, Operand::Const(Const::Null | Const::Undef)))
                                        || (operand_local_id(b)
                                            .is_some_and(|s| tracked.contains(&s))
                                            && matches!(
                                                a,
                                                Operand::Const(Const::Null | Const::Undef)
                                            )) =>
                                {
                                    has_sum_read = true;
                                }
                                _ => return None,
                            }
                        }
                    }
                }
            }
        }

        if let Some(&target) = folded_terms.get(&bb) {
            if !inside.contains(&target) && pads.contains(&target) {
                return None;
            }
        } else {
            if crate::mir::terminator_reads(&blk.term).iter().any(|l| tracked.contains(l)) {
                return None;
            }
            if crate::mir::terminator_writes(&blk.term).is_some_and(|l| tracked.contains(&l)) {
                return None;
            }
            if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term
                && place_mentions_any(p, &tracked)
            {
                return None;
            }
            match &blk.term {
                Term::Call { unwind: Some(pad), .. } | Term::Throw { unwind: Some(pad), .. }
                    if !is_pure_resume_pad(body, *pad) =>
                {
                    return None;
                }
                _ => {}
            }
            for succ in blk.term.successors() {
                if !inside.contains(&succ) && pads.contains(&succ) {
                    let is_unwind = matches!(
                        &blk.term,
                        Term::Call { unwind: Some(u), .. } | Term::Throw { unwind: Some(u), .. }
                            if *u == succ
                    );
                    if !is_unwind {
                        return None;
                    }
                }
            }
        }
    }

    if !has_acc_write || !has_sum_new || !has_sum_read {
        return None;
    }

    let mut tracked_vec: Vec<LocalId> = tracked.into_iter().collect();
    tracked_vec.sort_unstable();
    Some(F64Accumulator {
        acc,
        num_tag,
        tracked: tracked_vec,
        folded_terms,
        fast_reachable,
    })
}

fn version_f64_accumulator(
    body: &mut Body,
    header: BlockId,
    blocks: &[BlockId],
    cand: &F64Accumulator,
) {
    let span = body.blocks[header as usize].span;
    let tracked_set: HashSet<LocalId> = cand.tracked.iter().copied().collect();
    let mut f64_of: HashMap<LocalId, LocalId> = HashMap::default();
    for &l in &cand.tracked {
        let f = body.new_temp(Ty::Num, Repr::F64);
        f64_of.insert(l, f);
    }
    let acc_f64 = f64_of[&cand.acc];

    let base = body.blocks.len() as BlockId;
    let inside: HashSet<BlockId> = blocks.iter().copied().collect();
    let copies: HashMap<BlockId, BlockId> = blocks
        .iter()
        .enumerate()
        .map(|(index, &id)| (id, base + index as BlockId))
        .collect();
    let fast_header = copies[&header];
    let mut cloned: Vec<Block> = blocks.iter().map(|&id| body.blocks[id as usize].clone()).collect();
    for blk in &mut cloned {
        for (&from, &to) in &copies {
            crate::mir::redirect(&mut blk.term, from, to);
        }
    }

    // Rewrite reachable blocks in the fast copy to operate on unboxed `f64` locals.
    for (&orig_bb, &orig_target) in &cand.folded_terms {
        if !cand.fast_reachable.contains(&orig_bb) {
            continue;
        }
        let cloned_idx = (copies[&orig_bb] - base) as usize;
        let new_target = copies.get(&orig_target).copied().unwrap_or(orig_target);
        cloned[cloned_idx].term = Term::Goto(new_target);
    }
    for &orig_bb in &cand.fast_reachable {
        let cloned_idx = (copies[&orig_bb] - base) as usize;
        for st in &mut cloned[cloned_idx].stmts {
            match &mut st.kind {
                StmtKind::StorageLive(l) if tracked_set.contains(&*l) => {
                    *l = f64_of[&*l];
                }
                StmtKind::StorageDead(l) if tracked_set.contains(&*l) => {
                    *l = f64_of[&*l];
                }
                StmtKind::Assign(place, rv) => {
                    let tracked_dst = match place {
                        Place::Local(dst) if tracked_set.contains(&*dst) => Some(*dst),
                        _ => None,
                    };
                    if let Some(dst) = tracked_dst {
                        let new_dst = f64_of[&dst];
                        let new_rv = match rv {
                            RValue::SumNew { value, .. } => RValue::Use(value.clone()),
                            RValue::Use(op) => {
                                let src = operand_local_id(op).expect("verified tracked local");
                                RValue::Use(Operand::Copy(Place::Local(f64_of[&src])))
                            }
                            RValue::Load(Place::Local(src)) => {
                                let src = *src;
                                RValue::Use(Operand::Copy(Place::Local(f64_of[&src])))
                            }
                            _ => unreachable!("verified tracked assignment"),
                        };
                        *place = Place::Local(new_dst);
                        *rv = new_rv;
                    } else if rvalue_mentions_any(rv, &tracked_set) {
                        let new_rv = match rv {
                            RValue::SumTag(_) => {
                                RValue::Use(Operand::Const(Const::Int(i64::from(cand.num_tag))))
                            }
                            RValue::SumGet { value, .. } => {
                                let src = operand_local_id(value).expect("verified tracked local");
                                RValue::Use(Operand::Copy(Place::Local(f64_of[&src])))
                            }
                            RValue::Binary(op @ (BinOp::Eq | BinOp::Ne), _, _) => {
                                RValue::Use(Operand::Const(Const::Bool(*op == BinOp::Ne)))
                            }
                            _ => unreachable!("verified tracked read"),
                        };
                        *rv = new_rv;
                    }
                }
                _ => {}
            }
        }
    }

    // Collect distinct normal exit targets leaving the fast loop.
    let cloned_set: HashSet<BlockId> = copies.values().copied().collect();
    let mut ext_targets: Vec<BlockId> = Vec::new();
    for &orig_bb in &cand.fast_reachable {
        let cloned_idx = (copies[&orig_bb] - base) as usize;
        let term = &cloned[cloned_idx].term;
        let mut push_ext = |t: BlockId| {
            if !cloned_set.contains(&t) && !ext_targets.contains(&t) {
                ext_targets.push(t);
            }
        };
        match term {
            Term::Goto(t) => push_ext(*t),
            Term::If { then, else_, .. } => {
                push_ext(*then);
                push_ext(*else_);
            }
            Term::Switch { arms, default, .. } => {
                for (_, t) in arms {
                    push_ext(*t);
                }
                push_ext(*default);
            }
            Term::Call { ret, .. } | Term::Await { ret, .. } | Term::Yield { ret, .. } => {
                push_ext(*ret);
            }
            _ => {}
        }
    }
    ext_targets.sort_unstable();

    let rebox_base = base + cloned.len() as BlockId;
    for (idx, &ext_bb) in ext_targets.iter().enumerate() {
        let rebox_bb = rebox_base + idx as BlockId;
        for &orig_bb in &cand.fast_reachable {
            let cloned_idx = (copies[&orig_bb] - base) as usize;
            crate::mir::redirect_normal(&mut cloned[cloned_idx].term, ext_bb, rebox_bb);
        }
    }

    let pre_chk = rebox_base + ext_targets.len() as BlockId;
    let pre_unbox = pre_chk + 1;

    for (index, blk) in body.blocks.iter_mut().enumerate() {
        if !inside.contains(&(index as BlockId)) {
            crate::mir::redirect_normal(&mut blk.term, header, pre_chk);
        }
    }

    body.blocks.extend(cloned);
    debug_assert_eq!(body.blocks.len() as BlockId, rebox_base);

    for ext_bb in ext_targets {
        body.blocks.push(Block {
            stmts: vec![Stmt::new(
                StmtKind::Assign(
                    Place::Local(cand.acc),
                    RValue::SumNew {
                        tag: cand.num_tag,
                        slot: SumSlot::Box,
                        value: Operand::Copy(Place::Local(acc_f64)),
                        desc: None,
                        on_stack: false,
                    },
                ),
                span,
            )],
            term: Term::Goto(ext_bb),
            span,
            catches: false,
            unlikely: false,
        });
    }
    debug_assert_eq!(body.blocks.len() as BlockId, pre_chk);

    let tag_tmp = body.new_temp(Ty::Num, Repr::Int);
    let is_num = body.new_temp(Ty::Bool, Repr::Int);
    body.blocks.push(Block {
        stmts: vec![
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(tag_tmp),
                    RValue::SumTag(Operand::Copy(Place::Local(cand.acc))),
                ),
                span,
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(is_num),
                    RValue::Binary(
                        BinOp::Eq,
                        Operand::Copy(Place::Local(tag_tmp)),
                        Operand::Const(Const::Int(i64::from(cand.num_tag))),
                    ),
                ),
                span,
            ),
        ],
        term: Term::If {
            cond: Operand::Copy(Place::Local(is_num)),
            then: pre_unbox,
            else_: header,
        },
        span,
        catches: false,
        unlikely: false,
    });
    debug_assert_eq!(body.blocks.len() as BlockId, pre_unbox);

    body.blocks.push(Block {
        stmts: vec![Stmt::new(
            StmtKind::Assign(
                Place::Local(acc_f64),
                RValue::SumGet {
                    value: Operand::Copy(Place::Local(cand.acc)),
                    ty: Ty::Num,
                    slot: SumSlot::Box,
                },
            ),
            span,
        )],
        term: Term::Goto(fast_header),
        span,
        catches: false,
        unlikely: false,
    });
}

/// Loop-version loops carrying an `Unknown` / `Sum` numeric accumulator (`f64`)
/// so the fast copy keeps the accumulator unboxed in a `Repr::F64` local,
/// eliminates per-iteration `SumTag` / `SumGet(Box)` / `SumNew(Box)` operations
/// (and prunes slow fallback arms), and re-boxes once on every normal loop exit.
pub(super) fn unbox_f64_accumulators(body: &mut Body) -> usize {
    if body.blocks.is_empty() || body.is_async || body.is_generator || body.coroutine.is_some() {
        return 0;
    }
    let has_sum_box = body.blocks.iter().any(|blk| {
        blk.stmts.iter().any(|st| {
            matches!(
                &st.kind,
                StmtKind::Assign(_, RValue::SumNew { slot: SumSlot::Box, desc: None, .. })
            )
        })
    });
    if !has_sum_box {
        return 0;
    }

    let count = body.blocks.len();
    let reachable: HashSet<_> = body.rpo().into_iter().collect();
    let mut pads = crate::mir::pad_blocks(body);
    let mut uninitialised = uninitialised_reads(body);
    let mut loops = Loops::of(body);
    let mut processed = HashSet::default();
    let mut total = 0usize;

    for header in 0..count as BlockId {
        if !reachable.contains(&header)
            || processed.contains(&header)
            || pads.contains(&header)
            || !loops.cycle_of.contains_key(&header)
        {
            continue;
        }
        let Some(blocks) = region_with_limits(
            body,
            &loops,
            header,
            CLOSURE_GUARD_MAX_BLOCKS,
            CLOSURE_GUARD_MAX_STMTS,
        ) else {
            continue;
        };
        if blocks.iter().any(|id| *id as usize >= count || processed.contains(id)) {
            continue;
        }
        if is_already_unbox_fallback(body, &loops, header, &blocks) {
            processed.extend(blocks);
            continue;
        }
        let Some(cand) = find_f64_accumulator(body, header, &blocks, &uninitialised, &pads) else {
            continue;
        };
        version_f64_accumulator(body, header, &blocks, &cand);
        crate::mir::clear_unreachable(body);
        total += 1;
        processed.extend(blocks);
        loops = Loops::of(body);
        pads = crate::mir::pad_blocks(body);
        uninitialised = uninitialised_reads(body);
    }
    total
}

fn compute_fresh_array_roots(body: &Body) -> HashMap<LocalId, LocalId> {
    let mut def_count = vec![0u32; body.locals.len()];
    for &p in &body.params {
        if let Some(d) = def_count.get_mut(p as usize) {
            *d = d.saturating_add(1);
        }
    }
    let mut roots: HashMap<LocalId, LocalId> = HashMap::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), rv) = &st.kind {
                if let Some(d) = def_count.get_mut(*l as usize) {
                    *d = d.saturating_add(1);
                }
                if matches!(
                    rv,
                    RValue::Array { .. }
                        | RValue::Call { func: Callee::Runtime("ts_array_new"), .. }
                ) {
                    roots.insert(*l, *l);
                }
            }
        }
        if let Some(l) = crate::mir::terminator_writes(&blk.term) {
            if let Some(d) = def_count.get_mut(l as usize) {
                *d = d.saturating_add(1);
            }
            if matches!(
                &blk.term,
                Term::Call { func: Callee::Runtime("ts_array_new"), .. }
            ) {
                roots.insert(l, l);
            }
        }
    }
    roots.retain(|&l, _| {
        def_count.get(l as usize).copied() == Some(1)
            && body.locals.get(l as usize).is_some_and(|d| !d.boxed && !d.cell)
    });
    loop {
        let mut grew = false;
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(Place::Local(dst), rv) = &st.kind else { continue };
                if roots.contains_key(dst)
                    || def_count.get(*dst as usize).copied() != Some(1)
                    || !body.locals.get(*dst as usize).is_some_and(|d| !d.boxed && !d.cell)
                {
                    continue;
                }
                let src = match rv {
                    RValue::Use(op) => operand_local_id(op),
                    RValue::Load(Place::Local(s)) => Some(*s),
                    _ => None,
                };
                if let Some(s) = src
                    && let Some(&r) = roots.get(&s)
                {
                    roots.insert(*dst, r);
                    grew = true;
                }
            }
        }
        if !grew {
            break;
        }
    }
    roots
}

fn is_known_array_mutator(name: &str) -> bool {
    matches!(
        name,
        "ts_array_push_slot"
            | "ts_array_push_unknown"
            | "ts_array_ensure"
            | "ts_array_store_unknown"
            | "ts_array_view_push"
            | "ts_array_view_set"
            | "ts_array_unshift_slot"
            | "ts_array_insert_slot"
            | "ts_array_view_unshift"
            | "ts_array_view_insert"
            | "ts_array_pop_slot"
            | "ts_array_shift_slot"
            | "ts_array_view_pop"
            | "ts_array_view_shift"
    )
}

fn is_known_len_preserving_rt(name: &str) -> bool {
    crate::rt::find(name)
        .is_some_and(|r| r.flags.has(crate::rt::Flag::PURE) || r.flags.has(crate::rt::Flag::READONLY))
        || matches!(
            name,
            "ts_alloc"
                | "ts_alloc_raw"
                | "ts_array_new"
                | "ts_array_unknown_at"
                | "ts_array_view_get"
                | "ts_array_view_len"
                | "ts_num_to_string"
                | "ts_int_to_string"
                | "ts_num_box"
                | "ts_oob"
        )
}

fn fresh_root_non_escaping_in_blocks(
    body: &Body,
    root: LocalId,
    fresh_roots: &HashMap<LocalId, LocalId>,
    scope: &HashSet<BlockId>,
) -> bool {
    let family: HashSet<LocalId> = fresh_roots
        .iter()
        .filter_map(|(&l, &r)| (r == root).then_some(l))
        .collect();
    for &bb in scope {
        let blk = &body.blocks[bb as usize];
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) | StmtKind::Dup(_) | StmtKind::Drop(_) => {}
                StmtKind::Assign(place, rv) => {
                    let place_uses_family = match place {
                        Place::Local(l) => family.contains(l),
                        Place::Index { base, index } => {
                            if operand_mentions_any(index, &family) {
                                return false;
                            }
                            let _ = base;
                            false
                        }
                        Place::Field { base, .. } | Place::Cell(base) => {
                            if family.contains(base) {
                                return false;
                            }
                            false
                        }
                        Place::Global(_) => false,
                    };
                    if place_uses_family {
                        // Defining allocation or copy within the same fresh family is safe.
                        let ok = matches!(
                            rv,
                            RValue::Array { .. }
                                | RValue::Call { func: Callee::Runtime("ts_array_new"), .. }
                        ) || matches!(rv, RValue::Use(op) if operand_local_id(op).is_some_and(|s| family.contains(&s)))
                            || matches!(rv, RValue::Load(Place::Local(s)) if family.contains(s));
                        if !ok {
                            return false;
                        }
                    } else if rvalue_mentions_any(rv, &family) {
                        let ok = match rv {
                            RValue::Len(op) => operand_local_id(op).is_some_and(|s| family.contains(&s)),
                            RValue::Load(Place::Index { base, index }) => {
                                family.contains(base) && !operand_mentions_any(index, &family)
                            }
                            RValue::Call { func: Callee::Runtime(name), args }
                                if is_known_array_mutator(name)
                                    || matches!(
                                        *name,
                                        "ts_array_unknown_at"
                                            | "ts_array_view_get"
                                            | "ts_array_view_len"
                                    ) =>
                            {
                                args.get(1..).is_none_or(|rest| {
                                    rest.iter().all(|a| !operand_mentions_any(a, &family))
                                })
                            }
                            _ => false,
                        };
                        if !ok {
                            return false;
                        }
                    }
                }
                StmtKind::Eval(rv) => {
                    if rvalue_mentions_any(rv, &family) {
                        let ok = match rv {
                            RValue::Call { func: Callee::Runtime(name), args }
                                if is_known_array_mutator(name)
                                    || matches!(
                                        *name,
                                        "ts_array_unknown_at"
                                            | "ts_array_view_get"
                                            | "ts_array_view_len"
                                    ) =>
                            {
                                args.get(1..).is_none_or(|rest| {
                                    rest.iter().all(|a| !operand_mentions_any(a, &family))
                                })
                            }
                            _ => false,
                        };
                        if !ok {
                            return false;
                        }
                    }
                }
            }
        }
        match &blk.term {
            Term::Call { func: Callee::Runtime(name), args, dest, .. } => {
                if dest.as_ref().is_some_and(|p| match p {
                    Place::Local(l) => family.contains(l) && *name != "ts_array_new",
                    Place::Field { base, .. } | Place::Cell(base) => family.contains(base),
                    Place::Index { index, .. } => operand_mentions_any(index, &family),
                    Place::Global(_) => false,
                }) {
                    return false;
                }
                if args.iter().any(|a| operand_mentions_any(a, &family)) {
                    let ok = (is_known_array_mutator(name)
                        || matches!(
                            *name,
                            "ts_array_unknown_at" | "ts_array_view_get" | "ts_array_view_len"
                        ))
                        && args.get(1..).is_none_or(|rest| {
                            rest.iter().all(|a| !operand_mentions_any(a, &family))
                        });
                    if !ok {
                        return false;
                    }
                }
            }
            Term::Return(_) => {}
            other => {
                if crate::mir::terminator_reads(other).iter().any(|l| family.contains(l))
                    || crate::mir::terminator_writes(other).is_some_and(|l| family.contains(&l))
                {
                    return false;
                }
            }
        }
    }
    true
}

fn stmt_can_unwind_before_len(kind: &StmtKind) -> bool {
    match kind {
        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => match rv {
            RValue::Call { func: Callee::Runtime(name), .. } => {
                !crate::rt::find(name).is_some_and(|r| r.flags.has(crate::rt::Flag::NOUNWIND))
            }
            RValue::Call { func: Callee::Native(sig), .. } => sig.unwinds(),
            RValue::Call { func: Callee::Intrinsic(..), .. } => false,
            RValue::Call { .. }
            | RValue::New { ctor: true, .. }
            | RValue::NapiFrom(_)
            | RValue::NapiInto(_)
            | RValue::NapiCall(_)
            | RValue::NapiNew(_)
            | RValue::NapiExports(_) => true,
            _ => false,
        },
        _ => false,
    }
}

/// Hoist loop-invariant `RValue::Len(arr)` and `ts_array_view_len(arr)` calls
/// out of single-entry natural loops into a preheader when `arr` is
/// unconditionally dereferenced in the loop header and nothing in the loop can
/// change `arr`'s length (allowing writes/pushes to provably disjoint fresh
/// local arrays such as `Arr.map`'s output buffer).
pub(super) fn hoist_invariant_lens(body: &mut Body) -> usize {
    if body.blocks.is_empty() || body.is_async || body.is_generator || body.coroutine.is_some() {
        return 0;
    }
    let has_len = body.blocks.iter().any(|blk| {
        blk.stmts.iter().any(|st| {
            matches!(
                &st.kind,
                StmtKind::Assign(
                    Place::Local(_),
                    RValue::Len(_)
                        | RValue::Call { func: Callee::Runtime("ts_array_view_len"), .. }
                )
            )
        })
    });
    if !has_len {
        return 0;
    }

    let fresh_roots = compute_fresh_array_roots(body);
    let count = body.blocks.len();
    let reachable: HashSet<_> = body.rpo().into_iter().collect();
    let mut pads = crate::mir::pad_blocks(body);
    let mut uninitialised = uninitialised_reads(body);
    let mut loops = Loops::of(body);
    let mut processed = HashSet::default();
    let mut total = 0usize;

    for header in 0..count as BlockId {
        if !reachable.contains(&header)
            || processed.contains(&header)
            || pads.contains(&header)
            || !loops.cycle_of.contains_key(&header)
        {
            continue;
        }
        let Some(blocks) = region_with_limits(
            body,
            &loops,
            header,
            CLOSURE_GUARD_MAX_BLOCKS,
            CLOSURE_GUARD_MAX_STMTS,
        ) else {
            continue;
        };
        if blocks.iter().any(|id| *id as usize >= count || processed.contains(id)) {
            continue;
        }
        let inside: HashSet<BlockId> = blocks.iter().copied().collect();

        let mut changed: HashSet<LocalId> = HashSet::default();
        let mut loop_defs: Definitions<'_> = HashMap::default();
        for &bb in &blocks {
            let blk = &body.blocks[bb as usize];
            for st in &blk.stmts {
                if let Some(l) = crate::mir::statement_effects(&st.kind).1 {
                    changed.insert(l);
                }
                match &st.kind {
                    StmtKind::Assign(Place::Local(l), rv) => {
                        loop_defs.entry(*l).and_modify(|d| *d = None).or_insert(Some(rv));
                    }
                    StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => {
                        changed.insert(*l);
                    }
                    _ => {}
                }
            }
            if let Some(l) = crate::mir::terminator_writes(&blk.term) {
                changed.insert(l);
                loop_defs.insert(l, None);
            }
        }

        // Collect loop-invariant arrays whose length is unconditionally evaluated in `header`.
        let mut candidates: Vec<(LocalId, bool)> = Vec::new();
        for st in &body.blocks[header as usize].stmts {
            let len_src = match &st.kind {
                StmtKind::Assign(Place::Local(_), RValue::Len(op)) => Some((op, false)),
                StmtKind::Assign(
                    Place::Local(_),
                    RValue::Call { func: Callee::Runtime("ts_array_view_len"), args },
                ) if args.len() == 1 => Some((&args[0], true)),
                _ => None,
            };
            if let Some((op, is_view_len)) = len_src {
                if let Some(l) = operand_local_id(op) {
                    let arr_local = peel_loop_local(l, &loop_defs);
                    if !changed.contains(&arr_local)
                        && !uninitialised.contains(&arr_local)
                        && let Some(d) = body.locals.get(arr_local as usize)
                        && !d.boxed
                        && !d.cell
                        && !d.ty.is_opt()
                        && matches!(
                            d.ty.inner(),
                            Ty::Array(_) | Ty::ArrayMin(_, _) | Ty::OpenTuple(_)
                        )
                        && !candidates.iter().any(|&(a, _)| a == arr_local)
                    {
                        candidates.push((arr_local, is_view_len));
                    }
                }
                continue;
            }
            if stmt_can_unwind_before_len(&st.kind) {
                break;
            }
        }
        if candidates.is_empty() {
            continue;
        }

        // Backward BFS from `header` to determine all blocks that can reach this loop.
        let mut reaches_header: HashSet<BlockId> = HashSet::default();
        let mut work = vec![header];
        while let Some(b) = work.pop() {
            if !reaches_header.insert(b) {
                continue;
            }
            if let Some(ps) = loops.predecessors.get(&b) {
                work.extend(ps.iter().copied());
            }
        }

        let mut valid: Vec<(LocalId, bool)> = Vec::new();
        for (arr_local, is_view_len) in candidates {
            let arr_is_param = body.params.contains(&arr_local);
            let arr_fresh_root = fresh_roots.get(&arr_local).copied();
            let call_safe = |func: &Callee, args: &[Operand]| -> bool {
                match func {
                    Callee::Intrinsic(..) => true,
                    Callee::Native(sig) => {
                        sig.flags.has(crate::ty::NativeFlags::PURE)
                            || sig.flags.has(crate::ty::NativeFlags::READONLY)
                    }
                    Callee::Runtime(name) => {
                        if is_known_len_preserving_rt(name) {
                            return true;
                        }
                        if is_known_array_mutator(name)
                            && let Some(recv_l) = args.first().and_then(operand_local_id)
                        {
                            let recv_base = peel_loop_local(recv_l, &loop_defs);
                            if let Some(&root) = fresh_roots.get(&recv_base)
                                && arr_fresh_root != Some(root)
                                && (arr_is_param
                                    || fresh_root_non_escaping_in_blocks(
                                        body,
                                        root,
                                        &fresh_roots,
                                        &reaches_header,
                                    ))
                            {
                                return true;
                            }
                        }
                        false
                    }
                    _ => false,
                }
            };

            let mut loop_safe = true;
            for &bb in &blocks {
                let blk = &body.blocks[bb as usize];
                for st in &blk.stmts {
                    if let StmtKind::Assign(_, rv) | StmtKind::Eval(rv) = &st.kind {
                        match rv {
                            RValue::Call { func, args } => {
                                if !call_safe(func, args) {
                                    loop_safe = false;
                                    break;
                                }
                            }
                            RValue::New { ctor: true, .. }
                            | RValue::NapiFrom(_)
                            | RValue::NapiInto(_)
                            | RValue::NapiCall(_)
                            | RValue::NapiNew(_)
                            | RValue::NapiExports(_) => {
                                loop_safe = false;
                                break;
                            }
                            _ => {}
                        }
                    }
                }
                if !loop_safe {
                    break;
                }
                if let Term::Call { func, args, .. } = &blk.term
                    && !call_safe(func, args)
                {
                    loop_safe = false;
                    break;
                }
            }
            if loop_safe {
                valid.push((arr_local, is_view_len));
            }
        }
        if valid.is_empty() {
            continue;
        }

        // Snapshot rewrite sites before mutating `body` (so `loop_defs` borrow ends cleanly).
        let mut rewrites: Vec<(BlockId, usize, usize)> = Vec::new();
        for &bb in &blocks {
            for (si, st) in body.blocks[bb as usize].stmts.iter().enumerate() {
                let op = match &st.kind {
                    StmtKind::Assign(Place::Local(_), RValue::Len(op)) => Some(op),
                    StmtKind::Assign(
                        Place::Local(_),
                        RValue::Call { func: Callee::Runtime("ts_array_view_len"), args },
                    ) if args.len() == 1 => Some(&args[0]),
                    _ => None,
                };
                if let Some(op) = op
                    && let Some(l) = operand_local_id(op)
                {
                    let base = peel_loop_local(l, &loop_defs);
                    if let Some(idx) = valid.iter().position(|&(a, _)| a == base) {
                        rewrites.push((bb, si, idx));
                    }
                }
            }
        }
        drop(loop_defs);

        let pads_set: HashSet<BlockId> = pads.iter().copied().collect();
        let Some(pre) = crate::mir::ensure_preheader(body, header, &inside, &pads_set) else {
            continue;
        };
        let span = body.blocks[header as usize].span;
        let mut hoisted_locals: Vec<LocalId> = Vec::with_capacity(valid.len());
        for &(arr_local, is_view_len) in &valid {
            let hoisted = body.new_temp(Ty::Num, Repr::Int);
            let rv = if is_view_len {
                RValue::Call {
                    func: Callee::Runtime("ts_array_view_len"),
                    args: vec![Operand::Copy(Place::Local(arr_local))],
                }
            } else {
                RValue::Len(Operand::Copy(Place::Local(arr_local)))
            };
            body.blocks[pre as usize].stmts.push(Stmt::new(
                StmtKind::Assign(Place::Local(hoisted), rv),
                span,
            ));
            hoisted_locals.push(hoisted);
            total += 1;
        }
        for (bb, si, idx) in rewrites {
            let hoisted = hoisted_locals[idx];
            if let StmtKind::Assign(_, rv) = &mut body.blocks[bb as usize].stmts[si].kind {
                *rv = RValue::Use(Operand::Copy(Place::Local(hoisted)));
            }
        }
        processed.extend(blocks);
        loops = Loops::of(body);
        pads = crate::mir::pad_blocks(body);
        uninitialised = uninitialised_reads(body);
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

    #[test]
    fn hoists_two_target_direct_closure_guard_and_nested_env_on_both_fast_loops() {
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
        let mut body = Body::new("poly_map_loop".into(), (Ty::Num, Repr::Int));
        let cb = body.new_local(fty.clone(), Repr::F64, None);
        let n = body.new_local(Ty::Num, Repr::Int, None);
        let i = body.new_local(Ty::Num, Repr::Int, None);
        let more = body.new_temp(Ty::Bool, Repr::Int);
        let code = body.new_temp(Ty::Undef, Repr::F64);
        let eq0 = body.new_temp(Ty::Bool, Repr::Int);
        let eq1 = body.new_temp(Ty::Bool, Repr::Int);
        let env1 = body.new_temp(Ty::Undef, Repr::F64);
        body.locals[env1 as usize].borrows = Some(cb);
        let inner_f = body.new_temp(fty, Repr::F64);
        let code_in = body.new_temp(Ty::Undef, Repr::F64);
        let eq_in = body.new_temp(Ty::Bool, Repr::Int);
        let res = body.new_temp(Ty::Num, Repr::F64);
        body.params.extend([cb, n]);

        // bb0: init, bb1: header, bb2: guard T0, bb3: T0 body,
        // bb4: guard T1, bb5: T1 env-guard inner, bb6: inner direct, bb7: inner fallback,
        // bb8: fallback, bb9: latch, bb10: exit, bb11: unwind pad.
        for _ in 0..12 {
            body.new_block();
        }
        assign(&mut body, 0, i, RValue::Use(Operand::Const(Const::Int(0))));
        body.blocks[0].term = Term::Goto(1);

        assign(&mut body, 1, more, RValue::Binary(BinOp::Lt, local(i), local(n)));
        body.blocks[1].term = Term::If { cond: local(more), then: 2, else_: 10 };

        assign(&mut body, 2, code, RValue::Load(Place::Field { base: cb, index: 0, owner: FieldOwner::Closure }));
        assign(&mut body, 2, eq0, RValue::Binary(BinOp::Eq, local(code), Operand::Const(Const::FnRef("lam_t0".into()))));
        body.blocks[2].term = Term::If { cond: local(eq0), then: 3, else_: 4 };

        body.blocks[3].term = Term::Call {
            func: Callee::Lambda { func: "lam_t0".into(), closure: local(cb) },
            args: vec![Operand::Const(Const::F64(1.0f64.to_bits())), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(res)),
            ret: 9,
            unwind: Some(11),
        };

        assign(&mut body, 4, eq1, RValue::Binary(BinOp::Eq, local(code), Operand::Const(Const::FnRef("lam_t1".into()))));
        body.blocks[4].term = Term::If { cond: local(eq1), then: 5, else_: 8 };

        assign(&mut body, 5, env1, RValue::Load(Place::Field { base: cb, index: 1, owner: FieldOwner::Closure }));
        assign(&mut body, 5, inner_f, RValue::Load(Place::Field { base: env1, index: 0, owner: FieldOwner::Env(0) }));
        assign(&mut body, 5, code_in, RValue::Load(Place::Field { base: inner_f, index: 0, owner: FieldOwner::Closure }));
        assign(&mut body, 5, eq_in, RValue::Binary(BinOp::Eq, local(code_in), Operand::Const(Const::FnRef("lam_inner".into()))));
        body.blocks[5].term = Term::If { cond: local(eq_in), then: 6, else_: 7 };

        body.blocks[6].term = Term::Call {
            func: Callee::Lambda { func: "lam_inner".into(), closure: local(inner_f) },
            args: vec![Operand::Const(Const::F64(2.0f64.to_bits())), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(res)),
            ret: 9,
            unwind: Some(11),
        };
        body.blocks[7].unlikely = true;
        body.blocks[7].term = Term::Call {
            func: Callee::Closure(local(inner_f)),
            args: vec![Operand::Const(Const::F64(2.0f64.to_bits())), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(res)),
            ret: 9,
            unwind: Some(11),
        };
        body.blocks[8].unlikely = true;
        body.blocks[8].term = Term::Call {
            func: Callee::Closure(local(cb)),
            args: vec![Operand::Const(Const::F64(1.0f64.to_bits())), Operand::Const(Const::Int(1))],
            dest: Some(Place::Local(res)),
            ret: 9,
            unwind: Some(11),
        };
        assign(&mut body, 9, i, RValue::Binary(BinOp::Add, local(i), Operand::Const(Const::Int(1))));
        body.blocks[9].term = Term::Goto(1);
        body.blocks[10].term = Term::Return(Some(local(i)));
        body.blocks[11].term = Term::Resume;

        assert!(crate::verify::verify(&body).is_ok());
        // 2 outer direct targets (`lam_t0`, `lam_t1`) + 1 nested env target (`lam_inner`) on `fast_1`.
        let hits = closure_guards(&mut body);
        assert_eq!(hits, 3);
        assert!(crate::verify::verify(&body).is_ok());
        // Must be idempotent on second invocation.
        assert_eq!(closure_guards(&mut body), 0);
        // Preheader must compare against both `lam_t0` and `lam_t1`.
        let pre_has = |name: &str| {
            body.blocks.iter().any(|b| {
                b.stmts.iter().any(|st| {
                    matches!(
                        &st.kind,
                        StmtKind::Assign(
                            Place::Local(_),
                            RValue::Binary(BinOp::Eq, _, Operand::Const(Const::FnRef(t)))
                        ) if t == name
                    )
                })
            })
        };
        assert!(pre_has("lam_t0"));
        assert!(pre_has("lam_t1"));
        assert!(pre_has("lam_inner"));
    }

    #[test]
    fn unboxes_loop_carried_unknown_f64_accumulator_and_reboxes_on_exit() {
        let mut body = Body::new("reduce_loop".into(), (Ty::Unknown, Repr::F64));
        let acc = body.new_local(Ty::Unknown, Repr::F64, None);
        let n = body.new_local(Ty::Num, Repr::Int, None);
        let i = body.new_local(Ty::Num, Repr::Int, None);
        let more = body.new_temp(Ty::Bool, Repr::Int);
        let tag = body.new_temp(Ty::Num, Repr::Int);
        let is_num = body.new_temp(Ty::Bool, Repr::Int);
        let a_f64 = body.new_temp(Ty::Num, Repr::F64);
        let next_f64 = body.new_temp(Ty::Num, Repr::F64);
        let boxed = body.new_temp(Ty::Unknown, Repr::F64);
        body.params.extend([acc, n]);

        // bb0: init, bb1: header, bb2: tag check, bb3: fast f64 add + rebox,
        // bb4: slow fallback call, bb5: latch, bb6: exit.
        for _ in 0..7 {
            body.new_block();
        }
        assign(&mut body, 0, i, RValue::Use(Operand::Const(Const::Int(0))));
        body.blocks[0].term = Term::Goto(1);

        assign(&mut body, 1, more, RValue::Binary(BinOp::Lt, local(i), local(n)));
        body.blocks[1].term = Term::If { cond: local(more), then: 2, else_: 6 };

        assign(&mut body, 2, tag, RValue::SumTag(local(acc)));
        assign(&mut body, 2, is_num, RValue::Binary(BinOp::Eq, local(tag), Operand::Const(Const::Int(5))));
        body.blocks[2].term = Term::If { cond: local(is_num), then: 3, else_: 4 };

        assign(
            &mut body,
            3,
            a_f64,
            RValue::SumGet { value: local(acc), ty: Ty::Num, slot: SumSlot::Box },
        );
        assign(
            &mut body,
            3,
            next_f64,
            RValue::Binary(BinOp::Add, local(a_f64), Operand::Const(Const::F64(1.0f64.to_bits()))),
        );
        assign(
            &mut body,
            3,
            boxed,
            RValue::SumNew {
                tag: 5,
                slot: SumSlot::Box,
                value: local(next_f64),
                desc: None,
                on_stack: false,
            },
        );
        assign(&mut body, 3, acc, RValue::Use(local(boxed)));
        body.blocks[3].term = Term::Goto(5);

        body.blocks[4].term = Term::Call {
            func: Callee::Static("slow_add".into()),
            args: vec![local(acc)],
            dest: Some(Place::Local(acc)),
            ret: 5,
            unwind: None,
        };

        assign(&mut body, 5, i, RValue::Binary(BinOp::Add, local(i), Operand::Const(Const::Int(1))));
        body.blocks[5].term = Term::Goto(1);

        body.blocks[6].term = Term::Return(Some(local(acc)));

        assert!(crate::verify::verify(&body).is_ok());
        assert!(crate::verify::check_initialised(&body).is_ok());
        assert_eq!(unbox_f64_accumulators(&mut body), 1);
        assert!(crate::verify::verify(&body).is_ok());
        assert!(crate::verify::check_initialised(&body).is_ok());
        // Idempotent on second run.
        assert_eq!(unbox_f64_accumulators(&mut body), 0);

        // Fast loop header (bb7) must have NO `SumTag`, `SumGet`, or `SumNew` in its cycle.
        let loops = Loops::of(&body);
        let fast_members = &loops.cycles[loops.cycle_of[&7]];
        for &bb in fast_members {
            for st in &body.blocks[bb as usize].stmts {
                assert!(
                    !matches!(
                        &st.kind,
                        StmtKind::Assign(
                            _,
                            RValue::SumTag(_) | RValue::SumGet { .. } | RValue::SumNew { .. }
                        )
                    ),
                    "fast loop bb{bb} must not contain SumTag/SumGet/SumNew"
                );
            }
            assert!(
                !matches!(&body.blocks[bb as usize].term, Term::Call { .. }),
                "slow call must be pruned from fast loop"
            );
        }
    }

    #[test]
    fn hoists_invariant_array_len_even_when_pushing_to_fresh_output_array() {
        let mut body = Body::new("map_len_hoist".into(), (Ty::Array(Arc::new(Ty::Unknown)), Repr::F64));
        let src = body.new_local(Ty::Array(Arc::new(Ty::Unknown)), Repr::F64, None);
        let out = body.new_local(Ty::Array(Arc::new(Ty::Unknown)), Repr::F64, None);
        let i = body.new_local(Ty::Num, Repr::Int, None);
        let len = body.new_temp(Ty::Num, Repr::Int);
        let more = body.new_temp(Ty::Bool, Repr::Int);
        let elem = body.new_temp(Ty::Unknown, Repr::F64);
        body.params.push(src);

        for _ in 0..4 {
            body.new_block();
        }
        assign(
            &mut body,
            0,
            out,
            RValue::Array { elem: Ty::Unknown, elem_repr: Repr::F64, items: vec![], on_stack: false },
        );
        assign(&mut body, 0, i, RValue::Use(Operand::Const(Const::Int(0))));
        body.blocks[0].term = Term::Goto(1);

        assign(&mut body, 1, len, RValue::Len(local(src)));
        assign(&mut body, 1, more, RValue::Binary(BinOp::Lt, local(i), local(len)));
        body.blocks[1].term = Term::If { cond: local(more), then: 2, else_: 3 };

        assign(
            &mut body,
            2,
            elem,
            RValue::Call {
                func: Callee::Runtime("ts_array_unknown_at"),
                args: vec![local(src), local(i)],
            },
        );
        body.blocks[2].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_array_push_unknown"),
                args: vec![local(out), local(elem)],
            }),
            Default::default(),
        ));
        assign(&mut body, 2, i, RValue::Binary(BinOp::Add, local(i), Operand::Const(Const::Int(1))));
        body.blocks[2].term = Term::Goto(1);

        body.blocks[3].term = Term::Return(Some(local(out)));

        assert!(crate::verify::verify(&body).is_ok());
        assert!(crate::verify::check_initialised(&body).is_ok());
        assert_eq!(hoist_invariant_lens(&mut body), 1);
        assert!(crate::verify::verify(&body).is_ok());
        assert!(crate::verify::check_initialised(&body).is_ok());
        // Idempotent on second run.
        assert_eq!(hoist_invariant_lens(&mut body), 0);
        // `RValue::Len` must now live in bb0 (reused preheader) and NOT in bb1 (loop header).
        assert!(body.blocks[0]
            .stmts
            .iter()
            .any(|st| matches!(&st.kind, StmtKind::Assign(_, RValue::Len(_)))));
        assert!(!body.blocks[1]
            .stmts
            .iter()
            .any(|st| matches!(&st.kind, StmtKind::Assign(_, RValue::Len(_)))));

        // Negative case: pushing to `src` itself must NOT hoist `Len(src)`.
        let mut mutating = Body::new("self_push".into(), (Ty::Num, Repr::Int));
        let a = mutating.new_local(Ty::Array(Arc::new(Ty::Unknown)), Repr::F64, None);
        let idx = mutating.new_local(Ty::Num, Repr::Int, None);
        let alen = mutating.new_temp(Ty::Num, Repr::Int);
        let cond = mutating.new_temp(Ty::Bool, Repr::Int);
        mutating.params.push(a);
        for _ in 0..4 {
            mutating.new_block();
        }
        assign(&mut mutating, 0, idx, RValue::Use(Operand::Const(Const::Int(0))));
        mutating.blocks[0].term = Term::Goto(1);
        assign(&mut mutating, 1, alen, RValue::Len(local(a)));
        assign(&mut mutating, 1, cond, RValue::Binary(BinOp::Lt, local(idx), local(alen)));
        mutating.blocks[1].term = Term::If { cond: local(cond), then: 2, else_: 3 };
        mutating.blocks[2].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_array_push_unknown"),
                args: vec![local(a), Operand::Const(Const::Undef)],
            }),
            Default::default(),
        ));
        assign(&mut mutating, 2, idx, RValue::Binary(BinOp::Add, local(idx), Operand::Const(Const::Int(1))));
        mutating.blocks[2].term = Term::Goto(1);
        mutating.blocks[3].term = Term::Return(Some(local(idx)));
        assert_eq!(hoist_invariant_lens(&mut mutating), 0);
    }
}
