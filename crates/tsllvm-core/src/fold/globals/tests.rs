use super::*;
use crate::ty::{Repr, Ty};
use oxc_span::Span;

fn body(name: &str) -> Body {
    let mut body = Body::new(name.into(), (Ty::Num, Repr::Int));
    body.new_block();
    body
}

fn local(body: &mut Body) -> LocalId {
    body.new_local(Ty::Num, Repr::Int, None)
}

fn read(local: LocalId) -> Operand { Operand::Copy(Place::Local(local)) }

fn assign(place: Place, value: RValue) -> Stmt {
    Stmt::new(StmtKind::Assign(place, value), Span::default())
}

fn store(name: &str, value: i64) -> Stmt {
    assign(Place::Global(name.into()), RValue::Use(Operand::Const(Const::Int(value))))
}

fn reader(name: &str, global: &str) -> Body {
    let mut body = body(name);
    let value = local(&mut body);
    body.blocks[0].stmts.push(assign(Place::Local(value), RValue::Load(Place::Global(global.into()))));
    body.blocks[0].term = Term::Return(Some(read(value)));
    body
}

fn loads(body: &Body, global: &str) -> usize {
    body.blocks.iter().flat_map(|block| &block.stmts).filter(|stmt| {
        matches!(&stmt.kind,
            StmtKind::Assign(_, RValue::Load(Place::Global(name)))
            | StmtKind::Assign(_, RValue::Use(Operand::Copy(Place::Global(name))))
            if name == global)
    }).count()
}

fn has_constant(body: &Body, value: i64) -> bool {
    body.blocks.iter().flat_map(|block| &block.stmts).any(|stmt| {
        matches!(&stmt.kind, StmtKind::Assign(Place::Local(_), RValue::Use(Operand::Const(Const::Int(n)))) if *n == value)
    })
}

#[test]
fn cyclic_store_is_not_a_constant_but_prior_prefix_is() {
    let mut main = body("main");
    main.is_entry = true;
    let counter = local(&mut main);
    let cycle = main.new_block();
    let next = main.new_block();
    main.blocks[0].stmts = vec![
        store("stable", 7),
        assign(Place::Local(counter), RValue::Use(Operand::Const(Const::Int(0)))),
    ];
    main.blocks[0].term = Term::Goto(cycle);
    main.blocks[cycle as usize].stmts.push(assign(Place::Global("changing".into()), RValue::Use(read(counter))));
    main.blocks[cycle as usize].term = Term::Call {
        func: Callee::Static("reader".into()), args: Vec::new(), dest: None, ret: next, unwind: None,
    };
    main.blocks[next as usize].stmts.push(assign(
        Place::Local(counter), RValue::Binary(BinOp::Add, read(counter), Operand::Const(Const::Int(1))),
    ));
    main.blocks[next as usize].term = Term::Goto(cycle);

    let mut reader = reader("reader", "changing");
    let stable = local(&mut reader);
    let result = local(&mut reader);
    reader.blocks[0].stmts.extend([
        assign(Place::Local(stable), RValue::Load(Place::Global("stable".into()))),
        assign(Place::Local(result), RValue::Binary(BinOp::Add, read(0), read(stable))),
    ]);
    reader.blocks[0].term = Term::Return(Some(read(result)));

    let mut bodies = vec![main, reader];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[1], "changing"), 1);
    assert_eq!(loads(&bodies[1], "stable"), 0);
    assert!(has_constant(&bodies[1], 7));
}

#[test]
fn callback_stops_initialization_facts_for_later_stores() {
    let mut main = body("main");
    main.is_entry = true;
    let stable = local(&mut main);
    let later = local(&mut main);
    let result = local(&mut main);
    let after_call = main.new_block();
    main.blocks[0].stmts.push(store("stable", 7));
    main.blocks[0].term = Term::Call {
        func: Callee::Static("reader".into()), args: Vec::new(), dest: None, ret: after_call, unwind: None,
    };
    main.blocks[after_call as usize].stmts = vec![
        store("later", 9),
        assign(Place::Local(stable), RValue::Load(Place::Global("stable".into()))),
        assign(Place::Local(later), RValue::Load(Place::Global("later".into()))),
        assign(Place::Local(result), RValue::Binary(BinOp::Add, read(stable), read(later))),
    ];
    main.blocks[after_call as usize].term = Term::Return(Some(read(result)));
    let mut bodies = vec![main, reader("reader", "later")];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[0], "stable"), 0);
    assert!(has_constant(&bodies[0], 7));
    assert_eq!(loads(&bodies[0], "later"), 1);
    assert_eq!(loads(&bodies[1], "later"), 1);
}

