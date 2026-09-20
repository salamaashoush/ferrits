use super::*;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

#[cfg(test)]
mod tests;

fn initializer(bodies: &[Body]) -> Option<usize> {
    if bodies.iter().any(|body| body.is_worker) { return None; }
    let entry = bodies.iter().position(|body| body.is_entry)?;
    let body = &bodies[entry];
    for stmt in &body.blocks.first()?.stmts {
        if let StmtKind::Assign(_, RValue::Call { func: Callee::Runtime("ts_spawn"), args }) = &stmt.kind
            && let Some(Operand::Const(Const::FnRef(name))) = args.first()
            && name == "main.body"
        {
            return bodies.iter().position(|body| body.name == *name && body.is_async && body.coroutine.is_some());
        }
    }
    Some(entry)
}

fn writes(bodies: &[Body]) -> HashMap<String, usize> {
    let mut writes = HashMap::default();
    for body in bodies {
        for block in &body.blocks {
            let mut note = |place: &Place| {
                if let Place::Global(name) = place { *writes.entry(name.clone()).or_default() += 1; }
            };
            for stmt in &block.stmts {
                if let StmtKind::Assign(place, _) = &stmt.kind { note(place); }
            }
            if let Term::Call { dest: Some(place), .. } | Term::Await { dest: Some(place), .. } = &block.term {
                note(place);
            }
        }
    }
    writes
}

fn outer_unwind(body: &Body, unwind: Option<BlockId>) -> bool {
    let Some(mut at) = unwind else { return true };
    let mut seen = HashSet::default();
    while seen.insert(at) {
        let block = &body.blocks[at as usize];
        if block.catches || !block.stmts.is_empty() { return false; }
        match block.term {
            Term::Resume => return true,
            Term::Goto(next) => at = next,
            _ => return false,
        }
    }
    false
}

fn plain_local(body: &Body, local: LocalId) -> bool {
    !body.locals[local as usize].boxed && !body.locals[local as usize].cell
}

fn place_reads(body: &Body, place: &Place, reads: &mut HashSet<String>, load: bool) -> bool {
    match place {
        Place::Local(local) | Place::Field { base: local, .. } => plain_local(body, *local),
        Place::Index { base, index } => plain_local(body, *base) && operand_reads(body, index, reads),
        Place::Global(name) => {
            if load { reads.insert(name.clone()); }
            true
        }
        Place::Cell(_) => false,
    }
}

fn operand_reads(body: &Body, operand: &Operand, reads: &mut HashSet<String>) -> bool {
    operand.place().is_none_or(|place| place_reads(body, place, reads, true))
}

enum Summary {
    Unseen,
    Visiting,
    Safe(HashSet<String>),
    Unsafe,
}

struct Effects<'a> {
    bodies: &'a [Body],
    names: HashMap<&'a str, usize>,
    summaries: Vec<Summary>,
}

impl<'a> Effects<'a> {
    fn new(bodies: &'a [Body]) -> Self {
        Self {
            bodies,
            names: bodies.iter().enumerate().map(|(index, body)| (body.name.trim_start_matches('@'), index)).collect(),
            summaries: bodies.iter().map(|_| Summary::Unseen).collect(),
        }
    }

    fn call(&mut self, func: &Callee, reads: &mut HashSet<String>) -> bool {
        match func {
            Callee::Static(name) => {
                let Some(&index) = self.names.get(name.trim_start_matches('@')) else { return false };
                if matches!(self.summaries[index], Summary::Unseen) {
                    self.summaries[index] = Summary::Visiting;
                    let mut called_reads = HashSet::default();
                    self.summaries[index] = if self.body(index, &mut called_reads) {
                        Summary::Safe(called_reads)
                    } else { Summary::Unsafe };
                }
                if let Summary::Safe(called_reads) = &self.summaries[index] {
                    reads.extend(called_reads.iter().cloned());
                    true
                } else { false }
            }
            Callee::Intrinsic(..) => true,
            // These allocations initialize storage without invoking element operations
            // or user code. NOUNWIND alone says nothing about callbacks or reentry.
            Callee::Runtime("ts_array_new" | "ts_bytes_new") => true,
            Callee::Runtime(name) => crate::rt::find(name).is_some_and(|r| r.flags.has(crate::rt::Flag::PURE)),
            _ => false,
        }
    }

    fn rvalue(&mut self, body: &Body, rv: &RValue, reads: &mut HashSet<String>, evaluated: bool) -> bool {
        match rv {
            RValue::Use(o) | RValue::Unary(_, o) | RValue::Cast { val: o, .. } | RValue::Len(o) => operand_reads(body, o, reads),
            RValue::Binary(_, a, b) => operand_reads(body, a, reads) && operand_reads(body, b, reads),
            RValue::Integer { args, .. } | RValue::Array { items: args, .. } => args.iter().all(|o| operand_reads(body, o, reads)),
            RValue::Load(place) => place_reads(body, place, reads, true),
            RValue::Call { func, args } => args.iter().all(|o| operand_reads(body, o, reads)) && (evaluated || self.call(func, reads)),
            _ => false,
        }
    }

