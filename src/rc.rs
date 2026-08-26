//! Reference counting over the MIR.
//!
//! The shape is Perceus, from Reinking, Xie, de Moura and Leijen. The idea it
//! turns on: ownership is passed rather than shared, so most increments and
//! decrements cancel before anything is emitted. A value read for the last time
//! is *moved* into whatever consumes it, and a move needs no counting at all.
//! Only a read that is not the last one has to increment, and only a value that
//! nothing else took has to be released.
//!
//! That makes liveness the whole analysis. Walking a block backwards with the
//! set of locals still wanted afterwards gives, for free:
//!
//!   * the last read of a value, which becomes a move;
//!   * the point a value stops being wanted, which is where its release goes;
//!   * the edges a value dies on, when it is wanted in one successor and not
//!     another, which is where a release has to go on that edge alone.
//!
//! The third is the reason this is a graph pass and not a tree pass. A value
//! live down one arm of a branch and dead down the other has no single point in
//! the source where its release belongs.
//!
//! Two things keep it honest. Every counted local starts as null, and releasing
//! null does nothing, so a release on a path where the local was never assigned
//! is harmless rather than a crash. And a release is only emitted for a type
//! the runtime can actually release; the analysis covers every counted type, so
//! extending the runtime is a matter of widening `runtime_counts` and nothing
//! else.

#![allow(dead_code)]

use std::collections::{HashMap, HashSet};

use crate::mir::*;
use crate::ty::Ty;

/// Whether the runtime knows how to count a value of this type today.
///
/// The analysis below does not consult this: it reasons about every counted
/// type, so that widening this predicate is the only change needed as the
/// runtime grows headers for the rest.
pub fn runtime_counts(ty: &Ty) -> bool {
    matches!(
        ty.inner(),
        Ty::Str
            | Ty::Array(_)
            | Ty::Iter(_)
            | Ty::Map(..)
            | Ty::Set(_)
            | Ty::Class(_)
            | Ty::Shape(_)
            | Ty::Tuple(_)
            | Ty::Fn(_)
    ) || matches!(ty, Ty::Opt(inner, _) if !inner.is_ptr())
}

/// The pair of counting operations for a type the runtime names on its own.
///
/// A class, a structural object and a tuple are absent: their release is a
/// function the emitter writes from the layout, so it names those itself.
pub fn counting_ops(ty: &Ty) -> Option<(&'static str, &'static str)> {
    // A `number | undefined` is a pointer to a boxed double, so the outer type
    // is what decides here rather than what it is optional over.
    if matches!(ty, Ty::Opt(inner, _) if !inner.is_ptr()) {
        return Some(("ts_obj_dup", "ts_box_drop"));
    }
    match ty.inner() {
        Ty::Str => Some(("ts_str_dup", "ts_str_drop")),
        Ty::Array(_) => Some(("ts_array_dup", "ts_array_drop")),
        Ty::Iter(_) => Some(("ts_iter_dup", "ts_iter_drop")),
        Ty::Map(..) | Ty::Set(_) => Some(("ts_map_dup", "ts_map_drop")),
        Ty::Fn(_) => Some(("ts_obj_dup", "ts_closure_drop")),
        _ => None,
    }
}

/// Locals whose values this pass is responsible for.
fn counted(body: &Body, l: LocalId) -> bool {
    let d = &body.locals[l as usize];
    if d.borrowed {
        return false;
    }
    // A boxed local holds a cell rather than the value. The cell is an
    // allocation whatever it holds, and a lambda that captured the variable
    // shares it, so it is counted like anything else.
    if d.cell {
        return true;
    }
    if d.boxed {
        // A slot a runtime helper handed back points inside something else and
        // is not an allocation of its own.
        return false;
    }
    rc_managed(&d.ty) && runtime_counts(&d.ty)
}

/// Where a value came from decides whether holding onto it needs an increment.
///
/// Something freshly allocated arrives owned: the caller is the only holder and
/// storing it transfers that. Something read out of a place is borrowed, and
/// the place still holds it, so keeping a second reference has to say so.
fn produces_owned(rv: &RValue) -> bool {
    match rv {
        // The runtime's convention: helpers borrow their arguments and the
        // value they return belongs to the caller.
        RValue::Call { .. }
        | RValue::New { .. }
        | RValue::Array { .. }
        | RValue::Object { .. }
        | RValue::Tuple { .. }
        | RValue::Closure { .. }
        | RValue::NewCell(_)
        | RValue::Box(_) => true,
        // Concatenation allocates; the other operators do not produce
        // references at all.
        RValue::Binary(op, ..) => *op == BinOp::Concat,
        RValue::Use(o) => o.is_move(),
        RValue::Load(_) | RValue::Len(_) | RValue::Unary(..) | RValue::Cast { .. }
        | RValue::IsInstance { .. }
        | RValue::Unbox(_) | RValue::ToBits(_) | RValue::FromBits(..) => false,
    }
}

// ------------------------------------------------------------- liveness

