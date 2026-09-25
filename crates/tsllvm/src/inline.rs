use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::mir::*;

mod scalar;
mod unswitch;
#[cfg(test)]
mod tests;

const MAX_LOCALS: usize = 64;
const MAX_STATEMENTS: usize = 32;
const MAX_BLOCKS: usize = 24;
const SMALL_BODY_COST: usize = MAX_LOCALS + MAX_STATEMENTS + MAX_BLOCKS;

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
        && body.locals.len() <= MAX_LOCALS
        && !body.locals.iter().any(|l| l.boxed || l.cell || l.borrows.is_some())
}

fn simple(o: &Operand) -> bool {
    matches!(o, Operand::Copy(Place::Local(_) | Place::Global(_) | Place::Field { .. }) | Operand::Const(_))
}

fn rename_place(place: &mut Place, offset: LocalId) {
    match place {
        Place::Local(l) | Place::Field { base: l, .. } => *l += offset,
        Place::Global(_) => {}
        _ => unreachable!(),
    }
}

fn rename_operand(operand: &mut Operand, offset: LocalId) {
    if let Operand::Copy(place) = operand { rename_place(place, offset); }
}

fn outer_unwind(body: &Body, unwind: Option<BlockId>) -> bool {
    unwind.is_none_or(|pad| {
        let pad = &body.blocks[pad as usize];
        pad.stmts.is_empty() && matches!(pad.term, Term::Resume)
    })
}

fn flow(body: &Body) -> Option<Flow> {
    if !eligible(body) || body.blocks.len() > MAX_BLOCKS
        || body.blocks.iter().map(|b| b.stmts.len()).sum::<usize>() > MAX_STATEMENTS
    { return None; }
    let mut blocks = body.blocks.clone();
    for block in &mut blocks {
        if block.catches { return None; }
        for stmt in &mut block.stmts {
            let rv = match &mut stmt.kind {
                StmtKind::Assign(Place::Local(_) | Place::Field { .. }, rv) | StmtKind::Eval(rv) => rv,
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
                if !outer_unwind(body, *unwind) { return None; }
            }
            Term::Throw { value, unwind } if simple(value) && outer_unwind(body, *unwind) => {}
            _ => return None,
        }
    }
    Some(Flow { locals: body.locals.clone(), params: body.params.clone(), blocks })
}

fn operands(rv: &mut RValue, mut visit: impl FnMut(&mut Operand)) -> bool {
    match rv {
        RValue::Use(o) | RValue::Unary(_, o) | RValue::Cast { val: o, .. } => visit(o),
        RValue::Load(place @ (Place::Global(_) | Place::Local(_) | Place::Field { .. })) => {
            let mut operand = Operand::Copy(place.clone());
            visit(&mut operand);
            let Operand::Copy(renamed) = operand else { unreachable!() };
            *place = renamed;
        }
        RValue::Binary(_, a, b) => { visit(a); visit(b); }
        RValue::Integer { args, .. }
        | RValue::Call { func: Callee::Static(_) | Callee::Runtime(_) | Callee::Intrinsic(..), args } => {
            for arg in args { visit(arg); }
        }
        // Constructors that can run user code need a separate call with its own unwind edge.
        RValue::New { args, ctor: false, .. } if args.is_empty() => {}
        _ => return false,
    }
    true
}

