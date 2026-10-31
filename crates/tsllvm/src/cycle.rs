//! Which layouts can hold a reference that comes back to them.
//!
//! Reference counting frees everything except a cycle, and Perceus is sound in
//! Koka because Koka's data cannot be cyclic. TypeScript's can: a parent
//! pointer, a doubly-linked list and an observer registry are all ordinary, and
//! all of them leak under counting alone.
//!
//! What makes collecting them affordable here is that the question is a
//! whole-program one. A `Particle { x: number; y: number }` can never be part
//! of a cycle, whatever the program does with it, so nothing about it has to
//! change: no identifier in its header, no traversal, and no cost at the
//! release. Only a layout that can reach itself pays anything, and this is what
//! decides which those are.
//!
//! The graph is over layouts, and an edge is "a counted field of this layout
//! may hold one of that layout". A field of a class type reaches every subclass
//! of it, the field holding whichever one was constructed, and an array reaches
//! whatever its elements are. A layout is cyclic when it can reach itself,
//! which is exactly membership of a non-trivial strongly connected component or
//! a self-loop.
//!
//! **Only what the collector can walk is in the graph.** A field of a type the
//! traversal cannot follow is not an edge. A promise is not yet traced;
//! leaving it out of the graph stops the
//! objects on either side of it being buffered for a collection that could
//! never free them. Nothing is unsafe about the omission. The reference the
//! untraceable value holds is never trial-decremented, so everything behind it
//! looks externally referenced and survives, which is the direction a
//! conservative collector has to err in.
//!
//! **A closure is an edge, and it is the one whose far end is a whole-program
//! question.** A slot of function type says nothing about which lambda is in
//! it, so there is one node for every closure and its edges are every captured
//! environment there is. That is what a listener capturing the object it was
//! registered on needs, which is the shape every emitter makes. A captured
//! variable something *assigns* to is a heap cell, an allocation of its own,
//! and it is a node of its own: the environment reaches the cell and the cell
//! reaches what it holds. A stream's `eos` keeps its callback in one, and a
//! cycle through it was a stream left behind every time it was read.
//!
//! Two sets come out of it. A layout that reaches itself is a **candidate**:
//! its release buffers it, because a release that does not reach zero is the
//! only way a cycle can become garbage. A layout merely reachable from one of
//! those is **traced** but never buffered: the walk has to pass through it, and
//! it can never be the root of anything. Everything else is untouched, which is
//! nearly every layout in nearly every program.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::infer::Analysis;
use crate::mir::{EnvSlot, FieldOwner};
use crate::ty::Ty;

/// The layouts a cycle can pass through, and the identifier each one carries.
#[derive(Default)]
pub struct Cyclic {
    /// The layout identifier written into a value's `kind` word, by layout.
    /// A layout that is not here carries none and is never walked.
    pub id: HashMap<FieldOwner, u32>,
    /// The layouts a release has to offer to the collector, because they can
    /// reach themselves. A subset of `id`'s keys.
    pub candidate: HashSet<FieldOwner>,
    /// Environments from which no closure can be reached. A closure over one
    /// is in no cycle whatever else its environment reaches, since every
    /// cycle through a closure comes back to one.
    pub closure_free: HashSet<FieldOwner>,
    /// One entry per identifier, in identifier order, holding the layout that
    /// identifier names. `None` where the number is a shape index nothing
    /// traced uses, the table being indexed by the same number a discriminated
    /// union already writes into its `kind` word.
    pub table: Vec<Option<FieldOwner>>,
    /// What `Analysis` holds about tuples and unions, carried here so that
    /// asking where a field keeps its count needs nothing else.
    tagged: HashMap<Ty, Vec<(Ty, crate::ty::SumSlot, u8)>>,
    tuple_of: HashMap<Vec<Ty>, u32>,
    union_members: HashMap<u32, Vec<FieldOwner>>,
}

impl Cyclic {
    /// Whether a closure over this environment can be part of a cycle through
    /// what it captures.
    pub fn env_reaches_closure(&self, env: &FieldOwner) -> bool {
        !self.closure_free.contains(env)
    }

    pub fn of(&self, owner: &FieldOwner) -> Option<u32> {
        self.id.get(owner).copied()
    }

