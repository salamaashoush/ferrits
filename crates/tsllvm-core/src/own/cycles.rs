//! Which layouts can hold a reference that comes back to them, and which of
//! their fields a cycle can pass through.
//!
//! Reference counting frees everything except a cycle, and TypeScript makes
//! them freely: a parent pointer, a listener capturing the emitter it was
//! registered on, a stream's callback capturing its controller. Bacon and
//! Rajan's collector in `runtime/cycle.c` finds those, and what it costs is
//! decided here, once for the whole program.
//!
//! **The graph is over layouts, and a closure is a node per lambda.** A
//! field's edges go to the layouts its type admits, a class reaching every
//! subclass and a container what it holds. A slot of function type is the one
//! place the type says nothing: which lambda is in it is a question about the
//! whole program, and a graph that answers it with one closure node reaching
//! every environment puts nearly every class of a server in one component. So
//! function values are followed through the program, Steensgaard's way: every
//! local, field, environment, container type and return that can hold a
//! function is a class of a union-find, an assignment or a call unifies the
//! two sides, and a class's lambdas are the closures made into it. That is
//! linear in the program, which a subset-based points-to over library code
//! full of `any` is not. A slot's edges are then the lambdas of its class, and
//! a lambda's edge is its own environment.
//!
//! An `unknown` holds whatever was ever stored as one. That is one set rather
//! than a class every typed position it touches joins: a function stored into
//! an `unknown` adds to it, and a function read out of one reads all of it,
//! without the typed slots on either side becoming one class with each other.
//!
//! **What comes out is three sets.** A layout in a strongly connected
//! component of that graph, or on a self-loop, is a **candidate**: its release
//! buffers it when the count does not reach zero. A field is **followed** by
//! its layout's traversal only where it can hold a layout of the same
//! component, because an edge leaving the component cannot close a cycle and
//! what it points at is freed by counting once the cycle's members let go of
//! it. A lambda's closures carry a layout number only where the lambda is in
//! a component, so a listener that captures a counter is added and removed
//! without the collector ever seeing it.
//!
//! **Imprecision here can only leak, never free something alive.** Trial
//! deletion over any subset of the edges is sound as long as every phase of a
//! collection walks the same subset: a reference the walk does not follow is,
//! to the collector, a reference from outside, and keeps its target alive.
//! The traversal, the restoring walk and the release of a doomed value all
//! read `followed_child` here, so they agree by construction. A flow this
//! analysis missed costs a cycle left uncollected, which `just leaks` and the
//! conformance suite are there to catch.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::infer::Analysis;
use crate::mir::*;
use crate::rt::{Answer, Keeps};
use crate::ty::Ty;

/// The layouts a cycle can pass through, and the identifier each one carries.
#[derive(Clone, Default)]
pub struct Cyclic {
    /// The layout identifier written into a value's `kind` word, by layout.
    /// A layout that is not here carries none and is never walked.
    pub id: HashMap<FieldOwner, u32>,
    /// The layouts a release has to offer to the collector, because they can
    /// reach themselves. A subset of `id`'s keys.
    pub candidate: HashSet<FieldOwner>,
    /// One entry per identifier, in identifier order, holding the layout that
    /// identifier names. `None` where the number is a shape index nothing
    /// traced uses, the table being indexed by the same number a discriminated
    /// union already writes into its `kind` word.
    pub table: Vec<Option<FieldOwner>>,
    /// The fields each layout's traversal follows, by the layout's index.
    followed: HashSet<(FieldOwner, u32)>,
    /// The lambdas whose closures carry the closure's layout number and
    /// `TS_TRACED` eagerly at allocation.
    lambdas: HashSet<String>,
    /// Cyclic-by-property-only lambdas whose captured environments have no
    /// cyclic fields: allocated with the closure's layout number and without
    /// `TS_TRACED`, promoted lazily by `closure_note_mutated` if a dynamic
    /// property or prototype is attached.
    lazy_lambdas: HashSet<String>,
    /// What `Analysis` holds about tuples and unions, carried here so that
    /// asking where a field keeps its count needs nothing else.
    tagged: HashMap<Ty, Vec<(Ty, crate::ty::SumSlot, u8)>>,
    tuple_of: HashMap<Vec<Ty>, u32>,
    union_members: HashMap<u32, Vec<FieldOwner>>,
    /// Shapes allocated without `TS_TRACED`: either only entering a cycle
    /// through synthetic dynamic writers (`ts.shape.set.*` or dynamic
    /// non-constructor function properties) or guarded on every followed-field
    /// write (`guarded_shapes`). They retain their trace-table entry and
    /// candidate drop path and are promoted to `TS_TRACED` at runtime when
    /// needed.
    pub lazy_shapes: HashSet<u32>,
    /// Classes allocated without `TS_TRACED` and promoted lazily by
    /// value-guarded store barriers when a potentially cyclic value is stored.
    pub lazy_classes: HashSet<String>,
    /// Shapes in `lazy_shapes` whose `RValue::Object` initializers and field
    /// stores emit value-guarded promotion barriers.
    guarded_shapes: HashSet<u32>,
    /// `(owner, index)` pairs whose `Place::Field` writes can land on a lazy
    /// class or guarded lazy shape and therefore emit a value-guarded
    /// promotion barrier.
    guarded_fields: HashSet<(FieldOwner, u32)>,
    /// Layout identifiers in `table` whose followed fields are provably never
    /// mutated after construction (and whose `this` never escapes a
    /// constructor before initialization completes).
    immutable_ids: HashSet<u32>,
    /// Interface views whose live receivers can reach a traced value.
    traced_ifaces: HashSet<u32>,
    /// Whether any live described type can reach a traced value.
    has_traced_described: bool,
}

impl Cyclic {
    pub fn of(&self, owner: &FieldOwner) -> Option<u32> {
        self.id.get(owner).copied()
    }

    pub fn is_candidate(&self, owner: &FieldOwner) -> bool {
        self.candidate.contains(owner)
    }

    pub fn is_lazy_shape(&self, shape: u32) -> bool {
        self.lazy_shapes.contains(&shape)
    }

    pub fn is_lazy_class(&self, class: &str) -> bool {
        self.lazy_classes.contains(class)
    }

    pub fn is_guarded_shape(&self, shape: u32) -> bool {
        self.guarded_shapes.contains(&shape)
    }

    pub fn is_immutable_id(&self, id: usize) -> bool {
        self.immutable_ids.contains(&(id as u32))
    }

    pub fn is_traced_iface(&self, view: u32) -> bool {
        self.traced_ifaces.contains(&view)
    }