#[test]
fn initializer_read_before_store_prevents_propagation() {
    let mut main = body("main");
    main.is_entry = true;
    let early = local(&mut main);
    let late = local(&mut main);
    let result = local(&mut main);
    main.blocks[0].stmts = vec![
        assign(Place::Local(early), RValue::Load(Place::Global("later".into()))),
        store("later", 9),
        assign(Place::Local(late), RValue::Use(Operand::Copy(Place::Global("later".into())))),
        assign(Place::Local(result), RValue::Binary(BinOp::Add, read(early), read(late))),
    ];
    main.blocks[0].term = Term::Return(Some(read(result)));
    let mut bodies = vec![main, reader("reader", "later")];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[0], "later"), 2);
    assert_eq!(loads(&bodies[1], "later"), 1);
}

#[test]
fn main_prefix_store_reaches_worker_readers() {
    let mut main = body("main");
    main.is_entry = true;
    main.blocks[0].stmts.push(store("stable", 7));
    main.blocks[0].term = Term::Return(Some(Operand::Const(Const::Int(0))));
    let mut worker = body("worker");
    worker.is_worker = true;
    worker.blocks[0].term = Term::Return(Some(Operand::Const(Const::Int(0))));
    let mut bodies = vec![main, reader("reader", "stable"), worker];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[1], "stable"), 0);
    assert!(has_constant(&bodies[1], 7));
}

fn worker_storing(name: &str, value: i64) -> Body {
    let mut worker = body(name);
    worker.is_worker = true;
    worker.blocks[0].stmts.push(store("bound", value));
    worker.blocks[0].term = Term::Return(Some(Operand::Const(Const::Int(0))));
    worker
}

#[test]
fn per_thread_binding_folds_when_every_thread_stores_the_same() {
    let mut main = body("main");
    main.is_entry = true;
    main.blocks[0].stmts.push(store("bound", 34));
    main.blocks[0].term = Term::Return(Some(Operand::Const(Const::Int(0))));
    let mut end = worker_storing("worker.end", 0);
    end.is_teardown = true;
    let mut bodies = vec![main, worker_storing("worker", 34), end, reader("reader", "bound")];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[3], "bound"), 0);
    assert!(has_constant(&bodies[3], 34));
}

#[test]
fn threads_storing_different_values_keep_the_load() {
    let mut main = body("main");
    main.is_entry = true;
    main.blocks[0].stmts.push(store("bound", 34));
    main.blocks[0].term = Term::Return(Some(Operand::Const(Const::Int(0))));
    let mut bodies = vec![main, worker_storing("worker", 35), reader("reader", "bound")];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[2], "bound"), 1);
}

#[test]
fn a_store_outside_every_prefix_keeps_the_load() {
    let mut main = body("main");
    main.is_entry = true;
    main.blocks[0].stmts.push(store("bound", 34));
    main.blocks[0].term = Term::Return(Some(Operand::Const(Const::Int(0))));
    let mut late = body("late");
    late.blocks[0].stmts.push(store("bound", 34));
    late.blocks[0].term = Term::Return(Some(Operand::Const(Const::Int(0))));
    let mut bodies = vec![main, worker_storing("worker", 34), late, reader("reader", "bound")];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[3], "bound"), 1);
}

fn after_initializer(callee: &str) -> Body {
    let mut main = body("main");
    main.is_entry = true;
    let result = local(&mut main);
    let next = main.new_block();
    let pad = main.new_block();
    main.blocks[0].term = Term::Call {
        func: Callee::Static(callee.into()), args: Vec::new(), dest: Some(Place::Local(result)),
        ret: next, unwind: Some(pad),
    };
    main.blocks[next as usize].stmts.push(store("later", 9));
    main.blocks[next as usize].term = Term::Return(None);
    main.blocks[pad as usize].term = Term::Resume;
    main
}

