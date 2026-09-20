use super::*;
use crate::ty::{Repr, Ty};
use oxc_span::Span;

fn throwing(ctor: bool) -> Body {
    let mut body = Body::new("throwing".into(), (Ty::Void, Repr::Int));
    body.new_block();
    let value = body.new_local(Ty::Class("Error".into()), Repr::Int, None);
    body.blocks[0].stmts.push(Stmt::new(StmtKind::Assign(Place::Local(value), RValue::New {
        class: "Error".into(), args: Vec::new(), on_stack: false, ctor,
    }), Span::default()));
    body.blocks[0].term = Term::Throw { value: Operand::Copy(Place::Local(value)), unwind: None };
    body
}

#[test]
fn only_separate_constructor_allocations_are_eligible() {
    assert!(flow(&throwing(false)).is_some());
    assert!(flow(&throwing(true)).is_none());
}

#[test]
fn handlers_and_cleanup_are_not_forwarded() {
    let mut body = throwing(false);
    let pad = body.new_block();
    body.blocks[0].term = Term::Throw { value: Operand::Copy(Place::Local(0)), unwind: Some(pad) };
    body.blocks[pad as usize].term = Term::Resume;
    assert!(flow(&body).is_some());
    body.blocks[pad as usize].catches = true;
    assert!(flow(&body).is_none());
    body.blocks[pad as usize].catches = false;
    body.blocks[pad as usize].stmts.push(Stmt::new(StmtKind::Eval(
        RValue::Use(Operand::Const(Const::Int(1))),
    ), Span::default()));
    assert!(flow(&body).is_none());
}

#[test]
fn unhandled_throw_inherits_caller_handler_and_renames_value() {
    let callee = flow(&throwing(false)).unwrap();
    let mut caller = Body::new("caller".into(), (Ty::Void, Repr::Int));
    caller.new_block();
    caller.new_local(Ty::Num, Repr::Int, None);
    let returned = caller.new_block();
    let handler = caller.new_block();
    caller.blocks[handler as usize].catches = true;
    caller.blocks[0].term = Term::Call {
        func: Callee::Static("throwing".into()), args: Vec::new(), dest: None,
        ret: returned, unwind: Some(handler),
    };
    let mut statements = Vec::new();
    expand_flow(&mut caller, 0, &callee, &mut statements);
    assert!(matches!(&caller.blocks[3].term,
        Term::Throw { value: Operand::Copy(Place::Local(1)), unwind: Some(pad) } if *pad == handler));
    assert!(matches!(&caller.blocks[3].stmts[0].kind,
        StmtKind::Assign(Place::Local(1), RValue::New { class, ctor: false, .. }) if class == "Error"));
}

fn calls(name: &str, callees: &[&str]) -> Body {
    let mut body = Body::new(name.into(), (Ty::Void, Repr::Int));
    body.new_block();
    body.blocks[0].stmts = callees.iter().map(|callee| Stmt::new(StmtKind::Eval(RValue::Call {
        func: Callee::Static((*callee).into()), args: Vec::new(),
    }), Span::default())).collect();
    body.blocks[0].term = Term::Return(None);
    body
}

#[test]
fn direct_and_mutual_recursion_remain_calls() {
    let mut bodies = vec![calls("self", &["self"]), calls("left", &["right"]),
        calls("right", &["left"]), calls("caller", &["self", "left"])];
    let before: Vec<_> = bodies.iter().map(cost).collect();
    expand_bodies(&mut bodies);
    assert_eq!(bodies.iter().map(cost).collect::<Vec<_>>(), before);
    assert_eq!(static_calls(&bodies[3]).collect::<Vec<_>>(), ["self", "left"]);
}