    /// Child encoding for the value-guarded promotion barrier on a store to
    /// `(owner, index)`, or `None` where no lazy layout can be written here.
    pub fn store_guard_child(&self, owner: &FieldOwner, index: u32, ty: &Ty) -> Option<u32> {
        if !self.guarded_fields.contains(&(owner.clone(), index)) {
            return None;
        }
        self.traced_child(ty)
    }

    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }

    /// Whether a closure of this lambda is eagerly traced at allocation.
    pub fn closure_traced(&self, func: &str) -> bool {
        self.lambdas.contains(func.trim_start_matches('@'))
    }

    /// Whether a closure of this lambda carries the closure layout id without
    /// eager `TS_TRACED` (promoted lazily if dynamic properties are attached).
    pub fn closure_lazy(&self, func: &str) -> bool {
        self.lazy_lambdas.contains(func.trim_start_matches('@'))
    }

    /// Whether the walk goes through a cell holding this type, which is
    /// whether the cell has a number of its own.
    pub fn traced_cell(&self, held: &Ty) -> bool {
        self.id.contains_key(&FieldOwner::Cell(held.clone()))
    }

    /// Where field `index` of `owner` keeps its count, for the layout's
    /// traversal, or `None` where the traversal does not follow it. The one
    /// question every phase of a collection asks of a field, so the walk, the
    /// restoring walk and the release of a doomed value cannot disagree.
    pub fn followed_child(&self, owner: &FieldOwner, index: u32, ty: &Ty, cell: bool) -> Option<u32> {
        if !self.followed.contains(&(owner.clone(), index)) {
            return None;
        }
        if cell {
            return self.traced_cell(ty).then_some(CHILD_OBJECT);
        }
        self.traced_child(ty)
    }

    /// Where a value of this type keeps its count, for the collector, or
    /// `None` where the walk cannot follow one. This is what an array's
    /// element operations carry: an array's traversal is its runtime's, and
    /// follows every element it holds.
    pub fn traced_child(&self, ty: &Ty) -> Option<u32> {
        self.traced_child_at(ty, 0)
    }

    /// The same, `depth` containers in. A type that holds itself, a JSON
    /// document's record of its own union, would recurse without end, so past
    /// a bound the answer is the conservative one: traced.
    fn traced_child_at(&self, ty: &Ty, depth: u32) -> Option<u32> {
        if depth > 16 {
            return Some(match ty.inner() {
                Ty::Array(_) | Ty::Dict(_) | Ty::Map(..) | Ty::Set(_) => CHILD_HEAD,
                _ => CHILD_OBJECT,
            });
        }
        let traced_child = |t: &Ty| self.traced_child_at(t, depth + 1);
        match ty.inner() {
            Ty::Unknown | Ty::Sum(_) => {
                let slots = self.tagged.get(ty.inner())?;
                let mut encoding = CHILD_TAGGED;
                for (member, slot, tag) in slots {
                    let child = match slot {
                        crate::ty::SumSlot::Desc => self.has_traced_described.then_some(CHILD_OBJECT),
                        crate::ty::SumSlot::Ptr => traced_child(member),
                        _ => None,
                    };
                    if let Some(child) = child {
                        encoding |= child << (2 + 2 * u32::from(*tag));
                    }
                }
                (encoding != CHILD_TAGGED).then_some(encoding)
            }
            // A class over an `EventTarget` is the target, whose count is its
            // first field, and the walk goes through it to the registrations
            // and to the block of the class's own fields. One over an `Event`
            // is an event, which the walk does not go through.
            Ty::Class(c) if let Some(native) = crate::own::table::native_base(c) => match native {
                Ty::EventTarget => (self.id.contains_key(&FieldOwner::Closure)
                    || self.id.contains_key(&FieldOwner::Class(c.clone())))
                    .then_some(CHILD_HEAD),
                _ => None,
            },
            Ty::Class(c) => self
                .id
                .contains_key(&FieldOwner::Class(c.clone()))
                .then_some(CHILD_OBJECT),
            Ty::Iface(v) => self.traced_ifaces.contains(v).then_some(CHILD_OBJECT),
            Ty::Shape(i) => self
                .id
                .contains_key(&FieldOwner::Shape(*i))
                .then_some(CHILD_OBJECT),
            Ty::Tuple(_) | Ty::Union(_) => {
                // Both are a layout behind a pointer, and which one is decided
                // at run time. Traced when every layout they may be is.
                self.tagged_all_traced(ty).then_some(CHILD_OBJECT)
            }
            Ty::Array(e) => traced_child(e).map(|_| CHILD_HEAD),
            // A container is walked through only where what it holds can be:
            // a record of strings reaches no layout, so no cycle passes
            // through it.
            Ty::Dict(e) | Ty::Set(e) => traced_child(e).map(|_| CHILD_HEAD),
            Ty::Map(k, v) => (traced_child(k).is_some() || traced_child(v).is_some()).then_some(CHILD_HEAD),
            // A closure is a block the compiler laid out too, and the walk
            // goes through it to the environment behind it. Which closure a
            // slot of function type holds is decided per lambda, so this is
            // the one child whose header the trace has to ask about rather
            // than assume: a closure no component holds, or one the runtime
            // made, carries no number, and its release is what still has to
            // let go of it.
            Ty::Fn(_) => self
                .id
                .contains_key(&FieldOwner::Closure)
                .then_some(CHILD_OBJECT),
            // An `EventTarget` holds its registrations and each of those holds
            // a closure, so the walk goes through one exactly as it goes
            // through an array: the value is the runtime's own layout and its
            // count is its first field. A web stream over a source or a sink
            // the program wrote holds that object's functions the same way,
            // and so does a socket's handle, whose callbacks are the socket's.
            Ty::EventTarget
            | Ty::ReadableStream(_)
            | Ty::StreamController(_)
            | Ty::WritableStream(_)
            | Ty::WritableController
            | Ty::StreamWrap => self
                .id
                .contains_key(&FieldOwner::Closure)
                .then_some(CHILD_HEAD),
            _ => None,
        }
    }

    fn tagged_all_traced(&self, ty: &Ty) -> bool {
        match ty.inner() {
            Ty::Tuple(items) => self
                .tuple_of
                .get(items.as_slice())
                .is_some_and(|i| self.id.contains_key(&FieldOwner::Tuple(*i))),
            Ty::Union(u) => self
                .union_members
                .get(u)
                .is_some_and(|ms| !ms.is_empty() && ms.iter().all(|m| self.id.contains_key(m))),
            _ => false,
        }
    }

    /// Compute `has_traced_described` and `traced_ifaces` from the live
    /// described types and live witness receivers by fixed point so `Described`
    /// and `Iface` slots only trace when a live value behind them can reach a
    /// traced layout or container cycle.
    fn finalize_traced(&mut self, described: &[Ty], receivers: &HashMap<u32, Vec<Ty>>) {
        loop {
            let mut changed = false;
            if !self.has_traced_described
                && described.iter().any(|ty| self.traced_child(ty).is_some())
            {
                self.has_traced_described = true;
                changed = true;
            }
            for (&view, rs) in receivers {
                if !self.traced_ifaces.contains(&view)
                    && rs.iter().any(|r| self.traced_child(r).is_some())
                {
                    self.traced_ifaces.insert(view);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
    }
}

/// Mirrors `TS_CHILD_OBJECT` and `TS_CHILD_HEAD` in `runtime/rt.h`: whether a
/// value's count is the eight bytes in front of it or its first field.
pub const CHILD_OBJECT: u32 = 1;
pub const CHILD_HEAD: u32 = 2;
pub const CHILD_TAGGED: u32 = 3;

/// A set of positions that may hold a function, by what they are: a field, a
/// captured environment, what a container type holds, a cell, a body's
/// answer, a module binding.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Key {
    Field(FieldOwner, u32),
    Env(u32),
    Contents(Ty),
    Cell(Ty),
    Ret(u32),
    Global(String),
}

const NONE: u32 = u32::MAX;
/// The class every loosely typed position is: whatever was stored as an
/// `unknown`.
const LOOSE: u32 = 0;

/// Precompute which `Sum` indices and `Iface` view ids can hold a function
/// value (directly or through `Unknown`/`Described`/nested loose types), so
/// sums like `string | number` or non-function interfaces do not pollute
/// `LOOSE` function positions.
fn compute_loose(a: &Analysis, receivers: &HashMap<u32, Vec<Ty>>) -> (Vec<bool>, HashSet<u32>) {
    let mut sum_loose = vec![false; a.sums.len()];
    let mut iface_loose: HashSet<u32> = HashSet::default();
    let ty_loose = |ty: &Ty, sum_loose: &[bool], iface_loose: &HashSet<u32>| -> bool {
        match ty.inner() {
            Ty::Unknown | Ty::Described | Ty::Fn(_) => true,
            Ty::Sum(s) => sum_loose.get(*s as usize).copied().unwrap_or(true),
            Ty::Iface(v) => iface_loose.contains(v),
            _ => false,
        }
    };
    loop {
        let mut changed = false;
        for (i, sum) in a.sums.iter().enumerate() {
            if !sum_loose[i]
                && sum.members.iter().any(|m| ty_loose(m, &sum_loose, &iface_loose))
            {
                sum_loose[i] = true;
                changed = true;
            }
        }
        for (&view, rs) in receivers {
            if !iface_loose.contains(&view)
                && rs.iter().any(|r| ty_loose(r, &sum_loose, &iface_loose))
            {
                iface_loose.insert(view);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    (sum_loose, iface_loose)
}

fn fn_typed(ty: &Ty) -> bool {
    matches!(ty.inner(), Ty::Fn(_))
}

/// The runtime's containers, which hold what a helper row says they keep.
fn container(ty: &Ty) -> Option<Ty> {
    match ty.inner() {
        t @ (Ty::Array(_) | Ty::Dict(_) | Ty::Set(_) | Ty::Map(..) | Ty::Promise(_) | Ty::Iter(_)) => Some(t.clone()),
        // A controller is its stream, so the two are one position: a
        // source's `start(c)` that keeps `c` holds what the stream holds.
        Ty::ReadableStream(_) | Ty::StreamController(_) => Some(Ty::ReadableStream(std::sync::Arc::new(Ty::Unknown))),
        Ty::WritableStream(_) | Ty::WritableController => Some(Ty::WritableStream(std::sync::Arc::new(Ty::Unknown))),
        t @ (Ty::EventTarget | Ty::StreamWrap) => Some(t.clone()),
        _ => None,
    }
}

/// A container of the runtime's that holds a program's functions rather
/// than its values: a target's listeners, a stream's source and sink.
fn holds_functions(ty: &Ty) -> bool {
    matches!(
        ty.inner(),
        Ty::EventTarget
            | Ty::ReadableStream(_)
            | Ty::StreamController(_)
            | Ty::WritableStream(_)
            | Ty::WritableController
            | Ty::StreamWrap
    )
}

/// What a container type holds that can be a function: an array's element,
/// a table's value.
fn held(ty: &Ty) -> Option<Ty> {
    match ty.inner() {
        Ty::Array(e) | Ty::Dict(e) | Ty::Set(e) | Ty::Promise(e) | Ty::Iter(e) => Some((**e).clone()),
        Ty::Map(_, v) => Some((**v).clone()),
        _ => None,
    }
}

/// The locals of a scalar type that carry a pointer as its bits: what a
/// `ToBits` writes and what a `FromBits` reads.
fn bits_locals(b: &Body) -> HashSet<LocalId> {
    let mut out = HashSet::default();
    for block in &b.blocks {
        for st in &block.stmts {
            if let StmtKind::Assign(p, rv) = &st.kind {
                match rv {
                    RValue::ToBits(_) => {
                        if let Place::Local(l) = p {
                            out.insert(*l);
                        }
                    }
                    RValue::FromBits(Operand::Copy(Place::Local(l)) | Operand::Move(Place::Local(l)), _) => {
                        out.insert(*l);
                    }
                    _ => {}
                }
            }
        }
    }
    out
}

struct ClosureCall {
    callee: u32,
    args: Vec<u32>,
    dest: u32,
}

/// A helper handed functions it may call later with the other arguments.
struct RuntimeCall {
    fns: Vec<u32>,
    args: Vec<u32>,
}

/// A dispatch slot for virtual or witness calls whose targets share one
/// lazily unified parameter/return hub.
#[derive(Clone, PartialEq, Eq, Hash)]
enum SlotKey {
    Virtual(String, u32),
    Bound(Option<u32>, u32),
}

/// Lazily unified target parameters and return value for a polymorphic slot.
/// Each position stores `(typed_hub, any_loose)`: the union of all typed-fn
/// targets at that position (or `NONE`) and whether any target is `LOOSE`.
#[derive(Default)]
struct SlotHub {
    params: Vec<Option<(u32, bool)>>,
    ret: Option<(u32, bool)>,
}

/// Which lambdas each position that can hold a function may hold, as a
/// union-find over those positions.
struct Funcs<'a> {
    a: &'a Analysis,
    bodies: &'a [Body],
    by_name: HashMap<&'a str, u32>,
    local_base: Vec<u32>,
    local_elem: Vec<u32>,
    parent: Vec<u32>,
    rank: Vec<u8>,
    /// At a class's root: the functions made into it, by number.
    fns: Vec<HashSet<u32>>,
    /// At a class's root: it also holds whatever the loose class holds.
    reads_loose: Vec<bool>,
    /// Classes whose functions were stored as an `unknown`.
    to_loose: Vec<u32>,
    keys: HashMap<Key, u32>,
    names: Vec<String>,
    /// Body index for each entry in `names`, resolved once to avoid hashing
    /// `by_name` inside the `settle` fixpoint loop.
    name_body: Vec<Option<u32>>,
    name_id: HashMap<String, u32>,
    /// A function's captured environment, by its representative layout.
    env_of: HashMap<u32, u32>,
    closure_calls: Vec<ClosureCall>,
    runtime_calls: Vec<RuntimeCall>,
    /// What each function-property helper was handed as its function.
    propertied: Vec<u32>,
    bound: HashSet<(u32, u32)>,
    slots: HashMap<(String, u32), Vec<u32>>,
    witness_entries: HashMap<(u32, u32), Vec<u32>>,
    witness_entries_any: HashMap<u32, Vec<u32>>,
    slot_hubs: HashMap<SlotKey, SlotHub>,
    declaring: HashMap<(String, u32), String>,
    shape_group: Vec<u32>,
    env_rep: Vec<u32>,
    sum_loose: Vec<bool>,
    iface_loose: HashSet<u32>,
    ignore_dyn_writers: bool,
    /// Lambdas created as heap-allocated closures (excluding `ClosureKind::Static`).
    heap_closures: HashSet<u32>,
    /// Lambdas with a default `.prototype` (`Ordinary` / `Generator`, i.e. `prototype_desc != -1`).
    has_proto_closures: HashSet<u32>,
}

impl<'a> Funcs<'a> {
    fn new(
        ctx: &AnalyseCtx<'a>,
        live_class_ancestors: &HashSet<String>,
        ignore_dyn_writers: bool,
    ) -> Funcs<'a> {
        let a = ctx.a;
        let bodies = ctx.bodies;
        let envs = ctx.envs;
        let witnesses = ctx.witnesses;
        let receivers = ctx.receivers;
        let (sum_loose, iface_loose) = compute_loose(a, receivers);
        let by_name = bodies.iter().enumerate().map(|(i, b)| (b.name.as_str(), i as u32)).collect();
        let mut local_base = Vec::with_capacity(bodies.len());
        let mut total = 0u32;
        for b in bodies {
            local_base.push(total);
            total += b.locals.len() as u32;
        }
        let mut f = Funcs {
            a,
            bodies,
            by_name,
            local_base,
            local_elem: vec![NONE; total as usize],
            parent: Vec::new(),
            rank: Vec::new(),
            fns: Vec::new(),
            reads_loose: Vec::new(),
            to_loose: Vec::new(),
            keys: HashMap::default(),
            names: Vec::new(),
            name_body: Vec::new(),
            name_id: HashMap::default(),
            env_of: HashMap::default(),
            closure_calls: Vec::new(),
            runtime_calls: Vec::new(),
            propertied: Vec::new(),
            bound: HashSet::default(),
            slots: HashMap::default(),
            witness_entries: HashMap::default(),
            witness_entries_any: HashMap::default(),
            slot_hubs: HashMap::default(),
            declaring: HashMap::default(),
            shape_group: Vec::new(),
            env_rep: env_representatives(envs),
            sum_loose,
            iface_loose,
            ignore_dyn_writers,
            heap_closures: HashSet::default(),
            has_proto_closures: HashSet::default(),
        };
        let loose = f.fresh();
        debug_assert_eq!(loose, LOOSE);
        for (bi, b) in bodies.iter().enumerate() {
            let bits = bits_locals(b);
            for (li, d) in b.locals.iter().enumerate() {
                let e = if bits.contains(&(li as LocalId)) { LOOSE } else { f.elem_of(&d.ty) };
                f.local_elem[f.local_base[bi] as usize + li] = e;
            }
        }
        f.tables(witnesses, live_class_ancestors);
        f
    }

    fn is_loose(&self, ty: &Ty) -> bool {
        match ty.inner() {
            Ty::Unknown | Ty::Described => true,
            Ty::Sum(s) => self.sum_loose.get(*s as usize).copied().unwrap_or(true),
            Ty::Iface(v) => self.iface_loose.contains(v),
            _ => false,
        }
    }

    /// The class hierarchy's dispatch and declaring classes, and the
    /// witnesses' entries.
    fn tables(
        &mut self,
        witnesses: &std::collections::BTreeMap<String, WitnessTable>,
        live_class_ancestors: &HashSet<String>,
    ) {
        let a = self.a;
        let mut descendants: HashMap<&str, Vec<&str>> = HashMap::default();
        for k in &a.class_order {
            if !live_class_ancestors.contains(k) {
                continue;
            }
            let mut c = Some(k.as_str());
            for _ in 0..=a.classes.len() {
                let Some(name) = c else { break };
                descendants.entry(name).or_default().push(k.as_str());
                c = a.classes.get(name).and_then(|i| i.base.as_deref());
            }
        }
        for (class, info) in &a.classes {
            if !live_class_ancestors.contains(class) {
                continue;
            }
            let subs = descendants.get(class.as_str()).map(Vec::as_slice).unwrap_or(&[]);
            for (slot, vslot) in info.vslots.iter().enumerate() {
                let mut impls = Vec::new();
                for &k in subs {
                    let Some(sub) = a.classes.get(k) else { continue };
                    if sub.abstract_members.contains(vslot) {
                        continue;
                    }
                    if let Some(symbol) = a.slot_impl(k, vslot)
                        && let Some(&bid) = self.by_name.get(symbol.trim_start_matches('@'))
                    {
                        impls.push(bid);
                    }
                }
                if !impls.is_empty() {
                    impls.sort_unstable();
                    impls.dedup();
                    self.slots.insert((class.clone(), slot as u32 + 2), impls);
                }
            }
            // The class that put a field where it is: a field three classes
            // up is one position whichever class below it is read through.
            for (i, fd) in info.fields.iter().enumerate() {
                let mut by = class.clone();
                for _ in 0..=a.classes.len() {
                    let Some(base) = a.classes.get(&by).and_then(|c| c.base.clone()) else { break };
                    if !a.classes.get(&base).and_then(|b| b.fields.get(i)).is_some_and(|g| g.name == fd.name) {
                        break;
                    }
                    by = base;
                }
                self.declaring.insert((class.clone(), i as u32), by);
            }
        }
        for table in witnesses.values() {
            for (slot, entry) in table.entries.iter().chain(&table.properties).enumerate() {
                if let Some(e) = entry
                    && let Some(&bid) = self.by_name.get(e.trim_start_matches('@'))
                {
                    let slot = slot as u32;
                    if let Some(view) = table.view {
                        self.witness_entries.entry((view, slot)).or_default().push(bid);
                    }
                    self.witness_entries_any.entry(slot).or_default().push(bid);
                }
            }
        }
        for ids in self.witness_entries.values_mut() {
            ids.sort_unstable();
            ids.dedup();
        }
        for ids in self.witness_entries_any.values_mut() {
            ids.sort_unstable();
            ids.dedup();
        }
        // A shape, its twins and the layouts it widens to are one position
        // per field: a slot of one may hold any of them, prefix-compatible.
        let n = a.shapes.len() as u32;
        let mut parent: Vec<u32> = (0..n).collect();
        fn root(parent: &mut [u32], x: u32) -> u32 {
            let mut r = x;
            while parent[r as usize] != r {
                r = parent[r as usize];
            }
            parent[x as usize] = r;
            r
        }
        let pairs = a
            .layout_twins
            .iter()
            .enumerate()
            .filter(|(i, ts)| ts.first() == Some(&(*i as u32)))
            .flat_map(|(i, ts)| ts.iter().map(move |t| (i as u32, *t)))
            .chain(a.widened.iter().flat_map(|(i, ws)| ws.iter().map(move |w| (*i, *w))));
        for (x, y) in pairs {
            if x < n && y < n {
                let (rx, ry) = (root(&mut parent, x), root(&mut parent, y));
                if rx != ry {
                    parent[rx.max(ry) as usize] = rx.min(ry);
                }
            }
        }
        self.shape_group = (0..n).map(|i| root(&mut parent, i)).collect();
    }

    fn fresh(&mut self) -> u32 {
        let n = self.parent.len() as u32;
        self.parent.push(n);
        self.rank.push(0);
        self.fns.push(HashSet::default());
        self.reads_loose.push(false);
        n
    }

    fn elem_of(&mut self, ty: &Ty) -> u32 {
        if self.is_loose(ty) {
            LOOSE
        } else if fn_typed(ty) {
            self.fresh()
        } else {
            NONE
        }
    }

    fn find(&mut self, x: u32) -> u32 {
        let mut r = x;
        while self.parent[r as usize] != r {
            r = self.parent[r as usize];
        }
        let mut x = x;
        while self.parent[x as usize] != r {
            let next = self.parent[x as usize];
            self.parent[x as usize] = r;
            x = next;
        }
        r
    }

    fn union(&mut self, x: u32, y: u32) {
        let (mut x, mut y) = (self.find(x), self.find(y));
        if x == y {
            return;
        }
        if self.rank[x as usize] < self.rank[y as usize] {
            std::mem::swap(&mut x, &mut y);
        }
        if self.rank[x as usize] == self.rank[y as usize] {
            self.rank[x as usize] += 1;
        }
        self.parent[y as usize] = x;
        let moved = std::mem::take(&mut self.fns[y as usize]);
        let into = &mut self.fns[x as usize];
        if moved.len() > into.len() {
            let prev = std::mem::replace(into, moved);
            into.extend(prev);
        } else {
            into.extend(moved);
        }
        self.reads_loose[x as usize] |= self.reads_loose[y as usize];
    }

    /// A value held at `from` is now held at `to` as well.
    fn flow(&mut self, to: u32, from: u32) {
        if to == NONE || from == NONE || (to == LOOSE && from == LOOSE) {
            return;
        }
        if to == LOOSE {
            self.to_loose.push(from);
        } else if from == LOOSE {
            let r = self.find(to);
            self.reads_loose[r as usize] = true;
        } else {
            self.union(to, from);
        }
    }

    fn func(&mut self, name: &str) -> u32 {
        let name = name.trim_start_matches('@');
        if let Some(i) = self.name_id.get(name) {
            return *i;
        }
        let i = self.names.len() as u32;
        let body = self.by_name.get(name).copied();
        self.names.push(name.to_string());
        self.name_body.push(body);
        self.name_id.insert(name.to_string(), i);
        i
    }

    fn make(&mut self, at: u32, func: u32) {
        let at = if at == NONE { LOOSE } else { at };
        let r = self.find(at);
        self.fns[r as usize].insert(func);
    }

    fn key(&mut self, k: Key, ty: Option<&Ty>) -> u32 {
        if let Some(e) = self.keys.get(&k) {
            return *e;
        }
        let e = match ty {
            Some(t) if self.is_loose(t) => LOOSE,
            _ => self.fresh(),
        };
        self.keys.insert(k, e);
        e
    }

    fn local(&self, b: usize, l: LocalId) -> u32 {
        self.local_elem.get(self.local_base[b] as usize + l as usize).copied().unwrap_or(NONE)
    }

    fn field_ty(&self, owner: &FieldOwner, index: u32) -> Option<Ty> {
        let pick = |fs: &[crate::infer::Field]| fs.get(index as usize).map(|f| f.ty.clone());
        match owner {
            FieldOwner::Class(c) => self.a.classes.get(c).and_then(|i| pick(&i.fields)),
            FieldOwner::Shape(i) | FieldOwner::Tuple(i) => self.a.shapes.get(*i as usize).and_then(|s| pick(&s.fields)),
            _ => None,
        }
    }

    /// The position a field is, which every class below the one that
    /// declared it shares.
    fn field(&mut self, owner: &FieldOwner, index: u32) -> u32 {
        let ty = self.field_ty(owner, index);
        if ty.as_ref().is_some_and(|t| !self.is_loose(t) && !fn_typed(t)) {
            return NONE;
        }
        let k = match owner {
            FieldOwner::Class(c) => {
                let by = self.declaring.get(&(c.clone(), index)).cloned().unwrap_or_else(|| c.clone());
                Key::Field(FieldOwner::Class(by), index)
            }
            FieldOwner::Shape(i) | FieldOwner::Tuple(i) => {
                Key::Field(FieldOwner::Shape(self.shape_group.get(*i as usize).copied().unwrap_or(*i)), index)
            }
            FieldOwner::Env(i) => Key::Env(self.env_rep.get(*i as usize).copied().unwrap_or(*i)),
            other => Key::Field(other.clone(), index),
        };
        self.key(k, ty.as_ref())
    }

    fn contents(&mut self, ty: &Ty) -> u32 {
        match ty.inner() {
            Ty::Array(e) | Ty::Dict(e) | Ty::Set(e) | Ty::Promise(e) | Ty::Iter(e) => {
                if !self.is_loose(e) && !fn_typed(e) {
                    return NONE;
                }
            }
            Ty::Map(_, v) => {
                if !self.is_loose(v) && !fn_typed(v) {
                    return NONE;
                }
            }
            Ty::ReadableStream(_)
            | Ty::StreamController(_)
            | Ty::WritableStream(_)
            | Ty::WritableController
            | Ty::EventTarget
            | Ty::StreamWrap => {}
            _ => return NONE,
        }
        let Some(c) = container(ty) else { return NONE };
        let held = held(&c);
        self.key(Key::Contents(c), held.as_ref())
    }

    fn cell(&mut self, ty: &Ty) -> u32 {
        if !self.is_loose(ty) && !fn_typed(ty) {
            return NONE;
        }
        self.key(Key::Cell(ty.clone()), Some(ty))
    }

    fn ret(&mut self, b: u32) -> u32 {
        let body = &self.bodies[b as usize];
        if body.is_async || body.is_generator || body.returns_bits {
            return LOOSE;
        }
        let ty = body.ret.0.clone();
        if !self.is_loose(&ty) && !fn_typed(&ty) {
            return NONE;
        }
        self.key(Key::Ret(b), Some(&ty))
    }

    fn local_ty(&self, b: usize, l: LocalId) -> Ty {
        self.bodies[b].locals[l as usize].ty.clone()
    }

    fn place(&mut self, b: usize, p: &Place) -> u32 {
        match p {
            Place::Local(l) => self.local(b, *l),
            Place::Field { owner, index, .. } => self.field(owner, *index),
            Place::Index { base, .. } => {
                let ty = self.local_ty(b, *base);
                self.contents(&ty)
            }
            Place::Cell(l) => {
                let d = &self.bodies[b].locals[*l as usize];
                match d.borrows {
                    Some(c) if !d.cell => {
                        let ty = self.local_ty(b, c);
                        self.contents(&ty)
                    }
                    _ => {
                        let ty = d.ty.clone();
                        self.cell(&ty)
                    }
                }
            }
            Place::Global(name) => self.key(Key::Global(name.clone()), None),
        }
    }

    fn place_ty(&self, b: usize, p: &Place) -> Ty {
        match p {
            Place::Local(l) | Place::Cell(l) => self.local_ty(b, *l),
            Place::Field { owner, index, .. } => self.field_ty(owner, *index).unwrap_or(Ty::Unknown),
            _ => Ty::Unknown,
        }
    }

    fn operand(&mut self, b: usize, op: &Operand) -> u32 {
        match op {
            Operand::Copy(p) | Operand::Move(p) => self.place(b, p),
            Operand::Const(Const::FnRef(name)) => {
                let e = self.fresh();
                let f = self.func(name);
                self.make(e, f);
                e
            }
            Operand::Const(_) => NONE,
        }
    }

    fn operand_ty(&self, b: usize, op: &Operand) -> Ty {
        match op {
            Operand::Copy(p) | Operand::Move(p) => self.place_ty(b, p),
            _ => Ty::Unknown,
        }
    }

    fn bind(&mut self, args: &[u32], dest: u32, callee: u32, offset: usize) {
        let n_params = self.bodies[callee as usize].params.len();
        for (k, &arg) in args.iter().enumerate() {
            let idx = k + offset;
            if idx < n_params {
                let param_local = self.bodies[callee as usize].params[idx];
                let p = self.local(callee as usize, param_local);
                self.flow(p, arg);
            }
        }
        let ret = self.ret(callee);
        self.flow(dest, ret);
    }

    fn slot_targets(&self, key: &SlotKey) -> &[u32] {
        match key {
            SlotKey::Virtual(class, slot) => self
                .slots
                .get(&(class.clone(), *slot))
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            SlotKey::Bound(Some(view), slot) => self
                .witness_entries
                .get(&(*view, *slot))
                .map(Vec::as_slice)
                .unwrap_or(&[]),
            SlotKey::Bound(None, slot) => self
                .witness_entries_any
                .get(slot)
                .map(Vec::as_slice)
                .unwrap_or(&[]),
        }
    }

    fn compute_slot_param(&mut self, key: &SlotKey, k: usize, offset: usize) -> (u32, bool) {
        let idx = k + offset;
        let mut any_loose = false;
        let mut typed = Vec::new();
        for &t in self.slot_targets(key) {
            let body = &self.bodies[t as usize];
            if idx < body.params.len() {
                let p = self.local(t as usize, body.params[idx]);
                if p == LOOSE {
                    any_loose = true;
                } else if p != NONE {
                    typed.push(p);
                }
            }
        }
        let mut typed_hub = NONE;
        for p in typed {
            if typed_hub == NONE {
                typed_hub = p;
            } else {
                self.union(typed_hub, p);
            }
        }
        (typed_hub, any_loose)
    }

    fn compute_slot_ret(&mut self, key: &SlotKey) -> (u32, bool) {
        let targets: Vec<u32> = self.slot_targets(key).to_vec();
        let mut any_loose = false;
        let mut typed_hub = NONE;
        for t in targets {
            let r = self.ret(t);
            if r == LOOSE {
                any_loose = true;
            } else if r != NONE {
                if typed_hub == NONE {
                    typed_hub = r;
                } else {
                    self.union(typed_hub, r);
                }
            }
        }
        (typed_hub, any_loose)
    }

    fn bind_slot(&mut self, key: SlotKey, args: &[u32], dest: u32, offset: usize) {
        for (k, &arg) in args.iter().enumerate() {
            if arg == NONE {
                continue;
            }
            let cached = self
                .slot_hubs
                .get(&key)
                .and_then(|h| h.params.get(k))
                .and_then(|x| *x);
            let (typed_hub, any_loose) = match cached {
                Some(pair) => pair,
                None => {
                    let pair = self.compute_slot_param(&key, k, offset);
                    let hub = self.slot_hubs.entry(key.clone()).or_default();
                    if hub.params.len() <= k {
                        hub.params.resize(k + 1, None);
                    }
                    hub.params[k] = Some(pair);
                    pair
                }
            };
            if typed_hub != NONE {
                self.flow(typed_hub, arg);
            }
            if any_loose {
                self.flow(LOOSE, arg);
            }
        }
        if dest != NONE {
            let cached = self.slot_hubs.get(&key).and_then(|h| h.ret);
            let (typed_hub, any_loose) = match cached {
                Some(pair) => pair,
                None => {
                    let pair = self.compute_slot_ret(&key);
                    let hub = self.slot_hubs.entry(key).or_default();
                    hub.ret = Some(pair);
                    pair
                }
            };
            if typed_hub != NONE {
                self.flow(dest, typed_hub);
            }
            if any_loose {
                self.flow(dest, LOOSE);
            }
        }
    }

    fn rvalue(&mut self, b: usize, rv: &RValue, dst: u32, dst_ty: &Ty) {
        match rv {
            RValue::Use(op)
            | RValue::Cast { val: op, .. }
            | RValue::ViewOf { value: op, .. }
            | RValue::Recast { value: op, .. }
            | RValue::IfaceIdentity(op)
            | RValue::SumNew { value: op, .. }
            | RValue::SumGet { value: op, .. }
            | RValue::SumRetag { value: op, .. }
            | RValue::IfaceNew { value: op, .. }
            | RValue::Box(op, _)
            | RValue::Unbox(op, _)
            | RValue::FromBits(op, _)
            | RValue::ToBits(op) => {
                let s = self.operand(b, op);
                self.flow(dst, s);
            }
            RValue::Load(p) => {
                let s = self.place(b, p);
                self.flow(dst, s);
            }
            RValue::New { class, args, ctor: true, .. } => {
                let mut nodes = vec![NONE];
                for x in args {
                    nodes.push(self.operand(b, x));
                }
                if nodes.iter().any(|&n| n != NONE)
                    && let Some(c) = self.by_name.get(format!("ts.{class}.ctor").as_str()).copied()
                {
                    self.bind(&nodes, NONE, c, 0);
                }
            }
            RValue::Array { elem, items, .. } => {
                let c = self.contents(&Ty::Array(std::sync::Arc::new(elem.clone())));
                for x in items {
                    let s = self.operand(b, x);
                    self.flow(c, s);
                }
            }
            RValue::Object { shape, fields, .. } => {
                for (k, x) in fields.iter().enumerate() {
                    let key = self.field(&FieldOwner::Shape(*shape), k as u32);
                    let s = self.operand(b, x);
                    self.flow(key, s);
                }
            }
            RValue::Tuple { shape, items, .. } => {
                for (k, x) in items.iter().enumerate() {
                    let key = self.field(&FieldOwner::Tuple(*shape), k as u32);
                    let s = self.operand(b, x);
                    self.flow(key, s);
                }
            }
            RValue::Closure { func, env, env_shape, kind, function_kind } => {
                let f = self.func(func);
                if *kind != ClosureKind::Static {
                    self.heap_closures.insert(f);
                }
                if matches!(
                    function_kind,
                    crate::ty::FunctionKind::Ordinary | crate::ty::FunctionKind::Generator
                ) {
                    self.has_proto_closures.insert(f);
                }
                let rep = self.env_rep.get(*env_shape as usize).copied().unwrap_or(*env_shape);
                if !env.is_empty() || matches!(kind, ClosureKind::Class | ClosureKind::Founder) {
                    self.env_of.insert(f, rep);
                }
                self.make(dst, f);
                let key = self.key(Key::Env(rep), None);
                // A class constructor's environment names the constructor in
                // its first slot, and a family's names each member, written
                // by the emitter rather than captured.
                if matches!(kind, ClosureKind::Class | ClosureKind::Founder) {
                    self.make(key, f);
                }
                for x in env {
                    let s = self.operand(b, x);
                    self.flow(key, s);
                }
            }
            RValue::Member { func, env_shape, function_kind, .. } => {
                let f = self.func(func);
                self.heap_closures.insert(f);
                if matches!(
                    function_kind,
                    crate::ty::FunctionKind::Ordinary | crate::ty::FunctionKind::Generator
                ) {
                    self.has_proto_closures.insert(f);
                }
                let rep = self.env_rep.get(*env_shape as usize).copied().unwrap_or(*env_shape);
                self.env_of.insert(f, rep);
                self.make(dst, f);
                let key = self.key(Key::Env(rep), None);
                self.make(key, f);
            }
            RValue::NewCell(op) => {
                let c = self.cell(dst_ty);
                let s = self.operand(b, op);
                self.flow(c, s);
            }
            RValue::Call { func, args } => self.call(b, func, args, dst, dst_ty),
            _ => {}
        }
    }

    fn call(&mut self, b: usize, func: &Callee, args: &[Operand], dest: u32, dest_ty: &Ty) {
        let nodes: Vec<u32> = args.iter().map(|x| self.operand(b, x)).collect();
        let by_name = |s: &Self, n: &str| s.by_name.get(n.trim_start_matches('@')).copied();
        match func {
            Callee::Static(name) => match by_name(self, name) {
                Some(t) => {
                    if self.ignore_dyn_writers
                        && self.bodies[t as usize].name.starts_with("ts.shape.set.")
                    {
                        return;
                    }
                    if dest != NONE || nodes.iter().any(|&n| n != NONE) {
                        self.bind(&nodes, dest, t, 0);
                    }
                }
                None => {
                    if let Some(row) = crate::rt::find(name.trim_start_matches('@')) {
                        self.helper(b, args, &nodes, dest, dest_ty, row.own);
                    }
                }
            },
            Callee::Virtual { class, slot, .. } => {
                if dest == NONE && nodes.iter().all(|&n| n == NONE) {
                    return;
                }
                let key = SlotKey::Virtual(class.clone(), *slot);
                let targets = self.slot_targets(&key);
                if targets.len() == 1 {
                    let t = targets[0];
                    self.bind(&nodes, dest, t, 0);
                } else if targets.len() > 1 {
                    self.bind_slot(key, &nodes, dest, 0);
                }
            }
            Callee::Bound { witness, slot } => {
                if dest == NONE && nodes.iter().all(|&n| n == NONE) {
                    return;
                }
                let view = match self.operand_ty(b, witness).inner() {
                    Ty::Iface(v) => Some(*v),
                    _ => None,
                };
                let key = SlotKey::Bound(view, *slot);
                let targets = self.slot_targets(&key);
                if targets.len() == 1 {
                    let t = targets[0];
                    self.bind(&nodes, dest, t, 1);
                } else if targets.len() > 1 {
                    self.bind_slot(key, &nodes, dest, 1);
                }
            }
            Callee::Lambda { func, .. } => {
                if (dest != NONE || nodes.iter().any(|&n| n != NONE))
                    && let Some(t) = by_name(self, func)
                {
                    self.bind(&nodes, dest, t, 1);
                }
            }
            Callee::Closure(op) => {
                let callee = self.operand(b, op);
                if callee != NONE {
                    self.closure_calls.push(ClosureCall { callee, args: nodes, dest });
                }
            }
            Callee::Runtime(name) => {
                if (name.starts_with("ts_function_property_") || *name == "ts_fn_define_prop")
                    && let Some(f) = nodes.first()
                {
                    self.propertied.push(*f);
                } else if *name == "ts_map_set_proto"
                    && let Some(&p) = nodes.get(1)
                    && p != NONE
                {
                    self.propertied.push(p);
                }
                let own = crate::rt::find(name).map_or(crate::rt::Own::DEFAULT, |r| r.own);
                self.helper(b, args, &nodes, dest, dest_ty, own);
            }
            Callee::Intrinsic(..) | Callee::Foreign { .. } | Callee::Native(_) => {}
        }
    }

    /// A helper call, read through its row: what it keeps goes into the
    /// containers it was handed, what it answers comes out of them, and a
    /// function it was handed it may call with the rest.
    /// The positions an object of this type keeps its functions in.
    fn methods(&mut self, ty: &Ty) -> Vec<u32> {
        let fields: Vec<(FieldOwner, usize)> = match ty.inner() {
            Ty::Shape(i) => self.a.shapes.get(*i as usize).map_or(Vec::new(), |s| (0..s.fields.len()).map(|k| (FieldOwner::Shape(*i), k)).collect()),
            Ty::Class(c) => self.a.classes.get(c).map_or(Vec::new(), |s| (0..s.fields.len()).map(|k| (FieldOwner::Class(c.clone()), k)).collect()),
            _ => Vec::new(),
        };
        let fns: Vec<(FieldOwner, usize)> =
            fields.into_iter().filter(|(o, k)| self.field_ty(o, *k as u32).is_some_and(|t| fn_typed(&t))).collect();
        fns.into_iter().map(|(o, k)| self.field(&o, k as u32)).collect()
    }

    fn helper(&mut self, b: usize, args: &[Operand], nodes: &[u32], dest: u32, dest_ty: &Ty, own: crate::rt::Own) {
        let a = self.a;
        let tys: Vec<Ty> = args
            .iter()
            .map(|x| match self.operand_ty(b, x) {
                Ty::Class(c) if crate::infer::Infer::native_of(a, &c) == Some(Ty::EventTarget) => Ty::EventTarget,
                t => t,
            })
            .collect();
        let held: Vec<u32> = tys.iter().map(|t| self.contents(t)).collect();
        let keeps = |i: usize| match own.keeps {
            Keeps::Any => true,
            Keeps::Nothing => false,
            Keeps::Into(list) => list.iter().any(|k| *k as usize == i),
        };
        for (c, held_c) in held.iter().enumerate() {
            if *held_c == NONE || (matches!(own.keeps, Keeps::Into(_)) && c != 0) {
                continue;
            }
            for (j, arg) in nodes.iter().enumerate() {
                if j != c && keeps(j) {
                    self.flow(*held_c, *arg);
                }
            }
        }
        // A container the helper makes holds what it keeps, and one that
        // holds functions holds an object's methods rather than the object:
        // `new ReadableStream({ start, pull })` keeps the two closures.
        let made = match own.answers {
            Answer::Fresh | Answer::From(_) => self.contents(dest_ty),
            _ => NONE,
        };
        for (c, held_c) in held.iter().enumerate().map(|(c, h)| (Some(c), *h)).chain(std::iter::once((None, made))) {
            let ty = match c {
                Some(c) => tys[c].clone(),
                None => dest_ty.clone(),
            };
            if held_c == NONE {
                continue;
            }
            for (j, arg) in nodes.iter().enumerate() {
                if Some(j) == c || !keeps(j) {
                    continue;
                }
                if c.is_none() {
                    self.flow(held_c, *arg);
                }
                if holds_functions(&ty) {
                    for m in self.methods(&tys[j]) {
                        self.flow(held_c, m);
                    }
                }
            }
        }
        match own.answers {
            Answer::Arg(i) | Answer::Slot(i) => {
                if let Some(arg) = nodes.get(i as usize) {
                    self.flow(dest, *arg);
                }
            }
            Answer::Fresh | Answer::From(_) => {
                for (c, held_c) in held.iter().enumerate() {
                    let reads = match own.answers {
                        Answer::From(k) => k as usize == c,
                        _ => true,
                    };
                    if reads && *held_c != NONE {
                        self.flow(dest, *held_c);
                    }
                }
            }
        }
        let fns: Vec<u32> = nodes.iter().zip(&tys).filter(|(_, t)| fn_typed(t)).map(|(n, _)| *n).collect();
        if !fns.is_empty() {
            self.runtime_calls.push(RuntimeCall { fns, args: nodes.to_vec() });
        }
    }

    fn read(&mut self) {
        for (b, body) in self.bodies.iter().enumerate() {
            if self.ignore_dyn_writers && body.name.starts_with("ts.shape.set.") {
                continue;
            }
            for block in &body.blocks {
                for st in &block.stmts {
                    match &st.kind {
                        StmtKind::Assign(p, rv) => {
                            let ty = self.place_ty(b, p);
                            let dst = self.place(b, p);
                            self.rvalue(b, rv, dst, &ty);
                        }
                        StmtKind::Eval(rv) => self.rvalue(b, rv, NONE, &Ty::Unknown),
                        _ => {}
                    }
                }
                match &block.term {
                    Term::Call { func, args, dest, .. } => {
                        let dst = dest.as_ref().map_or(NONE, |p| self.place(b, p));
                        let ty = dest.as_ref().map_or(Ty::Void, |p| self.place_ty(b, p));
                        self.call(b, func, args, dst, &ty);
                    }
                    Term::Await { dest: Some(p), .. } => {
                        let dst = self.place(b, p);
                        self.flow(dst, LOOSE);
                    }
                    Term::Return(Some(op)) => {
                        let ret = self.ret(b as u32);
                        let s = self.operand(b, op);
                        self.flow(ret, s);
                    }
                    Term::Yield { value: op, .. } | Term::Throw { value: op, .. } => {
                        let s = self.operand(b, op);
                        self.flow(LOOSE, s);
                    }
                    _ => {}
                }
            }
        }
    }

    /// What the loose class holds: every function stored as an `unknown`.
    fn loose_fns(&mut self) -> Vec<u32> {
        let root = self.find(LOOSE);
        let mut seen_roots: HashSet<u32> = HashSet::default();
        seen_roots.insert(root);
        let mut out: Vec<u32> = self.fns[root as usize].iter().copied().collect();
        let sources = self.to_loose.clone();
        for s in sources {
            let r = self.find(s);
            if seen_roots.insert(r) {
                out.extend(self.fns[r as usize].iter().copied());
            }
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    fn fns_of(&mut self, e: u32, loose_fns: &[u32]) -> Vec<u32> {
        if e == NONE {
            return Vec::new();
        }
        if e == LOOSE {
            return loose_fns.to_vec();
        }
        let r = self.find(e);
        let mut out: Vec<u32> = self.fns[r as usize].iter().copied().collect();
        if self.reads_loose[r as usize] {
            out.extend_from_slice(loose_fns);
        }
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The calls through a function value, to a fixed point: binding one
    /// can bring more functions to another's callee.
    ///
    /// A call whose callee reads `LOOSE` routes its arguments and result
    /// through `LOOSE` once rather than forming the O(calls * loose_fns)
    /// Cartesian product across every boxed function in the program.
    fn settle(&mut self) {
        let mut bound_loose_calls: HashSet<u32> = HashSet::default();
        let mut bound_loose_fns: HashSet<u32> = HashSet::default();
        let mut any_loose_call = false;
        let base = self.closure_calls.len() as u32;
        let mut seen_closure: Vec<(u32, usize)> = vec![(NONE, 0); self.closure_calls.len()];
        let total_rt_fns: usize = self.runtime_calls.iter().map(|rc| rc.fns.len()).sum();
        let mut seen_runtime: Vec<(u32, usize)> = vec![(NONE, 0); total_rt_fns];
        loop {
            let mut grew = false;
            for (i, seen_entry) in seen_closure.iter_mut().enumerate() {
                let callee = self.closure_calls[i].callee;
                if callee == NONE {
                    continue;
                }
                let r = self.find(callee);
                let is_loose = callee == LOOSE || self.reads_loose[r as usize];
                if is_loose {
                    any_loose_call = true;
                    if bound_loose_calls.insert(i as u32) {
                        grew = true;
                        let (args, dest) = (self.closure_calls[i].args.clone(), self.closure_calls[i].dest);
                        for arg in args {
                            self.flow(LOOSE, arg);
                        }
                        self.flow(dest, LOOSE);
                    }
                    continue;
                }
                let len = self.fns[r as usize].len();
                if len == 0 || *seen_entry == (r, len) {
                    continue;
                }
                *seen_entry = (r, len);
                let direct: Vec<u32> = self.fns[r as usize].iter().copied().collect();
                for f in direct {
                    let Some(t) = self.name_body[f as usize] else { continue };
                    if !self.bound.insert((i as u32, t)) {
                        continue;
                    }
                    grew = true;
                    let (args, dest) = (self.closure_calls[i].args.clone(), self.closure_calls[i].dest);
                    // A closure's entry takes its environment first.
                    self.bind(&args, dest, t, 1);
                }
            }
            let mut rt_pos = 0usize;
            for i in 0..self.runtime_calls.len() {
                let n_fns = self.runtime_calls[i].fns.len();
                for k in 0..n_fns {
                    let e = self.runtime_calls[i].fns[k];
                    let slot = rt_pos + k;
                    if e == NONE {
                        continue;
                    }
                    let r = self.find(e);
                    let is_loose = e == LOOSE || self.reads_loose[r as usize];
                    if is_loose {
                        any_loose_call = true;
                        if bound_loose_calls.insert(base + i as u32) {
                            grew = true;
                            let args = self.runtime_calls[i].args.clone();
                            for arg in args {
                                self.flow(LOOSE, arg);
                            }
                        }
                        continue;
                    }
                    let len = self.fns[r as usize].len();
                    if len == 0 || seen_runtime[slot] == (r, len) {
                        continue;
                    }
                    seen_runtime[slot] = (r, len);
                    let direct: Vec<u32> = self.fns[r as usize].iter().copied().collect();
                    for f in direct {
                        let Some(t) = self.name_body[f as usize] else { continue };
                        if !self.bound.insert((base + i as u32, t)) {
                            continue;
                        }
                        grew = true;
                        let args = self.runtime_calls[i].args.clone();
                        self.bind(&args, NONE, t, 1);
                    }
                }
                rt_pos += n_fns;
            }
            if any_loose_call {
                let loose_fns = self.loose_fns();
                for f in loose_fns {
                    let Some(t) = self.name_body[f as usize] else { continue };
                    if !bound_loose_fns.insert(t) {
                        continue;
                    }
                    grew = true;
                    let n_params = self.bodies[t as usize].params.len();
                    for pi in 1..n_params {
                        let param_local = self.bodies[t as usize].params[pi];
                        let p = self.local(t as usize, param_local);
                        self.flow(p, LOOSE);
                    }
                    let ret = self.ret(t);
                    self.flow(LOOSE, ret);
                }
            }
            if !grew {
                break;
            }
        }
    }
}

/// A counted field by its index, its type, whether it is a cell, and the
/// direct graph targets (original nodes or hubs) it emits.
type FieldReach = (u32, Ty, bool, Vec<usize>);

/// A node of the cycle graph: a layout, or the closures of one lambda.
#[derive(Clone, PartialEq, Eq, Hash, Debug)]
enum Node {
    Layout(FieldOwner),
    Lambda(u32),
}

/// Auxiliary hub nodes allocated at indices `n_orig .. out.len()` to factor
/// broad type and function sets so each field emits O(1) edges while
/// preserving exact reachability and SCCs on original nodes.
#[derive(Clone, PartialEq, Eq, Hash)]
enum Hub {
    Unknown,
    Described,
    Sum(u32),
    Iface(u32),
    Class(String),
    Shape(u32),
    Union(u32),
    LooseFns,
    FnRoot(u32),
}

struct Graph<'a, 'b> {
    a: &'a Analysis,
    f: &'b mut Funcs<'a>,
    described: &'a [Ty],
    receivers: &'a HashMap<u32, Vec<Ty>>,
    loose_fns: &'a [u32],
    lambda_ids: &'a HashMap<u32, usize>,
    index: &'a HashMap<Node, usize>,
    live_class_ancestors: &'a HashSet<String>,
    direct_children: &'a HashMap<String, Vec<String>>,
    hub_ids: HashMap<Hub, usize>,
    out: Vec<Vec<usize>>,
}

impl Graph<'_, '_> {
    /// Get or lazily construct an auxiliary hub node and populate its outgoing
    /// edges once.
    fn hub(&mut self, hub: Hub) -> usize {
        if let Some(&id) = self.hub_ids.get(&hub) {
            return id;
        }
        let id = self.out.len();
        self.out.push(Vec::new());
        self.hub_ids.insert(hub.clone(), id);
        let mut edges = Vec::new();
        match hub {
            Hub::Unknown => {
                // `unknown`'s non-primitive members are `Array<unknown>`,
                // `Dict<unknown>` (both self-loops on `Hub::Unknown`), and
                // `Described` (the live `described` slice passed from `emit`).
                if !self.described.is_empty() {
                    let h = self.hub(Hub::Described);
                    edges.push(h);
                }
            }
            Hub::Described => {
                let described = self.described;
                for member in described {
                    self.emit_type(member, LOOSE, &mut edges, 0);
                }
            }
            Hub::Sum(s) => {
                if let Some(members) = self.a.tagged_members(&Ty::Sum(s)) {
                    for member in members {
                        self.emit_type(&member, LOOSE, &mut edges, 0);
                    }
                }
            }
            Hub::Iface(i) => {
                let receivers = self.receivers;
                if let Some(rs) = receivers.get(&i) {
                    for receiver in rs {
                        self.emit_type(receiver, LOOSE, &mut edges, 0);
                    }
                }
            }
            Hub::Class(c) => {
                let native = crate::infer::Infer::native_of(self.a, &c);
                if native.is_none() || native == Some(Ty::EventTarget) {
                    if native == Some(Ty::EventTarget) {
                        let held = self.f.contents(&Ty::EventTarget);
                        self.emit_functions(held, &mut edges);
                    }
                    if let Some(&cid) = self.index.get(&Node::Layout(FieldOwner::Class(c.clone()))) {
                        edges.push(cid);
                    }
                    let direct_children = self.direct_children;
                    if let Some(kids) = direct_children.get(&c) {
                        for child in kids {
                            if native.is_none() && !direct_children.contains_key(child) {
                                if let Some(&cid) = self.index.get(&Node::Layout(FieldOwner::Class(child.clone()))) {
                                    edges.push(cid);
                                }
                            } else {
                                let ch = self.hub(Hub::Class(child.clone()));
                                edges.push(ch);
                            }
                        }
                    }
                }
            }
            Hub::Shape(i) => {
                // Non-transitive: direct edges to the shape, its layout twins,
                // and the shapes it widens to.
                for &twin in self.a.layout_twins.get(i as usize).iter().flat_map(|v| v.iter()) {
                    if let Some(&tid) = self.index.get(&Node::Layout(FieldOwner::Shape(twin))) {
                        edges.push(tid);
                    }
                }
                if let Some(&sid) = self.index.get(&Node::Layout(FieldOwner::Shape(i))) {
                    edges.push(sid);
                }
                for &wider in self.a.widened.get(&i).iter().flat_map(|v| v.iter()) {
                    if let Some(&wid) = self.index.get(&Node::Layout(FieldOwner::Shape(wider))) {
                        edges.push(wid);
                    }
                }
            }
            Hub::Union(u) => {
                let a = self.a;
                if let Some(info) = a.unions.get(u as usize) {
                    for (_, owner) in &info.members {
                        match owner {
                            FieldOwner::Class(c) => {
                                self.emit_type(&Ty::Class(c.clone()), LOOSE, &mut edges, 0);
                            }
                            _ => {
                                if let Some(&oid) = self.index.get(&Node::Layout(owner.clone())) {
                                    edges.push(oid);
                                }
                            }
                        }
                    }
                }
            }
            Hub::LooseFns => {
                for &f in self.loose_fns {
                    if let Some(&lid) = self.lambda_ids.get(&f) {
                        edges.push(lid);
                    }
                }
            }
            Hub::FnRoot(r) => {
                for &f in &self.f.fns[r as usize] {
                    if let Some(&lid) = self.lambda_ids.get(&f) {
                        edges.push(lid);
                    }
                }
                if self.f.reads_loose[r as usize] && !self.loose_fns.is_empty() {
                    let lh = self.hub(Hub::LooseFns);
                    edges.push(lh);
                }
            }
        }
        if edges.len() > 1 {
            edges.sort_unstable();
            edges.dedup();
        }
        edges.retain(|&t| t != id);
        self.out[id] = edges;
        id
    }

    /// Emit direct graph targets (original nodes or hubs) reachable from a
    /// value of type `t` held at function position `at`.
    fn emit_type(&mut self, t: &Ty, at: u32, out: &mut Vec<usize>, depth: u32) {
        if depth > 24 {
            return;
        }
        match t.inner() {
            Ty::Unknown => {
                if !self.described.is_empty() {
                    let h = self.hub(Hub::Unknown);
                    out.push(h);
                }
            }
            Ty::Sum(s) => {
                let h = self.hub(Hub::Sum(*s));
                out.push(h);
            }
            Ty::Described => {
                if !self.described.is_empty() {
                    let h = self.hub(Hub::Described);
                    out.push(h);
                }
            }
            // The target reaches its registrations, as any target does, and
            // the block of whichever class under this one was constructed.
            // An event reaches nothing the walk can follow.
            Ty::Class(c) => {
                if !self.live_class_ancestors.contains(c) {
                    return;
                }
                let native = crate::infer::Infer::native_of(self.a, c);
                if let Some(ref n) = native
                    && *n != Ty::EventTarget
                {
                    return;
                }
                if native.is_none() && !self.direct_children.contains_key(c) {
                    if let Some(&cid) = self.index.get(&Node::Layout(FieldOwner::Class(c.clone()))) {
                        out.push(cid);
                    }
                } else {
                    let h = self.hub(Hub::Class(c.clone()));
                    out.push(h);
                }
            }
            Ty::Iface(i) => {
                // A witness owns its actual receiver, not fields of its view.
                if self.receivers.contains_key(i) {
                    let h = self.hub(Hub::Iface(*i));
                    out.push(h);
                }
            }
            Ty::Shape(i) => {
                let has_twins = self.a.layout_twins.get(*i as usize).is_some_and(|ts| !ts.is_empty());
                let has_widened = self.a.widened.get(i).is_some_and(|ws| !ws.is_empty());
                if has_twins || has_widened {
                    let h = self.hub(Hub::Shape(*i));
                    out.push(h);
                } else if let Some(&sid) = self.index.get(&Node::Layout(FieldOwner::Shape(*i))) {
                    out.push(sid);
                }
            }
            Ty::Tuple(items) => {
                if let Some(&i) = self.a.tuple_shape.get(items.as_slice())
                    && let Some(&tid) = self.index.get(&Node::Layout(FieldOwner::Tuple(i)))
                {
                    out.push(tid);
                }
                for x in items {
                    self.emit_type(x, at, out, depth + 1);
                }
            }
            // A container owns what it holds, and a function in it is one of
            // those its type's contents were ever handed.
            Ty::Array(e) | Ty::Dict(e) | Ty::Set(e) => {
                let held = self.f.contents(t);
                self.emit_type(e, held, out, depth + 1);
            }
            Ty::Map(key, value) => {
                let held = self.f.contents(t);
                self.emit_type(key, LOOSE, out, depth + 1);
                self.emit_type(value, held, out, depth + 1);
            }
            Ty::Fn(_) => self.emit_functions(at, out),
            Ty::EventTarget
            | Ty::ReadableStream(_)
            | Ty::StreamController(_)
            | Ty::WritableStream(_)
            | Ty::WritableController
            | Ty::StreamWrap => {
                let held = self.f.contents(t);
                self.emit_functions(held, out);
            }
            Ty::Union(u)
                if self.a.unions.get(*u as usize).is_some_and(|info| !info.members.is_empty()) =>
            {
                let h = self.hub(Hub::Union(*u));
                out.push(h);
            }
            // Everything else the traversal cannot follow, so it is not an
            // edge: leaving one out costs a cycle through it, and putting one
            // in without a traversal would cost correctness.
            _ => {}
        }
    }

    /// Emit the hub node for the closures a position holding functions may hold.
    fn emit_functions(&mut self, at: u32, out: &mut Vec<usize>) {
        if at == NONE {
            return;
        }
        if at == LOOSE {
            if !self.loose_fns.is_empty() {
                let h = self.hub(Hub::LooseFns);
                out.push(h);
            }
            return;
        }
        let r = self.f.find(at);
        let has_direct = !self.f.fns[r as usize].is_empty();
        let reads_loose = self.f.reads_loose[r as usize];
        if !has_direct {
            if reads_loose && !self.loose_fns.is_empty() {
                let h = self.hub(Hub::LooseFns);
                out.push(h);
            }
            return;
        }
        let h = self.hub(Hub::FnRoot(r));
        out.push(h);
    }
}

struct LiveLayouts<'a> {
    a: &'a Analysis,
    described: &'a [Ty],
    receivers: &'a HashMap<u32, Vec<Ty>>,
    written_shape_rest: &'a HashSet<u32>,
    seen_tys: HashSet<Ty>,
    shapes: HashSet<u32>,
    tuples: HashSet<u32>,
    shape_queue: Vec<u32>,
    tuple_queue: Vec<u32>,
}

impl<'a> LiveLayouts<'a> {
    fn new(
        a: &'a Analysis,
        described: &'a [Ty],
        receivers: &'a HashMap<u32, Vec<Ty>>,
        written_shape_rest: &'a HashSet<u32>,
    ) -> Self {
        Self {
            a,
            described,
            receivers,
            written_shape_rest,
            seen_tys: HashSet::default(),
            shapes: HashSet::default(),
            tuples: HashSet::default(),
            shape_queue: Vec::new(),
            tuple_queue: Vec::new(),
        }
    }

    fn add_shape(&mut self, i: u32) {
        let a = self.a;
        if (i as usize) >= a.shapes.len() || !self.shapes.insert(i) {
            return;
        }
        self.shape_queue.push(i);
        for &twin in a.layout_twins.get(i as usize).iter().flat_map(|v| v.iter()) {
            self.add_shape(twin);
        }
        for &wider in a.widened.get(&i).iter().flat_map(|v| v.iter()) {
            self.add_shape(wider);
        }
    }

    fn add_tuple(&mut self, i: u32) {
        if (i as usize) >= self.a.shapes.len() || !self.tuples.insert(i) {
            return;
        }
        self.tuple_queue.push(i);
    }

    fn visit_owner(&mut self, owner: &FieldOwner) {
        let a = self.a;
        match owner {
            FieldOwner::Shape(i) => self.add_shape(*i),
            FieldOwner::Tuple(i) => self.add_tuple(*i),
            FieldOwner::Union(u) => {
                if let Some(info) = a.unions.get(*u as usize) {
                    for (_, m) in &info.members {
                        self.visit_owner(m);
                    }
                }
            }
            FieldOwner::Sum(s) => self.visit_ty(&Ty::Sum(*s)),
            FieldOwner::Unknown => self.visit_ty(&Ty::Unknown),
            FieldOwner::Cell(t) => self.visit_ty(t),
            _ => {}
        }
    }

    fn visit_place(&mut self, p: &Place) {
        if let Place::Field { owner, .. } = p {
            self.visit_owner(owner);
        }
    }

    fn visit_operand(&mut self, op: &Operand) {
        if let Operand::Copy(p) | Operand::Move(p) = op {
            self.visit_place(p);
        }
    }

    fn visit_rvalue(&mut self, rv: &RValue) {
        match rv {
            RValue::Object { shape, .. } => self.add_shape(*shape),
            RValue::Tuple { shape, .. } => self.add_tuple(*shape),
            RValue::Array { elem, .. } => self.visit_ty(elem),
            RValue::Load(p) => self.visit_place(p),
            RValue::Box(_, ty) | RValue::Unbox(_, ty) | RValue::FromBits(_, ty) => {
                self.visit_ty(ty);
            }
            RValue::SumNew { desc: Some(ty), .. } => self.visit_ty(ty),
            RValue::UnionTag { union, .. } => self.visit_ty(&Ty::Union(*union)),
            RValue::NapiFrom(b) => self.visit_ty(&b.1),
            RValue::NapiInto(b) => self.visit_ty(&b.1),
            _ => {}
        }
        rvalue_reads(rv, &mut |op| self.visit_operand(op));
    }

    fn visit_body(&mut self, body: &Body) {
        self.visit_ty(&body.ret.0);
        for local in &body.locals {
            self.visit_ty(&local.ty);
        }
        for blk in &body.blocks {
            for st in &blk.stmts {
                match &st.kind {
                    StmtKind::Assign(p, rv) => {
                        self.visit_place(p);
                        self.visit_rvalue(rv);
                    }
                    StmtKind::Eval(rv) => self.visit_rvalue(rv),
                    StmtKind::Dup(op) | StmtKind::Drop(op) => self.visit_operand(op),
                    StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                }
            }
        }
    }

    fn visit_ty(&mut self, t: &Ty) {
        let a = self.a;
        let described = self.described;
        let receivers = self.receivers;
        let inner = t.inner();
        if self.seen_tys.contains(inner) {
            return;
        }
        self.seen_tys.insert(inner.clone());
        match inner {
            Ty::Shape(i) => self.add_shape(*i),
            Ty::Tuple(items) => {
                if let Some(&i) = a.tuple_shape.get(items.as_slice()) {
                    self.add_tuple(i);
                }
                for x in items {
                    self.visit_ty(x);
                }
            }
            Ty::Union(u) => {
                if let Some(info) = a.unions.get(*u as usize) {
                    for (_, m) in &info.members {
                        self.visit_owner(m);
                    }
                }
            }
            Ty::Unknown => {
                for m in described {
                    self.visit_ty(m);
                }
            }
            Ty::Sum(_) => {
                if let Some(members) = a.tagged_members(inner) {
                    for m in members {
                        self.visit_ty(&m);
                    }
                }
            }
            Ty::Described => {
                for m in described {
                    self.visit_ty(m);
                }
            }
            Ty::Iface(i) => {
                if let Some(rs) = receivers.get(i) {
                    for r in rs {
                        self.visit_ty(r);
                    }
                }
            }
            Ty::Array(e) | Ty::Dict(e) | Ty::Set(e) | Ty::Promise(e) | Ty::Iter(e) => self.visit_ty(e),
            Ty::Map(k, v) => {
                self.visit_ty(k);
                self.visit_ty(v);
            }
            _ => {}
        }
    }

    fn drain(&mut self) {
        let a = self.a;
        loop {
            let mut progressed = false;
            while let Some(i) = self.shape_queue.pop() {
                progressed = true;
                if let Some(sh) = a.shapes.get(i as usize) {
                    for f in &sh.fields {
                        self.visit_ty(&f.ty);
                    }
                    if self.written_shape_rest.contains(&i) {
                        self.visit_ty(&crate::infer::rest_ty());
                    }
                }
            }
            while let Some(i) = self.tuple_queue.pop() {
                progressed = true;
                if let Some(sh) = a.shapes.get(i as usize) {
                    for f in &sh.fields {
                        self.visit_ty(&f.ty);
                    }
                }
            }
            if !progressed {
                break;
            }
        }
    }
}

/// Live classes, live closure environments, and actually written class/rest
/// slots gathered in one linear pass over the live MIR `bodies`.
struct MirFacts {
    live_classes: HashSet<String>,
    live_class_ancestors: HashSet<String>,
    direct_children: HashMap<String, Vec<String>>,
    written_class_fields: HashMap<String, HashSet<u32>>,
    written_class_rest: HashSet<String>,
    written_shape_rest: HashSet<u32>,
    live_envs: HashSet<u32>,
    live_cell_tys: Vec<Ty>,
    mutated_shapes: HashSet<u32>,
    mutated_tuples: HashSet<u32>,
    mutated_classes_outside_ctor: HashSet<String>,
    error_family: HashSet<String>,
}

fn ctor_class_name<'a>(a: &Analysis, sym: &'a str) -> Option<&'a str> {
    let bare = sym.trim_start_matches('@');
    let cls = bare.strip_prefix("ts.")?.strip_suffix(".ctor")?;
    a.classes.contains_key(cls).then_some(cls)
}

fn count_local_defs(body: &Body) -> Vec<u32> {
    let mut defs = vec![0u32; body.locals.len()];
    for &p in &body.params {
        if let Some(d) = defs.get_mut(p as usize) {
            *d += 1;
        }
    }
    for block in &body.blocks {
        for st in &block.stmts {
            if let StmtKind::Assign(Place::Local(l), _) = &st.kind
                && let Some(d) = defs.get_mut(*l as usize)
            {
                *d += 1;
            }
        }
        if let Some(l) = terminator_writes(&block.term)
            && let Some(d) = defs.get_mut(l as usize)
        {
            *d += 1;
        }
    }
    defs
}

fn place_reads_any(p: &Place, set: &HashSet<LocalId>) -> bool {
    match p {
        Place::Local(_) | Place::Global(_) => false,
        Place::Field { base, .. } | Place::Cell(base) => set.contains(base),
        Place::Index { base, index } => {
            set.contains(base) || index.local().is_some_and(|l| set.contains(&l))
        }
    }
}

fn rvalue_reads_any(rv: &RValue, set: &HashSet<LocalId>) -> bool {
    let mut found = false;
    rvalue_reads(rv, &mut |op| {
        if let Some(l) = op.local()
            && set.contains(&l)
        {
            found = true;
        }
    });
    found
}

fn super_ctor_call_target<'a>(
    a: &Analysis,
    sym: &'a str,
    args: &[Operand],
    aliases: &HashSet<LocalId>,
) -> Option<&'a str> {
    let base = ctor_class_name(a, sym)?;
    let first = args.first()?.local()?;
    if !aliases.contains(&first) {
        return None;
    }
    if args[1..].iter().any(|arg| arg.local().is_some_and(|l| aliases.contains(&l))) {
        return None;
    }
    Some(base)
}

