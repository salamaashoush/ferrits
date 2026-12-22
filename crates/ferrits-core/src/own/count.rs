//! Counting over the MIR: which locals hold a reference of their own, and
//! where each reference is taken and let go.
//!
//! Every counted local is one of two kinds. An **owned** local holds a
//! reference while it is live: a consuming use that is its last moves the
//! reference on, any other consuming use takes one more, and where it dies
//! it lets go. That is Perceus, from Reinking, Xie, de Moura and Leijen.
//!
//! A **borrowed** local holds none, because what it was read out of keeps the
//! value alive for as long as it is read. One rule decides it, and it is the
//! derived borrow of Lean's `ExplicitRC`, Nim's cursor and Lobster's L-value
//! borrow with Rust's notion of a conflict: every definition reads a value out
//! of a source, the source's base is kept alive across every read, and at no
//! point where the local is live does anything overwrite or take away what
//! the source holds. A local the rule refuses is owned instead, taking a
//! reference where it is defined, so the program means the same either way
//! and only the cost moves. `docs/plans/memory.md` has the design.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::mir::*;
use crate::own::effects::{Effect, Effects, ElemKey, FieldKey};
use crate::own::table::runtime_counts;
use crate::ty::{Repr, Ty};

pub struct Report {
    pub dups: usize,
    pub drops: usize,
    /// Increment and release pairs a block gave back before anything could
    /// look at the count, removed after placement.
    pub cancelled: usize,
    /// A frame object the planner trusted went to the heap, so what it
    /// sealed on that promise no longer holds.
    pub broke_trust: bool,
}

/// What every container slot holds, so a store can release what it
/// replaces, and the whole-program facts the borrow rule reads.
pub struct Program {
    class: HashMap<String, Vec<Ty>>,
    shape: Vec<Vec<Ty>>,
    env: Vec<Vec<(Ty, bool)>>,
    frame: Vec<Vec<(Ty, bool)>>,
    global: HashMap<String, Ty>,
    pub facts: crate::facts::Facts,
    pub effects: Effects,
    /// The bodies that answer a borrow of one of their parameters rather
    /// than a reference of their own: which parameter, and what in it the
    /// answer was read from.
    answers: HashMap<String, (u32, Loc)>,
    /// Direct-only callees that take specific counted parameters owned (+1)
    /// rather than borrowed (+0), following Lean's borrow inference.
    owned_params: HashMap<String, Vec<bool>>,
}

impl Program {
    pub fn param_owned(&self, name: &str, idx: usize) -> bool {
        self.owned_params
            .get(name.trim_start_matches('@'))
            .and_then(|v| v.get(idx))
            .copied()
            .unwrap_or(false)
    }

    fn callee_owned_mask(&self, func: &Callee) -> Option<&[bool]> {
        let Callee::Static(n) = func else { return None };
        self.owned_params.get(n.trim_start_matches('@')).map(Vec::as_slice)
    }

    /// Prepare a body once in-place before `infer_answers`,
    /// `infer_owned_params`, and `count_prepared`.
    pub fn prepare_body(&self, body: &mut Body) -> bool {
        read_before_handing_over(body);
        materialize_slot_copies(body, self);
        let broke = crate::own::frames::mark(body);
        crate::own::region::sink(body);
        crate::own::region::spread(body);
        mark_borrowed_stack_ifaces(body);
        broke
    }

    /// Infer which parameters of direct-only bodies should be passed owned (+1).
    ///
    /// Expects `bodies` to already be prepared via `prepare_body`.
    /// A counted parameter becomes owned only when every non-throwing path of
    /// the body consumes it at its **last use** (so the callee actually moves
    /// the reference into its destination rather than duping and later dropping
    /// it). Parameters lent back via `self.answers` and method receivers (`this`)
    /// stay borrowed.
    pub fn infer_owned_params(&mut self, bodies: &[Body], indirect: &HashSet<String>) {
        let mut candidates: Vec<&Body> = bodies
            .iter()
            .filter(|b| owned_param_candidate(b, indirect))
            .collect();
        if candidates.is_empty() {
            return;
        }
        // Largest bodies first so dynamic work-stealing never hits a straggler tail.
        candidates.sort_unstable_by(|a, b| {
            b.blocks.len().cmp(&a.blocks.len()).then_with(|| a.name.cmp(&b.name))
        });
        let threads = if candidates.len() >= 64 {
            let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
            (candidates.len() / 32).min(cores).clamp(1, 24)
        } else {
            1
        };
        let compute_elig = |b: &Body| -> (Vec<bool>, Vec<Bits>) {
            let borrowed_ret = self.answers.get(&b.name).map(|(k, _)| *k as usize);
            let is_method = b.self_class.is_some();
            let elig: Vec<bool> = b
                .params
                .iter()
                .enumerate()
                .map(|(k, &p)| {
                    let d = &b.locals[p as usize];
                    counted(b, p)
                        && !d.borrowed
                        && d.region.is_none()
                        && !d.on_stack
                        && !d.cell
                        && borrowed_ret != Some(k)
                        // Callers almost always keep `this` alive across method/ctor calls.
                        && !(is_method && k == 0)
                })
                .collect();
            let lo = if elig.iter().any(|&e| e)
                && b.blocks.len().saturating_mul(b.locals.len().div_ceil(64)) <= MAX_DENSE_BODY_WORDS
            {
                let empty_keeps = vec![Vec::new(); b.locals.len()];
                liveness(b, &empty_keeps).1
            } else {
                Vec::new()
            };
            (elig, lo)
        };
        let (eligible, live_outs): (Vec<Vec<bool>>, Vec<Vec<Bits>>) = if threads <= 1 {
            candidates.iter().map(|b| compute_elig(b)).unzip()
        } else {
            let next_idx = std::sync::atomic::AtomicUsize::new(0);
            let next_idx_ref = &next_idx;
            let cands_ref = &candidates;
            let f = &compute_elig;
            let native_classes = crate::own::table::native_classes_handle();
            type EligItem = (usize, Vec<bool>, Vec<Bits>);
            let parts: Vec<Vec<EligItem>> = std::thread::scope(|s| {
                let handles: Vec<_> = std::iter::repeat_with(|| {
                    let nc = std::sync::Arc::clone(&native_classes);
                    s.spawn(move || {
                        crate::own::table::with_native_classes(nc, || {
                            let mut local = Vec::new();
                            loop {
                                let idx = next_idx_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                if idx >= cands_ref.len() {
                                    break;
                                }
                                let (e, l) = f(cands_ref[idx]);
                                local.push((idx, e, l));
                            }
                            local
                        })
                    })
                })
                .take(threads)
                .collect();
                handles.into_iter().map(|h| h.join().expect("owned_params init worker panicked")).collect()
            });
            let mut el = vec![Vec::new(); candidates.len()];
            let mut lo = vec![Vec::new(); candidates.len()];
            for part in parts {
                for (idx, e, l) in part {
                    el[idx] = e;
                    lo[idx] = l;
                }
            }
            (el, lo)
        };
        for _ in 0..8 {
            let mut changed = false;
            let mut next = self.owned_params.clone();
            if threads <= 1 {
                for (idx, b) in candidates.iter().enumerate() {
                    if !eligible[idx].iter().any(|&e| e) {
                        continue;
                    }
                    let returns_consume = !self.answers.contains_key(&b.name);
                    let must = must_consumed_at_entry(b, returns_consume, self, &live_outs[idx]);
                    let mask: Vec<bool> = b
                        .params
                        .iter()
                        .enumerate()
                        .map(|(k, &p)| eligible[idx][k] && must.get(p))
                        .collect();
                    if mask.iter().any(|&v| v) && next.get(&b.name) != Some(&mask) {
                        next.insert(b.name.clone(), mask);
                        changed = true;
                    }
                }
            } else {
                let next_idx = std::sync::atomic::AtomicUsize::new(0);
                let next_idx_ref = &next_idx;
                let this: &Program = self;
                let cands_ref = &candidates;
                let elig_ref = &eligible;
                let lo_ref = &live_outs;
                let native_classes = crate::own::table::native_classes_handle();
                let updates: Vec<Vec<(String, Vec<bool>)>> = std::thread::scope(|s| {
                    let handles: Vec<_> = std::iter::repeat_with(|| {
                        let nc = std::sync::Arc::clone(&native_classes);
                        s.spawn(move || {
                            crate::own::table::with_native_classes(nc, || {
                                let mut local = Vec::new();
                                loop {
                                    let idx = next_idx_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    if idx >= cands_ref.len() {
                                        break;
                                    }
                                    if !elig_ref[idx].iter().any(|&e| e) {
                                        continue;
                                    }
                                    let b = cands_ref[idx];
                                    let returns_consume = !this.answers.contains_key(&b.name);
                                    let must = must_consumed_at_entry(b, returns_consume, this, &lo_ref[idx]);
                                    let mask: Vec<bool> = b
                                        .params
                                        .iter()
                                        .enumerate()
                                        .map(|(k, &p)| elig_ref[idx][k] && must.get(p))
                                        .collect();
                                    if mask.iter().any(|&v| v) {
                                        local.push((b.name.clone(), mask));
                                    }
                                }
                                local
                            })
                        })
                    })
                    .take(threads)
                    .collect();
                    handles.into_iter().map(|h| h.join().expect("owned_params fixpt worker panicked")).collect()
                });
                for chunk in updates {
                    for (name, mask) in chunk {
                        if next.get(&name) != Some(&mask) {
                            next.insert(name, mask);
                            changed = true;
                        }
                    }
                }
            }
            self.owned_params = next;
            if !changed {
                break;
            }
        }
    }
    /// The definition a call's answer is where its callee answers a borrow:
    /// a read of the argument it was read from, or nothing the rule can name
    /// where that argument is not a local, which the caller then owns.
    fn borrow_answer(&self, func: &Callee, args: &[Operand]) -> Option<Def> {
        let Callee::Static(n) = func else { return None };
        let (k, loc) = self.answers.get(n.trim_start_matches('@'))?;
        Some(match args.get(*k as usize) {
            Some(Operand::Copy(Place::Local(a))) if *loc == Loc::Identity => Def::Copy(*a),
            Some(Operand::Copy(Place::Local(a))) => Def::Read(Some(*a), loc.clone()),
            _ => Def::Other,
        })
    }

    fn answers_borrow(&self, rv: &RValue) -> bool {
        matches!(rv, RValue::Call { func, args } if self.borrow_answer(func, args).is_some())
    }

    /// Which bodies answer a borrow of a parameter, solved over the call
    /// graph from nothing proved: a body answering what another such body
    /// answered qualifies once that one does. A body reached other than by
    /// name keeps the entry convention, a reference of its own.
    ///
    /// Expects `bodies` to already be prepared via `prepare_body`.
    pub fn infer_answers(&mut self, bodies: &[Body], indirect: &HashSet<String>) {
        let mut candidates: Vec<&Body> = bodies
            .iter()
            .filter(|b| answer_candidate(b, indirect))
            .collect();
        if candidates.is_empty() {
            return;
        }
        candidates.sort_unstable_by(|a, b| {
            b.blocks.len().cmp(&a.blocks.len()).then_with(|| a.name.cmp(&b.name))
        });
        let threads = if candidates.len() >= 64 {
            let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
            (candidates.len() / 32).min(cores).clamp(1, 24)
        } else {
            1
        };
        for _ in 0..8 {
            let next: HashMap<String, (u32, Loc)> = if threads <= 1 {
                candidates
                    .iter()
                    .filter_map(|b| self.answer_of(b).map(|a| (b.name.clone(), a)))
                    .collect()
            } else {
                let next_idx = std::sync::atomic::AtomicUsize::new(0);
                let next_idx_ref = &next_idx;
                let this: &Program = self;
                let cands_ref = &candidates;
                let native_classes = crate::own::table::native_classes_handle();
                let parts: Vec<Vec<(String, (u32, Loc))>> = std::thread::scope(|s| {
                    let handles: Vec<_> = std::iter::repeat_with(|| {
                        let nc = std::sync::Arc::clone(&native_classes);
                        s.spawn(move || {
                            crate::own::table::with_native_classes(nc, || {
                                let mut local = Vec::new();
                                loop {
                                    let idx = next_idx_ref.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                                    if idx >= cands_ref.len() {
                                        break;
                                    }
                                    let b = cands_ref[idx];
                                    if let Some(a) = this.answer_of(b) {
                                        local.push((b.name.clone(), a));
                                    }
                                }
                                local
                            })
                        })
                    })
                    .take(threads)
                    .collect();
                    handles.into_iter().map(|h| h.join().expect("answers worker panicked")).collect()
                });
                let mut map = HashMap::default();
                for part in parts {
                    map.extend(part);
                }
                map
            };
            if next == self.answers {
                return;
            }
            self.answers = next;
        }
        self.answers.clear();
    }

    /// The parameter every return of this body is a borrow of, and what in
    /// it, under the borrow rule with its returns taken as reads.
    fn answer_of(&self, body: &Body) -> Option<(u32, Loc)> {
        let cx = Ctx::new(body, self, true);
        let defs = defs(&cx);
        let plan = settle(&cx);
        let mut found: Option<(u32, Loc)> = None;
        for blk in &body.blocks {
            let (k, loc) = match &blk.term {
                Term::Return(Some(Operand::Const(Const::Null | Const::Undef | Const::Str(_)))) => continue,
                Term::Return(Some(Operand::Copy(Place::Local(x)))) => {
                    root_of(body, &plan, &defs, *x, &mut HashSet::default())?
                }
                Term::Return(_) => return None,
                _ => continue,
            };
            found = match found {
                None => Some((k, loc)),
                Some((j, _)) if j != k => return None,
                Some((j, l)) => Some((j, if l == loc { l } else { Loc::Opaque })),
            };
        }
        found
    }

    pub fn new(
        a: &crate::infer::Analysis,
        envs: &[Vec<EnvSlot>],
        frames: &[Vec<FrameSlot>],
        globals: &[(String, Ty)],
        bodies: &[Body],
        witnesses: &std::collections::BTreeMap<String, WitnessTable>,
        mutable_fields: HashSet<(String, u32)>,
    ) -> Program {
        let (facts, effects) = if bodies.len() >= 128 {
            let native_classes = crate::own::table::native_classes_handle();
            std::thread::scope(|s| {
                let hf = s.spawn(move || {
                    crate::own::table::with_native_classes(native_classes, || {
                        crate::facts::Facts::new(bodies, mutable_fields)
                    })
                });
                let effects = Effects::compute(a, bodies, witnesses);
                let facts = hf.join().expect("Facts::new worker panicked");
                (facts, effects)
            })
        } else {
            (crate::facts::Facts::new(bodies, mutable_fields), Effects::compute(a, bodies, witnesses))
        };
        Program {
            facts,
            effects,
            class: a
                .classes
                .iter()
                .map(|(n, i)| {
                    let mut slots: Vec<Ty> = i.fields.iter().map(|f| f.ty.clone()).collect();
                    if let Some(rest) = crate::infer::class_rest_slot(a, n) {
                        slots.resize(rest as usize, Ty::Num);
                        slots.push(crate::infer::rest_ty());
                    }
                    (n.clone(), slots)
                })
                .collect(),
            shape: a
                .shapes
                .iter()
                .enumerate()
                .map(|(i, sh)| {
                    let mut slots: Vec<Ty> = sh.fields.iter().map(|f| f.ty.clone()).collect();
                    // The record of what the type does not declare is a
                    // counted slot like a field, past words that are not.
                    if let Some(rest) = crate::infer::shape_rest_slot(a, i as u32) {
                        slots.resize(rest as usize, Ty::Num);
                        slots.push(crate::infer::rest_ty());
                    }
                    slots
                })
                .collect(),
            env: envs.iter().map(|fs| fs.iter().map(|f| (f.ty.clone(), f.cell)).collect()).collect(),
            frame: frames.iter().map(|fs| fs.iter().map(|f| (f.ty.clone(), f.cell)).collect()).collect(),
            global: globals.iter().cloned().collect(),
            answers: HashMap::default(),
            owned_params: HashMap::default(),
        }
    }

    /// What a store into this place overwrites, where that is a counted value
    /// this pass releases. A slot a helper handed back is the helper's
    /// business: `ts_map_insert` releases what it replaces itself, and
    /// `ts_array_push_slot` hands back a slot that was never anything.
    fn overwritten(&self, body: &Body, place: &Place) -> Option<(Ty, bool)> {
        let plain = |t: &Ty| runtime_counts(t).then(|| (t.clone(), false));
        match place {
            Place::Local(_) => None,
            Place::Field { index, owner, .. } => {
                let i = *index as usize;
                match owner {
                    FieldOwner::Class(c) => self.class.get(c).and_then(|f| f.get(i)).and_then(plain),
                    FieldOwner::Shape(s) | FieldOwner::Tuple(s) => {
                        self.shape.get(*s as usize).and_then(|f| f.get(i)).and_then(plain)
                    }
                    FieldOwner::Env(e) => slot_of(&self.env, *e, i),
                    FieldOwner::Frame(f) => slot_of(&self.frame, *f, i),
                    // A union's members are their own layouts, a sum's member
                    // is the whole cell, a closure's words are written once
                    // where it is built, and a cell is stored as `Place::Cell`.
                    FieldOwner::Union(_)
                    | FieldOwner::Sum(_)
                    | FieldOwner::Unknown
                    | FieldOwner::Closure
                    | FieldOwner::Cell(_) => None,
                }
            }
            Place::Index { base, .. } => match body.ty_of(*base).inner() {
                Ty::Array(elem) => plain(elem),
                _ => None,
            },
            Place::Cell(l) => {
                let d = &body.locals[*l as usize];
                if !d.cell {
                    return None;
                }
                plain(&d.ty)
            }
            Place::Global(name) => self.global.get(name).and_then(plain),
        }
    }

    fn overwrites_a_counted_slot(&self, body: &Body) -> bool {
        body.blocks.iter().any(|blk| {
            blk.stmts.iter().any(|st| match &st.kind {
                StmtKind::Assign(place, _) => {
                    !matches!(place, Place::Local(_)) && self.overwritten(body, place).is_some()
                }
                _ => false,
            })
        })
    }
}

fn slot_of(table: &[Vec<(Ty, bool)>], i: u32, index: usize) -> Option<(Ty, bool)> {
    let (ty, cell) = table.get(i as usize)?.get(index)?;
    if !*cell && !runtime_counts(ty) {
        return None;
    }
    Some((ty.clone(), *cell))
}

/// Whether this pass places operations for a local at all: a cell is an
/// allocation whatever it holds, a slot a helper handed back points inside
/// something else, and anything else is counted by its type.
fn counted(body: &Body, l: LocalId) -> bool {
    let d = &body.locals[l as usize];
    if d.cell {
        return true;
    }
    if d.boxed {
        return false;
    }
    rc_managed(&d.ty) && runtime_counts(&d.ty)
}

/// A pointer put under a tag: the sum's word is the operand's own pointer,
/// the same allocation under another type. Not a `bigint`, which the slot
/// takes in its heap form, and not a moved operand, whose reference the sum
/// takes over.
fn sum_view<'r>(body: &Body, rv: &'r RValue) -> Option<&'r Operand> {
    let RValue::SumNew { slot: crate::ty::SumSlot::Ptr, value: value @ Operand::Copy(_), .. } = rv else { return None };
    let l = value.local()?;
    (!matches!(body.ty_of(l).inner(), Ty::BigInt)).then_some(value)
}

/// Whether an rvalue's result arrives with a reference of its own. The
/// runtime's convention: a helper borrows its arguments and answers a value
/// its caller owns. A read out of a place, a view and a re-tag are borrowed.
fn produces_owned(body: &Body, rv: &RValue) -> bool {
    if sum_view(body, rv).is_some() {
        return false;
    }
    match rv {
        RValue::Call { .. }
        | RValue::New { .. }
        | RValue::NativeNew { .. }
        | RValue::Array { .. }
        | RValue::Object { .. }
        | RValue::Tuple { .. }
        | RValue::Closure { .. }
        | RValue::NewCell(_)
        | RValue::Box(..)
        | RValue::SumNew { .. }
        | RValue::IfaceNew { .. }
        | RValue::ViewOf { .. }
        | RValue::Recast { .. }
        // A family's function comes counted, whether its slot held one or
        // this made it.
        | RValue::Member { .. } => true,
        RValue::Binary(op, ..) => *op == BinOp::Concat,
        RValue::ConcatN(_) | RValue::AppendN(_) => true,
        RValue::Use(o) => o.is_move(),
        RValue::SumRetag { value, .. } => value.is_move(),
        // A promise and a generator hand the reader a reference of its own,
        // because the bits are an integer nothing in the graph sees through.
        RValue::FromBits(..) => true,
        // What a conversion out of a handle builds is fresh.
        RValue::NapiFrom(_) => true,
        RValue::UnionTag { .. }
        | RValue::FfiPool(_)
        | RValue::NapiInto(_)
        | RValue::NapiCall(_)
        | RValue::NapiNew(_)
        | RValue::NapiExports(_)
        | RValue::Load(_)
        | RValue::Len(_)
        | RValue::Unary(..)
        | RValue::Cast { .. }
        | RValue::Integer { .. }
        | RValue::IsInstance { .. }
        | RValue::IsExactClass { .. }
        | RValue::SumTag(_)
        | RValue::SumGet { .. }
        | RValue::UnionIndex(_)
        | RValue::DescIs { .. }
        | RValue::DescWord(_)
        | RValue::DescId(_)
        | RValue::IfaceIdentity(_)
        | RValue::Unbox(..)
        | RValue::ToBits(_) => false,
    }
}

/// Where a borrowed value was read from: what the location holds, which is
/// what a conflicting write would replace.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Loc {
    /// The base itself: only reassigning it ends the borrow.
    Identity,
    /// A location nothing writes while the program runs.
    Frozen,
    /// A field only constructors write: a store to it in this body changes
    /// it, a call cannot.
    BuiltField(FieldKey),
    Field(FieldKey),
    Elements(ElemKey),
    MapValues(ElemKey),
    /// A module binding that may be assigned again.
    Global,
    /// A captured variable's cell, which any closure may assign.
    Cell,
    /// Anything a store or a call could change.
    Opaque,
}

/// One definition of a counted local, as the borrow rule reads it.
#[derive(Clone, Debug)]
enum Def {
    Owned,
    Persistent,
    Copy(LocalId),
    Read(Option<LocalId>, Loc),
    /// A value borrowed from somewhere the rule cannot name.
    Other,
}

struct Ctx<'a> {
    body: &'a Body,
    program: &'a Program,
    /// This body's own returns hand back a borrow rather than a reference.
    answers_borrow: bool,
    /// Cached once per body: whether any statement writes an `Env` field.
    writes_env: bool,
}

impl<'a> Ctx<'a> {
    fn new(body: &'a Body, program: &'a Program, answers_borrow: bool) -> Self {
        let writes_env = body.env_shape.is_some()
            && body.blocks.iter().any(|blk| {
                blk.stmts.iter().any(|st| matches!(&st.kind, StmtKind::Assign(Place::Field { owner: FieldOwner::Env(_), .. }, _)))
            });
        Self { body, program, answers_borrow, writes_env }
    }
    fn field_loc(&self, owner: &FieldOwner, index: u32) -> Loc {
        match owner {
            // Written by no body but a constructor's own, so no call can
            // change it; a store to it here, the constructor's own or one
            // inlined, still does.
            FieldOwner::Class(c) if self.program.facts.frozen_field(c, index) => {
                Loc::BuiltField(self.program.effects.field_key(owner, index))
            }
            FieldOwner::Class(_) | FieldOwner::Shape(_) | FieldOwner::Tuple(_) => {
                Loc::Field(self.program.effects.field_key(owner, index))
            }
            FieldOwner::Env(_) if self.body.env_borrowed => Loc::Frozen,
            // A captured value is written where the closure is made, and a
            // static a class keeps in its environment where it is assigned;
            // both are field writes the summaries record by index.
            FieldOwner::Env(_) => Loc::Field(self.program.effects.field_key(owner, index)),
            _ => Loc::Opaque,
        }
    }

