use rustc_hash::FxHashMap as HashMap;

use crate::mir::*;

struct Template {
    locals: Vec<LocalDecl>,
    params: Vec<LocalId>,
    stmts: Vec<Stmt>,
    result: Option<Operand>,
}

struct Flow {
    locals: Vec<LocalDecl>,
    params: Vec<LocalId>,
    blocks: Vec<Block>,
}

fn eligible(body: &Body) -> bool {
    !body.is_entry && !body.is_worker && !body.is_teardown && !body.is_async && !body.is_generator
        && !body.returns_bits && body.argc.is_none() && body.env_shape.is_none() && body.coroutine.is_none()
        && body.locals.len() <= 64
        && !body.locals.iter().any(|l| l.boxed || l.cell || l.borrows.is_some())
}

fn simple(o: &Operand) -> bool {
    matches!(o, Operand::Copy(Place::Local(_)) | Operand::Const(_))
}

fn flow(body: &Body) -> Option<Flow> {
    if !eligible(body) || body.blocks.len() > 12
        || body.blocks.iter().map(|b| b.stmts.len()).sum::<usize>() > 32
    { return None; }
    let mut blocks = body.blocks.clone();
    for block in &mut blocks {
        if block.catches { return None; }
        for stmt in &mut block.stmts {
            let rv = match &mut stmt.kind {
                StmtKind::Assign(Place::Local(_), rv) | StmtKind::Eval(rv) => rv,
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => continue,
                _ => return None,
            };
            let mut valid = true;
            if !operands(rv, |o| valid &= simple(o)) || !valid { return None; }
            if let RValue::Call { func: Callee::Runtime(name), .. } = rv
                && !crate::rt::find(name).is_some_and(|r| r.flags.has(crate::rt::Flag::NOUNWIND))
            { return None; }
        }
        match &block.term {
            Term::Goto(_) | Term::Resume | Term::Unreachable => {}
            Term::Return(value) if value.as_ref().is_none_or(simple) => {}
            Term::If { cond, .. } if simple(cond) => {}
            Term::Switch { scrutinee, .. } if simple(scrutinee) => {}
            Term::Call { func: Callee::Static(_) | Callee::Runtime(_) | Callee::Intrinsic(..), args, dest, unwind, .. }
                if args.iter().all(simple) && dest.as_ref().is_none_or(|p| matches!(p, Place::Local(_))) =>
            {
                if let Some(pad) = unwind {
                    let pad = &body.blocks[*pad as usize];
                    if !pad.stmts.is_empty() || !matches!(pad.term, Term::Resume) { return None; }
                }
            }
            _ => return None,
        }
    }
    Some(Flow { locals: body.locals.clone(), params: body.params.clone(), blocks })
}

fn operands(rv: &mut RValue, mut visit: impl FnMut(&mut Operand)) -> bool {
    match rv {
        RValue::Use(o) | RValue::Unary(_, o) | RValue::Cast { val: o, .. } => visit(o),
        RValue::Binary(_, a, b) => { visit(a); visit(b); }
        RValue::Integer { args, .. }
        | RValue::Call { func: Callee::Static(_) | Callee::Runtime(_) | Callee::Intrinsic(..), args } => {
            for arg in args { visit(arg); }
        }
        _ => return false,
    }
    true
}

fn template(body: &Body) -> Option<Template> {
    if !eligible(body) { return None; }
    let first = body.blocks.first()?;
    let Term::Return(result) = &first.term else { return None };
    if first.stmts.len() > 32 { return None; }
    if result.as_ref().is_some_and(|o| !simple(o)) { return None; }
    let mut stmts = first.stmts.clone();
    for stmt in &mut stmts {
        let rv = match &mut stmt.kind {
            StmtKind::Assign(Place::Local(_), rv) | StmtKind::Eval(rv) => rv,
            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => continue,
            _ => return None,
        };
        let mut valid = true;
        if !operands(rv, |o| valid &= simple(o)) || !valid { return None; }
        if let RValue::Call { func: Callee::Runtime(name), .. } = rv
            && !crate::rt::find(name).is_some_and(|r| r.flags.has(crate::rt::Flag::NOUNWIND))
        { return None; }
    }
    Some(Template { locals: body.locals.clone(), params: body.params.clone(), stmts, result: result.clone() })
}