/// A read of an interior pointer is a read of what it points into.
///
/// A runtime helper that hands back a slot, as `push`, `Map.get` and `pop` all
/// do, returns an address inside a counted object. The load or store that follows
/// dereferences it, so the object has to be alive at that point and not merely
/// at the call that produced the address. Without this the container's release
/// lands between the two.
fn through_borrows(body: &Body, reads: Vec<LocalId>) -> Vec<LocalId> {
    let mut out = reads;
    let mut i = 0;
    while i < out.len() {
        let l = out[i];
        i += 1;
        let Some(base) = body.locals.get(l as usize).and_then(|d| d.borrows) else {
            continue;
        };
        if !out.contains(&base) {
            out.push(base);
        }
    }
    out
}

/// The local a statement takes ownership of rather than borrowing.
///
/// Perceus's rule, and the reason most counting disappears: a read that
/// nothing wants afterwards is the last one, so the value is handed over
/// instead of shared. The increment the copy would have needed cancels against
/// the release its death would have emitted, and neither is written.
///
/// Only a bare `x = y` qualifies. Anything computed from `y` reads it through
/// an rvalue that may read it more than once, and one value is one release.
fn last_read_move(body: &Body, k: &StmtKind, live: &HashSet<LocalId>) -> Option<LocalId> {
    let StmtKind::Assign(place, RValue::Use(Operand::Copy(Place::Local(src)))) = k else {
        return None;
    };
    let src = *src;
    if !counted(body, src) || live.contains(&src) {
        return None;
    }
    // Moving an interior pointer would leave nothing naming the container it
    // points into, and the container has to outlive every load through it.
    if body.locals[src as usize].borrows.is_some() {
        return None;
    }
    // Whatever this stores into has to keep the value. A reference handed to
    // something that does not hold it belongs to nobody and never comes back.
    match place {
        Place::Local(w) => {
            if *w == src || !counted(body, *w) {
                return None;
            }
        }
        Place::Field { base, .. } | Place::Cell(base) => {
            if *base == src {
                return None;
            }
        }
        Place::Index { base, index } => {
            if *base == src || index.local() == Some(src) {
                return None;
            }
        }
        Place::Global(_) => {}
    }
    Some(src)
}

/// Locals read by a statement, and the local it writes.
fn statement_effects(k: &StmtKind) -> (Vec<LocalId>, Option<LocalId>) {
    let mut reads = Vec::new();
    let mut writes = None;
    match k {
        StmtKind::Assign(place, rv) => {
            match place {
                Place::Local(l) => writes = Some(*l),
                // Writing through a field, an index or a cell reads the base
                // rather than replacing it.
                Place::Field { base, .. } => reads.push(*base),
                Place::Cell(l) => reads.push(*l),
                Place::Index { base, index } => {
                    reads.push(*base);
                    if let Some(l) = index.local() {
                        reads.push(l);
                    }
                }
                Place::Global(_) => {}
            }
            rvalue_reads(rv, &mut |o: &Operand| {
                if let Some(l) = o.local() {
                    reads.push(l);
                }
            });
        }
        StmtKind::Eval(rv) => rvalue_reads(rv, &mut |o: &Operand| {
            if let Some(l) = o.local() {
                reads.push(l);
            }
        }),
        StmtKind::Dup(o) | StmtKind::Drop(o) => {
            if let Some(l) = o.local() {
                reads.push(l);
            }
        }
        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
    }
    (reads, writes)
}

fn rvalue_reads(rv: &RValue, op: &mut impl FnMut(&Operand)) {
    match rv {
        RValue::Use(o)
        | RValue::Unary(_, o)
        | RValue::Len(o)
        | RValue::IsInstance { value: o, .. }
        | RValue::NewCell(o)
        | RValue::Box(o)
        | RValue::Unbox(o)
        | RValue::ToBits(o)
        | RValue::FromBits(o, _) => op(o),
        RValue::Cast { val, .. } => op(val),
        RValue::Binary(_, a, b) => {
            op(a);
            op(b);
        }
        RValue::New { args: xs, .. }
        | RValue::Array { items: xs, .. }
        | RValue::Object { fields: xs, .. }
        | RValue::Tuple { items: xs, .. }
        | RValue::Closure { env: xs, .. } => {
            for x in xs {
                op(x);
            }
        }
        RValue::Call { func, args } => {
            for a in args {
                op(a);
            }
            if let Callee::Virtual { recv, .. }
            | Callee::Closure(recv)
            | Callee::Lambda { closure: recv, .. } = func
        {
                op(recv);
            }
        }
        RValue::Load(p) => match p {
            Place::Field { base, .. } | Place::Cell(base) => {
                op(&Operand::Copy(Place::Local(*base)))
            }
            Place::Index { base, index } => {
                op(&Operand::Copy(Place::Local(*base)));
                op(index);
            }
            Place::Local(l) => op(&Operand::Copy(Place::Local(*l))),
            Place::Global(_) => {}
        },
    }
}

