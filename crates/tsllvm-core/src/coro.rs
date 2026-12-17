//! Async functions, as state machines rather than as threads.
//!
//! A stackful coroutine costs a stack, a task, and two context switches every
//! time it parks. This pass replaces all of it. An async body becomes an
//! ordinary function that may be called more than once: its frame is a heap
//! object holding the locals that are live across an `await` and an integer
//! saying where to carry on, and `await` returns to whoever called it. That is
//! what Rust, C++20, C# and every JavaScript engine do, and for the same
//! reasons: the frame is exactly as big as the live set instead of 128 KB,
//! resuming is a call, and an exception raised inside a task unwinds through
//! ordinary frames because that is all a task is now.
//!
//! Each `Term::Await` becomes four blocks:
//!
//! ```text
//!   at:      may this await take its value without yielding?
//!   park:    write the resume index, spill the live set, register as a
//!            waiter, and return to whoever called this body
//!   resume:  reached from the dispatch switch; reload the live set
//!   take:    read the value out, which throws where the promise rejected
//! ```
//!
//! The question in `at` used to be "has the promise settled", and that is a
//! different question with the same answer most of the time. `await` yields
//! whatever it is given, so a body that awaits a resolved promise still comes
//! back a turn later and whatever its caller does next happens first; taking
//! the value inline printed those the wrong way round, and every async example
//! passed while it did.
//!
//! `ts_await_ready` asks the real question, which has two yes answers. A
//! `then` reaction was parked on its source before its body ever ran, so the
//! turn it owes is already spent. And a task the scheduler resumed, with an
//! empty ready queue behind it, has nothing that could run in the turn it
//! would yield, so yielding and being resumed is the same program as carrying
//! on. Between them they keep the fast path for the shape that had it, at a
//! load and a branch, and `tests/conformance/await_ordering.ts` holds every
//! line of that.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::mir::*;
use crate::ty::{Repr, Ty};

/// Turn every `await` in this body into a park and a resume point.
///
/// A body that is not a coroutine can still contain awaits: a module's top
/// level can await, and there is no coroutine to park there, so those keep
/// driving the event loop.
pub fn split(body: &mut Body, frames: &mut [Vec<FrameSlot>]) {
    let awaits: Vec<BlockId> = (0..body.blocks.len() as BlockId)
        .filter(|b| {
            matches!(
                body.blocks[*b as usize].term,
                Term::Await { .. } | Term::Yield { .. }
            )
        })
        .collect();
    if awaits.is_empty() {
        return;
    }
    let Some(frame) = body.coroutine.as_ref().map(|c| c.frame) else {
        for b in awaits {
            lower_blocking_await(body, b);
        }
        return;
    };

    let live_out = crate::mir::live_out_sets(body);

    // The first slot this pass appends is the resume index. Everything after
    // it is one local's spill slot, shared by every `await` that spills it.
    let state_slot = frames[frame as usize].len() as u32;
    frames[frame as usize].push(FrameSlot { ll: "i64", ty: Ty::Num, cell: false, env: None });
    if let Some(c) = &mut body.coroutine {
        c.state_slot = Some(state_slot);
    }

    let frame_local = body.params[0];
    let mut slot_of: HashMap<LocalId, u32> = HashMap::default();
    let mut targets: Vec<(i64, BlockId)> = Vec::new();

    for (i, at) in awaits.iter().enumerate() {
        let state = i as i64 + 1;
        let spill = spill_set(body, *at, &live_out);
        for l in &spill {
            if slot_of.contains_key(l) {
                continue;
            }
            let d = &body.locals[*l as usize];
            let ll = if d.boxed { "ptr" } else { d.ty.ll_held(d.repr) };
            let slot = frames[frame as usize].len() as u32;
            frames[frame as usize].push(FrameSlot { ll, ty: d.ty.clone(), cell: d.boxed, env: None });
            slot_of.insert(*l, slot);
        }
        let at_ctx = Ctx { frame, frame_local, state_slot };
        targets.push((state, rewrite_await(body, *at, state, &spill, &slot_of, &at_ctx)));
    }

    install_dispatch(body, &Ctx { frame, frame_local, state_slot }, &targets);
}

