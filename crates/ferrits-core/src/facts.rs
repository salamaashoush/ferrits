//! Whole-program facts about module bindings and fields.
//!
//! Tracks whether a binding or field is ever assigned again, and whether an
//! array it holds still holds every element it was given. Counting borrows
//! from what never changes, and the emitter folds a length and drops a null
//! test from it.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::mir::*;
use crate::own::effects::{Effect, Effects};
use crate::ty::{NativeType, Repr, Ty};

/// The whole-program answers, computed once and read by every body.
#[derive(Default)]
pub struct Facts {
    stable: HashSet<String>,
    frozen: HashMap<String, Frozen>,
    mutable_fields: HashSet<(String, u32)>,
}

impl Facts {
    pub fn new(bodies: &[Body], mutable_fields: HashSet<(String, u32)>) -> Facts {
        let stable = stable_globals(bodies);
        Facts { frozen: frozen_globals(bodies, &stable), stable, mutable_fields }
    }

    /// Whether a module binding holds what it was given for the whole run.
    pub fn stable_global(&self, name: &str) -> bool {
        self.stable.contains(name)
    }

    /// Whether the array a binding holds still holds every element it was
    /// given for the whole run.
    pub fn frozen_global(&self, name: &str) -> bool {
        self.frozen.contains_key(name)
    }

    fn frozen_facts(&self, name: &str) -> Frozen {
        self.frozen.get(name).copied().unwrap_or_default()
    }

    /// Whether a class field holds what its constructor gave it for the
    /// object's whole life.
    pub fn frozen_field(&self, class: &str, index: u32) -> bool {
        !self.mutable_fields.contains(&(class.to_string(), index))
    }
}

/// The module-level bindings a body may borrow from rather than count.
///
/// The value in one has to be there for as long as any local that read it is
/// alive, and what makes that true is nothing ever assigning the binding
/// again. Three conditions, and each is a way it stops being true:
///
/// - one assignment in the whole program, because a second is what could let
///   the value go while a borrow of it is live;
/// - that assignment in the module initialiser, which is where a `const` at
///   module level is written and which runs before anything else;
/// - and its block not on a cycle, because one assignment written is not one
///   assignment *run*: `for (…) g = new T()` is a single statement that
///   replaces the value every turn, and a borrow taken before it would name a
///   value the replacement released.
///
/// A binding nothing assigns at all is stable too. It holds null for the whole
/// run, and counting null is a call that does nothing.
/// The class fields written anywhere but their own constructor, and under
/// every class that shares the slot.
///
/// A constructor's writes to its own `this` are construction and count for
/// nothing; a write in any other body, or to another object inside a
/// constructor, is a field that can change under a reader. A subclass lays
/// its base's fields out first, so index `i` of the base is index `i` of
/// every class under it: a write under either name is a write to both, and
/// the answer is filed under the whole hierarchy so a read through the base
/// type sees a store through the subclass.
pub fn mutable_fields(a: &crate::infer::Analysis, bodies: &[Body]) -> HashSet<(String, u32)> {
    let mut raw: HashSet<(String, u32)> = HashSet::default();
    for body in bodies {
        let this = if body.name.ends_with(".ctor") { body.params.first().copied() } else { None };
        let mut wrote = |place: &Place| {
            let Place::Field { base, index, owner: FieldOwner::Class(c) } = place else { return };
            if this == Some(*base) {
                return;
            }
            raw.insert((c.clone(), *index));
        };
        for blk in &body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(place, _) = &st.kind {
                    wrote(place);
                }
            }
            if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term {
                wrote(p);
            }
        }
    }
    let mut out: HashSet<(String, u32)> = HashSet::default();
    for (c, index) in raw {
        for name in a.classes.keys() {
            if crate::infer::Infer::derives_from(a, name, &c) || crate::infer::Infer::derives_from(a, &c, name) {
                out.insert((name.clone(), index));
            }
        }
    }
    out
}

/// Identifies split per-file / lazy module initialiser bodies (`is_module_init`
/// or `ts.init.file.*`) that provably execute at most once per thread:
/// - synchronous, parameterless, non-teardown, non-closure, non-method bodies;
/// - never taken as a function value (nor via a `.thunk`);
/// - called at least once, and every call is a direct `Callee::Static` call
///   from a non-async `main` / worker root initialiser, outside any CFG cycle,
///   at most once per root initialiser.
fn single_run_module_inits(bodies: &[Body]) -> Vec<bool> {
    let mut safe: Vec<bool> = bodies
        .iter()
        .map(|b| {
            !b.is_teardown
                && !b.is_async
                && !b.is_generator
                && b.coroutine.is_none()
                && b.params.is_empty()
                && b.env_shape.is_none()
                && b.self_class.is_none()
                && (b.is_module_init || b.name.starts_with("ts.init.file."))
        })
        .collect();
    if !safe.iter().any(|&s| s) {
        return safe;
    }

    let name_to_idx: HashMap<&str, usize> = bodies
        .iter()
        .enumerate()
        .map(|(i, b)| (b.name.trim_start_matches('@'), i))
        .collect();

    let taken = taken_as_values(bodies);
    for (i, b) in bodies.iter().enumerate() {
        if !safe[i] {
            continue;
        }
        let bare = b.name.trim_start_matches('@');
        if taken.contains(bare) || taken.contains(&format!("{bare}.thunk")) {
            safe[i] = false;
        }
    }

    let mut called_by_root = vec![false; bodies.len()];
    for body in bodies {
        if body.is_teardown {
            continue;
        }
        let caller_is_root = (body.is_entry || body.name == "main" || body.is_worker)
            && !body.is_async
            && !body.is_generator
            && body.coroutine.is_none();
        let mut cycles: Option<HashSet<BlockId>> = None;
        let mut called_here: HashSet<usize> = HashSet::default();
        for (bidx, blk) in body.blocks.iter().enumerate() {
            let mut note_callee = |func: &Callee| match func {
                Callee::Static(name) => {
                    let Some(&ci) = name_to_idx.get(name.trim_start_matches('@')) else {
                        return;
                    };
                    if !safe[ci] {
                        return;
                    }
                    if !caller_is_root {
                        safe[ci] = false;
                        return;
                    }
                    let in_cycle = cycles
                        .get_or_insert_with(|| blocks_on_a_cycle(body))
                        .contains(&(bidx as BlockId));
                    if in_cycle || !called_here.insert(ci) {
                        safe[ci] = false;
                    } else {
                        called_by_root[ci] = true;
                    }
                }
                Callee::Lambda { func: name, .. } => {
                    if let Some(&ci) = name_to_idx.get(name.trim_start_matches('@')) {
                        safe[ci] = false;
                    }
                }
                _ => {}
            };
            for st in &blk.stmts {
                if let StmtKind::Assign(_, RValue::Call { func, .. })
                | StmtKind::Eval(RValue::Call { func, .. }) = &st.kind
                {
                    note_callee(func);
                }
            }
            if let Term::Call { func, .. } = &blk.term {
                note_callee(func);
            }
        }
    }

    for (s, &called) in safe.iter_mut().zip(&called_by_root) {
        *s &= called;
    }
    safe
}

fn stable_globals(bodies: &[Body]) -> HashSet<String> {
    let module_inits = single_run_module_inits(bodies);
    let mut writes: HashMap<String, u32> = HashMap::default();
    let mut at_init: HashSet<String> = HashSet::default();
    for (bi, body) in bodies.iter().enumerate() {
        // A worker's module top level is an initialiser exactly as `main` is:
        // it runs once, before anything else on that thread, and the bindings
        // it writes are that thread's own. Reading `main` alone meant a global
        // a worker's own file bound was never stable, so every read of it took
        // a reference: `benchmarks/threads/map.ts` paid an `ts_array_dup` and
        // an `ts_array_drop` per element of eight million.
        // The teardown writes a null over every binding its worker's files
        // made, and it runs once the thread's loop has drained: every frame
        // that could be borrowing one is gone by then, so its stores say
        // nothing about whether a binding is stable while the program runs.
        if body.is_teardown {
            continue;
        }
        let init = body.name == "main" || body.is_entry || body.is_worker || module_inits[bi];
        let cycles = if init { blocks_on_a_cycle(body) } else { HashSet::default() };
        for (b, blk) in body.blocks.iter().enumerate() {
            let mut wrote = |place: &Place| {
                let Place::Global(g) = place else { return };
                *writes.entry(g.clone()).or_default() += 1;
                if init && !cycles.contains(&(b as BlockId)) {
                    at_init.insert(g.clone());
                }
            };
            for st in &blk.stmts {
                if let StmtKind::Assign(place, _) = &st.kind {
                    wrote(place);
                }
            }
            // A call may answer straight into one, which is a write like any
            // other and is not a statement.
            if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } =
                &blk.term
            {
                wrote(p);
            }
        }
    }
    // Everything a body could name, less the ones a write disqualifies. The
    // set is the complement so that a binding nothing writes at all is in it:
    // one of those holds null for the whole run, which is as stable as a value
    // gets.
    let mut out: HashSet<String> = HashSet::default();
    for body in bodies {
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(_, RValue::Load(Place::Global(g))) = &st.kind else {
                    continue;
                };
                if writes.get(g).copied().unwrap_or(0) <= 1
                    && (!writes.contains_key(g) || at_init.contains(g))
                {
                    out.insert(g.clone());
                }
            }
        }
    }
    out
}