#[test]
fn synchronous_table_loop_can_precede_primitive_constants() {
    let mut make = body("make");
    let table = make.new_local(Ty::TypedArray(crate::ty::Prim::U8), Repr::F64, None);
    let index = local(&mut make);
    let test = make.new_block();
    let write = make.new_block();
    let done = make.new_block();
    let cond = make.new_local(Ty::Bool, Repr::F64, None);
    make.blocks[0].stmts = vec![
        assign(Place::Local(table), RValue::Call {
            func: Callee::Runtime("ts_bytes_new"),
            args: vec![Operand::Const(Const::Int(1)), Operand::Const(Const::F64(4f64.to_bits()))],
        }),
        assign(Place::Local(index), RValue::Use(Operand::Const(Const::Int(0)))),
    ];
    make.blocks[0].term = Term::Goto(test);
    make.blocks[test as usize].stmts.push(assign(Place::Local(cond),
        RValue::Binary(BinOp::Lt, read(index), Operand::Const(Const::Int(4)))));
    make.blocks[test as usize].term = Term::If { cond: read(cond), then: write, else_: done };
    make.blocks[write as usize].stmts = vec![
        assign(Place::Index { base: table, index: Box::new(read(index)) }, RValue::Use(read(index))),
        assign(Place::Local(index), RValue::Binary(BinOp::Add, read(index), Operand::Const(Const::Int(1)))),
    ];
    make.blocks[write as usize].term = Term::Goto(test);
    make.blocks[done as usize].term = Term::Return(Some(read(table)));
    let mut main = after_initializer("@make");
    main.locals[0].ty = Ty::TypedArray(crate::ty::Prim::U8);
    main.blocks[1].stmts.insert(0, assign(Place::Global("table".into()), RValue::Use(read(0))));
    let resume = main.new_block();
    main.blocks[2].term = Term::Goto(resume);
    main.blocks[resume as usize].term = Term::Resume;
    let mut bodies = vec![main, make, reader("read_later", "later"), reader("read_table", "table")];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[2], "later"), 0);
    assert!(has_constant(&bodies[2], 9));
    assert_eq!(loads(&bodies[3], "table"), 1);
    assert!(matches!(bodies[1].blocks[test as usize].term, Term::If { .. }));
}

#[test]
fn transitive_global_reads_prevent_later_propagation() {
    let mut helper = body("helper");
    helper.blocks[0].term = Term::Return(Some(Operand::Copy(Place::Global("later".into()))));
    let mut make = body("make");
    make.blocks[0].stmts.push(Stmt::new(StmtKind::Eval(RValue::Call {
        func: Callee::Static("helper".into()), args: Vec::new(),
    }), Span::default()));
    make.blocks[0].term = Term::Return(None);
    let mut main = after_initializer("make");
    main.blocks[1].stmts.push(store("unread", 12));
    let mut bodies = vec![main, make, helper, reader("read_later", "later"), reader("read_unread", "unread")];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[3], "later"), 1);
    assert_eq!(loads(&bodies[4], "unread"), 0);
    assert!(has_constant(&bodies[4], 12));
}

#[test]
fn global_reads_in_conditions_and_store_indices_are_observations() {
    let mut make = body("make");
    let table = local(&mut make);
    let yes = make.new_block();
    let no = make.new_block();
    make.blocks[0].term = Term::If {
        cond: Operand::Copy(Place::Global("condition".into())), then: yes, else_: no,
    };
    make.blocks[yes as usize].stmts.push(assign(
        Place::Index { base: table, index: Box::new(Operand::Copy(Place::Global("index".into()))) },
        RValue::Use(Operand::Const(Const::Int(1))),
    ));
    make.blocks[yes as usize].term = Term::Return(None);
    make.blocks[no as usize].term = Term::Return(None);
    let mut main = after_initializer("make");
    main.blocks[1].stmts.extend([store("condition", 1), store("index", 2)]);
    let mut bodies = vec![main, make, reader("condition_reader", "condition"), reader("index_reader", "index"), reader("later_reader", "later")];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[2], "condition"), 1);
    assert_eq!(loads(&bodies[3], "index"), 1);
    assert_eq!(loads(&bodies[4], "later"), 0);
}

#[test]
fn opaque_runtime_and_indirect_calls_remain_barriers() {
    for func in [Callee::Runtime("ts_spawn"), Callee::Runtime("ts_array_map"),
        Callee::Closure(Operand::Const(Const::FnRef("reader".into())))]
    {
        let mut make = body("make");
        make.blocks[0].stmts.push(Stmt::new(StmtKind::Eval(RValue::Call { func, args: Vec::new() }), Span::default()));
        make.blocks[0].term = Term::Return(None);
        let mut bodies = vec![after_initializer("make"), make, reader("reader", "later")];
        run(&mut bodies, &mut Vec::new(), 8);
        assert_eq!(loads(&bodies[2], "later"), 1);
    }
}

