use super::*;
use rustc_hash::FxHashSet as HashSet;

struct Native {
    name: String,
    constructor: &'static str,
}

fn eligible(body: &Body) -> bool {
    body.ret.0 == Ty::BigInt && !body.returns_bits
        && !body.is_entry && !body.is_worker && !body.is_teardown
        && !body.is_async && !body.is_generator && !body.env_borrowed
        && body.argc.is_none() && body.env_shape.is_none()
        && body.coroutine.is_none() && body.yields.is_none()
        && body.params.iter().all(|&p| {
            let l = &body.locals[p as usize];
            !l.boxed && !l.cell && l.borrows.is_none() && !l.on_stack
                && !l.borrowed && !l.nonnull_elems && l.frozen_of.is_none() && !l.cached_view
        })
        && body.blocks.iter().all(|b| !matches!(b.term, Term::Await { .. } | Term::Yield { .. } | Term::Park))
}

fn local(l: LocalId) -> Operand { Operand::Copy(Place::Local(l)) }

fn boxed(native: &Native, word: LocalId) -> RValue {
    RValue::Call { func: Callee::Runtime(native.constructor), args: vec![local(word)] }
}

fn wrapper(body: &Body, native: &Native) -> Body {
    let mut wrapper = Body::new(body.name.clone(), body.ret.clone());
    wrapper.self_class = body.self_class.clone();
    wrapper.cold = body.cold;
    for &p in &body.params {
        let decl = &body.locals[p as usize];
        let l = wrapper.new_local(decl.ty.clone(), decl.repr, decl.name.clone());
        wrapper.params.push(l);
    }
    let entry = wrapper.new_block();
    let success = wrapper.new_block();
    let unwind = wrapper.new_block();
    wrapper.fallback_pad = Some(unwind);
    wrapper.blocks[unwind as usize].term = Term::Resume;
    let word = wrapper.new_temp(Ty::Num, Repr::Int);
    let result = wrapper.new_temp(Ty::BigInt, Repr::Int);
    wrapper.blocks[entry as usize].term = Term::Call {
        func: Callee::Static(native.name.clone()),
        args: wrapper.params.iter().map(|&l| local(l)).collect(),
        dest: Some(Place::Local(word)), ret: success, unwind: Some(unwind),
    };
    wrapper.blocks[success as usize].stmts.push(Stmt::new(
        StmtKind::Assign(Place::Local(result), boxed(native, word)), Default::default(),
    ));
    wrapper.blocks[success as usize].term = Term::Return(Some(local(result)));
    wrapper
}

fn convert_returns(body: &mut Body, native: &Native) {
    body.name.clone_from(&native.name);
    body.ret = (Ty::Num, Repr::Int);
    for index in 0..body.blocks.len() {
        let Term::Return(Some(value)) = &body.blocks[index].term else { continue };
        let value = value.clone();
        let word = body.new_temp(Ty::Num, Repr::Int);
        let block = &mut body.blocks[index];
        block.stmts.push(Stmt::new(StmtKind::Assign(Place::Local(word), RValue::Call {
            func: Callee::Runtime("ts_bigint_word"),
            args: vec![value, Operand::Const(Const::Int(0))],
        }), block.span));
        block.term = Term::Return(Some(local(word)));
    }
}

fn rewrite_calls(body: &mut Body, natives: &HashMap<String, Native>) {
    for index in 0..body.blocks.len() {
        let mut out = Vec::new();
        for stmt in std::mem::take(&mut body.blocks[index].stmts) {
            let target = match &stmt.kind {
                StmtKind::Assign(_, RValue::Call { func: Callee::Static(name), .. })
                | StmtKind::Eval(RValue::Call { func: Callee::Static(name), .. }) => natives.get(name.trim_start_matches('@')),
                _ => None,
            };
            let Some(native) = target else { out.push(stmt); continue };
            let (dest, args) = match stmt.kind {
                StmtKind::Assign(dest, RValue::Call { args, .. }) => (Some(dest), args),
                StmtKind::Eval(RValue::Call { args, .. }) => (None, args),
                _ => unreachable!(),
            };
            // Even discarded static calls need their actual LLVM return type.
            let word = body.new_temp(Ty::Num, Repr::Int);
            out.push(Stmt::new(StmtKind::Assign(Place::Local(word), RValue::Call {
                func: Callee::Static(native.name.clone()), args,
            }), stmt.span));
            if let Some(dest) = dest {
                out.push(Stmt::new(StmtKind::Assign(dest, boxed(native, word)), stmt.span));
            }
        }
        body.blocks[index].stmts = out;
        let Term::Call { func: Callee::Static(name), .. } = &body.blocks[index].term else { continue };
        let Some(native) = natives.get(name.trim_start_matches('@')) else { continue };
        let Term::Call { args, dest, ret, unwind, .. } = std::mem::replace(&mut body.blocks[index].term, Term::Unreachable)
            else { unreachable!() };
        let word = body.new_temp(Ty::Num, Repr::Int);
        let next = if let Some(dest) = dest {
            let bridge = body.new_block();
            let span = body.blocks[index].span;
            body.blocks[bridge as usize].span = span;
            body.blocks[bridge as usize].stmts.push(Stmt::new(StmtKind::Assign(dest, boxed(native, word)), span));
            body.blocks[bridge as usize].term = Term::Goto(ret);
            bridge
        } else { ret };
        body.blocks[index].term = Term::Call {
            func: Callee::Static(native.name.clone()), args,
            dest: Some(Place::Local(word)), ret: next, unwind,
        };
    }
}

pub(super) fn run(bodies: &mut Vec<Body>, returns: &HashMap<String, u8>) {
    let mut names: HashSet<String> = bodies.iter().map(|b| b.name.clone()).collect();
    let mut natives = HashMap::default();
    for body in bodies.iter().filter(|b| eligible(b)) {
        let constructor = match returns.get(&body.name) {
            Some(&SIGNED) | Some(&NONNEGATIVE) => "ts_bigint_from_i64",
            Some(&UNSIGNED) => "ts_bigint_from_u64",
            _ => continue,
        };
        let mut name = format!("{}.word", body.name);
        let mut suffix = 0;
        while !names.insert(name.clone()) {
            suffix += 1;
            name = format!("{}.word.{suffix}", body.name);
        }
        natives.insert(body.name.clone(), Native { name, constructor });
    }
    if natives.is_empty() { return; }
    let mut wrappers = Vec::new();
    for body in bodies.iter_mut() {
        if let Some(native) = natives.get(&body.name) {
            wrappers.push(wrapper(body, native));
            convert_returns(body, native);
        }
        rewrite_calls(body, &natives);
    }
    bodies.extend(wrappers);
}
