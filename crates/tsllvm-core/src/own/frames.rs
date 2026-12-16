//! Which locals own a frame object and which only name one.
//!
//! The planner and the escape analysis decided the frame storage. One object
//! has one owner, whose death releases the fields it holds; every other local
//! naming it borrows the owner.

use rustc_hash::FxHashSet as HashSet;

use crate::mir::*;
use crate::ty::Ty;

/// A local every one of whose values the escape analysis kept in the frame.
///
/// Counting one is pure cost: nothing outlives the frame, so the count only
/// ever goes from one to zero, and passing the slot's address to a helper is
/// what stops LLVM promoting the object into registers. `09_method_calls` went
/// from 0 ms to 16 ms on exactly that. What still has to happen where the local
/// dies is releasing the fields it holds.
pub fn mark(body: &mut Body) -> bool {
    let n = body.locals.len();
    // A local is frame-only until something proves otherwise, and one copy from
    // a heap value is enough. The builder routes a `new` through a chain of
    // temporaries before it reaches the named local, so this follows copies to
    // a fixed point rather than looking only at the assignment that allocates.
    let mut heap = vec![false; n];
    let mut assigned = vec![false; n];
    let mut owns = vec![false; n];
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
                RValue::New { on_stack: true, .. }
                | RValue::Array { on_stack: true, .. }
                | RValue::Object { on_stack: true, .. }
                | RValue::Tuple { on_stack: true, .. }
                | RValue::SumNew { on_stack: true, .. }
                | RValue::IfaceNew { on_stack: true, .. } => owns[i] = true,
                // A constant names no object, so a local that is sometimes
                // `undefined` still names one frame object or nothing, and
                // its owner's release tests for nothing.
                RValue::Use(Operand::Const(_)) => {}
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

    for sources in &mut copies {
        sources.sort_unstable();
        sources.dedup();
    }

    // A frame object cannot be a sum's payload. The box takes the pointer and
    // its drop releases what it points at, which for an object in the frame
    // means freeing the frame: `--rc-check` answers `dup of an object with a
    // corrupt kind` and a build without it corrupts the heap quietly. So
    // whatever reaches a `SumNew` is on the heap, and so is the local the
    // allocation was assigned to, which is a copy or two back.
    let mut boxed: Vec<LocalId> = Vec::new();
    for b in &body.blocks {
        for st in &b.stmts {
            let StmtKind::Assign(_, RValue::SumNew { value, .. } | RValue::IfaceNew { value, .. }) = &st.kind else { continue };
            if let Some(Place::Local(l)) = value.place() {
                boxed.push(*l);
            }
        }
    }
    // Nor a discriminated union's member: a local of the union has no field
    // layout of its own for a frame to hold, and what it holds is released as
    // the union.
    for (i, d) in body.locals.iter().enumerate() {
        if matches!(d.ty.inner(), Ty::Union(_)) && (owns[i] || !copies[i].is_empty()) {
            boxed.push(i as LocalId);
        }
    }
    let mut visited = vec![false; n];
    while let Some(l) = boxed.pop() {
        let i = l as usize;
        if std::mem::replace(&mut visited[i], true) {
            continue;
        }
        heap[i] = true;
        boxed.extend(copies[i].iter().copied());
    }

    let mut changed = true;
    while changed {
        changed = false;
        // Whatever copies a heap value is on the heap, settled before any
        // rule below reads a local as frame-only.
        let mut spreading = true;
        while spreading {
            spreading = false;
            for i in 0..n {
                if heap[i] {
                    continue;
                }
                if copies[i].iter().any(|&m| heap[m as usize] || !assigned[m as usize]) {
                    heap[i] = true;
                    spreading = true;
                    changed = true;
                }
            }
        }
        // A local that also holds other values is counted, and where it may
        // name one frame object it keeps that object's owner alive, the
        // count being a no-op on the object's persistent header. One that
        // may name two frame objects, or keeps something else already,
        // cannot keep both, so they take the heap.
        for i in 0..n {
            if !heap[i] {
                continue;
            }
            let framed: Vec<LocalId> = copies[i].iter().copied().filter(|&m| !heap[m as usize]).collect();
            let mut objects: Vec<LocalId> = framed.iter().map(|&m| object_of(&copies, &owns, m)).collect();
            objects.sort_unstable();
            objects.dedup();
            let keeps_other = body.locals[i].borrows.is_some_and(|b| !objects.contains(&object_of(&copies, &owns, b)));
            if objects.len() > 1 || (keeps_other && !framed.is_empty()) || (!framed.is_empty() && body.params.contains(&(i as LocalId))) {
                for m in framed {
                    heap[m as usize] = true;
                }
                changed = true;
            }
        }
        // One object, one release of what it holds. Every local but the one
        // the `new` was assigned to is an alias, and an alias this cannot name
        // a single owner for takes the whole group to the heap rather than
        // leaving the release with nowhere to go: two owners would each let
        // the fields go, and `pane.r` was released once an iteration and again
        // after the loop.
        for i in 0..n {
            // An owner is a local the `new` was assigned to and nothing else,
            // and an alias names exactly one of them. A local that is both, or
            // one an alias of two, has no single place for the release to go,
            // so the group takes the heap instead.
            let settled = if owns[i] { copies[i].is_empty() } else { copies[i].len() == 1 };
            if heap[i] || settled {
                continue;
            }
            heap[i] = true;
            for &m in &copies[i] {
                heap[m as usize] = true;
            }
            changed = true;
        }
    }
    // A frame group dies whole or not at all: one member on the heap is a
    // cycle through the others with no frame object on it to break it.
    loop {
        let fallen: HashSet<u32> = (0..n)
            .filter(|&i| owns[i] && heap[i])
            .filter_map(|i| body.locals[i].group)
            .collect();
        let mut more = false;
        for i in 0..n {
            if owns[i] && !heap[i] && body.locals[i].group.is_some_and(|g| fallen.contains(&g)) {
                heap[i] = true;
                more = true;
            }
        }
        if !more {
            break;
        }
    }
    // An allocation the frame can no longer hold takes the heap in the rvalue
    // as well, because that is what `emit` reads: leaving `stack new` there
    // would put the object in the frame and count it as though it were not.
    let demoted: Vec<LocalId> =
        (0..n).filter(|&i| owns[i] && heap[i]).map(|i| i as LocalId).collect();
    let broke_trust = demoted.iter().any(|&l| body.locals[l as usize].trusted);
    if !demoted.is_empty() {
        for b in &mut body.blocks {
            for st in &mut b.stmts {
                let StmtKind::Assign(Place::Local(l), rv) = &mut st.kind else { continue };
                if !demoted.contains(l) {
                    continue;
                }
                match rv {
                    RValue::New { on_stack, .. }
                    | RValue::Array { on_stack, .. }
                    | RValue::Object { on_stack, .. }
                    | RValue::Tuple { on_stack, .. }
                    | RValue::SumNew { on_stack, .. }
                    | RValue::IfaceNew { on_stack, .. } => *on_stack = false,
                    _ => {}
                }
            }
        }
    }

    for i in 0..n {
        if !assigned[i] || heap[i] || body.locals[i].boxed {
            continue;
        }
        if owns[i] {
            body.locals[i].on_stack = true;
            continue;
        }
        // An alias names the object and owns nothing. It emits no counting of
        // its own, and reading it counts as reading the owner, so the owner
        // outlives every use rather than only its own last one.
        body.locals[i].borrowed = true;
        body.locals[i].borrows = Some(copies[i][0]);
    }
    for i in 0..n {
        if !heap[i] || body.locals[i].borrows.is_some() {
            continue;
        }
        if let Some(&m) = copies[i].iter().find(|&&m| !heap[m as usize]) {
            body.locals[i].borrows = Some(m);
        }
    }
    broke_trust
}

/// The frame object a local names, through the aliases between them.
fn object_of(copies: &[Vec<LocalId>], owns: &[bool], mut l: LocalId) -> LocalId {
    for _ in 0..copies.len() {
        if owns[l as usize] || copies[l as usize].len() != 1 {
            break;
        }
        l = copies[l as usize][0];
    }
    l
}

/// Every seal the planner made, undone: a frame object it trusted to stay in
/// the frame went to the heap, and a member holding one, or a variant handed
/// one, now holds something counted.
pub fn unseal(bodies: &mut [Body]) {
    for body in bodies {
        for l in &mut body.locals {
            l.closed = false;
        }
    }
}