/// The module-level bindings whose *contents* cannot change once the program is
/// running.
///
/// `stable_globals` answers for the binding: nothing assigns it again, so it
/// names the same array for the whole run. This is the question one level in,
/// and it is what makes an element read out of that array alive for the whole
/// run too. Two things take an element away: a store through an index, and a
/// helper that pops, shifts, splices or truncates. So the test is that nothing
/// in the program does either.
///
/// In the *program*, and not in the body holding the read, which is the whole
/// difference between this and `confined`. A binding is reachable from
/// anywhere, and `const r = RECTS; r.pop()` mutates it through a name the
/// binding never had. So every local that may name what a binding holds has to
/// be mentioned in one of the four shapes `leaves_contents_alone` allows, and
/// anything else takes the binding out: a call of any kind, the array stored
/// where something else can reach it, or a store through an index.
///
/// Getting this wrong frees a value the array still points at rather than
/// leaking one, which is what `--rc-check` poisons a block to catch and what
/// `just rc` runs every program under.
fn frozen_globals(bodies: &[Body], stable: &HashSet<String>) -> HashMap<String, Frozen> {
    // What the one write that made the array said about it. Nothing that could
    // change either survives the walk below, so both hold for the whole run.
    let mut made: HashMap<String, Option<Frozen>> = HashMap::default();
    for body in bodies {
        for blk in &body.blocks {
            for st in &blk.stmts {
                let StmtKind::Assign(Place::Global(g), rv) = &st.kind else { continue };
                let f = match rv {
                    RValue::Array { items, elem, .. } => Some(Frozen {
                        len: Some(items.len() as u64),
                        // Every slot holds a value of the element type, and one
                        // that cannot be absent cannot be the null pointer.
                        nonnull: elem.is_ptr()
                            && !elem.is_opt()
                            && !matches!(elem, Ty::Null | Ty::Undef | Ty::Void),
                    }),
                    _ => None,
                };
                // A second write says nothing rather than two things: the two
                // may disagree, and `stable_globals` has refused the binding
                // anyway.
                match made.entry(g.clone()) {
                    std::collections::hash_map::Entry::Occupied(mut e) => {
                        e.insert(None);
                    }
                    std::collections::hash_map::Entry::Vacant(e) => {
                        e.insert(f);
                    }
                }
            }
        }
    }

    let mut out: HashMap<String, Frozen> = stable
        .iter()
        .map(|g| (g.clone(), made.get(g).copied().flatten().unwrap_or_default()))
        .collect();
    for body in bodies {
        // Every local that may name what a binding holds, and which bindings
        // those are. A copy either way names the same value, because the
        // builder brings a global into a body through a temporary and a move.
        let mut names: HashMap<LocalId, HashSet<String>> = HashMap::default();
        for blk in &body.blocks {
            for st in &blk.stmts {
                if let StmtKind::Assign(Place::Local(l), RValue::Load(Place::Global(g))) = &st.kind
                {
                    names.entry(*l).or_default().insert(g.clone());
                }
            }
        }
        if names.is_empty() {
            continue;
        }
        let mut grew = true;
        while grew {
            grew = false;
            for blk in &body.blocks {
                for st in &blk.stmts {
                    let StmtKind::Assign(Place::Local(d), RValue::Use(o)) = &st.kind else {
                        continue;
                    };
                    let Some(src) = o.local() else { continue };
                    for (x, y) in [(*d, src), (src, *d)] {
                        let from: Vec<String> =
                            names.get(&x).into_iter().flatten().cloned().collect();
                        if from.is_empty() {
                            continue;
                        }
                        let to = names.entry(y).or_default();
                        for g in from {
                            grew |= to.insert(g);
                        }
                    }
                }
            }
        }

        let named = |l: LocalId| names.contains_key(&l);
        let spoil = |l: LocalId, out: &mut HashMap<String, Frozen>| {
            for g in names.get(&l).into_iter().flatten() {
                out.remove(g);
            }
        };
        for blk in &body.blocks {
            for st in &blk.stmts {
                let (reads, write) = statement_effects(&st.kind);
                let mentions: Vec<LocalId> =
                    reads.iter().chain(write.iter()).copied().filter(|l| named(*l)).collect();
                if mentions.is_empty() || leaves_contents_alone(&st.kind, &named) {
                    continue;
                }
                for l in mentions {
                    spoil(l, &mut out);
                }
            }
            // A terminator that reads one is a call handed the array, a return
            // of it or a throw of it, and each is a way out of this analysis. A
            // call answering into a place rather than a local is a store like
            // any other, which nothing writes today and which this must not
            // start letting through the day something does.
            let mut ends = terminator_reads(&blk.term);
            if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } =
                &blk.term
            {
                match p {
                    Place::Local(_) | Place::Global(_) => {}
                    Place::Field { base, .. } | Place::Cell(base) => ends.push(*base),
                    Place::Index { base, index } => {
                        ends.push(*base);
                        ends.extend(index.local());
                    }
                }
            }
            for l in ends {
                spoil(l, &mut out);
            }
        }
    }
    out
}

/// The mentions of a module-level container that leave its elements where they
/// are: the load that names it, a copy under another name, an element read, its
/// length, and the counting either side.
///
/// Everything else answers no, and a call of any kind is the one worth stating.
/// `confined` lets a runtime helper through, because the convention is that one
/// borrows what it is handed and the region walk around it sees the calls that
/// could reach the container anyway. Neither holds here: `pop` is a helper, and
/// there is no region, the borrow this licenses lasting to the end of the run.
fn leaves_contents_alone(k: &StmtKind, named: &impl Fn(LocalId) -> bool) -> bool {
    match k {
        StmtKind::Assign(Place::Local(_), rv) => match rv {
            RValue::Load(Place::Global(_)) => true,
            // A copy names the same array, and the closure above has already
            // followed it. Anything read through a place instead of out of a
            // local is not one, and `Operand::local` answers `None` for it, so
            // the test is what the operand *is* rather than what it is not.
            RValue::Use(Operand::Const(_)) => true,
            RValue::Use(o) => o.local().is_some_and(named),
            RValue::Load(Place::Index { base, index }) => {
                named(*base) && !index.local().is_some_and(named)
            }
            RValue::Len(o) => o.local().is_some_and(named),
            _ => false,
        },
        StmtKind::Dup(_) | StmtKind::Drop(_) => true,
        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => true,
        _ => false,
    }
}

/// One definition of a local, as the little the two frozen passes ask about it.
#[derive(Clone, Copy, PartialEq)]
enum Def<'a> {
    Global(&'a str),
    Element(LocalId),
    Copy(LocalId),
    Undef,
    Other,
}

/// Every definition of every local, as one of those five.
fn frozen_defs(body: &Body) -> Vec<Vec<Def<'_>>> {
    let mut defs: Vec<Vec<Def>> = vec![Vec::new(); body.locals.len()];
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), rv) = &st.kind else { continue };
            defs[*l as usize].push(match rv {
                RValue::Load(Place::Global(g)) => Def::Global(g.as_str()),
                RValue::Load(Place::Index { base, .. }) => Def::Element(*base),
                RValue::Use(Operand::Const(Const::Undef)) => Def::Undef,
                RValue::Use(o) => match o.place() {
                    Some(Place::Local(m)) => Def::Copy(*m),
                    _ => Def::Other,
                },
                _ => Def::Other,
            });
        }
        if let Term::Call { dest: Some(Place::Local(l)), .. }
        | Term::Await { dest: Some(Place::Local(l)), .. } = &blk.term
        {
            defs[*l as usize].push(Def::Other);
        }
    }
    defs
}

/// Whether the definitions above account for every value a local holds, which
/// is the whole of what makes reading them an answer.
///
/// A parameter is the one that bites, and it is not tidiness. What arrives in
/// one is not a definition this can see, so `function f(xs: T[]) { const a =
/// xs[0]; xs = FROZEN; }` read every definition of `xs` as the frozen binding
/// and borrowed an element of the caller's array, which the caller is free to
/// pop. `confined` refuses a parameter for the same reason. A cell and an
/// interior pointer are the same gap by another route: what the local holds is
/// somewhere else, and a store through it is not an assignment to it.
fn value_accounted_for(body: &Body, l: LocalId) -> bool {
    let d = &body.locals[l as usize];
    !d.boxed && !d.cell && !d.on_stack && !body.params.contains(&l)
}

/// The locals that name what a frozen binding holds, and which binding each
/// names: every definition reads one and the same one, and then whatever names
/// the same array by a copy.
fn frozen_containers<'a>(
    body: &Body,
    defs: &[Vec<Def<'a>>],
    facts: &Facts,
) -> HashMap<LocalId, &'a str> {
    let n = body.locals.len() as LocalId;
    let mut out: HashMap<LocalId, &'a str> = HashMap::default();
    for l in 0..n {
        if defs[l as usize].is_empty() || !value_accounted_for(body, l) {
            continue;
        }
        let mut names: Option<&'a str> = None;
        let ok = defs[l as usize].iter().all(|d| match d {
            Def::Undef => true,
            Def::Global(g) => match names {
                Some(seen) => seen == *g,
                None => {
                    names = Some(g);
                    true
                }
            },
            _ => false,
        });
        if let Some(g) = names.filter(|_| ok)
            && facts.frozen_global(g)
        {
            out.insert(l, g);
        }
    }
    if out.is_empty() {
        return out;
    }
    let mut changed = true;
    while changed {
        changed = false;
        for l in 0..n {
            if out.contains_key(&l) || defs[l as usize].is_empty() || !value_accounted_for(body, l)
            {
                continue;
            }
            let mut names: Option<&'a str> = None;
            let joins = defs[l as usize].iter().all(|d| match d {
                Def::Undef => true,
                Def::Copy(m) => match (out.get(m), names) {
                    (Some(g), None) => {
                        names = Some(g);
                        true
                    }
                    (Some(g), Some(seen)) => *g == seen,
                    (None, _) => false,
                },
                _ => false,
            });
            if joins {
                // A local every one of whose definitions is the null a counted
                // local starts as names no binding, and joins as whichever one
                // the copies into it did. It only ever holds null, so it can
                // read as either without saying anything untrue.
                let Some(g) = names else { continue };
                out.insert(l, g);
                changed = true;
            }
        }
    }
    out
}

/// What the literal that wrote a frozen binding said about the array it made.
///
/// Both hold for the whole run for the same reason the borrow above does:
/// nothing in the program can push, pop, splice, truncate or store through an
/// index of it, or `frozen_globals` would not have answered for it.
#[derive(Clone, Copy, Default)]
struct Frozen {
    /// How many elements, where the write was an array literal.
    len: Option<u64>,
    /// Whether the element type admits the null pointer. `Rect[]` does not and
    /// `(Rect | undefined)[]` does.
    nonnull: bool,
}

/// Whether a body may read a module-level binding once, at entry, and hold
/// the value for every read after.
///
/// A stable binding holds one value for the whole run once its initialiser
/// has stored it, and nothing but the initialiser can run while that store
/// is still ahead of it: `main` and a worker's top level are not re-entered.
/// So in any other body the value at entry is the value at every read. Not
/// the initialiser, then, whose store is somewhere inside it, and not a
/// coroutine, whose entry is not one point: `f(); const g = [1]` with an
/// `await` inside `f` reads `g` after the store, and a read hoisted to where
/// `f` began would answer null.
fn loads_globals_once(body: &Body) -> bool {
    !(body.is_entry
        || body.name == "main"
        || body.is_worker
        || body.is_module_init
        || body.name.starts_with("ts.init.file.")
        || body.is_teardown
        || body.is_async
        || body.is_generator
        || body.coroutine.is_some())
}