#[test]
fn recursion_and_suspended_or_captured_bodies_remain_barriers() {
    for variant in 0..5 {
        let mut make = body("make");
        make.blocks[0].term = Term::Return(None);
        match variant {
            0 => make.blocks[0].stmts.push(Stmt::new(StmtKind::Eval(RValue::Call {
                func: Callee::Static("make".into()), args: Vec::new(),
            }), Span::default())),
            1 => make.is_async = true,
            2 => make.is_generator = true,
            3 => make.env_shape = Some(0),
            _ => {
                let captured = local(&mut make);
                make.locals[captured as usize].cell = true;
                make.blocks[0].stmts.push(assign(Place::Local(captured), RValue::Use(Operand::Const(Const::Int(1)))));
            }
        }
        let mut bodies = vec![after_initializer("make"), make, reader("reader", "later")];
        run(&mut bodies, &mut Vec::new(), 8);
        assert_eq!(loads(&bodies[2], "later"), 1);
    }
}

#[test]
fn catches_finally_work_and_cyclic_unwind_chains_remain_barriers() {
    for variant in 0..4 {
        let mut make = body("make");
        make.blocks[0].term = Term::Return(None);
        let mut main = after_initializer("make");
        match variant {
            0 => main.blocks[2].catches = true,
            1 => main.blocks[2].stmts.push(store("cleanup", 3)),
            2 => main.blocks[2].term = Term::Goto(2),
            _ => {
                main.blocks[2].term = Term::Goto(1);
                main.blocks[1].stmts.insert(0, Stmt::new(StmtKind::Eval(RValue::Load(Place::Global("later".into()))), Span::default()));
            }
        }
        let mut bodies = vec![main, make, reader("reader", "later")];
        run(&mut bodies, &mut Vec::new(), 8);
        assert_eq!(loads(&bodies[2], "later"), 1);
    }
}

#[test]
fn callee_exception_handlers_are_not_ignored() {
    let mut make = body("make");
    let next = make.new_block();
    let catch = make.new_block();
    make.blocks[0].term = Term::Call {
        func: Callee::Runtime("ts_bytes_new"), args: Vec::new(), dest: None, ret: next, unwind: Some(catch),
    };
    make.blocks[next as usize].term = Term::Return(None);
    make.blocks[catch as usize].catches = true;
    make.blocks[catch as usize].term = Term::Return(Some(Operand::Copy(Place::Global("later".into()))));
    let mut bodies = vec![after_initializer("make"), make, reader("reader", "later")];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[2], "later"), 1);
}

#[test]
fn unknown_call_result_invalidates_local_constants_and_global_writes_stay_counted() {
    let mut make = body("make");
    make.blocks[0].stmts.push(store("changed", 2));
    make.blocks[0].term = Term::Return(Some(Operand::Const(Const::Int(11))));
    let mut main = after_initializer("make");
    main.blocks[0].stmts = vec![
        store("changed", 1),
        assign(Place::Local(0), RValue::Use(Operand::Const(Const::Int(7)))),
    ];
    main.blocks[1].stmts.push(assign(Place::Global("answer".into()), RValue::Use(read(0))));
    let mut bodies = vec![main, make, reader("changed_reader", "changed"), reader("answer_reader", "answer"), reader("later_reader", "later")];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[2], "changed"), 1);
    assert_eq!(loads(&bodies[3], "answer"), 1);
    assert_eq!(loads(&bodies[4], "later"), 0);
}

#[test]
fn statement_calls_keep_prior_constants_and_invalidate_their_destinations() {
    let mut helper = reader("helper", "stable");
    helper.blocks[0].term = Term::Return(Some(read(0)));
    let mut main = body("main");
    main.is_entry = true;
    let answer = local(&mut main);
    main.blocks[0].stmts = vec![
        store("stable", 4),
        assign(Place::Local(answer), RValue::Use(Operand::Const(Const::Int(7)))),
        assign(Place::Local(answer), RValue::Call { func: Callee::Static("helper".into()), args: Vec::new() }),
        assign(Place::Global("answer".into()), RValue::Use(read(answer))),
        store("later", 9),
    ];
    main.blocks[0].term = Term::Return(None);
    let mut bodies = vec![main, helper, reader("answer_reader", "answer"), reader("later_reader", "later")];
    run(&mut bodies, &mut Vec::new(), 8);
    assert_eq!(loads(&bodies[1], "stable"), 0);
    assert!(has_constant(&bodies[1], 4));
    assert_eq!(loads(&bodies[2], "answer"), 1);
    assert_eq!(loads(&bodies[3], "later"), 0);
}
