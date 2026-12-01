//! The landing pads counting leaves behind: an unwind edge that earned no
//! release is deleted and its block folded back, so a body with nothing to
//! lose keeps `nounwind`.

use rustc_hash::FxHashMap as HashMap;

use crate::mir::*;
use crate::ty::Repr;

/// A double live into a landing pad reaches it through a slot of its own.
///
/// A value live across an `invoke` and into its pad has to be in one place on
/// both edges, and for a double on x86-64, which has no callee-saved vector
/// register, that place is the stack. LLVM's allocator cannot split a range
/// around an invoke, so it kept the value in memory everywhere it lived: a
/// loop that never reached the invoke paid a store and a reload a turn, the
/// fast copy of a devirtualised call inside a `try` among them. Written to a
/// slot of its own on every edge into the pad and read back at the top of it,
/// the value is no longer live into the pad, and the allocator splits it like
/// any other.
///
/// A call that cannot unwind loses its edge first: LLVM would drop the edge
/// once it saw the callee, but not the store written for it, and a store on
/// both sides of a branch is one it hoists above the branch, into a loop the
/// pad was never reached from.
/// Remove unwind edges from calls proved unable to unwind, and drop any
/// cleanup or catch blocks that become unreachable as a result.
pub fn prune_non_unwinding(body: &mut Body, unwinds: &dyn Fn(&Callee) -> bool) {
    let mut pruned = false;
    for block in &mut body.blocks {
        if let Term::Call { func, unwind: unwind @ Some(_), .. } = &mut block.term
            && !unwinds(func)
        {
            *unwind = None;
            pruned = true;
        }
    }
    if pruned {
        clear_unreachable(body);
    }
}

pub fn pin_handler_doubles(body: &mut Body, unwinds: &dyn Fn(&Callee) -> bool) {
    prune_non_unwinding(body, unwinds);
    let mut pads = std::collections::BTreeSet::new();
    for block in &body.blocks {
        if let Term::Call { unwind: Some(pad), .. } | Term::Throw { unwind: Some(pad), .. } = block.term {
            pads.insert(pad);
        }
    }
    if pads.is_empty() {
        return;
    }
    let live_in = live_in_sets(body);
    let preds = body.predecessors();
    // A local written once holds one value everywhere, so nothing is gained
    // and a loop-invariant would stop being one: only what is written again
    // is handed over.
    let mut writes = vec![0u32; body.locals.len()];
    for block in &body.blocks {
        for stmt in &block.stmts {
            if let Some(l) = statement_effects(&stmt.kind).1 {
                writes[l as usize] += 1;
            }
        }
        if let Some(l) = terminator_writes(&block.term) {
            writes[l as usize] += 1;
        }
    }
    // Two calls in one `try` have a pad each and one handler, so the slot is
    // the handler's and not the pad's: read back from a slot a pad, the
    // handler took whichever was read last, which for the first call
    // throwing was the slot only the second had written.
    let mut slots: HashMap<(BlockId, LocalId), LocalId> = HashMap::default();
    for pad in pads {
        let mut doubles: Vec<LocalId> = live_in
            .get(&pad)
            .into_iter()
            .flatten()
            .copied()
            .filter(|&l| {
                let d = &body.locals[l as usize];
                d.ty.is_num() && !d.ty.is_opt() && d.repr == Repr::F64 && !d.boxed && !d.cell && !d.pinned
                    && writes[l as usize] > 1
            })
            .collect();
        doubles.sort_unstable();
        // Read back where the handler starts: a pad that catches is a run
        // of releases ending in the block that does, and anything but a
        // release ahead of that block would make it a cleanup, which lets
        // the exception go on without freeing it.
        let at = if crate::mir::pad_catches(body, pad) { catching_block(body, pad) } else { pad };
        for l in doubles {
            let shadow = match slots.get(&(at, l)) {
                Some(shadow) => *shadow,
                None => {
                    let shadow = body.new_local(body.locals[l as usize].ty.clone(), Repr::F64, None);
                    body.locals[shadow as usize].pinned = true;
                    let span = body.blocks[at as usize].span;
                    body.blocks[at as usize].stmts.insert(
                        0,
                        Stmt::new(StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Copy(Place::Local(shadow)))), span),
                    );
                    slots.insert((at, l), shadow);
                    shadow
                }
            };
            for &from in preds.get(&pad).into_iter().flatten() {
                let span = body.blocks[from as usize].span;
                body.blocks[from as usize].stmts.push(Stmt::new(
                    StmtKind::Assign(Place::Local(shadow), RValue::Use(Operand::Copy(Place::Local(l)))),
                    span,
                ));
            }
        }
    }
}

/// The block a catching pad's run of releases ends in, which is the one
/// `mir::pad_catches` found marked as catching.
fn catching_block(body: &Body, pad: BlockId) -> BlockId {
    let mut cur = pad;
    for _ in 0..=body.blocks.len() {
        if body.blocks[cur as usize].catches {
            return cur;
        }
        match body.blocks[cur as usize].term {
            Term::Goto(n) => cur = n,
            _ => break,
        }
    }
    pad
}