/// What catches an exception leaving a coroutine body.
///
/// Nothing may leave one: the scheduler that resumes it is the event loop,
/// which has no handler, so an unwind that walked off the body would find
/// none anywhere and report the exception uncaught before a `finally` inside
/// it had run. The body was once its own catch-all, which made every call in
/// it an `invoke`, and a value live across an `invoke` is one the register
/// allocator cannot split around it: an accumulator in a loop whose only call
/// was a cold fallback stayed in memory for every iteration.
///
/// So the body becomes `<name>.inner`, an ordinary body whose pads release
/// what it holds and `Resume`, and a guard takes its name: it calls the body
/// under the one catch-all, which settles the task's promise with what was
/// thrown. The scheduler holds the guard, having been handed the name. The
/// body is kept out of it, or LLVM's inliner would make every call an
/// `invoke` again.
pub fn guard(body: &mut Body) -> Option<Body> {
    body.coroutine.as_ref()?;
    let name = std::mem::take(&mut body.name);
    body.name = format!("{name}.inner");
    body.noinline = true;
    let mut g = Body::new(name, (Ty::Void, Repr::Int));
    let params: Vec<LocalId> = body.params.iter().map(|&p| {
        let decl = &body.locals[p as usize];
        g.new_local(decl.ty.clone(), decl.repr, decl.name.clone())
    }).collect();
    g.params = params.clone();
    let entry = g.new_block();
    let done = g.new_block();
    let pad = g.new_block();
    g.blocks[entry as usize].term = Term::Call {
        func: Callee::Static(body.name.clone()),
        args: params.iter().map(|&p| Operand::Copy(Place::Local(p))).collect(),
        dest: None,
        ret: done,
        unwind: Some(pad),
    };
    g.blocks[done as usize].term = Term::Return(None);
    let reject = rejection_helper(body);
    g.blocks[pad as usize].catches = true;
    g.blocks[pad as usize].stmts.push(Stmt::new(
        StmtKind::Eval(RValue::Call { func: Callee::Runtime(reject), args: Vec::new() }),
        Default::default(),
    ));
    g.blocks[pad as usize].term = Term::Return(None);
    Some(g)
}

pub fn rejection_helper(body: &Body) -> &'static str {
    if body.is_generator && !body.is_async { "ts_gen_reject_current" }
    else { "ts_task_reject_current" }
}

/// Where this body's frame is and how to reach it.
struct Ctx {
    frame: u32,
    frame_local: LocalId,
    state_slot: u32,
}

impl Ctx {
    fn slot(&self, index: u32) -> Place {
        Place::Field { base: self.frame_local, index, owner: FieldOwner::Frame(self.frame) }
    }
}

