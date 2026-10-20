use std::sync::Arc;
use super::*;

fn fixture() -> (Body, LocalId, LocalId, LocalId) {
    let mut body = Body::new("borrow".into(), (Ty::Num, Repr::Int));
    body.new_block();
    let array = body.new_local(Ty::Array(Arc::new(Ty::Str)), Repr::F64, None);
    body.params.push(array);
    let value = body.new_local(Ty::Str, Repr::F64, None);
    let result = body.new_local(Ty::Num, Repr::Int, None);
    body.blocks[0].stmts.push(assign(value, RValue::Load(Place::Index {
        base: array, index: Box::new(Operand::Const(Const::Int(0))),
    })));
    (body, array, value, result)
}

fn read(local: LocalId) -> Operand { Operand::Copy(Place::Local(local)) }

fn assign(local: LocalId, rv: RValue) -> Stmt {
    Stmt::new(StmtKind::Assign(Place::Local(local), rv), oxc_span::Span::default())
}

#[test]
fn unreachable_normal_return_does_not_make_a_callback_safe() {
    let (mut body, array, value, result) = fixture();
    let normal = body.new_block();
    let handler = body.new_block();
    body.blocks[0].term = Term::Call {
        func: Callee::Runtime("ts_array_sort"), args: vec![read(array)],
        dest: None, ret: normal, unwind: Some(handler),
    };
    body.blocks[normal as usize].term = Term::Unreachable;
    body.blocks[handler as usize].catches = true;
    body.blocks[handler as usize].stmts.push(assign(result, RValue::Len(read(value))));
    body.blocks[handler as usize].term = Term::Return(Some(read(result)));
    mark_slot_borrows(&mut body, &crate::effects::Effects::default());
    assert!(!body.locals[value as usize].borrowed);
}

#[test]
fn replacing_one_alias_does_not_end_the_other_alias_lifetime() {
    let (mut body, array, value, result) = fixture();
    let alias = body.new_local(Ty::Str, Repr::F64, None);
    body.blocks[0].stmts.extend([
        assign(alias, RValue::Use(read(value))),
        Stmt::new(StmtKind::Eval(RValue::Call {
            func: Callee::Runtime("ts_array_pop_slot"), args: vec![read(array)],
        }), oxc_span::Span::default()),
        assign(value, RValue::Use(Operand::Const(Const::Undef))),
        assign(result, RValue::Len(read(alias))),
    ]);
    body.blocks[0].term = Term::Return(Some(read(result)));
    mark_slot_borrows(&mut body, &crate::effects::Effects::default());
    assert!(!body.locals[value as usize].borrowed);
    assert!(!body.locals[alias as usize].borrowed);
}

#[test]
fn duplicate_copy_sites_still_name_one_frame_owner() {
    for distinct in [false, true] {
        let mut body = Body::new("frame_alias".into(), (Ty::Void, Repr::Int));
        let class = Ty::Class("Salama".into());
        let first = body.new_local(class.clone(), Repr::F64, None);
        let second = body.new_local(class.clone(), Repr::F64, None);
        let alias = body.new_local(class, Repr::F64, None);
        let condition = body.new_local(Ty::Bool, Repr::Int, None);
        body.params.push(condition);
        for _ in 0..4 { body.new_block(); }
        for owner in [first, second] {
            body.blocks[0].stmts.push(assign(owner, RValue::New {
                class: "Salama".into(), args: Vec::new(), on_stack: true, ctor: false,
            }));
        }
        body.blocks[0].term = Term::If { cond: read(condition), then: 1, else_: 2 };
        body.blocks[1].stmts.push(assign(alias, RValue::Use(read(first))));
        body.blocks[2].stmts.push(assign(alias, RValue::Use(read(if distinct { second } else { first }))));
        body.blocks[1].term = Term::Goto(3);
        body.blocks[2].term = Term::Goto(3);
        body.blocks[3].term = Term::Return(None);
        mark_frame_locals(&mut body);
        assert_eq!(body.locals[alias as usize].borrowed, !distinct);
        if !distinct {
            assert_eq!(body.locals[alias as usize].borrows, Some(first));
            assert!(body.locals[first as usize].on_stack);
        }
    }
}

/// A parameter holding an object, the local its first field is read into, and
/// a boolean to answer with.
fn field_fixture() -> (Body, LocalId, LocalId, LocalId) {
    let mut body = Body::new("field_region".into(), (Ty::Bool, Repr::Int));
    body.new_block();
    let object = body.new_local(Ty::Class("Salama".into()), Repr::F64, None);
    body.params.push(object);
    let handle = body.new_local(Ty::Str, Repr::F64, None);
    let answer = body.new_local(Ty::Bool, Repr::Int, None);
    body.blocks[0].stmts.push(assign(handle, RValue::Load(Place::Field {
        base: object, index: 0, owner: FieldOwner::Class("Salama".into()),
    })));
    (body, object, handle, answer)
}

fn is_null(answer: LocalId, handle: LocalId) -> Stmt {
    assign(answer, RValue::Binary(BinOp::Eq, read(handle), Operand::Const(Const::Null)))
}