fn terminator_reads(t: &Term) -> Vec<LocalId> {
    let mut reads = Vec::new();
    let mut op = |o: &Operand| {
        if let Some(l) = o.local() {
            reads.push(l);
        }
    };
    match t {
        Term::If { cond, .. } => op(cond),
        Term::Switch { scrutinee, .. } => op(scrutinee),
        Term::Call { func, args, .. } => {
            for a in args {
                op(a);
            }
            if let Callee::Virtual { recv, .. }
            | Callee::Closure(recv)
            | Callee::Lambda { closure: recv, .. } = func
        {
                op(recv);
            }
        }
        Term::Await { promise, .. } => op(promise),
        Term::Return(Some(o)) | Term::Throw(o) => op(o),
        _ => {}
    }
    reads
}

fn terminator_writes(t: &Term) -> Option<LocalId> {
    match t {
        Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } => Some(*l),
        _ => None,
    }
}

/// Backward liveness: which counted locals are still wanted on the way out of
/// each block.
fn live_out_sets(body: &Body) -> HashMap<BlockId, HashSet<LocalId>> {
    let n = body.blocks.len();
    let mut live_in: Vec<HashSet<LocalId>> = vec![HashSet::new(); n];
    let mut live_out: Vec<HashSet<LocalId>> = vec![HashSet::new(); n];

    // Reverse postorder reversed is a good order for a backward analysis, and
    // the loop runs to a fixed point regardless.
    let mut order = body.rpo();
    order.reverse();

    let mut changed = true;
    while changed {
        changed = false;
        for &b in &order {
            let mut out = HashSet::new();
            for s in body.successors(b) {
                out.extend(live_in[s as usize].iter().copied());
            }
            // A throw caught in this same frame resumes where the handler was
            // installed, and that block's own edge into the handler is what
            // releases. So everything live there is still held at the throw:
            // treating it as dead would release it a second time.
            if let Some(p) = body.blocks[b as usize].resume {
                out.extend(live_out[p as usize].iter().copied());
            }
            let mut cur = out.clone();

            let blk = &body.blocks[b as usize];
            if let Some(w) = terminator_writes(&blk.term) {
                cur.remove(&w);
            }
            for l in through_borrows(body, terminator_reads(&blk.term)) {
                cur.insert(l);
            }
            for st in blk.stmts.iter().rev() {
                let (reads, writes) = statement_effects(&st.kind);
                if let Some(w) = writes {
                    cur.remove(&w);
                }
                for l in through_borrows(body, reads) {
                    cur.insert(l);
                }
            }

            if cur != live_in[b as usize] || out != live_out[b as usize] {
                live_in[b as usize] = cur;
                live_out[b as usize] = out;
                changed = true;
            }
        }
    }

    live_in
        .iter()
        .enumerate()
        .map(|(i, _)| (i as BlockId, live_out[i].clone()))
        .collect()
}

fn live_in_sets(body: &Body) -> HashMap<BlockId, HashSet<LocalId>> {
    // Recomputing the in-sets from the out-sets is one more backward sweep and
    // keeps the two definitions in one place.
    let out = live_out_sets(body);
    let mut ins = HashMap::new();
    for b in 0..body.blocks.len() as BlockId {
        let mut cur = out[&b].clone();
        let blk = &body.blocks[b as usize];
        if let Some(w) = terminator_writes(&blk.term) {
            cur.remove(&w);
        }
        for l in through_borrows(body, terminator_reads(&blk.term)) {
            cur.insert(l);
        }
        for st in blk.stmts.iter().rev() {
            let (reads, writes) = statement_effects(&st.kind);
            if let Some(w) = writes {
                cur.remove(&w);
            }
            for l in through_borrows(body, reads) {
                cur.insert(l);
            }
        }
        ins.insert(b, cur);
    }
    ins
}

// ------------------------------------------------------------ insertion

pub struct Report {
    pub dups: usize,
    pub drops: usize,
    /// Increment and release pairs that cancelled, and so were never emitted.
    /// This is the number Perceus exists to make large.
    pub cancelled: usize,
}

/// The model, in three rules.
///
/// 1. A counted local owns what it holds, and starts holding nothing.
/// 2. Storing into one releases what was there and takes what arrives. A value
///    that arrives borrowed is incremented first; one that arrives owned is
///    not, because whatever produced it already counted it.
/// 3. Every read borrows. After the last read of a local, it lets go.
///
/// Together those never leak and never release twice, whatever the control
/// flow does, because every local's life is bounded by its own last read.
///
/// That is naive reference counting, and it is slow: a value stored and then
/// read once pays an increment and two releases for nothing. The pass that
/// follows cancels those, which is where Perceus gets its speed. Correctness
/// comes first so the cancellation has something to be checked against.
pub fn insert(body: &mut Body) -> Report {
    mark_frame_locals(body);
    mark_borrowed_params(body);
    mark_element_borrows(body);
    let mut report = Report { dups: 0, drops: 0, cancelled: 0 };
    if !(0..body.locals.len() as LocalId).any(|l| counted(body, l)) {
        return report;
    }

    // Every set is computed before anything is rewritten. The operations this
    // pass inserts are themselves reads, so measuring liveness afterwards would
    // measure the pass rather than the program.
    let live_out = live_out_sets(body);
    let live_in = live_in_sets(body);

    // Every block is rewritten against the original program, and nothing is
    // written into another block until all of them are done. Placing a release
    // into a successor as it is decided would let the next block's rewrite read
    // that release as if the program had asked for it, and release again.
    let mut pending: Vec<(BlockId, Vec<LocalId>)> = Vec::new();
    for b in 0..body.blocks.len() as BlockId {
        if let Some(after) = rewrite_block(body, b, &live_out, &mut report) {
            pending.push((b, after));
        }
    }
    for (b, dying) in pending {
        place_after_call(body, b, dying, &mut report);
    }
    insert_edge_drops(body, &live_out, &live_in, &mut report);
    seed_locals(body, &mut report);
    report
}