/// What has to survive the park: everything wanted after the `await`, plus the
/// promise, because the value is read out of it once it settles.
///
/// The destination is excluded. The resume writes it rather than reading it,
/// and reloading it would read a slot nothing has filled.
///
/// This is where a `for` loop containing an `await` is either right or wrong.
/// Its induction variable is live across the split, so it lands in the frame
/// like everything else instead of in a register the park throws away.
fn spill_set(
    body: &Body,
    at: BlockId,
    live_out: &HashMap<BlockId, HashSet<LocalId>>,
) -> Vec<LocalId> {
    let (promise, dest) = match &body.blocks[at as usize].term {
        Term::Await { promise, dest, .. } => (Some(promise), dest.clone()),
        // A `yield` hands its value out and keeps nothing: the value is gone
        // by the time the generator is resumed, so only what the body still
        // wants afterwards is spilled.
        Term::Yield { .. } => (None, None),
        _ => unreachable!("not a suspension point"),
    };
    let mut set: HashSet<LocalId> = live_out[&at].clone();
    if let Some(Place::Local(w)) = &dest {
        set.remove(w);
    }
    if let Some(l) = promise.and_then(|p| p.local()) {
        set.insert(l);
    }
    let mut out: Vec<LocalId> = set
        .into_iter()
        .filter(|l| !matches!(body.locals[*l as usize].ty, Ty::Void | Ty::Never))
        .collect();
    // Slots are handed out in this order, so it has to be stable across runs.
    out.sort_unstable();
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum YieldOwnership {
    /// May trace to a borrowed load, parameter, stack/cell local, or unknown source.
    NotOwned,
    /// Only persistent constants or already-visited copy-cycle edges seen so far.
    Persistent,
    /// Traces solely to owned producers (with optional persistent constants).
    Owned,
}

/// Whether `target` is a non-borrowed, non-stack local whose definitions all
/// come from owned producers (possibly through zero-alloc copies/retags), with
/// at least one non-persistent owned source.
///
/// Marking `RValue::ToBits(Operand::Move(Place::Local(target)))` when `target`
/// is dead after `yield` tells `own/count.rs` (`moved_locals` + `copies_into`)
/// to move ownership along the copy chain into `target`, so `Dup(target);
/// ToBits(Move(target)); Drop(target)` lands on the same local in one block
/// and `coalesce` cancels the dead `rc = 2; rc = 1` pair completely.
fn yield_traces_to_owned(body: &Body, target: LocalId) -> bool {
    fn walk(body: &Body, target: LocalId, visited: &mut HashSet<LocalId>) -> YieldOwnership {
        if !visited.insert(target) {
            return YieldOwnership::Persistent;
        }
        let Some(d) = body.locals.get(target as usize) else {
            return YieldOwnership::NotOwned;
        };
        if body.params.contains(&target)
            || d.borrowed
            || d.on_stack
            || d.cell
            || d.boxed
            || d.region.is_some()
            || d.borrows.is_some()
            || d.drop_flag.is_some()
        {
            return YieldOwnership::NotOwned;
        }
        let mut saw_owned = false;
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(Place::Local(w), rv) = &st.kind else {
                    continue;
                };
                if *w != target {
                    continue;
                }
                match rv {
                    RValue::Use(Operand::Const(Const::Null | Const::Undef | Const::Str(_)))
                    | RValue::UnionTag { .. } => {}
                    RValue::Use(
                        Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m)),
                    ) => {
                        if *m != target {
                            match walk(body, *m, visited) {
                                YieldOwnership::NotOwned => return YieldOwnership::NotOwned,
                                YieldOwnership::Owned => saw_owned = true,
                                YieldOwnership::Persistent => {}
                            }
                        }
                    }
                    RValue::SumNew {
                        slot: crate::ty::SumSlot::Ptr,
                        value: Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m)),
                        ..
                    } if !matches!(
                        body.locals.get(*m as usize).map(|md| md.ty.inner()),
                        Some(Ty::BigInt)
                    ) =>
                    {
                        if *m != target {
                            match walk(body, *m, visited) {
                                YieldOwnership::NotOwned => return YieldOwnership::NotOwned,
                                YieldOwnership::Owned => saw_owned = true,
                                YieldOwnership::Persistent => {}
                            }
                        }
                    }
                    RValue::SumRetag {
                        value: Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m)),
                        ..
                    } => {
                        if *m != target {
                            match walk(body, *m, visited) {
                                YieldOwnership::NotOwned => return YieldOwnership::NotOwned,
                                YieldOwnership::Owned => saw_owned = true,
                                YieldOwnership::Persistent => {}
                            }
                        }
                    }
                    RValue::Call { .. }
                    | RValue::New { .. }
                    | RValue::NativeNew { .. }
                    | RValue::Array { .. }
                    | RValue::Object { .. }
                    | RValue::Tuple { .. }
                    | RValue::Closure { .. }
                    | RValue::NewCell(_)
                    | RValue::Box(..)
                    | RValue::SumNew { .. }
                    | RValue::IfaceNew { .. }
                    | RValue::ViewOf { .. }
                    | RValue::Recast { .. }
                    | RValue::Member { .. }
                    | RValue::ConcatN(_)
                    | RValue::AppendN(_)
                    | RValue::FromBits(..)
                    | RValue::NapiFrom(_)
                    | RValue::Binary(BinOp::Concat, ..) => {
                        saw_owned = true;
                    }
                    _ => return YieldOwnership::NotOwned,
                }
            }
            if terminator_writes(&blk.term) == Some(target) {
                saw_owned = true;
            }
        }
        if saw_owned {
            YieldOwnership::Owned
        } else {
            YieldOwnership::Persistent
        }
    }
    let mut visited = HashSet::default();
    walk(body, target, &mut visited) == YieldOwnership::Owned
}