/// Every read of a stable binding in a body, as one load in the entry block
/// and a copy at each place the read was.
///
/// What it buys is in LLVM: a load inside a loop that also holds a call is
/// reloaded every turn, since the call may have stored to the binding as far
/// as the optimiser can tell, and the array's payload pointer behind it is
/// reloaded with it. Loaded once, the binding is one value in every loop of
/// the body, and `apply_frozen_facts` can then hand the emitter the payload
/// beside it. On `benchmarks/core/closure_calls.ts` that is two loads off a
/// turn of seventeen instructions.
pub fn hoist_stable_loads(body: &mut Body, facts: &Facts) -> usize {
    if !loads_globals_once(body) {
        if (body.is_entry
            || body.is_worker
            || body.is_module_init
            || body.name.starts_with("ts.init.file."))
            && !body.is_teardown
            && !body.is_async
            && !body.is_generator
            && body.coroutine.is_none()
        {
            return hoist_stable_loads_in_loops(body, facts);
        }
        return 0;
    }
    // Which bindings are read, and the type and representation the first
    // read answers into, which every read of one binding shares.
    let mut hoisted: Vec<(String, LocalId)> = Vec::new();
    let mut by_name: HashMap<String, LocalId> = HashMap::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            let StmtKind::Assign(Place::Local(l), RValue::Load(Place::Global(g))) = &st.kind else {
                continue;
            };
            let d = &body.locals[*l as usize];
            if d.boxed || d.cell || by_name.contains_key(g) || !facts.stable_global(g) {
                continue;
            }
            hoisted.push((g.clone(), *l));
            by_name.insert(g.clone(), *l);
        }
    }
    if hoisted.is_empty() {
        return 0;
    }
    let mut at_entry = Vec::with_capacity(hoisted.len());
    for (g, like) in &hoisted {
        let (ty, repr) = (body.locals[*like as usize].ty.clone(), body.locals[*like as usize].repr);
        let h = body.new_temp(ty, repr);
        by_name.insert(g.clone(), h);
        at_entry.push((g.clone(), h));
    }
    let mut replaced = 0;
    for blk in &mut body.blocks {
        for st in &mut blk.stmts {
            let StmtKind::Assign(Place::Local(l), RValue::Load(Place::Global(g))) = &st.kind else {
                continue;
            };
            let d = &body.locals[*l as usize];
            if d.boxed || d.cell {
                continue;
            }
            let Some(&h) = by_name.get(g) else { continue };
            st.kind = StmtKind::Assign(Place::Local(*l), RValue::Use(Operand::Copy(Place::Local(h))));
            replaced += 1;
        }
    }
    let entry = &mut body.blocks[ENTRY as usize];
    let span = entry.stmts.first().map(|st| st.span).unwrap_or_default();
    for (i, (g, h)) in at_entry.into_iter().enumerate() {
        entry.stmts.insert(i, Stmt::new(StmtKind::Assign(Place::Local(h), RValue::Load(Place::Global(g))), span));
    }
    replaced
}

#[derive(Clone, Copy)]
enum GlobalWrite {
    Stmt { block: BlockId, stmt: usize },
    Call { block: BlockId, ret: BlockId, has_unwind: bool },
}

fn global_write_dominates_header(
    w: &GlobalWrite,
    header: BlockId,
    loop_blocks: &HashSet<BlockId>,
    idom: &[Option<BlockId>],
) -> bool {
    match *w {
        GlobalWrite::Stmt { block: wb, .. } => {
            wb != header && !loop_blocks.contains(&wb) && dominates(idom, wb, header)
        }
        GlobalWrite::Call { block: wb, ret, has_unwind } => {
            wb != header
                && !loop_blocks.contains(&wb)
                && dominates(idom, wb, header)
                && (!has_unwind || (ret != header && dominates(idom, ret, header)))
        }
    }
}

fn nearest_common_dominator(idom: &[Option<BlockId>], a: BlockId, b: BlockId) -> Option<BlockId> {
    let mut anc: HashSet<BlockId> = HashSet::default();
    let mut cur = Some(a);
    while let Some(x) = cur {
        anc.insert(x);
        cur = idom[x as usize];
    }
    let mut cur = Some(b);
    while let Some(x) = cur {
        if anc.contains(&x) {
            return Some(x);
        }
        cur = idom[x as usize];
    }
    None
}

/// Hoists reads of stable module globals out of natural loops inside `main` or
/// a worker top-level body when the global's single initialisation strictly
/// dominates the loop header and lies outside the loop.
///
/// Allocates one shared temporary per `(global, ty, repr)` placed at a single
/// dominating point right after the global's write so unswitched fast/slow loop
/// pairs copy the same local and preserve `one_source` borrow classification.
fn hoist_stable_loads_in_loops(body: &mut Body, facts: &Facts) -> usize {
    let loops = natural_loops(body);
    if loops.is_empty() {
        return 0;
    }
    let idom = immediate_dominators(body);
    let preds = body.predecessors();
    let reachable: HashSet<BlockId> = body.rpo().into_iter().collect();
    let pads: HashSet<BlockId> = pad_blocks(body).into_iter().collect();
    let all_loop_blocks: HashSet<BlockId> =
        loops.iter().flat_map(|(_, bs)| bs.iter().copied()).collect();

    let mut writes: HashMap<String, Vec<GlobalWrite>> = HashMap::default();
    for (bi, blk) in body.blocks.iter().enumerate() {
        let b = bi as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            if let StmtKind::Assign(Place::Global(g), _) = &st.kind {
                writes.entry(g.clone()).or_default().push(GlobalWrite::Stmt { block: b, stmt: si });
            }
        }
        if let Term::Call { dest: Some(Place::Global(g)), ret, unwind, .. }
        | Term::Await { dest: Some(Place::Global(g)), ret, unwind, .. } = &blk.term
        {
            writes.entry(g.clone()).or_default().push(GlobalWrite::Call {
                block: b,
                ret: *ret,
                has_unwind: unwind.is_some(),
            });
        }
    }
    if writes.is_empty() {
        return 0;
    }

    struct HoistGroup {
        global: String,
        ty: Ty,
        repr: Repr,
        write: GlobalWrite,
        loop_indices: Vec<usize>,
        blocks: HashSet<BlockId>,
    }

    let mut groups: Vec<HoistGroup> = Vec::new();
    let mut group_idx: HashMap<(String, Ty, Repr), usize> = HashMap::default();

    for (li, (header, loop_blocks)) in loops.iter().enumerate() {
        let mut sorted_blocks: Vec<BlockId> = loop_blocks.iter().copied().collect();
        sorted_blocks.sort_unstable();
        for &b in &sorted_blocks {
            for st in &body.blocks[b as usize].stmts {
                let StmtKind::Assign(Place::Local(l), RValue::Load(Place::Global(g))) = &st.kind
                else {
                    continue;
                };
                let d = &body.locals[*l as usize];
                if d.boxed || d.cell || !facts.stable_global(g) {
                    continue;
                }
                let Some(ws) = writes.get(g) else { continue };
                if ws.len() != 1
                    || !global_write_dominates_header(&ws[0], *header, loop_blocks, &idom)
                {
                    continue;
                }
                let key = (g.clone(), d.ty.clone(), d.repr);
                let gi = *group_idx.entry(key).or_insert_with(|| {
                    let idx = groups.len();
                    groups.push(HoistGroup {
                        global: g.clone(),
                        ty: d.ty.clone(),
                        repr: d.repr,
                        write: ws[0],
                        loop_indices: Vec::new(),
                        blocks: HashSet::default(),
                    });
                    idx
                });
                let grp = &mut groups[gi];
                if grp.loop_indices.last() != Some(&li) {
                    grp.loop_indices.push(li);
                    grp.blocks.extend(loop_blocks.iter().copied());
                }
            }
        }
    }
    if groups.is_empty() {
        return 0;
    }

    enum Placement {
        InBlock { block: BlockId, idx: usize, span: oxc_span::Span },
        SplitCallRet { wb: BlockId, ret: BlockId, span: oxc_span::Span },
        Preheader { loop_idx: usize },
    }

    let mut in_block_groups: Vec<(HoistGroup, BlockId, usize, oxc_span::Span)> = Vec::new();
    let mut split_groups: Vec<(HoistGroup, BlockId, BlockId, oxc_span::Span)> = Vec::new();
    let mut preheader_groups: Vec<(HoistGroup, usize)> = Vec::new();

    for grp in groups {
        let placement = match grp.write {
            GlobalWrite::Stmt { block: wb, stmt: wi } => Some(Placement::InBlock {
                block: wb,
                idx: wi + 1,
                span: body.blocks[wb as usize].stmts[wi].span,
            }),
            GlobalWrite::Call { block: wb, ret, .. } => {
                let ret_is_unwind = matches!(
                    &body.blocks[wb as usize].term,
                    Term::Call { unwind: Some(u), .. } | Term::Await { unwind: Some(u), .. }
                        if *u == ret
                );
                let ret_preds: Vec<BlockId> = preds
                    .get(&ret)
                    .map(|ps| ps.iter().copied().filter(|p| reachable.contains(p)).collect())
                    .unwrap_or_default();
                let ret_doms_all =
                    grp.loop_indices.iter().all(|&li| dominates(&idom, ret, loops[li].0));
                if !ret_is_unwind
                    && ret != ENTRY
                    && !pads.contains(&ret)
                    && ret_doms_all
                    && !ret_preds.is_empty()
                    && ret_preds.iter().all(|&p| p == wb)
                    && !all_loop_blocks.contains(&ret)
                {
                    let span = body.blocks[ret as usize]
                        .stmts
                        .first()
                        .map(|s| s.span)
                        .unwrap_or(body.blocks[ret as usize].span);
                    Some(Placement::InBlock { block: ret, idx: 0, span })
                } else if !ret_is_unwind
                    && ret != ENTRY
                    && !pads.contains(&ret)
                    && ret_doms_all
                    && !ret_preds.is_empty()
                    && ret_preds.iter().all(|&p| p == wb || dominates(&idom, ret, p))
                {
                    Some(Placement::SplitCallRet {
                        wb,
                        ret,
                        span: body.blocks[ret as usize].span,
                    })
                } else {
                    let mut lca = Some(loops[grp.loop_indices[0]].0);
                    for &li in &grp.loop_indices[1..] {
                        lca = lca.and_then(|a| nearest_common_dominator(&idom, a, loops[li].0));
                    }
                    let mut chosen = None;
                    let mut cur = lca;
                    while let Some(b) = cur {
                        if b == wb || !dominates(&idom, ret, b) {
                            break;
                        }
                        if !all_loop_blocks.contains(&b) && !pads.contains(&b) {
                            chosen = Some(b);
                            break;
                        }
                        cur = idom[b as usize];
                    }
                    if let Some(b) = chosen {
                        Some(Placement::InBlock {
                            block: b,
                            idx: body.blocks[b as usize].stmts.len(),
                            span: body.blocks[b as usize].span,
                        })
                    } else if grp.loop_indices.len() == 1 {
                        Some(Placement::Preheader { loop_idx: grp.loop_indices[0] })
                    } else {
                        None
                    }
                }
            }
        };
        match placement {
            Some(Placement::InBlock { block, idx, span }) => {
                in_block_groups.push((grp, block, idx, span));
            }
            Some(Placement::SplitCallRet { wb, ret, span }) => {
                split_groups.push((grp, wb, ret, span));
            }
            Some(Placement::Preheader { loop_idx }) => {
                preheader_groups.push((grp, loop_idx));
            }
            None => {}
        }
    }

    let mut replaced = 0usize;
    let rewrite_group = |body: &mut Body, grp: &HoistGroup, h: LocalId| -> usize {
        let mut count = 0usize;
        let mut sorted_blocks: Vec<BlockId> = grp.blocks.iter().copied().collect();
        sorted_blocks.sort_unstable();
        for &b in &sorted_blocks {
            for st in &mut body.blocks[b as usize].stmts {
                let StmtKind::Assign(Place::Local(l), RValue::Load(Place::Global(g))) = &st.kind
                else {
                    continue;
                };
                if g != &grp.global {
                    continue;
                }
                let d = &body.locals[*l as usize];
                if d.boxed || d.cell || d.ty != grp.ty || d.repr != grp.repr {
                    continue;
                }
                st.kind =
                    StmtKind::Assign(Place::Local(*l), RValue::Use(Operand::Copy(Place::Local(h))));
                count += 1;
            }
        }
        count
    };

    // 1. Direct in-block insertions (after Stmt write, start of unique Call ret, or dominating block).
    let mut inserts_by_block: HashMap<BlockId, Vec<(usize, usize, Stmt)>> = HashMap::default();
    for (order, (grp, block, idx, span)) in in_block_groups.into_iter().enumerate() {
        let h = body.new_temp(grp.ty.clone(), grp.repr);
        replaced += rewrite_group(body, &grp, h);
        let stmt = Stmt::new(
            StmtKind::Assign(Place::Local(h), RValue::Load(Place::Global(grp.global))),
            span,
        );
        inserts_by_block.entry(block).or_default().push((idx, order, stmt));
    }
    let mut insert_blocks: Vec<BlockId> = inserts_by_block.keys().copied().collect();
    insert_blocks.sort_unstable();
    for b in insert_blocks {
        let mut items = inserts_by_block.remove(&b).unwrap_or_default();
        items.sort_by(|a, c| c.0.cmp(&a.0).then_with(|| c.1.cmp(&a.1)));
        let stmts = &mut body.blocks[b as usize].stmts;
        for (idx, _, stmt) in items {
            stmts.insert(idx, stmt);
        }
    }

    // 2. Split Call normal return edges (`wb -> split -> ret`).
    let mut split_blocks: HashMap<BlockId, BlockId> = HashMap::default();
    for (grp, wb, ret, span) in split_groups {
        let h = body.new_temp(grp.ty.clone(), grp.repr);
        replaced += rewrite_group(body, &grp, h);
        let split = *split_blocks.entry(wb).or_insert_with(|| {
            let s = body.new_block();
            body.blocks[s as usize].term = Term::Goto(ret);
            body.blocks[s as usize].span = span;
            redirect_normal(&mut body.blocks[wb as usize].term, ret, s);
            s
        });
        body.blocks[split as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(h), RValue::Load(Place::Global(grp.global))),
            span,
        ));
    }

    // 3. Single-loop preheader fallback.
    for (grp, loop_idx) in preheader_groups {
        let (header, ref loop_blocks) = loops[loop_idx];
        let Some(pre) = ensure_preheader(body, header, loop_blocks, &pads) else {
            continue;
        };
        let h = body.new_temp(grp.ty.clone(), grp.repr);
        replaced += rewrite_group(body, &grp, h);
        let span = body.blocks[header as usize].span;
        body.blocks[pre as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(h), RValue::Load(Place::Global(grp.global))),
            span,
        ));
    }

    replaced
}

