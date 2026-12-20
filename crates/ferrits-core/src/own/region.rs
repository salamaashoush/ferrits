//! What keeps a storage alive once the code around it has moved.
//!
//! A storage is a region or a frame object's owner. The planner marks the
//! locals that can name a region's members where it decides the region, and
//! the frame pass marks the aliases of a frame object; inlining and the
//! passes after them make new locals that read those, and each of them has to
//! keep the storage alive as long as it is read.

use rustc_hash::FxHashSet as HashSet;

use crate::mir::*;
use crate::ty::Ty;

/// Every local whose value may come from one naming a storage keeps that
/// storage alive. A local reached from two keeps one, and that one keeps the
/// other.
///
/// A region's members hold more of its members, so whatever is read out of
/// one may be one. A frame object's fields are not its storage, so what may
/// name a frame object is a local of its own type.
pub fn spread(body: &mut Body) {
    let storages: Vec<LocalId> = (0..body.locals.len() as LocalId)
        .filter(|&l| {
            let d = &body.locals[l as usize];
            matches!(d.ty, Ty::Region) || (d.on_stack && d.borrows.is_none())
        })
        .collect();
    for r in storages {
        let region = matches!(body.locals[r as usize].ty, Ty::Region);
        let mut tainted: HashSet<LocalId> = (0..body.locals.len() as LocalId)
            .filter(|&l| l != r && (body.locals[l as usize].borrows == Some(r) || body.locals[l as usize].region == Some(r)))
            .collect();
        // A frame object's owner names it as well as its aliases do.
        if !region {
            tainted.insert(r);
        }
        let own = body.locals[r as usize].ty.inner().clone();
        let may_name = |w: LocalId| region || *body.locals[w as usize].ty.inner() == own;
        if tainted.is_empty() {
            continue;
        }
        let mut changed = true;
        while changed {
            changed = false;
            for blk in &body.blocks {
                for st in &blk.stmts {
                    let (reads, writes) = statement_effects(&st.kind);
                    if let Some(w) = writes
                        && !tainted.contains(&w)
                        && w != r
                        && may_name(w)
                        && reads.iter().any(|l| tainted.contains(l))
                    {
                        tainted.insert(w);
                        changed = true;
                    }
                }
                if let Some(w) = terminator_writes(&blk.term)
                    && !tainted.contains(&w)
                    && w != r
                    && may_name(w)
                    && terminator_reads(&blk.term).iter().any(|l| tainted.contains(l))
                {
                    tainted.insert(w);
                    changed = true;
                }
            }
        }
        tainted.remove(&r);
        for l in tainted {
            let d = &body.locals[l as usize];
            // A number read out of a member is a number: it names nothing.
            if matches!(d.ty, Ty::Region) || !(rc_managed(&d.ty) || d.boxed || d.cell) {
                continue;
            }
            match body.locals[l as usize].borrows {
                None => body.locals[l as usize].borrows = Some(r),
                Some(other) if other == r => {}
                Some(other) => {
                    // Keeps `other` alive already: the end of what `other`
                    // keeps alive keeps `r` too, unless `r` is on the way.
                    let mut tail = other;
                    let mut seen = 0;
                    while let Some(next) = body.locals[tail as usize].borrows {
                        if tail == r || seen > body.locals.len() {
                            break;
                        }
                        tail = next;
                        seen += 1;
                    }
                    if tail != r && body.locals[tail as usize].borrows.is_none() {
                        body.locals[tail as usize].borrows = Some(r);
                    }
                }
            }
        }
    }
}