fn expand_flow(body: &mut Body, index: usize, flow: &Flow, out: &mut Vec<Stmt>) {
    let Term::Call { args, dest, ret, unwind, .. } = body.blocks[index].term.clone() else { unreachable!() };
    let span = body.blocks[index].span;
    let offset = body.locals.len() as LocalId;
    let entry = body.blocks.len() as BlockId;
    body.locals.extend(flow.locals.iter().cloned());
    let rename = |o: &mut Operand| {
        if let Operand::Copy(Place::Local(l)) = o { *l += offset; }
    };
    for (&param, arg) in flow.params.iter().zip(args) {
        out.push(Stmt::new(StmtKind::Assign(Place::Local(param + offset), RValue::Use(arg)), span));
    }
    for mut block in flow.blocks.clone() {
        for stmt in &mut block.stmts {
            match &mut stmt.kind {
                StmtKind::Assign(Place::Local(l), rv) => { *l += offset; operands(rv, rename); }
                StmtKind::Eval(rv) => { operands(rv, rename); }
                StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => *l += offset,
                _ => unreachable!(),
            }
        }
        match &mut block.term {
            Term::Goto(next) => *next += entry,
            Term::If { cond, then, else_ } => { rename(cond); *then += entry; *else_ += entry; }
            Term::Switch { scrutinee, arms, default } => {
                rename(scrutinee);
                for (_, next) in arms { *next += entry; }
                *default += entry;
            }
            Term::Call { args, dest, ret, unwind: pad, .. } => {
                for arg in args { rename(arg); }
                if let Some(Place::Local(l)) = dest { *l += offset; }
                *ret += entry;
                // The callee has no handler of its own. Counting has not run
                // yet, so the caller's unwind edge will release both frames'
                // live locals after they become one frame.
                if pad.is_some() { *pad = unwind; }
            }
            Term::Return(value) => {
                if let (Some(dest), Some(value)) = (dest.clone(), value) {
                    rename(value);
                    block.stmts.push(Stmt::new(StmtKind::Assign(dest, RValue::Use(value.clone())), block.span));
                }
                block.term = Term::Goto(ret);
            }
            Term::Resume => block.term = Term::Unreachable,
            Term::Unreachable => {}
            _ => unreachable!(),
        }
        body.blocks.push(block);
    }
    body.blocks[index].term = Term::Goto(entry);
}

fn expand(body: &mut Body, template: &Template, args: &[Operand], dest: Option<Place>, span: oxc_span::Span) -> Vec<Stmt> {
    let offset = body.locals.len() as LocalId;
    body.locals.extend(template.locals.iter().cloned());
    let rename = |o: &mut Operand| {
        if let Operand::Copy(Place::Local(l)) = o { *l += offset; }
    };
    let mut out = Vec::new();
    for (&param, arg) in template.params.iter().zip(args) {
        out.push(Stmt::new(StmtKind::Assign(Place::Local(param + offset), RValue::Use(arg.clone())), span));
    }
    for mut stmt in template.stmts.clone() {
        match &mut stmt.kind {
            StmtKind::Assign(Place::Local(l), rv) => { *l += offset; operands(rv, rename); }
            StmtKind::Eval(rv) => { operands(rv, rename); }
            StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => *l += offset,
            _ => unreachable!(),
        }
        out.push(stmt);
    }
    if let (Some(dest), Some(mut value)) = (dest, template.result.clone()) {
        rename(&mut value);
        out.push(Stmt::new(StmtKind::Assign(dest, RValue::Use(value)), span));
    }
    out
}

pub fn run(bodies: &mut [Body]) {
    let templates: HashMap<String, Template> = bodies.iter().filter_map(|b| template(b).map(|t| (b.name.clone(), t))).collect();
    let flows: HashMap<String, Flow> = bodies.iter().filter_map(|b| flow(b).map(|t| (b.name.clone(), t))).collect();
    for body in bodies {
        for index in 0..body.blocks.len() {
            let stmts = std::mem::take(&mut body.blocks[index].stmts);
            let mut out = Vec::new();
            for stmt in stmts {
                let call = match &stmt.kind {
                    StmtKind::Assign(dest, RValue::Call { func: Callee::Static(name), args }) => Some((name, args, Some(dest.clone()))),
                    StmtKind::Eval(RValue::Call { func: Callee::Static(name), args }) => Some((name, args, None)),
                    _ => None,
                };
                if let Some((name, args, dest)) = call
                    && let Some(template) = templates.get(name.trim_start_matches('@'))
                    && args.len() == template.params.len()
                {
                    out.extend(expand(body, template, args, dest, stmt.span));
                } else { out.push(stmt); }
            }
            if let Term::Call { func: Callee::Static(name), args, dest, ret, .. } = &body.blocks[index].term
                && let Some(template) = templates.get(name.trim_start_matches('@'))
                && args.len() == template.params.len()
            {
                let (args, dest, ret) = (args.clone(), dest.clone(), *ret);
                out.extend(expand(body, template, &args, dest, body.blocks[index].span));
                body.blocks[index].term = Term::Goto(ret);
            } else if let Term::Call { func: Callee::Static(name), args, .. } = &body.blocks[index].term
                && let Some(flow) = flows.get(name.trim_start_matches('@'))
                && args.len() == flow.params.len()
            {
                expand_flow(body, index, flow, &mut out);
            }
            body.blocks[index].stmts = out;
        }
    }
}