    /// Whether a read of this field is a read of the body's own environment
    /// while the body runs: whoever calls a closure holds it for the whole
    /// call, so what it captured stays where it is unless the body itself
    /// stores into an environment. A coroutine's frame outlives the call and
    /// is not this.
    fn own_env(&self, base: LocalId, owner: &FieldOwner) -> bool {
        let body = self.body;
        matches!(owner, FieldOwner::Env(_))
            && body.env_shape.is_some()
            && body.coroutine.is_none()
            && !body.is_async
            && body.params.first() == Some(&base)
            && !self.writes_env
    }

    fn read_of(&self, p: &Place) -> Def {
        let body = self.body;
        match p {
            Place::Local(m) => Def::Copy(*m),
            Place::Field { base, owner, .. } if self.own_env(*base, owner) => Def::Read(Some(*base), Loc::Frozen),
            Place::Field { base, index, owner } => Def::Read(Some(*base), self.field_loc(owner, *index)),
            Place::Index { base, .. } => {
                let d = &body.locals[*base as usize];
                let loc = match body.ty_of(*base).inner() {
                    _ if d.frozen_of.is_some() => Loc::Frozen,
                    Ty::Array(e) => Loc::Elements(self.program.effects.elem_key(e)),
                    _ => Loc::Opaque,
                };
                Def::Read(Some(*base), loc)
            }
            Place::Cell(c) => {
                let d = &body.locals[*c as usize];
                if d.cell {
                    return Def::Read(Some(*c), Loc::Cell);
                }
                let loc = match d.borrows.map(|m| body.ty_of(m).inner()) {
                    Some(Ty::Map(_, v) | Ty::Dict(v)) => Loc::MapValues(self.program.effects.elem_key(v)),
                    Some(Ty::Array(e)) => Loc::Elements(self.program.effects.elem_key(e)),
                    _ => Loc::Opaque,
                };
                Def::Read(Some(*c), loc)
            }
            Place::Global(g) => {
                Def::Read(None, if self.program.facts.stable_global(g) { Loc::Frozen } else { Loc::Global })
            }
        }
    }

    fn view(&self, o: &Operand) -> Def {
        match o.place() {
            Some(p) => self.read_of(p),
            None => Def::Persistent,
        }
    }

    fn def_of(&self, rv: &RValue) -> Def {
        if let Some(o) = sum_view(self.body, rv) {
            return self.view(o);
        }
        match rv {
            // `null`, the absent pointer and a literal string are constants
            // whose count never moves. Any other constant is taken as given.
            RValue::Use(Operand::Const(Const::Null | Const::Undef | Const::Str(_))) | RValue::UnionTag { .. } => {
                Def::Persistent
            }
            RValue::Use(Operand::Const(_)) => Def::Other,
            RValue::Use(Operand::Copy(p)) | RValue::Load(p) => self.read_of(p),
            RValue::SumGet { value, .. }
            | RValue::SumRetag { value, .. }
            | RValue::IfaceIdentity(value)
            | RValue::Unbox(value, _) => self.view(value),
            RValue::Call { func, args } if self.program.borrow_answer(func, args).is_some() => {
                self.program.borrow_answer(func, args).expect("tested above")
            }
            _ if produces_owned(self.body, rv) => Def::Owned,
            _ => Def::Other,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// Not counted here: a number, a slot a helper handed back.
    Off,
    Owned,
    Borrowed,
}

/// A set of local indices: dense bitset for normal bodies, sorted sparse
/// vector for very large bodies where `blocks * locals` would otherwise blow
/// memory.
#[derive(Clone, PartialEq, Eq)]
enum Bits {
    Dense(Vec<u64>),
    Sparse(Vec<u32>),
}

const MAX_DENSE_BODY_WORDS: usize = 131_072; // 1 MiB per Vec<Bits>

impl Bits {
    fn new(n: usize) -> Bits {
        Bits::Dense(vec![0; n.div_ceil(64)])
    }
    fn for_body(nb: usize, n: usize) -> Bits {
        if nb.saturating_mul(n.div_ceil(64)) > MAX_DENSE_BODY_WORDS {
            Bits::Sparse(Vec::new())
        } else {
            Bits::new(n)
        }
    }
    fn resize_for(&mut self, n: usize) {
        if let Bits::Dense(v) = self {
            v.resize(n.div_ceil(64), 0);
        }
    }
    fn get(&self, i: u32) -> bool {
        match self {
            Bits::Dense(v) => {
                let w = (i / 64) as usize;
                w < v.len() && (v[w] >> (i % 64)) & 1 != 0
            }
            Bits::Sparse(v) => v.binary_search(&i).is_ok(),
        }
    }
    fn set(&mut self, i: u32) {
        match self {
            Bits::Dense(v) => {
                let w = (i / 64) as usize;
                if w >= v.len() {
                    v.resize(w + 1, 0);
                }
                v[w] |= 1 << (i % 64);
            }
            Bits::Sparse(v) => {
                if let Err(pos) = v.binary_search(&i) {
                    v.insert(pos, i);
                }
            }
        }
    }
    fn clear(&mut self, i: u32) {
        match self {
            Bits::Dense(v) => {
                let w = (i / 64) as usize;
                if w < v.len() {
                    v[w] &= !(1 << (i % 64));
                }
            }
            Bits::Sparse(v) => {
                if let Ok(pos) = v.binary_search(&i) {
                    v.remove(pos);
                }
            }
        }
    }
    fn union(&mut self, o: &Bits) {
        match (self, o) {
            (Bits::Dense(a), Bits::Dense(b)) => {
                if b.len() > a.len() {
                    a.resize(b.len(), 0);
                }
                for (x, y) in a.iter_mut().zip(b) {
                    *x |= *y;
                }
            }
            (Bits::Sparse(a), Bits::Sparse(b)) => {
                if b.is_empty() {
                    return;
                }
                if a.is_empty() {
                    a.extend_from_slice(b);
                    return;
                }
                let mut merged = Vec::with_capacity(a.len() + b.len());
                let (mut i, mut j) = (0, 0);
                while i < a.len() && j < b.len() {
                    match a[i].cmp(&b[j]) {
                        std::cmp::Ordering::Less => { merged.push(a[i]); i += 1; }
                        std::cmp::Ordering::Greater => { merged.push(b[j]); j += 1; }
                        std::cmp::Ordering::Equal => { merged.push(a[i]); i += 1; j += 1; }
                    }
                }
                merged.extend_from_slice(&a[i..]);
                merged.extend_from_slice(&b[j..]);
                *a = merged;
            }
            (me, other) => {
                for x in other.iter() {
                    me.set(x);
                }
            }
        }
    }
    fn intersect(&mut self, o: &Bits) {
        match (self, o) {
            (Bits::Dense(a), Bits::Dense(b)) => {
                for (x, y) in a.iter_mut().zip(b) {
                    *x &= *y;
                }
                if b.len() < a.len() {
                    a[b.len()..].fill(0);
                }
            }
            (me, other) => {
                let kept: Vec<u32> = me.iter_intersect(other).collect();
                *me = Bits::Sparse(kept);
            }
        }
    }
    fn iter(&self) -> std::vec::IntoIter<u32> {
        match self {
            Bits::Dense(v) => {
                let mut out = Vec::new();
                for (w, &bits) in v.iter().enumerate() {
                    let mut rem = bits;
                    let base = (w as u32) * 64;
                    while rem != 0 {
                        let tz = rem.trailing_zeros();
                        rem &= rem - 1;
                        out.push(base + tz);
                    }
                }
                out.into_iter()
            }
            Bits::Sparse(v) => v.clone().into_iter(),
        }
    }
    fn iter_intersect(&self, other: &Bits) -> std::vec::IntoIter<u32> {
        match (self, other) {
            (Bits::Dense(a), Bits::Dense(b)) => {
                let mut out = Vec::new();
                for (w, (&x, &y)) in a.iter().zip(b).enumerate() {
                    let mut rem = x & y;
                    let base = (w as u32) * 64;
                    while rem != 0 {
                        let tz = rem.trailing_zeros();
                        rem &= rem - 1;
                        out.push(base + tz);
                    }
                }
                out.into_iter()
            }
            (Bits::Sparse(a), Bits::Sparse(b)) => {
                let mut out = Vec::new();
                let (mut i, mut j) = (0, 0);
                while i < a.len() && j < b.len() {
                    match a[i].cmp(&b[j]) {
                        std::cmp::Ordering::Less => i += 1,
                        std::cmp::Ordering::Greater => j += 1,
                        std::cmp::Ordering::Equal => { out.push(a[i]); i += 1; j += 1; }
                    }
                }
                out.into_iter()
            }
            (Bits::Sparse(s), d @ Bits::Dense(_)) | (d @ Bits::Dense(_), Bits::Sparse(s)) => {
                s.iter().copied().filter(|&x| d.get(x)).collect::<Vec<_>>().into_iter()
            }
        }
    }
}

/// The analysis of one body: each local's kind, the bases a read of it keeps
/// alive, and liveness over the locals that matter.
struct Plan {
    kind: Vec<Kind>,
    /// Borrowed locals that only ever hold a constant, whose increment would
    /// move a count that never moves.
    persistent: Vec<bool>,
    /// Every local a read of this one keeps alive, transitively: the base it
    /// was borrowed from, and the container a slot points into.
    keeps: Vec<Vec<LocalId>>,
    live_out: Vec<Bits>,
    live_in: Vec<Bits>,
}

impl Plan {
    /// The locals a read of `l` keeps live, `l` included.
    fn reads(&self, l: LocalId, out: &mut Vec<LocalId>) {
        out.push(l);
        out.extend(self.keeps[l as usize].iter().copied());
    }
}

fn defs(cx: &Ctx<'_>) -> Vec<Vec<Def>> {
    let body = cx.body;
    let mut defs: Vec<Vec<Def>> = vec![Vec::new(); body.locals.len()];
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), rv) = &st.kind {
                defs[*l as usize].push(cx.def_of(rv));
            }
        }
        if let Some(w) = terminator_writes(&blk.term) {
            let def = match &blk.term {
                Term::Call { func, args, .. } => cx.program.borrow_answer(func, args).unwrap_or(Def::Owned),
                _ => Def::Owned,
            };
            defs[w as usize].push(def);
        }
    }
    defs
}

/// Locals the builder handed over by an explicit move, which therefore have
/// to own what they hand.
fn moved_locals(body: &Body) -> HashSet<LocalId> {
    let mut out = HashSet::default();
    let mut note = |o: &Operand| {
        if let Operand::Move(Place::Local(l)) = o {
            out.insert(*l);
        }
    };
    for blk in &body.blocks {
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rvalue_reads(rv, &mut note),
                StmtKind::Dup(o) | StmtKind::Drop(o) => note(o),
                _ => {}
            }
        }
        match &blk.term {
            Term::Call { args, .. } => args.iter().for_each(&mut note),
            Term::Return(Some(o)) | Term::Throw { value: o, .. } | Term::Yield { value: o, .. } => note(o),
            Term::Await { promise, .. } => note(promise),
            _ => {}
        }
    }
    out
}

/// Locals with exactly one definition, which dominates every read of them.
fn single_dominating_defs(body: &Body) -> Vec<bool> {
    let n = body.locals.len();
    let mut def_at: Vec<Option<(BlockId, usize)>> = vec![None; n];
    let mut ok = vec![true; n];
    let note_def = |l: LocalId, at: (BlockId, usize), def_at: &mut Vec<Option<(BlockId, usize)>>, ok: &mut Vec<bool>| {
        if def_at[l as usize].is_some() {
            ok[l as usize] = false;
        }
        def_at[l as usize] = Some(at);
    };
    for (b, blk) in body.blocks.iter().enumerate() {
        for (i, st) in blk.stmts.iter().enumerate() {
            if let (_, Some(w)) = statement_effects(&st.kind) {
                note_def(w, (b as BlockId, i), &mut def_at, &mut ok);
            }
        }
        if let Some(w) = terminator_writes(&blk.term) {
            note_def(w, (b as BlockId, blk.stmts.len()), &mut def_at, &mut ok);
        }
    }
    let idom = immediate_dominators(body);
    let reachable: HashSet<BlockId> = body.rpo().into_iter().collect();
    let check = |l: LocalId, at: (BlockId, usize), ok: &mut Vec<bool>| {
        if !ok[l as usize] || !reachable.contains(&at.0) {
            return;
        }
        match def_at[l as usize] {
            Some((db, di)) => {
                let fine = if db == at.0 { di < at.1 } else { dominates(&idom, db, at.0) };
                if !fine {
                    ok[l as usize] = false;
                }
            }
            None => ok[l as usize] = false,
        }
    };
    for (b, blk) in body.blocks.iter().enumerate() {
        for (i, st) in blk.stmts.iter().enumerate() {
            for l in statement_effects(&st.kind).0 {
                check(l, (b as BlockId, i), &mut ok);
            }
        }
        for l in terminator_reads(&blk.term) {
            check(l, (b as BlockId, blk.stmts.len()), &mut ok);
        }
    }
    ok
}

/// Every body the program reaches other than by a call naming it: a vtable
/// slot, a witness's table, a function value. Each keeps the entry
/// convention, a reference of its own in its answer.
pub fn indirect_entries(
    a: &crate::infer::Analysis,
    bodies: &[Body],
    witnesses: &std::collections::BTreeMap<String, WitnessTable>,
) -> HashSet<String> {
    let mut out = crate::mir::taken_as_values(bodies);
    // An emitter-generated `.thunk` calls its underlying function directly and
    // returns the result as a closure value (+1 owned, +0 borrowed params), so
    // the wrapped function must keep the entry convention too.
    let thunk_targets: Vec<String> = out
        .iter()
        .filter_map(|name| name.strip_suffix(".thunk").map(str::to_string))
        .collect();
    out.extend(thunk_targets);
    for table in witnesses.values() {
        for name in table.value.iter().chain(table.entries.iter().flatten()).chain(table.properties.iter().flatten()) {
            out.insert(name.trim_start_matches('@').to_string());
        }
    }
    // A class with no table is called by name whatever its slots say.
    for k in a.class_order.iter().filter(|k| a.classes.get(*k).is_some_and(|i| i.polymorphic)) {
        for (class, info) in &a.classes {
            if !crate::infer::Infer::derives_from(a, k, class) {
                continue;
            }
            for vslot in &info.vslots {
                if let Some(symbol) = a.slot_impl(k, vslot) {
                    out.insert(symbol.trim_start_matches('@').to_string());
                }
            }
        }
    }
    out
}

/// A body that may answer at +0: called by name only, a frame of its own,
/// and an answer that is counted.
fn answer_candidate(b: &Body, indirect: &HashSet<String>) -> bool {
    !b.is_entry
        && !b.is_worker
        && !b.is_teardown
        && !b.is_async
        && !b.is_generator
        && b.coroutine.is_none()
        && !b.returns_bits
        && b.argc.is_none()
        && b.env_shape.is_none()
        && runtime_counts(&b.ret.0)
        && !indirect.contains(b.name.trim_start_matches('@'))
        && b.blocks.iter().any(|blk| matches!(blk.term, Term::Return(Some(Operand::Copy(Place::Local(_))))))
}

/// The parameter a borrowed local was read out of, through copies and reads,
/// and what in it: a read straight out of the parameter names its location,
/// one further in is anything a write could change.
fn root_of(body: &Body, plan: &Plan, defs: &[Vec<Def>], x: LocalId, seen: &mut HashSet<LocalId>) -> Option<(u32, Loc)> {
    if !seen.insert(x) {
        return None;
    }
    if plan.kind.get(x as usize) != Some(&Kind::Borrowed) {
        return None;
    }
    if let Some(k) = body.params.iter().position(|&p| p == x) {
        return Some((k as u32, Loc::Identity));
    }
    let mut out: Option<(u32, Loc)> = None;
    for d in &defs[x as usize] {
        let r = match d {
            Def::Persistent => continue,
            Def::Copy(m) => root_of(body, plan, defs, *m, seen)?,
            Def::Read(Some(b), loc) => {
                let (k, l) = root_of(body, plan, defs, *b, seen)?;
                (k, if l == Loc::Identity { loc.clone() } else { Loc::Opaque })
            }
            _ => return None,
        };
        out = match out {
            None => Some(r),
            Some((j, _)) if j != r.0 => return None,
            Some((j, l)) => Some((j, if l == r.1 { l } else { Loc::Opaque })),
        };
    }
    seen.remove(&x);
    out
}

fn owned_param_candidate(b: &Body, indirect: &HashSet<String>) -> bool {
    !b.is_entry
        && !b.is_worker
        && !b.is_teardown
        && !b.is_async
        && !b.is_generator
        && b.coroutine.is_none()
        && b.argc.is_none()
        && b.env_shape.is_none()
        && !b.params.is_empty()
        && !indirect.contains(b.name.trim_start_matches('@'))
}

/// Backward must-consume analysis over normal (non-throwing) control flow:
/// a bit is set at `ENTRY` iff every non-throwing execution path of `body`
/// hands that local to an owner (store, aggregate, capture, return, or owned
/// argument to a direct callee). Making such parameters owned strictly wins
/// or ties at every call site (never adding dup/drop on a hot non-consuming path).
fn must_consumed_at_entry(body: &Body, returns_consume: bool, program: &Program, live_out: &[Bits]) -> Bits {
    let n = body.locals.len();
    let nb = body.blocks.len();
    if nb == 0 || n == 0 || nb.saturating_mul(n.div_ceil(64)) > MAX_DENSE_BODY_WORDS {
        return Bits::new(0);
    }
    let mut all = Bits::new(n);
    for l in 0..n as LocalId {
        all.set(l);
    }
    let mut must_in = vec![all.clone(); nb];
    let mut order = body.rpo();
    order.reverse();
    let mut changed = true;
    while changed {
        changed = false;
        for &b in &order {
            let blk = &body.blocks[b as usize];
            let mut live = live_out[b as usize].clone();
            let mut cur = match &blk.term {
                Term::Return(o) => {
                    let mut bits = Bits::new(n);
                    if returns_consume
                        && let Some(op) = o
                        && let Some(l) = op.local()
                    {
                        bits.set(l);
                    }
                    bits
                }
                Term::Throw { .. } | Term::Unreachable | Term::Park | Term::Resume => all.clone(),
                Term::Call { func, args, ret, .. } => {
                    let mut bits = must_in[*ret as usize].clone();
                    if let Some(w) = terminator_writes(&blk.term) {
                        bits.clear(w);
                    }
                    if let Some(mask) = program.callee_owned_mask(func) {
                        for (i, a) in args.iter().enumerate() {
                            if mask.get(i).copied().unwrap_or(false)
                                && let Some(l) = a.local()
                                && !live.get(l)
                            {
                                bits.set(l);
                            }
                        }
                    }
                    bits
                }
                Term::Await { ret, .. } | Term::Yield { ret, .. } => {
                    let mut bits = must_in[*ret as usize].clone();
                    if let Some(w) = terminator_writes(&blk.term) {
                        bits.clear(w);
                    }
                    bits
                }
                Term::Goto(s) => must_in[*s as usize].clone(),
                Term::If { then, else_, .. } => {
                    let mut bits = must_in[*then as usize].clone();
                    bits.intersect(&must_in[*else_ as usize]);
                    bits
                }
                Term::Switch { arms, default, .. } => {
                    let mut bits = must_in[*default as usize].clone();
                    for (_, t) in arms {
                        bits.intersect(&must_in[*t as usize]);
                    }
                    bits
                }
            };
            if let Some(w) = terminator_writes(&blk.term) {
                live.clear(w);
            }
            for l in terminator_reads(&blk.term) {
                live.set(l);
            }
            for st in blk.stmts.iter().rev() {
                let live_after = live.clone();
                if let StmtKind::Assign(
                    Place::Local(w),
                    RValue::Use(Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m))),
                ) = &st.kind
                {
                    let was = cur.get(*w);
                    cur.clear(*w);
                    if was && !live_after.get(*m) {
                        cur.set(*m);
                    }
                    live.clear(*w);
                    live.set(*m);
                    continue;
                }
                let (reads, write) = statement_effects(&st.kind);
                if let Some(w) = write {
                    cur.clear(w);
                    live.clear(w);
                }
                if let StmtKind::Assign(_, rv) | StmtKind::Eval(rv) = &st.kind {
                    let dest_local = match &st.kind {
                        StmtKind::Assign(Place::Local(w), _) => Some(*w),
                        _ => None,
                    };
                    let mut rv = rv.clone();
                    for o in kept_operands(body, program, dest_local, &mut rv) {
                        if let Some(l) = o.local()
                            && !live_after.get(l)
                        {
                            cur.set(l);
                        }
                    }
                }
                if let StmtKind::Assign(place, rv) = &st.kind
                    && !matches!(place, Place::Local(_))
                {
                    let mut rv = rv.clone();
                    if let Some(o) = stored_operand(body, &mut rv)
                        && let Some(l) = o.local()
                        && !live_after.get(l)
                    {
                        cur.set(l);
                    }
                }
                for l in reads {
                    live.set(l);
                }
            }
            if cur != must_in[b as usize] {
                must_in[b as usize] = cur;
                changed = true;
            }
        }
    }
    // If every path threw or diverged (`must_in[ENTRY] == all`), consume nothing.
    if must_in[ENTRY as usize] == all {
        return Bits::new(n);
    }
    must_in[ENTRY as usize].clone()
}

/// Locals consumed on non-throwing paths, used for Lean-style owned-parameter
/// inference (excluding `Term::Throw` so cold error paths do not force callers
/// to pass owned references on the hot path).
fn consumed_locals_for_borrow(body: &Body, returns_consume: bool, program: &Program) -> HashSet<LocalId> {
    let mut out = HashSet::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(_, rv) | StmtKind::Eval(rv) = &st.kind {
                let dest_local = match &st.kind {
                    StmtKind::Assign(Place::Local(w), _) => Some(*w),
                    _ => None,
                };
                let mut rv = rv.clone();
                out.extend(kept_operands(body, program, dest_local, &mut rv).iter().filter_map(|o| o.local()));
            }
            if let StmtKind::Assign(place, rv) = &st.kind
                && !matches!(place, Place::Local(_))
            {
                let mut rv = rv.clone();
                out.extend(stored_operand(body, &mut rv).and_then(|o| o.local()));
            }
        }
        match &blk.term {
            Term::Return(Some(o)) if returns_consume => out.extend(o.local()),
            Term::Call { func, args, .. } => {
                if let Some(mask) = program.callee_owned_mask(func) {
                    for (i, a) in args.iter().enumerate() {
                        if mask.get(i).copied().unwrap_or(false) {
                            out.extend(a.local());
                        }
                    }
                }
            }
            _ => {}
        }
    }
    out
}

/// Locals some use hands on to an owner: an aggregate's element, a value
/// stored into a container, a returned or thrown value, or an owned argument
/// to a direct callee.
fn consumed_locals(body: &Body, returns_consume: bool, program: &Program) -> HashSet<LocalId> {
    let mut out = consumed_locals_for_borrow(body, returns_consume, program);
    for blk in &body.blocks {
        if let Term::Throw { value: o, .. } = &blk.term {
            out.extend(o.local());
        }
    }
    out
}

fn written_locals(body: &Body) -> HashSet<LocalId> {
    let mut out: HashSet<LocalId> = HashSet::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(l), _) = &st.kind {
                out.insert(*l);
            }
        }
        if let Some(l) = terminator_writes(&blk.term) {
            out.insert(l);
        }
    }
    out
}