fn template(body: &Body) -> Option<Template> {
    if !eligible(body) { return None; }
    let first = body.blocks.first()?;
    let Term::Return(result) = &first.term else { return None };
    if first.stmts.len() > MAX_STATEMENTS { return None; }
    if result.as_ref().is_some_and(|o| !simple(o)) { return None; }
    let mut stmts = first.stmts.clone();
    for stmt in &mut stmts {
        let rv = match &mut stmt.kind {
            StmtKind::Assign(Place::Local(_) | Place::Field { .. }, rv) | StmtKind::Eval(rv) => rv,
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
    let rename = |o: &mut Operand| rename_operand(o, offset);
    for (&param, arg) in flow.params.iter().zip(args) {
        out.push(Stmt::new(StmtKind::Assign(Place::Local(param + offset), RValue::Use(arg)), span));
    }
    for mut block in flow.blocks.clone() {
        for stmt in &mut block.stmts {
            match &mut stmt.kind {
                StmtKind::Assign(place, rv) => { rename_place(place, offset); operands(rv, rename); }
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
            Term::Throw { value, unwind: pad } => {
                rename(value);
                *pad = unwind;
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
    let rename = |o: &mut Operand| rename_operand(o, offset);
    let mut out = Vec::new();
    for (&param, arg) in template.params.iter().zip(args) {
        out.push(Stmt::new(StmtKind::Assign(Place::Local(param + offset), RValue::Use(arg.clone())), span));
    }
    for mut stmt in template.stmts.clone() {
        match &mut stmt.kind {
            StmtKind::Assign(place, rv) => { rename_place(place, offset); operands(rv, rename); }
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

fn cost(body: &Body) -> usize {
    body.locals.len() + body.blocks.len() + body.blocks.iter().map(|block| block.stmts.len()).sum::<usize>()
}

fn template_cost(template: &Template, destination: bool, replaces_statement: bool) -> usize {
    (template.locals.len() + template.params.len() + template.stmts.len()
        + usize::from(destination && template.result.is_some())).saturating_sub(usize::from(replaces_statement))
}

fn flow_cost(flow: &Flow, destination: bool) -> usize {
    flow.locals.len() + flow.params.len() + flow.blocks.len() + flow.blocks.iter().map(|block|
        block.stmts.len() + usize::from(destination && matches!(block.term, Term::Return(Some(_))))).sum::<usize>()
}

fn spend(budget: &mut usize, cost: usize) -> bool {
    if cost > *budget { return false; }
    *budget -= cost;
    true
}

fn static_calls(body: &Body) -> impl Iterator<Item = &str> {
    body.blocks.iter().flat_map(|block| {
        block.stmts.iter().filter_map(|stmt| match &stmt.kind {
            StmtKind::Assign(_, RValue::Call { func: Callee::Static(name), .. })
            | StmtKind::Eval(RValue::Call { func: Callee::Static(name), .. }) => Some(name.as_str()),
            _ => None,
        }).chain(match &block.term {
            Term::Call { func: Callee::Static(name), .. } => Some(name.as_str()),
            _ => None,
        })
    }).map(|name| name.trim_start_matches('@'))
}

fn sweep(body: &mut Body, templates: &HashMap<String, Template>, flows: &HashMap<String, Flow>, budget: &mut usize) -> bool {
    let mut changed = false;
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
                && spend(budget, template_cost(template, dest.is_some(), true))
            {
                out.extend(expand(body, template, args, dest, stmt.span));
                changed = true;
            } else { out.push(stmt); }
        }
        if let Term::Call { func: Callee::Static(name), args, dest, ret, .. } = &body.blocks[index].term
            && let Some(template) = templates.get(name.trim_start_matches('@'))
            && args.len() == template.params.len()
            && spend(budget, template_cost(template, dest.is_some(), false))
        {
            let (args, dest, ret) = (args.clone(), dest.clone(), *ret);
            out.extend(expand(body, template, &args, dest, body.blocks[index].span));
            body.blocks[index].term = Term::Goto(ret);
            changed = true;
        } else if let Term::Call { func: Callee::Static(name), args, dest, .. } = &body.blocks[index].term
            && let Some(flow) = flows.get(name.trim_start_matches('@'))
            && args.len() == flow.params.len()
            && spend(budget, flow_cost(flow, dest.is_some()))
        {
            expand_flow(body, index, flow, &mut out);
            changed = true;
        }
        body.blocks[index].stmts = out;
    }
    changed
}

fn expand_bodies(bodies: &mut [Body]) {
    let names: HashMap<&str, usize> = bodies.iter().enumerate()
        .map(|(index, body)| (body.name.as_str(), index)).collect();
    let edges: Vec<Vec<usize>> = bodies.iter().map(|body|
        static_calls(body).filter_map(|name| names.get(name).copied()).collect()).collect();
    let cyclic = crate::cycle::cyclic_nodes(&edges);
    let mut pending = vec![0; bodies.len()];
    let mut callers = vec![Vec::new(); bodies.len()];
    for (caller, callees) in edges.iter().enumerate() {
        for &callee in callees.iter().filter(|&&callee| !cyclic[callee]) {
            pending[caller] += 1;
            callers[callee].push(caller);
        }
    }
    let mut ready: Vec<_> = pending.iter().enumerate().filter_map(|(index, &count)| (count == 0).then_some(index)).collect();
    let mut templates = HashMap::default();
    let mut flows = HashMap::default();
    while let Some(index) = ready.pop() {
        let body = &mut bodies[index];
        // At most double the original MIR plus two existing small-body envelopes.
        // Only completed acyclic callees are copied, including zero-growth wrappers.
        let initial = cost(body);
        let allowance = initial + 2 * SMALL_BODY_COST;
        let mut budget = allowance;
        while sweep(body, &templates, &flows, &mut budget) {}
        debug_assert!(cost(body) <= initial + allowance - budget);
        if !cyclic[index] {
            if let Some(template) = template(body) { templates.insert(body.name.clone(), template); }
            if let Some(flow) = flow(body) { flows.insert(body.name.clone(), flow); }
        }
        for &caller in &callers[index] {
            pending[caller] -= 1;
            if pending[caller] == 0 { ready.push(caller); }
        }
    }
    debug_assert!(pending.iter().all(|&count| count == 0));
}

pub fn run(bodies: &mut [Body], analysis: &crate::infer::Analysis) {
    expand_bodies(bodies);
    for body in bodies.iter_mut() { unswitch::run(body); unswitch::masked(body); }
    for body in bodies { scalar::run(body, analysis); }
}
