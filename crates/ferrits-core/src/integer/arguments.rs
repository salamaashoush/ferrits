use super::*;
use rustc_hash::FxHashSet as HashSet;

struct Native {
    name: String,
    projected: Vec<bool>,
    ret: (Ty, Repr),
}

fn eligible(body: &Body) -> bool {
    !body.returns_bits && body.ret.0 != Ty::Never
        && !body.name.ends_with(".ctor")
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

fn word_read(rv: &RValue) -> Option<LocalId> {
    if let RValue::Call { func: Callee::Runtime("ts_bigint_word"), args } = rv
        && let [Operand::Copy(Place::Local(l)), Operand::Const(Const::Int(0))] = args.as_slice()
    { Some(*l) } else { None }
}

fn projected(body: &Body, p: LocalId) -> bool {
    if body.locals[p as usize].ty != Ty::BigInt
        || body.locals.iter().any(|l| l.borrows == Some(p))
    { return false; }
    let mut observed = false;
    for block in &body.blocks {
        for stmt in &block.stmts {
            let (reads, write) = crate::mir::statement_effects(&stmt.kind);
            if write == Some(p) || matches!(stmt.kind, StmtKind::StorageLive(l) | StmtKind::StorageDead(l) if l == p) {
                return false;
            }
            if !reads.contains(&p) { continue; }
            // The whole value is unobservable only when every use takes this limb.
            let StmtKind::Assign(Place::Local(dest), rv) = &stmt.kind else { return false };
            let decl = &body.locals[*dest as usize];
            if word_read(rv) != Some(p) || decl.ty != Ty::Num || decl.repr != Repr::Int
                || decl.boxed || decl.cell || decl.borrows.is_some()
            { return false; }
            observed = true;
        }
        if crate::mir::terminator_reads(&block.term).contains(&p)
            || crate::mir::terminator_writes(&block.term) == Some(p)
        { return false; }
        if let Term::Call { dest: Some(dest), .. } = &block.term {
            let (reads, write) = crate::mir::statement_effects(&StmtKind::Assign(
                dest.clone(), RValue::Use(Operand::Const(Const::Undef)),
            ));
            if reads.contains(&p) || write == Some(p) { return false; }
        }
    }
    observed
}

fn local(l: LocalId) -> Operand { Operand::Copy(Place::Local(l)) }

fn extract(body: &mut Body, value: Operand, out: &mut Vec<Stmt>, span: oxc_span::Span) -> Operand {
    let word = body.new_temp(Ty::Num, Repr::Int);
    out.push(Stmt::new(StmtKind::Assign(Place::Local(word), RValue::Call {
        func: Callee::Runtime("ts_bigint_word"), args: vec![value, Operand::Const(Const::Int(0))],
    }), span));
    local(word)
}

fn wrapper(body: &Body, native: &Native) -> Body {
    let mut wrapper = Body::new(body.name.clone(), body.ret.clone());
    wrapper.self_class = body.self_class.clone();
    wrapper.cold = body.cold;
    let mut stmts = Vec::new();
    let mut args = Vec::new();
    for &p in &body.params {
        let decl = &body.locals[p as usize];
        let l = wrapper.new_local(decl.ty.clone(), decl.repr, decl.name.clone());
        wrapper.params.push(l);
    }
    for (index, &project) in native.projected.iter().enumerate() {
        let value = local(wrapper.params[index]);
        args.push(if project {
            extract(&mut wrapper, value, &mut stmts, Default::default())
        } else { value });
    }
    let entry = wrapper.new_block();
    let success = wrapper.new_block();
    let unwind = wrapper.new_block();
    wrapper.fallback_pad = Some(unwind);
    wrapper.blocks[unwind as usize].term = Term::Resume;
    let result = (body.ret.0 != Ty::Void).then(|| wrapper.new_temp(body.ret.0.clone(), body.ret.1));
    wrapper.blocks[entry as usize].stmts = stmts;
    wrapper.blocks[entry as usize].term = Term::Call {
        func: Callee::Static(native.name.clone()), args,
        dest: result.map(Place::Local), ret: success, unwind: Some(unwind),
    };
    wrapper.blocks[success as usize].term = Term::Return(result.map(local));
    wrapper
}

fn rewrite_body(body: &mut Body, native: &Native) {
    let params: HashSet<_> = body.params.iter().zip(&native.projected)
        .filter_map(|(&p, &project)| project.then_some(p)).collect();
    body.name.clone_from(&native.name);
    for &p in &params {
        body.locals[p as usize].ty = Ty::Num;
        body.locals[p as usize].repr = Repr::Int;
    }
    for block in &mut body.blocks {
        for stmt in &mut block.stmts {
            if let StmtKind::Assign(_, rv) = &mut stmt.kind
                && let Some(p) = word_read(rv).filter(|p| params.contains(p))
            { *rv = RValue::Use(local(p)); }
        }
    }
}

fn call<'a>(body: &mut Body, func: &mut Callee, args: &mut [Operand], natives: &'a HashMap<String, Native>, out: &mut Vec<Stmt>, span: oxc_span::Span) -> Option<&'a Native> {
    let Callee::Static(name) = func else { return None };
    let native = natives.get(name.trim_start_matches('@'))?;
    if args.len() != native.projected.len() { return None; }
    for (arg, &project) in args.iter_mut().zip(&native.projected) {
        if project { *arg = extract(body, arg.clone(), out, span); }
    }
    name.clone_from(&native.name);
    Some(native)
}

