use super::*;
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

#[cfg(test)]
mod tests;

/// The bodies that run a thread's module top levels: `main`, or the coroutine
/// it spawns, and each worker's own. A binding a worker evaluates is stored by
/// that worker's body on its own thread, so each of these is where a store can
/// come first.
fn initializers(bodies: &[Body]) -> Vec<usize> {
    let mut out: Vec<usize> = bodies
        .iter()
        .enumerate()
        .filter(|(_, body)| body.is_worker && !body.is_teardown)
        .map(|(index, _)| index)
        .collect();
    let Some(entry) = bodies.iter().position(|body| body.is_entry) else { return out };
    let body = &bodies[entry];
    for stmt in body.blocks.first().map_or(&[][..], |block| &block.stmts[..]) {
        if let StmtKind::Assign(_, RValue::Call { func: Callee::Runtime("ts_spawn"), args }) = &stmt.kind
            && let Some(Operand::Const(Const::FnRef(name))) = args.first()
            && name == "main.body"
        {
            if let Some(spawned) =
                bodies.iter().position(|body| body.name == *name && body.is_async && body.coroutine.is_some())
            {
                out.push(spawned);
            }
            return out;
        }
    }
    out.push(entry);
    out
}

fn writes_in(bodies: &[Body], which: &[usize]) -> HashMap<String, usize> {
    let mut writes = HashMap::default();
    for body in which.iter().map(|&i| &bodies[i]) {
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
            Callee::Native(sig) => sig.flags.has(crate::ty::NativeFlags::PURE),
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

fn init_file_callee<'a>(func: &'a Callee, args: &[Operand]) -> Option<&'a str> {
    if !args.is_empty() { return None; }
    let Callee::Static(name) = func else { return None };
    let sym = name.trim_start_matches('@');
    sym.starts_with("ts.init.file.").then_some(sym)
}

fn collect_thread_inits(bodies: &[Body], root: usize, names: &HashMap<&str, usize>) -> Vec<usize> {
    let mut out = vec![root];
    let mut seen = HashSet::default();
    seen.insert(root);
    let mut stack = vec![root];
    while let Some(idx) = stack.pop() {
        for block in &bodies[idx].blocks {
            for stmt in &block.stmts {
                if let StmtKind::Eval(RValue::Call { func, args }) = &stmt.kind
                    && let Some(sym) = init_file_callee(func, args)
                    && let Some(&callee) = names.get(sym)
                    && seen.insert(callee)
                {
                    out.push(callee);
                    stack.push(callee);
                }
            }
            if let Term::Call { func, args, dest: None, .. } = &block.term
                && let Some(sym) = init_file_callee(func, args)
                && let Some(&callee) = names.get(sym)
                && seen.insert(callee)
            {
                out.push(callee);
                stack.push(callee);
            }
        }
    }
    out
}

struct PrefixWalk<'a, 'b> {
    bodies: &'a [Body],
    writes: &'b HashMap<String, usize>,
    strings: &'b [String],
    effects: &'b mut Effects<'a>,
    globals: HashMap<String, (usize, Value)>,
    reads: HashSet<String>,
    visiting_inits: HashSet<usize>,
}