    fn body(&mut self, index: usize, reads: &mut HashSet<String>) -> bool {
        let bodies = self.bodies;
        let body = &bodies[index];
        if body.is_entry || body.is_worker || body.is_teardown || body.is_async || body.is_generator
            || body.coroutine.is_some() || body.env_shape.is_some()
        { return false; }
        for block in &body.blocks {
            if block.catches { return false; }
            for stmt in &block.stmts {
                let safe = match &stmt.kind {
                    StmtKind::Assign(place, rv) => place_reads(body, place, reads, false) && self.rvalue(body, rv, reads, false),
                    StmtKind::Eval(rv) => self.rvalue(body, rv, reads, false),
                    StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => true,
                    _ => false,
                };
                if !safe { return false; }
            }
            let safe = match &block.term {
                Term::Goto(_) | Term::Unreachable => true,
                Term::Resume => block.stmts.is_empty(),
                Term::If { cond, .. } => operand_reads(body, cond, reads),
                Term::Switch { scrutinee, .. } => operand_reads(body, scrutinee, reads),
                Term::Return(value) => value.as_ref().is_none_or(|o| operand_reads(body, o, reads)),
                Term::Call { func, args, dest, unwind, .. } => outer_unwind(body, *unwind)
                    && dest.as_ref().is_none_or(|p| place_reads(body, p, reads, false))
                    && args.iter().all(|o| operand_reads(body, o, reads)) && self.call(func, reads),
                Term::Throw { value, unwind } => outer_unwind(body, *unwind) && operand_reads(body, value, reads),
                _ => false,
            };
            if !safe { return false; }
        }
        true
    }
}

fn prefix(body: &Body, writes: &HashMap<String, usize>, strings: &[String], effects: &mut Effects<'_>) -> HashMap<String, Value> {
    let mut globals = HashMap::default();
    let mut reads = HashSet::default();
    let mut facts = vec![Fact::Unknown; body.locals.len()];
    let cycles = crate::rc::blocks_on_a_cycle(body);
    let mut seen = vec![false; body.blocks.len()];
    let mut at = 0;
    while !seen[at] {
        if cycles.contains(&(at as BlockId)) { break; }
        seen[at] = true;
        let block = &body.blocks[at];
        if block.catches { break; }
        for stmt in &block.stmts {
            match &stmt.kind {
                StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                StmtKind::Assign(place, rv) => {
                    let value = evaluate(rv, &facts, strings).ok();
                    if !place_reads(body, place, &mut reads, false)
                        || !effects.rvalue(body, rv, &mut reads, value.is_some())
                    { return globals; }
                    match place {
                        Place::Local(l) => {
                            facts[*l as usize] = value.map_or(Fact::Unknown, Fact::Known);
                        }
                        Place::Global(name) => {
                            if let Some(value) = value
                                && writes.get(name) == Some(&1) && !reads.contains(name)
                            { globals.insert(name.clone(), value); }
                        }
                        _ => {}
                    }
                }
                StmtKind::Eval(rv) if effects.rvalue(body, rv, &mut reads, evaluate(rv, &facts, strings).is_ok()) => {}
                _ => return globals,
            }
        }
        match &block.term {
            Term::Goto(next) => at = *next as usize,
            Term::Call { func, args, dest, ret, unwind } if outer_unwind(body, *unwind)
                && args.iter().all(|o| operand_reads(body, o, &mut reads)) && effects.call(func, &mut reads) =>
            {
                if let Some(place) = dest {
                    if !place_reads(body, place, &mut reads, false) { break; }
                    if let Place::Local(local) = place { facts[*local as usize] = Fact::Unknown; }
                }
                at = *ret as usize;
            }
            _ => break,
        }
    }
    globals
}

pub fn run(bodies: &mut [Body], strings: &mut Vec<String>, ptr_bytes: u64) {
    let Some(initializer) = initializer(bodies) else { return };
    // Analyzed synchronous calls may run, but none can observe a candidate
    // before its sole store. Opaque calls and suspension remain prefix barriers.
    let globals = prefix(&bodies[initializer], &writes(bodies), strings, &mut Effects::new(bodies));
    if globals.is_empty() { return; }
    for (index, body) in bodies.iter_mut().enumerate() {
        if index != initializer && body.is_entry { continue; }
        let mut changed = false;
        for block in &mut body.blocks {
            for stmt in &mut block.stmts {
                let StmtKind::Assign(_, rv) = &mut stmt.kind else { continue };
                let name = match rv {
                    RValue::Load(Place::Global(name)) | RValue::Use(Operand::Copy(Place::Global(name))) => name,
                    _ => continue,
                };
                if let Some(value) = globals.get(name) {
                    *rv = emit(value.clone(), strings, ptr_bytes);
                    changed = true;
                }
            }
        }
        if changed { super::run(body, strings, ptr_bytes); }
    }
}