/// Specification of a self-chasing read-only cursor local (`node = root; node = node.next`).
struct CursorSpec {
    /// Single root local (`Some(r)` with `r != l`) or `None` for global-rooted cursors.
    root: Option<LocalId>,
    /// Root watch locations (`(root, loc_r)` for every root definition).
    root_locs: Vec<Loc>,
    /// Step watch locations (`(None, loc_step)` for every self-step definition).
    step_locs: Vec<Loc>,
    /// Single-def borrowed temps looked through for temp-mediated self-steps (`t = l.next; l = t`).
    step_temps: Vec<LocalId>,
}

/// Checks whether a multi-def local `l` is a read-only self-chasing cursor:
/// assigned only from `Def::Persistent`, one or more root definitions sharing
/// a single root (`root != l` or global), and one or more self-steps
/// (`Def::Read(Some(l), loc_step)` directly or through a single-def borrowed temp).
fn detect_cursor(
    l: LocalId,
    defs: &[Vec<Def>],
    kind: &[Kind],
    trusted: &[bool],
    single: &[bool],
    moved: &HashSet<LocalId>,
    params: &[LocalId],
) -> Option<CursorSpec> {
    let mut root: Option<Option<LocalId>> = None;
    let mut root_locs: Vec<Loc> = Vec::new();
    let mut step_locs: Vec<Loc> = Vec::new();
    let mut step_temps: Vec<LocalId> = Vec::new();

    for d in &defs[l as usize] {
        match d {
            Def::Persistent => {}
            Def::Read(Some(b), loc) if *b == l => {
                if !step_locs.contains(loc) {
                    step_locs.push(loc.clone());
                }
            }
            Def::Copy(m) if *m == l => {}
            Def::Copy(m)
                if !trusted[*m as usize]
                    && !params.contains(m)
                    && single[*m as usize]
                    && !moved.contains(m)
                    && kind[*m as usize] == Kind::Borrowed
                    && defs[*m as usize].len() == 1
                    && matches!(&defs[*m as usize][0], Def::Read(Some(b), _) if *b == l) =>
            {
                if let Def::Read(_, loc) = &defs[*m as usize][0] {
                    if !step_locs.contains(loc) {
                        step_locs.push(loc.clone());
                    }
                    if !step_temps.contains(m) {
                        step_temps.push(*m);
                    }
                }
            }
            Def::Copy(r) => {
                match root {
                    None => root = Some(Some(*r)),
                    Some(existing) if existing == Some(*r) => {}
                    Some(_) => return None,
                }
                if !root_locs.contains(&Loc::Identity) {
                    root_locs.push(Loc::Identity);
                }
            }
            Def::Read(base, loc) => {
                match root {
                    None => root = Some(*base),
                    Some(existing) if existing == *base => {}
                    Some(_) => return None,
                }
                if !root_locs.contains(loc) {
                    root_locs.push(loc.clone());
                }
            }
            Def::Owned | Def::Other => return None,
        }
    }
    let root = root?;
    if step_locs.is_empty() {
        return None;
    }
    if let Some(r) = root
        && step_temps.contains(&r)
    {
        return None;
    }
    Some(CursorSpec { root, root_locs, step_locs, step_temps })
}

/// Each local's kind, what each one's reads keep alive, what each one's
/// validity watches, and any step temps each cursor local depends on.
struct Classified {
    kind: Vec<Kind>,
    keeps: Vec<Vec<LocalId>>,
    watch: Vec<Vec<(Option<LocalId>, Loc)>>,
    cursor_temps: HashMap<LocalId, Vec<LocalId>>,
}

/// The first answer: every counted local the rule could make a borrow, with
/// what each one's reads keep alive and what each one's validity watches.
fn classify(cx: &Ctx<'_>, defs: &[Vec<Def>]) -> Classified {
    let body = cx.body;
    let n = body.locals.len();
    let written = written_locals(body);
    let moved = moved_locals(body);
    let mut kind = vec![Kind::Off; n];
    // The locals whose borrow the builder or the frame pass has already
    // proved, which the rule takes as given.
    let mut trusted = vec![false; n];
    for l in 0..n {
        let d = &body.locals[l];
        if !counted(body, l as LocalId) {
            continue;
        }
        if d.borrowed {
            kind[l] = Kind::Borrowed;
            trusted[l] = true;
            continue;
        }
        // A region member carries no count: the region it is in is what
        // frees it, and reading the local keeps the region alive.
        if d.region.is_some() {
            continue;
        }
        if d.on_stack {
            kind[l] = Kind::Owned;
            continue;
        }
        let lid = l as LocalId;
        if let Some(k) = body.params.iter().position(|&p| p == lid) {
            let owned = cx.program.param_owned(&body.name, k) || written.contains(&lid) || moved.contains(&lid);
            kind[l] = if owned { Kind::Owned } else { Kind::Borrowed };
            continue;
        }
        let ds = &defs[l];
        let eligible = !moved.contains(&lid)
            && !ds.is_empty()
            && ds.iter().all(|d| !matches!(d, Def::Owned | Def::Other));
        kind[l] = if eligible { Kind::Borrowed } else { Kind::Owned };
    }
    // A borrow is of one source: one definition that every read of it comes
    // after, which is what SSA would have made it. A join of two definitions
    // would keep both sources alive along both paths, and a path that never
    // read the source would see it reassigned under a value that never came
    // from it. Constants alone need no source at all.
    let single = single_dominating_defs(body);
    let is_frozen_global_def = |d: &Def| -> bool {
        match d {
            Def::Read(None, Loc::Frozen) => true,
            Def::Copy(m) => {
                let dm = &body.locals[*m as usize];
                !dm.boxed
                    && !dm.cell
                    && !body.params.contains(m)
                    && single[*m as usize]
                    && defs[*m as usize].len() == 1
                    && matches!(defs[*m as usize][0], Def::Read(None, Loc::Frozen))
            }
            _ => false,
        }
    };
    let mut cursors: Vec<Option<CursorSpec>> = std::iter::repeat_with(|| None).take(n).collect();
    for l in 0..n {
        if kind[l] != Kind::Borrowed || trusted[l] || body.params.contains(&(l as LocalId)) {
            continue;
        }
        if defs[l].iter().all(|d| matches!(d, Def::Persistent)) {
            continue;
        }
        // Several definitions reading the same source are one source: every
        // read follows one of them, and each keeps the same base alive.
        // A constant on another path holds no reference and needs no source.
        // Copies of single-def frozen-global locals all borrow from a frozen
        // global directly and need no common keeper local.
        let sourced: Vec<&Def> = defs[l].iter().filter(|d| !matches!(d, Def::Persistent)).collect();
        let all_frozen_global =
            !sourced.is_empty() && sourced.iter().all(|d| is_frozen_global_def(d));
        let one_source = all_frozen_global
            || sourced.windows(2).all(|w| match (w[0], w[1]) {
                (Def::Read(a, x), Def::Read(b, y)) => a == b && x == y,
                (Def::Copy(a), Def::Copy(b)) => a == b,
                _ => false,
            });
        if !single[l] && !one_source {
            if let Some(spec) = detect_cursor(l as LocalId, defs, &kind, &trusted, &single, &moved, &body.params) {
                cursors[l] = Some(spec);
            } else {
                kind[l] = Kind::Owned;
            }
        }
    }
    // A local some consuming use hands on, defined as a copy of a local that
    // owns its value, takes that value over: the copy is the source's last
    // read, so it moves, and the consuming use moves again. As a borrow it
    // would pay an increment where it is handed on and the source a release.
    // So does one assigned again from another owner.
    let mut consumed = consumed_locals(body, !cx.answers_borrow, cx.program);
    let copies_into: Vec<(LocalId, LocalId)> = body
        .blocks
        .iter()
        .flat_map(|blk| blk.stmts.iter())
        .filter_map(|st| match &st.kind {
            StmtKind::Assign(Place::Local(w), RValue::Use(Operand::Copy(Place::Local(m)) | Operand::Move(Place::Local(m))))
                if w != m =>
            {
                Some((*w, *m))
            }
            _ => None,
        })
        .collect();
    let mut changed = true;
    while changed {
        changed = false;
        // A copy into an owner is a consuming use as much as a store is.
        for &(w, m) in &copies_into {
            if kind[w as usize] == Kind::Owned && kind[m as usize] == Kind::Borrowed && consumed.insert(m) {
                changed = true;
            }
        }
        for l in 0..n {
            if kind[l] != Kind::Borrowed || trusted[l] {
                continue;
            }
            if cursors[l].is_some() {
                if consumed.contains(&(l as LocalId)) {
                    cursors[l] = None;
                    kind[l] = Kind::Owned;
                    changed = true;
                }
                continue;
            }
            // A borrowed copy handed on hands on what it copies: the chain
            // `b = a; c = b; f(c)` moves along its length rather than paying
            // an increment at the end and a release at the start.
            if consumed.contains(&(l as LocalId)) {
                for d in &defs[l] {
                    if let Def::Copy(m) = d
                        && kind[*m as usize] == Kind::Borrowed
                        && consumed.insert(*m)
                    {
                        changed = true;
                    }
                }
            }
            let copies_owner = defs[l].iter().any(|d| matches!(d, Def::Copy(m) if kind[*m as usize] == Kind::Owned));
            // Two definitions naming two owners are a join of owners, which a
            // borrow would keep both of alive across everything after it.
            let joins_owners = defs[l].len() > 1 && copies_owner;
            if copies_owner && (consumed.contains(&(l as LocalId)) || joins_owners) {
                kind[l] = Kind::Owned;
                changed = true;
            }
        }
    }
    let mut keeps: Vec<Vec<LocalId>> = vec![Vec::new(); n];
    let mut watch: Vec<Vec<(Option<LocalId>, Loc)>> = vec![Vec::new(); n];
    let mut cursor_temps: HashMap<LocalId, Vec<LocalId>> = HashMap::default();
    for l in 0..n {
        if let Some(b) = body.locals[l].borrows {
            keeps[l].push(b);
            if trusted[l] {
                watch[l].push((Some(b), Loc::Identity));
            }
        }
        if kind[l] != Kind::Borrowed || trusted[l] || body.params.contains(&(l as LocalId)) {
            continue;
        }
        if let Some(spec) = &cursors[l] {
            if let Some(r) = spec.root
                && !keeps[l].contains(&r)
            {
                keeps[l].push(r);
            }
            for loc_r in &spec.root_locs {
                watch[l].push((spec.root, loc_r.clone()));
            }
            for loc_step in &spec.step_locs {
                watch[l].push((None, loc_step.clone()));
            }
            cursor_temps.insert(l as LocalId, spec.step_temps.clone());
            continue;
        }
        for d in &defs[l] {
            match d {
                Def::Copy(_) if is_frozen_global_def(d) => {
                    if !watch[l].contains(&(None, Loc::Frozen)) {
                        watch[l].push((None, Loc::Frozen));
                    }
                }
                Def::Copy(m) => {
                    if !keeps[l].contains(m) {
                        keeps[l].push(*m);
                    }
                    watch[l].push((Some(*m), Loc::Identity));
                }
                Def::Read(base, loc) => {
                    if let Some(b) = base
                        && !keeps[l].contains(b)
                    {
                        keeps[l].push(*b);
                    }
                    if !watch[l].contains(&(*base, loc.clone())) {
                        watch[l].push((*base, loc.clone()));
                    }
                }
                Def::Persistent => {}
                Def::Owned | Def::Other => unreachable!("not a borrow"),
            }
        }
    }
    // Reject any cursor whose `keeps` chain cycles back to itself so the
    // root-keeps-chain-alive induction is strictly well-founded.
    let mut cursor_ids: Vec<LocalId> = cursor_temps.keys().copied().collect();
    cursor_ids.sort_unstable();
    for l in cursor_ids {
        let mut seen: HashSet<LocalId> = HashSet::default();
        let mut work: Vec<LocalId> = keeps[l as usize].clone();
        let mut cyclic = false;
        while let Some(m) = work.pop() {
            if m == l {
                cyclic = true;
                break;
            }
            if seen.insert(m) {
                work.extend(keeps[m as usize].iter().copied());
            }
        }
        if cyclic {
            kind[l as usize] = Kind::Owned;
            keeps[l as usize].clear();
            watch[l as usize].clear();
            cursor_temps.remove(&l);
        }
    }
    Classified { kind, keeps, watch, cursor_temps }
}

/// Each local's transitive closure of `keeps`.
fn close(keeps: &[Vec<LocalId>]) -> Vec<Vec<LocalId>> {
    let n = keeps.len();
    let mut out: Vec<Vec<LocalId>> = vec![Vec::new(); n];
    for l in 0..n {
        if keeps[l].is_empty() {
            continue;
        }
        let mut seen: HashSet<LocalId> = HashSet::default();
        let mut work: Vec<LocalId> = keeps[l].clone();
        while let Some(m) = work.pop() {
            if m as usize == l || !seen.insert(m) {
                continue;
            }
            out[l].push(m);
            work.extend(keeps[m as usize].iter().copied());
        }
        out[l].sort_unstable();
    }
    out
}

fn liveness(body: &Body, keeps: &[Vec<LocalId>]) -> (Vec<Bits>, Vec<Bits>) {
    let n = body.locals.len();
    let nb = body.blocks.len();
    let empty = Bits::for_body(nb, n);
    let mut live_in = vec![empty.clone(); nb];
    let mut live_out = vec![empty.clone(); nb];
    let mut order = body.rpo();
    order.reverse();
    let read = |cur: &mut Bits, l: LocalId| {
        cur.set(l);
        for &m in &keeps[l as usize] {
            cur.set(m);
        }
    };
    let mut changed = true;
    while changed {
        changed = false;
        for &b in &order {
            let mut out = empty.clone();
            for s in body.successors(b) {
                out.union(&live_in[s as usize]);
            }
            let mut cur = out.clone();
            let blk = &body.blocks[b as usize];
            if let Some(w) = terminator_writes(&blk.term) {
                cur.clear(w);
            }
            for l in terminator_reads(&blk.term) {
                read(&mut cur, l);
            }
            for st in blk.stmts.iter().rev() {
                let (reads, writes) = statement_effects(&st.kind);
                if let Some(w) = writes {
                    cur.clear(w);
                }
                for l in reads {
                    read(&mut cur, l);
                }
            }
            if cur != live_in[b as usize] || out != live_out[b as usize] {
                live_in[b as usize] = cur;
                live_out[b as usize] = out;
                changed = true;
            }
        }
    }
    (live_in, live_out)
}

/// What a statement or terminator may do to a borrowed value's source.
enum Hazard<'a> {
    Store(&'a Place),
    /// A call, with what its callee may do and whether it is known to touch
    /// nothing a program can see.
    Call(std::borrow::Cow<'a, crate::own::effects::Summary>, bool),
    /// Any of the program's code may run: a suspension.
    Anything,
}

impl<'a> Ctx<'a> {
    fn call(&self, func: &Callee, args: &[Operand]) -> Hazard<'a> {
        Hazard::Call(
            self.program.effects.of_call(self.body, func, args),
            quiet(func, &self.program.effects),
        )
    }

    fn conflicts(&self, h: &Hazard<'_>, loc: &Loc) -> bool {
        let body = self.body;
        let fx = &self.program.effects;
        match h {
            Hazard::Store(place) => match (place, loc) {
                (_, Loc::Identity | Loc::Frozen) => false,
                (Place::Local(_), _) => false,
                (_, Loc::Opaque) => true,
                (Place::Field { owner, index, .. }, Loc::Field(k) | Loc::BuiltField(k)) => {
                    matches!(self.field_loc(owner, *index), Loc::Field(j) | Loc::BuiltField(j) if j == *k)
                }
                (Place::Index { base, .. }, Loc::Elements(k)) => match body.ty_of(*base).inner() {
                    Ty::Array(e) => fx.elem_key(e) == *k,
                    _ => false,
                },
                (Place::Cell(c), Loc::MapValues(k)) => match body.locals[*c as usize].borrows.map(|m| body.ty_of(m).inner()) {
                    Some(Ty::Map(_, v) | Ty::Dict(v)) => fx.elem_key(v) == *k,
                    _ => false,
                },
                (Place::Cell(c), Loc::Cell) => body.locals[*c as usize].cell,
                (Place::Global(_), Loc::Global) => true,
                _ => false,
            },
            Hazard::Call(s, quiet) => match loc {
                Loc::Field(k) => s.may(&Effect::Field(k.clone())),
                Loc::Elements(k) => s.may(&Effect::Elements(k.clone())),
                Loc::MapValues(k) => s.may(&Effect::MapValues(k.clone())),
                // What a call does to a binding or a cell is not summarised,
                // so only a call known to touch nothing leaves one alone.
                Loc::Global | Loc::Cell | Loc::Opaque => !*quiet,
                Loc::Identity | Loc::Frozen | Loc::BuiltField(_) => false,
            },
            Hazard::Anything => !matches!(loc, Loc::Identity | Loc::Frozen | Loc::BuiltField(_)),
        }
    }
}

/// A call that cannot run the program's code or write anything it can see.
fn quiet(c: &Callee, effects: &Effects) -> bool {
    match c {
        Callee::Intrinsic(..) => true,
        Callee::Static(name) | Callee::Lambda { func: name, .. } => effects.is_pure_readonly(name),
        Callee::Bound { view, slot, .. } => effects.bound_is_pure_readonly(*view, *slot),
        Callee::Runtime(name) => crate::rt::find(name).is_some_and(|r| {
            r.flags.has(crate::rt::Flag::PURE)
                || r.flags.has(crate::rt::Flag::READONLY)
                || r.own.contents == crate::rt::Contents::Untouched
        }),
        Callee::Native(sig) => {
            sig.flags.has(crate::ty::NativeFlags::PURE)
                || sig.flags.has(crate::ty::NativeFlags::READONLY)
                || (sig.flags.has(crate::ty::NativeFlags::NO_CALLBACKS)
                    && sig.params.iter().all(|p| !matches!(
                        p.ty,
                        crate::ty::NativeType::TsStrArray | crate::ty::NativeType::TsNumArray
                    )))
        }
        _ => false,
    }
}

fn hazards_of_stmt<'a>(cx: &Ctx<'a>, k: &'a StmtKind) -> Vec<Hazard<'a>> {
    let mut out = Vec::new();
    match k {
        StmtKind::Assign(place, rv) => {
            if !matches!(place, Place::Local(_)) {
                out.push(Hazard::Store(place));
            }
            if let RValue::Call { func, args } = rv {
                out.push(cx.call(func, args));
            }
        }
        StmtKind::Eval(RValue::Call { func, args }) => out.push(cx.call(func, args)),
        _ => {}
    }
    out
}

fn hazards_of_term<'a>(cx: &Ctx<'a>, t: &'a Term) -> Vec<Hazard<'a>> {
    match t {
        Term::Call { func, args, .. } => vec![cx.call(func, args)],
        Term::Await { .. } | Term::Yield { .. } => vec![Hazard::Anything],
        _ => Vec::new(),
    }
}

/// Which locals (among `watched`) may hold a value read from somewhere where
/// each block starts, as against a constant or nothing yet.
fn holding(cx: &Ctx<'_>, watched: &Bits) -> Vec<Bits> {
    let body = cx.body;
    let n = body.locals.len();
    let nb = body.blocks.len();
    let empty = Bits::for_body(nb, n);
    let mut ins = vec![empty.clone(); nb];
    let mut outs = vec![empty.clone(); nb];
    let preds = body.predecessors();
    let order = body.rpo();
    let mut changed = true;
    while changed {
        changed = false;
        for &b in &order {
            let mut h = empty.clone();
            for &p in preds.get(&b).map(Vec::as_slice).unwrap_or_default() {
                h.union(&outs[p as usize]);
            }
            if b == 0 {
                for &p in &body.params {
                    if watched.get(p) {
                        h.set(p);
                    }
                }
            }
            ins[b as usize] = h.clone();
            let blk = &body.blocks[b as usize];
            for st in &blk.stmts {
                hold_through(cx, &st.kind, &mut h, watched);
            }
            if let Some(w) = terminator_writes(&blk.term)
                && watched.get(w)
            {
                h.set(w);
            }
            if h != outs[b as usize] {
                outs[b as usize] = h;
                changed = true;
            }
        }
    }
    ins
}

fn hold_through(cx: &Ctx<'_>, k: &StmtKind, h: &mut Bits, watched: &Bits) {
    if let StmtKind::Assign(Place::Local(l), rv) = k
        && watched.get(*l)
    {
        if matches!(cx.def_of(rv), Def::Persistent) {
            h.clear(*l);
        } else {
            h.set(*l);
        }
    }
}

/// Settle every local's kind: a borrow whose source may change while it is
/// live becomes owned, and that can only shrink the live ranges the others
/// were checked over, so the loop ends.
fn settle(cx: &Ctx<'_>) -> Plan {
    let body = cx.body;
    let defs = defs(cx);
    let Classified { mut kind, keeps, watch, cursor_temps } = classify(cx, &defs);
    let n = body.locals.len();
    // On gigantic dispatch bodies (`blocks * words > MAX_DENSE_BODY_WORDS`),
    // promote watch-checked borrowed locals directly to `Kind::Owned` so
    // `holding` never builds a gigabyte-scale forward dataflow table; owned
    // locals are always sound (they simply keep their own RC).
    if body.blocks.len().saturating_mul(n.div_ceil(64)) > MAX_DENSE_BODY_WORDS {
        for l in 0..n {
            if kind[l] == Kind::Borrowed && !body.locals[l].borrowed && !watch[l].is_empty() {
                kind[l] = Kind::Owned;
            }
        }
    }
    let mut holds_in_cache: Option<Vec<Bits>> = None;
    loop {
        let effective: Vec<Vec<LocalId>> = (0..n)
            .map(|l| if kind[l] == Kind::Borrowed || body.locals[l].borrows.is_some() { keeps[l].clone() } else { Vec::new() })
            .collect();
        let closed = close(&effective);
        let (live_in, live_out) = liveness(body, &closed);
        let checked: Vec<u32> = (0..n as u32)
            .filter(|&l| kind[l as usize] == Kind::Borrowed && !body.locals[l as usize].borrowed && !watch[l as usize].is_empty())
            .collect();
        let mut failed: HashSet<LocalId> = HashSet::default();
        if !checked.is_empty() {
            let mut watched = Bits::for_body(body.blocks.len(), n);
            for &l in &checked {
                watched.set(l);
            }
            let holds_in = holds_in_cache.get_or_insert_with(|| holding(cx, &watched));
            for (b, blk) in body.blocks.iter().enumerate() {
                let mut live = live_out[b].clone();
                // Whether each local holds what it read before each
                // statement: one still holding the constant it started with
                // borrows nothing, whatever its keeper keeps alive.
                let mut held: Vec<Bits> = Vec::with_capacity(blk.stmts.len() + 1);
                let mut h = holds_in[b].clone();
                for st in &blk.stmts {
                    held.push(h.clone());
                    hold_through(cx, &st.kind, &mut h, &watched);
                }
                held.push(h);
                let test = |held: &Bits, live_in_here: &Bits, live_out_here: &Bits, hazards: &[Hazard<'_>], writes: Option<LocalId>, failed: &mut HashSet<LocalId>| {
                    for l in held.iter_intersect(&watched) {
                        if failed.contains(&l) {
                            continue;
                        }
                        for (base, loc) in &watch[l as usize] {
                            if let (Some(w), Some(base)) = (writes, base)
                                && w == *base
                                && live_out_here.get(l)
                            {
                                failed.insert(l);
                                break;
                            }
                            if live_in_here.get(l) && hazards.iter().any(|h| cx.conflicts(h, loc)) {
                                failed.insert(l);
                                break;
                            }
                        }
                    }
                };
                let term_hazards = hazards_of_term(cx, &blk.term);
                let term_write = terminator_writes(&blk.term);
                let after = live.clone();
                if let Some(w) = term_write {
                    live.clear(w);
                }
                for l in terminator_reads(&blk.term) {
                    live.set(l);
                    for &m in &closed[l as usize] {
                        live.set(m);
                    }
                }
                if !term_hazards.is_empty() || term_write.is_some() {
                    test(&held[blk.stmts.len()], &live, &after, &term_hazards, term_write, &mut failed);
                }
                for (k, st) in blk.stmts.iter().enumerate().rev() {
                    let after = live.clone();
                    let (reads, writes) = statement_effects(&st.kind);
                    if let Some(w) = writes {
                        live.clear(w);
                    }
                    for l in reads {
                        live.set(l);
                        for &m in &closed[l as usize] {
                            live.set(m);
                        }
                    }
                    let hz = hazards_of_stmt(cx, &st.kind);
                    let moved_base = match &st.kind {
                        StmtKind::Assign(_, RValue::Use(Operand::Move(Place::Local(m)))) => Some(*m),
                        _ => None,
                    };
                    if !hz.is_empty() || writes.is_some() {
                        test(&held[k], &live, &after, &hz, writes, &mut failed);
                    }
                    if let Some(m) = moved_base {
                        test(&held[k], &live, &after, &[], Some(m), &mut failed);
                    }
                }
            }
            for &l in &checked {
                if failed.contains(&l) {
                    continue;
                }
                if let Some(deps) = cursor_temps.get(&l)
                    && (live_in.get(ENTRY as usize).is_some_and(|b| b.get(l))
                        || deps.iter().any(|&t| kind[t as usize] != Kind::Borrowed || failed.contains(&t)))
                {
                    failed.insert(l);
                }
            }
        }
        if failed.is_empty() {
            let persistent = (0..n)
                .map(|l| {
                    kind[l] == Kind::Borrowed
                        && !body.locals[l].borrowed
                        && !body.params.contains(&(l as LocalId))
                        && !defs[l].is_empty()
                        && defs[l].iter().all(|d| matches!(d, Def::Persistent))
                })
                .collect();
            return Plan { kind, persistent, keeps: closed, live_out, live_in };
        }
        for l in failed {
            kind[l as usize] = Kind::Owned;
        }
    }
}