    pub fn is_candidate(&self, owner: &FieldOwner) -> bool {
        self.candidate.contains(owner)
    }

    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }

    /// Whether the walk goes through a cell holding this type, which is
    /// whether the cell has a number of its own.
    pub fn traced_cell(&self, held: &Ty) -> bool {
        self.id.contains_key(&FieldOwner::Cell(held.clone()))
    }

    /// Where a field of this type keeps its count, for the collector, or
    /// `None` where the walk cannot follow one.
    ///
    /// The same question `Graph::reach` answers as an edge, asked the way the
    /// emitted traversal needs it. The two have to agree: a field the graph
    /// counted as an edge and the trace does not follow is a reference the
    /// trial decrement expected to take back and did not.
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
                        crate::ty::SumSlot::Desc => Some(CHILD_OBJECT),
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
            Ty::Iface(_) => Some(CHILD_OBJECT),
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
            // through it, and a table of `string | string[]` buffered on every
            // release was a collection a request for nothing.
            Ty::Dict(e) | Ty::Set(e) => traced_child(e).map(|_| CHILD_HEAD),
            Ty::Map(k, v) => (traced_child(k).is_some() || traced_child(v).is_some()).then_some(CHILD_HEAD),
            // A closure is a block the compiler laid out too, and the walk
            // goes through it to the environment behind it. Which closure a
            // slot of function type holds is not a type question, so this is
            // the one child whose header the trace has to ask about rather
            // than assume: a closure the runtime made owns no environment and
            // carries no number, and the release is what still has to let go
            // of one of those.
            Ty::Fn(_) => self
                .id
                .contains_key(&FieldOwner::Closure)
                .then_some(CHILD_OBJECT),
            // An `EventTarget` holds its registrations and each of those holds
            // a closure, so the walk goes through one exactly as it goes
            // through an array: the value is the runtime's own layout and its
            // count is its first field. There is no node for it, the walk
            // passing through rather than stopping.
            Ty::EventTarget => self
                .id
                .contains_key(&FieldOwner::Closure)
                .then_some(CHILD_HEAD),
            // A web stream over a source or a sink the program wrote holds
            // that object's functions, the same way and for the same reason,
            // and so does a socket's handle, whose callbacks are the
            // socket's.
            Ty::ReadableStream(_) | Ty::StreamController(_) | Ty::WritableStream(_) | Ty::WritableController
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
}

/// Mirrors `TS_CHILD_OBJECT` and `TS_CHILD_HEAD` in `runtime/rt.h`: whether a
/// value's count is the eight bytes in front of it or its first field.
pub const CHILD_OBJECT: u32 = 1;
pub const CHILD_HEAD: u32 = 2;
pub const CHILD_TAGGED: u32 = 3;