/// Every region made where it is first needed.
///
/// The planner makes a region at the call that fills it, and inlining may then
/// put that call on one branch of the body it came from: a conversion that
/// builds only when its argument is not already the type. Made where it was,
/// the region costs a block from the pool and its free on every path. Moved to
/// the block dominating everything that reads it, a path that never reads it
/// never makes it, and its release finds the local still null.
pub fn sink(body: &mut Body) {
    if body.coroutine.is_some() {
        return;
    }
    let made = |body: &Body| -> Vec<(BlockId, usize, LocalId)> {
        let mut out = Vec::new();
        for (b, blk) in body.blocks.iter().enumerate() {
            for (i, st) in blk.stmts.iter().enumerate() {
                if let StmtKind::Assign(Place::Local(r), RValue::Call { func: Callee::Runtime("ts_region_new"), .. }) = &st.kind {
                    out.push((b as BlockId, i, *r));
                }
            }
        }
        out
    };
    if made(body).is_empty() {
        return;
    }
    let idom = immediate_dominators(body);
    let mut done: HashSet<LocalId> = HashSet::default();
    while let Some((b, i, r)) = made(body).into_iter().find(|(_, _, r)| !done.contains(r)) {
        done.insert(r);
        let Some((at, group)) = sink_target(body, &idom, b, i, r) else { continue };
        let blk = &mut body.blocks[b as usize];
        let mut moved: Vec<Stmt> = Vec::new();
        for &k in group.iter().rev() {
            moved.push(blk.stmts.remove(k));
        }
        moved.reverse();
        // Null on the paths that never make it, which is what its release
        // and every reader of a member tests for.
        let at_old = group[0];
        for (k, st) in moved.iter().enumerate() {
            if let StmtKind::Assign(Place::Local(x), _) = &st.kind {
                let none = Stmt::new(StmtKind::Assign(Place::Local(*x), RValue::Use(Operand::Const(Const::Undef))), st.span);
                blk.stmts.insert(at_old + k, none);
            }
        }
        let dest = &mut body.blocks[at as usize].stmts;
        for (k, st) in moved.into_iter().enumerate() {
            dest.insert(k, st);
        }
    }
}

/// Where a region made at `(b, i)` can be made instead, with the statements
/// that move with it: the call and the copies naming it right after.
fn sink_target(body: &Body, idom: &[Option<BlockId>], b: BlockId, i: usize, r: LocalId) -> Option<(BlockId, Vec<usize>)> {
    let blk = &body.blocks[b as usize];
    let mut names: HashSet<LocalId> = HashSet::default();
    names.insert(r);
    let mut group = vec![i];
    for (k, st) in blk.stmts.iter().enumerate().skip(i + 1) {
        match &st.kind {
            StmtKind::Assign(Place::Local(x), RValue::Use(Operand::Copy(Place::Local(y)) | Operand::Move(Place::Local(y))))
                if names.contains(y) =>
            {
                names.insert(*x);
                group.push(k);
            }
            _ => break,
        }
    }
    // Each name has the region as its one value, a constant aside.
    for (bb, blk) in body.blocks.iter().enumerate() {
        for (k, st) in blk.stmts.iter().enumerate() {
            if bb as BlockId == b && group.contains(&k) {
                continue;
            }
            if let StmtKind::Assign(Place::Local(x), rv) = &st.kind
                && names.contains(x)
                && !matches!(rv, RValue::Use(Operand::Const(_)))
            {
                return None;
            }
        }
        if terminator_writes(&blk.term).is_some_and(|w| names.contains(&w)) {
            return None;
        }
    }
    // What needs the region to exist: a read of it, which hands it to a
    // call, and an allocation into it. A local that only keeps it alive may
    // hold something else on a path that never made it.
    let named = |l: LocalId| {
        let d = &body.locals[l as usize];
        names.contains(&l) || d.region.is_some_and(|x| names.contains(&x))
    };
    let mut uses: Vec<BlockId> = Vec::new();
    for (bb, blk) in body.blocks.iter().enumerate() {
        let bb = bb as BlockId;
        let mut used = false;
        for (k, st) in blk.stmts.iter().enumerate() {
            if bb == b && group.contains(&k) {
                continue;
            }
            let (reads, writes) = statement_effects(&st.kind);
            if reads.iter().any(|&l| named(l)) || writes.is_some_and(|w| !names.contains(&w) && named(w)) {
                used = true;
            }
        }
        if terminator_reads(&blk.term).iter().any(|&l| named(l)) || terminator_writes(&blk.term).is_some_and(named) {
            used = true;
        }
        if used {
            uses.push(bb);
        }
    }
    let mut at = *uses.first()?;
    for &u in &uses[1..] {
        while !dominates(idom, at, u) {
            at = idom[at as usize]?;
        }
    }
    if at == b || !dominates(idom, b, at) || reaches_itself(body, at) {
        return None;
    }
    Some((at, group))
}

/// Whether a block runs again: a turn of a loop would make a region per turn.
fn reaches_itself(body: &Body, start: BlockId) -> bool {
    let n = body.blocks.len();
    let mut seen: HashSet<BlockId> = HashSet::default();
    let mut work: Vec<BlockId> = body.blocks[start as usize].term.successors();
    while let Some(b) = work.pop() {
        if b == start {
            return true;
        }
        if (b as usize) < n && seen.insert(b) {
            work.extend(body.blocks[b as usize].term.successors());
        }
    }
    false
}