/// Rewrite one `await`, and answer with the block the dispatch switch sends
/// this resume index to.
fn rewrite_await(
    body: &mut Body,
    at: BlockId,
    state: i64,
    spill: &[LocalId],
    slot_of: &HashMap<LocalId, u32>,
    cx: &Ctx,
) -> BlockId {
    let suspend = match &body.blocks[at as usize].term {
        Term::Await { promise, dest, ret, unwind } => {
            Suspend::Await { promise: promise.clone(), dest: dest.clone(), ret: *ret, unwind: *unwind }
        }
        Term::Yield { value, ret } => Suspend::Yield { value: value.clone(), ret: *ret },
        _ => unreachable!("not a suspension point"),
    };
    let span = body.blocks[at as usize].span;

    let park = body.new_block();
    let resume = body.new_block();
    let take = body.new_block();
    for b in [park, resume, take] {
        body.blocks[b as usize].span = span;
    }

    match &suspend {
        // Every `await` parks but one. Taking the value inline whenever the
        // promise had settled was a third faster and observably wrong:
        // `await` yields whatever it is given, so a caller that logs after
        // starting a task has to print before the task's continuation does,
        // and that printed after.
        //
        // The exception is a `then` reaction, whose body is an `await` of the
        // promise it was registered on and which was parked on that promise
        // before the body ever ran. `ts_await_ready` is that question rather
        // than "has it settled", which is what the test used to ask.
        Suspend::Await { promise, .. } => {
            let ready = body.new_temp(Ty::Bool, Repr::Int);
            let blk = &mut body.blocks[at as usize];
            blk.stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(ready),
                    RValue::Call {
                        func: Callee::Runtime("ts_await_ready"),
                        args: vec![promise.clone()],
                    },
                ),
                span,
            ));
            blk.term =
                Term::If { cond: Operand::Copy(Place::Local(ready)), then: take, else_: park };
        }
        // A `yield` has nothing to wait on: it always hands its value over and
        // suspends. The value goes to the generator before the frame is
        // written, so a release placed on the spill cannot reach it first.
        Suspend::Yield { value, .. } => {
            let bits = body.new_temp(Ty::Num, Repr::Int);
            // The generator holds what it hands over until the next `next()`
            // or until it is dropped, so it takes a reference of its own.
            // Packing the value into bits is an ordinary borrowed read, and
            // the release pass lets the local go straight after it.
            let counted = value
                .local()
                .is_some_and(|l| crate::own::table::runtime_counts(&body.locals[l as usize].ty));
            let to_bits_val = match value {
                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))
                    if counted
                        && !spill.contains(l)
                        && yield_traces_to_owned(body, *l) =>
                {
                    Operand::Move(Place::Local(*l))
                }
                _ => value.clone(),
            };
            // An async generator hands its value to a task rather than to a
            // caller on the stack, because the step it settles may be several
            // turns away. Which of the two this is decides nothing else: the
            // split is the same, and so is the frame.
            let hand_over =
                if body.is_async { "ts_agen_yield" } else { "ts_gen_yield" };
            let blk = &mut body.blocks[at as usize];
            if counted {
                blk.stmts.push(Stmt::new(StmtKind::Dup(value.clone()), span));
            }
            blk.stmts.push(Stmt::new(
                StmtKind::Assign(Place::Local(bits), RValue::ToBits(to_bits_val)),
                span,
            ));
            blk.stmts.push(Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Runtime(hand_over),
                    args: vec![Operand::Copy(Place::Local(bits))],
                }),
                span,
            ));
            blk.term = Term::Goto(park);
        }
    }

    let mut parked = vec![Stmt::new(
        StmtKind::Assign(
            cx.slot(cx.state_slot),
            RValue::Use(Operand::Const(Const::Int(state))),
        ),
        span,
    )];
    for l in spill {
        parked.push(Stmt::new(
            StmtKind::Assign(
                cx.slot(slot_of[l]),
                RValue::Use(Operand::Copy(Place::Local(*l))),
            ),
            span,
        ));
    }
    if let Suspend::Await { promise, .. } = &suspend {
        parked.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Runtime("ts_task_park"),
                args: vec![promise.clone()],
            }),
            span,
        ));
    }
    body.blocks[park as usize].stmts = parked;
    body.blocks[park as usize].term = Term::Park;

    // A plain reload. The park below stores into the same slot every time
    // round a loop, and a store now releases what the slot held, so the
    // previous turn's value is not stranded there.
    body.blocks[resume as usize].stmts = spill
        .iter()
        .map(|l| {
            Stmt::new(
                StmtKind::Assign(Place::Local(*l), RValue::Load(cx.slot(slot_of[l]))),
                span,
            )
        })
        .collect();
    body.blocks[resume as usize].term = Term::Goto(take);

    body.blocks[take as usize].term = match suspend {
        Suspend::Await { promise, dest, ret, unwind } => {
            // Taking the value needs the promise the resume path just
            // reloaded, so it reads the place rather than moving out of it.
            // A captured variable's place is its cell's content, and reading
            // the local instead handed the runtime the cell.
            let p = match promise {
                Operand::Move(place) => Operand::Copy(place),
                other => other,
            };
            Term::Call {
                func: Callee::Runtime("ts_await_value"),
                args: vec![p],
                dest,
                ret,
                unwind,
            }
        }
        // Resuming a generator carries on where it stopped. `next()` takes no
        // argument here, so a `yield` produces nothing to bind.
        Suspend::Yield { ret, .. } => Term::Goto(ret),
    };
    resume
}