/// The layout graph, then the layouts that reach themselves in it, then
/// everything the walk has to pass through to get from one to the next.
pub fn analyse(
    a: &Analysis,
    envs: &[Vec<EnvSlot>],
    described: &[Ty],
    witnesses: &std::collections::BTreeMap<String, crate::mir::WitnessTable>,
    function_properties: bool,
) -> Cyclic {
    let mut receivers: HashMap<u32, Vec<Ty>> = HashMap::default();
    for table in witnesses.values() {
        if let Some(view) = table.view {
            receivers.entry(view).or_default().push(table.receiver.clone());
        }
    }
    for types in receivers.values_mut() { types.sort(); types.dedup(); }
    let mut g = Graph {
        a,
        described,
        receivers,
        edges: HashMap::default(),
        nodes: Vec::new(),
        has_closures: false,
    };
    g.build(envs, function_properties);
    let mut candidate = g.self_reaching();
    // A candidate class makes its whole family one: an object is buffered by
    // whichever release saw a count that did not reach zero, through its
    // static type, and freed by whichever saw the last, through another. A
    // `Union` buffered as a `Kind` and then let go as an element of a list of
    // `Union`s was freed by a release that did not know to leave the block to
    // the collector, which read it at exit.
    let families: Vec<String> = candidate
        .iter()
        .filter_map(|o| match o {
            FieldOwner::Class(c) => Some(c.clone()),
            _ => None,
        })
        .collect();
    for c in families {
        let mut root = c;
        while let Some(b) = a.classes.get(&root).and_then(|ci| ci.base.clone()) {
            root = b;
        }
        for k in &a.class_order {
            if crate::infer::Infer::derives_from(a, k, &root) {
                candidate.insert(FieldOwner::Class(k.clone()));
            }
        }
    }
    let tagged = std::iter::once(Ty::Unknown)
        .chain((0..a.sums.len() as u32).map(Ty::Sum))
        .filter_map(|ty| a.tagged_slots(&ty).map(|slots| (ty, slots)))
        .collect();
    if candidate.is_empty() {
        return Cyclic {
            tagged,
            ..Cyclic::default()
        };
    }

    // Everything reachable from a candidate needs an identifier too. The walk
    // goes through it, and a child the trace cannot name is a child whose count
    // the trial decrement would not have taken back.
    let mut traced: HashSet<FieldOwner> = candidate.clone();
    let mut queue: Vec<FieldOwner> = candidate.iter().cloned().collect();
    while let Some(n) = queue.pop() {
        for e in g.edges.get(&n).into_iter().flatten() {
            if traced.insert(e.clone()) {
                queue.push(e.clone());
            }
        }
    }

    // A shape keeps the number a discriminated union already writes into the
    // `kind` word, so the tag and the trace table read the same field. Anything
    // else takes a number past every shape.
    let mut id: HashMap<FieldOwner, u32> = HashMap::default();
    // Past every number `Analysis::layout_id` hands out, which is one per
    // shape and one per class a discriminated union holds. Taking a number
    // inside that range would give the collector's table an entry a union tag
    // already means something else by.
    let mut next = a.layout_ids();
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
    for (o, i) in owners {
        table[i as usize].get_or_insert_with(|| o.clone());
    }
    let union_members = a
        .unions
        .iter()
        .enumerate()
        .map(|(i, u)| (i as u32, u.members.iter().map(|(_, m)| m.clone()).collect()))
        .collect();
    let closure_free = g
        .nodes
        .iter()
        .filter(|o| matches!(o, FieldOwner::Env(_)))
        .filter(|env| {
            let mut seen: HashSet<&FieldOwner> = HashSet::default();
            let mut queue = vec![*env];
            while let Some(n) = queue.pop() {
                for e in g.edges.get(n).into_iter().flatten() {
                    if matches!(e, FieldOwner::Closure) {
                        return false;
                    }
                    if seen.insert(e) {
                        queue.push(e);
                    }
                }
            }
            true
        })
        .cloned()
        .collect();
    Cyclic {
        id,
        candidate,
        closure_free,
        table,
        tagged,
        tuple_of: a.tuple_shape.clone(),
        union_members,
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

struct Graph<'a> {
    a: &'a Analysis,
    described: &'a [Ty],
    receivers: HashMap<u32, Vec<Ty>>,
    edges: HashMap<FieldOwner, Vec<FieldOwner>>,
    nodes: Vec<FieldOwner>,
    /// Whether the program has a lambda at all. A slot of function type in one
    /// that has none holds a closure the runtime made, which owns no
    /// environment and is nothing the walk can go through.
    has_closures: bool,
}

impl Graph<'_> {
    fn node(&mut self, o: FieldOwner, out: Vec<FieldOwner>) {
        if !self.edges.contains_key(&o) {
            self.nodes.push(o.clone());
        }
        self.edges.insert(o, out);
    }

    fn build(&mut self, envs: &[Vec<EnvSlot>], function_properties: bool) {
        self.has_closures = !envs.is_empty();
        let representatives = crate::mir::env_representatives(envs);
        // A captured environment is a layout like any other, and a slot
        // holding a cell reaches the cell, which reaches what it holds. One
        // node for each set of slots, which is what the emitter numbers.
        for (i, slots) in envs.iter().enumerate() {
            if representatives[i] != i as u32 { continue; }
            let tys: Vec<Ty> = slots
                .iter()
                .filter(|s| !s.cell)
                .map(|s| s.ty.clone())
                .collect();
            let mut out = self.reach_all(&tys);
            // A cell holding nothing the walk follows, a counter or a flag, is
            // no node: it stays the plain eight bytes it always was.
            for slot in slots.iter().filter(|s| s.cell) {
                let cell = FieldOwner::Cell(slot.ty.clone());
                if !self.edges.contains_key(&cell) {
                    let held = self.reach_all(std::slice::from_ref(&slot.ty));
                    if held.is_empty() {
                        continue;
                    }
                    self.node(cell.clone(), held);
                }
                if !out.contains(&cell) {
                    out.push(cell);
                }
            }
            self.node(FieldOwner::Env(i as u32), out);
        }
        // One node for every closure a program makes, because a slot of
        // function type says nothing about which lambda is in it, and an edge
        // to every environment there is for the same reason.
        //
        // The edge list is deliberately not pruned. A closure the walk can
        // follow must have an environment the walk can follow, or its release
        // would have to let go of one the trial decrement had already taken,
        // and which of the two it is could only be asked at run time. Keeping
        // every environment behind the one node is what makes that release
        // nothing at all.
        if self.has_closures {
            let mut all: Vec<_> = (0..envs.len() as u32).filter(|i| representatives[*i as usize] == *i).map(FieldOwner::Env).collect();
            if function_properties {
                all.extend(self.reach_all(&[Ty::Unknown]));
            }
            self.node(FieldOwner::Closure, all);
        }
        let classes: Vec<String> = self.a.class_order.clone();
        for c in &classes {
            let Some(info) = self.a.classes.get(c) else {
                continue;
            };
            let tys: Vec<Ty> = info.fields.iter().map(|f| f.ty.clone()).collect();
            let out = self.reach_all(&tys);
            self.node(FieldOwner::Class(c.clone()), out);
        }
        for i in 0..self.a.shapes.len() as u32 {
            let tys: Vec<Ty> = self.a.shapes[i as usize]
                .fields
                .iter()
                .map(|f| f.ty.clone())
                .collect();
            let out = self.reach_all(&tys);
            // A tuple is interned in the same table and released under its own
            // name, so it is its own node over the same fields.
            self.node(FieldOwner::Tuple(i), out.clone());
            // A layout that keeps what its type does not declare holds a
            // record of `unknown`s beside its fields, which reaches whatever
            // an `unknown` does.
            let mut held = tys;
            if crate::infer::shape_rest_slot(self.a, i).is_some() {
                held.push(crate::infer::rest_ty());
            }
            let out = if held.len() == self.a.shapes[i as usize].fields.len() { out } else { self.reach_all(&held) };
            self.node(FieldOwner::Shape(i), out);
        }
    }

    fn reach_all(&self, tys: &[Ty]) -> Vec<FieldOwner> {
        let mut out = Vec::new();
        let mut seen = HashSet::default();
        for t in tys {
            self.reach(t, &mut out, &mut seen, 0);
        }
        out
    }

    /// The layouts a value of this type may hold, directly or inside a
    /// container it owns.
    fn reach(&self, t: &Ty, out: &mut Vec<FieldOwner>, seen: &mut HashSet<Ty>, depth: u32) {
        // A type that holds itself, which a linked list is, would walk forever.
        // The layouts it names have already been added by the time it comes
        // back round.
        if depth > 24 || !seen.insert(t.clone()) {
            return;
        }
        let push = |o: FieldOwner, out: &mut Vec<FieldOwner>| {
            if !out.contains(&o) {
                out.push(o);
            }
        };
        match t.inner() {
            Ty::Unknown | Ty::Sum(_) => {
                if let Some(members) = self.a.tagged_members(t.inner()) {
                    for member in members {
                        self.reach(&member, out, seen, depth + 1);
                    }
                }
            }
            Ty::Described => {
                for member in self.described {
                    self.reach(member, out, seen, depth + 1);
                }
            }
            // The target reaches its registrations, as any target does, and
            // the block of whichever class under this one was constructed.
            // An event reaches nothing the walk can follow.
            Ty::Class(c) if let Some(native) = crate::infer::Infer::native_of(self.a, c) => {
                if native == Ty::EventTarget {
                    if self.has_closures {
                        push(FieldOwner::Closure, out);
                    }
                    for name in &self.a.class_order {
                        if crate::infer::Infer::derives_from(self.a, name, c) {
                            push(FieldOwner::Class(name.clone()), out);
                        }
                    }
                }
            }
            Ty::Class(c) => {
                // The field holds whichever class was constructed, so every
                // one that derives from this is reachable through it.
                for name in &self.a.class_order {
                    if crate::infer::Infer::derives_from(self.a, name, c) {
                        push(FieldOwner::Class(name.clone()), out);
                    }
                }
            }
            Ty::Iface(i) => {
                // A witness owns its actual receiver, not fields of its view.
                // The runtime follows this edge through the table's element ops.
                for receiver in self.receivers.get(i).into_iter().flatten() {
                    self.reach(receiver, out, seen, depth + 1);
                }
            }
            Ty::Shape(i) => {
                for twin in self.a.layout_twins.get(*i as usize).into_iter().flatten() {
                    push(FieldOwner::Shape(*twin), out);
                }
                push(FieldOwner::Shape(*i), out);
                // A structural slot can contain any recorded prefix-compatible
                // allocation, including another index with the same fields.
                for wider in self.a.widened.get(i).into_iter().flatten() {
                    push(FieldOwner::Shape(*wider), out);
                }
            }
            Ty::Tuple(items) => {
                if let Some(i) = self.a.tuple_shape.get(items.as_slice()) {
                    push(FieldOwner::Tuple(*i), out);
                }
                for x in items {
                    self.reach(x, out, seen, depth + 1);
                }
            }
            // An array owns its elements, and its payload is a run of pointers
            // the collector can walk.
            Ty::Array(e) | Ty::Dict(e) | Ty::Set(e) => self.reach(e, out, seen, depth + 1),
            Ty::Map(key, value) => {
                self.reach(key, out, seen, depth + 1);
                self.reach(value, out, seen, depth + 1);
            }
            // Which lambda a slot of function type holds is a question about
            // the whole program rather than about the type, so the edge goes
            // to the one closure node and its edges are every environment
            // worth walking.
            Ty::Fn(_)
            | Ty::EventTarget
            | Ty::ReadableStream(_)
            | Ty::StreamController(_)
            | Ty::WritableStream(_)
            | Ty::WritableController
            | Ty::StreamWrap
                if self.has_closures =>
            {
                push(FieldOwner::Closure, out)
            }
            Ty::Union(u) => {
                if let Some(info) = self.a.unions.get(*u as usize) {
                    for (_, owner) in &info.members {
                        push(owner.clone(), out);
                    }
                }
            }
            // Everything else the traversal cannot follow, so it is not an
            // edge. See the note at the top: leaving one out costs a cycle
            // through it, and putting one in without a traversal would cost
            // correctness.
            _ => {}
        }
    }

    /// A node reaches itself exactly when its strongly connected component
    /// contains several nodes or has a self-edge.
    fn self_reaching(&self) -> HashSet<FieldOwner> {
        let index: HashMap<&FieldOwner, usize> = self
            .nodes
            .iter()
            .enumerate()
            .map(|(i, node)| (node, i))
            .collect();
        let edges: Vec<Vec<usize>> = self
            .nodes
            .iter()
            .map(|node| {
                self.edges
                    .get(node)
                    .into_iter()
                    .flatten()
                    .filter_map(|child| index.get(child).copied())
                    .collect()
            })
            .collect();
        let cyclic = cyclic_nodes(&edges);
        self.nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| cyclic[*i])
            .map(|(_, node)| node.clone())
            .collect()
    }
}

