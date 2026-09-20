use super::*;
use crate::ty::{Repr, Ty};

fn assign(local: LocalId, value: bool) -> Stmt {
    Stmt::new(StmtKind::Assign(Place::Local(local), RValue::Use(Operand::Const(Const::Bool(value)))), oxc_span::Span::default())
}

#[test]
fn constant_branches_remove_only_unreachable_work() {
    for value in [false, true] {
        let mut body = Body::new("branch".into(), (Ty::Void, Repr::Int));
        body.new_block();
        let yes = body.new_block();
        let no = body.new_block();
        let cond = body.new_local(Ty::Bool, Repr::Int, None);
        body.blocks[0].stmts.push(assign(cond, value));
        body.blocks[0].term = Term::If { cond: Operand::Copy(Place::Local(cond)), then: yes, else_: no };
        for branch in [yes, no] {
            body.blocks[branch as usize].stmts.push(Stmt::new(StmtKind::Eval(RValue::Call {
                func: Callee::Static("observed".into()), args: Vec::new(),
            }), oxc_span::Span::default()));
            body.blocks[branch as usize].term = Term::Return(None);
        }
        run(&mut body, &mut Vec::new(), 8);
        let (live, dead) = if value { (yes, no) } else { (no, yes) };
        assert!(matches!(body.blocks[0].term, Term::Goto(target) if target == live));
        assert_eq!(body.blocks[live as usize].stmts.len(), 1);
        assert!(body.blocks[dead as usize].stmts.is_empty());
        assert!(matches!(body.blocks[dead as usize].term, Term::Unreachable));
    }
}

#[test]
fn disagreeing_definitions_do_not_choose_an_edge() {
    let mut body = Body::new("loop".into(), (Ty::Void, Repr::Int));
    body.new_block();
    let branch = body.new_block();
    let again = body.new_block();
    let exit = body.new_block();
    let cond = body.new_local(Ty::Bool, Repr::Int, None);
    body.blocks[0].stmts.push(assign(cond, true));
    body.blocks[0].term = Term::Goto(branch);
    body.blocks[branch as usize].term = Term::If {
        cond: Operand::Copy(Place::Local(cond)), then: again, else_: exit,
    };
    body.blocks[again as usize].stmts.push(assign(cond, false));
    body.blocks[again as usize].term = Term::Goto(branch);
    body.blocks[exit as usize].term = Term::Return(None);
    run(&mut body, &mut Vec::new(), 8);
    assert!(matches!(body.blocks[branch as usize].term, Term::If { .. }));
}