#[test]
fn zero_growth_wrappers_finish_without_a_depth_limit() {
    let names: Vec<_> = (0..128).map(|index| format!("chain{index}")).collect();
    let mut bodies: Vec<_> = names.iter().enumerate().map(|(index, name)| {
        calls(name, &names.get(index + 1).map(|next| vec![next.as_str()]).unwrap_or_default())
    }).collect();
    expand_bodies(&mut bodies);
    for body in &bodies {
        assert_eq!(cost(body), 1);
        assert_eq!(static_calls(body).count(), 0);
    }
}

#[test]
fn branching_expansion_obeys_each_callers_growth_budget() {
    let names: Vec<_> = (0..8).map(|index| format!("branch{index}")).collect();
    let mut bodies: Vec<_> = names.iter().enumerate().map(|(index, name)| {
        let mut body = if let Some(next) = names.get(index + 1) {
            calls(name, &vec![next.as_str(); MAX_STATEMENTS])
        } else { calls(name, &[]) };
        if index == names.len() - 1 {
            let local = body.new_local(Ty::Num, Repr::Int, None);
            body.blocks[0].stmts.push(Stmt::new(StmtKind::Assign(Place::Local(local),
                RValue::Use(Operand::Const(Const::Int(7)))), Span::default()));
        }
        body
    }).collect();
    let original: Vec<_> = bodies.iter().map(cost).collect();
    expand_bodies(&mut bodies);
    for (body, original) in bodies.iter().zip(original) {
        assert!(cost(body) <= 2 * original + 2 * SMALL_BODY_COST);
    }
    assert!(static_calls(&bodies[0]).count() > 0, "unbounded tree was completely expanded");
}

#[test]
fn exhausted_budget_keeps_positive_growth_calls() {
    let mut callee = calls("callee", &[]);
    callee.new_local(Ty::Num, Repr::Int, None);
    callee.new_local(Ty::Num, Repr::Int, None);
    let mut caller = calls("caller", &["callee"]);
    let templates = HashMap::from_iter([("callee".into(), template(&callee).unwrap())]);
    let mut budget = 0;
    assert!(!sweep(&mut caller, &templates, &HashMap::default(), &mut budget));
    assert_eq!(static_calls(&caller).collect::<Vec<_>>(), ["callee"]);
}

#[test]
fn callers_never_copy_stale_wrappers_that_outgrow_the_template_limit() {
    for reverse in [false, true] {
        let mut leaf = calls("leaf", &[]);
        let local = leaf.new_local(Ty::Num, Repr::Int, None);
        leaf.blocks[0].stmts.extend((0..MAX_STATEMENTS).map(|value| Stmt::new(
            StmtKind::Assign(Place::Local(local), RValue::Use(Operand::Const(Const::Int(value as i64)))),
            Span::default(),
        )));
        let mut bodies = vec![calls("caller", &["wrapper"]), calls("wrapper", &["leaf"; 4]), leaf];
        if reverse { bodies.reverse(); }
        let original: Vec<_> = bodies.iter().map(cost).collect();
        expand_bodies(&mut bodies);
        for (body, original) in bodies.iter().zip(original) {
            assert!(cost(body) <= 2 * original + 2 * SMALL_BODY_COST);
            match body.name.as_str() {
                "caller" => assert_eq!(static_calls(body).collect::<Vec<_>>(), ["wrapper"]),
                "wrapper" => {
                    assert_eq!(static_calls(body).count(), 0);
                    assert!(template(body).is_none());
                    assert!(flow(body).is_none());
                }
                _ => {}
            }
        }
    }
}

#[test]
fn recursive_bodies_can_expand_acyclic_leaves_without_becoming_templates() {
    let mut bodies = [calls("recursive", &["recursive", "leaf"]), calls("leaf", &[]),
        calls("caller", &["recursive"])];
    expand_bodies(&mut bodies);
    assert_eq!(static_calls(&bodies[0]).collect::<Vec<_>>(), ["recursive"]);
    assert_eq!(static_calls(&bodies[2]).collect::<Vec<_>>(), ["recursive"]);
}

