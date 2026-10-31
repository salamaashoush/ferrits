//! A function that answers one of its own arguments, answered at the call.
//!
//! `finishNode(node, pos)` sets two fields and returns `node`, and most of its
//! callers throw the answer away. A counted return is owned, so the callee
//! increments what it hands back and every caller releases it again, used or
//! not. For a class that can reach itself that release is also a candidate
//! for the cycle collector, since the count it leaves is not zero: tsc-ts's
//! parser made half a million of them a run through this one shape, and every
//! one was walked again by the next collection.
//!
//! The answer is already in the caller's hands, so the call need not make it.
//! A body that returns the same parameter on every path, and never writes
//! that parameter, becomes `<name>.void`, which returns nothing, and every
//! direct call to it reads the argument it passed instead. That copy is an
//! ordinary one, which the release pass moves, borrows or counts like any
//! other. Swift's function signature optimisation is the shape: the
//! specialised body for the calls that can see it, and under the old name a
//! thunk with the old signature for everything that cannot, the vtable slots,
//! the witnesses and a function held as a value.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use oxc_span::Span;

use crate::mir::*;
use crate::ty::{Repr, Ty};

/// Every body that answers an argument is specialised and its thunk added
/// beside it.
///
/// Before inlining, so that a body inlined at a call answers with
/// the caller's own local rather than with a copy of the parameter it was
/// handed: inlined first, the argument's copy took a count for the answer and
/// the discarded answer gave it back a block later, where nothing cancels.
///
/// To a fixed point, because a body answering what such a call answered is one
/// of these itself once that call reads its argument instead. The thunks and
/// the specialised bodies are not offered again.
pub fn run(bodies: &mut Vec<Body>) {
    let mut made: HashSet<String> = HashSet::default();
    for _ in 0..8 {
        let returned: HashMap<String, (usize, Ty)> = bodies
            .iter()
            .filter(|b| !made.contains(&b.name))
            .filter_map(|b| returned_param(b).map(|i| (b.name.clone(), (i, b.ret.0.clone()))))
            .collect();
        if returned.is_empty() {
            return;
        }
        for body in bodies.iter_mut() {
            rewrite_calls(body, &returned);
        }
        let mut thunks = Vec::new();
        for body in bodies.iter_mut() {
            if let Some((index, _)) = returned.get(&body.name) {
                let thunk = specialise(body, *index);
                made.insert(body.name.clone());
                made.insert(thunk.name.clone());
                thunks.push(thunk);
            }
        }
        bodies.extend(thunks);
    }
}

/// The parameter every `return` in the body hands back, where there is one
/// and nothing in the body writes it.
fn returned_param(body: &Body) -> Option<usize> {
    if body.is_entry
        || body.is_worker
        || body.is_teardown
        || body.is_async
        || body.is_generator
        || body.coroutine.is_some()
        || body.returns_bits
        || body.env_shape.is_some()
        || body.argc.is_some()
    {
        return None;
    }
    let ret = &body.ret.0;
    if !rc_managed(ret) || !crate::own::table::runtime_counts(ret) {
        return None;
    }
    let written = written(body);
    let mut found: Option<LocalId> = None;
    for block in &body.blocks {
        let Term::Return(value) = &block.term else { continue };
        let Some(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) = value else {
            return None;
        };
        let p = source_param(body, *l, &written, &mut HashSet::default())?;
        if found.is_some_and(|f| f != p) {
            return None;
        }
        found = Some(p);
    }
    let p = found?;
    let decl = &body.locals[p as usize];
    // No `Repr` comparison: a counted value is a pointer whatever the number
    // representation analysis wrote beside it.
    if decl.boxed || decl.cell || written.contains_key(&p) || decl.ty != *ret {
        return None;
    }
    body.params.iter().position(|&q| q == p)
}

/// What each local is assigned, by statement or as a call's destination.
fn written(body: &Body) -> HashMap<LocalId, Vec<Option<&RValue>>> {
    let mut out: HashMap<LocalId, Vec<Option<&RValue>>> = HashMap::default();
    for block in &body.blocks {
        for st in &block.stmts {
            if let StmtKind::Assign(Place::Local(l), rv) = &st.kind {
                out.entry(*l).or_default().push(Some(rv));
            }
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. } | Term::Await { dest: Some(Place::Local(l)), .. } =
            &block.term
        {
            out.entry(*l).or_default().push(None);
        }
    }
    out
}

/// The parameter a local is a copy of on every assignment to it.
fn source_param(
    body: &Body,
    l: LocalId,
    written: &HashMap<LocalId, Vec<Option<&RValue>>>,
    seen: &mut HashSet<LocalId>,
) -> Option<LocalId> {
    if body.params.contains(&l) {
        return Some(l);
    }
    if !seen.insert(l) || body.locals[l as usize].boxed {
        return None;
    }
    let mut found = None;
    for def in written.get(&l)? {
        let Some(RValue::Use(Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m)))) = def else {
            return None;
        };
        let p = source_param(body, *m, written, seen)?;
        if found.is_some_and(|f| f != p) {
            return None;
        }
        found = Some(p);
    }
    found
}

fn void_name(name: &str) -> String {
    format!("{name}.void")
}