#[test]
fn a_field_only_compared_is_borrowed_across_branches() {
    let (mut body, object, handle, answer) = field_fixture();
    let condition = body.new_local(Ty::Bool, Repr::Int, None);
    body.params.push(condition);
    for _ in 0..3 { body.new_block(); }
    body.blocks[0].term = Term::If { cond: read(condition), then: 1, else_: 2 };
    body.blocks[1].stmts.push(is_null(answer, handle));
    body.blocks[1].term = Term::Goto(3);
    body.blocks[2].stmts.push(assign(answer, RValue::Binary(BinOp::Ne, read(handle),
        Operand::Const(Const::Null))));
    body.blocks[2].term = Term::Goto(3);
    body.blocks[3].term = Term::Return(Some(read(answer)));
    mark_field_region_borrows(&mut body, &crate::effects::Effects::default());
    assert!(body.locals[handle as usize].borrowed);
    assert_eq!(body.locals[handle as usize].borrows, Some(object));
}

#[test]
fn a_call_while_the_field_is_live_ends_the_borrow() {
    let (mut body, object, handle, answer) = field_fixture();
    body.blocks[0].stmts.push(Stmt::new(StmtKind::Eval(RValue::Call {
        func: Callee::Static("close".into()), args: vec![read(object)],
    }), oxc_span::Span::default()));
    body.blocks[0].stmts.push(is_null(answer, handle));
    body.blocks[0].term = Term::Return(Some(read(answer)));
    mark_field_region_borrows(&mut body, &crate::effects::Effects::default());
    assert!(!body.locals[handle as usize].borrowed);
}

#[test]
fn a_field_store_while_the_field_is_live_ends_the_borrow() {
    let (mut body, object, handle, answer) = field_fixture();
    body.blocks[0].stmts.push(Stmt::new(StmtKind::Assign(
        Place::Field { base: object, index: 0, owner: FieldOwner::Class("Salama".into()) },
        RValue::Use(Operand::Const(Const::Null)),
    ), oxc_span::Span::default()));
    body.blocks[0].stmts.push(is_null(answer, handle));
    body.blocks[0].term = Term::Return(Some(read(answer)));
    mark_field_region_borrows(&mut body, &crate::effects::Effects::default());
    assert!(!body.locals[handle as usize].borrowed);
}

#[test]
fn a_field_handed_to_a_call_or_returned_is_not_borrowed() {
    let (mut body, _, handle, _) = field_fixture();
    body.blocks[0].term = Term::Return(Some(read(handle)));
    mark_field_region_borrows(&mut body, &crate::effects::Effects::default());
    assert!(!body.locals[handle as usize].borrowed);

    let (mut body, _, handle, _) = field_fixture();
    let after = body.new_block();
    body.blocks[0].term = Term::Call {
        func: Callee::Runtime("ts_canvas_draw_image"), args: vec![read(handle)],
        dest: None, ret: after, unwind: None,
    };
    body.blocks[after as usize].term = Term::Return(None);
    mark_field_region_borrows(&mut body, &crate::effects::Effects::default());
    assert!(!body.locals[handle as usize].borrowed);
}

fn stmt(kind: StmtKind) -> Stmt { Stmt::new(kind, oxc_span::Span::default()) }

/// `new Point(x, y)` with the constructor inlined, after counting: the
/// constructor's own reference to `this` around its two field stores.
fn constructed(between: Vec<Stmt>) -> (Body, LocalId) {
    let mut body = Body::new("Salama".into(), (Ty::Void, Repr::Int));
    body.new_block();
    let class = Ty::Class("Point".into());
    let made = body.new_local(class.clone(), Repr::F64, None);
    let this = body.new_local(class.clone(), Repr::F64, None);
    let inner = body.new_local(class, Repr::F64, None);
    body.blocks[0].stmts.extend([
        assign(this, RValue::Use(read(made))),
        stmt(StmtKind::Dup(read(this))),
        assign(inner, RValue::Use(Operand::Move(Place::Local(this)))),
        stmt(StmtKind::Assign(
            Place::Field { base: inner, index: 0, owner: FieldOwner::Class("Point".into()) },
            RValue::Use(Operand::Const(Const::Int(1))),
        )),
    ]);
    body.blocks[0].stmts.extend(between);
    body.blocks[0].stmts.push(stmt(StmtKind::Drop(read(inner))));
    body.blocks[0].term = Term::Return(None);
    (body, made)
}

#[test]
fn a_constructor_reference_given_back_at_once_is_not_taken() {
    let (mut body, _) = constructed(Vec::new());
    let mut report = Report { dups: 1, drops: 1, cancelled: 0 };
    cancel_pairs(&mut body, &mut report);
    assert_eq!(report.cancelled, 1);
    assert!(!body.blocks[0].stmts.iter().any(|s| matches!(s.kind, StmtKind::Dup(_) | StmtKind::Drop(_))));
}

#[test]
fn a_call_or_another_release_between_keeps_the_reference() {
    for case in 0..3 {
        let between = match case {
            0 => vec![stmt(StmtKind::Eval(RValue::Call { func: Callee::Static("Salama".into()), args: vec![] }))],
            1 => vec![stmt(StmtKind::Drop(read(0)))],
            _ => vec![stmt(StmtKind::Assign(
                Place::Field { base: 0, index: 1, owner: FieldOwner::Class("Point".into()) },
                RValue::Use(read(2)),
            ))],
        };
        let (mut body, _) = constructed(between);
        let mut report = Report { dups: 1, drops: 1, cancelled: 0 };
        cancel_pairs(&mut body, &mut report);
        assert_eq!(report.cancelled, 0, "case {case}");
    }
}