impl<'a> PrefixWalk<'a, '_> {
    fn walk(&mut self, body_idx: usize) -> bool {
        let body = &self.bodies[body_idx];
        let mut facts = vec![Fact::Unknown; body.locals.len()];
        let cycles = crate::mir::blocks_on_a_cycle(body);
        let mut seen = vec![false; body.blocks.len()];
        let mut at = 0;
        while !seen[at] {
            if cycles.contains(&(at as BlockId)) { return false; }
            seen[at] = true;
            let block = &body.blocks[at];
            if block.catches { return false; }
            for stmt in &block.stmts {
                match &stmt.kind {
                    StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                    StmtKind::Assign(place, rv) => {
                        let value = evaluate(rv, &facts, self.strings).ok();
                        if !place_reads(body, place, &mut self.reads, false)
                            || !self.effects.rvalue(body, rv, &mut self.reads, value.is_some())
                        { return false; }
                        match place {
                            Place::Local(l) => {
                                facts[*l as usize] = value.map_or(Fact::Unknown, Fact::Known);
                            }
                            Place::Global(name) => {
                                if let Some(value) = value
                                    && self.writes.get(name) == Some(&1) && !self.reads.contains(name)
                                { self.globals.insert(name.clone(), (body_idx, value)); }
                            }
                            _ => {}
                        }
                    }
                    StmtKind::Eval(RValue::Call { func, args })
                        if let Some(sym) = init_file_callee(func, args)
                            && let Some(&callee) = self.effects.names.get(sym) =>
                    {
                        if !self.visiting_inits.insert(callee) { return false; }
                        let ok = self.walk(callee);
                        self.visiting_inits.remove(&callee);
                        if !ok { return false; }
                    }
                    StmtKind::Eval(rv) if self.effects.rvalue(body, rv, &mut self.reads, evaluate(rv, &facts, self.strings).is_ok()) => {}
                    _ => return false,
                }
            }
            match &block.term {
                Term::Goto(next) => at = *next as usize,
                Term::Return(None) => return true,
                Term::Call { func, args, dest: None, ret, unwind }
                    if outer_unwind(body, *unwind)
                        && let Some(sym) = init_file_callee(func, args)
                        && let Some(&callee) = self.effects.names.get(sym) =>
                {
                    if !self.visiting_inits.insert(callee) { return false; }
                    let ok = self.walk(callee);
                    self.visiting_inits.remove(&callee);
                    if !ok { return false; }
                    at = *ret as usize;
                }
                Term::Call { func, args, dest, ret, unwind } if outer_unwind(body, *unwind)
                    && args.iter().all(|o| operand_reads(body, o, &mut self.reads)) && self.effects.call(func, &mut self.reads) =>
                {
                    if let Some(place) = dest {
                        if !place_reads(body, place, &mut self.reads, false) { return false; }
                        if let Place::Local(local) = place { facts[*local as usize] = Fact::Unknown; }
                    }
                    at = *ret as usize;
                }
                _ => return false,
            }
        }
        false
    }
}

pub fn run(bodies: &mut [Body], strings: &mut Vec<String>, ptr_bytes: u64) {
    let initializers = initializers(bodies);
    if initializers.is_empty() { return; }
    // A worker's teardown clears its thread's bindings after the last thing
    // on that thread has run, so it is no write anything can observe.
    let live: Vec<usize> = (0..bodies.len()).filter(|&i| !bodies[i].is_teardown).collect();
    let all = writes_in(bodies, &live);
    // Analyzed synchronous calls may run, but none can observe a candidate
    // before its sole store. Opaque calls and suspension remain prefix barriers.
    let mut found: HashMap<String, (Value, usize)> = HashMap::default();
    let mut seen_stores: HashSet<(usize, String)> = HashSet::default();
    let mut differ: HashSet<String> = HashSet::default();
    let mut effects = Effects::new(bodies);
    for &at in &initializers {
        let thread_bodies = collect_thread_inits(bodies, at, &effects.names);
        let own = writes_in(bodies, &thread_bodies);
        let mut walk = PrefixWalk {
            bodies,
            writes: &own,
            strings,
            effects: &mut effects,
            globals: HashMap::default(),
            reads: HashSet::default(),
            visiting_inits: HashSet::default(),
        };
        walk.visiting_inits.insert(at);
        let _ = walk.walk(at);
        for (name, (storing_body, value)) in walk.globals {
            if !seen_stores.insert((storing_body, name.clone())) {
                continue;
            }
            match found.get_mut(&name) {
                Some((seen, count)) if *seen == value => *count += 1,
                Some(_) => { differ.insert(name); }
                None => { found.insert(name, (value, 1)); }
            }
        }
    }
    // Every store of the binding anywhere is one of these, so whichever thread
    // reads it has had it stored first.
    let globals: HashMap<String, Value> = found
        .into_iter()
        .filter(|(name, (_, count))| !differ.contains(name) && all.get(name) == Some(count))
        .map(|(name, (value, _))| (name, value))
        .collect();
    if globals.is_empty() { return; }
    for (index, body) in bodies.iter_mut().enumerate() {
        if body.is_entry && !initializers.contains(&index) { continue; }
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