/// A local that names an element of a container without keeping it alive.
///
/// `const p = ps[i]` reads a pointer the array already holds. Counting it costs
/// an increment and a release per turn of the loop around it, and buys nothing
/// while the array itself is alive and still holds that element: the array's
/// own reference is what keeps the object there.
///
/// What makes that false is the array losing the element while the borrow is
/// live, which is a store through an index, or any call, since a call may pop
/// or splice or reassign. So the elision asks for a straight run of statements
/// in one block with neither in it. That is a narrow rule and deliberately so:
/// it is the shape a hot loop has, and it is the shape whose proof is one
/// sentence. `--rc-check` poisons a freed block, so a borrow that outlived its
/// element traps rather than reading rubbish.
fn mark_element_borrows(body: &mut Body) {
    for b in 0..body.blocks.len() as BlockId {
        for seed in element_borrow_seeds(body, b) {
            let Some(group) = borrow_group(body, b, seed) else { continue };
            for l in group {
                body.locals[l as usize].borrowed = true;
                body.locals[l as usize].borrows = Some(seed.1);
            }
        }
    }
}

/// Statements in this block that read an element out of a container, as
/// `(statement index, container)`.
fn element_borrow_seeds(body: &Body, b: BlockId) -> Vec<(usize, LocalId)> {
    let mut out = Vec::new();
    for (i, st) in body.blocks[b as usize].stmts.iter().enumerate() {
        let StmtKind::Assign(Place::Local(p), RValue::Load(Place::Index { base, .. })) = &st.kind
        else {
            continue;
        };
        if counted(body, *p) && !body.locals[*p as usize].boxed {
            out.push((i, *base));
        }
    }
    out
}

/// Every local the seeded value flows into by a bare copy, or `None` where any
/// of them is used in a way the elision cannot account for.
fn borrow_group(body: &Body, b: BlockId, seed: (usize, LocalId)) -> Option<Vec<LocalId>> {
    let (at, container) = seed;
    let stmts = &body.blocks[b as usize].stmts;
    let StmtKind::Assign(Place::Local(root), _) = &stmts[at].kind else { return None };
    let mut group = vec![*root];

    // The value may pass through temporaries on its way to the name the
    // program gave it, and each of those is the same borrow.
    let mut last = at;
    for (i, st) in stmts.iter().enumerate().skip(at + 1) {
        // A call may pop, splice or reassign the container, and a store
        // through an index may replace the very element being borrowed.
        if statement_calls(&st.kind) || stores_through_index(&st.kind) {
            break;
        }
        match &st.kind {
            StmtKind::Assign(Place::Local(q), RValue::Use(o))
                if o.local().is_some_and(|l| group.contains(&l)) =>
            {
                if !counted(body, *q) || body.locals[*q as usize].boxed {
                    return None;
                }
                group.push(*q);
                last = i;
            }
            _ => {
                if reads_any(&st.kind, &group) {
                    if !borrow_use_is_safe(&st.kind, &group) {
                        return None;
                    }
                    last = i;
                }
            }
        }
        // Reassigning the container releases the array the borrow points into.
        if let StmtKind::Assign(Place::Local(w), _) = &st.kind {
            if *w == container {
                break;
            }
        }
    }

    // Every read has to be inside the run just walked. One outside it is past
    // a call, in another block, or after the container changed.
    if !reads_confined(body, b, last, &group) {
        return None;
    }
    Some(group)
}

/// Whether a statement can run arbitrary code.
fn statement_calls(k: &StmtKind) -> bool {
    let rv = match k {
        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
        _ => return false,
    };
    matches!(rv, RValue::Call { .. } | RValue::New { .. })
}

fn stores_through_index(k: &StmtKind) -> bool {
    matches!(k, StmtKind::Assign(Place::Index { .. }, _))
}

fn reads_any(k: &StmtKind, group: &[LocalId]) -> bool {
    let (reads, _) = statement_effects(k);
    reads.iter().any(|l| group.contains(l))
}