/// What a suspension point suspends on.
enum Suspend {
    Await { promise: Operand, dest: Option<Place>, ret: BlockId, unwind: Option<BlockId> },
    Yield { value: Operand, ret: BlockId },
}

/// Make the entry block a switch on the resume index.
///
/// What was in the entry block moves into a block of its own: those are the
/// loads that unpack the parameters out of the frame, and they belong to the
/// first call only. A resume skips them and reloads its locals from their
/// spill slots instead.
fn install_dispatch(body: &mut Body, cx: &Ctx, targets: &[(i64, BlockId)]) {
    let first = body.new_block();
    let span = body.blocks[ENTRY as usize].span;
    {
        let (head, tail) = body.blocks.split_at_mut(first as usize);
        let entry = &mut head[ENTRY as usize];
        let first_b = &mut tail[0];
        first_b.stmts = std::mem::take(&mut entry.stmts);
        first_b.term = std::mem::replace(&mut entry.term, Term::Unreachable);
        first_b.span = span;
        first_b.catches = entry.catches;
        entry.catches = false;
    }

    let state = body.new_temp(Ty::Num, Repr::Int);
    body.blocks[ENTRY as usize].stmts.push(Stmt::new(
        StmtKind::Assign(Place::Local(state), RValue::Load(cx.slot(cx.state_slot))),
        span,
    ));
    body.blocks[ENTRY as usize].term = Term::Switch {
        scrutinee: Operand::Copy(Place::Local(state)),
        arms: targets.iter().map(|(s, b)| (Const::Int(*s), *b)).collect(),
        default: first,
    };
}

/// An `await` with no coroutine around it, which is a module's top level.
///
/// There is nothing to park, so this drives the event loop until the promise
/// settles, which is what the runtime has always done there.
fn lower_blocking_await(body: &mut Body, at: BlockId) {
    let Term::Await { promise, dest, ret, unwind } = &body.blocks[at as usize].term else {
        // A `yield` outside a generator is rejected by the type checker, so
        // this only ever sees an `await` at a module's top level.
        unreachable!("a yield reached a body with no frame to suspend into")
    };
    body.blocks[at as usize].term = Term::Call {
        func: Callee::Runtime("ts_await"),
        args: vec![promise.clone()],
        dest: dest.clone(),
        ret: *ret,
        unwind: *unwind,
    };
}
