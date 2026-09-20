use super::*;
use crate::ty::Ty;

fn root(groups: &[usize], mut l: usize) -> usize {
    while groups[l] != l { l = groups[l]; }
    l
}

fn copy(rv: &RValue) -> Option<LocalId> {
    match rv {
        RValue::Use(Operand::Copy(Place::Local(l))) | RValue::Load(Place::Local(l)) => Some(*l),
        _ => None,
    }
}

fn repeats(body: &Body, block: usize) -> bool {
    let mut seen = vec![false; body.blocks.len()];
    let mut work = body.blocks[block].term.successors();
    while let Some(next) = work.pop() {
        if next as usize == block { return true; }
        if !seen[next as usize] {
            seen[next as usize] = true;
            work.extend(body.blocks[next as usize].term.successors());
        }
    }
    false
}

fn places(blocks: &mut [Block], mut visit: impl FnMut(&mut Place)) -> bool {
    let mut operand = |o: &mut Operand| {
        if let Operand::Copy(p) | Operand::Move(p) = o { visit(p); }
    };
    for block in blocks {
        for stmt in &mut block.stmts {
            let rv = match &mut stmt.kind {
                StmtKind::Assign(place, rv) => {
                    let mut dest = Operand::Copy(place.clone());
                    operand(&mut dest);
                    let Operand::Copy(p) = dest else { unreachable!() };
                    *place = p;
                    rv
                }
                StmtKind::Eval(rv) => rv,
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => continue,
                _ => return false,
            };
            if let RValue::New { args, .. } = rv {
                for arg in args { operand(arg); }
            } else if !operands(rv, &mut operand) { return false; }
        }
        match &mut block.term {
            Term::Goto(_) | Term::Resume | Term::Unreachable => {}
            Term::Return(value) => { if let Some(value) = value { operand(value); } }
            Term::If { cond, .. } => operand(cond),
            Term::Switch { scrutinee, .. } => operand(scrutinee),
            Term::Call { func: Callee::Static(_) | Callee::Runtime(_) | Callee::Intrinsic(..), args, dest, .. } => {
                for arg in args { operand(arg); }
                if let Some(place) = dest {
                    let mut out = Operand::Copy(place.clone());
                    operand(&mut out);
                    let Operand::Copy(p) = out else { unreachable!() };
                    *place = p;
                }
            }
            _ => return false,
        }
    }
    true
}

pub(super) fn run(body: &mut Body, analysis: &crate::infer::Analysis) {
    if body.is_async || body.is_generator || body.coroutine.is_some() { return; }
    let count = body.locals.len();
    let mut groups: Vec<usize> = (0..count).collect();
    for block in &body.blocks {
        for stmt in &block.stmts {
            if let StmtKind::Assign(Place::Local(to), rv) = &stmt.kind
                && let Some(from) = copy(rv)
                && matches!(body.locals[*to as usize].ty, Ty::Class(_))
            {
                let from = root(&groups, from as usize);
                let to = root(&groups, *to as usize);
                groups[to] = from;
            }
        }
    }
    for l in 0..count { groups[l] = root(&groups, l); }
    let mut allocations = vec![None; count];
    let mut valid = vec![true; count];
    for (l, decl) in body.locals.iter().enumerate() {
        if decl.boxed || decl.cell || decl.borrows.is_some() || body.params.contains(&(l as LocalId)) {
            valid[groups[l]] = false;
        }
    }
    for l in uninitialised_reads(body) { valid[groups[l as usize]] = false; }
    let mut scan = body.blocks.clone();
    for (b, block) in scan.iter_mut().enumerate() {
        for stmt in &mut block.stmts {
            if let StmtKind::Assign(Place::Local(l), rv) = &stmt.kind {
                let group = groups[*l as usize];
                if let RValue::New { class, args, ctor: false, .. } = rv
                    && args.is_empty()
                    && let Some(info) = analysis.classes.get(class)
                    && info.base.is_none() && !info.polymorphic && info.presence_words == 0
                    && info.fields.iter().all(|f| !f.optional && matches!(f.ty, Ty::Num | Ty::Bool | Ty::BigInt))
                    && body.locals[*l as usize].ty == Ty::Class(class.clone())
                    && !repeats(body, b)
                {
                    if allocations[group].replace(class.clone()).is_some() { valid[group] = false; }
                    stmt.kind = StmtKind::StorageLive(*l);
                } else if copy(rv).is_some_and(|from| groups[from as usize] == group) {
                    stmt.kind = StmtKind::StorageLive(*l);
                } else { valid[group] = false; }
            }
        }
    }
    if !places(&mut scan, |place| match place {
        Place::Field { base, index, owner } => {
            let group = groups[*base as usize];
            if !allocations[group].as_ref().is_some_and(|class|
                *owner == FieldOwner::Class(class.clone()) && (*index as usize) < analysis.classes[class].fields.len())
            { valid[group] = false; }
        }
        Place::Local(l) | Place::Cell(l) => valid[groups[*l as usize]] = false,
        Place::Index { .. } => valid.fill(false),
        Place::Global(_) => {}
    }) { return; }
    let mut fields = vec![Vec::new(); count];
    for (group, class) in allocations.iter().enumerate() {
        if !valid[group] { continue; }
        let Some(class) = class else { continue };
        for field in &analysis.classes[class].fields {
            fields[group].push(body.new_local(field.ty.clone(), field.repr, None));
        }
    }
    if body.locals.len() == count { return; }
    let original = body.blocks.clone();
    let supported = places(&mut body.blocks, |place| {
        if let Place::Field { base, index, .. } = place
            && let Some(&local) = fields[groups[*base as usize]].get(*index as usize)
        { *place = Place::Local(local); }
    });
    // The allocation cannot recur, and every promoted field is written before
    // its first read. No object-default value or prior iteration can leak in.
    if !supported || uninitialised_reads(body).iter().any(|l| *l as usize >= count) {
        body.blocks = original;
        body.locals.truncate(count);
    }
}