/// The uses a borrow may be put to: reading one of its fields, and writing one.
/// Anything else either keeps the value somewhere the borrow does not cover or
/// hands it to something that might.
fn borrow_use_is_safe(k: &StmtKind, group: &[LocalId]) -> bool {
    match k {
        StmtKind::Assign(Place::Local(_), RValue::Load(Place::Field { base, .. })) => {
            group.contains(base)
        }
        StmtKind::Assign(Place::Field { base, .. }, rv) => {
            group.contains(base) && !rvalue_touches(rv, group)
        }
        _ => false,
    }
}

fn rvalue_touches(rv: &RValue, group: &[LocalId]) -> bool {
    let mut hit = false;
    rvalue_reads(rv, &mut |o: &Operand| {
        if o.local().is_some_and(|l| group.contains(&l)) {
            hit = true;
        }
    });
    hit
}

/// Whether every read of the group in the whole body falls inside this block,
/// at or before `last`.
fn reads_confined(body: &Body, b: BlockId, last: usize, group: &[LocalId]) -> bool {
    for (bi, blk) in body.blocks.iter().enumerate() {
        for (i, st) in blk.stmts.iter().enumerate() {
            if !reads_any(&st.kind, group) {
                continue;
            }
            if bi as BlockId != b || i > last {
                return false;
            }
        }
        if terminator_reads(&blk.term).iter().any(|l| group.contains(l)) {
            return false;
        }
    }
    true
}

/// A parameter the function only reads.
///
/// The convention is that an argument is borrowed: the caller holds it for the
/// whole call, and its own release lands where the call returns. So the callee
/// needs no reference of its own unless it keeps the value somewhere that
/// outlives the call, which means storing it into a container, building it into
/// an aggregate, returning it, throwing it, or copying it into a local that
/// might do any of those.
///
/// Every counted parameter was incremented on entry before this. On
/// `09_method_calls`, ten million calls to a one-line method, that was 15 ms
/// against 0.
fn mark_borrowed_params(body: &mut Body) {
    let params = body.params.clone();
    if params.is_empty() {
        return;
    }
    let mut retained: HashSet<LocalId> = HashSet::new();
    let note = |o: &Operand, retained: &mut HashSet<LocalId>| {
        if let Some(l) = o.local() {
            retained.insert(l);
        }
    };

    for b in &body.blocks {
        for st in &b.stmts {
            match &st.kind {
                StmtKind::Assign(place, rv) => {
                    // The base of a field or an index is inspected, not kept.
                    // What is stored *into* one is.
                    match rv {
                        // A local copy could go anywhere, so it counts.
                        RValue::Use(o) => note(o, &mut retained),
                        RValue::Load(Place::Local(l)) => {
                            retained.insert(*l);
                        }
                        RValue::New { args: xs, .. }
                        | RValue::Array { items: xs, .. }
                        | RValue::Object { fields: xs, .. }
                        | RValue::Tuple { items: xs, .. }
                        | RValue::Closure { env: xs, .. } => {
                            for x in xs {
                                note(x, &mut retained);
                            }
                        }
                        RValue::NewCell(o) | RValue::Box(o) | RValue::ToBits(o) => {
                            note(o, &mut retained)
                        }
                        _ => {}
                    }
                    let _ = place;
                }
                StmtKind::Eval(rv) => match rv {
                    RValue::New { args: xs, .. }
                    | RValue::Array { items: xs, .. }
                    | RValue::Object { fields: xs, .. }
                    | RValue::Tuple { items: xs, .. }
                    | RValue::Closure { env: xs, .. } => {
                        for x in xs {
                            note(x, &mut retained);
                        }
                    }
                    RValue::NewCell(o) | RValue::Box(o) | RValue::ToBits(o) => {
                        note(o, &mut retained)
                    }
                    _ => {}
                },
                _ => {}
            }
        }
        if let Term::Return(Some(o)) | Term::Throw(o) = &b.term {
            note(o, &mut retained);
        }
    }

    for p in params {
        if !retained.contains(&p) {
            body.locals[p as usize].borrowed = true;
        }
    }
}

/// A local every one of whose values the escape analysis kept in the frame.
///
/// Counting one is pure cost: nothing outlives the frame, so the count only
/// ever goes from one to zero, and passing the slot's address to a helper is
/// what stops LLVM promoting the object into registers. `09_method_calls` went
/// from 0 ms to 16 ms on exactly that. What still has to happen where the local
/// dies is releasing the fields it holds.
fn mark_frame_locals(body: &mut Body) {
    let n = body.locals.len();
    // A local is frame-only until something proves otherwise, and one copy from
    // a heap value is enough. The builder routes a `new` through a chain of
    // temporaries before it reaches the named local, so this follows copies to
    // a fixed point rather than looking only at the assignment that allocates.
    let mut heap = vec![false; n];
    let mut assigned = vec![false; n];
    let mut copies: Vec<Vec<LocalId>> = vec![Vec::new(); n];

    for &p in &body.params {
        heap[p as usize] = true;
    }
    for b in &body.blocks {
        for st in &b.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            let i = *l as usize;
            assigned[i] = true;
            match rv {
                RValue::New { on_stack: true, .. } => {}
                RValue::Use(o) => match o.place() {
                    Some(Place::Local(m)) => copies[i].push(*m),
                    _ => heap[i] = true,
                },
                RValue::Load(Place::Local(m)) => copies[i].push(*m),
                _ => heap[i] = true,
            }
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } = &b.term
        {
            assigned[*l as usize] = true;
            heap[*l as usize] = true;
        }
    }

    let mut changed = true;
    while changed {
        changed = false;
        for i in 0..n {
            if heap[i] {
                continue;
            }
            if copies[i].iter().any(|&m| heap[m as usize] || !assigned[m as usize]) {
                heap[i] = true;
                changed = true;
            }
        }
    }
    for i in 0..n {
        if assigned[i] && !heap[i] && !body.locals[i].boxed {
            body.locals[i].on_stack = true;
        }
    }
}