/// Classes whose constructor (`ts.<C>.ctor`, if emitted) provably never lets
/// `this` escape to any other object, function, global, or return value before
/// completing all field writes (including transitively across `super(...)`).
/// Also returns the local aliases of `this` inside each such constructor body.
fn compute_non_escaping_ctors(
    a: &Analysis,
    bodies: &[Body],
) -> (HashSet<String>, HashMap<usize, HashSet<LocalId>>) {
    let mut raw: HashMap<String, (bool, Vec<String>)> = HashMap::default();
    let mut ctor_aliases: HashMap<usize, HashSet<LocalId>> = HashMap::default();
    for (bi, body) in bodies.iter().enumerate() {
        let Some(cls) = ctor_class_name(a, &body.name) else { continue };
        let Some(&this_local) = body.params.first() else {
            raw.insert(cls.to_string(), (true, Vec::new()));
            continue;
        };
        if body.locals.get(this_local as usize).is_none_or(|d| d.cell) {
            raw.insert(cls.to_string(), (true, Vec::new()));
            continue;
        }
        let defs = count_local_defs(body);
        let mut aliases: HashSet<LocalId> = HashSet::default();
        aliases.insert(this_local);
        loop {
            let mut grew = false;
            for block in &body.blocks {
                for st in &block.stmts {
                    if let StmtKind::Assign(
                        Place::Local(d),
                        RValue::Use(
                            Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                        )
                        | RValue::Load(Place::Local(src)),
                    ) = &st.kind
                        && aliases.contains(src)
                        && defs.get(*d as usize).copied() == Some(1)
                        && body.locals.get(*d as usize).is_some_and(|ld| !ld.cell)
                        && aliases.insert(*d)
                    {
                        grew = true;
                    }
                }
            }
            if !grew {
                break;
            }
        }
        let mut escaped = false;
        let mut super_deps: Vec<String> = Vec::new();
        'scan: for block in &body.blocks {
            for st in &block.stmts {
                match &st.kind {
                    StmtKind::Dup(_)
                    | StmtKind::Drop(_)
                    | StmtKind::StorageLive(_)
                    | StmtKind::StorageDead(_) => {}
                    StmtKind::Assign(place, rv) => {
                        if let Place::Local(d) = place
                            && aliases.contains(d)
                        {
                            continue;
                        }
                        if let Place::Field { base, .. } = place
                            && aliases.contains(base)
                        {
                            if rvalue_reads_any(rv, &aliases) {
                                escaped = true;
                                break 'scan;
                            }
                            continue;
                        }
                        if place_reads_any(place, &aliases) {
                            escaped = true;
                            break 'scan;
                        }
                        match rv {
                            RValue::Load(Place::Field { base, .. })
                            | RValue::Use(
                                Operand::Copy(Place::Field { base, .. })
                                | Operand::Move(Place::Field { base, .. }),
                            ) if aliases.contains(base) => {}
                            RValue::Call { func: Callee::Static(sym), args }
                                if rvalue_reads_any(rv, &aliases) =>
                            {
                                if let Some(base) = super_ctor_call_target(a, sym, args, &aliases) {
                                    super_deps.push(base.to_string());
                                } else {
                                    escaped = true;
                                    break 'scan;
                                }
                            }
                            _ => {
                                if rvalue_reads_any(rv, &aliases) {
                                    escaped = true;
                                    break 'scan;
                                }
                            }
                        }
                    }
                    StmtKind::Eval(rv) => match rv {
                        RValue::Call { func: Callee::Static(sym), args }
                            if rvalue_reads_any(rv, &aliases) =>
                        {
                            if let Some(base) = super_ctor_call_target(a, sym, args, &aliases) {
                                super_deps.push(base.to_string());
                            } else {
                                escaped = true;
                                break 'scan;
                            }
                        }
                        _ => {
                            if rvalue_reads_any(rv, &aliases) {
                                escaped = true;
                                break 'scan;
                            }
                        }
                    },
                }
            }
            match &block.term {
                Term::Call { func: Callee::Static(sym), args, dest, .. } => {
                    let dest_touches = dest.as_ref().is_some_and(|p| match p {
                        Place::Local(l) => aliases.contains(l),
                        Place::Field { base, .. } if aliases.contains(base) => false,
                        other => place_reads_any(other, &aliases),
                    });
                    if dest_touches {
                        escaped = true;
                        break 'scan;
                    }
                    if args.iter().any(|arg| arg.local().is_some_and(|l| aliases.contains(&l))) {
                        if let Some(base) = super_ctor_call_target(a, sym, args, &aliases) {
                            super_deps.push(base.to_string());
                        } else {
                            escaped = true;
                            break 'scan;
                        }
                    }
                }
                term => {
                    let dest_touches = match term {
                        Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } => {
                            match p {
                                Place::Local(l) => aliases.contains(l),
                                Place::Field { base, .. } if aliases.contains(base) => false,
                                other => place_reads_any(other, &aliases),
                            }
                        }
                        _ => false,
                    };
                    if dest_touches || terminator_reads(term).into_iter().any(|l| aliases.contains(&l))
                    {
                        escaped = true;
                        break 'scan;
                    }
                }
            }
        }
        if !escaped {
            ctor_aliases.insert(bi, aliases);
        }
        raw.insert(cls.to_string(), (escaped, super_deps));
    }

    let mut non_escaping: HashSet<String> = a
        .classes
        .keys()
        .filter(|c| raw.get(*c).is_none_or(|(esc, _)| !*esc))
        .cloned()
        .collect();
    loop {
        let mut changed = false;
        for (cls, (esc, deps)) in &raw {
            if *esc || !non_escaping.contains(cls) {
                continue;
            }
            if deps.iter().any(|dep| !non_escaping.contains(dep)) {
                non_escaping.remove(cls);
                changed = true;
            }
        }
        for (cls, info) in &a.classes {
            if !non_escaping.contains(cls) {
                continue;
            }
            if let Some(base) = info.base.as_deref()
                && !non_escaping.contains(base)
            {
                non_escaping.remove(cls);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    (non_escaping, ctor_aliases)
}

#[derive(Default)]
struct InitWrites {
    stmts: HashSet<(usize, usize, usize)>,
    terms: HashSet<(usize, usize)>,
}

/// Statement `(body_idx, block_id, stmt_idx)` and call-terminator `(body_idx,
/// block_id)` positions that initialize a freshly allocated `RValue::New`
/// instance along every pre-escape path (handling constructors that
/// `inline::run` inlined into their caller, including copy/move chains, reused
/// locals across loops or branches, optional-parameter merges, and `super()`
/// calls to non-escaping base constructors).
///
/// Uses a sparse flow-sensitive forward dataflow analysis per body:
/// a local `l` maps to `site_id` only while it provably holds the current
/// unescaped object from `site_id` and no live `None`-tagged local, field,
/// global, container, or external call can hold a reference to that object.
fn collect_inlined_init_writes(
    a: &Analysis,
    bodies: &[Body],
    non_escaping_ctors: &HashSet<String>,
) -> InitWrites {
    fn kill_site(state: &mut HashMap<LocalId, u32>, k: u32) {
        state.retain(|_, v| *v != k);
    }

    fn kill_local_site(state: &mut HashMap<LocalId, u32>, l: LocalId) {
        if let Some(&k) = state.get(&l) {
            kill_site(state, k);
        }
    }

    fn kill_rvalue_reads(state: &mut HashMap<LocalId, u32>, rv: &RValue) {
        if state.is_empty() {
            return;
        }
        rvalue_reads(rv, &mut |op| {
            if let Some(l) = op.local() {
                kill_local_site(state, l);
            }
        });
    }

    fn kill_place_reads(state: &mut HashMap<LocalId, u32>, p: &Place) {
        if state.is_empty() {
            return;
        }
        match p {
            Place::Local(_) | Place::Global(_) => {}
            Place::Field { base, .. } | Place::Cell(base) => kill_local_site(state, *base),
            Place::Index { base, index } => {
                kill_local_site(state, *base);
                if let Some(l) = index.local() {
                    kill_local_site(state, l);
                }
            }
        }
    }

    let mut init_writes = InitWrites::default();
    for (bi, body) in bodies.iter().enumerate() {
        if body.blocks.is_empty() {
            continue;
        }
        let mut sites: Vec<&str> = Vec::new();
        let mut site_at: HashMap<(usize, usize), u32> = HashMap::default();
        for (bb, blk) in body.blocks.iter().enumerate() {
            for (si, st) in blk.stmts.iter().enumerate() {
                if let StmtKind::Assign(Place::Local(_), RValue::New { class, .. }) = &st.kind {
                    let id = sites.len() as u32;
                    sites.push(class.as_str());
                    site_at.insert((bb, si), id);
                }
            }
        }
        if sites.is_empty() {
            continue;
        }

        // `live_in_sets` covers statement places and `terminator_reads`, but
        // not `Term::Call`/`Term::Await` destination base/index locals; pin
        // those as always-live so filtering at joins stays sound.
        let live_in = crate::mir::live_in_sets(body);
        let mut always_live: HashSet<LocalId> = HashSet::default();
        for blk in &body.blocks {
            if let Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } = &blk.term
            {
                match p {
                    Place::Field { base, .. } | Place::Cell(base) => {
                        always_live.insert(*base);
                    }
                    Place::Index { base, index } => {
                        always_live.insert(*base);
                        if let Some(l) = index.local() {
                            always_live.insert(l);
                        }
                    }
                    Place::Local(_) | Place::Global(_) => {}
                }
            }
        }

        let step_block = |bb: usize,
                          state: &mut HashMap<LocalId, u32>,
                          mut record: Option<&mut InitWrites>|
         -> (Vec<usize>, Vec<usize>, Option<u32>) {
            let blk = &body.blocks[bb];
            for (si, st) in blk.stmts.iter().enumerate() {
                match &st.kind {
                    StmtKind::Dup(_)
                    | StmtKind::Drop(_)
                    | StmtKind::StorageLive(_)
                    | StmtKind::StorageDead(_) => {}
                    StmtKind::Assign(Place::Local(d), RValue::New { class, args, ctor, .. }) => {
                        if !state.is_empty() {
                            for arg in args {
                                if let Some(l) = arg.local() {
                                    kill_local_site(state, l);
                                }
                            }
                        }
                        let site_id = site_at[&(bb, si)];
                        // Invalidate any previous iteration's object from this site.
                        kill_site(state, site_id);
                        let d_is_cell = body.locals.get(*d as usize).is_none_or(|ld| ld.cell);
                        let ctor_safe = !crate::infer::Infer::runs_ctor(a, class, *ctor)
                            || non_escaping_ctors.contains(class);
                        if !d_is_cell && ctor_safe {
                            state.insert(*d, site_id);
                        } else {
                            state.remove(d);
                        }
                    }
                    StmtKind::Assign(Place::Local(d), rv) => {
                        if state.is_empty() {
                            continue;
                        }
                        let d_is_cell = body.locals.get(*d as usize).is_none_or(|ld| ld.cell);
                        match rv {
                            RValue::Use(
                                Operand::Copy(Place::Local(src)) | Operand::Move(Place::Local(src)),
                            )
                            | RValue::Load(Place::Local(src)) => {
                                if let Some(&k) = state.get(src) {
                                    if d_is_cell {
                                        kill_site(state, k);
                                        state.remove(d);
                                    } else {
                                        state.insert(*d, k);
                                    }
                                } else {
                                    state.remove(d);
                                }
                            }
                            RValue::Load(Place::Field { .. })
                            | RValue::Use(
                                Operand::Copy(Place::Field { .. })
                                | Operand::Move(Place::Field { .. }),
                            ) => {
                                state.remove(d);
                            }
                            RValue::Call { func: Callee::Static(sym), args }
                                if ctor_class_name(a, sym)
                                    .is_some_and(|base| non_escaping_ctors.contains(base))
                                    && args
                                        .first()
                                        .and_then(|o| o.local())
                                        .is_some_and(|l| state.contains_key(&l)) =>
                            {
                                for arg in &args[1..] {
                                    if let Some(l) = arg.local() {
                                        kill_local_site(state, l);
                                    }
                                }
                                state.remove(d);
                            }
                            _ => {
                                kill_rvalue_reads(state, rv);
                                state.remove(d);
                            }
                        }
                    }
                    StmtKind::Assign(
                        Place::Field { base, owner: FieldOwner::Class(owner_cls), .. },
                        rv,
                    ) => {
                        if state.is_empty() {
                            continue;
                        }
                        // Any fresh object referenced in `rv` escapes into a heap field
                        // (including self-stores like `this.self = this`).
                        kill_rvalue_reads(state, rv);
                        if let Some(&k) = state.get(base) {
                            let new_cls = sites[k as usize];
                            if owner_cls.as_str() == new_cls
                                || crate::infer::Infer::derives_from(a, new_cls, owner_cls)
                            {
                                if let Some(out) = record.as_deref_mut() {
                                    out.stmts.insert((bi, bb, si));
                                }
                            } else {
                                kill_site(state, k);
                            }
                        }
                    }
                    StmtKind::Assign(place, rv) => {
                        if state.is_empty() {
                            continue;
                        }
                        kill_rvalue_reads(state, rv);
                        kill_place_reads(state, place);
                    }
                    StmtKind::Eval(rv) => {
                        if state.is_empty() {
                            continue;
                        }
                        match rv {
                            RValue::Call { func: Callee::Static(sym), args }
                                if ctor_class_name(a, sym)
                                    .is_some_and(|base| non_escaping_ctors.contains(base))
                                    && args
                                        .first()
                                        .and_then(|o| o.local())
                                        .is_some_and(|l| state.contains_key(&l)) =>
                            {
                                for arg in &args[1..] {
                                    if let Some(l) = arg.local() {
                                        kill_local_site(state, l);
                                    }
                                }
                            }
                            _ => kill_rvalue_reads(state, rv),
                        }
                    }
                }
            }

            let mut normal_edges: Vec<usize> = Vec::new();
            let mut unwind_edges: Vec<usize> = Vec::new();
            let mut unwind_kill: Option<u32> = None;
            match &blk.term {
                Term::Call {
                    func: Callee::Static(sym),
                    args,
                    dest: None,
                    ret,
                    unwind,
                } if !state.is_empty()
                    && ctor_class_name(a, sym)
                        .is_some_and(|base| non_escaping_ctors.contains(base))
                    && args
                        .first()
                        .and_then(|o| o.local())
                        .is_some_and(|l| state.contains_key(&l)) =>
                {
                    for arg in &args[1..] {
                        if let Some(l) = arg.local() {
                            kill_local_site(state, l);
                        }
                    }
                    unwind_kill = args
                        .first()
                        .and_then(|o| o.local())
                        .and_then(|l| state.get(&l).copied());
                    normal_edges.push(*ret as usize);
                    if let Some(u) = unwind {
                        unwind_edges.push(*u as usize);
                    }
                }
                Term::Call {
                    dest: Some(Place::Field { base, owner: FieldOwner::Class(owner_cls), .. }),
                    ret,
                    unwind,
                    ..
                } => {
                    if !state.is_empty() {
                        for l in terminator_reads(&blk.term) {
                            kill_local_site(state, l);
                        }
                        if let Some(&k) = state.get(base) {
                            let new_cls = sites[k as usize];
                            if owner_cls.as_str() == new_cls
                                || crate::infer::Infer::derives_from(a, new_cls, owner_cls)
                            {
                                if let Some(out) = record.as_deref_mut() {
                                    out.terms.insert((bi, bb));
                                }
                                unwind_kill = Some(k);
                            } else {
                                kill_site(state, k);
                            }
                        }
                    }
                    normal_edges.push(*ret as usize);
                    if let Some(u) = unwind {
                        unwind_edges.push(*u as usize);
                    }
                }
                Term::Call { dest: Some(Place::Local(d)), ret, unwind, .. } => {
                    if !state.is_empty() {
                        for l in terminator_reads(&blk.term) {
                            kill_local_site(state, l);
                        }
                        unwind_kill = state.get(d).copied();
                        state.remove(d);
                    }
                    normal_edges.push(*ret as usize);
                    if let Some(u) = unwind {
                        unwind_edges.push(*u as usize);
                    }
                }
                Term::Await { .. } | Term::Yield { .. } => {
                    state.clear();
                    for succ in blk.term.successors() {
                        normal_edges.push(succ as usize);
                    }
                }
                term => {
                    if !state.is_empty() {
                        for l in terminator_reads(term) {
                            kill_local_site(state, l);
                        }
                        if let Term::Call { dest: Some(p), .. } = term {
                            kill_place_reads(state, p);
                        }
                    }
                    for succ in term.successors() {
                        normal_edges.push(succ as usize);
                    }
                }
            }
            (normal_edges, unwind_edges, unwind_kill)
        };

        let n_blks = body.blocks.len();
        let mut in_state: Vec<Option<HashMap<LocalId, u32>>> = vec![None; n_blks];
        let mut in_work = vec![false; n_blks];
        let mut work: std::collections::VecDeque<usize> = std::collections::VecDeque::new();
        in_state[0] = Some(HashMap::default());
        in_work[0] = true;
        work.push_back(0);

        let join_edge = |succ: usize,
                         out: &HashMap<LocalId, u32>,
                         in_state: &mut [Option<HashMap<LocalId, u32>>],
                         work: &mut std::collections::VecDeque<usize>,
                         in_work: &mut [bool]| {
            let filtered: HashMap<LocalId, u32> = if out.is_empty() {
                HashMap::default()
            } else {
                let live = live_in.get(&(succ as BlockId));
                out.iter()
                    .filter(|&(l, _)| {
                        always_live.contains(l) || live.is_some_and(|s| s.contains(l))
                    })
                    .map(|(&l, &k)| (l, k))
                    .collect()
            };
            let changed = match &mut in_state[succ] {
                slot @ None => {
                    *slot = Some(filtered);
                    true
                }
                Some(cur) => {
                    if cur.is_empty() {
                        false
                    } else {
                        let mut killed: HashSet<u32> = HashSet::default();
                        for (&l, &k) in cur.iter() {
                            if filtered.get(&l) != Some(&k) {
                                killed.insert(k);
                            }
                        }
                        for (&l, &k) in &filtered {
                            if cur.get(&l) != Some(&k) {
                                killed.insert(k);
                            }
                        }
                        if killed.is_empty() {
                            false
                        } else {
                            let before = cur.len();
                            cur.retain(|_, k| !killed.contains(k));
                            cur.len() != before
                        }
                    }
                }
            };
            if changed && !in_work[succ] {
                in_work[succ] = true;
                work.push_back(succ);
            }
        };

        while let Some(bb) = work.pop_front() {
            in_work[bb] = false;
            let Some(mut state) = in_state[bb].clone() else { continue };
            let (normal_edges, unwind_edges, unwind_kill) = step_block(bb, &mut state, None);
            for succ in normal_edges {
                join_edge(succ, &state, &mut in_state, &mut work, &mut in_work);
            }
            if !unwind_edges.is_empty() {
                if let Some(k) = unwind_kill {
                    kill_site(&mut state, k);
                }
                for succ in unwind_edges {
                    join_edge(succ, &state, &mut in_state, &mut work, &mut in_work);
                }
            }
        }

        for (bb, slot) in in_state.into_iter().enumerate() {
            let Some(mut state) = slot else { continue };
            let _ = step_block(bb, &mut state, Some(&mut init_writes));
        }
    }
    init_writes
}

fn collect_mir_facts(a: &Analysis, bodies: &[Body], reps: &[u32]) -> MirFacts {
    let mut live_classes: HashSet<String> = HashSet::default();
    let mut written_class_fields: HashMap<String, HashSet<u32>> = HashMap::default();
    let mut written_class_rest: HashSet<String> = HashSet::default();
    let mut raw_shape_rest: Vec<u32> = Vec::new();
    let mut live_envs: HashSet<u32> = HashSet::default();
    let mut live_cell_tys: Vec<Ty> = Vec::new();
    let mut mutated_shapes: HashSet<u32> = HashSet::default();
    let mut mutated_tuples: HashSet<u32> = HashSet::default();
    let mut mutated_classes_outside_ctor: HashSet<String> = HashSet::default();

    let (non_escaping_ctors, ctor_aliases) = compute_non_escaping_ctors(a, bodies);
    let init_writes = collect_inlined_init_writes(a, bodies, &non_escaping_ctors);

    // Runtime-constructed error classes whose constructors are synthesized in
    // LLVM IR rather than MIR bodies (matching `prune_unreachable` roots).
    let mut error_roots: Vec<&str> = Vec::new();
    for name in ["Error", "CancellationError"] {
        if a.classes.contains_key(name) {
            live_classes.insert(name.to_string());
            error_roots.push(name);
        }
    }
    for name in &a.synth_errors {
        if a.classes.contains_key(name) {
            live_classes.insert(name.clone());
            error_roots.push(name.as_str());
        }
    }
    let mut error_family: HashSet<String> = error_roots.iter().map(|s| (*s).to_string()).collect();
    for c in a.classes.keys() {
        if error_roots.iter().any(|root| crate::infer::Infer::derives_from(a, c, root)) {
            error_family.insert(c.clone());
        }
    }
    for name in error_roots {
        if let Some(info) = a.classes.get(name) {
            let entry = written_class_fields.entry(name.to_string()).or_default();
            for idx in 0..info.fields.len() as u32 {
                entry.insert(idx);
            }
        }
    }

    fn rep_of(reps: &[u32], i: u32) -> u32 {
        reps.get(i as usize).copied().unwrap_or(i)
    }

    fn is_null_or_undef(rv: &RValue) -> bool {
        matches!(rv, RValue::Use(Operand::Const(Const::Undef | Const::Null)))
    }

    fn note_place_ref(
        body: &Body,
        p: &Place,
        reps: &[u32],
        live_envs: &mut HashSet<u32>,
        live_cell_tys: &mut Vec<Ty>,
    ) {
        match p {
            Place::Field { owner: FieldOwner::Env(i), .. } => {
                live_envs.insert(rep_of(reps, *i));
            }
            Place::Cell(l) => {
                if let Some(d) = body.locals.get(*l as usize)
                    && (d.cell || d.borrows.is_none())
                {
                    live_cell_tys.push(d.ty.clone());
                }
            }
            _ => {}
        }
    }

    fn record_owner_write(
        a: &Analysis,
        owner: &FieldOwner,
        index: u32,
        written_class_fields: &mut HashMap<String, HashSet<u32>>,
        written_class_rest: &mut HashSet<String>,
        raw_shape_rest: &mut Vec<u32>,
    ) {
        match owner {
            FieldOwner::Class(c) => {
                if crate::infer::class_rest_slot(a, c) == Some(index) {
                    written_class_rest.insert(c.clone());
                } else {
                    written_class_fields.entry(c.clone()).or_default().insert(index);
                }
            }
            FieldOwner::Shape(s) if crate::infer::shape_rest_slot(a, *s) == Some(index) => {
                raw_shape_rest.push(*s);
            }
            _ => {}
        }
    }

    fn record_write(
        a: &Analysis,
        p: &Place,
        non_null: bool,
        written_class_fields: &mut HashMap<String, HashSet<u32>>,
        written_class_rest: &mut HashSet<String>,
        raw_shape_rest: &mut Vec<u32>,
    ) {
        if !non_null {
            return;
        }
        let Place::Field { owner, index, .. } = p else { return };
        match owner {
            FieldOwner::Union(u) => {
                if let Some(info) = a.unions.get(*u as usize) {
                    for (_, member) in &info.members {
                        record_owner_write(
                            a,
                            member,
                            *index,
                            written_class_fields,
                            written_class_rest,
                            raw_shape_rest,
                        );
                    }
                }
            }
            other => record_owner_write(
                a,
                other,
                *index,
                written_class_fields,
                written_class_rest,
                raw_shape_rest,
            ),
        }
    }

    for (bi, body) in bodies.iter().enumerate() {
        let ctor_cls = ctor_class_name(a, &body.name).filter(|c| non_escaping_ctors.contains(*c));
        let body_ctor_aliases = ctor_cls.and_then(|_| ctor_aliases.get(&bi));
        if let Some(es) = body.env_shape {
            live_envs.insert(rep_of(reps, es));
        }
        for (bb, block) in body.blocks.iter().enumerate() {
            for (si, st) in block.stmts.iter().enumerate() {
                match &st.kind {
                    StmtKind::Assign(p, rv) => {
                        note_place_ref(body, p, reps, &mut live_envs, &mut live_cell_tys);
                        record_write(
                            a,
                            p,
                            !is_null_or_undef(rv),
                            &mut written_class_fields,
                            &mut written_class_rest,
                            &mut raw_shape_rest,
                        );
                        if let Place::Field { base, owner, .. } = p {
                            match owner {
                                FieldOwner::Shape(s) => {
                                    mutated_shapes.insert(*s);
                                }
                                FieldOwner::Tuple(t) => {
                                    mutated_tuples.insert(*t);
                                }
                                FieldOwner::Union(u) => {
                                    if let Some(info) = a.unions.get(*u as usize) {
                                        for (_, m) in &info.members {
                                            match m {
                                                FieldOwner::Shape(s) => {
                                                    mutated_shapes.insert(*s);
                                                }
                                                FieldOwner::Tuple(t) => {
                                                    mutated_tuples.insert(*t);
                                                }
                                                FieldOwner::Class(c) => {
                                                    mutated_classes_outside_ctor.insert(c.clone());
                                                }
                                                _ => {}
                                            }
                                        }
                                    }
                                }
                                FieldOwner::Class(c) => {
                                    let is_ctor_self_write = ctor_cls.is_some_and(|cc| {
                                        (cc == c || crate::infer::Infer::derives_from(a, cc, c))
                                            && body_ctor_aliases
                                                .is_some_and(|al| al.contains(base))
                                    });
                                    let is_inlined_init = init_writes.stmts.contains(&(bi, bb, si));
                                    if !is_ctor_self_write && !is_inlined_init {
                                        mutated_classes_outside_ctor.insert(c.clone());
                                    }
                                }
                                _ => {}
                            }
                        }
                        if matches!(rv, RValue::NewCell(_))
                            && let Place::Local(l) = p
                            && let Some(d) = body.locals.get(*l as usize)
                        {
                            live_cell_tys.push(d.ty.clone());
                        }
                        match rv {
                            RValue::New { class, .. } | RValue::NativeNew { class } => {
                                live_classes.insert(class.clone());
                            }
                            RValue::Closure { env_shape, .. } | RValue::Member { env_shape, .. } => {
                                live_envs.insert(rep_of(reps, *env_shape));
                            }
                            RValue::Load(lp) => {
                                note_place_ref(body, lp, reps, &mut live_envs, &mut live_cell_tys);
                            }
                            _ => {}
                        }
                        rvalue_reads(rv, &mut |op| {
                            if let Operand::Copy(rp) | Operand::Move(rp) = op {
                                note_place_ref(body, rp, reps, &mut live_envs, &mut live_cell_tys);
                            }
                        });
                    }
                    StmtKind::Eval(rv) => {
                        match rv {
                            RValue::New { class, .. } | RValue::NativeNew { class } => {
                                live_classes.insert(class.clone());
                            }
                            RValue::Closure { env_shape, .. } | RValue::Member { env_shape, .. } => {
                                live_envs.insert(rep_of(reps, *env_shape));
                            }
                            RValue::Load(lp) => {
                                note_place_ref(body, lp, reps, &mut live_envs, &mut live_cell_tys);
                            }
                            _ => {}
                        }
                        rvalue_reads(rv, &mut |op| {
                            if let Operand::Copy(rp) | Operand::Move(rp) = op {
                                note_place_ref(body, rp, reps, &mut live_envs, &mut live_cell_tys);
                            }
                        });
                    }
                    StmtKind::Dup(op) | StmtKind::Drop(op) => {
                        if let Operand::Copy(rp) | Operand::Move(rp) = op {
                            note_place_ref(body, rp, reps, &mut live_envs, &mut live_cell_tys);
                        }
                    }
                    StmtKind::StorageLive(_) | StmtKind::StorageDead(_) => {}
                }
            }
            match &block.term {
                Term::Call { dest: Some(p), .. } | Term::Await { dest: Some(p), .. } => {
                    note_place_ref(body, p, reps, &mut live_envs, &mut live_cell_tys);
                    record_write(
                        a,
                        p,
                        true,
                        &mut written_class_fields,
                        &mut written_class_rest,
                        &mut raw_shape_rest,
                    );
                    if let Place::Field { base, owner, .. } = p {
                        match owner {
                            FieldOwner::Shape(s) => {
                                mutated_shapes.insert(*s);
                            }
                            FieldOwner::Tuple(t) => {
                                mutated_tuples.insert(*t);
                            }
                            FieldOwner::Union(u) => {
                                if let Some(info) = a.unions.get(*u as usize) {
                                    for (_, m) in &info.members {
                                        match m {
                                            FieldOwner::Shape(s) => {
                                                mutated_shapes.insert(*s);
                                            }
                                            FieldOwner::Tuple(t) => {
                                                mutated_tuples.insert(*t);
                                            }
                                            FieldOwner::Class(c) => {
                                                mutated_classes_outside_ctor.insert(c.clone());
                                            }
                                            _ => {}
                                        }
                                    }
                                }
                            }
                            FieldOwner::Class(c) => {
                                let is_ctor_self_write = ctor_cls.is_some_and(|cc| {
                                    (cc == c || crate::infer::Infer::derives_from(a, cc, c))
                                        && body_ctor_aliases
                                            .is_some_and(|al| al.contains(base))
                                });
                                let is_inlined_init = init_writes.terms.contains(&(bi, bb));
                                if !is_ctor_self_write && !is_inlined_init {
                                    mutated_classes_outside_ctor.insert(c.clone());
                                }
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Classes that are either directly constructed or an ancestor of one.
    let mut live_class_ancestors: HashSet<String> = HashSet::default();
    for c in &live_classes {
        let mut cur = Some(c.as_str());
        for _ in 0..=a.classes.len() {
            let Some(name) = cur else { break };
            if !live_class_ancestors.insert(name.to_string()) {
                break;
            }
            cur = a.classes.get(name).and_then(|ci| ci.base.as_deref());
        }
    }

    let mut direct_children: HashMap<String, Vec<String>> = HashMap::default();
    for k in &a.class_order {
        if !live_class_ancestors.contains(k) {
            continue;
        }
        if let Some(base) = a.classes.get(k).and_then(|ci| ci.base.as_deref()) {
            direct_children.entry(base.to_string()).or_default().push(k.clone());
        }
    }

    // A deferred downcast target can hold a base or sibling at runtime, so a
    // write through it can land on any live member of its hierarchy.
    let family_root = |start: &str| -> String {
        let mut root = start.to_string();
        for _ in 0..=a.classes.len() {
            let Some(b) = a.classes.get(&root).and_then(|ci| ci.base.clone()) else { break };
            root = b;
        }
        root
    };
    let deferred: Vec<String> = a.deferred_targets.iter().cloned().collect();
    for c in &deferred {
        let fields = written_class_fields.get(c).cloned();
        let rest = written_class_rest.contains(c);
        if fields.is_none() && !rest {
            continue;
        }
        let root = family_root(c);
        let mut seen: HashSet<String> = HashSet::default();
        let mut stack = vec![root];
        while let Some(cur) = stack.pop() {
            if !seen.insert(cur.clone()) {
                continue;
            }
            if let Some(ref fs) = fields
                && let Some(info) = a.classes.get(&cur)
            {
                let n = info.fields.len() as u32;
                let entry = written_class_fields.entry(cur.clone()).or_default();
                for &idx in fs {
                    if idx < n {
                        entry.insert(idx);
                    }
                }
            }
            if rest && crate::infer::class_rest_slot(a, &cur).is_some() {
                written_class_rest.insert(cur.clone());
            }
            if let Some(kids) = direct_children.get(&cur) {
                for k in kids {
                    stack.push(k.clone());
                }
            }
        }
    }

    // Propagate base-class field and rest-slot writes down to every live
    // subclass, since a `Base`-typed receiver can hold any derived instance.
    let mut propagated: HashSet<String> = HashSet::default();
    for c in &a.class_order {
        if !live_class_ancestors.contains(c) {
            continue;
        }
        let is_root = a
            .classes
            .get(c)
            .and_then(|ci| ci.base.as_deref())
            .is_none_or(|b| !live_class_ancestors.contains(b));
        if !is_root || !propagated.insert(c.clone()) {
            continue;
        }
        let mut stack = vec![c.clone()];
        while let Some(cur) = stack.pop() {
            let parent_fields = written_class_fields.get(&cur).cloned();
            let parent_rest = written_class_rest.contains(&cur);
            if let Some(kids) = direct_children.get(&cur) {
                for child in kids {
                    if !propagated.insert(child.clone()) {
                        continue;
                    }
                    if let Some(ref pf) = parent_fields {
                        written_class_fields
                            .entry(child.clone())
                            .or_default()
                            .extend(pf.iter().copied());
                    }
                    if parent_rest && crate::infer::class_rest_slot(a, child).is_some() {
                        written_class_rest.insert(child.clone());
                    }
                    stack.push(child.clone());
                }
            }
        }
    }

    // Propagate shape rest-slot writes across layout twins (identical memory
    // layout) and widened shapes.
    let mut written_shape_rest: HashSet<u32> = HashSet::default();
    while let Some(s) = raw_shape_rest.pop() {
        if crate::infer::shape_rest_slot(a, s).is_none() || !written_shape_rest.insert(s) {
            continue;
        }
        if let Some(twins) = a.layout_twins.get(s as usize) {
            raw_shape_rest.extend(twins.iter().copied());
        }
        if let Some(widers) = a.widened.get(&s) {
            raw_shape_rest.extend(widers.iter().copied());
        }
    }

    // Propagate shape mutability across rest-slot writes, layout twins, and
    // reverse widened links (writing through a wider shape mutates any
    // narrower shape that widens to it).
    mutated_shapes.extend(written_shape_rest.iter().copied());
    let mut rev_widened: HashMap<u32, Vec<u32>> = HashMap::default();
    for (&narrow, widers) in &a.widened {
        for &wider in widers.iter() {
            rev_widened.entry(wider).or_default().push(narrow);
        }
    }
    let mut shape_queue: Vec<u32> = mutated_shapes.iter().copied().collect();
    while let Some(s) = shape_queue.pop() {
        if let Some(twins) = a.layout_twins.get(s as usize) {
            for &t in twins.iter() {
                if mutated_shapes.insert(t) {
                    shape_queue.push(t);
                }
            }
        }
        if let Some(narrowers) = rev_widened.get(&s) {
            for &n in narrowers {
                if mutated_shapes.insert(n) {
                    shape_queue.push(n);
                }
            }
        }
    }

    // Any class with a rest map, runtime-written Error layout, native backing,
    // escaping constructor, or deferred-downcast family cannot be marked
    // immutable; propagate mutability down every inheritance chain.
    mutated_classes_outside_ctor.extend(written_class_rest.iter().cloned());
    mutated_classes_outside_ctor.extend(error_family.iter().cloned());
    for c in a.classes.keys() {
        if crate::infer::Infer::native_of(a, c).is_some() || !non_escaping_ctors.contains(c) {
            mutated_classes_outside_ctor.insert(c.clone());
        }
    }
    for c in &deferred {
        let root = family_root(c);
        let mut stack = vec![root];
        while let Some(cur) = stack.pop() {
            if mutated_classes_outside_ctor.insert(cur.clone())
                && let Some(kids) = direct_children.get(&cur)
            {
                stack.extend(kids.iter().cloned());
            }
        }
    }
    let mut cls_queue: Vec<String> = mutated_classes_outside_ctor.iter().cloned().collect();
    while let Some(cur) = cls_queue.pop() {
        if let Some(kids) = direct_children.get(&cur) {
            for child in kids {
                if mutated_classes_outside_ctor.insert(child.clone()) {
                    cls_queue.push(child.clone());
                }
            }
        }
    }

    MirFacts {
        live_classes,
        live_class_ancestors,
        direct_children,
        written_class_fields,
        written_class_rest,
        written_shape_rest,
        live_envs,
        live_cell_tys,
        mutated_shapes,
        mutated_tuples,
        mutated_classes_outside_ctor,
        error_family,
    }
}

struct AnalyseCtx<'a> {
    a: &'a Analysis,
    bodies: &'a [Body],
    envs: &'a [Vec<EnvSlot>],
    reps: &'a [u32],
    described: &'a [Ty],
    witnesses: &'a std::collections::BTreeMap<String, WitnessTable>,
    receivers: &'a HashMap<u32, Vec<Ty>>,
    function_properties: bool,
}

struct CandidatePass {
    nodes: Vec<Node>,
    env_of: HashMap<u32, u32>,
    shape_group: Vec<u32>,
    field_sets: Vec<Vec<FieldReach>>,
    comp: Components,
    cyclic: Vec<bool>,
    candidate: HashSet<FieldOwner>,
    traced_lambdas: HashSet<String>,
    lazy_lambdas: HashSet<String>,
}

fn compute_candidates(
    ctx: &AnalyseCtx<'_>,
    facts: &MirFacts,
    ignore_dyn_writers: bool,
) -> CandidatePass {
    let a = ctx.a;
    let bodies = ctx.bodies;
    let envs = ctx.envs;
    let reps = ctx.reps;
    let described = ctx.described;
    let witnesses = ctx.witnesses;
    let receivers = ctx.receivers;

    let mut funcs = Funcs::new(ctx, &facts.live_class_ancestors, ignore_dyn_writers);
    funcs.read();
    funcs.settle();
    let mut loose_fns = funcs.loose_fns();
    // A function's own properties are the runtime's: `f.prototype` is an
    // object whose `constructor` is `f`, which nothing in the program
    // writes. A function a property helper may be handed, or one held as an
    // `unknown` that a dynamic store may give properties to, is one an
    // `unknown` may hold, and holds `unknown`s of its own.
    let mut propertied: HashSet<u32> = HashSet::default();
    if ctx.function_properties {
        if ignore_dyn_writers {
            for e in funcs.propertied.clone() {
                if e == NONE {
                    continue;
                }
                if e == LOOSE {
                    propertied.extend(
                        loose_fns
                            .iter()
                            .copied()
                            .filter(|f| funcs.has_proto_closures.contains(f)),
                    );
                } else {
                    let r = funcs.find(e);
                    propertied.extend(funcs.fns[r as usize].iter().copied());
                    if funcs.reads_loose[r as usize] {
                        propertied.extend(
                            loose_fns
                                .iter()
                                .copied()
                                .filter(|f| funcs.has_proto_closures.contains(f)),
                        );
                    }
                }
            }
        } else {
            for e in funcs.propertied.clone() {
                propertied.extend(funcs.fns_of(e, &loose_fns));
            }
            propertied.extend(loose_fns.iter().copied());
        }
        propertied.retain(|f| funcs.name_body[*f as usize].is_some());
        loose_fns.extend(propertied.iter().copied());
        loose_fns.sort_unstable();
        loose_fns.dedup();
    }

    // A closure is a node where its lambda is a heap-allocated closure of a
    // body this program has; `ClosureKind::Static`-only lambdas are immortal
    // roots (`rc = 0, kind = 0`) and function addresses alone are not walked.
    let lambdas: HashSet<u32> = (0..funcs.names.len() as u32)
        .filter(|f| {
            funcs.heap_closures.contains(f)
                && funcs.name_body[*f as usize]
                    .is_some_and(|b| propertied.contains(f) || bodies[b as usize].env_shape.is_some())
        })
        .collect();
    let env_of = funcs.env_of.clone();
    let mut live_envs = facts.live_envs.clone();
    for &r in env_of.values() {
        live_envs.insert(r);
    }
    let names = funcs.names.clone();
    let mut live = LiveLayouts::new(a, described, receivers, &facts.written_shape_rest);
    for body in bodies {
        live.visit_body(body);
    }
    for (i, slots) in envs.iter().enumerate() {
        if reps.get(i).is_some_and(|r| live_envs.contains(r)) {
            for slot in slots {
                live.visit_ty(&slot.ty);
            }
        }
    }
    for ty in described {
        live.visit_ty(ty);
    }
    for table in witnesses.values() {
        live.visit_ty(&table.receiver);
    }
    for c in &a.class_order {
        if !facts.live_classes.contains(c) {
            continue;
        }
        if let Some(ci) = a.classes.get(c) {
            let written = facts.written_class_fields.get(c);
            for (idx, f) in ci.fields.iter().enumerate() {
                if written.is_some_and(|w| w.contains(&(idx as u32))) {
                    live.visit_ty(&f.ty);
                }
            }
            if facts.written_class_rest.contains(c) {
                live.visit_ty(&crate::infer::rest_ty());
            }
        }
    }
    if !propertied.is_empty() {
        live.visit_ty(&Ty::Unknown);
    }
    live.drain();
    let mut live_shapes: Vec<u32> = live.shapes.into_iter().collect();
    live_shapes.sort_unstable();
    let mut live_tuples: Vec<u32> = live.tuples.into_iter().collect();
    live_tuples.sort_unstable();

    let mut nodes: Vec<Node> = Vec::new();
    for c in &a.class_order {
        if facts.live_classes.contains(c) {
            nodes.push(Node::Layout(FieldOwner::Class(c.clone())));
        }
    }
    for i in live_shapes {
        nodes.push(Node::Layout(FieldOwner::Shape(i)));
    }
    for i in live_tuples {
        nodes.push(Node::Layout(FieldOwner::Tuple(i)));
    }
    for (i, r) in reps.iter().enumerate() {
        if *r == i as u32 && live_envs.contains(r) {
            nodes.push(Node::Layout(FieldOwner::Env(i as u32)));
        }
    }
    let mut cells: Vec<Ty> = envs
        .iter()
        .enumerate()
        .filter(|(i, _)| reps.get(*i).is_some_and(|r| live_envs.contains(r)))
        .flat_map(|(_, slots)| slots.iter())
        .filter(|s| s.cell)
        .map(|s| s.ty.clone())
        .chain(facts.live_cell_tys.iter().cloned())
        .collect();
    cells.sort();
    cells.dedup();
    nodes.extend(cells.iter().map(|t| Node::Layout(FieldOwner::Cell(t.clone()))));
    let mut ordered: Vec<u32> = lambdas.iter().copied().collect();
    ordered.sort_unstable();
    nodes.extend(ordered.iter().map(|f| Node::Lambda(*f)));
    let index: HashMap<Node, usize> = nodes.iter().cloned().enumerate().map(|(i, n)| (n, i)).collect();

    let lambda_ids: HashMap<u32, usize> = ordered
        .iter()
        .filter_map(|&f| index.get(&Node::Lambda(f)).map(|&id| (f, id)))
        .collect();
    let direct_children = &facts.direct_children;

    // Each original node's edges (to original nodes or hubs), and for a layout
    // what direct targets each counted field emits.
    let n_orig = nodes.len();
    let mut g = Graph {
        a,
        f: &mut funcs,
        described,
        receivers,
        loose_fns: &loose_fns,
        lambda_ids: &lambda_ids,
        index: &index,
        live_class_ancestors: &facts.live_class_ancestors,
        direct_children,
        hub_ids: HashMap::default(),
        out: vec![Vec::new(); n_orig],
    };
    let mut field_sets: Vec<Vec<FieldReach>> = vec![Vec::new(); n_orig];
    for x in 0..n_orig {
        let mut ids: Vec<usize> = Vec::new();
        match nodes[x].clone() {
            Node::Layout(owner @ FieldOwner::Env(r)) => {
                let at = g.f.key(Key::Env(r), None);
                for (i, ty, cell) in counted_fields(
                    a,
                    envs,
                    &owner,
                    &facts.written_class_fields,
                    &facts.written_class_rest,
                    &facts.written_shape_rest,
                ) {
                    let mut targets = Vec::new();
                    if cell {
                        if let Some(&id) = index.get(&Node::Layout(FieldOwner::Cell(ty.clone()))) {
                            targets.push(id);
                        }
                    } else {
                        g.emit_type(&ty, at, &mut targets, 0);
                    }
                    if targets.len() > 1 {
                        targets.sort_unstable();
                        targets.dedup();
                    }
                    ids.extend_from_slice(&targets);
                    field_sets[x].push((i, ty, cell, targets));
                }
            }
            Node::Layout(FieldOwner::Cell(t)) => {
                let at = g.f.cell(&t);
                let mut targets = Vec::new();
                g.emit_type(&t, at, &mut targets, 0);
                if targets.len() > 1 {
                    targets.sort_unstable();
                    targets.dedup();
                }
                ids.extend_from_slice(&targets);
                field_sets[x].push((0, t, false, targets));
            }
            Node::Layout(owner) => {
                for (i, ty, cell) in counted_fields(
                    a,
                    envs,
                    &owner,
                    &facts.written_class_fields,
                    &facts.written_class_rest,
                    &facts.written_shape_rest,
                ) {
                    let at = g.f.field(&owner, i);
                    let mut targets = Vec::new();
                    g.emit_type(&ty, at, &mut targets, 0);
                    if targets.len() > 1 {
                        targets.sort_unstable();
                        targets.dedup();
                    }
                    ids.extend_from_slice(&targets);
                    field_sets[x].push((i, ty, cell, targets));
                }
            }
            Node::Lambda(f) => {
                if let Some(r) = env_of.get(&f)
                    && let Some(&id) = index.get(&Node::Layout(FieldOwner::Env(*r)))
                {
                    ids.push(id);
                }
                if propertied.contains(&f) && !described.is_empty() {
                    let h = g.hub(Hub::Unknown);
                    ids.push(h);
                }
            }
        }
        if ids.len() > 1 {
            ids.sort_unstable();
            ids.dedup();
        }
        g.out[x] = ids;
    }
    let out = g.out;
    let comp = components(&out);
    let cyclic: Vec<bool> = (0..n_orig).map(|x| comp.size[comp.of[x]] > 1 || out[x].contains(&x)).collect();
    let mut candidate: HashSet<FieldOwner> = HashSet::default();
    let mut traced_lambdas: HashSet<String> = HashSet::default();
    let mut lazy_lambdas: HashSet<String> = HashSet::default();
    for (x, node) in nodes.iter().enumerate() {
        if !cyclic[x] {
            continue;
        }
        match node {
            Node::Layout(o) => {
                candidate.insert(o.clone());
            }
            Node::Lambda(f) => {
                // A lambda whose environment has no cyclic captures has
                // out-degree 0 in the cycle graph unless a dynamic property or
                // prototype is attached at runtime, which promotes it to
                // `TS_TRACED` via `closure_note_mutated`.
                let env_cyclic = env_of
                    .get(f)
                    .and_then(|r| index.get(&Node::Layout(FieldOwner::Env(*r))))
                    .is_some_and(|&env_id| cyclic[env_id]);
                if env_cyclic {
                    traced_lambdas.insert(names[*f as usize].clone());
                } else {
                    lazy_lambdas.insert(names[*f as usize].clone());
                }
            }
        }
    }
    if !traced_lambdas.is_empty() || !lazy_lambdas.is_empty() {
        candidate.insert(FieldOwner::Closure);
    }
    // A candidate class makes its whole family one: an object is buffered by
    // whichever release saw a count that did not reach zero, through its
    // static type, and freed by whichever saw the last, through another.
    let families: Vec<String> = candidate
        .iter()
        .filter_map(|o| match o {
            FieldOwner::Class(c) => Some(c.clone()),
            _ => None,
        })
        .collect();
    let mut visited_family: HashSet<String> = HashSet::default();
    for c in families {
        let mut root = c;
        for _ in 0..=a.classes.len() {
            let Some(b) = a.classes.get(&root).and_then(|ci| ci.base.clone()) else { break };
            root = b;
        }
        if visited_family.insert(root.clone()) {
            let mut stack = vec![root];
            while let Some(cur) = stack.pop() {
                candidate.insert(FieldOwner::Class(cur.clone()));
                if let Some(kids) = direct_children.get(&cur) {
                    for k in kids {
                        if visited_family.insert(k.clone()) {
                            stack.push(k.clone());
                        }
                    }
                }
            }
        }
    }
    CandidatePass {
        nodes,
        env_of,
        shape_group: funcs.shape_group,
        field_sets,
        comp,
        cyclic,
        candidate,
        traced_lambdas,
        lazy_lambdas,
    }
}

/// The functions followed, then the graph over what they found, then the
/// components.
pub fn analyse(
    a: &Analysis,
    bodies: &[Body],
    envs: &[Vec<EnvSlot>],
    described: &[Ty],
    witnesses: &std::collections::BTreeMap<String, WitnessTable>,
    function_properties: bool,
) -> Cyclic {
    let mut receivers: HashMap<u32, Vec<Ty>> = HashMap::default();
    for table in witnesses.values() {
        if let Some(view) = table.view {
            receivers.entry(view).or_default().push(table.receiver.clone());
        }
    }
    for types in receivers.values_mut() {
        types.sort();
        types.dedup();
    }

    let reps = crate::mir::env_representatives(envs);
    let facts = collect_mir_facts(a, bodies, &reps);
    let ctx = AnalyseCtx {
        a,
        bodies,
        envs,
        reps: &reps,
        described,
        witnesses,
        receivers: &receivers,
        function_properties,
    };

    let full = compute_candidates(&ctx, &facts, false);
    let tagged = std::iter::once(Ty::Unknown)
        .chain((0..a.sums.len() as u32).map(Ty::Sum))
        .filter_map(|ty| a.tagged_slots(&ty).map(|slots| (ty, slots)))
        .collect();
    if full.candidate.is_empty() {
        let mut out = Cyclic { tagged, ..Cyclic::default() };
        out.finalize_traced(described, &receivers);
        return out;
    }

    let mut lazy_shapes: HashSet<u32> = HashSet::default();
    let has_candidate_shape = full.candidate.iter().any(|o| matches!(o, FieldOwner::Shape(_)));
    let has_dyn_writers = function_properties
        || bodies.iter().any(|b| b.name.starts_with("ts.shape.set."));
    if has_candidate_shape && has_dyn_writers {
        let static_pass = compute_candidates(&ctx, &facts, true);
        let mut static_groups: HashSet<u32> = HashSet::default();
        for owner in &static_pass.candidate {
            if let FieldOwner::Shape(s) = *owner {
                static_groups.insert(full.shape_group.get(s as usize).copied().unwrap_or(s));
            }
        }
        for owner in &full.candidate {
            if let FieldOwner::Shape(s) = *owner
                && !facts.written_shape_rest.contains(&s)
                && !static_groups.contains(&full.shape_group.get(s as usize).copied().unwrap_or(s))
            {
                lazy_shapes.insert(s);
            }
        }
    }

    // Which fields each traversal follows: those that may hold a node of the
    // layout's own component.
    let mut followed: HashSet<(FieldOwner, u32)> = HashSet::default();
    let mut traced: HashSet<FieldOwner> = full.candidate.clone();
    let n_orig = full.nodes.len();
    for x in 0..n_orig {
        if !full.cyclic[x] {
            continue;
        }
        let owner = match &full.nodes[x] {
            Node::Layout(o) => o.clone(),
            Node::Lambda(f) => {
                // Only promote a lambda's environment into `traced` if the
                // environment itself is a cyclic candidate (lazy closures with
                // acyclic environments do not need traced environments).
                if let Some(r) = full.env_of.get(f)
                    && full.candidate.contains(&FieldOwner::Env(*r))
                {
                    traced.insert(FieldOwner::Env(*r));
                }
                continue;
            }
        };
        for (i, ty, _, ids) in &full.field_sets[x] {
            if !ids.iter().any(|&t| full.comp.of[t] == full.comp.of[x]) {
                continue;
            }
            followed.insert((owner.clone(), *i));
            // A field of a tuple or a union type is followed only where every
            // layout it may be carries a number, so those all do.
            match ty.inner() {
                Ty::Union(u) => {
                    if let Some(info) = a.unions.get(*u as usize) {
                        traced.extend(info.members.iter().map(|(_, m)| m.clone()));
                    }
                }
                Ty::Tuple(items) => {
                    if let Some(i) = a.tuple_shape.get(items.as_slice()) {
                        traced.insert(FieldOwner::Tuple(*i));
                    }
                }
                _ => {}
            }
        }
    }

    // Value-guarded lazy `TS_TRACED` for small/immutable candidate shapes and
    // classes: allocate without `TS_TRACED` and promote lazily on any store of
    // a potentially cyclic value into a followed field.
    let mut followed_by_owner: HashMap<FieldOwner, Vec<u32>> = HashMap::default();
    for (owner, idx) in &followed {
        followed_by_owner.entry(owner.clone()).or_default().push(*idx);
    }
    let mut guarded_shapes: HashSet<u32> = HashSet::default();
    let mut lazy_classes: HashSet<String> = HashSet::default();
    for owner in &full.candidate {
        let fcount = followed_by_owner.get(owner).map_or(0, Vec::len);
        match owner {
            FieldOwner::Shape(s)
                if !facts.written_shape_rest.contains(s) && fcount <= 2 =>
            {
                lazy_shapes.insert(*s);
                guarded_shapes.insert(*s);
            }
            FieldOwner::Class(c)
                if a.classes.contains_key(c)
                    && crate::infer::Infer::native_of(a, c).is_none()
                    && !facts.error_family.contains(c)
                    && !facts.written_class_rest.contains(c)
                    && (fcount <= 2
                        || (!facts.mutated_classes_outside_ctor.contains(c) && fcount <= 4)) =>
            {
                lazy_classes.insert(c.clone());
            }
            _ => {}
        }
    }

    // Every `(owner, index)` whose `Place::Field` store can land on a guarded
    // lazy shape or lazy class (including through layout twins, widened
    // shapes, base-class receivers, and deferred-downcast families).
    let mut guarded_fields: HashSet<(FieldOwner, u32)> = HashSet::default();
    for &s in &guarded_shapes {
        if let Some(idxs) = followed_by_owner.get(&FieldOwner::Shape(s)) {
            for &idx in idxs {
                guarded_fields.insert((FieldOwner::Shape(s), idx));
                if let Some(twins) = a.layout_twins.get(s as usize) {
                    for &t in twins.iter() {
                        guarded_fields.insert((FieldOwner::Shape(t), idx));
                    }
                }
            }
        }
        let mut wseen: HashSet<u32> = HashSet::default();
        let mut wstack: Vec<u32> = a.widened.get(&s).map(|v| v.to_vec()).unwrap_or_default();
        while let Some(w) = wstack.pop() {
            if !wseen.insert(w) {
                continue;
            }
            if let Some(sh) = a.shapes.get(w as usize) {
                for (fi, f) in sh.fields.iter().enumerate() {
                    if crate::own::table::runtime_counts(&f.ty) {
                        guarded_fields.insert((FieldOwner::Shape(w), fi as u32));
                    }
                }
            }
            if let Some(more) = a.widened.get(&w) {
                wstack.extend(more.iter().copied());
            }
        }
    }
    let family_root_of = |start: &str| -> String {
        let mut root = start.to_string();
        for _ in 0..=a.classes.len() {
            let Some(b) = a.classes.get(&root).and_then(|ci| ci.base.clone()) else { break };
            root = b;
        }
        root
    };
    let mut deferred_roots: HashSet<String> = HashSet::default();
    for c in &a.deferred_targets {
        deferred_roots.insert(family_root_of(c));
    }
    for c in &lazy_classes {
        let Some(idxs) = followed_by_owner.get(&FieldOwner::Class(c.clone())) else { continue };
        for &idx in idxs {
            guarded_fields.insert((FieldOwner::Class(c.clone()), idx));
        }
        let mut cur = a.classes.get(c).and_then(|ci| ci.base.as_deref());
        for _ in 0..=a.classes.len() {
            let Some(base) = cur else { break };
            let n = a.classes.get(base).map_or(0, |ci| ci.fields.len() as u32);
            for &idx in idxs {
                if idx < n {
                    guarded_fields.insert((FieldOwner::Class(base.to_string()), idx));
                }
            }
            cur = a.classes.get(base).and_then(|ci| ci.base.as_deref());
        }
        let root = family_root_of(c);
        if deferred_roots.contains(&root) {
            let mut seen: HashSet<String> = HashSet::default();
            let mut stack = vec![root];
            while let Some(member) = stack.pop() {
                if !seen.insert(member.clone()) {
                    continue;
                }
                let n = a.classes.get(&member).map_or(0, |ci| ci.fields.len() as u32);
                for &idx in idxs {
                    if idx < n {
                        guarded_fields.insert((FieldOwner::Class(member.clone()), idx));
                    }
                }
                if let Some(kids) = facts.direct_children.get(&member) {
                    stack.extend(kids.iter().cloned());
                }
            }
        }
    }

    // A shape keeps the number a discriminated union already writes into the
    // `kind` word, so the tag and the trace table read the same field.
    // Anything else takes a number past every shape (and at least 1 so
    // `FieldOwner::Closure` never collides with unnumbered `id == 0` in
    // `mark_traced_plain_fields`).
    let mut id: HashMap<FieldOwner, u32> = HashMap::default();
    let mut next = a.layout_ids().max(1);
    let mut rest: Vec<FieldOwner> = Vec::new();
    for o in &traced {
        match a.layout_id(o) {
            Some(i) => {
                id.insert(o.clone(), i);
            }
            None => rest.push(o.clone()),
        }
    }
    // Sorted, so the numbers do not depend on hash iteration and
    // `just reproducible` keeps holding.
    rest.sort_by_key(owner_key);
    for o in rest {
        id.insert(o, next);
        next += 1;
    }
    let mut table: Vec<Option<FieldOwner>> = vec![None; next as usize];
    // A shape and a tuple over one index have the same fields and the same
    // size, so they are one entry; the shape is the one it is written under.
    let mut owners: Vec<(&FieldOwner, u32)> = id.iter().map(|(o, i)| (o, *i)).collect();
    owners.sort_by_key(|(o, _)| owner_key(o));
    let mut owners_by_id: HashMap<u32, Vec<&FieldOwner>> = HashMap::default();
    for (o, i) in owners {
        table[i as usize].get_or_insert_with(|| o.clone());
        owners_by_id.entry(i).or_default().push(o);
    }
    // A trace-table entry is `TS_TRACE_IMMUTABLE` iff every layout sharing its
    // identifier is provably never mutated after construction (and either
    // eagerly traced or guarded on every construction/field write).
    let mut immutable_ids: HashSet<u32> = HashSet::default();
    for (lid, list) in owners_by_id {
        let all_immutable = !list.is_empty()
            && list.iter().all(|o| match o {
                FieldOwner::Shape(s) => {
                    !facts.mutated_shapes.contains(s)
                        && (!lazy_shapes.contains(s) || guarded_shapes.contains(s))
                }
                FieldOwner::Tuple(t) => !facts.mutated_tuples.contains(t),
                FieldOwner::Class(c) => !facts.mutated_classes_outside_ctor.contains(c),
                _ => false,
            });
        if all_immutable {
            immutable_ids.insert(lid);
        }
    }
    let union_members = a
        .unions
        .iter()
        .enumerate()
        .map(|(i, u)| (i as u32, u.members.iter().map(|(_, m)| m.clone()).collect()))
        .collect();
    let mut out = Cyclic {
        id,
        candidate: full.candidate,
        table,
        followed,
        lambdas: full.traced_lambdas,
        lazy_lambdas: full.lazy_lambdas,
        tagged,
        tuple_of: a.tuple_shape.clone(),
        union_members,
        lazy_shapes,
        lazy_classes,
        guarded_shapes,
        guarded_fields,
        immutable_ids,
        traced_ifaces: HashSet::default(),
        has_traced_described: false,
    };
    out.finalize_traced(described, &receivers);
    out
}


/// The counted fields of a layout, by its own index, and whether each is a
/// cell: what its traversal and its release read.
fn counted_fields(
    a: &Analysis,
    envs: &[Vec<EnvSlot>],
    owner: &FieldOwner,
    written_class_fields: &HashMap<String, HashSet<u32>>,
    written_class_rest: &HashSet<String>,
    written_shape_rest: &HashSet<u32>,
) -> Vec<(u32, Ty, bool)> {
    let pick = |fs: &[crate::infer::Field]| -> Vec<(u32, Ty, bool)> {
        fs.iter()
            .enumerate()
            .filter(|(_, f)| crate::own::table::runtime_counts(&f.ty))
            .map(|(i, f)| (i as u32, f.ty.clone(), false))
            .collect()
    };
    match owner {
        FieldOwner::Class(c) => a
            .classes
            .get(c)
            .map(|i| {
                let written = written_class_fields.get(c);
                let mut fields: Vec<(u32, Ty, bool)> = i
                    .fields
                    .iter()
                    .enumerate()
                    .filter(|(idx, f)| {
                        crate::own::table::runtime_counts(&f.ty)
                            && written.is_some_and(|w| w.contains(&(*idx as u32)))
                    })
                    .map(|(idx, f)| (idx as u32, f.ty.clone(), false))
                    .collect();
                if written_class_rest.contains(c)
                    && let Some(rest) = crate::infer::class_rest_slot(a, c)
                {
                    fields.push((rest, crate::infer::rest_ty(), false));
                }
                fields
            })
            .unwrap_or_default(),
        FieldOwner::Tuple(i) => a.shapes.get(*i as usize).map(|s| pick(&s.fields)).unwrap_or_default(),
        FieldOwner::Shape(i) => {
            let mut fields = a.shapes.get(*i as usize).map(|s| pick(&s.fields)).unwrap_or_default();
            if written_shape_rest.contains(i)
                && let Some(rest) = crate::infer::shape_rest_slot(a, *i)
            {
                fields.push((rest, crate::infer::rest_ty(), false));
            }
            fields
        }
        FieldOwner::Env(i) => envs
            .get(*i as usize)
            .map(|fs| {
                fs.iter()
                    .enumerate()
                    .filter(|(_, s)| s.cell || crate::own::table::runtime_counts(&s.ty))
                    .map(|(i, s)| (i as u32, s.ty.clone(), s.cell))
                    .collect()
            })
            .unwrap_or_default(),
        _ => Vec::new(),
    }
}

/// A total order over layouts, so the identifiers are the same on every run.
fn owner_key(o: &FieldOwner) -> (u8, u32, String) {
    match o {
        FieldOwner::Class(c) => (0, 0, c.clone()),
        FieldOwner::Shape(i) => (1, *i, String::new()),
        FieldOwner::Tuple(i) => (2, *i, String::new()),
        FieldOwner::Env(i) => (3, *i, String::new()),
        FieldOwner::Closure => (8, 0, String::new()),
        FieldOwner::Frame(i) => (4, *i, String::new()),
        FieldOwner::Union(i) => (5, *i, String::new()),
        FieldOwner::Sum(i) => (6, *i, String::new()),
        FieldOwner::Unknown => (7, 0, String::new()),
        FieldOwner::Cell(t) => (9, 0, format!("{t:?}")),
    }
}

struct Components {
    of: Vec<usize>,
    size: Vec<usize>,
}

/// Iterative Tarjan SCC traversal: each node's component and each component's
/// size in a single DFS pass without allocating a reverse graph. Explicit
/// heap stacks keep long type chains off the compiler's call stack.
fn components(edges: &[Vec<usize>]) -> Components {
    let n = edges.len();
    const UNVISITED: u32 = u32::MAX;
    let mut index = vec![UNVISITED; n];
    let mut lowlink = vec![0u32; n];
    let mut on_stack = vec![false; n];
    let mut stack: Vec<usize> = Vec::new();
    let mut frames: Vec<(usize, usize)> = Vec::new();
    let mut of = vec![0usize; n];
    let mut size: Vec<usize> = Vec::new();
    let mut next_index: u32 = 0;

    for root in 0..n {
        if index[root] != UNVISITED {
            continue;
        }
        index[root] = next_index;
        lowlink[root] = next_index;
        next_index += 1;
        stack.push(root);
        on_stack[root] = true;
        frames.push((root, 0));

        while let Some(&(v, ei)) = frames.last() {
            if ei < edges[v].len() {
                frames.last_mut().expect("a pending traversal frame").1 = ei + 1;
                let w = edges[v][ei];
                if index[w] == UNVISITED {
                    index[w] = next_index;
                    lowlink[w] = next_index;
                    next_index += 1;
                    stack.push(w);
                    on_stack[w] = true;
                    frames.push((w, 0));
                } else if on_stack[w] {
                    lowlink[v] = lowlink[v].min(index[w]);
                }
            } else {
                frames.pop();
                if lowlink[v] == index[v] {
                    let c = size.len();
                    let mut count = 0usize;
                    while let Some(w) = stack.pop() {
                        on_stack[w] = false;
                        of[w] = c;
                        count += 1;
                        if w == v {
                            break;
                        }
                    }
                    size.push(count);
                }
                if let Some(&(parent, _)) = frames.last() {
                    lowlink[parent] = lowlink[parent].min(lowlink[v]);
                }
            }
        }
    }

    Components { of, size }
}

/// Which nodes reach themselves: membership of a component of more than one
/// node, or a self-edge.
pub(crate) fn cyclic_nodes(edges: &[Vec<usize>]) -> Vec<bool> {
    let c = components(edges);
    (0..edges.len()).map(|x| c.size[c.of[x]] > 1 || edges[x].contains(&x)).collect()
}

#[cfg(test)]
mod tests {
    use super::cyclic_nodes;

    // Independent reachability checks cover every directed graph on four
    // vertices, including self-edges, disconnected components and shared tails.
    #[test]
    fn components_match_reachability() {
        for bits in 0u32..1 << 16 {
            let edges: Vec<Vec<usize>> = (0..4)
                .map(|from| {
                    (0..4)
                        .filter(|to| bits & (1 << (4 * from + to)) != 0)
                        .collect()
                })
                .collect();
            let expected: Vec<bool> = (0..4)
                .map(|start| {
                    let mut seen = [false; 4];
                    let mut pending = edges[start].clone();
                    while let Some(node) = pending.pop() {
                        if node == start {
                            return true;
                        }
                        if !seen[node] {
                            seen[node] = true;
                            pending.extend(&edges[node]);
                        }
                    }
                    false
                })
                .collect();
            assert_eq!(cyclic_nodes(&edges), expected, "graph {bits:016b}");
        }
        assert!(cyclic_nodes(&[]).is_empty());
    }

    #[test]
    fn long_chains_and_cycles_use_heap_stacks() {
        let n = 100_000;
        let mut edges: Vec<Vec<usize>> = (0..n)
            .map(|i| if i + 1 < n { vec![i + 1] } else { Vec::new() })
            .collect();
        assert!(cyclic_nodes(&edges).iter().all(|cyclic| !cyclic));
        edges[n - 1].push(0);
        assert!(cyclic_nodes(&edges).iter().all(|cyclic| *cyclic));
    }
}