/// Delete every unwind edge that turned out to have nothing behind it, then
/// put the graph back the way it would have been built without one.
///
/// The builder cannot know which calls need a landing pad, because the answer
/// is whether this frame still owns a counted value at that call, and that is
/// what this pass has just decided. So it records the edge everywhere and the
/// ones that earned nothing are removed here. What is left is that a function
/// with nothing to lose emits exactly the IR it emitted before any of this,
/// keeps `nounwind`, and keeps the optimisation that comes with it.
pub fn finish_unwind_edges(body: &mut Body) {
    prune_unwind_edges(body);
    fuse_calls(body);
    clear_unreachable(body);
    split_shared_pads(body);
}

fn has_drop(b: &Block) -> bool {
    b.stmts.iter().any(|s| matches!(s.kind, StmtKind::Drop(_)))
}

/// An edge straight into the fallback pad releases nothing: where the release
/// pass had something to drop it interposed a block of its own, and that block
/// is the edge's target instead. So a bare edge is one whose frame owned
/// nothing at that call, and it can go. A coroutine's exception goes on to
/// `coro::guard`'s catch-all, which is a frame of its own.
fn prune_unwind_edges(body: &mut Body) {
    let Some(fallback) = body.fallback_pad else { return };
    if body.blocks[fallback as usize].catches || has_drop(&body.blocks[fallback as usize]) {
        return;
    }
    for b in 0..body.blocks.len() as BlockId {
        let u = match &mut body.blocks[b as usize].term {
            Term::Call { unwind, .. } | Term::Await { unwind, .. } => unwind,
            _ => continue,
        };
        if *u == Some(fallback) {
            *u = None;
        }
    }
}

/// A call with no unwind edge left is not a terminator any more.
///
/// The builder ended a block at every call so the release pass would have an
/// edge to hang a drop on. Where no drop landed there, the split has no
/// meaning, and folding it back is what keeps the emitted IR identical to
/// what it was before unwinding existed.
fn fuse_calls(body: &mut Body) {
    // A chain of calls folds into its head in one visit, the block's new
    // terminator being read again until it is not one that folds. Keeping
    // `preds` true as terminators move is what lets one pass do it, where a
    // pass per link of the longest chain was quadratic in a function that
    // prints a wide layout.
    let mut preds = body.predecessors();
    for b in 0..body.blocks.len() as BlockId {
        while let Term::Call { func, args, dest, ret, unwind: None } = &body.blocks[b as usize].term {
            let (ret, func, args, dest) = (*ret, func.clone(), args.clone(), dest.clone());
            if ret == b || preds.get(&ret).map(|p| p.len()) != Some(1) {
                break;
            }
            // A pad is entered by the unwinder, so it is never the normal
            // continuation of anything and must not be folded into one.
            if body.blocks[ret as usize].catches {
                break;
            }
            let call = RValue::Call { func, args };
            let span = body.blocks[b as usize].span;
            let stmt = match dest {
                Some(d) => Stmt::new(StmtKind::Assign(d, call), span),
                None => Stmt::new(StmtKind::Eval(call), span),
            };
            let moved = std::mem::take(&mut body.blocks[ret as usize].stmts);
            let term = std::mem::replace(&mut body.blocks[ret as usize].term, Term::Unreachable);
            let blk = &mut body.blocks[b as usize];
            blk.stmts.push(stmt);
            blk.stmts.extend(moved);
            blk.term = term;
            preds.remove(&ret);
            for s in body.blocks[b as usize].term.successors() {
                if let Some(from) = preds.get_mut(&s) {
                    from.iter_mut().filter(|p| **p == ret).for_each(|p| *p = b);
                }
            }
        }
    }
}

/// Give a pad its own way in where anything also branches to it.
///
/// Two calls in one `try` share a handler, and the release pass interposes a
/// block on whichever of them has something to drop. That leaves the handler
/// reached by an unwind edge from one and an ordinary branch from the other,
/// which LLVM rejects: a `landingpad` block may be entered only by unwinding.
pub(crate) fn split_shared_pads(body: &mut Body) {
    let pads = crate::mir::pad_blocks(body);
    let plain = crate::mir::plain_branch_targets(body);
    for pad in pads {
        if !plain.contains(&pad) {
            continue;
        }
        let span = body.blocks[pad as usize].span;
        let shim = body.new_block();
        body.blocks[shim as usize].term = Term::Goto(pad);
        body.blocks[shim as usize].span = span;
        for b in 0..body.blocks.len() as BlockId {
            let u = match &mut body.blocks[b as usize].term {
                Term::Call { unwind, .. } | Term::Await { unwind, .. } => unwind,
                Term::Throw { unwind, .. } => unwind,
                _ => continue,
            };
            if *u == Some(pad) {
                *u = Some(shim);
            }
        }
    }
}