/// Returns the locals whose release has to land where this block's call
/// returns, rather than anywhere inside it.
fn rewrite_block(
    body: &mut Body,
    b: BlockId,
    live_out: &HashMap<BlockId, HashSet<LocalId>>,
    report: &mut Report,
) -> Option<Vec<LocalId>> {
    let mut live: HashSet<LocalId> = live_out[&b].clone();

    // The terminator runs after every statement, so its reads are considered
    // first when walking backwards.
    let term_reads = through_borrows(body, terminator_reads(&body.blocks[b as usize].term));
    let term_last: Vec<LocalId> = term_reads
        .iter()
        .copied()
        .filter(|l| counted(body, *l) && !live.contains(l))
        .collect();
    if let Some(w) = terminator_writes(&body.blocks[b as usize].term) {
        live.remove(&w);
    }
    for l in &term_reads {
        live.insert(*l);
    }

    // A value read for the last time by a terminator that hands it on goes with
    // it. One a call merely borrows has to be released, and that release cannot
    // sit at the end of this block: statements run before the terminator, so it
    // would free the arguments on the way into the call. It belongs where
    // control lands afterwards.
    let mut post_call: Vec<LocalId> = Vec::new();
    if !term_last.is_empty() && terminator_borrows(&body.blocks[b as usize].term) {
        let mut seen: HashSet<LocalId> = HashSet::new();
        for l in term_last {
            if seen.insert(l) {
                post_call.push(l);
            }
        }
    }

    let mut out: Vec<Stmt> = Vec::new();
    let stmts = std::mem::take(&mut body.blocks[b as usize].stmts);

    for st in stmts.into_iter().rev() {
        let span = st.span;
        let mut st = st;
        // Rule 0: hand the value over where this is its last read, so the pair
        // rules 1 and 3 would have emitted around it is never written at all.
        let moved = last_read_move(body, &st.kind, &live);
        if let Some(src) = moved {
            if let StmtKind::Assign(_, RValue::Use(o)) = &mut st.kind {
                *o = Operand::Move(Place::Local(src));
            }
        }
        let (reads, writes) = statement_effects(&st.kind);
        let reads = through_borrows(body, reads);

        let mut after: Vec<Stmt> = Vec::new();

        // Rule 3: a read that nothing wants afterwards is the last one. The
        // local being written here is excluded, because its old value is
        // handled by the assignment itself.
        //
        // A statement can read the same local more than once, as `s === s`
        // does. That is still one value and one release.
        let mut released: HashSet<LocalId> = HashSet::new();
        for l in reads.iter().copied() {
            if counted(body, l)
                && !live.contains(&l)
                && Some(l) != writes
                && Some(l) != moved
                && released.insert(l)
            {
                after.push(Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(l))), span));
                report.drops += 1;
            }
        }

        // Whether anything reads what this statement stores.
        let wanted_after = writes.is_some_and(|w| live.contains(&w));

        // An aggregate keeps what it is built from, so each counted element it
        // takes needs a reference of its own. This depends on the elements, not
        // on what the aggregate is assigned to: an object holding a string is
        // built the same way whether or not the object itself is counted.
        let mut kept: Vec<Stmt> = Vec::new();
        if let StmtKind::Assign(_, rv) | StmtKind::Eval(rv) = &st.kind {
            for src in aggregate_elements(rv) {
                if counted(body, src) {
                    kept.push(Stmt::new(
                        StmtKind::Dup(Operand::Copy(Place::Local(src))),
                        span,
                    ));
                    report.dups += 1;
                }
            }
        }

        let mut replaced: Option<(LocalId, RValue)> = None;
        if let (Some(w), StmtKind::Assign(Place::Local(_), rv)) = (writes, &st.kind) {
            if counted(body, w) {
                replaced = Some((w, rv.clone()));
            }
        }

        if let Some(w) = writes {
            live.remove(&w);
        }
        for l in reads {
            live.insert(l);
        }

        // The invariant every rule here maintains: a counted local holds a
        // value exactly while it is live. So the old value only needs releasing
        // when the local was still live on the way in; if it was already dead,
        // rule 3 released it where it died and the local holds nothing.
        // Releasing again would be a second release of the same value.
        let held_before = writes.is_some_and(|w| live.contains(&w));

        match replaced {
            None => {
                // A value stored somewhere other than a local is held by
                // whatever it was stored into. Without the increment the
                // container is left pointing at something the local is about to
                // release, which is a use after free rather than a leak.
                let mut retained: Vec<Stmt> = Vec::new();
                if let StmtKind::Assign(place, rv) = &st.kind {
                    let container = matches!(
                        place,
                        Place::Field { .. } | Place::Index { .. } | Place::Cell(_) | Place::Global(_)
                    );
                    if container && !produces_owned(rv) {
                        if let Some(src) = stored_local(rv) {
                            if counted(body, src) {
                                retained.push(Stmt::new(
                                    StmtKind::Dup(Operand::Copy(Place::Local(src))),
                                    span,
                                ));
                                report.dups += 1;
                            }
                        }
                    }
                }
                for s in after.into_iter().rev() {
                    out.push(s);
                }
                out.push(st);
                for d in retained {
                    out.push(d);
                }
                for k in kept {
                    out.push(k);
                }
            }
            Some((w, rv)) => {
                // The new value is computed into a temporary before the old one
                // is released, so `s = s + x` does not release s while the
                // concatenation still needs it.
                let ty = body.locals[w as usize].ty.clone();
                let repr = body.repr_of(w);
                let tmp = body.new_temp(ty, repr);
                // The temporary stands in for the local, so it holds whatever
                // the local holds: a frame object stays one, and a cell stays a
                // cell rather than becoming the value it points at.
                body.locals[tmp as usize].on_stack = body.locals[w as usize].on_stack;
                body.locals[tmp as usize].boxed = body.locals[w as usize].boxed;
                body.locals[tmp as usize].cell = body.locals[w as usize].cell;

                for s in after.into_iter().rev() {
                    out.push(s);
                }
                // Stored and never read: release it at once rather than
                // carrying a value nothing wants to the end of its block.
                if !wanted_after {
                    out.push(Stmt::new(
                        StmtKind::Drop(Operand::Copy(Place::Local(w))),
                        span,
                    ));
                    report.drops += 1;
                }
                out.push(Stmt::new(
                    StmtKind::Assign(
                        Place::Local(w),
                        RValue::Use(Operand::Move(Place::Local(tmp))),
                    ),
                    span,
                ));
                if held_before {
                    out.push(Stmt::new(
                        StmtKind::Drop(Operand::Copy(Place::Local(w))),
                        span,
                    ));
                    report.drops += 1;
                }
                if !produces_owned(&rv) {
                    out.push(Stmt::new(
                        StmtKind::Dup(Operand::Copy(Place::Local(tmp))),
                        span,
                    ));
                    report.dups += 1;
                }
                out.push(Stmt::new(StmtKind::Assign(Place::Local(tmp), rv), span));
                for k in kept {
                    out.push(k);
                }
            }
        }
    }

    out.reverse();
    body.blocks[b as usize].stmts = out;
    if post_call.is_empty() {
        None
    } else {
        Some(post_call)
    }
}