/// The callee a call names directly and whose answer is an argument, with the
/// position of that argument, where the call keeps the answer at the type the
/// callee gives it. Any other call still reaches the thunk, which is the old
/// signature and so the old answer.
fn forwarded(
    body: &Body,
    func: &Callee,
    dest: &Place,
    returned: &HashMap<String, (usize, Ty)>,
) -> Option<(String, usize, Ty)> {
    let Callee::Static(name) = func else { return None };
    let name = name.trim_start_matches('@');
    let (index, ty) = returned.get(name)?;
    let Place::Local(d) = dest else { return None };
    (body.ty_of(*d) == ty).then(|| (void_name(name), *index, ty.clone()))
}

/// The argument as something that can be read again after the call: a local
/// as it is, and anything else copied into one first, so the value read is the
/// one the call was handed. A local the call took for the parameter is held in
/// the parameter's representation already, a subclass instance for its base
/// among them, so it needs no copy of the parameter's type.
fn stable_operand(body: &mut Body, arg: &Operand, ty: &Ty, repr: Repr, before: &mut Vec<Stmt>, span: Span) -> Operand {
    match arg {
        Operand::Copy(Place::Local(a)) if !body.locals[*a as usize].boxed => arg.clone(),
        Operand::Const(_) => arg.clone(),
        _ => {
            let t = body.new_local(ty.clone(), repr, None);
            before.push(Stmt::new(StmtKind::Assign(Place::Local(t), RValue::Use(arg.clone())), span));
            Operand::Copy(Place::Local(t))
        }
    }
}

fn rewrite_calls(body: &mut Body, returned: &HashMap<String, (usize, Ty)>) {
    let mut preds = vec![0u32; body.blocks.len()];
    for block in &body.blocks {
        for s in block.term.successors() {
            preds[s as usize] += 1;
        }
    }
    for b in 0..body.blocks.len() {
        let stmts = std::mem::take(&mut body.blocks[b].stmts);
        let mut out = Vec::with_capacity(stmts.len());
        for st in stmts {
            let StmtKind::Assign(dest, RValue::Call { func, args }) = &st.kind else {
                out.push(st);
                continue;
            };
            let Some((name, index, ty)) = forwarded(body, func, dest, returned) else {
                out.push(st);
                continue;
            };
            let Some(arg) = args.get(index) else {
                out.push(st);
                continue;
            };
            let repr = place_repr(body, dest);
            let (dest, mut args, span) = (dest.clone(), args.clone(), st.span);
            let value = stable_operand(body, arg, &ty, repr, &mut out, span);
            args[index] = value.clone();
            out.push(Stmt::new(StmtKind::Eval(RValue::Call { func: Callee::Static(name), args }), span));
            out.push(Stmt::new(StmtKind::Assign(dest, RValue::Use(value)), span));
        }
        body.blocks[b].stmts = out;

        let Term::Call { func, args, dest: Some(dest), ret, .. } = &body.blocks[b].term else { continue };
        let Some((name, index, ty)) = forwarded(body, func, dest, returned) else { continue };
        let Some(arg) = args.get(index).cloned() else { continue };
        let (dest, ret) = (dest.clone(), *ret);
        let repr = place_repr(body, &dest);
        let span = body.blocks[b].span;
        let mut before = Vec::new();
        let value = stable_operand(body, &arg, &ty, repr, &mut before, span);
        body.blocks[b].stmts.extend(before);
        let assign = Stmt::new(StmtKind::Assign(dest, RValue::Use(value.clone())), span);
        // On the edge the call returns along, which is its own block only
        // where nothing else arrives there.
        let landing = if preds[ret as usize] == 1 {
            body.blocks[ret as usize].stmts.insert(0, assign);
            ret
        } else {
            let edge = body.new_block();
            body.blocks[edge as usize].stmts.push(assign);
            body.blocks[edge as usize].term = Term::Goto(ret);
            body.blocks[edge as usize].span = span;
            preds.push(1);
            edge
        };
        if let Term::Call { func, args, dest, ret, .. } = &mut body.blocks[b].term {
            *func = Callee::Static(name);
            args[index] = value;
            *dest = None;
            *ret = landing;
        }
    }
}

fn place_repr(body: &Body, p: &Place) -> Repr {
    match p {
        Place::Local(l) => body.repr_of(*l),
        _ => Repr::Int,
    }
}

/// `body` becomes the specialised body and the thunk under its old name is
/// what this answers.
fn specialise(body: &mut Body, index: usize) -> Body {
    let name = std::mem::take(&mut body.name);
    body.name = void_name(&name);
    let ret = std::mem::replace(&mut body.ret, (Ty::Void, Repr::Int));
    for block in &mut body.blocks {
        if let Term::Return(value) = &mut block.term {
            *value = None;
        }
    }
    let mut thunk = Body::new(name, ret);
    let params: Vec<LocalId> = body
        .params
        .iter()
        .map(|&p| {
            let decl = &body.locals[p as usize];
            thunk.new_local(decl.ty.clone(), decl.repr, decl.name.clone())
        })
        .collect();
    thunk.params = params.clone();
    let entry = thunk.new_block();
    let done = thunk.new_block();
    thunk.blocks[entry as usize].term = Term::Call {
        func: Callee::Static(body.name.clone()),
        args: params.iter().map(|&p| Operand::Copy(Place::Local(p))).collect(),
        dest: None,
        ret: done,
        unwind: None,
    };
    thunk.blocks[done as usize].term = Term::Return(Some(Operand::Copy(Place::Local(params[index]))));
    thunk
}
