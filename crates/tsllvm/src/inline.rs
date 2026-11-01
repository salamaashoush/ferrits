use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::mir::*;
use crate::ty::Ty;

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
    /// The parameters the body never assigns, which a call may hand its own
    /// local for rather than a copy of it.
    fixed: Vec<bool>,
    stmts: Vec<Stmt>,
    result: Option<Operand>,
}

struct Flow {
    locals: Vec<LocalDecl>,
    params: Vec<LocalId>,
    fixed: Vec<bool>,
    blocks: Vec<Block>,
}

/// Which of `params` nothing in `blocks` assigns.
fn fixed_params(params: &[LocalId], blocks: &[Block]) -> Vec<bool> {
    let mut written: HashSet<LocalId> = HashSet::default();
    for block in blocks {
        for stmt in &block.stmts {
            if let StmtKind::Assign(Place::Local(l), _) = &stmt.kind { written.insert(*l); }
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. } = &block.term { written.insert(*l); }
    }
    params.iter().map(|p| !written.contains(p)).collect()
}

/// The temporaries of an inlined body that are only ever a copy of a parameter
/// nothing writes, folded into that parameter.
///
/// The builder evaluates an argument into a temporary before a call, so a body
/// passing its parameter on holds it twice, and once inlined the temporary is a
/// counted copy of the caller's local where the parameter is the local itself.
/// One assignment of a value nothing changes is that value wherever it is read,
/// in a loop or not.
fn fold_param_copies(locals: &[LocalDecl], params: &[LocalId], fixed: &[bool], blocks: &mut [Block]) {
    let mut defs: HashMap<LocalId, u32> = HashMap::default();
    for block in blocks.iter() {
        for stmt in &block.stmts {
            if let StmtKind::Assign(Place::Local(l), _) = &stmt.kind { *defs.entry(*l).or_default() += 1; }
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. } = &block.term { *defs.entry(*l).or_default() += 2; }
    }
    let fixed: HashSet<LocalId> = params.iter().zip(fixed).filter(|(_, f)| **f).map(|(p, _)| *p).collect();
    let mut alias: HashMap<LocalId, LocalId> = HashMap::default();
    loop {
        let mut grew = false;
        for block in blocks.iter() {
            for stmt in &block.stmts {
                let StmtKind::Assign(Place::Local(t), RValue::Use(Operand::Copy(Place::Local(from)))) = &stmt.kind else { continue };
                let root = alias.get(from).copied().unwrap_or(*from);
                if alias.contains_key(t) || params.contains(t) || defs.get(t) != Some(&1) || !fixed.contains(&root) {
                    continue;
                }
                let (decl, want) = (&locals[*t as usize], &locals[root as usize]);
                let same = decl.ty == want.ty || matches!((&decl.ty, &want.ty), (Ty::Class(_), Ty::Class(_)));
                if decl.boxed || decl.cell || !same { continue; }
                // A local that keeps another alive, or that another keeps,
                // is the name the relation is written against.
                if decl.borrows.is_some() || decl.region.is_some() || locals.iter().any(|d| d.borrows == Some(*t) || d.region == Some(*t)) {
                    continue;
                }
                alias.insert(*t, root);
                grew = true;
            }
        }
        if !grew { break; }
    }
    if alias.is_empty() { return; }
    let subst = |l: &mut LocalId| if let Some(&to) = alias.get(l) { *l = to };
    let place = |p: &mut Place| match p {
        Place::Local(l) | Place::Field { base: l, .. } => subst(l),
        _ => {}
    };
    let operand = |o: &mut Operand| if let Operand::Copy(p) = o { place(p) };
    for block in blocks.iter_mut() {
        block.stmts.retain(|stmt| !matches!(&stmt.kind,
            StmtKind::Assign(Place::Local(t), _) | StmtKind::StorageLive(t) | StmtKind::StorageDead(t) if alias.contains_key(t)));
        for stmt in &mut block.stmts {
            match &mut stmt.kind {
                StmtKind::Assign(p, rv) => { place(p); operands(rv, operand); }
                StmtKind::Eval(rv) => { operands(rv, operand); }
                _ => {}
            }
        }
        match &mut block.term {
            Term::If { cond, .. } => operand(cond),
            Term::Switch { scrutinee, .. } => operand(scrutinee),
            Term::Call { args, .. } => args.iter_mut().for_each(operand),
            Term::Return(Some(value)) | Term::Throw { value, .. } => operand(value),
            _ => {}
        }
    }
}

/// Where each parameter of an inlined body lives in the caller: the caller's
/// own local where the body never writes the parameter and the argument is a
/// plain local the inlined code cannot change, and a fresh copy otherwise.
///
/// The copy was a counted local of its own, so an argument the callee only
/// borrowed took an increment at the call and a release where the inlined body
/// last read it, which a call left out of line never paid. Reading the
/// caller's local instead, the count is the caller's and liveness carries it.
/// A cell or a global may change under a call the inlined body makes, and an
/// argument of another type may be held another way, so those keep the copy.
fn bind_params(
    body: &Body,
    locals: &[LocalDecl],
    params: &[LocalId],
    fixed: &[bool],
    args: &[Operand],
    offset: LocalId,
) -> (HashMap<LocalId, LocalId>, Vec<(LocalId, Operand)>) {
    let mut subst = HashMap::default();
    let mut copies = Vec::new();
    for ((&param, arg), &fixed) in params.iter().zip(args).zip(fixed) {
        let shared = match arg {
            Operand::Copy(Place::Local(a)) if fixed => {
                let decl = &body.locals[*a as usize];
                let want = &locals[param as usize].ty;
                let same = decl.ty == *want || matches!((&decl.ty, want), (Ty::Class(_), Ty::Class(_)));
                (!decl.boxed && !decl.cell && decl.borrows.is_none() && same).then_some(*a)
            }
            _ => None,
        };
        match shared {
            Some(a) => { subst.insert(param, a); }
            None => copies.push((param + offset, arg.clone())),
        }
    }
    (subst, copies)
}