/// The two things a frozen binding lets the code around it stop doing: check
/// the length of the array, and test an element for null.
///
/// Both matter for one reason, and it is not the compare. LLVM will not hoist a
/// load that a branch guards, so `draw.rect(RECTS[i], colour)` four times a
/// turn reloaded the payload pointer and all four elements every turn, each
/// behind its own bounds check and its own `a[i]!`. Fold both and the loads are
/// unconditional, LICM lifts them out of the loop, and 220 million instructions
/// retired become 90 million and 38 ms become 29. Folding the bounds check
/// alone reaches 170 million and no time at all, the null test after it still
/// standing between the second element and the loop header.
///
/// Neither is written into the MIR twice over: the length becomes a constant
/// the arithmetic around it folds, and the null test folds in LLVM off a
/// `!nonnull` on the load, because in this MIR the local the test reads is the
/// join of the element and the `undefined` the out-of-range arm answers.
///
/// Before the binding is written it holds null, and a `len` of that segfaults
/// where this answers a number. The loader is what makes that unreachable
/// rather than this: a `const` initialised from another file is an ordering
/// constraint it will not break, so nothing reads one of these before the
/// initialiser that wrote it has run.
pub fn apply_frozen_facts(body: &mut Body, facts: &Facts) -> usize {
    let defs = frozen_defs(body);
    let container = frozen_containers(body, &defs, facts);
    if container.is_empty() {
        return 0;
    }
    let facts: HashMap<LocalId, Frozen> =
        container.iter().map(|(l, g)| (*l, facts.frozen_facts(g))).collect();
    let container: Vec<(LocalId, String)> =
        container.into_iter().map(|(l, g)| (l, g.to_string())).collect();

    let mut done = 0;
    for (l, f) in &facts {
        if f.nonnull {
            body.locals[*l as usize].nonnull_elems = true;
            done += 1;
        }
    }
    // The payload pointer is read beside the binding where the binding is
    // read once, which `hoist_stable_loads` has arranged for this body.
    if loads_globals_once(body) {
        for (l, g) in container {
            body.locals[l as usize].frozen_of = Some(g);
        }
    }
    for b in 0..body.blocks.len() {
        for i in 0..body.blocks[b].stmts.len() {
            let StmtKind::Assign(Place::Local(d), RValue::Len(o)) = &body.blocks[b].stmts[i].kind
            else {
                continue;
            };
            let (d, Some(l)) = (*d, o.local()) else { continue };
            let Some(n) = facts.get(&l).and_then(|f| f.len) else { continue };
            let decl = &body.locals[d as usize];
            if decl.ty != Ty::Num {
                continue;
            }
            // A length is a whole number either way, and which of the two the
            // slot holds is what representation selection decided.
            let c = match decl.repr {
                Repr::Int => Const::Int(n as i64),
                Repr::F64 => Const::F64((n as f64).to_bits()),
            };
            body.blocks[b].stmts[i].kind =
                StmtKind::Assign(Place::Local(d), RValue::Use(Operand::Const(c)));
            done += 1;
        }
    }
    done
}

/// Returns `true` when any reachable code in the program could concurrently
/// grow a `SharedArrayBuffer` or mutate a `TypedArray` header from another
/// thread via an unseen static, foreign, or Node-API call.
pub fn program_can_grow_shared(bodies: &[Body]) -> bool {
    let has_worker = bodies.iter().any(|b| b.is_worker);
    let names: HashSet<&str> = bodies.iter().map(|b| b.name.trim_start_matches('@')).collect();
    let is_unseen = |n: &str| {
        let n = n.trim_start_matches('@');
        !names.contains(n)
            && !n.strip_suffix(".thunk").is_some_and(|f| names.contains(f))
            && !n.ends_with(".ctor")
            && !n.starts_with("ts.re.")
            && !n.starts_with("ts.str.index.")
    };
    let callee_bad = |func: &Callee| match func {
        Callee::Runtime("ts_buffer_grow") => true,
        Callee::Static(n) | Callee::Lambda { func: n, .. } if has_worker => is_unseen(n),
        Callee::Foreign { .. } if has_worker => true,
        _ => false,
    };
    for body in bodies {
        for blk in &body.blocks {
            for st in &blk.stmts {
                let rv = match &st.kind {
                    StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
                    _ => continue,
                };
                match rv {
                    RValue::Call { func, .. } if callee_bad(func) => return true,
                    RValue::NapiCall(_)
                    | RValue::NapiNew(_)
                    | RValue::NapiFrom(_)
                    | RValue::NapiInto(_)
                        if has_worker =>
                    {
                        return true;
                    }
                    _ => {}
                }
            }
            if let Term::Call { func, .. } = &blk.term
                && callee_bad(func)
            {
                return true;
            }
        }
    }
    false
}

#[derive(Clone, Copy, Debug)]
enum ViewDefPos {
    Param,
    Stmt(BlockId, usize),
    Term { block: BlockId, ret: BlockId, has_unwind: bool },
}

#[derive(Clone, Debug)]
enum ViewDefSource {
    Param,
    NonNullAlloc,
    Global(String),
    Copy(LocalId),
    Other,
}

fn is_typed_array_local(locals: &[LocalDecl], l: LocalId) -> bool {
    locals.get(l as usize).is_some_and(|d| {
        matches!(d.ty, Ty::TypedArray(_)) && !d.boxed && !d.cell && !d.cached_view
    })
}

fn is_nonnull_ta_runtime(name: &str) -> bool {
    matches!(
        name,
        "ts_bytes_new"
            | "ts_bytes_from_typed"
            | "ts_bytes_from_array"
            | "ts_bytes_slice"
            | "ts_bytes_subarray"
            | "ts_bytes_to_reversed"
            | "ts_bytes_to_sorted"
            | "ts_bytes_to_sorted_big"
            | "ts_bytes_with"
            | "ts_bytes_with_big"
            | "ts_bytes_from_hex"
            | "ts_bytes_from_base64"
            | "ts_buffer_view"
            | "ts_array_new"
            | "ts_array_new_in"
    )
}

fn rvalue_may_mutate_views(body: &Body, rv: &RValue, effects: &Effects) -> bool {
    match rv {
        RValue::Call { func, args } => effects.of_call(body, func, args).may(&Effect::ViewHeaders),
        RValue::NapiCall(_) | RValue::NapiNew(_) | RValue::NapiFrom(_) | RValue::NapiInto(_) => {
            true
        }
        _ => false,
    }
}

fn stmt_may_mutate_views(body: &Body, st: &Stmt, effects: &Effects) -> bool {
    match &st.kind {
        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rvalue_may_mutate_views(body, rv, effects),
        StmtKind::Dup(_)
        | StmtKind::Drop(_)
        | StmtKind::StorageLive(_)
        | StmtKind::StorageDead(_) => false,
    }
}

fn term_may_mutate_views(body: &Body, term: &Term, effects: &Effects) -> bool {
    match term {
        Term::Call { func, args, .. } => effects.of_call(body, func, args).may(&Effect::ViewHeaders),
        Term::Await { .. } | Term::Yield { .. } | Term::Park => true,
        _ => false,
    }
}

fn stmt_writes_local(st: &Stmt, v: LocalId) -> bool {
    matches!(&st.kind, StmtKind::Assign(Place::Local(l), _) if *l == v)
}

fn is_drop_of(st: &Stmt, v: LocalId) -> bool {
    matches!(&st.kind, StmtKind::Drop(o) if o.local() == Some(v))
}