/// Whether `w = RValue::IfaceNew { on_stack: true, .. }` was proven to borrow
/// its underlying local `x` for its entire lifetime so both `dup(x)` at
/// construction and `drop(w)` at death are symmetrically skipped.
fn is_borrowed_stack_iface(body: &Body, dest: Option<LocalId>, rv: &RValue) -> bool {
    let Some(w) = dest else { return false };
    let RValue::IfaceNew { on_stack: true, unwrapped: false, .. } = rv else { return false };
    let d = &body.locals[w as usize];
    d.on_stack && d.borrowed && d.closed && d.borrows.is_some()
}

/// Promote single-def `on_stack: true` `RValue::IfaceNew` witnesses into
/// borrowed stack witnesses (`closed = true`, `borrowed = true`, `borrows = Some(x)`)
/// whenever their underlying local `x` is never overwritten or moved while `w`
/// (or any alias of `w`) is live.
///
/// Setting `borrowed = true` ensures `count_prepared` emits neither `Dup(x)`
/// (via `is_borrowed_stack_iface` in `kept_operands`) nor `Drop(w)` (because
/// `w` is `Kind::Borrowed`), keeping the refcount symmetry airtight even if
/// `frames::unseal` later clears `closed` across the program.
fn mark_borrowed_stack_ifaces(body: &mut Body) {
    let n = body.locals.len();
    let has_candidate = body.locals.iter().any(|d| {
        d.on_stack
            && !d.borrowed
            && d.borrows.is_none()
            && !d.closed
            && !d.cell
            && !d.boxed
            && matches!(d.ty.inner(), Ty::Iface(_))
    });
    if !has_candidate {
        return;
    }

    let mut def_count = vec![0u32; n];
    for &p in &body.params {
        if let Some(c) = def_count.get_mut(p as usize) {
            *c += 1;
        }
    }
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let (_, Some(w)) = statement_effects(&st.kind)
                && let Some(c) = def_count.get_mut(w as usize)
            {
                *c += 1;
            }
        }
        if let Some(w) = terminator_writes(&blk.term)
            && let Some(c) = def_count.get_mut(w as usize)
        {
            *c += 1;
        }
    }

    let mut candidates: Vec<(LocalId, LocalId, BlockId, usize)> = Vec::new();
    for (bb_idx, blk) in body.blocks.iter().enumerate() {
        for (si, st) in blk.stmts.iter().enumerate() {
            let StmtKind::Assign(
                Place::Local(w),
                RValue::IfaceNew {
                    value: Operand::Copy(Place::Local(x)) | Operand::Move(Place::Local(x)),
                    on_stack: true,
                    unwrapped: false,
                    ..
                },
            ) = &st.kind
            else {
                continue;
            };
            let (w, x) = (*w, *x);
            if w == x
                || def_count.get(w as usize).copied() != Some(1)
                || body.params.contains(&w)
            {
                continue;
            }
            let wd = &body.locals[w as usize];
            if !wd.on_stack
                || wd.borrowed
                || wd.borrows.is_some()
                || wd.closed
                || wd.cell
                || wd.boxed
            {
                continue;
            }
            let xd = &body.locals[x as usize];
            if xd.boxed
                || xd.cell
                || xd.on_stack
                || xd.borrowed
                || xd.region.is_some()
                || !counted(body, x)
            {
                continue;
            }
            // Ensure adding `w.borrows = Some(x)` cannot introduce a borrow cycle.
            let mut cur = xd.borrows;
            let mut cyclic = false;
            for _ in 0..=n {
                let Some(next) = cur else { break };
                if next == w {
                    cyclic = true;
                    break;
                }
                cur = body.locals.get(next as usize).and_then(|d| d.borrows);
            }
            if cyclic {
                continue;
            }
            candidates.push((w, x, bb_idx as BlockId, si));
        }
    }
    if candidates.is_empty() {
        return;
    }

    let mut keeps_pre: Vec<Vec<LocalId>> = vec![Vec::new(); n];
    for (l, d) in body.locals.iter().enumerate() {
        if let Some(b) = d.borrows {
            keeps_pre[l].push(b);
        }
    }
    let closed_pre = close(&keeps_pre);
    let (live_in, live_out) = liveness(body, &closed_pre);

    let stmt_moves_local = |kind: &StmtKind, target: LocalId| -> bool {
        let mut moved = false;
        let mut note = |o: &Operand| {
            if matches!(o, Operand::Move(Place::Local(l)) if *l == target) {
                moved = true;
            }
        };
        match kind {
            StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => rvalue_reads(rv, &mut note),
            StmtKind::Dup(o) | StmtKind::Drop(o) => note(o),
            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
        }
        moved
    };
    let term_moves_local = |term: &Term, target: LocalId| -> bool {
        let mut moved = false;
        let mut note = |o: &Operand| {
            if matches!(o, Operand::Move(Place::Local(l)) if *l == target) {
                moved = true;
            }
        };
        match term {
            Term::Call { func, args, .. } => {
                args.iter().for_each(&mut note);
                if let Callee::Virtual { recv: o, .. }
                    | Callee::Closure(o)
                    | Callee::Bound { witness: o, .. }
                    | Callee::Lambda { closure: o, .. }
                    | Callee::Foreign { ptr: o, .. } = func
                {
                    note(o);
                }
            }
            Term::Return(Some(o)) | Term::Throw { value: o, .. } | Term::Yield { value: o, .. } => {
                note(o);
            }
            Term::Await { promise, .. } => note(promise),
            Term::If { cond, .. } => note(cond),
            Term::Switch { scrutinee, .. } => note(scrutinee),
            Term::Goto(_) | Term::Return(None) | Term::Park | Term::Resume | Term::Unreachable => {}
        }
        moved
    };

    let mut ok: Vec<bool> = candidates
        .iter()
        .map(|&(w, _, _, _)| live_in.get(ENTRY as usize).is_some_and(|b| !b.get(w)))
        .collect();

    for (b, blk) in body.blocks.iter().enumerate() {
        let mut live = live_out[b].clone();
        let after = live.clone();
        let tw = terminator_writes(&blk.term);
        for (k, &(w, x, _, _)) in candidates.iter().enumerate() {
            if ok[k] && after.get(w) && (tw == Some(x) || term_moves_local(&blk.term, x)) {
                ok[k] = false;
            }
        }
        if let Some(wr) = tw {
            live.clear(wr);
        }
        for r in terminator_reads(&blk.term) {
            live.set(r);
            for &m in &closed_pre[r as usize] {
                live.set(m);
            }
        }
        for (si, st) in blk.stmts.iter().enumerate().rev() {
            let after = live.clone();
            let (reads, write) = statement_effects(&st.kind);
            for (k, &(w, x, def_bb, def_si)) in candidates.iter().enumerate() {
                if !ok[k] || !after.get(w) {
                    continue;
                }
                if write == Some(x)
                    || ((b as BlockId, si) != (def_bb, def_si) && stmt_moves_local(&st.kind, x))
                {
                    ok[k] = false;
                }
            }
            if let Some(wr) = write {
                live.clear(wr);
            }
            for r in reads {
                live.set(r);
                for &m in &closed_pre[r as usize] {
                    live.set(m);
                }
            }
        }
    }

    for (k, &(w, x, def_bb, def_si)) in candidates.iter().enumerate() {
        if !ok[k] {
            continue;
        }
        body.locals[w as usize].closed = true;
        body.locals[w as usize].borrowed = true;
        body.locals[w as usize].borrows = Some(x);
        if let StmtKind::Assign(
            Place::Local(_),
            RValue::IfaceNew { value: op @ Operand::Move(Place::Local(_)), .. },
        ) = &mut body.blocks[def_bb as usize].stmts[def_si].kind
        {
            *op = Operand::Copy(Place::Local(x));
        }
    }
}

/// The operands an rvalue keeps: an aggregate's elements, a box's value, a
/// witness's value. The operand, not the local, because naming a cell and
/// reading through it are the same local.
fn kept_operands<'r>(
    body: &Body,
    program: &Program,
    dest: Option<LocalId>,
    rv: &'r mut RValue,
) -> Vec<&'r mut Operand> {
    if sum_view(body, rv).is_some() || is_borrowed_stack_iface(body, dest, rv) {
        return Vec::new();
    }
    let xs: Vec<&mut Operand> = match rv {
        RValue::Array { items: xs, .. }
        | RValue::Object { fields: xs, .. }
        | RValue::Tuple { items: xs, .. }
        | RValue::Closure { env: xs, .. } => xs.iter_mut().collect(),
        RValue::NewCell(o)
        | RValue::Box(o, _)
        | RValue::SumNew { value: o, .. }
        | RValue::IfaceNew { value: o, .. }
        | RValue::Recast { value: o, .. } => {
            vec![o]
        }
        RValue::Call { func, args } => {
            if let Some(mask) = program.callee_owned_mask(func) {
                args.iter_mut()
                    .enumerate()
                    .filter(|(i, _)| mask.get(*i).copied().unwrap_or(false))
                    .map(|(_, o)| o)
                    .collect()
            } else {
                Vec::new()
            }
        }
        _ => Vec::new(),
    };
    xs.into_iter().filter(|o| o.place().is_some()).collect()
}

/// The value a store into a container takes verbatim, as the operand it
/// was read through. A re-tag and a pointer put under a tag are the same
/// allocation under another number, so storing one keeps what it names.
fn stored_operand<'r>(body: &Body, rv: &'r mut RValue) -> Option<&'r mut Operand> {
    if sum_view(body, rv).is_some() {
        return match rv {
            RValue::SumNew { value, .. } => Some(value),
            _ => None,
        };
    }
    match rv {
        RValue::Use(o) if o.place().is_some() => Some(o),
        RValue::SumRetag { value, .. } if value.place().is_some() => Some(value),
        _ => None,
    }
}

/// Whether handing this operand's value to an owner needs a reference
/// counted: naming a cell names an allocation, reading through one reads the
/// value inside, which is counted by its own type.
fn counted_operand(body: &Body, plan: &Plan, o: &Operand) -> bool {
    match o.place() {
        Some(Place::Cell(l)) => {
            let d = &body.locals[*l as usize];
            d.cell && runtime_counts(&d.ty)
        }
        Some(Place::Local(l)) => plan.kind[*l as usize] != Kind::Off,
        _ => false,
    }
}

/// Whether an owned local's reference may be handed on by a move: a frame
/// object has no reference to hand, and its fields are released where it
/// dies whatever else names it.
fn movable(body: &Body, plan: &Plan, l: LocalId) -> bool {
    plan.kind[l as usize] == Kind::Owned && !body.locals[l as usize].on_stack
}

struct Post {
    /// Released on every edge out, the terminator having borrowed them.
    borrowed: Vec<LocalId>,
    /// A call's answer nothing reads, released on the return edge alone.
    produced: Vec<LocalId>,
    /// A call answering into a local it still reads, through itself or a
    /// borrow of it: the answer lands in the temporary, and the return edge
    /// releases the old value before the local takes the new one. The flag
    /// says whether anything reads the new one.
    renamed: Option<(LocalId, LocalId, bool)>,
    /// Released on the unwind edge alone: a renamed local's old value where
    /// nothing reads the local afterwards.
    unwind: Vec<LocalId>,
    /// The call's answer was lent by its callee, and whether its owner here
    /// reads it, which is where it takes a reference of its own.
    lent: Option<bool>,
}

fn dup(o: Operand, span: oxc_span::Span) -> Stmt {
    Stmt::new(StmtKind::Dup(o), span)
}

fn drop(l: LocalId, span: oxc_span::Span) -> Stmt {
    Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(l))), span)
}

/// Hand the reference of each kept operand on where that is its last use,
/// and take one more where it is not. Returns the increments to place before
/// the statement and the locals whose reference moved.
fn consume(
    body: &Body,
    plan: &Plan,
    ops: Vec<&mut Operand>,
    live_after: &Bits,
    also_read: &[LocalId],
    span: oxc_span::Span,
    report: &mut Report,
) -> (Vec<Stmt>, Vec<LocalId>) {
    let mut pre = Vec::new();
    let mut moved: Vec<LocalId> = Vec::new();
    for o in ops {
        if !counted_operand(body, plan, o) {
            continue;
        }
        if let Operand::Copy(Place::Local(l)) = o
            && movable(body, plan, *l)
            && !live_after.get(*l)
            && !moved.contains(l)
            && !also_read.contains(l)
        {
            moved.push(*l);
            *o = Operand::Move(Place::Local(*l));
            continue;
        }
        if o.is_move() {
            continue;
        }
        if let Operand::Copy(Place::Local(l)) = o
            && plan.persistent.get(*l as usize).copied().unwrap_or(false)
        {
            continue;
        }
        pre.push(dup(o.clone(), span));
        report.dups += 1;
    }
    (pre, moved)
}

/// Locals a statement reads other than through the operands it keeps.
fn other_reads(k: &StmtKind, kept: &[LocalId]) -> Vec<LocalId> {
    let (reads, _) = statement_effects(k);
    let mut out = Vec::new();
    let mut seen_kept: HashMap<LocalId, usize> = HashMap::default();
    for l in kept {
        *seen_kept.entry(*l).or_default() += 1;
    }
    for l in reads {
        match seen_kept.get_mut(&l) {
            Some(c) if *c > 0 => *c -= 1,
            _ => out.push(l),
        }
    }
    out
}

#[derive(Clone)]
enum FreshAllocKind {
    /// `RValue::New { ctor: false, .. }`: every class field starts zeroed.
    New,
    /// `RValue::Object { fields, on_stack, .. }`: heap/region allocations zero
    /// all fields past `preinit_len`, and any pre-initialized field holding
    /// `Const::Null | Const::Undef` is a persistent zero/null slot.
    Object {
        preinit_len: u32,
        zero_preinit: HashSet<u32>,
        on_stack: bool,
    },
}

#[derive(Clone)]
struct FreshAlloc {
    kind: FreshAllocKind,
    written: HashSet<u32>,
}

impl FreshAlloc {
    fn is_zero(&self, index: u32, owner: &FieldOwner) -> bool {
        if self.written.contains(&index) {
            return false;
        }
        match (&self.kind, owner) {
            (FreshAllocKind::New, FieldOwner::Class(_)) => true,
            (
                FreshAllocKind::Object { preinit_len, zero_preinit, on_stack },
                FieldOwner::Shape(_),
            ) => zero_preinit.contains(&index) || (!*on_stack && index >= *preinit_len),
            _ => false,
        }
    }
}

fn invalidate_place_locals(p: &Place, fresh: &mut HashMap<LocalId, FreshAlloc>) {
    match p {
        Place::Local(l) | Place::Field { base: l, .. } | Place::Cell(l) => {
            fresh.remove(l);
        }
        Place::Index { base, index } => {
            fresh.remove(base);
            invalidate_operand_locals(index, fresh);
        }
        Place::Global(_) => {}
    }
}

fn invalidate_operand_locals(o: &Operand, fresh: &mut HashMap<LocalId, FreshAlloc>) {
    if let Some(p) = o.place() {
        invalidate_place_locals(p, fresh);
    }
}

/// Identifies first writes to guaranteed zero/null fields of freshly allocated
/// `RValue::New { ctor: false, .. }` / `RValue::Object { .. }` locals within a
/// block and across straight-line single-predecessor `Term::Goto` chains, where
/// emitting `old = base.f; drop old` is provably a no-op.
fn find_fresh_zero_field_inits_body(body: &Body) -> Vec<Vec<bool>> {
    let nblocks = body.blocks.len();
    let has_fresh_alloc = body.blocks.iter().any(|blk| {
        blk.stmts.iter().any(|st| {
            matches!(
                &st.kind,
                StmtKind::Assign(
                    Place::Local(_),
                    RValue::New { ctor: false, .. } | RValue::Object { .. }
                )
            )
        })
    });
    let mut results: Vec<Vec<bool>> = body
        .blocks
        .iter()
        .map(|blk| vec![false; blk.stmts.len()])
        .collect();
    if !has_fresh_alloc {
        return results;
    }

    // Track blocks reachable via a single predecessor whose terminator is an
    // unconditional `Term::Goto(succ)`.
    let mut pred_count = vec![0u32; nblocks];
    let mut goto_pred: Vec<Option<BlockId>> = vec![None; nblocks];
    for (bi, blk) in body.blocks.iter().enumerate() {
        for s in blk.term.successors() {
            if let Some(c) = pred_count.get_mut(s as usize) {
                *c += 1;
            }
        }
        if let Term::Goto(succ) = blk.term
            && succ != ENTRY
            && succ as usize != bi
            && (succ as usize) < nblocks
        {
            goto_pred[succ as usize] = Some(bi as BlockId);
        }
    }
    for (bi, pred) in goto_pred.iter_mut().enumerate() {
        if pred_count[bi] != 1 {
            *pred = None;
        }
    }

    let mut out_states: Vec<Option<HashMap<LocalId, FreshAlloc>>> = vec![None; nblocks];
    let mut visited = vec![false; nblocks];
    let mut order = body.rpo();
    for b in 0..nblocks as BlockId {
        if !order.contains(&b) {
            order.push(b);
        }
    }

    for b in order {
        let bi = b as usize;
        if visited[bi] {
            continue;
        }
        visited[bi] = true;
        let mut fresh: HashMap<LocalId, FreshAlloc> = goto_pred[bi]
            .and_then(|p| out_states[p as usize].clone())
            .unwrap_or_default();
        let stmts = &body.blocks[bi].stmts;
        let result = &mut results[bi];
        for (si, st) in stmts.iter().enumerate() {
            match &st.kind {
                StmtKind::StorageLive(l) | StmtKind::StorageDead(l) => {
                    fresh.remove(l);
                }
                StmtKind::Dup(o) | StmtKind::Drop(o) => {
                    invalidate_operand_locals(o, &mut fresh);
                }
                StmtKind::Eval(rv) => {
                    // Tracked locals are non-cell, non-boxed, and have never
                    // been read/copied/escaped, so a call cannot alias or
                    // mutate them unless it mentions them as an operand.
                    if !fresh.is_empty() {
                        rvalue_reads(rv, &mut |o| invalidate_operand_locals(o, &mut fresh));
                    }
                }
                StmtKind::Assign(place, rv) => {
                    // Evaluate the RHS first: any read/copy/move/escape of a
                    // tracked base (including passing it to a call or a
                    // self-referential store like `x.f = x`) invalidates it
                    // immediately.
                    if !fresh.is_empty() {
                        rvalue_reads(rv, &mut |o| invalidate_operand_locals(o, &mut fresh));
                    }
                    match place {
                        Place::Local(w) => {
                            fresh.remove(w);
                            let decl = &body.locals[*w as usize];
                            if !decl.cell && !decl.boxed {
                                match rv {
                                    RValue::New { ctor: false, .. } => {
                                        fresh.insert(
                                            *w,
                                            FreshAlloc {
                                                kind: FreshAllocKind::New,
                                                written: HashSet::default(),
                                            },
                                        );
                                    }
                                    RValue::Object { fields, on_stack, .. } => {
                                        let zero_preinit: HashSet<u32> = fields
                                            .iter()
                                            .enumerate()
                                            .filter_map(|(i, f)| {
                                                matches!(
                                                    f,
                                                    Operand::Const(Const::Null | Const::Undef)
                                                )
                                                .then_some(i as u32)
                                            })
                                            .collect();
                                        fresh.insert(
                                            *w,
                                            FreshAlloc {
                                                kind: FreshAllocKind::Object {
                                                    preinit_len: fields.len() as u32,
                                                    zero_preinit,
                                                    on_stack: *on_stack,
                                                },
                                                written: HashSet::default(),
                                            },
                                        );
                                    }
                                    _ => {}
                                }
                            }
                        }
                        Place::Field { base, index, owner } => {
                            if let Some(entry) = fresh.get_mut(base) {
                                if entry.is_zero(*index, owner) {
                                    result[si] = true;
                                }
                                entry.written.insert(*index);
                            }
                        }
                        Place::Index { base, index } => {
                            fresh.remove(base);
                            invalidate_operand_locals(index, &mut fresh);
                        }
                        Place::Cell(c) => {
                            fresh.remove(c);
                        }
                        Place::Global(_) => {}
                    }
                }
            }
        }
        if matches!(body.blocks[bi].term, Term::Goto(_)) && !fresh.is_empty() {
            out_states[bi] = Some(fresh);
        }
    }
    results
}

