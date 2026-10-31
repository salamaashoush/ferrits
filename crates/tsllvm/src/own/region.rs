//! What keeps a region alive once the code around it has moved.
//!
//! The planner marks the locals that can name a region's members where it
//! decides the region; inlining and the passes after it make new locals that
//! read those, and each of them has to keep the region alive as long as it is
//! read.

use rustc_hash::FxHashSet as HashSet;

use crate::mir::*;
use crate::ty::Ty;

/// Every local whose value may come from one naming a region keeps that
/// region alive. A local reached from two regions keeps one, and that one
/// keeps the other.
pub fn spread(body: &mut Body) {
    let regions: Vec<LocalId> =
        (0..body.locals.len() as LocalId).filter(|&l| matches!(body.locals[l as usize].ty, Ty::Region)).collect();
    if regions.is_empty() {
        return;
    }
    for r in regions {
        let mut tainted: HashSet<LocalId> = (0..body.locals.len() as LocalId)
            .filter(|&l| l != r && (body.locals[l as usize].borrows == Some(r) || body.locals[l as usize].region == Some(r)))
            .collect();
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
                        && reads.iter().any(|l| tainted.contains(l))
                    {
                        tainted.insert(w);
                        changed = true;
                    }
                }
                if let Some(w) = terminator_writes(&blk.term)
                    && !tainted.contains(&w)
                    && w != r
                    && terminator_reads(&blk.term).iter().any(|l| tainted.contains(l))
                {
                    tainted.insert(w);
                    changed = true;
                }
            }
        }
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
