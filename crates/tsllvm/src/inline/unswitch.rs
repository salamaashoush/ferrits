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

fn region(body: &Body, header: BlockId) -> Option<Vec<BlockId>> {
    let predecessors = body.predecessors();
    let mut backward = HashSet::default();
    let mut work = vec![header];
    while let Some(block) = work.pop() {
        if backward.insert(block)
            && let Some(previous) = predecessors.get(&block)
        { work.extend(previous); }
    }
    let mut forward = HashSet::default();
    let mut work = vec![header];
    while let Some(block) = work.pop() {
        if backward.contains(&block) && forward.insert(block) {
            if forward.len() > 32 { return None; }
            work.extend(body.successors(block));
        }
    }
    if forward.contains(&ENTRY)
        || (forward.len() == 1 && !body.successors(header).contains(&header))
    { return None; }
    let mut external = false;
    let mut statements = 0;
    for &id in &forward {
        let block = &body.blocks[id as usize];
        if block.catches || matches!(block.term, Term::Await { .. } | Term::Yield { .. } | Term::Park) {
            return None;
        }
        statements += block.stmts.len();
        if statements > 128 { return None; }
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
            if let Some(local) = crate::rc::statement_effects(&stmt.kind).1 { changed.insert(local); }
            if let StmtKind::StorageLive(local) | StmtKind::StorageDead(local) = stmt.kind { changed.insert(local); }
        }
        if let Some(local) = crate::rc::terminator_writes(&block.term) { changed.insert(local); }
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
            if let Some(local) = crate::rc::statement_effects(&stmt.kind).1 { writes[local as usize] += 1; }
        }
        if let Some(local) = crate::rc::terminator_writes(&block.term) { writes[local as usize] += 1; }
    }
    // A header off every cycle has no region, and asking `region` of each
    // branch in a long straight function was a walk of every block per branch.
    let cycles = crate::rc::blocks_on_a_cycle(body);
    let mut processed = HashSet::default();
    for header in 0..count as BlockId {
        if !reachable.contains(&header) || processed.contains(&header) || !cycles.contains(&header)
            || !matches!(body.blocks[header as usize].term, Term::If { .. })
        { continue; }
        let Some(blocks) = region(body, header) else { continue; };
        if blocks.iter().any(|id| *id as usize >= count || processed.contains(id)) { continue; }
        let Some(candidate) = candidate(body, header, &blocks, &writes, &uninitialised) else { continue; };
        let base = body.blocks.len() as BlockId;
        let copies: HashMap<_, _> = blocks.iter().enumerate().map(|(index, &id)| (id, base + index as BlockId)).collect();
        let mut cloned: Vec<_> = blocks.iter().map(|&id| body.blocks[id as usize].clone()).collect();
        for block in &mut cloned {
            for (&from, &to) in &copies { crate::rc::redirect(&mut block.term, from, to); }
        }
        specialise(&mut body.blocks[header as usize], &candidate, false);
        specialise(&mut cloned[(copies[&header] - base) as usize], &candidate, true);
        let preheader = base + cloned.len() as BlockId;
        for (index, block) in body.blocks.iter_mut().enumerate() {
            if !copies.contains_key(&(index as BlockId)) { crate::rc::redirect(&mut block.term, header, preheader); }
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
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
}