fn rewrite_block(
    body: &mut Body,
    b: BlockId,
    plan: &Plan,
    program: &Program,
    fresh_zero_field_init: &[bool],
    report: &mut Report,
) -> Option<Post> {
    let n = body.locals.len();
    let mut live = plan.live_out[b as usize].clone();
    live.resize_for(n);
    let span = body.blocks[b as usize].span;
    let owned = |l: LocalId| plan.kind.get(l as usize).copied() == Some(Kind::Owned);
    let mut tail: Vec<Stmt> = Vec::new();
    let mut post = Post { borrowed: Vec::new(), produced: Vec::new(), renamed: None, unwind: Vec::new(), lent: None };

    // The terminator runs last, so its reads come first walking backwards.
    let mut term = std::mem::replace(&mut body.blocks[b as usize].term, Term::Unreachable);
    let term_reads = terminator_reads(&term);
    let mut expanded: Vec<LocalId> = Vec::new();
    for &l in &term_reads {
        plan.reads(l, &mut expanded);
    }
    expanded.sort_unstable();
    expanded.dedup();
    let lends = matches!(term, Term::Return(_)) && program.answers.contains_key(&body.name);
    match &mut term {
        Term::Return(Some(o)) | Term::Throw { value: o, .. } => {
            // A returned or thrown value goes to whoever receives it, which
            // owns it: the last use of an owned local moves, anything else
            // takes a reference. A body answering a borrow hands it back as
            // it is.
            let others: Vec<LocalId> = Vec::new();
            let (pre, moved) =
                if lends { (Vec::new(), Vec::new()) } else { consume(body, plan, vec![o], &live, &others, span, report) };
            for l in expanded.iter().copied() {
                if owned(l) && !live.get(l) && !moved.contains(&l) {
                    tail.push(drop(l, span));
                    report.drops += 1;
                }
            }
            tail.splice(0..0, pre);
        }
        _ => {
            let made = terminator_writes(&term);
            // Owned arguments to a direct call: last-use owned locals move in,
            // others take a reference before the call. Any local read (or kept
            // alive via a borrow) by a non-owned operand cannot be moved.
            let mut term_moved: Vec<LocalId> = Vec::new();
            if let Term::Call { func, args, unwind, .. } = &mut term
                && let Some(mask) = program.callee_owned_mask(func)
            {
                let mut kept_locals: Vec<LocalId> = Vec::new();
                let mut other_locals: Vec<LocalId> = Vec::new();
                for (i, a) in args.iter().enumerate() {
                    if mask.get(i).copied().unwrap_or(false) {
                        if let Some(l) = a.local() {
                            kept_locals.push(l);
                        }
                    } else if let Some(l) = a.local() {
                        plan.reads(l, &mut other_locals);
                    }
                }
                let mut live_for_args = live.clone();
                if let Some(w) = made {
                    let live_on_unwind = unwind.is_some_and(|u| plan.live_in[u as usize].get(w));
                    if !live_on_unwind {
                        live_for_args.clear(w);
                    }
                }
                let owned_ops: Vec<&mut Operand> = args
                    .iter_mut()
                    .enumerate()
                    .filter(|(i, o)| mask.get(*i).copied().unwrap_or(false) && o.place().is_some())
                    .map(|(_, o)| o)
                    .collect();
                let (pre, m) = consume(body, plan, owned_ops, &live_for_args, &other_locals, span, report);
                tail.extend(pre);
                term_moved = m;
            }
            let read_unmoved = |w: LocalId| expanded.contains(&w) && !term_moved.contains(&w);
            // An answer the callee lent: an owner of it takes a reference
            // where it lands, and one nothing wants is no release.
            let lent = matches!(&term, Term::Call { func, args, .. } if program.borrow_answer(func, args).is_some());
            if let Some(w) = made
                && lent
                && owned(w)
            {
                if read_unmoved(w) {
                    let ty = body.locals[w as usize].ty.clone();
                    let repr = body.repr_of(w);
                    let tmp = body.new_temp(ty, repr);
                    if let Term::Call { dest, .. } = &mut term {
                        *dest = Some(Place::Local(tmp));
                    }
                    let wanted = live.get(w);
                    if !wanted {
                        post.unwind.push(w);
                    }
                    post.renamed = Some((w, tmp, wanted));
                    post.lent = Some(wanted);
                } else {
                    post.lent = Some(live.get(w));
                }
                live.clear(w);
            } else if let Some(w) = made {
                if owned(w) && read_unmoved(w) {
                    let ty = body.locals[w as usize].ty.clone();
                    let repr = body.repr_of(w);
                    let tmp = body.new_temp(ty, repr);
                    body.locals[tmp as usize].cell = body.locals[w as usize].cell;
                    body.locals[tmp as usize].boxed = body.locals[w as usize].boxed;
                    if let Term::Call { dest, .. } | Term::Await { dest, .. } = &mut term {
                        *dest = Some(Place::Local(tmp));
                    }
                    let wanted = live.get(w);
                    if !wanted {
                        post.unwind.push(w);
                    }
                    post.renamed = Some((w, tmp, wanted));
                } else if owned(w) && !live.get(w) {
                    post.produced.push(w);
                }
                live.clear(w);
            }
            let renamed = post.renamed.map(|(w, _, _)| w);
            for l in expanded.iter().copied() {
                if owned(l) && !live.get(l) && !post.borrowed.contains(&l) && !term_moved.contains(&l) && Some(l) != renamed {
                    post.borrowed.push(l);
                }
            }
        }
    }
    body.blocks[b as usize].term = term;
    for l in expanded {
        live.set(l);
    }

    let stmts = std::mem::take(&mut body.blocks[b as usize].stmts);
    let mut out: Vec<Stmt> = Vec::new();
    for (si, st) in stmts.into_iter().enumerate().rev() {
        let span = st.span;
        let mut st = st;
        let live_after = live.clone();
        let (_, writes) = statement_effects(&st.kind);
        let mut before: Vec<Stmt> = Vec::new();
        let mut after: Vec<Stmt> = Vec::new();
        let mut moved: Vec<LocalId> = Vec::new();

        // What the statement keeps, consumed: an aggregate's elements and a
        // container store's value.
        let is_container_store = matches!(&st.kind, StmtKind::Assign(p, _) if !matches!(p, Place::Local(_)));
        let raw_bits = matches!(&st.kind, StmtKind::Assign(Place::Index { base, .. }, _)
            if matches!(body.ty_of(*base).inner(), Ty::TypedArray(_)));
        {
            let dest_local = match &st.kind {
                StmtKind::Assign(Place::Local(w), _) => Some(*w),
                _ => None,
            };
            let kept_locals: Vec<LocalId> = match &st.kind {
                StmtKind::Assign(_, rv) | StmtKind::Eval(rv) => {
                    let mut rv = rv.clone();
                    let mut v: Vec<LocalId> = kept_operands(body, program, dest_local, &mut rv).iter().filter_map(|o| o.local()).collect();
                    if is_container_store && !raw_bits
                        && let Some(o) = stored_operand(body, &mut rv)
                        && let Some(l) = o.local()
                    {
                        v.push(l);
                    }
                    v
                }
                _ => Vec::new(),
            };
            let mut also: Vec<LocalId> = Vec::new();
            for l in other_reads(&st.kind, &kept_locals) {
                plan.reads(l, &mut also);
            }
            // A write to a local that some kept operand also names is not a
            // move of it: the local is read and then overwritten.
            if let Some(w) = writes {
                also.push(w);
            }
            let body_ref: &Body = body;
            if let StmtKind::Assign(_, rv) | StmtKind::Eval(rv) = &mut st.kind {
                let aggregate = !kept_operands(body_ref, program, dest_local, &mut rv.clone()).is_empty();
                let ops = if aggregate {
                    kept_operands(body_ref, program, dest_local, rv)
                } else if is_container_store && !raw_bits {
                    stored_operand(body_ref, rv).into_iter().collect()
                } else {
                    Vec::new()
                };
                let (pre, m) = consume(body_ref, plan, ops, &live_after, &also, span, report);
                before.extend(pre);
                moved = m;
            }
        }

        // A copy (or zero-allocation tag/retag view) between two owned locals
        // that is the source's last read hands its reference over. Never an
        // interior pointer, which has to keep naming its container.
        if let StmtKind::Assign(Place::Local(w), rv) = &mut st.kind
            && owned(*w)
            && !body.locals[*w as usize].on_stack
        {
            let movable_src = match rv {
                RValue::Use(o @ Operand::Copy(Place::Local(_))) => Some(o),
                RValue::SumNew {
                    slot: crate::ty::SumSlot::Ptr,
                    value: o @ Operand::Copy(Place::Local(_)),
                    ..
                } if o.local().is_some_and(|l| !matches!(body.ty_of(l).inner(), Ty::BigInt)) => {
                    Some(o)
                }
                RValue::SumRetag { value: o @ Operand::Copy(Place::Local(_)), .. } => Some(o),
                _ => None,
            };
            if let Some(o) = movable_src
                && let Some(m) = o.local()
                && m != *w
                && movable(body, plan, m)
                && !live_after.get(m)
                && body.locals[m as usize].borrows.is_none()
                && body.locals[*w as usize].cell == body.locals[m as usize].cell
            {
                *o = Operand::Move(Place::Local(m));
                moved.push(m);
            }
        }

        // The other half of a container store: whatever the slot held is not
        // held by anything once this lands. Read before, released after, so
        // `a[i] = a[i]` cannot free what it is about to write.
        if is_container_store
            && !fresh_zero_field_init[si]
            && let StmtKind::Assign(place, _) = &st.kind
            && let Some((ty, cell)) = program.overwritten(body, place)
        {
            let place = place.clone();
            let old = body.new_temp(ty, Repr::F64);
            body.locals[old as usize].cell = cell;
            body.locals[old as usize].boxed = cell;
            body.locals[old as usize].borrowed = true;
            before.push(Stmt::new(StmtKind::Assign(Place::Local(old), RValue::Load(place)), span));
            after.push(drop(old, span));
            report.drops += 1;
        }

        // Every other local this statement reads for the last time dies here.
        let (reads, _) = statement_effects(&st.kind);
        let mut expanded: Vec<LocalId> = Vec::new();
        for l in reads {
            plan.reads(l, &mut expanded);
        }
        expanded.sort_unstable();
        expanded.dedup();
        for l in expanded.iter().copied() {
            if owned(l) && !live_after.get(l) && Some(l) != writes && !moved.contains(&l) {
                after.push(drop(l, span));
                report.drops += 1;
            }
        }

        if let Some(w) = writes {
            live.clear(w);
        }
        for l in expanded {
            live.set(l);
        }

        let assigned = match &st.kind {
            StmtKind::Assign(Place::Local(w), rv) if owned(*w) => Some((*w, produces_owned(body, rv) && !program.answers_borrow(rv))),
            _ => None,
        };
        match assigned {
            None => {
                out.extend(after.into_iter().rev());
                out.push(st);
                out.extend(before.into_iter().rev());
            }
            Some((w, fresh)) => {
                let held_before = live.get(w);
                let wanted = live_after.get(w);
                // Computed into a temporary before the old value goes, so
                // `s = s + x` does not release `s` while the concatenation
                // still needs it.
                let ty = body.locals[w as usize].ty.clone();
                let repr = body.repr_of(w);
                let tmp = body.new_temp(ty, repr);
                body.locals[tmp as usize].on_stack = body.locals[w as usize].on_stack;
                body.locals[tmp as usize].boxed = body.locals[w as usize].boxed;
                body.locals[tmp as usize].cell = body.locals[w as usize].cell;
                body.locals[tmp as usize].region = body.locals[w as usize].region;
                let StmtKind::Assign(_, rv) = std::mem::replace(&mut st.kind, StmtKind::StorageLive(0)) else {
                    unreachable!("matched an assignment")
                };
                let mut seq: Vec<Stmt> = Vec::new();
                seq.extend(before);
                seq.push(Stmt::new(StmtKind::Assign(Place::Local(tmp), rv), span));
                if !fresh && wanted {
                    seq.push(dup(Operand::Copy(Place::Local(tmp)), span));
                    report.dups += 1;
                }
                if held_before {
                    seq.push(drop(w, span));
                    report.drops += 1;
                }
                seq.push(Stmt::new(StmtKind::Assign(Place::Local(w), RValue::Use(Operand::Move(Place::Local(tmp)))), span));
                if fresh && !wanted {
                    seq.push(drop(w, span));
                    report.drops += 1;
                }
                seq.extend(after);
                out.extend(seq.into_iter().rev());
            }
        }
    }
    out.reverse();
    let mut stmts = out;
    stmts.extend(tail);
    body.blocks[b as usize].stmts = stmts;
    (!post.borrowed.is_empty() || !post.produced.is_empty() || post.renamed.is_some() || post.lent.is_some()).then_some(post)
}

/// Put the releases a terminator earns where control lands afterwards: a
/// call's on its return edge and its unwind edge both, since a value the call
/// borrowed is still this frame's whichever way it left, and what it produced
/// on the return edge alone.
fn place_after(body: &mut Body, b: BlockId, post: Post, arrivals: &[u32], report: &mut Report) {
    let edges: Vec<(BlockId, bool)> = match &body.blocks[b as usize].term {
        Term::Call { ret, unwind, .. } | Term::Await { ret, unwind, .. } => {
            std::iter::once((*ret, true)).chain(unwind.map(|u| (u, false))).collect()
        }
        Term::Yield { ret, .. } => vec![(*ret, true)],
        Term::If { .. } | Term::Switch { .. } | Term::Goto(_) => {
            let mut e = body.blocks[b as usize].term.successors();
            e.sort_unstable();
            e.dedup();
            e.into_iter().map(|s| (s, false)).collect()
        }
        _ => return,
    };
    let span = body.blocks[b as usize].span;
    for (edge, returns) in edges {
        let mut dying = post.borrowed.clone();
        // A lent answer takes its reference before anything it was read out
        // of is let go on the same edge.
        let mut first: Vec<Stmt> = Vec::new();
        let mut then: Vec<Stmt> = Vec::new();
        if returns {
            dying.extend(post.produced.iter().copied());
            if let Some((w, tmp, wanted)) = post.renamed {
                dying.push(w);
                match post.lent {
                    Some(true) => {
                        first.push(dup(Operand::Copy(Place::Local(tmp)), span));
                        report.dups += 1;
                    }
                    Some(false) => {}
                    None => {}
                }
                then.push(Stmt::new(StmtKind::Assign(Place::Local(w), RValue::Use(Operand::Move(Place::Local(tmp)))), span));
                if post.lent.is_none() && !wanted {
                    then.push(drop(w, span));
                    report.drops += 1;
                }
            } else if post.lent == Some(true)
                && let Some(w) = terminator_writes(&body.blocks[b as usize].term)
            {
                first.push(dup(Operand::Copy(Place::Local(w)), span));
                report.dups += 1;
            }
        } else {
            dying.extend(post.unwind.iter().copied());
        }
        report.drops += dying.len();
        let mut stmts = first;
        stmts.extend(dying.iter().map(|l| drop(*l, span)));
        stmts.extend(then);
        place_on_edge(body, b, edge, stmts, arrivals);
    }
}

/// Put what lands on the edge from `b` to `edge` there. A landing pad is entered
/// only by unwinding, so where the target has other ways in, the releases go
/// in a block of their own that the edge is redirected through.
fn place_on_edge(body: &mut Body, b: BlockId, edge: BlockId, drops: Vec<Stmt>, arrivals: &[u32]) {
    if drops.is_empty() {
        return;
    }
    let span = body.blocks[b as usize].span;
    if arrivals.get(edge as usize) == Some(&1) {
        let mut head = drops;
        head.extend(std::mem::take(&mut body.blocks[edge as usize].stmts));
        body.blocks[edge as usize].stmts = head;
        return;
    }
    let shim = body.new_block();
    body.blocks[shim as usize].stmts = drops;
    body.blocks[shim as usize].term = Term::Goto(edge);
    body.blocks[shim as usize].span = span;
    redirect(&mut body.blocks[b as usize].term, edge, shim);
}

/// A value wanted in one successor and not another dies on the edge between
/// them, which is a point no statement occupies.
fn edge_drops(body: &mut Body, plan: &Plan, report: &mut Report) {
    let owned: Vec<bool> = plan.kind.iter().map(|k| *k == Kind::Owned).collect();
    let mut edges: Vec<(BlockId, BlockId, Vec<LocalId>)> = Vec::new();
    for b in 0..body.blocks.len() as BlockId {
        let out = &plan.live_out[b as usize];
        let term = &body.blocks[b as usize].term;
        // What a call produces is not there on the path it threw from.
        let (produced, unwind_to) = match term {
            Term::Call { unwind, .. } | Term::Await { unwind, .. } => (terminator_writes(term), *unwind),
            _ => (None, None),
        };
        let leaving: Vec<LocalId> = out.iter().filter(|l| owned.get(*l as usize).copied().unwrap_or(false)).collect();
        if leaving.is_empty() {
            continue;
        }
        let mut succ = term.successors();
        succ.sort_unstable();
        succ.dedup();
        for s in succ {
            let in_s = &plan.live_in[s as usize];
            let never_written = if unwind_to == Some(s) { produced } else { None };
            let dying: Vec<LocalId> =
                leaving.iter().copied().filter(|l| !in_s.get(*l)).filter(|l| never_written != Some(*l)).collect();
            if !dying.is_empty() {
                edges.push((b, s, dying));
            }
        }
    }
    if edges.is_empty() {
        return;
    }
    let preds = body.predecessors();
    // The releases on the edges into one block, sharing their tails: a
    // body's long-lived values are live across most of its calls, so the
    // edges into one pad each release nearly the same list.
    let mut chains: HashMap<(BlockId, Vec<LocalId>), BlockId> = HashMap::default();
    for (from, to, mut dying) in edges {
        report.drops += dying.len();
        let span = body.blocks[from as usize].span;
        if preds.get(&to).map(|p| p.len() == 1).unwrap_or(false) {
            let mut head: Vec<Stmt> = dying.iter().map(|l| drop(*l, span)).collect();
            head.extend(std::mem::take(&mut body.blocks[to as usize].stmts));
            body.blocks[to as usize].stmts = head;
            continue;
        }
        dying.reverse();
        let mut next = to;
        for k in (0..dying.len()).rev() {
            let key = (to, dying[k..].to_vec());
            next = match chains.get(&key) {
                Some(block) => *block,
                None => {
                    let block = body.new_block();
                    body.blocks[block as usize].stmts = vec![drop(dying[k], span)];
                    body.blocks[block as usize].term = Term::Goto(next);
                    body.blocks[block as usize].span = span;
                    chains.insert(key, block);
                    block
                }
            };
        }
        let shim = body.new_block();
        body.blocks[shim as usize].term = Term::Goto(next);
        body.blocks[shim as usize].span = span;
        redirect(&mut body.blocks[from as usize].term, to, shim);
    }
}

/// An owned local starts holding nothing, so a release on a path that never
/// assigned it is harmless; an owned parameter arrives already owning its
/// reference when `program.param_owned` says so (and drops immediately if dead
/// at entry), otherwise it arrives borrowed and takes its own reference here.
fn seed(body: &mut Body, plan: &Plan, program: &Program, report: &mut Report) {
    let span = body.blocks[ENTRY as usize].span;
    let mut head: Vec<Stmt> = Vec::new();
    for l in 0..body.locals.len() as LocalId {
        if plan.kind.get(l as usize).copied() != Some(Kind::Owned) {
            continue;
        }
        if let Some(k) = body.params.iter().position(|&p| p == l) {
            if program.param_owned(&body.name, k) {
                if !plan.live_in[ENTRY as usize].get(l) {
                    head.push(drop(l, span));
                    report.drops += 1;
                }
            } else {
                head.push(dup(Operand::Copy(Place::Local(l)), span));
                report.dups += 1;
            }
        } else {
            head.push(Stmt::new(StmtKind::Assign(Place::Local(l), RValue::Use(Operand::Const(Const::Undef))), span));
        }
    }
    if head.is_empty() {
        return;
    }
    head.extend(std::mem::take(&mut body.blocks[ENTRY as usize].stmts));
    body.blocks[ENTRY as usize].stmts = head;
}

/// Give direct slot-to-slot copies a local in between, so the ordinary rules
/// take the reference before the destination releases what it held, even
/// where both slots are one.
fn materialize_slot_copies(body: &mut Body, program: &Program) {
    for b in 0..body.blocks.len() {
        let stmts = std::mem::take(&mut body.blocks[b].stmts);
        let mut out = Vec::with_capacity(stmts.len());
        for mut st in stmts {
            if let StmtKind::Assign(destination, rv) = &mut st.kind
                && !matches!(destination, Place::Local(_))
            {
                let source = match rv {
                    RValue::Load(place) | RValue::Use(Operand::Copy(place)) => Some(place),
                    _ => None,
                };
                if let Some(source) = source
                    && !matches!(source, Place::Local(_) | Place::Cell(_))
                    && let Some((ty, cell)) = program.overwritten(body, source)
                {
                    let temp = body.new_temp(ty, Repr::F64);
                    body.locals[temp as usize].cell = cell;
                    body.locals[temp as usize].boxed = cell;
                    out.push(Stmt::new(StmtKind::Assign(Place::Local(temp), RValue::Load(source.clone())), st.span));
                    *rv = RValue::Use(Operand::Copy(Place::Local(temp)));
                }
            }
            out.push(st);
        }
        body.blocks[b].stmts = out;
    }
}

/// If `to = rv` aliases `from`'s exact runtime reference-count header without
/// allocating (direct copy/move, non-`bigint` pointer-slot `SumNew`, or
/// `SumRetag`), returns `Some(from)`. Excludes stack-allocated and drop-flagged
/// locals whose dup/drop semantics differ from heap RC operations.
fn rc_alias_source(locals: &[LocalDecl], to: LocalId, rv: &RValue) -> Option<LocalId> {
    let td = locals.get(to as usize)?;
    if td.on_stack || td.drop_flag.is_some() {
        return None;
    }
    let (from, tagged_view) = match rv {
        RValue::Use(Operand::Copy(Place::Local(f)) | Operand::Move(Place::Local(f))) => (*f, false),
        RValue::SumNew {
            slot: crate::ty::SumSlot::Ptr,
            value: Operand::Copy(Place::Local(f)) | Operand::Move(Place::Local(f)),
            ..
        } => {
            if matches!(locals.get(*f as usize).map(|d| d.ty.inner()), Some(Ty::BigInt)) {
                return None;
            }
            (*f, true)
        }
        RValue::SumRetag {
            value: Operand::Copy(Place::Local(f)) | Operand::Move(Place::Local(f)),
            ..
        }
        | RValue::Recast {
            value: Operand::Copy(Place::Local(f)) | Operand::Move(Place::Local(f)),
            ..
        } => (*f, true),
        _ => return None,
    };
    if from == to {
        return None;
    }
    let fd = locals.get(from as usize)?;
    if fd.on_stack || fd.drop_flag.is_some() {
        return None;
    }
    if tagged_view {
        if fd.cell || td.cell || fd.boxed || td.boxed {
            return None;
        }
    } else if fd.cell != td.cell || fd.boxed != td.boxed {
        return None;
    }
    Some(from)
}