#[test]
fn default_constructor_expands_once_before_loop_versions_are_cloned() {
    let local = |id| Operand::Copy(Place::Local(id));
    let assign = |to, value| Stmt::new(StmtKind::Assign(to, value), Span::default());
    let mut constructor = Body::new("Salama.ctor".into(), (Ty::Void, Repr::Int));
    let receiver = constructor.new_local(Ty::Class("Salama".into()), Repr::Int, None);
    let value = constructor.new_local(Ty::Num, Repr::F64, None);
    let missing = constructor.new_temp(Ty::Bool, Repr::Int);
    constructor.params.extend([receiver, value]);
    for _ in 0..3 { constructor.new_block(); }
    constructor.blocks[0].stmts.push(assign(Place::Local(missing),
        RValue::Binary(BinOp::Eq, local(value), Operand::Const(Const::Undef))));
    constructor.blocks[0].term = Term::If { cond: local(missing), then: 1, else_: 2 };
    constructor.blocks[1].stmts.push(assign(Place::Local(value), RValue::Use(Operand::Const(Const::Int(7)))));
    constructor.blocks[1].term = Term::Goto(2);
    constructor.blocks[2].stmts.push(assign(Place::Field {
        base: receiver, index: 0, owner: FieldOwner::Class("Salama".into()),
    }, RValue::Use(local(value))));
    constructor.blocks[2].term = Term::Return(None);

    let mut caller = Body::new("loop".into(), (Ty::Num, Repr::Int));
    let limit = caller.new_local(Ty::Num, Repr::F64, None);
    let index = caller.new_local(Ty::Num, Repr::Int, None);
    let varying = caller.new_temp(Ty::Bool, Repr::Int);
    let invariant = caller.new_temp(Ty::Bool, Repr::Int);
    let condition = caller.new_temp(Ty::Bool, Repr::Int);
    let object = caller.new_local(Ty::Class("Salama".into()), Repr::Int, None);
    caller.params.push(limit);
    for _ in 0..5 { caller.new_block(); }
    caller.blocks[0].stmts.push(assign(Place::Local(index), RValue::Use(Operand::Const(Const::Int(0)))));
    caller.blocks[0].term = Term::Goto(1);
    caller.blocks[1].stmts.extend([
        assign(Place::Local(varying), RValue::Binary(BinOp::Lt, local(index), Operand::Const(Const::Int(3)))),
        assign(Place::Local(invariant), RValue::Binary(BinOp::Gt, local(limit), Operand::Const(Const::Int(8)))),
        assign(Place::Local(condition), RValue::Binary(BinOp::BitAnd, local(varying), local(invariant))),
    ]);
    caller.blocks[1].term = Term::If { cond: local(condition), then: 2, else_: 4 };
    caller.blocks[2].stmts.push(assign(Place::Local(object), RValue::New {
        class: "Salama".into(), args: Vec::new(), on_stack: false, ctor: false,
    }));
    caller.blocks[2].term = Term::Call {
        func: Callee::Static(constructor.name.clone()), args: vec![local(object), Operand::Const(Const::Undef)],
        dest: None, ret: 3, unwind: None,
    };
    caller.blocks[3].stmts.push(assign(Place::Local(index),
        RValue::Binary(BinOp::Add, local(index), Operand::Const(Const::Int(1)))));
    caller.blocks[3].term = Term::Goto(1);
    caller.blocks[4].term = Term::Return(Some(local(index)));

    let mut bodies = [caller, constructor];
    run(&mut bodies, &crate::infer::Analysis::default());
    let caller = &bodies[0];
    assert_eq!(static_calls(caller).count(), 0);
    let stores: Vec<_> = caller.blocks.iter().flat_map(|block| &block.stmts).filter_map(|stmt| {
        if let StmtKind::Assign(Place::Field { base, .. }, _) = stmt.kind { Some(base) } else { None }
    }).collect();
    assert_eq!(stores.len(), 2, "both loop versions must retain the constructor write");
    assert_eq!(stores[0], stores[1], "constructor locals were expanded separately after cloning");
}