fn call_def_dominates_block(
    block: BlockId,
    ret: BlockId,
    has_unwind: bool,
    target: BlockId,
    idom: &[Option<BlockId>],
    preds: &HashMap<BlockId, Vec<BlockId>>,
) -> bool {
    if block == target || !dominates(idom, block, target) {
        return false;
    }
    if !has_unwind {
        return true;
    }
    if !dominates(idom, ret, target) {
        return false;
    }
    if ret != target {
        return true;
    }
    preds.get(&target).is_some_and(|ps| ps.iter().all(|&p| p == block || dominates(idom, target, p)))
}

fn def_precedes_pos(
    a: ViewDefPos,
    b: ViewDefPos,
    idom: &[Option<BlockId>],
    preds: &HashMap<BlockId, Vec<BlockId>>,
) -> bool {
    match (a, b) {
        (ViewDefPos::Param, ViewDefPos::Param) => false,
        (ViewDefPos::Param, _) => true,
        (_, ViewDefPos::Param) => false,
        (ViewDefPos::Stmt(ba, ia), ViewDefPos::Stmt(bb, ib)) => {
            (ba == bb && ia < ib) || (ba != bb && dominates(idom, ba, bb))
        }
        (ViewDefPos::Stmt(ba, _), ViewDefPos::Term { block: bb, .. }) => {
            ba == bb || dominates(idom, ba, bb)
        }
        (
            ViewDefPos::Term { block: ba, ret, has_unwind },
            ViewDefPos::Stmt(bb, _) | ViewDefPos::Term { block: bb, .. },
        ) => call_def_dominates_block(ba, ret, has_unwind, bb, idom, preds),
    }
}

fn def_strictly_dominates(
    a: ViewDefPos,
    target: BlockId,
    idom: &[Option<BlockId>],
    preds: &HashMap<BlockId, Vec<BlockId>>,
) -> bool {
    if target == ENTRY {
        return false;
    }
    match a {
        ViewDefPos::Param => true,
        ViewDefPos::Stmt(ba, _) => ba != target && dominates(idom, ba, target),
        ViewDefPos::Term { block: ba, ret, has_unwind } => {
            call_def_dominates_block(ba, ret, has_unwind, target, idom, preds)
        }
    }
}

type ViewDefList = Vec<Vec<(ViewDefPos, ViewDefSource)>>;
type GlobalWriteMap = HashMap<String, Vec<ViewDefPos>>;

fn collect_view_defs(body: &Body) -> (ViewDefList, GlobalWriteMap) {
    let mut defs: Vec<Vec<(ViewDefPos, ViewDefSource)>> = vec![Vec::new(); body.locals.len()];
    let mut global_writes: HashMap<String, Vec<ViewDefPos>> = HashMap::default();
    for &p in &body.params {
        defs[p as usize].push((ViewDefPos::Param, ViewDefSource::Param));
    }
    for (bi, blk) in body.blocks.iter().enumerate() {
        let b = bi as BlockId;
        for (si, st) in blk.stmts.iter().enumerate() {
            match &st.kind {
                StmtKind::Assign(Place::Local(l), rv) => {
                    let src = match rv {
                        RValue::Call { func: Callee::Runtime(name), .. }
                            if is_nonnull_ta_runtime(name) =>
                        {
                            ViewDefSource::NonNullAlloc
                        }
                        RValue::Load(Place::Global(g)) => ViewDefSource::Global(g.clone()),
                        RValue::Use(Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m))) => {
                            ViewDefSource::Copy(*m)
                        }
                        _ => ViewDefSource::Other,
                    };
                    defs[*l as usize].push((ViewDefPos::Stmt(b, si), src));
                }
                StmtKind::Assign(Place::Global(g), _) => {
                    global_writes.entry(g.clone()).or_default().push(ViewDefPos::Stmt(b, si));
                }
                _ => {}
            }
        }
        match &blk.term {
            Term::Call { dest: Some(Place::Local(l)), func, ret, unwind, .. } => {
                let src = match func {
                    Callee::Runtime(name) if is_nonnull_ta_runtime(name) => {
                        ViewDefSource::NonNullAlloc
                    }
                    _ => ViewDefSource::Other,
                };
                defs[*l as usize].push((
                    ViewDefPos::Term { block: b, ret: *ret, has_unwind: unwind.is_some() },
                    src,
                ));
            }
            Term::Call { dest: Some(Place::Global(g)), ret, unwind, .. }
            | Term::Await { dest: Some(Place::Global(g)), ret, unwind, .. } => {
                global_writes.entry(g.clone()).or_default().push(ViewDefPos::Term {
                    block: b,
                    ret: *ret,
                    has_unwind: unwind.is_some(),
                });
            }
            Term::Await { dest: Some(Place::Local(l)), ret, unwind, .. } => {
                defs[*l as usize].push((
                    ViewDefPos::Term { block: b, ret: *ret, has_unwind: unwind.is_some() },
                    ViewDefSource::Other,
                ));
            }
            _ => {}
        }
    }
    (defs, global_writes)
}

fn compute_copy_roots(
    body: &Body,
    defs: &[Vec<(ViewDefPos, ViewDefSource)>],
    idom: &[Option<BlockId>],
    preds: &HashMap<BlockId, Vec<BlockId>>,
) -> Vec<LocalId> {
    let n = body.locals.len();
    let mut roots: Vec<LocalId> = (0..n as LocalId).collect();
    for l in 0..n as LocalId {
        if !is_typed_array_local(&body.locals, l) {
            continue;
        }
        let mut cur = l;
        let mut seen: HashSet<LocalId> = HashSet::default();
        seen.insert(cur);
        while defs[cur as usize].len() == 1 {
            let (cur_pos, ViewDefSource::Copy(m)) = &defs[cur as usize][0] else {
                break;
            };
            let m = *m;
            if !is_typed_array_local(&body.locals, m)
                || defs[m as usize].len() != 1
                || !def_precedes_pos(defs[m as usize][0].0, *cur_pos, idom, preds)
                || !seen.insert(m)
            {
                break;
            }
            cur = m;
        }
        roots[l as usize] = cur;
    }
    roots
}

fn stmt_header_uses(locals: &[LocalDecl], st: &Stmt, out: &mut Vec<LocalId>) {
    if let StmtKind::Assign(Place::Index { base, .. }, _) = &st.kind
        && is_typed_array_local(locals, *base)
    {
        out.push(*base);
    }
    let rv = match &st.kind {
        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
        _ => return,
    };
    match rv {
        RValue::Len(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)))
            if is_typed_array_local(locals, *l) =>
        {
            out.push(*l);
        }
        RValue::Load(Place::Index { base, .. }) if is_typed_array_local(locals, *base) => {
            out.push(*base);
        }
        RValue::Call { func: Callee::Native(sig), args } => {
            for (arg, param) in args.iter().zip(&sig.params) {
                if matches!(param.ty, NativeType::Slice(_))
                    && let Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) = arg
                    && is_typed_array_local(locals, *l)
                {
                    out.push(*l);
                }
            }
        }
        _ => {}
    }
}

fn term_arg_header_uses(locals: &[LocalDecl], term: &Term, out: &mut Vec<LocalId>) {
    if let Term::Call { func: Callee::Native(sig), args, .. } = term {
        for (arg, param) in args.iter().zip(&sig.params) {
            if matches!(param.ty, NativeType::Slice(_))
                && let Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) = arg
                && is_typed_array_local(locals, *l)
            {
                out.push(*l);
            }
        }
    }
}

fn term_dest_header_uses(locals: &[LocalDecl], term: &Term, out: &mut Vec<LocalId>) {
    if let Term::Call { dest: Some(Place::Index { base, .. }), .. } = term
        && is_typed_array_local(locals, *base)
    {
        out.push(*base);
    }
}

fn count_stmt_header_uses(
    locals: &[LocalDecl],
    st: &Stmt,
    root_of: &[LocalId],
    target_root: LocalId,
) -> usize {
    let mut uses = Vec::new();
    stmt_header_uses(locals, st, &mut uses);
    uses.into_iter().filter(|&l| root_of[l as usize] == target_root).count()
}

fn count_term_arg_header_uses(
    locals: &[LocalDecl],
    term: &Term,
    root_of: &[LocalId],
    target_root: LocalId,
) -> usize {
    let mut uses = Vec::new();
    term_arg_header_uses(locals, term, &mut uses);
    uses.into_iter().filter(|&l| root_of[l as usize] == target_root).count()
}

fn count_term_dest_header_uses(
    locals: &[LocalDecl],
    term: &Term,
    root_of: &[LocalId],
    target_root: LocalId,
) -> usize {
    let mut uses = Vec::new();
    term_dest_header_uses(locals, term, &mut uses);
    uses.into_iter().filter(|&l| root_of[l as usize] == target_root).count()
}

fn rewrite_stmt_header_uses(
    locals: &[LocalDecl],
    st: &mut Stmt,
    root_of: &[LocalId],
    target_root: LocalId,
    cached: LocalId,
) -> usize {
    let matches_target = |l: LocalId| {
        is_typed_array_local(locals, l) && root_of[l as usize] == target_root
    };
    let mut count = 0;
    if let StmtKind::Assign(Place::Index { base, .. }, _) = &mut st.kind
        && matches_target(*base)
    {
        *base = cached;
        count += 1;
    }
    let rv = match &mut st.kind {
        StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rv,
        _ => return count,
    };
    match rv {
        RValue::Len(op) => {
            if let Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) = op
                && matches_target(*l)
            {
                *op = Operand::Copy(Place::Local(cached));
                count += 1;
            }
        }
        RValue::Load(Place::Index { base, .. }) if matches_target(*base) => {
            *base = cached;
            count += 1;
        }
        RValue::Call { func: Callee::Native(sig), args } => {
            for (arg, param) in args.iter_mut().zip(&sig.params) {
                if matches!(param.ty, NativeType::Slice(_))
                    && let Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) = arg
                    && matches_target(*l)
                {
                    *arg = Operand::Copy(Place::Local(cached));
                    count += 1;
                }
            }
        }
        _ => {}
    }
    count
}

fn rewrite_term_header_uses(
    locals: &[LocalDecl],
    term: &mut Term,
    root_of: &[LocalId],
    target_root: LocalId,
    cached: LocalId,
    rewrite_args: bool,
    rewrite_dest: bool,
) -> usize {
    let matches_target = |l: LocalId| {
        is_typed_array_local(locals, l) && root_of[l as usize] == target_root
    };
    let mut count = 0;
    if let Term::Call { func, args, dest, .. } = term {
        if rewrite_args
            && let Callee::Native(sig) = func
        {
            for (arg, param) in args.iter_mut().zip(&sig.params) {
                if matches!(param.ty, NativeType::Slice(_))
                    && let Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)) = arg
                    && matches_target(*l)
                {
                    *arg = Operand::Copy(Place::Local(cached));
                    count += 1;
                }
            }
        }
        if rewrite_dest
            && let Some(Place::Index { base, .. }) = dest
            && matches_target(*base)
        {
            *base = cached;
            count += 1;
        }
    }
    count
}

