//! Whole-program facts about module bindings and fields.
//!
//! Tracks whether a binding or field is ever assigned again, and whether an
//! array it holds still holds every element it was given. Counting borrows
//! from what never changes, and the emitter folds a length and drops a null
//! test from it.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::mir::*;
use crate::ty::{Repr, Ty};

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

fn stable_globals(bodies: &[Body]) -> HashSet<String> {
    let mut writes: HashMap<String, u32> = HashMap::default();
    let mut at_init: HashSet<String> = HashSet::default();
    for body in bodies {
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
        let init = body.name == "main" || body.is_worker;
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
        || body.is_worker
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