/// Compute which `drop_flag` boolean locals are provably `true` at entry to
/// each basic block (`known_true_in[bb][flag_idx]`).
///
/// Only runs when at least one local in `body` carries a `drop_flag`.
fn drop_flag_must_true_in(body: &Body) -> (HashMap<LocalId, usize>, Vec<Vec<bool>>) {
    let mut flag_index: HashMap<LocalId, usize> = HashMap::default();
    for d in &body.locals {
        if let Some(f) = d.drop_flag {
            let next = flag_index.len();
            flag_index.entry(f).or_insert(next);
        }
    }
    let nflags = flag_index.len();
    if nflags == 0 {
        return (flag_index, Vec::new());
    }
    let nblocks = body.blocks.len();
    let rpo = body.rpo();
    let mut reachable = vec![false; nblocks];
    for &bb in &rpo {
        if let Some(slot) = reachable.get_mut(bb as usize) {
            *slot = true;
        }
    }
    let preds = body.predecessors();
    let mut in_true = vec![vec![true; nflags]; nblocks];
    let mut out_true = vec![vec![true; nflags]; nblocks];
    for b in 0..nblocks {
        if b == ENTRY as usize || !reachable[b] {
            in_true[b].fill(false);
        }
        if !reachable[b] {
            out_true[b].fill(false);
        }
    }
    let transfer = |blk: &Block, mut state: Vec<bool>| -> Vec<bool> {
        for st in &blk.stmts {
            match &st.kind {
                StmtKind::Assign(Place::Local(l), rv) => {
                    if let Some(&fi) = flag_index.get(l) {
                        state[fi] = matches!(rv, RValue::Use(Operand::Const(Const::Bool(true))));
                    }
                }
                StmtKind::StorageDead(l) => {
                    if let Some(&fi) = flag_index.get(l) {
                        state[fi] = false;
                    }
                }
                _ => {}
            }
        }
        if let Some(l) = terminator_writes(&blk.term)
            && let Some(&fi) = flag_index.get(&l)
        {
            state[fi] = false;
        }
        state
    };
    loop {
        let mut changed = false;
        for &bb in &rpo {
            let b = bb as usize;
            let new_in = if bb == ENTRY {
                vec![false; nflags]
            } else {
                let mut acc = vec![true; nflags];
                let mut any_pred = false;
                if let Some(ps) = preds.get(&bb) {
                    for &p in ps {
                        if reachable.get(p as usize).copied().unwrap_or(false) {
                            any_pred = true;
                            for k in 0..nflags {
                                acc[k] &= out_true[p as usize][k];
                            }
                        }
                    }
                }
                if !any_pred {
                    acc.fill(false);
                }
                acc
            };
            let new_out = transfer(&body.blocks[b], new_in.clone());
            if new_in != in_true[b] || new_out != out_true[b] {
                in_true[b] = new_in;
                out_true[b] = new_out;
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    (flag_index, in_true)
}

/// An increment the same block gives back before anything could look at the
/// count: a constructor inlined into its `new` takes `this` for its body and
/// releases it at the end, or a `yield` / witness construction hands an owned
/// local's reference over instead of bumping and immediately dropping it.
///
/// For a `drop_flag`-guarded local `x`, `emit` retains unconditionally on
/// `Dup(x)` and releases conditionally on `Drop(x)` (`if (flag) drop(x)`)
/// without modifying `flag`; when `flag` is provably `true` from `Dup(x)`
/// through `Drop(x)`, the pair cancels cleanly as well.
fn coalesce(body: &mut Body, program: &Program, report: &mut Report) {
    let (flag_index, known_true_in) = drop_flag_must_true_in(body);
    let has_drop_flag = !flag_index.is_empty();
    let locals = &body.locals;
    for (bb_idx, block) in body.blocks.iter_mut().enumerate() {
        let len = block.stmts.len();
        if len < 2 {
            continue;
        }
        let mut dead = vec![false; len];
        let mut any_dead = false;
        let mut flag_true =
            if has_drop_flag { known_true_in[bb_idx].clone() } else { Vec::new() };
        // Per-block equivalence groups of locals currently holding the same
        // underlying RC allocation (via `Use`, non-`bigint` `SumNew(Ptr)`, or
        // `SumRetag`). Invalidated whenever any member is overwritten.
        let mut group_of: HashMap<LocalId, usize> = HashMap::default();
        let mut groups: Vec<Vec<LocalId>> = Vec::new();
        let unbind = |l: LocalId, group_of: &mut HashMap<LocalId, usize>, groups: &mut [Vec<LocalId>]| {
            if let Some(g) = group_of.remove(&l) {
                groups[g].retain(|&m| m != l);
            }
        };
        for i in 0..len {
            if dead[i] {
                continue;
            }
            match &block.stmts[i].kind {
                StmtKind::Assign(Place::Local(to), rv) => {
                    let to = *to;
                    if let Some(&fi) = flag_index.get(&to) {
                        flag_true[fi] = matches!(rv, RValue::Use(Operand::Const(Const::Bool(true))));
                    }
                    unbind(to, &mut group_of, &mut groups);
                    if let Some(from) = rc_alias_source(locals, to, rv) {
                        if let Some(&g) = group_of.get(&from) {
                            groups[g].push(to);
                            group_of.insert(to, g);
                        } else {
                            let g = groups.len();
                            groups.push(vec![from, to]);
                            group_of.insert(from, g);
                            group_of.insert(to, g);
                        }
                    }
                    continue;
                }
                StmtKind::StorageDead(l) => {
                    if let Some(&fi) = flag_index.get(l) {
                        flag_true[fi] = false;
                    }
                    unbind(*l, &mut group_of, &mut groups);
                    continue;
                }
                StmtKind::Dup(Operand::Copy(Place::Local(first)) | Operand::Move(Place::Local(first))) => {
                    let first = *first;
                    let Some(first_decl) = locals.get(first as usize) else {
                        continue;
                    };
                    if first_decl.on_stack {
                        continue;
                    }
                    let drop_flag = first_decl.drop_flag;
                    if let Some(flag) = drop_flag
                        && !flag_index.get(&flag).is_some_and(|&fi| flag_true[fi])
                    {
                        continue;
                    }
                    let is_region = matches!(first_decl.ty, Ty::Region);
                    let mut aliases = if drop_flag.is_some() {
                        vec![first]
                    } else {
                        match group_of.get(&first) {
                            Some(&g) => groups[g].clone(),
                            None => vec![first],
                        }
                    };
                    let mut seen_other_drop = false;
                    let mut end = None;
                    for (j, &is_dead) in dead.iter().enumerate().skip(i + 1) {
                        if is_dead {
                            continue;
                        }
                        match &block.stmts[j].kind {
                            StmtKind::Drop(
                                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)),
                            ) if aliases.contains(l) => {
                                end = Some(j);
                                break;
                            }
                            StmtKind::Drop(
                                Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)),
                            ) if !is_region
                                && locals
                                    .get(*l as usize)
                                    .is_some_and(|d| !matches!(d.ty, Ty::Region)) =>
                            {
                                seen_other_drop = true;
                            }
                            StmtKind::StorageDead(l) if drop_flag == Some(*l) => break,
                            StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                            StmtKind::Assign(Place::Local(d), _) if drop_flag == Some(*d) => break,
                            StmtKind::Assign(Place::Local(to), rv)
                                if drop_flag.is_none()
                                    && !seen_other_drop
                                    && rc_alias_source(locals, *to, rv)
                                        .is_some_and(|from| aliases.contains(&from)) =>
                            {
                                if !aliases.contains(to) {
                                    aliases.push(*to);
                                }
                            }
                            StmtKind::Assign(place, rv)
                                if !seen_other_drop && count_neutral(place, rv, &aliases, program) => {}
                            // After releasing an unrelated local (e.g. overwriting a loop
                            // local's previous value before storing the freshly constructed
                            // temporary), only pure register moves that neither read nor
                            // overwrite any alias may stand before the matching release.
                            StmtKind::Assign(
                                Place::Local(d),
                                RValue::Use(
                                    Operand::Copy(Place::Local(s)) | Operand::Move(Place::Local(s)),
                                ),
                            ) if seen_other_drop && !aliases.contains(d) && !aliases.contains(s) => {}
                            _ => break,
                        }
                    }
                    if let Some(j) = end {
                        dead[i] = true;
                        dead[j] = true;
                        any_dead = true;
                        report.dups = report.dups.saturating_sub(1);
                        report.drops = report.drops.saturating_sub(1);
                        report.cancelled += 1;
                    }
                }
                _ => continue,
            }
        }
        if any_dead {
            let mut idx = 0;
            block.stmts.retain(|_| {
                let keep = !dead[idx];
                idx += 1;
                keep
            });
        }
    }
}

/// An increment of a copy, the store that hands the copy on, and a release
/// of the local it copied, all in one block: the owner's reference is the
/// one stored, so all three are a move.
///
/// `const t = ps[i]; ...; ps[j] = t` keeps `t` as two locals where a path
/// that throws still releases the first, so the store took a reference of
/// its own and the owner dropped its own after it. The store comes first in
/// the window, so the slot holds the value before anything between can let
/// another reference go, and nothing between calls or reads either local.
fn hand_over(body: &mut Body, program: &Program, report: &mut Report) {
    let mut source: HashMap<LocalId, Vec<LocalId>> = HashMap::default();
    for blk in &body.blocks {
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(to), rv) = &st.kind {
                let from = rc_alias_source(&body.locals, *to, rv);
                source.entry(*to).or_default().push(from.unwrap_or(LocalId::MAX));
            }
        }
        if let Some(l) = terminator_writes(&blk.term) {
            source.entry(l).or_default().push(LocalId::MAX);
        }
    }
    let owner_of = |x: LocalId| match source.get(&x).map(Vec::as_slice) {
        Some([o]) if *o != LocalId::MAX => Some(*o),
        _ => None,
    };
    for block in &mut body.blocks {
        let len = block.stmts.len();
        if len < 3 {
            continue;
        }
        let mut dead = vec![false; len];
        let mut any_dead = false;
        let touches = |st: &Stmt, l: LocalId| {
            let (reads, write) = statement_effects(&st.kind);
            write == Some(l) || reads.contains(&l)
        };
        for i in 0..len {
            if dead[i] {
                continue;
            }
            let StmtKind::Dup(Operand::Copy(Place::Local(x)) | Operand::Move(Place::Local(x))) = block.stmts[i].kind else {
                continue;
            };
            let Some(owner) = owner_of(x) else {
                continue;
            };
            // The store handing the copy on, after nothing that moves a count.
            let mut store = None;
            for (k, &is_dead) in dead.iter().enumerate().skip(i + 1) {
                if is_dead {
                    continue;
                }
                match &block.stmts[k].kind {
                    StmtKind::Assign(
                        Place::Field { .. } | Place::Index { .. } | Place::Cell(_) | Place::Global(_),
                        RValue::Use(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))),
                    ) if *l == x => {
                        store = Some(k);
                        break;
                    }
                    StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                    StmtKind::Assign(place, rv) if count_neutral(place, rv, &[x, owner], program) => {}
                    _ => break,
                }
            }
            let Some(k) = store else {
                continue;
            };
            // The owner's release, after only releases of other values and
            // reads that touch neither.
            let mut release = None;
            for (m, &is_dead) in dead.iter().enumerate().skip(k + 1) {
                if is_dead {
                    continue;
                }
                let st = &block.stmts[m];
                match &st.kind {
                    StmtKind::Drop(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) if *l == owner => {
                        release = Some(m);
                        break;
                    }
                    StmtKind::Drop(_) | StmtKind::StorageLive(_) | StmtKind::StorageDead(_) if !touches(st, x) && !touches(st, owner) => {}
                    StmtKind::Assign(place, rv) if count_neutral(place, rv, &[x, owner], program) && !touches(st, x) && !touches(st, owner) => {}
                    _ => break,
                }
            }
            let Some(m) = release else {
                continue;
            };
            dead[m] = true;
            if let StmtKind::Assign(_, RValue::Use(op)) = &mut block.stmts[k].kind {
                *op = Operand::Move(Place::Local(x));
            }
            dead[i] = true;
            any_dead = true;
            report.dups = report.dups.saturating_sub(1);
            report.drops = report.drops.saturating_sub(1);
            report.cancelled += 1;
        }
        if any_dead {
            let mut idx = 0;
            block.stmts.retain(|_| {
                let keep = !dead[idx];
                idx += 1;
                keep
            });
        }
    }
}

/// A statement between an increment and its release that neither moves a
/// count nor hands the value on: a lookup or pure helper writes nothing a
/// program can reach, and a field read leaves the value where it is.
fn count_neutral(place: &Place, rv: &RValue, aliases: &[LocalId], program: &Program) -> bool {
    if matches!(place, Place::Local(l) if aliases.contains(l)) {
        return false;
    }
    match rv {
        RValue::Call { func: Callee::Static(name), args }
            if matches!(place, Place::Local(_)) && program.effects.is_pure_readonly(name) =>
        {
            let consumes_alias = args.iter().enumerate().any(|(i, arg)| {
                arg.local().is_some_and(|l| {
                    aliases.contains(&l)
                        && (arg.is_move() || program.param_owned(name, i))
                })
            });
            return !consumes_alias;
        }
        RValue::Call { func: Callee::Runtime(name), .. } => {
            if !crate::rt::find(name)
                .is_some_and(|r| r.flags.has(crate::rt::Flag::PURE) || r.flags.has(crate::rt::Flag::READONLY))
            {
                return false;
            }
        }
        RValue::Call { func: Callee::Native(sig), .. } => {
            if !(sig.flags.has(crate::ty::NativeFlags::PURE)
                || sig.flags.has(crate::ty::NativeFlags::READONLY))
            {
                return false;
            }
        }
        RValue::Call { func: Callee::Intrinsic(..), .. } => {}
        RValue::Call { .. } | RValue::New { .. } | RValue::NapiFrom(_) | RValue::NapiInto(_) | RValue::NapiCall(_)
        | RValue::NapiNew(_) | RValue::NapiExports(_) => return false,
        RValue::Load(Place::Field { .. }) => return true,
        RValue::ToBits(_)
        | RValue::IfaceNew { .. }
        | RValue::Recast { .. }
        | RValue::SumNew { .. }
        | RValue::SumRetag { .. }
            if matches!(place, Place::Local(_)) =>
        {
            return true;
        }
        _ => {}
    }
    let mut reads_alias = false;
    rvalue_reads(rv, &mut |o: &Operand| reads_alias |= o.local().is_some_and(|l| aliases.contains(&l)));
    !reads_alias
}

/// Where a region is let go beside other values, it goes last: what those
/// release may read the header of a member, which is the region's memory.
fn regions_last(body: &mut Body) {
    let is_region = |body: &Body, s: &Stmt| {
        matches!(&s.kind, StmtKind::Drop(o) if o.local().is_some_and(|l| matches!(body.locals[l as usize].ty, Ty::Region)))
    };
    for b in 0..body.blocks.len() {
        let stmts = std::mem::take(&mut body.blocks[b].stmts);
        let mut out: Vec<Stmt> = Vec::with_capacity(stmts.len());
        let mut held: Vec<Stmt> = Vec::new();
        for st in stmts {
            if is_region(body, &st) {
                held.push(st);
                continue;
            }
            if !matches!(st.kind, StmtKind::Drop(_)) {
                out.append(&mut held);
            }
            out.push(st);
        }
        out.append(&mut held);
        body.blocks[b].stmts = out;
    }
}

/// Place every count operation in one body.
/// A field read of a local that comes after the store handing that local to
/// a container, moved to before the store.
///
/// `ring[i] = p; s += p.x` reads `p` after giving it away, so counting keeps
/// a reference for the read and drops it after: two operations a turn for a
/// field the store did not change. Read first, the store is `p`'s last use
/// and takes it over. Only for a store into an element, a cell or a binding,
/// and across statements that write no object and call nothing, which is
/// what keeps the field the one the read would have seen.
fn read_before_handing_over(body: &mut Body) {
    let quiet = |k: &StmtKind| match k {
        StmtKind::Assign(Place::Local(_), rv) => !matches!(rv, RValue::Call { .. }),
        StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => true,
        _ => false,
    };
    let names = |k: &StmtKind, l: LocalId| {
        let (reads, write) = statement_effects(k);
        write == Some(l) || reads.contains(&l)
    };
    for blk in &mut body.blocks {
        let mut i = 0;
        while i < blk.stmts.len() {
            let handed = match &blk.stmts[i].kind {
                // Into an element, a cell or a binding: never one of the
                // object's own fields, which a field store may be through an
                // alias, `p.self = p`.
                StmtKind::Assign(
                    Place::Index { base, .. } | Place::Cell(base),
                    RValue::Use(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))),
                ) if base != l => Some(*l),
                StmtKind::Assign(Place::Global(_), RValue::Use(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)))) => {
                    Some(*l)
                }
                _ => None,
            };
            let Some(l) = handed else {
                i += 1;
                continue;
            };
            let mut hoisted: Vec<usize> = Vec::new();
            let mut touched: Option<HashSet<LocalId>> = None;
            let mut j = i + 1;
            while j < blk.stmts.len() {
                let reads_field = match &blk.stmts[j].kind {
                    StmtKind::Assign(Place::Local(t), RValue::Load(Place::Field { base, .. }))
                    | StmtKind::Assign(Place::Local(t), RValue::Use(Operand::Copy(Place::Field { base, .. }))) => {
                        (*base == l && *t != l).then_some(*t)
                    }
                    _ => None,
                };
                if let Some(t) = reads_field {
                    let set = touched.get_or_insert_with(|| {
                        let mut s = HashSet::default();
                        for st in &blk.stmts[i..j] {
                            let (reads, write) = statement_effects(&st.kind);
                            s.extend(reads);
                            if let Some(w) = write {
                                s.insert(w);
                            }
                        }
                        s
                    });
                    if !set.contains(&t) {
                        hoisted.push(j);
                        j += 1;
                        continue;
                    }
                }
                if !quiet(&blk.stmts[j].kind) || names(&blk.stmts[j].kind, l) {
                    break;
                }
                if let Some(set) = &mut touched {
                    let (reads, write) = statement_effects(&blk.stmts[j].kind);
                    set.extend(reads);
                    if let Some(w) = write {
                        set.insert(w);
                    }
                }
                j += 1;
            }
            let hoisted_len = hoisted.len();
            if hoisted_len == 1 {
                blk.stmts[i..=hoisted[0]].rotate_right(1);
            } else if hoisted_len > 1 {
                let end = hoisted[hoisted_len - 1] + 1;
                let window = &mut blk.stmts[i..end];
                let window_len = window.len();
                let dummy_span = window[0].span;
                let mut is_hoisted = vec![false; window_len];
                for &h in &hoisted {
                    is_hoisted[h - i] = true;
                }
                let mut reordered = Vec::with_capacity(window_len);
                for &h in &hoisted {
                    reordered.push(std::mem::replace(
                        &mut window[h - i],
                        Stmt::new(StmtKind::StorageDead(0), dummy_span),
                    ));
                }
                for (off, &kept) in is_hoisted.iter().enumerate() {
                    if !kept {
                        reordered.push(std::mem::replace(
                            &mut window[off],
                            Stmt::new(StmtKind::StorageDead(0), dummy_span),
                        ));
                    }
                }
                for (slot, st) in window.iter_mut().zip(reordered) {
                    *slot = st;
                }
            }
            i += hoisted_len + 1;
        }
    }
}

/// Delete `StmtKind::Drop(Local(l))` statements where forward dataflow proves
/// `l` holds only `Const::Null` or `Const::Undef` (or was never assigned) on
/// every path reaching the drop.
///
/// Typical source: a large switch dispatcher (`ts.unknown.fn_call.*`) whose
/// per-arm typed locals are seeded to `Const::Undef` in `ENTRY` and dropped on
/// sibling arms by `edge_drops` when another arm conditionally initializes and
/// reads them.
fn eliminate_empty_drops(body: &mut Body, report: &mut Report) {
    let nb = body.blocks.len();
    let nl = body.locals.len();
    if nb == 0 || nl == 0 {
        return;
    }

    let has_local_drop = body.blocks.iter().any(|blk| {
        blk.stmts.iter().any(|st| {
            matches!(
                st.kind,
                StmtKind::Drop(Operand::Copy(Place::Local(_)) | Operand::Move(Place::Local(_)))
            )
        })
    });
    if !has_local_drop {
        return;
    }

    // Compact tracked locals to non-cell, non-boxed, rc-managed locals.
    // Anything outside this set is treated conservatively as `MaybeLive`.
    let mut local_to_compact = vec![u32::MAX; nl];
    let mut active = 0u32;
    for (li, d) in body.locals.iter().enumerate() {
        if !d.cell && !d.boxed && rc_managed(&d.ty) {
            local_to_compact[li] = active;
            active += 1;
        }
    }
    if active == 0 {
        return;
    }

    let words = (active as usize).div_ceil(64);
    const MAX_EMPTY_DROP_WORDS: usize = 1_048_576; // 8 MiB
    if nb.saturating_mul(words) > MAX_EMPTY_DROP_WORDS {
        return;
    }

    let order = body.rpo();
    if order.is_empty() {
        return;
    }
    let mut rank = vec![usize::MAX; nb];
    for (at, &b) in order.iter().enumerate() {
        rank[b as usize] = at;
    }

    #[inline]
    fn bit_get(bits: &[u64], ci: u32) -> bool {
        (bits[ci as usize / 64] >> (ci % 64)) & 1 != 0
    }
    #[inline]
    fn bit_set(bits: &mut [u64], ci: u32) {
        bits[ci as usize / 64] |= 1u64 << (ci % 64);
    }
    #[inline]
    fn bit_clear(bits: &mut [u64], ci: u32) {
        bits[ci as usize / 64] &= !(1u64 << (ci % 64));
    }

    let transfer_assign = |cur: &mut [u64], dst: LocalId, rv: &RValue| {
        let ci = local_to_compact.get(dst as usize).copied().unwrap_or(u32::MAX);
        if ci == u32::MAX {
            return;
        }
        let is_empty = match rv {
            RValue::Use(Operand::Const(Const::Null | Const::Undef)) => true,
            RValue::Use(Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)))
            | RValue::Load(Place::Local(src)) => {
                let sci = local_to_compact.get(*src as usize).copied().unwrap_or(u32::MAX);
                sci != u32::MAX && !bit_get(cur, sci)
            }
            _ => false,
        };
        if is_empty {
            bit_clear(cur, ci);
        } else {
            bit_set(cur, ci);
        }
    };

    // Bit = 0 means `DefinitelyEmpty` (provably Null/Undef/unassigned);
    // Bit = 1 means `MaybeLive`. Join is bitwise OR.
    let mut in_live = vec![0u64; nb * words];
    let entry_base = ENTRY as usize * words;
    for &p in &body.params {
        let ci = local_to_compact.get(p as usize).copied().unwrap_or(u32::MAX);
        if ci != u32::MAX {
            bit_set(&mut in_live[entry_base..entry_base + words], ci);
        }
    }

    let mut reached = vec![false; nb];
    reached[ENTRY as usize] = true;
    let mut work: std::collections::BTreeSet<usize> = std::collections::BTreeSet::new();
    work.insert(rank[ENTRY as usize]);
    let mut cur = vec![0u64; words];
    let mut edge = vec![0u64; words];

    while let Some(first) = work.pop_first() {
        let at = order[first];
        let blk = &body.blocks[at as usize];
        let base = at as usize * words;
        cur.copy_from_slice(&in_live[base..base + words]);
        for st in &blk.stmts {
            if let StmtKind::Assign(Place::Local(dst), rv) = &st.kind {
                transfer_assign(&mut cur, *dst, rv);
            }
        }
        for next in blk.term.successors() {
            edge.copy_from_slice(&cur);
            if let Term::Call { ret, .. } | Term::Await { ret, .. } = &blk.term
                && *ret == next
                && let Some(l) = terminator_writes(&blk.term)
            {
                let ci = local_to_compact.get(l as usize).copied().unwrap_or(u32::MAX);
                if ci != u32::MAX {
                    bit_set(&mut edge, ci);
                }
            }
            let nbase = next as usize * words;
            let mut changed = !reached[next as usize];
            for w in 0..words {
                let old = in_live[nbase + w];
                let new = old | edge[w];
                if new != old {
                    in_live[nbase + w] = new;
                    changed = true;
                }
            }
            if changed {
                reached[next as usize] = true;
                let r = rank[next as usize];
                if r != usize::MAX {
                    work.insert(r);
                }
            }
        }
    }

    for &b in &order {
        if !reached[b as usize] {
            continue;
        }
        let base = b as usize * words;
        cur.copy_from_slice(&in_live[base..base + words]);
        body.blocks[b as usize].stmts.retain(|st| match &st.kind {
            StmtKind::Drop(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) => {
                let ci = local_to_compact.get(*l as usize).copied().unwrap_or(u32::MAX);
                if ci != u32::MAX && !bit_get(&cur, ci) {
                    report.drops = report.drops.saturating_sub(1);
                    false
                } else {
                    true
                }
            }
            StmtKind::Assign(Place::Local(dst), rv) => {
                transfer_assign(&mut cur, *dst, rv);
                true
            }
            _ => true,
        });
    }
}

pub fn count(body: &mut Body, program: &Program) -> Report {
    let broke_trust = program.prepare_body(body);
    let mut report = count_prepared(body, program);
    report.broke_trust = broke_trust;
    report
}