struct NonNullCtx<'a> {
    body: &'a Body,
    defs: &'a [Vec<(ViewDefPos, ViewDefSource)>],
    global_writes: &'a HashMap<String, Vec<ViewDefPos>>,
    idom: &'a [Option<BlockId>],
    preds: &'a HashMap<BlockId, Vec<BlockId>>,
    root_of: &'a [LocalId],
}

impl NonNullCtx<'_> {
    fn proven_nonnull_source(
        &self,
        v: LocalId,
        header: BlockId,
        seen: &mut HashSet<LocalId>,
    ) -> bool {
        if !is_typed_array_local(&self.body.locals, v) || !seen.insert(v) {
            return false;
        }
        let ds = &self.defs[v as usize];
        if ds.is_empty() {
            return false;
        }
        let has_dom = ds
            .iter()
            .any(|(pos, _)| def_strictly_dominates(*pos, header, self.idom, self.preds));
        if !has_dom {
            return false;
        }
        ds.iter().all(|(pos, src)| match src {
            ViewDefSource::Param | ViewDefSource::NonNullAlloc => true,
            ViewDefSource::Global(g) => {
                if loads_globals_once(self.body) {
                    true
                } else if self.body.is_entry || self.body.is_worker {
                    self.global_writes.get(g).is_some_and(|ws| {
                        ws.iter().any(|&wpos| def_precedes_pos(wpos, *pos, self.idom, self.preds))
                    })
                } else {
                    false
                }
            }
            ViewDefSource::Copy(m) => self.proven_nonnull_source(*m, header, seen),
            ViewDefSource::Other => false,
        })
    }

    fn already_dereferenced_at_or_before(&self, v: LocalId, header: BlockId) -> bool {
        let ds = &self.defs[v as usize];
        if ds.len() != 1 || !def_strictly_dominates(ds[0].0, header, self.idom, self.preds) {
            return false;
        }
        // Check unconditional dereference in `header` itself before any call.
        let h_blk = &self.body.blocks[header as usize];
        let mut saw_call = false;
        for st in &h_blk.stmts {
            if matches!(
                &st.kind,
                StmtKind::Assign(
                    _,
                    RValue::Call { .. }
                        | RValue::NapiCall(_)
                        | RValue::NapiNew(_)
                        | RValue::NapiFrom(_)
                        | RValue::NapiInto(_)
                ) | StmtKind::Eval(
                    RValue::Call { .. }
                        | RValue::NapiCall(_)
                        | RValue::NapiNew(_)
                        | RValue::NapiFrom(_)
                        | RValue::NapiInto(_)
                )
            ) {
                saw_call = true;
                break;
            }
            if count_stmt_header_uses(&self.body.locals, st, self.root_of, v) > 0 {
                return true;
            }
        }
        if !saw_call && count_term_arg_header_uses(&self.body.locals, &h_blk.term, self.root_of, v) > 0
        {
            return true;
        }
        // Check dereference in any block strictly dominating `header`.
        let mut cur = self.idom[header as usize];
        while let Some(b) = cur {
            let blk = &self.body.blocks[b as usize];
            if blk
                .stmts
                .iter()
                .any(|st| count_stmt_header_uses(&self.body.locals, st, self.root_of, v) > 0)
                || count_term_arg_header_uses(&self.body.locals, &blk.term, self.root_of, v) > 0
                || count_term_dest_header_uses(&self.body.locals, &blk.term, self.root_of, v) > 0
            {
                return true;
            }
            cur = self.idom[b as usize];
        }
        false
    }

    fn proven_nonnull(&self, v: LocalId, header: BlockId) -> bool {
        let mut seen = HashSet::default();
        self.proven_nonnull_source(v, header, &mut seen)
            || self.already_dereferenced_at_or_before(v, header)
    }
}

struct DedupCtx<'a> {
    effects: &'a Effects,
    rpo: &'a [BlockId],
    rpo_rank: &'a [usize],
    idom: &'a [Option<BlockId>],
    preds: &'a HashMap<BlockId, Vec<BlockId>>,
    pads: &'a HashSet<BlockId>,
    reachable: &'a HashSet<BlockId>,
}

fn try_dedup_from(
    body: &mut Body,
    ctx: &DedupCtx<'_>,
    root_of: &mut Vec<LocalId>,
    start_rank: usize,
    start_b: BlockId,
    start_stmt: Option<usize>,
    v: LocalId,
) -> bool {
    let mut total_uses: usize = 0;
    let mut start_stmt_end: usize = body.blocks[start_b as usize].stmts.len();
    let mut rewrite_start_term_args = false;
    let mut rewrite_start_term_dest = false;
    let mut start_clean_out = false;

    {
        let blk = &body.blocks[start_b as usize];
        if let Some(si) = start_stmt {
            let mut reached_term = true;
            for (j, st) in blk.stmts.iter().enumerate().skip(si) {
                if j > si && (stmt_may_mutate_views(body, st, ctx.effects) || is_drop_of(st, v)) {
                    start_stmt_end = j;
                    reached_term = false;
                    break;
                }
                let writes_v = stmt_writes_local(st, v);
                total_uses += count_stmt_header_uses(&body.locals, st, root_of, v);
                if writes_v {
                    start_stmt_end = j + 1;
                    reached_term = false;
                    break;
                }
            }
            if reached_term {
                let a = count_term_arg_header_uses(&body.locals, &blk.term, root_of, v);
                if a > 0 {
                    total_uses += a;
                    rewrite_start_term_args = true;
                }
                if !term_may_mutate_views(body, &blk.term, ctx.effects) {
                    let d = count_term_dest_header_uses(&body.locals, &blk.term, root_of, v);
                    if d > 0 {
                        total_uses += d;
                        rewrite_start_term_dest = true;
                    }
                    if terminator_writes(&blk.term) != Some(v) {
                        start_clean_out = true;
                    }
                }
            }
        } else {
            let a = count_term_arg_header_uses(&body.locals, &blk.term, root_of, v);
            if a > 0 {
                total_uses += a;
                rewrite_start_term_args = true;
            }
            if !term_may_mutate_views(body, &blk.term, ctx.effects) {
                let d = count_term_dest_header_uses(&body.locals, &blk.term, root_of, v);
                if d > 0 {
                    total_uses += d;
                    rewrite_start_term_dest = true;
                }
                if terminator_writes(&blk.term) != Some(v) {
                    start_clean_out = true;
                }
            }
        }
    }

    let mut dom_plan: Vec<(BlockId, usize, bool, bool)> = Vec::new();
    if start_clean_out {
        let mut clean_out: HashSet<BlockId> = HashSet::default();
        clean_out.insert(start_b);
        for (rank, &b) in ctx.rpo.iter().enumerate().skip(start_rank + 1) {
            if ctx.pads.contains(&b) || !dominates(ctx.idom, start_b, b) {
                continue;
            }
            let Some(ps) = ctx.preds.get(&b) else { continue };
            let mut any_reach = false;
            let mut all_clean = true;
            for &p in ps {
                if !ctx.reachable.contains(&p) {
                    continue;
                }
                any_reach = true;
                if ctx.rpo_rank[p as usize] >= rank || !clean_out.contains(&p) {
                    all_clean = false;
                    break;
                }
            }
            if !any_reach || !all_clean {
                continue;
            }
            let blk = &body.blocks[b as usize];
            let mut b_uses = 0usize;
            let mut b_stmt_end = blk.stmts.len();
            let mut reached_term = true;
            for (j, st) in blk.stmts.iter().enumerate() {
                if stmt_may_mutate_views(body, st, ctx.effects) || is_drop_of(st, v) {
                    b_stmt_end = j;
                    reached_term = false;
                    break;
                }
                let writes_v = stmt_writes_local(st, v);
                b_uses += count_stmt_header_uses(&body.locals, st, root_of, v);
                if writes_v {
                    b_stmt_end = j + 1;
                    reached_term = false;
                    break;
                }
            }
            let mut b_term_args = false;
            let mut b_term_dest = false;
            if reached_term {
                let a = count_term_arg_header_uses(&body.locals, &blk.term, root_of, v);
                if a > 0 {
                    b_uses += a;
                    b_term_args = true;
                }
                if !term_may_mutate_views(body, &blk.term, ctx.effects) {
                    let d = count_term_dest_header_uses(&body.locals, &blk.term, root_of, v);
                    if d > 0 {
                        b_uses += d;
                        b_term_dest = true;
                    }
                    if terminator_writes(&blk.term) != Some(v) {
                        clean_out.insert(b);
                    }
                }
            }
            if b_uses > 0 {
                total_uses += b_uses;
                dom_plan.push((b, b_stmt_end, b_term_args, b_term_dest));
            }
        }
    }

    if total_uses < 2 {
        return false;
    }

    let ty = body.locals[v as usize].ty.clone();
    let repr = body.locals[v as usize].repr;
    let c = body.new_temp(ty, repr);
    body.locals[c as usize].cached_view = true;
    root_of.push(c);

    let span = match start_stmt {
        Some(si) => body.blocks[start_b as usize].stmts[si].span,
        None => body.blocks[start_b as usize].span,
    };
    let assign = Stmt::new(
        StmtKind::Assign(Place::Local(c), RValue::Use(Operand::Copy(Place::Local(v)))),
        span,
    );
    match start_stmt {
        Some(si) => {
            body.blocks[start_b as usize].stmts.insert(si, assign);
            let locals = &body.locals;
            let blk = &mut body.blocks[start_b as usize];
            for st in &mut blk.stmts[(si + 1)..(start_stmt_end + 1)] {
                rewrite_stmt_header_uses(locals, st, root_of, v, c);
            }
            if rewrite_start_term_args || rewrite_start_term_dest {
                rewrite_term_header_uses(
                    locals,
                    &mut blk.term,
                    root_of,
                    v,
                    c,
                    rewrite_start_term_args,
                    rewrite_start_term_dest,
                );
            }
        }
        None => {
            body.blocks[start_b as usize].stmts.push(assign);
            let locals = &body.locals;
            let blk = &mut body.blocks[start_b as usize];
            rewrite_term_header_uses(
                locals,
                &mut blk.term,
                root_of,
                v,
                c,
                rewrite_start_term_args,
                rewrite_start_term_dest,
            );
        }
    }
    let locals = &body.locals;
    for (b, b_stmt_end, b_term_args, b_term_dest) in dom_plan {
        let blk = &mut body.blocks[b as usize];
        for st in &mut blk.stmts[..b_stmt_end] {
            rewrite_stmt_header_uses(locals, st, root_of, v, c);
        }
        if b_term_args || b_term_dest {
            rewrite_term_header_uses(
                locals,
                &mut blk.term,
                root_of,
                v,
                c,
                b_term_args,
                b_term_dest,
            );
        }
    }
    true
}