fn rewrite_calls(body: &mut Body, natives: &HashMap<String, Native>) -> bool {
    let mut changed = false;
    for index in 0..body.blocks.len() {
        let mut out = Vec::new();
        for mut stmt in std::mem::take(&mut body.blocks[index].stmts) {
            if let StmtKind::Assign(_, RValue::Call { func, args }) | StmtKind::Eval(RValue::Call { func, args }) = &mut stmt.kind
                && let Some(native) = call(body, func, args, natives, &mut out, stmt.span)
            {
                changed = true;
                if native.ret.0 != Ty::Void && let StmtKind::Eval(rv) = stmt.kind {
                    let result = body.new_temp(native.ret.0.clone(), native.ret.1);
                    stmt.kind = StmtKind::Assign(Place::Local(result), rv);
                }
            }
            out.push(stmt);
        }
        let mut term = std::mem::replace(&mut body.blocks[index].term, Term::Unreachable);
        let span = body.blocks[index].span;
        if let Term::Call { func, args, dest, .. } = &mut term
            && let Some(native) = call(body, func, args, natives, &mut out, span)
        {
            changed = true;
            if dest.is_none() && native.ret.0 != Ty::Void {
                *dest = Some(Place::Local(body.new_temp(native.ret.0.clone(), native.ret.1)));
            }
        }
        body.blocks[index].stmts = out;
        body.blocks[index].term = term;
    }
    changed
}

pub(super) fn run(bodies: &mut Vec<Body>, returns: &mut HashMap<String, u8>, numbers: &mut storage::Returns) -> Vec<usize> {
    let mut names: HashSet<String> = bodies.iter().map(|b| b.name.clone()).collect();
    let mut natives = HashMap::default();
    for body in bodies.iter().filter(|b| eligible(b)) {
        let projected: Vec<_> = body.params.iter().map(|&p| projected(body, p)).collect();
        if !projected.iter().any(|p| *p) { continue; }
        let mut name = format!("{}.args", body.name);
        let mut suffix = 0;
        while !names.insert(name.clone()) {
            suffix += 1;
            name = format!("{}.args.{suffix}", body.name);
        }
        if let Some(&kind) = returns.get(&body.name) { returns.insert(name.clone(), kind); }
        if let Some(&width) = numbers.get(&body.name) { numbers.insert(name.clone(), width); }
        natives.insert(body.name.clone(), Native { name, projected, ret: body.ret.clone() });
    }
    if natives.is_empty() { return Vec::new(); }
    let mut wrappers = Vec::new();
    let mut callers = Vec::new();
    for (index, body) in bodies.iter_mut().enumerate() {
        if let Some(native) = natives.get(&body.name) {
            wrappers.push(wrapper(body, native));
            rewrite_body(body, native);
        }
        if rewrite_calls(body, &natives) { callers.push(index); }
    }
    bodies.extend(wrappers);
    callers
}