pub fn count_prepared(body: &mut Body, program: &Program) -> Report {
    let mut report = Report { dups: 0, drops: 0, cancelled: 0, broke_trust: false };
    // A body that owns nothing counted and overwrites nothing counted has
    // nothing to do, which is most of what makes this pass cheap.
    let any_counted = (0..body.locals.len() as LocalId).any(|l| counted(body, l));
    if !any_counted && !program.overwrites_a_counted_slot(body) {
        return report;
    }
    let plan = {
        let cx = Ctx::new(body, program, program.answers.contains_key(&body.name));
        settle(&cx)
    };
    let fresh_zero_inits = find_fresh_zero_field_inits_body(body);
    let mut pending: Vec<(BlockId, Post)> = Vec::new();
    for b in 0..body.blocks.len() as BlockId {
        if let Some(post) = rewrite_block(body, b, &plan, program, &fresh_zero_inits[b as usize], &mut report) {
            pending.push((b, post));
        }
    }
    edge_drops(body, &plan, &mut report);
    let mut arrivals = vec![0u32; body.blocks.len()];
    for block in &body.blocks {
        for s in block.term.successors() {
            if let Some(c) = arrivals.get_mut(s as usize) {
                *c += 1;
            }
        }
    }
    for (b, post) in pending {
        place_after(body, b, post, &arrivals, &mut report);
    }
    seed(body, &plan, program, &mut report);
    for (l, k) in plan.kind.iter().enumerate() {
        if *k == Kind::Borrowed {
            body.locals[l].borrowed = true;
        }
    }
    regions_last(body);
    coalesce(body, program, &mut report);
    hand_over(body, program, &mut report);
    eliminate_empty_drops(body, &mut report);
    report
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::infer::Analysis;
    use oxc_span::Span;

    #[test]
    fn borrowed_stack_iface_skips_dup_and_drop_symmetrically() {
        let mut body = Body::new("f".into(), (Ty::Void, Repr::Int));
        let x = body.new_local(Ty::Shape(0), Repr::F64, None);
        let w = body.new_local(Ty::Iface(1), Repr::F64, None);
        body.params.push(x);
        let bb = body.new_block();
        body.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(x)),
                        vtable: "vt.1.shape_0".into(),
                        on_stack: true,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Bound { witness: Operand::Copy(Place::Local(w)), view: 1, slot: 0 },
                    args: vec![Operand::Const(Const::Int(0))],
                }),
                Span::default(),
            ),
        ]);
        body.blocks[bb as usize].term = Term::Return(None);

        let analysis = Analysis::default();
        let witnesses = std::collections::BTreeMap::new();
        let program = Program::new(&analysis, &[], &[], &[], std::slice::from_ref(&body), &witnesses, HashSet::default());
        let report = count(&mut body, &program);

        assert!(body.locals[w as usize].on_stack);
        assert!(body.locals[w as usize].closed);
        assert!(body.locals[w as usize].borrowed);
        assert_eq!(body.locals[w as usize].borrows, Some(x));
        assert_eq!(report.dups, 0);
        assert_eq!(report.drops, 0);
    }

    #[test]
    fn stack_iface_stays_owned_when_underlying_local_is_overwritten() {
        let mut body = Body::new("g".into(), (Ty::Void, Repr::Int));
        let x = body.new_local(Ty::Shape(0), Repr::F64, None);
        let y = body.new_local(Ty::Shape(0), Repr::F64, None);
        let w = body.new_local(Ty::Iface(1), Repr::F64, None);
        body.params.extend([x, y]);
        let bb = body.new_block();
        body.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(x)),
                        vtable: "vt.1.shape_0".into(),
                        on_stack: true,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
            // Overwrite `x` while `w` is still live: `w` MUST NOT borrow `x`.
            Stmt::new(
                StmtKind::Assign(Place::Local(x), RValue::Use(Operand::Copy(Place::Local(y)))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Bound { witness: Operand::Copy(Place::Local(w)), view: 1, slot: 0 },
                    args: vec![Operand::Const(Const::Int(0))],
                }),
                Span::default(),
            ),
        ]);
        body.blocks[bb as usize].term = Term::Return(None);

        let analysis = Analysis::default();
        let witnesses = std::collections::BTreeMap::new();
        let program = Program::new(&analysis, &[], &[], &[], std::slice::from_ref(&body), &witnesses, HashSet::default());
        let _report = count(&mut body, &program);

        assert!(body.locals[w as usize].on_stack);
        assert!(!body.locals[w as usize].closed);
        assert!(!body.locals[w as usize].borrowed);
        assert_eq!(body.locals[w as usize].borrows, None);
        // Must have a Dup(x) before IfaceNew and a Drop(w) after the bound call.
        let has_dup_x = body.blocks[0].stmts.iter().any(|s| {
            matches!(s.kind, StmtKind::Dup(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) if l == x)
        });
        let has_drop_w = body.blocks[0].stmts.iter().any(|s| {
            matches!(s.kind, StmtKind::Drop(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l))) if l == w)
        });
        assert!(has_dup_x);
        assert!(has_drop_w);
    }

    #[test]
    fn coalesce_cancels_dup_tobits_drop_and_dup_ifacenew_drop() {
        let mut body = Body::new("yield_and_wrap".into(), (Ty::Iface(2), Repr::F64));
        let x = body.new_local(Ty::Iface(1), Repr::F64, None);
        let bits = body.new_local(Ty::Num, Repr::Int, None);
        let w = body.new_local(Ty::Iface(2), Repr::F64, None);
        let bb = body.new_block();
        body.blocks[bb as usize].stmts.extend([
            Stmt::new(StmtKind::Dup(Operand::Copy(Place::Local(x))), Span::default()),
            Stmt::new(
                StmtKind::Assign(Place::Local(bits), RValue::ToBits(Operand::Copy(Place::Local(x)))),
                Span::default(),
            ),
            Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(x))), Span::default()),
            Stmt::new(StmtKind::Dup(Operand::Copy(Place::Local(x))), Span::default()),
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(w),
                    RValue::IfaceNew {
                        value: Operand::Copy(Place::Local(x)),
                        vtable: "vt.2.iface_1".into(),
                        on_stack: false,
                        unwrapped: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(x))), Span::default()),
        ]);
        body.blocks[bb as usize].term = Term::Return(Some(Operand::Move(Place::Local(w))));

        let analysis = Analysis::default();
        let witnesses = std::collections::BTreeMap::new();
        let program = Program::new(&analysis, &[], &[], &[], &[], &witnesses, HashSet::default());
        let mut report = Report { dups: 2, drops: 2, cancelled: 0, broke_trust: false };
        coalesce(&mut body, &program, &mut report);

        assert_eq!(report.dups, 0);
        assert_eq!(report.drops, 0);
        assert_eq!(report.cancelled, 2);
        assert!(body.blocks[0]
            .stmts
            .iter()
            .all(|s| !matches!(s.kind, StmtKind::Dup(_) | StmtKind::Drop(_))));
    }

    #[test]
    fn coalesce_cancels_dup_sum_view_tobits_drop_owner() {
        let mut body = Body::new("sum_yield".into(), (Ty::Void, Repr::Int));
        let x = body.new_local(Ty::Iface(1), Repr::F64, None);
        let s = body.new_local(Ty::Unknown, Repr::F64, None);
        let bits = body.new_local(Ty::Num, Repr::Int, None);
        let bb = body.new_block();
        body.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(s),
                    RValue::SumNew {
                        tag: 1,
                        slot: crate::ty::SumSlot::Ptr,
                        value: Operand::Copy(Place::Local(x)),
                        desc: None,
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            Stmt::new(StmtKind::Dup(Operand::Copy(Place::Local(s))), Span::default()),
            Stmt::new(
                StmtKind::Assign(Place::Local(bits), RValue::ToBits(Operand::Copy(Place::Local(s)))),
                Span::default(),
            ),
            Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(x))), Span::default()),
        ]);
        body.blocks[bb as usize].term = Term::Return(None);

        let analysis = Analysis::default();
        let witnesses = std::collections::BTreeMap::new();
        let program = Program::new(&analysis, &[], &[], &[], &[], &witnesses, HashSet::default());
        let mut report = Report { dups: 1, drops: 1, cancelled: 0, broke_trust: false };
        coalesce(&mut body, &program, &mut report);

        assert_eq!(report.dups, 0);
        assert_eq!(report.drops, 0);
        assert_eq!(report.cancelled, 1);
    }

    #[test]
    fn overwriting_borrowed_cell_drops_previous_payload() {
        // A real `TsCell` (`cell = true`) whose pointer borrows from a region
        // (e.g. an inlined closure's captured cell from a region-allocated
        // closure) still owns its heap payload and must release the previous
        // value when overwritten.
        let mut body = Body::new("cell_overwrite".into(), (Ty::Void, Repr::Int));
        let region = body.new_local(Ty::Region, Repr::F64, None);
        let cell = body.new_local(Ty::Str, Repr::F64, None);
        body.locals[cell as usize].cell = true;
        body.locals[cell as usize].boxed = true;
        body.locals[cell as usize].borrows = Some(region);
        let val = body.new_local(Ty::Str, Repr::F64, None);
        body.params.extend([region, cell, val]);
        let bb = body.new_block();
        body.blocks[bb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Cell(cell),
                RValue::Use(Operand::Copy(Place::Local(val))),
            ),
            Span::default(),
        ));
        body.blocks[bb as usize].term = Term::Return(None);

        let analysis = Analysis::default();
        let witnesses = std::collections::BTreeMap::new();
        let program = Program::new(&analysis, &[], &[], &[], std::slice::from_ref(&body), &witnesses, HashSet::default());
        let report = count(&mut body, &program);

        let has_load_old = body.blocks[0].stmts.iter().any(|s| {
            matches!(&s.kind, StmtKind::Assign(Place::Local(_), RValue::Load(Place::Cell(c))) if *c == cell)
        });
        let has_drop_old = body.blocks[0].stmts.iter().any(|s| matches!(s.kind, StmtKind::Drop(_)));
        assert!(has_load_old, "must load overwritten payload before cell store");
        assert!(has_drop_old, "must drop overwritten payload after cell store");
        assert!(report.drops >= 1);
    }

    #[test]
    fn coalesce_cancels_drop_flag_pair_when_flag_provably_true() {
        // Cross-block + same-block: `bb0` sets `flag = true` and jumps to `bb1`,
        // which does `Dup(x); bits = ToBits(x); Drop(x)`. `flag` is provably true
        // across the pair, so `Dup(x)` + `Drop(x)` cancels cleanly.
        let mut body = Body::new("yield_drop_flag_true".into(), (Ty::Void, Repr::Int));
        let x = body.new_local(Ty::Iface(1), Repr::F64, None);
        let flag = body.new_local(Ty::Bool, Repr::Int, None);
        let bits = body.new_local(Ty::Num, Repr::Int, None);
        body.locals[x as usize].drop_flag = Some(flag);

        let bb0 = body.new_block();
        let bb1 = body.new_block();
        body.blocks[bb0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(flag), RValue::Use(Operand::Const(Const::Bool(true)))),
            Span::default(),
        ));
        body.blocks[bb0 as usize].term = Term::Goto(bb1);
        body.blocks[bb1 as usize].stmts.extend([
            Stmt::new(StmtKind::Dup(Operand::Copy(Place::Local(x))), Span::default()),
            Stmt::new(
                StmtKind::Assign(Place::Local(bits), RValue::ToBits(Operand::Copy(Place::Local(x)))),
                Span::default(),
            ),
            Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(x))), Span::default()),
        ]);
        body.blocks[bb1 as usize].term = Term::Return(None);

        let analysis = Analysis::default();
        let witnesses = std::collections::BTreeMap::new();
        let program = Program::new(&analysis, &[], &[], &[], &[], &witnesses, HashSet::default());
        let mut report = Report { dups: 1, drops: 1, cancelled: 0, broke_trust: false };
        coalesce(&mut body, &program, &mut report);

        assert_eq!(report.dups, 0);
        assert_eq!(report.drops, 0);
        assert_eq!(report.cancelled, 1);
        assert_eq!(body.blocks[bb1 as usize].stmts.len(), 1);
        assert!(matches!(
            body.blocks[bb1 as usize].stmts[0].kind,
            StmtKind::Assign(Place::Local(l), RValue::ToBits(_)) if l == bits
        ));
    }

    #[test]
    fn coalesce_keeps_drop_flag_pair_when_flag_may_be_false() {
        // When `flag` is only true on one branch reaching `bb_join`, `Drop(x)`
        // may be a no-op at runtime while `Dup(x)` is unconditional — must NOT cancel.
        let mut body = Body::new("yield_drop_flag_maybe_false".into(), (Ty::Void, Repr::Int));
        let cond = body.new_local(Ty::Bool, Repr::Int, None);
        let x = body.new_local(Ty::Iface(1), Repr::F64, None);
        let flag = body.new_local(Ty::Bool, Repr::Int, None);
        let bits = body.new_local(Ty::Num, Repr::Int, None);
        body.params.push(cond);
        body.locals[x as usize].drop_flag = Some(flag);

        let bb0 = body.new_block();
        let bb_t = body.new_block();
        let bb_f = body.new_block();
        let bb_join = body.new_block();
        body.blocks[bb0 as usize].term =
            Term::If { cond: Operand::Copy(Place::Local(cond)), then: bb_t, else_: bb_f };
        body.blocks[bb_t as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(flag), RValue::Use(Operand::Const(Const::Bool(true)))),
            Span::default(),
        ));
        body.blocks[bb_t as usize].term = Term::Goto(bb_join);
        body.blocks[bb_f as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(flag), RValue::Use(Operand::Const(Const::Bool(false)))),
            Span::default(),
        ));
        body.blocks[bb_f as usize].term = Term::Goto(bb_join);
        body.blocks[bb_join as usize].stmts.extend([
            Stmt::new(StmtKind::Dup(Operand::Copy(Place::Local(x))), Span::default()),
            Stmt::new(
                StmtKind::Assign(Place::Local(bits), RValue::ToBits(Operand::Copy(Place::Local(x)))),
                Span::default(),
            ),
            Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(x))), Span::default()),
        ]);
        body.blocks[bb_join as usize].term = Term::Return(None);

        let analysis = Analysis::default();
        let witnesses = std::collections::BTreeMap::new();
        let program = Program::new(&analysis, &[], &[], &[], &[], &witnesses, HashSet::default());
        let mut report = Report { dups: 1, drops: 1, cancelled: 0, broke_trust: false };
        coalesce(&mut body, &program, &mut report);

        assert_eq!(report.dups, 1);
        assert_eq!(report.drops, 1);
        assert_eq!(report.cancelled, 0);
        assert_eq!(body.blocks[bb_join as usize].stmts.len(), 3);
    }

    #[test]
    fn eliminate_empty_drops_removes_untaken_switch_arm_drops_and_keeps_live_drops() {
        // Models `ts.unknown.fn_call.*`: `x` is seeded to `Undef` in `bb0`,
        // conditionally initialized & read in `arm1` (making `x` live_in to `arm1`
        // and live_out of `bb0`), and never touched in `arm2`. `edge_drops` inserts
        // `Drop(x)` at `arm2`, which `eliminate_empty_drops` must remove while
        // preserving `Drop(x)` on the live path in `arm1_use`.
        let mut body = Body::new("switch_empty_drop".into(), (Ty::Num, Repr::F64));
        let tag = body.new_local(Ty::Num, Repr::Int, None);
        let has_arg = body.new_local(Ty::Bool, Repr::Int, None);
        let x = body.new_local(Ty::Shape(1), Repr::F64, None);
        let res = body.new_local(Ty::Num, Repr::F64, None);
        body.params.extend([tag, has_arg]);

        let bb0 = body.new_block();
        let arm1 = body.new_block();
        let arm1_set = body.new_block();
        let arm1_use = body.new_block();
        let arm2 = body.new_block();

        body.blocks[bb0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(x), RValue::Use(Operand::Const(Const::Undef))),
            Span::default(),
        ));
        body.blocks[bb0 as usize].term = Term::Switch {
            scrutinee: Operand::Copy(Place::Local(tag)),
            arms: vec![(Const::Int(1), arm1)],
            default: arm2,
        };
        body.blocks[arm1 as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(has_arg)),
            then: arm1_set,
            else_: arm1_use,
        };
        body.blocks[arm1_set as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(x),
                RValue::Object {
                    shape: 1,
                    fields: Vec::new(),
                    on_stack: false,
                    present: Presence::all(),
                    spread: Vec::new(),
                },
            ),
            Span::default(),
        ));
        body.blocks[arm1_set as usize].term = Term::Goto(arm1_use);
        body.blocks[arm1_use as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(res),
                RValue::Load(Place::Field { base: x, index: 0, owner: FieldOwner::Shape(1) }),
            ),
            Span::default(),
        ));
        body.blocks[arm1_use as usize].term = Term::Return(Some(Operand::Copy(Place::Local(res))));
        body.blocks[arm2 as usize].term =
            Term::Return(Some(Operand::Const(Const::F64(0.0_f64.to_bits()))));

        let analysis = Analysis::default();
        let witnesses = std::collections::BTreeMap::new();
        let program = Program::new(
            &analysis,
            &[],
            &[],
            &[],
            std::slice::from_ref(&body),
            &witnesses,
            HashSet::default(),
        );
        let _report = count(&mut body, &program);

        assert!(crate::verify::verify(&body).is_ok());
        let drops_x = |bb: BlockId| {
            body.blocks[bb as usize].stmts.iter().any(|s| {
                matches!(
                    s.kind,
                    StmtKind::Drop(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)))
                        if l == x
                )
            })
        };
        assert!(!drops_x(arm2), "untaken switch arm must not drop provably-Undef local");
        assert!(drops_x(arm1_use), "live path must still drop x");
    }

    #[test]
    fn cursor_borrow_stays_borrowed_for_direct_and_temp_self_step() {
        // Direct and temp-mediated `node = root.head; while (cond) { sum += node.val; node = node.next; }`
        for via_temp in [false, true] {
            let mut body = Body::new("walk_list".into(), (Ty::Num, Repr::F64));
            let root = body.new_local(Ty::Shape(0), Repr::F64, None);
            let cond = body.new_local(Ty::Bool, Repr::Int, None);
            let node = body.new_local(Ty::Shape(0), Repr::F64, None);
            let next_tmp = body.new_local(Ty::Shape(0), Repr::F64, None);
            let val = body.new_local(Ty::Num, Repr::F64, None);
            let sum = body.new_local(Ty::Num, Repr::F64, None);
            body.params.extend([root, cond]);

            let b_entry = body.new_block();
            let b_head = body.new_block();
            let b_body = body.new_block();
            let b_exit = body.new_block();

            body.blocks[b_entry as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Assign(Place::Local(sum), RValue::Use(Operand::Const(Const::F64(0.0_f64.to_bits())))),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(node),
                        RValue::Load(Place::Field { base: root, index: 0, owner: FieldOwner::Shape(0) }),
                    ),
                    Span::default(),
                ),
            ]);
            body.blocks[b_entry as usize].term = Term::Goto(b_head);
            body.blocks[b_head as usize].term = Term::If {
                cond: Operand::Copy(Place::Local(cond)),
                then: b_body,
                else_: b_exit,
            };
            body.blocks[b_body as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(val),
                        RValue::Load(Place::Field { base: node, index: 1, owner: FieldOwner::Shape(0) }),
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(sum),
                        RValue::Binary(
                            BinOp::Add,
                            Operand::Copy(Place::Local(sum)),
                            Operand::Copy(Place::Local(val)),
                        ),
                    ),
                    Span::default(),
                ),
            ]);
            if via_temp {
                body.blocks[b_body as usize].stmts.extend([
                    Stmt::new(
                        StmtKind::Assign(
                            Place::Local(next_tmp),
                            RValue::Load(Place::Field { base: node, index: 0, owner: FieldOwner::Shape(0) }),
                        ),
                        Span::default(),
                    ),
                    Stmt::new(
                        StmtKind::Assign(Place::Local(node), RValue::Use(Operand::Copy(Place::Local(next_tmp)))),
                        Span::default(),
                    ),
                ]);
            } else {
                body.blocks[b_body as usize].stmts.push(Stmt::new(
                    StmtKind::Assign(
                        Place::Local(node),
                        RValue::Load(Place::Field { base: node, index: 0, owner: FieldOwner::Shape(0) }),
                    ),
                    Span::default(),
                ));
            }
            body.blocks[b_body as usize].term = Term::Goto(b_head);
            body.blocks[b_exit as usize].term = Term::Return(Some(Operand::Copy(Place::Local(sum))));

            let analysis = Analysis::default();
            let witnesses = std::collections::BTreeMap::new();
            let program = Program::new(
                &analysis,
                &[],
                &[],
                &[],
                std::slice::from_ref(&body),
                &witnesses,
                HashSet::default(),
            );
            let report = count(&mut body, &program);

            assert!(body.locals[node as usize].borrowed, "cursor should be borrowed (via_temp={via_temp})");
            assert_eq!(report.dups, 0, "cursor loop should emit 0 dups (via_temp={via_temp})");
            assert_eq!(report.drops, 0, "cursor loop should emit 0 drops (via_temp={via_temp})");
        }
    }

    #[test]
    fn cursor_borrow_falls_back_to_owned_on_step_mutation_or_consume() {
        // Case 1: mutating the stepped field inside the loop must promote `node` to Owned.
        {
            let mut body = Body::new("mutate_next".into(), (Ty::Void, Repr::Int));
            let root = body.new_local(Ty::Shape(0), Repr::F64, None);
            let other = body.new_local(Ty::Shape(0), Repr::F64, None);
            let cond = body.new_local(Ty::Bool, Repr::Int, None);
            let node = body.new_local(Ty::Shape(0), Repr::F64, None);
            body.params.extend([root, other, cond]);

            let b_entry = body.new_block();
            let b_head = body.new_block();
            let b_body = body.new_block();
            let b_exit = body.new_block();

            body.blocks[b_entry as usize].stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(node),
                    RValue::Load(Place::Field { base: root, index: 0, owner: FieldOwner::Shape(0) }),
                ),
                Span::default(),
            ));
            body.blocks[b_entry as usize].term = Term::Goto(b_head);
            body.blocks[b_head as usize].term = Term::If {
                cond: Operand::Copy(Place::Local(cond)),
                then: b_body,
                else_: b_exit,
            };
            body.blocks[b_body as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Assign(
                        Place::Field { base: node, index: 0, owner: FieldOwner::Shape(0) },
                        RValue::Use(Operand::Copy(Place::Local(other))),
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(node),
                        RValue::Load(Place::Field { base: node, index: 0, owner: FieldOwner::Shape(0) }),
                    ),
                    Span::default(),
                ),
            ]);
            body.blocks[b_body as usize].term = Term::Goto(b_head);
            body.blocks[b_exit as usize].term = Term::Return(None);

            let analysis = Analysis::default();
            let witnesses = std::collections::BTreeMap::new();
            let program = Program::new(
                &analysis,
                &[],
                &[],
                &[],
                std::slice::from_ref(&body),
                &witnesses,
                HashSet::default(),
            );
            let _report = count(&mut body, &program);
            assert!(!body.locals[node as usize].borrowed, "mutating .next must demote cursor to Owned");
        }

        // Case 2: returning the cursor consumes it and must promote `node` to Owned.
        {
            let mut body = Body::new("return_cursor".into(), (Ty::Shape(0), Repr::F64));
            let root = body.new_local(Ty::Shape(0), Repr::F64, None);
            let cond = body.new_local(Ty::Bool, Repr::Int, None);
            let node = body.new_local(Ty::Shape(0), Repr::F64, None);
            body.params.extend([root, cond]);

            let b_entry = body.new_block();
            let b_head = body.new_block();
            let b_body = body.new_block();
            let b_exit = body.new_block();

            body.blocks[b_entry as usize].stmts.push(Stmt::new(
                StmtKind::Assign(Place::Local(node), RValue::Use(Operand::Copy(Place::Local(root)))),
                Span::default(),
            ));
            body.blocks[b_entry as usize].term = Term::Goto(b_head);
            body.blocks[b_head as usize].term = Term::If {
                cond: Operand::Copy(Place::Local(cond)),
                then: b_body,
                else_: b_exit,
            };
            body.blocks[b_body as usize].stmts.push(Stmt::new(
                StmtKind::Assign(
                    Place::Local(node),
                    RValue::Load(Place::Field { base: node, index: 0, owner: FieldOwner::Shape(0) }),
                ),
                Span::default(),
            ));
            body.blocks[b_body as usize].term = Term::Goto(b_head);
            body.blocks[b_exit as usize].term = Term::Return(Some(Operand::Copy(Place::Local(node))));

            let analysis = Analysis::default();
            let witnesses = std::collections::BTreeMap::new();
            let program = Program::new(
                &analysis,
                &[],
                &[],
                &[],
                std::slice::from_ref(&body),
                &witnesses,
                HashSet::default(),
            );
            let _report = count(&mut body, &program);
            assert!(!body.locals[node as usize].borrowed, "consumed cursor must be Owned");
        }
    }

    #[test]
    fn bound_call_effect_resolution_preserves_borrow_unless_opaque_or_mutating() {
        // Pure witness target: reads only, writes nothing.
        let mut pure_target = Body::new("vt_pure_fn".into(), (Ty::Num, Repr::F64));
        let p0 = pure_target.new_local(Ty::Shape(0), Repr::F64, None);
        pure_target.params.push(p0);
        let pbb = pure_target.new_block();
        pure_target.blocks[pbb as usize].term =
            Term::Return(Some(Operand::Const(Const::F64(1.0_f64.to_bits()))));

        // Mutating witness target: writes Shape(0) field 0 (same field the caller borrows).
        let mut mut_target = Body::new("vt_mut_fn".into(), (Ty::Void, Repr::Int));
        let m0 = mut_target.new_local(Ty::Shape(0), Repr::F64, None);
        let m1 = mut_target.new_local(Ty::Str, Repr::F64, None);
        mut_target.params.extend([m0, m1]);
        let mbb = mut_target.new_block();
        mut_target.blocks[mbb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Field { base: m0, index: 0, owner: FieldOwner::Shape(0) },
                RValue::Use(Operand::Copy(Place::Local(m1))),
            ),
            Span::default(),
        ));
        mut_target.blocks[mbb as usize].term = Term::Return(None);

        let build_caller = || {
            let mut caller = Body::new("caller".into(), (Ty::Str, Repr::F64));
            let obj = caller.new_local(Ty::Shape(0), Repr::F64, None);
            let w = caller.new_local(Ty::Iface(1), Repr::F64, None);
            let s = caller.new_local(Ty::Str, Repr::F64, None);
            let sink = caller.new_local(Ty::Num, Repr::Int, None);
            caller.params.extend([obj, w]);
            let bb = caller.new_block();
            caller.blocks[bb as usize].stmts.extend([
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(s),
                        RValue::Load(Place::Field { base: obj, index: 0, owner: FieldOwner::Shape(0) }),
                    ),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Eval(RValue::Call {
                        func: Callee::Bound { witness: Operand::Copy(Place::Local(w)), view: 1, slot: 0 },
                        args: vec![Operand::Const(Const::Int(0))],
                    }),
                    Span::default(),
                ),
                Stmt::new(
                    StmtKind::Assign(Place::Local(sink), RValue::Len(Operand::Copy(Place::Local(s)))),
                    Span::default(),
                ),
            ]);
            caller.blocks[bb as usize].term = Term::Return(Some(Operand::Const(Const::Str(0))));
            (caller, s)
        };

        // Case 1: witness table for view 1 slot 0 resolves to `vt_pure_fn` -> `s` stays Borrowed.
        {
            let (mut caller, s) = build_caller();
            let bodies = vec![caller.clone(), pure_target.clone(), mut_target.clone()];
            let mut witnesses = std::collections::BTreeMap::new();
            witnesses.insert(
                "vt.1.shape0".into(),
                WitnessTable {
                    receiver: Ty::Shape(0),
                    value: None,
                    entries: vec![Some("vt_pure_fn".into())],
                    properties: Vec::new(),
                    view: Some(1),
                    unwrapped: true,
                },
            );
            let analysis = Analysis::default();
            let program = Program::new(&analysis, &[], &[], &[], &bodies, &witnesses, HashSet::default());
            let report = count(&mut caller, &program);
            assert!(caller.locals[s as usize].borrowed, "pure Callee::Bound must preserve borrow");
            assert_eq!(report.dups, 0);
            assert_eq!(report.drops, 0);
        }

        // Case 2: witness table for view 1 has `receiver == Ty::Unknown` -> opaque (universe includes `vt_mut_fn`) -> `s` becomes Owned.
        {
            let (mut caller, s) = build_caller();
            let bodies = vec![caller.clone(), pure_target.clone(), mut_target.clone()];
            let mut witnesses = std::collections::BTreeMap::new();
            witnesses.insert(
                "vt.1.shape0".into(),
                WitnessTable {
                    receiver: Ty::Shape(0),
                    value: None,
                    entries: vec![Some("vt_pure_fn".into())],
                    properties: Vec::new(),
                    view: Some(1),
                    unwrapped: true,
                },
            );
            witnesses.insert(
                "vt.1.unknown".into(),
                WitnessTable {
                    receiver: Ty::Unknown,
                    value: None,
                    entries: vec![Some("vt_pure_fn".into())],
                    properties: Vec::new(),
                    view: Some(1),
                    unwrapped: false,
                },
            );
            let analysis = Analysis::default();
            let program = Program::new(&analysis, &[], &[], &[], &bodies, &witnesses, HashSet::default());
            let _report = count(&mut caller, &program);
            assert!(!caller.locals[s as usize].borrowed, "Unknown receiver witness must be treated as opaque");
        }
    }

    #[test]
    fn coalesce_allows_pure_readonly_static_call_unless_consuming_alias() {
        let mut pure_fn = Body::new("pure_read".into(), (Ty::Num, Repr::F64));
        let p0 = pure_fn.new_local(Ty::Str, Repr::F64, None);
        pure_fn.params.push(p0);
        let pbb = pure_fn.new_block();
        pure_fn.blocks[pbb as usize].term =
            Term::Return(Some(Operand::Const(Const::F64(42.0_f64.to_bits()))));

        let mut impure_fn = Body::new("impure_write".into(), (Ty::Num, Repr::F64));
        let ip0 = impure_fn.new_local(Ty::Str, Repr::F64, None);
        impure_fn.params.push(ip0);
        let ibb = impure_fn.new_block();
        impure_fn.blocks[ibb as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Global("g.side".into()),
                RValue::Use(Operand::Const(Const::F64(1.0_f64.to_bits()))),
            ),
            Span::default(),
        ));
        impure_fn.blocks[ibb as usize].term =
            Term::Return(Some(Operand::Const(Const::F64(1.0_f64.to_bits()))));

        let make_caller = |callee: &str| {
            let mut body = Body::new("caller".into(), (Ty::Num, Repr::F64));
            let x = body.new_local(Ty::Str, Repr::F64, None);
            let res = body.new_local(Ty::Num, Repr::F64, None);
            body.params.push(x);
            let bb = body.new_block();
            body.blocks[bb as usize].stmts.extend([
                Stmt::new(StmtKind::Dup(Operand::Copy(Place::Local(x))), Span::default()),
                Stmt::new(
                    StmtKind::Assign(
                        Place::Local(res),
                        RValue::Call {
                            func: Callee::Static(callee.into()),
                            args: vec![Operand::Copy(Place::Local(x))],
                        },
                    ),
                    Span::default(),
                ),
                Stmt::new(StmtKind::Drop(Operand::Copy(Place::Local(x))), Span::default()),
            ]);
            body.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(res))));
            body
        };

        let bodies = vec![pure_fn, impure_fn];
        let analysis = Analysis::default();
        let witnesses = std::collections::BTreeMap::new();
        let mut program = Program::new(&analysis, &[], &[], &[], &bodies, &witnesses, HashSet::default());

        assert!(program.effects.is_pure_readonly("pure_read"));
        assert!(!program.effects.is_pure_readonly("impure_write"));

        // Case 1: pure_read borrows its arg -> Dup + Drop cancel!
        let mut b1 = make_caller("pure_read");
        let mut r1 = Report { dups: 1, drops: 1, cancelled: 0, broke_trust: false };
        coalesce(&mut b1, &program, &mut r1);
        assert_eq!(r1.cancelled, 1);
        assert_eq!(r1.dups, 0);
        assert_eq!(r1.drops, 0);

        // Case 2: impure_write mutates a global -> must NOT cancel!
        let mut b2 = make_caller("impure_write");
        let mut r2 = Report { dups: 1, drops: 1, cancelled: 0, broke_trust: false };
        coalesce(&mut b2, &program, &mut r2);
        assert_eq!(r2.cancelled, 0);
        assert_eq!(r2.dups, 1);
        assert_eq!(r2.drops, 1);

        // Case 3: pure_read takes arg 0 owned -> must NOT cancel!
        program.owned_params.insert("pure_read".into(), vec![true]);
        let mut b3 = make_caller("pure_read");
        let mut r3 = Report { dups: 1, drops: 1, cancelled: 0, broke_trust: false };
        coalesce(&mut b3, &program, &mut r3);
        assert_eq!(r3.cancelled, 0);
        assert_eq!(r3.dups, 1);
        assert_eq!(r3.drops, 1);
    }

    #[test]
    fn borrow_looks_through_single_def_frozen_global_copies() {
        // Two separate single-def locals loaded from a stable global copied into one shared
        // local across two branches/loops: `shared` must stay Borrowed with 0 dups/drops.
        let mut main = Body::new("main".into(), (Ty::Void, Repr::Int));
        main.is_entry = true;
        let cond = main.new_local(Ty::Bool, Repr::Int, None);
        let h1 = main.new_local(Ty::Str, Repr::F64, None);
        let h2 = main.new_local(Ty::Str, Repr::F64, None);
        let shared = main.new_local(Ty::Str, Repr::F64, None);
        let len_sink = main.new_local(Ty::Num, Repr::Int, None);

        let b_entry = main.new_block();
        let b_left = main.new_block();
        let b_right = main.new_block();
        let b_join = main.new_block();

        main.blocks[b_entry as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Global("g.frozen".into()),
                    RValue::Use(Operand::Const(Const::Str(0))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(cond), RValue::Use(Operand::Const(Const::Bool(true)))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(h1), RValue::Load(Place::Global("g.frozen".into()))),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(Place::Local(h2), RValue::Load(Place::Global("g.frozen".into()))),
                Span::default(),
            ),
        ]);
        main.blocks[b_entry as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(cond)),
            then: b_left,
            else_: b_right,
        };
        main.blocks[b_left as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(shared), RValue::Use(Operand::Copy(Place::Local(h1)))),
            Span::default(),
        ));
        main.blocks[b_left as usize].term = Term::Goto(b_join);
        main.blocks[b_right as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(shared), RValue::Use(Operand::Copy(Place::Local(h2)))),
            Span::default(),
        ));
        main.blocks[b_right as usize].term = Term::Goto(b_join);
        main.blocks[b_join as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(len_sink), RValue::Len(Operand::Copy(Place::Local(shared)))),
            Span::default(),
        ));
        main.blocks[b_join as usize].term = Term::Return(None);

        let analysis = Analysis::default();
        let witnesses = std::collections::BTreeMap::new();
        let program = Program::new(
            &analysis,
            &[],
            &[],
            &[],
            std::slice::from_ref(&main),
            &witnesses,
            HashSet::default(),
        );
        assert!(program.facts.stable_global("g.frozen"));

        let report = count(&mut main, &program);
        assert!(main.locals[shared as usize].borrowed, "join of single-def frozen global copies must stay Borrowed");
        assert_eq!(report.dups, 0);
        assert_eq!(report.drops, 0);

        // Negative case: mixing a frozen-global copy with a non-frozen parameter copy must stay Owned.
        let mut neg = Body::new("neg".into(), (Ty::Void, Repr::Int));
        let p_str = neg.new_local(Ty::Str, Repr::F64, None);
        let p_cond = neg.new_local(Ty::Bool, Repr::Int, None);
        neg.params.extend([p_str, p_cond]);
        let nh = neg.new_local(Ty::Str, Repr::F64, None);
        let nshared = neg.new_local(Ty::Str, Repr::F64, None);
        let nsink = neg.new_local(Ty::Num, Repr::Int, None);
        let ne = neg.new_block();
        let nl = neg.new_block();
        let nr = neg.new_block();
        let nj = neg.new_block();
        neg.blocks[ne as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(nh), RValue::Load(Place::Global("g.frozen".into()))),
            Span::default(),
        ));
        neg.blocks[ne as usize].term = Term::If {
            cond: Operand::Copy(Place::Local(p_cond)),
            then: nl,
            else_: nr,
        };
        neg.blocks[nl as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(nshared), RValue::Use(Operand::Copy(Place::Local(nh)))),
            Span::default(),
        ));
        neg.blocks[nl as usize].term = Term::Goto(nj);
        neg.blocks[nr as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(nshared), RValue::Use(Operand::Copy(Place::Local(p_str)))),
            Span::default(),
        ));
        neg.blocks[nr as usize].term = Term::Goto(nj);
        neg.blocks[nj as usize].stmts.push(Stmt::new(
            StmtKind::Assign(Place::Local(nsink), RValue::Len(Operand::Copy(Place::Local(nshared)))),
            Span::default(),
        ));
        neg.blocks[nj as usize].term = Term::Return(None);

        let _neg_report = count(&mut neg, &program);
        assert!(!neg.locals[nshared as usize].borrowed, "join of frozen global copy and parameter must be Owned");
    }

    #[test]
    fn fresh_new_first_field_writes_elide_old_load_and_drop() {
        let node_ty = Ty::Class("Node".into());
        let opt_node = node_ty.clone().opt();
        let mut body = Body::new("make_node".into(), (node_ty.clone(), Repr::F64));
        let left = body.new_local(opt_node.clone(), Repr::F64, None);
        let right = body.new_local(opt_node.clone(), Repr::F64, None);
        let obj = body.new_temp(node_ty, Repr::F64);
        body.params.extend([left, right]);
        let bb = body.new_block();
        body.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(obj),
                    RValue::New { class: "Node".into(), args: Vec::new(), on_stack: false, ctor: false },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: obj, index: 0, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(left))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: obj, index: 1, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(right))),
                ),
                Span::default(),
            ),
        ]);
        body.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(obj))));

        let analysis = Analysis::default();
        let witnesses = std::collections::BTreeMap::new();
        let mut program =
            Program::new(&analysis, &[], &[], &[], std::slice::from_ref(&body), &witnesses, HashSet::default());
        program.class.insert("Node".into(), vec![opt_node.clone(), opt_node]);

        let report = count(&mut body, &program);
        let field_loads = body.blocks[0]
            .stmts
            .iter()
            .filter(|s| matches!(&s.kind, StmtKind::Assign(Place::Local(_), RValue::Load(Place::Field { .. }))))
            .count();
        let drops = body.blocks[0].stmts.iter().filter(|s| matches!(s.kind, StmtKind::Drop(_))).count();
        assert_eq!(field_loads, 0, "fresh New first field writes must not load old zeroed fields");
        assert_eq!(drops, 0, "fresh New first field writes must not drop old zeroed fields");
        assert_eq!(report.drops, 0);
    }

    #[test]
    fn fresh_new_second_write_and_post_call_write_keep_old_drop() {
        let node_ty = Ty::Class("Node".into());
        let opt_node = node_ty.clone().opt();

        // Case 1: second write to the same field `(obj, 0)` must load & drop the first write.
        let mut body = Body::new("overwrite_same_field".into(), (node_ty.clone(), Repr::F64));
        let a = body.new_local(opt_node.clone(), Repr::F64, None);
        let b = body.new_local(opt_node.clone(), Repr::F64, None);
        let obj = body.new_temp(node_ty.clone(), Repr::F64);
        body.params.extend([a, b]);
        let bb = body.new_block();
        body.blocks[bb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(obj),
                    RValue::New { class: "Node".into(), args: Vec::new(), on_stack: false, ctor: false },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: obj, index: 0, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(a))),
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: obj, index: 0, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(b))),
                ),
                Span::default(),
            ),
        ]);
        body.blocks[bb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(obj))));

        let analysis = Analysis::default();
        let witnesses = std::collections::BTreeMap::new();
        let mut program =
            Program::new(&analysis, &[], &[], &[], std::slice::from_ref(&body), &witnesses, HashSet::default());
        program.class.insert("Node".into(), vec![opt_node.clone(), opt_node.clone()]);

        let _report = count(&mut body, &program);
        let field_loads = body.blocks[0]
            .stmts
            .iter()
            .filter(|s| matches!(&s.kind, StmtKind::Assign(Place::Local(_), RValue::Load(Place::Field { .. }))))
            .count();
        let drops = body.blocks[0].stmts.iter().filter(|s| matches!(s.kind, StmtKind::Drop(_))).count();
        assert_eq!(field_loads, 1, "only the second write to field 0 should load the overwritten value");
        assert_eq!(drops, 1, "second write to field 0 must drop the overwritten value");

        // Case 2: a call between `RValue::New` and the field write invalidates fresh tracking.
        let mut after_call = Body::new("write_after_call".into(), (node_ty.clone(), Repr::F64));
        let v = after_call.new_local(opt_node.clone(), Repr::F64, None);
        let obj2 = after_call.new_temp(node_ty, Repr::F64);
        after_call.params.push(v);
        let cb = after_call.new_block();
        after_call.blocks[cb as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(obj2),
                    RValue::New { class: "Node".into(), args: Vec::new(), on_stack: false, ctor: false },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Eval(RValue::Call {
                    func: Callee::Static("touch_node".into()),
                    args: vec![Operand::Copy(Place::Local(obj2))],
                }),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: obj2, index: 0, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(v))),
                ),
                Span::default(),
            ),
        ]);
        after_call.blocks[cb as usize].term = Term::Return(Some(Operand::Copy(Place::Local(obj2))));

        let mut program2 = Program::new(
            &analysis,
            &[],
            &[],
            &[],
            std::slice::from_ref(&after_call),
            &witnesses,
            HashSet::default(),
        );
        program2.class.insert("Node".into(), vec![opt_node.clone(), opt_node.clone()]);

        let _report2 = count(&mut after_call, &program2);
        let field_loads2 = after_call.blocks[0]
            .stmts
            .iter()
            .filter(|s| matches!(&s.kind, StmtKind::Assign(Place::Local(_), RValue::Load(Place::Field { .. }))))
            .count();
        let drops2 = after_call.blocks[0].stmts.iter().filter(|s| matches!(s.kind, StmtKind::Drop(_))).count();
        assert_eq!(field_loads2, 1, "field write after call must load the old value");
        assert_eq!(drops2, 1, "field write after call must drop the old value");

        // Case 3: fresh `RValue::Object` with empty fields elides first write, while
        // `RValue::Object` pre-populated with a non-null field keeps the drop on overwrite.
        let mut obj_body = Body::new("fresh_object_init".into(), (Ty::Shape(0), Repr::F64));
        let s1 = obj_body.new_local(Ty::Str, Repr::F64, None);
        let s2 = obj_body.new_local(Ty::Str, Repr::F64, None);
        let sh = obj_body.new_temp(Ty::Shape(0), Repr::F64);
        obj_body.params.extend([s1, s2]);
        let ob = obj_body.new_block();
        obj_body.blocks[ob as usize].stmts.extend([
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(sh),
                    RValue::Object {
                        shape: 0,
                        fields: vec![Operand::Copy(Place::Local(s1))],
                        present: Presence::default(),
                        spread: Vec::new(),
                        on_stack: false,
                    },
                ),
                Span::default(),
            ),
            // Field 1 was zero-initialized by `ts_alloc` (past `fields.len()`), so elided.
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: sh, index: 1, owner: FieldOwner::Shape(0) },
                    RValue::Use(Operand::Copy(Place::Local(s2))),
                ),
                Span::default(),
            ),
            // Field 0 was pre-initialized with `s1`, so overwriting it must load & drop old value.
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: sh, index: 0, owner: FieldOwner::Shape(0) },
                    RValue::Use(Operand::Copy(Place::Local(s2))),
                ),
                Span::default(),
            ),
        ]);
        obj_body.blocks[ob as usize].term = Term::Return(Some(Operand::Copy(Place::Local(sh))));

        let mut program3 = Program::new(
            &analysis,
            &[],
            &[],
            &[],
            std::slice::from_ref(&obj_body),
            &witnesses,
            HashSet::default(),
        );
        program3.shape.push(vec![Ty::Str, Ty::Str]);

        let _report3 = count(&mut obj_body, &program3);
        let field_loads3: Vec<u32> = obj_body.blocks[0]
            .stmts
            .iter()
            .filter_map(|s| match &s.kind {
                StmtKind::Assign(Place::Local(_), RValue::Load(Place::Field { index, .. })) => Some(*index),
                _ => None,
            })
            .collect();
        assert_eq!(
            field_loads3,
            vec![0],
            "fresh Object must elide field 1 (zeroed) and keep old-value load/drop for field 0 (pre-initialized)"
        );

        // Case 4: fresh `RValue::New { ctor: false }` propagated across a
        // single-predecessor `Term::Goto` chain and across an unrelated call
        // (`ts_map_new`) still elides the initial zero-field overwrite, while
        // passing the fresh local to a call before writing keeps the drop.
        let mut goto_body = Body::new("fresh_new_across_goto".into(), (Ty::Class("Node".into()), Repr::F64));
        let g_obj = goto_body.new_temp(Ty::Class("Node".into()), Repr::F64);
        let g_val = goto_body.new_temp(opt_node.clone(), Repr::F64);
        let g_b0 = goto_body.new_block();
        let g_b1 = goto_body.new_block();
        goto_body.blocks[g_b0 as usize].stmts.push(Stmt::new(
            StmtKind::Assign(
                Place::Local(g_obj),
                RValue::New { class: "Node".into(), args: Vec::new(), on_stack: false, ctor: false },
            ),
            Span::default(),
        ));
        goto_body.blocks[g_b0 as usize].term = Term::Goto(g_b1);
        goto_body.blocks[g_b1 as usize].stmts.extend([
            // Unrelated call that does NOT read `g_obj`: must NOT invalidate `g_obj`.
            Stmt::new(
                StmtKind::Assign(
                    Place::Local(g_val),
                    RValue::Call { func: Callee::Static("make_node".into()), args: Vec::new() },
                ),
                Span::default(),
            ),
            Stmt::new(
                StmtKind::Assign(
                    Place::Field { base: g_obj, index: 0, owner: FieldOwner::Class("Node".into()) },
                    RValue::Use(Operand::Copy(Place::Local(g_val))),
                ),
                Span::default(),
            ),
        ]);
        goto_body.blocks[g_b1 as usize].term = Term::Return(Some(Operand::Copy(Place::Local(g_obj))));

        let mut program4 = Program::new(
            &analysis,
            &[],
            &[],
            &[],
            std::slice::from_ref(&goto_body),
            &witnesses,
            HashSet::default(),
        );
        program4.class.insert("Node".into(), vec![opt_node.clone(), opt_node]);

        let _report4 = count(&mut goto_body, &program4);
        let field_loads4 = goto_body.blocks[g_b1 as usize]
            .stmts
            .iter()
            .filter(|s| matches!(&s.kind, StmtKind::Assign(Place::Local(_), RValue::Load(Place::Field { .. }))))
            .count();
        assert_eq!(
            field_loads4, 0,
            "fresh New across single-predecessor Goto and unrelated call must elide initial field load/drop"
        );
    }
}