/// Put releases on the path a call returns to, rather than before it.
fn place_after_call(body: &mut Body, b: BlockId, dying: Vec<LocalId>, report: &mut Report) {
    let ret = match &body.blocks[b as usize].term {
        Term::Call { ret, .. } | Term::Await { ret, .. } => *ret,
        // Nothing else both borrows and continues, so there is nowhere else to
        // put them and nothing that needs them put there.
        _ => return,
    };
    let span = body.blocks[b as usize].span;
    let drops: Vec<Stmt> = dying
        .iter()
        .map(|l| Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(*l))), span))
        .collect();
    report.drops += drops.len();

    // Where more than one call returns to the same block, each needs its own
    // landing spot or one call's releases run for another's arguments.
    let preds = body.predecessors();
    if preds.get(&ret).map(|p| p.len() == 1).unwrap_or(false) {
        let mut head = drops;
        head.extend(std::mem::take(&mut body.blocks[ret as usize].stmts));
        body.blocks[ret as usize].stmts = head;
        return;
    }
    let shim = body.new_block();
    body.blocks[shim as usize].stmts = drops;
    body.blocks[shim as usize].term = Term::Goto(ret);
    body.blocks[shim as usize].span = span;
    if let Term::Call { ret: r, .. } | Term::Await { ret: r, .. } =
        &mut body.blocks[b as usize].term
    {
        *r = shim;
    }
}

/// The locals an aggregate takes and keeps.
///
/// `New` is not among them: a constructor stores through ordinary field
/// assignments, which take their own reference already, so counting here as
/// well would take two for one.
fn aggregate_elements(rv: &RValue) -> Vec<LocalId> {
    let xs = match rv {
        RValue::Array { items: xs, .. }
        | RValue::Object { fields: xs, .. }
        | RValue::Tuple { items: xs, .. }
        | RValue::Closure { env: xs, .. } => xs,
        RValue::NewCell(o) | RValue::Box(o) => return o.local().into_iter().collect(),
        _ => return Vec::new(),
    };
    xs.iter().filter_map(|o| o.local()).collect()
}