/// Hoists `TypedArray` header (`len`, `data`) loads into `cached_view` aliases
/// across regions proven free of `Effect::ViewHeaders`:
///
/// 1. Out of natural loops into loop preheaders (for proven non-null views with
///    no loop-internal defs, drops, or `ViewHeaders` mutations).
/// 2. Across straight-line and strictly-dominated acyclic regions (deduplicating
///    2+ header reads such as a native `Slice` call followed by bounds-checked
///    element accesses).
pub fn hoist_view_headers(body: &mut Body, effects: &Effects, allow_hoist: bool) -> usize {
    if !allow_hoist || body.blocks.is_empty() {
        return 0;
    }
    let has_ta = body.locals.iter().any(|d| matches!(d.ty, Ty::TypedArray(_)));
    if !has_ta {
        return 0;
    }

    let mut hoisted = 0usize;

    // Part 1: Natural-loop preheader hoisting (outermost-first).
    let loops = natural_loops(body);
    if !loops.is_empty() {
        let idom = immediate_dominators(body);
        let preds = body.predecessors();
        let pads: HashSet<BlockId> = pad_blocks(body).into_iter().collect();
        let (defs, global_writes) = collect_view_defs(body);
        let mut root_of = compute_copy_roots(body, &defs, &idom, &preds);

        for (header, loop_blocks) in loops {
            if header == ENTRY || pads.contains(&header) {
                continue;
            }
            let mut sorted_blocks: Vec<BlockId> = loop_blocks.iter().copied().collect();
            sorted_blocks.sort_unstable();

            // Skip the loop if any statement or terminator inside it may mutate
            // a TypedArray header (including Await / Yield / Park).
            let has_barrier = sorted_blocks.iter().any(|&b| {
                let blk = &body.blocks[b as usize];
                blk.stmts.iter().any(|st| stmt_may_mutate_views(body, st, effects))
                    || term_may_mutate_views(body, &blk.term, effects)
            });
            if has_barrier {
                continue;
            }

            // Collect all locals defined or dropped inside the loop, and all
            // candidate TypedArray copy roots read by header operations in it.
            let mut defs_in_loop: HashSet<LocalId> = HashSet::default();
            let mut drops_in_loop: HashSet<LocalId> = HashSet::default();
            let mut cand_roots: Vec<LocalId> = Vec::new();
            let mut seen_cands: HashSet<LocalId> = HashSet::default();
            let mut tmp_uses: Vec<LocalId> = Vec::new();

            for &b in &sorted_blocks {
                let blk = &body.blocks[b as usize];
                for st in &blk.stmts {
                    match &st.kind {
                        StmtKind::Assign(Place::Local(l), _) => {
                            defs_in_loop.insert(*l);
                        }
                        StmtKind::Drop(o) => {
                            if let Some(l) = o.local() {
                                drops_in_loop.insert(l);
                            }
                        }
                        _ => {}
                    }
                    tmp_uses.clear();
                    stmt_header_uses(&body.locals, st, &mut tmp_uses);
                    for &u in &tmp_uses {
                        let r = root_of[u as usize];
                        if is_typed_array_local(&body.locals, r) && seen_cands.insert(r) {
                            cand_roots.push(r);
                        }
                    }
                }
                if let Some(l) = terminator_writes(&blk.term) {
                    defs_in_loop.insert(l);
                }
                tmp_uses.clear();
                term_arg_header_uses(&body.locals, &blk.term, &mut tmp_uses);
                term_dest_header_uses(&body.locals, &blk.term, &mut tmp_uses);
                for &u in &tmp_uses {
                    let r = root_of[u as usize];
                    if is_typed_array_local(&body.locals, r) && seen_cands.insert(r) {
                        cand_roots.push(r);
                    }
                }
            }

            let nonnull = NonNullCtx {
                body,
                defs: &defs,
                global_writes: &global_writes,
                idom: &idom,
                preds: &preds,
                root_of: &root_of,
            };
            cand_roots.retain(|&v| {
                !defs_in_loop.contains(&v)
                    && !drops_in_loop.contains(&v)
                    && nonnull.proven_nonnull(v, header)
            });
            if cand_roots.is_empty() {
                continue;
            }
            cand_roots.sort_unstable();

            let Some(pre) = ensure_preheader(body, header, &loop_blocks, &pads) else {
                continue;
            };
            let span = body.blocks[header as usize].span;
            for v in cand_roots {
                let ty = body.locals[v as usize].ty.clone();
                let repr = body.locals[v as usize].repr;
                let c = body.new_temp(ty, repr);
                body.locals[c as usize].cached_view = true;
                root_of.push(c);
                body.blocks[pre as usize].stmts.push(Stmt::new(
                    StmtKind::Assign(Place::Local(c), RValue::Use(Operand::Copy(Place::Local(v)))),
                    span,
                ));
                let locals = &body.locals;
                for &b in &sorted_blocks {
                    let blk = &mut body.blocks[b as usize];
                    for st in &mut blk.stmts {
                        rewrite_stmt_header_uses(locals, st, &root_of, v, c);
                    }
                    rewrite_term_header_uses(locals, &mut blk.term, &root_of, v, c, true, true);
                }
                hoisted += 1;
            }
        }
    }

    // Part 2: Straight-line and strictly-dominated acyclic deduplication.
    let rpo = body.rpo();
    let idom = immediate_dominators(body);
    let preds = body.predecessors();
    let pads: HashSet<BlockId> = pad_blocks(body).into_iter().collect();
    let reachable: HashSet<BlockId> = rpo.iter().copied().collect();
    let mut rpo_rank = vec![usize::MAX; body.blocks.len()];
    for (rank, &b) in rpo.iter().enumerate() {
        rpo_rank[b as usize] = rank;
    }
    let (defs, _) = collect_view_defs(body);
    let mut root_of = compute_copy_roots(body, &defs, &idom, &preds);
    let ctx = DedupCtx {
        effects,
        rpo: &rpo,
        rpo_rank: &rpo_rank,
        idom: &idom,
        preds: &preds,
        pads: &pads,
        reachable: &reachable,
    };

    for (start_rank, &start_b) in rpo.iter().enumerate() {
        if pads.contains(&start_b) {
            continue;
        }
        let mut si = 0usize;
        while si < body.blocks[start_b as usize].stmts.len() {
            if stmt_may_mutate_views(body, &body.blocks[start_b as usize].stmts[si], effects) {
                si += 1;
                continue;
            }
            let mut uses = Vec::new();
            stmt_header_uses(&body.locals, &body.blocks[start_b as usize].stmts[si], &mut uses);
            let mut roots = Vec::new();
            for u in uses {
                let r = root_of[u as usize];
                if is_typed_array_local(&body.locals, r) && !roots.contains(&r) {
                    roots.push(r);
                }
            }
            for v in roots {
                if try_dedup_from(body, &ctx, &mut root_of, start_rank, start_b, Some(si), v) {
                    hoisted += 1;
                    break;
                }
            }
            si += 1;
        }
        let mut term_uses = Vec::new();
        term_arg_header_uses(&body.locals, &body.blocks[start_b as usize].term, &mut term_uses);
        if !term_may_mutate_views(body, &body.blocks[start_b as usize].term, effects) {
            term_dest_header_uses(
                &body.locals,
                &body.blocks[start_b as usize].term,
                &mut term_uses,
            );
        }
        let mut roots = Vec::new();
        for u in term_uses {
            let r = root_of[u as usize];
            if is_typed_array_local(&body.locals, r) && !roots.contains(&r) {
                roots.push(r);
            }
        }
        for v in roots {
            if try_dedup_from(body, &ctx, &mut root_of, start_rank, start_b, None, v) {
                hoisted += 1;
            }
        }
    }

    hoisted
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_span::Span;

    fn make_init_body(name: &str, global: &str) -> Body {
        let mut init = Body::new(name.into(), (Ty::Void, Repr::Int));
        init.is_module_init = true;
        let bb = init.new_block();
        init.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Global(global.into()),
                RValue::Use(Operand::Const(Const::Str(0))),
            ),
            Span::default(),
        ));
        init.blocks[bb as usize].term = Term::Return(None);
        init
    }

    fn make_reader(name: &str, global: &str) -> Body {
        let mut reader = Body::new(name.into(), (Ty::Str, Repr::F64));
        let l = reader.new_local(Ty::Str, Repr::F64, None);
        let bb = reader.new_block();
        reader.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(l), RValue::Load(Place::Global(global.into()))),
            Span::default(),
        ));
        reader.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(l))));
        reader
    }

    #[test]
    fn stable_globals_recognizes_single_run_module_init() {
        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let bb = main.new_block();
        main.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Static("ts.init.file.1".into()),
                args: Vec::new(),
            }),
            Span::default(),
        ));
        main.blocks[bb as usize].term = Term::Return(None);

        let init = make_init_body("ts.init.file.1", "g.mod_const");
        let reader = make_reader("read_mod_const", "g.mod_const");

        let facts = Facts::new(&[main, init, reader], HashSet::default());
        assert!(facts.stable_global("g.mod_const"));
    }

    #[test]
    fn stable_globals_rejects_module_init_called_in_loop_twice_or_non_init() {
        // Case 1: called inside a CFG loop in `main`.
        {
            let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
            main.is_entry = true;
            let cond = main.new_local(Ty::Bool, Repr::Int, None);
            let b0 = main.new_block();
            let b1 = main.new_block();
            let b2 = main.new_block();
            main.blocks[b0 as usize].stmts.push(Stmt::new(
                StmtKind::Assign(Place::Local(cond), RValue::Use(Operand::Const(Const::Bool(true)))),
                Span::default(),
            ));
            main.blocks[b0 as usize].term = Term::Goto(b1);
            main.blocks[b1 as usize].stmts.push(Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Static("ts.init.file.1".into()),
                    args: Vec::new(),
                }),
                Span::default(),
            ));
            main.blocks[b1 as usize].term = Term::If {
                cond: Operand::Copy(Place::Local(cond)),
                then: b1,
                else_: b2,
            };
            main.blocks[b2 as usize].term = Term::Return(None);

            let init = make_init_body("ts.init.file.1", "g.looped");
            let reader = make_reader("read_looped", "g.looped");
            let facts = Facts::new(&[main, init, reader], HashSet::default());
            assert!(!facts.stable_global("g.looped"));
        }

        // Case 2: called twice from `main`.
        {
            let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
            main.is_entry = true;
            let bb = main.new_block();
            for _ in 0..2 {
                main.blocks[bb as usize].stmts.push(Stmt::new(
                    StmtKind::Eval(RValue::Call {
                        func: Callee::Static("ts.init.file.1".into()),
                        args: Vec::new(),
                    }),
                    Span::default(),
                ));
            }
            main.blocks[bb as usize].term = Term::Return(None);

            let init = make_init_body("ts.init.file.1", "g.twice");
            let reader = make_reader("read_twice", "g.twice");
            let facts = Facts::new(&[main, init, reader], HashSet::default());
            assert!(!facts.stable_global("g.twice"));
        }

        // Case 3: called from a non-init function as well as `main`.
        {
            let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
            main.is_entry = true;
            let bb = main.new_block();
            main.blocks[bb as usize].stmts.push(Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Static("ts.init.file.1".into()),
                    args: Vec::new(),
                }),
                Span::default(),
            ));
            main.blocks[bb as usize].term = Term::Return(None);

            let mut helper = Body::new("helper".into(), (Ty::Void, Repr::Int));
            let hbb = helper.new_block();
            helper.blocks[hbb as usize].stmts.push(Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Static("ts.init.file.1".into()),
                    args: Vec::new(),
                }),
                Span::default(),
            ));
            helper.blocks[hbb as usize].term = Term::Return(None);

            let init = make_init_body("ts.init.file.1", "g.non_init_caller");
            let reader = make_reader("read_non_init", "g.non_init_caller");
            let facts = Facts::new(&[main, helper, init, reader], HashSet::default());
            assert!(!facts.stable_global("g.non_init_caller"));
        }

        // Case 4: taken as a function value via `RValue::Closure`.
        {
            let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
            main.is_entry = true;
            let f = main.new_local(Ty::Void, Repr::F64, None);
            let bb = main.new_block();
            main.blocks[bb as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Eval(RValue::Call {
                        func: Callee::Static("ts.init.file.1".into()),
                        args: Vec::new(),
                    }),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(f),
                        RValue::Closure {
                            func: "ts.init.file.1".into(),
                            env: Vec::new(),
                            env_shape: 0,
                            kind: ClosureKind::Static,
                            function_kind: crate::ty::FunctionKind::Arrow,
                        },
                    ),
                    Span::default(),
                ),
            ]);
            main.blocks[bb as usize].term = Term::Return(None);

            let init = make_init_body("ts.init.file.1", "g.taken");
            let reader = make_reader("read_taken", "g.taken");
            let facts = Facts::new(&[main, init, reader], HashSet::default());
            assert!(!facts.stable_global("g.taken"));
        }
    }

    #[test]
    fn hoist_stable_loads_does_not_hoist_above_write_in_module_init() {
        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let bb = main.new_block();
        main.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Eval(RValue::Call {
                func: Callee::Static("ts.init.file.1".into()),
                args: Vec::new(),
            }),
            Span::default(),
        ));
        main.blocks[bb as usize].term = Term::Return(None);

        let mut init = Body::new("ts.init.file.1".into(), (Ty::Void, Repr::Int));
        init.is_module_init = true;
        let tmp = init.new_local(Ty::Str, Repr::F64, None);
        let ibb = init.new_block();
        init.blocks[ibb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("g.self_read".into()),
                    RValue::Use(Operand::Const(Const::Str(0))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(tmp),
                    RValue::Load(Place::Global("g.self_read".into())),
                ),
                Span::default(),
            ),
        ]);
        init.blocks[ibb as usize].term = Term::Return(None);

        let facts = Facts::new(&[main, init.clone()], HashSet::default());
        assert!(facts.stable_global("g.self_read"));
        let replaced = hoist_stable_loads(&mut init, &facts);
        assert_eq!(replaced, 0);
        // First statement must still be the global write, not a hoisted load.
        assert!(matches!(
            &init.blocks[0].stmts[0].kind,
            StmtKind::Assign(Place::Global(g), _) if g == "g.self_read"
        ));
    }

    #[test]
    fn hoist_stable_loads_in_loops_shares_one_temp_across_unswitched_loops_stmt_write() {
        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let cond = main.new_local(Ty::Bool, Repr::Int, None);
        let shared = main.new_local(Ty::Str, Repr::F64, None);

        let b_entry = main.new_block();
        let b_slow = main.new_block();
        let b_fast = main.new_block();
        let b_exit = main.new_block();

        main.blocks[b_entry as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("g.shared".into()),
                    RValue::Use(Operand::Const(Const::Str(0))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(cond), RValue::Use(Operand::Const(Const::Bool(true)))),
                Span::default(),
            ),
        ]);
        main.blocks[b_entry as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(cond)),
            then: b_fast,
            else_: b_slow,
        };
        for b in [b_slow, b_fast] {
            main.blocks[b as usize].stmts.push(Stmt::new(
                StmtKind::Assign(Place::Local(shared), RValue::Load(Place::Global("g.shared".into()))),
                Span::default(),
            ));
            main.blocks[b as usize].term = Term::If {
                cond: Operand::Copy(Place::Local(cond)),
                then: b,
                else_: b_exit,
            };
        }
        main.blocks[b_exit as usize].term = Term::Return(None);

        let facts = Facts::new(std::slice::from_ref(&main), HashSet::default());
        assert!(facts.stable_global("g.shared"));
        let orig_blocks = main.blocks.len();
        let replaced = hoist_stable_loads(&mut main, &facts);
        assert_eq!(replaced, 2);
        // No extra preheader blocks needed for a Stmt write.
        assert_eq!(main.blocks.len(), orig_blocks);

        // Hoisted load is placed right after the global write at b_entry[1].
        let hoisted_local = match &main.blocks[b_entry as usize].stmts[1].kind {
            StmtKind::Assign(Place::Local(h), RValue::Load(Place::Global(g))) if g == "g.shared" => *h,
            other => panic!("expected hoisted load right after write, got {other:?}"),
        };
        // Both unswitched loops copy the exact same shared temp local.
        for b in [b_slow, b_fast] {
            assert!(matches!(
                &main.blocks[b as usize].stmts[0].kind,
                StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Copy(Place::Local(src))))
                    if *l == shared && *src == hoisted_local
            ));
        }
    }

    #[test]
    fn hoist_stable_loads_in_loops_shares_one_temp_for_call_write_and_splits_header_ret() {
        // Case 1: Call write with unique ret block dominating two unswitched loops.
        {
            let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
            main.is_entry = true;
            let cond = main.new_local(Ty::Bool, Repr::Int, None);
            let shared = main.new_local(Ty::Str, Repr::F64, None);

            let b_entry = main.new_block();
            let b_ret = main.new_block();
            let b_slow = main.new_block();
            let b_fast = main.new_block();
            let b_exit = main.new_block();

            main.blocks[b_entry as usize].term = Term::Call {
                func: Callee::Static("make_str".into()),
                args: Vec::new(),
                dest: Some(Place::Global("g.call".into())),
                ret: b_ret,
                unwind: None,
            };
            main.blocks[b_ret as usize].stmts.push(Stmt::new(
                StmtKind::Assign(Place::Local(cond), RValue::Use(Operand::Const(Const::Bool(true)))),
                Span::default(),
            ));
            main.blocks[b_ret as usize].term = Term::If {
                cond: Operand::Copy(Place::Local(cond)),
                then: b_fast,
                else_: b_slow,
            };
            for b in [b_slow, b_fast] {
                main.blocks[b as usize].stmts.push(Stmt::new(
                    StmtKind::Assign(
                        Place::Local(shared),
                        RValue::Load(Place::Global("g.call".into())),
                    ),
                    Span::default(),
                ));
                main.blocks[b as usize].term = Term::If {
                    cond: Operand::Copy(Place::Local(cond)),
                    then: b,
                    else_: b_exit,
                };
            }
            main.blocks[b_exit as usize].term = Term::Return(None);

            let facts = Facts::new(std::slice::from_ref(&main), HashSet::default());
            assert!(facts.stable_global("g.call"));
            let orig_blocks = main.blocks.len();
            let replaced = hoist_stable_loads(&mut main, &facts);
            assert_eq!(replaced, 2);
            assert_eq!(main.blocks.len(), orig_blocks);

            let hoisted_local = match &main.blocks[b_ret as usize].stmts[0].kind {
                StmtKind::Assign(Place::Local(h), RValue::Load(Place::Global(g))) if g == "g.call" => *h,
                other => panic!("expected hoisted load at start of ret, got {other:?}"),
            };
            for b in [b_slow, b_fast] {
                assert!(matches!(
                    &main.blocks[b as usize].stmts[0].kind,
                    StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Copy(Place::Local(src))))
                        if *l == shared && *src == hoisted_local
                ));
            }
        }

        // Case 2: Call write whose ret target IS the loop header -> splits wb -> split -> ret.
        {
            let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
            main.is_entry = true;
            let cond = main.new_local(Ty::Bool, Repr::Int, None);
            let shared = main.new_local(Ty::Str, Repr::F64, None);

            let b_entry = main.new_block();
            let b_loop = main.new_block();
            let b_exit = main.new_block();

            main.blocks[b_entry as usize].stmts.push(Stmt::new(
                StmtKind::Assign(Place::Local(cond), RValue::Use(Operand::Const(Const::Bool(true)))),
                Span::default(),
            ));
            main.blocks[b_entry as usize].term = Term::Call {
                func: Callee::Static("make_str".into()),
                args: Vec::new(),
                dest: Some(Place::Global("g.header_ret".into())),
                ret: b_loop,
                unwind: None,
            };
            main.blocks[b_loop as usize].stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(shared),
                    RValue::Load(Place::Global("g.header_ret".into())),
                ),
                Span::default(),
            ));
            main.blocks[b_loop as usize].term = Term::If {
                cond: Operand::Copy(Place::Local(cond)),
                then: b_loop,
                else_: b_exit,
            };
            main.blocks[b_exit as usize].term = Term::Return(None);

            let facts = Facts::new(std::slice::from_ref(&main), HashSet::default());
            assert!(facts.stable_global("g.header_ret"));
            let replaced = hoist_stable_loads(&mut main, &facts);
            assert_eq!(replaced, 1);

            let split = match main.blocks[b_entry as usize].term {
                Term::Call { ret, .. } => ret,
                _ => panic!("expected Call terminator"),
            };
            assert_ne!(split, b_loop, "must split wb -> loop_header edge");
            assert!(matches!(main.blocks[split as usize].term, Term::Goto(t) if t == b_loop));
            let hoisted_local = match &main.blocks[split as usize].stmts[0].kind {
                StmtKind::Assign(Place::Local(h), RValue::Load(Place::Global(g)))
                    if g == "g.header_ret" =>
                {
                    *h
                }
                other => panic!("expected hoisted load in split block, got {other:?}"),
            };
            assert!(matches!(
                &main.blocks[b_loop as usize].stmts[0].kind,
                StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Copy(Place::Local(src))))
                    if *l == shared && *src == hoisted_local
            ));
        }
    }
}