/// Iterative Kosaraju traversal: linear time and storage in nodes and edges.
/// Explicit stacks also keep long type chains off the compiler's call stack.
pub(crate) fn cyclic_nodes(edges: &[Vec<usize>]) -> Vec<bool> {
    let n = edges.len();
    let mut reverse = vec![Vec::new(); n];
    for (node, children) in edges.iter().enumerate() {
        for &child in children {
            reverse[child].push(node);
        }
    }
    let mut seen = vec![false; n];
    let mut order = Vec::with_capacity(n);
    let mut frames = Vec::new();
    for root in 0..n {
        if seen[root] {
            continue;
        }
        seen[root] = true;
        frames.push((root, 0));
        while let Some(&(node, next)) = frames.last() {
            if let Some(&child) = edges[node].get(next) {
                frames.last_mut().expect("a pending traversal frame").1 += 1;
                if !seen[child] {
                    seen[child] = true;
                    frames.push((child, 0));
                }
            } else {
                frames.pop();
                order.push(node);
            }
        }
    }

    seen.fill(false);
    let mut cyclic = vec![false; n];
    let mut pending = Vec::new();
    let mut component = Vec::new();
    for root in order.into_iter().rev() {
        if seen[root] {
            continue;
        }
        seen[root] = true;
        pending.push(root);
        component.clear();
        while let Some(node) = pending.pop() {
            component.push(node);
            for &parent in &reverse[node] {
                if !seen[parent] {
                    seen[parent] = true;
                    pending.push(parent);
                }
            }
        }
        if component.len() > 1 || edges[root].contains(&root) {
            for &node in &component {
                cyclic[node] = true;
            }
        }
    }
    cyclic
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