/// The local an rvalue stores verbatim, when it stores one.
fn stored_local(rv: &RValue) -> Option<LocalId> {
    match rv {
        RValue::Use(o) => o.local(),
        RValue::Load(Place::Local(l)) => Some(*l),
        _ => None,
    }
}

/// Whether a terminator merely inspects the values it reads, rather than
/// handing them on to someone who will release them.
fn terminator_borrows(t: &Term) -> bool {
    match t {
        // A returned or thrown value goes to whoever catches it.
        Term::Return(_) | Term::Throw(_) => false,
        // Helpers borrow their arguments, so what they read is still ours.
        Term::Call { .. } | Term::Await { .. } => true,
        Term::If { .. } | Term::Switch { .. } => true,
        _ => true,
    }
}

/// A value wanted in one successor and not another dies on the edge between
/// them, which is a point no statement in either block occupies.
fn insert_edge_drops(
    body: &mut Body,
    live_out: &HashMap<BlockId, HashSet<LocalId>>,
    live_in: &HashMap<BlockId, HashSet<LocalId>>,
    report: &mut Report,
) {
    let counted_locals: Vec<LocalId> = (0..body.locals.len() as LocalId)
        .filter(|l| counted(body, *l))
        .collect();

    let mut edges: Vec<(BlockId, BlockId, Vec<LocalId>)> = Vec::new();
    for b in 0..body.blocks.len() as BlockId {
        let out = &live_out[&b];
        for s in body.successors(b) {
            let dying: Vec<LocalId> = counted_locals
                .iter()
                .copied()
                .filter(|l| out.contains(l) && !live_in[&s].contains(l))
                .collect();
            if !dying.is_empty() {
                edges.push((b, s, dying));
            }
        }
    }
    if edges.is_empty() {
        return;
    }

    let preds = body.predecessors();
    for (from, to, dying) in edges {
        let drops: Vec<Stmt> = dying
            .iter()
            .map(|l| {
                Stmt::new(
                    StmtKind::Drop(Operand::Copy(Place::Local(*l))),
                    body.blocks[from as usize].span,
                )
            })
            .collect();
        report.drops += drops.len();

        // Where the edge is the only way in, the releases can go at the top of
        // the target rather than in a block of their own.
        if preds.get(&to).map(|p| p.len() == 1).unwrap_or(false) {
            let mut head = drops;
            head.extend(std::mem::take(&mut body.blocks[to as usize].stmts));
            body.blocks[to as usize].stmts = head;
            continue;
        }
        let span = body.blocks[from as usize].span;
        let shim = body.new_block();
        body.blocks[shim as usize].stmts = drops;
        body.blocks[shim as usize].term = Term::Goto(to);
        body.blocks[shim as usize].span = span;
        redirect(&mut body.blocks[from as usize].term, to, shim);
    }
}

fn redirect(t: &mut Term, from: BlockId, to: BlockId) {
    let swap = |b: &mut BlockId| {
        if *b == from {
            *b = to;
        }
    };
    match t {
        Term::Goto(b) => swap(b),
        Term::If { then, else_, .. } => {
            swap(then);
            swap(else_);
        }
        Term::Switch { arms, default, .. } => {
            for (_, b) in arms {
                swap(b);
            }
            swap(default);
        }
        Term::Call { ret, unwind, .. } | Term::Await { ret, unwind, .. } => {
            swap(ret);
            if let Some(u) = unwind {
                swap(u);
            }
        }
        _ => {}
    }
}

/// Rule 1: a counted local starts holding nothing, and a parameter starts
/// holding a reference of its own.
///
/// Starting at null is what makes a release on a path where the local was never
/// assigned harmless rather than a crash, since releasing null does nothing.
/// Without it every release would have to prove the local had been written on
/// every path reaching it, which is a second analysis for no gain.
///
/// A parameter is different: it arrives borrowed, because a call does not hand
/// its arguments over. Incrementing on entry makes the callee a real owner, so
/// the same rules apply to it as to anything else and its last read releases
/// what the callee holds rather than what the caller does. Perceus removes most
/// of these again by proving the parameter is only borrowed; until then one
/// increment per counted parameter is the price of being right.
fn seed_locals(body: &mut Body, report: &mut Report) {
    let mut head: Vec<Stmt> = Vec::new();
    let span = body.blocks[ENTRY as usize].span;

    for l in 0..body.locals.len() as LocalId {
        if !counted(body, l) {
            continue;
        }
        if body.params.contains(&l) {
            head.push(Stmt::new(StmtKind::Dup(Operand::Copy(Place::Local(l))), span));
            report.dups += 1;
        } else {
            head.push(Stmt::new(
                StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Const(Const::Undef))),
                span,
            ));
        }
    }
    if head.is_empty() {
        return;
    }
    head.extend(std::mem::take(&mut body.blocks[ENTRY as usize].stmts));
    body.blocks[ENTRY as usize].stmts = head;
}