fn eligible(body: &Body) -> bool {
    !body.is_entry && !body.is_worker && !body.is_teardown && !body.is_async && !body.is_generator
        && !body.returns_bits && body.argc.is_none() && body.env_shape.is_none() && body.coroutine.is_none()
        && body.locals.len() <= MAX_LOCALS
        && !body.locals.iter().any(|l| l.boxed || l.cell)
}

fn simple(o: &Operand) -> bool {
    matches!(o, Operand::Copy(Place::Local(_) | Place::Global(_) | Place::Field { .. }) | Operand::Const(_))
}

fn rename_local(l: &mut LocalId, offset: LocalId, subst: &HashMap<LocalId, LocalId>) {
    *l = subst.get(l).copied().unwrap_or(*l + offset);
}

fn rename_place(place: &mut Place, offset: LocalId, subst: &HashMap<LocalId, LocalId>) {
    match place {
        Place::Local(l) | Place::Field { base: l, .. } => rename_local(l, offset, subst),
        Place::Global(_) => {}
        _ => unreachable!(),
    }
}

fn rename_operand(operand: &mut Operand, offset: LocalId, subst: &HashMap<LocalId, LocalId>) {
    if let Operand::Copy(place) = operand { rename_place(place, offset, subst); }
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
    let fixed = fixed_params(&body.params, &blocks);
    fold_param_copies(&body.locals, &body.params, &fixed, &mut blocks);
    Some(Flow { locals: body.locals.clone(), params: body.params.clone(), fixed, blocks })
}

fn operands(rv: &mut RValue, mut visit: impl FnMut(&mut Operand)) -> bool {
    match rv {
        RValue::Use(o) | RValue::Unary(_, o) | RValue::Cast { val: o, .. } => visit(o),
        // A view of the same value under another type, which a conversion
        // helper is nothing but: inlined, the caller reads what it was handed.
        RValue::SumGet { value: o, .. }
        | RValue::SumTag(o)
        | RValue::Recast { value: o, .. }
        | RValue::ViewOf { value: o, .. }
        | RValue::IfaceIdentity(o)
        | RValue::Unbox(o, _) => visit(o),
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
        // A record built a field at a time, which the caller may take apart
        // once it is the caller's.
        RValue::Object { fields, spread, .. } if spread.is_empty() => {
            for field in fields { visit(field); }
        }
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
    let fixed = fixed_params(&body.params, std::slice::from_ref(first));
    let mut block = first.clone();
    block.stmts = stmts;
    block.term = Term::Return(result.clone());
    fold_param_copies(&body.locals, &body.params, &fixed, std::slice::from_mut(&mut block));
    let Term::Return(result) = block.term else { unreachable!() };
    Some(Template { locals: body.locals.clone(), params: body.params.clone(), fixed, stmts: block.stmts, result })
}

fn expand_flow(body: &mut Body, index: usize, flow: &Flow, out: &mut Vec<Stmt>) {
    let Term::Call { args, dest, ret, unwind, .. } = body.blocks[index].term.clone() else { unreachable!() };
    let span = body.blocks[index].span;
    let offset = body.locals.len() as LocalId;
    let entry = body.blocks.len() as BlockId;
    let (subst, copies) = bind_params(body, &flow.locals, &flow.params, &flow.fixed, &args, offset);
    body.locals.extend(flow.locals.iter().cloned());
    for decl in &mut body.locals[offset as usize..] {
        for r in [&mut decl.region, &mut decl.borrows].into_iter().flatten() {
            rename_local(r, offset, &subst);
        }
    }
    let rename = |o: &mut Operand| rename_operand(o, offset, &subst);
    for (local, arg) in copies {
        out.push(Stmt::new(StmtKind::Assign(Place::Local(local), RValue::Use(arg)), span));
    }
    for mut block in flow.blocks.clone() {
        for stmt in &mut block.stmts {
            match &mut stmt.kind {
                StmtKind::Assign(place, rv) => { rename_place(place, offset, &subst); operands(rv, rename); }
                StmtKind::Eval(rv) => { operands(rv, rename); }
                StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => rename_local(l, offset, &subst),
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
                if let Some(Place::Local(l)) = dest { rename_local(l, offset, &subst); }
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
    let (subst, copies) = bind_params(body, &template.locals, &template.params, &template.fixed, args, offset);
    body.locals.extend(template.locals.iter().cloned());
    for decl in &mut body.locals[offset as usize..] {
        for r in [&mut decl.region, &mut decl.borrows].into_iter().flatten() {
            rename_local(r, offset, &subst);
        }
    }
    let rename = |o: &mut Operand| rename_operand(o, offset, &subst);
    let mut out = Vec::new();
    for (local, arg) in copies {
        out.push(Stmt::new(StmtKind::Assign(Place::Local(local), RValue::Use(arg)), span));
    }
    for mut stmt in template.stmts.clone() {
        match &mut stmt.kind {
            StmtKind::Assign(place, rv) => { rename_place(place, offset, &subst); operands(rv, rename); }
            StmtKind::Eval(rv) => { operands(rv, rename); }
            StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => rename_local(l, offset, &subst),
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
    let cyclic = crate::own::cycles::cyclic_nodes(&edges);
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
    for body in bodies { crate::own::scalar::run(body, analysis); }
}
