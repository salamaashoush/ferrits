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
//! traversal cannot follow is not an edge: a cycle running through a `Map`, a
//! promise or a closure is not collected, and leaving it out of the graph is
//! what stops the objects on either side of it being buffered for a collection
//! that could never free them. Nothing is unsafe about the omission. The
//! reference the untraceable value holds is never trial-decremented, so
//! everything behind it looks externally referenced and survives, which is the
//! direction a conservative collector has to err in.
//!
//! Two sets come out of it. A layout that reaches itself is a **candidate**:
//! its release buffers it, because a release that does not reach zero is the
//! only way a cycle can become garbage. A layout merely reachable from one of
//! those is **traced** but never buffered: the walk has to pass through it, and
//! it can never be the root of anything. Everything else is untouched, which is
//! nearly every layout in nearly every program.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use crate::infer::Analysis;
use crate::mir::{EnvSlot, FieldOwner, FrameSlot};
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
    /// One entry per identifier, in identifier order, holding the layout that
    /// identifier names. `None` where the number is a shape index nothing
    /// traced uses, the table being indexed by the same number a discriminated
    /// union already writes into its `kind` word.
    pub table: Vec<Option<FieldOwner>>,
    /// What `Analysis` holds about tuples and unions, carried here so that
    /// asking where a field keeps its count needs nothing else.
    tuple_of: HashMap<Vec<Ty>, u32>,
    union_members: HashMap<u32, Vec<u32>>,
}

impl Cyclic {
    pub fn of(&self, owner: &FieldOwner) -> Option<u32> {
        self.id.get(owner).copied()
    }

    pub fn is_candidate(&self, owner: &FieldOwner) -> bool {
        self.candidate.contains(owner)
    }

    pub fn is_empty(&self) -> bool {
        self.id.is_empty()
    }

    /// Where a field of this type keeps its count, for the collector, or
    /// `None` where the walk cannot follow one.
    ///
    /// The same question `Graph::reach` answers as an edge, asked the way the
    /// emitted traversal needs it. The two have to agree: a field the graph
    /// counted as an edge and the trace does not follow is a reference the
    /// trial decrement expected to take back and did not.
    pub fn traced_child(&self, ty: &Ty) -> Option<u32> {
        match ty.inner() {
            Ty::Class(c) => {
                self.id.contains_key(&FieldOwner::Class(c.clone())).then_some(CHILD_OBJECT)
            }
            Ty::Shape(i) | Ty::Iface(i) => {
                self.id.contains_key(&FieldOwner::Shape(*i)).then_some(CHILD_OBJECT)
            }
            Ty::Tuple(_) | Ty::Union(_) => {
                // Both are a layout behind a pointer, and which one is decided
                // at run time. Traced when every layout they may be is.
                self.tagged_all_traced(ty).then_some(CHILD_OBJECT)
            }
            Ty::Array(e) => self.traced_child(e).map(|_| CHILD_HEAD),
            _ => None,
        }
    }

    fn tagged_all_traced(&self, ty: &Ty) -> bool {
        match ty.inner() {
            Ty::Tuple(items) => self
                .tuple_of
                .get(items)
                .is_some_and(|i| self.id.contains_key(&FieldOwner::Tuple(*i))),
            Ty::Union(u) => self
                .union_members
                .get(u)
                .is_some_and(|ms| {
                    !ms.is_empty()
                        && ms.iter().all(|m| self.id.contains_key(&FieldOwner::Shape(*m)))
                }),
            _ => false,
        }
    }
}

/// Mirrors `TS_CHILD_OBJECT` and `TS_CHILD_HEAD` in `runtime/rt.h`: whether a
/// value's count is the eight bytes in front of it or its first field.
pub const CHILD_OBJECT: u32 = 1;
pub const CHILD_HEAD: u32 = 2;

/// The layout graph, then the layouts that reach themselves in it, then
/// everything the walk has to pass through to get from one to the next.
pub fn analyse(a: &Analysis, envs: &[Vec<EnvSlot>], frames: &[Vec<FrameSlot>]) -> Cyclic {
    let _ = (envs, frames);
    let mut g = Graph { a, edges: HashMap::default(), nodes: Vec::new() };
    g.build();
    let candidate = g.self_reaching();
    if candidate.is_empty() {
        return Cyclic::default();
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
    let mut next = a.shapes.len() as u32;
    let mut rest: Vec<FieldOwner> = Vec::new();
    for o in &traced {
        match o {
            FieldOwner::Shape(i) | FieldOwner::Tuple(i) => {
                id.insert(o.clone(), *i);
            }
            _ => rest.push(o.clone()),
        }
    }
    // Sorted, so the numbers do not depend on hash iteration and
    // `reproducible.sh` keeps holding.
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
        .map(|(i, u)| (i as u32, u.members.iter().map(|(_, m)| *m).collect()))
        .collect();
    Cyclic { id, candidate, table, tuple_of: a.tuple_shape.clone(), union_members }
}

/// A total order over layouts, so the identifiers are the same on every run.
fn owner_key(o: &FieldOwner) -> (u8, u32, String) {
    match o {
        FieldOwner::Class(c) => (0, 0, c.clone()),
        FieldOwner::Shape(i) => (1, *i, String::new()),
        FieldOwner::Tuple(i) => (2, *i, String::new()),
        FieldOwner::Env(i) => (3, *i, String::new()),
        FieldOwner::Frame(i) => (4, *i, String::new()),
        FieldOwner::Union(i) => (5, *i, String::new()),
        FieldOwner::Sum(i) => (6, *i, String::new()),
        FieldOwner::Unknown => (7, 0, String::new()),
    }
}

struct Graph<'a> {
    a: &'a Analysis,
    edges: HashMap<FieldOwner, Vec<FieldOwner>>,
    nodes: Vec<FieldOwner>,
}

impl Graph<'_> {
    fn node(&mut self, o: FieldOwner, out: Vec<FieldOwner>) {
        if !self.edges.contains_key(&o) {
            self.nodes.push(o.clone());
        }
        self.edges.insert(o, out);
    }

    fn build(&mut self) {
        let classes: Vec<String> = self.a.class_order.clone();
        for c in &classes {
            let Some(info) = self.a.classes.get(c) else { continue };
            let tys: Vec<Ty> = info.fields.iter().map(|f| f.ty.clone()).collect();
            let out = self.reach_all(&tys);
            self.node(FieldOwner::Class(c.clone()), out);
        }
        for i in 0..self.a.shapes.len() as u32 {
            let tys: Vec<Ty> =
                self.a.shapes[i as usize].fields.iter().map(|f| f.ty.clone()).collect();
            let out = self.reach_all(&tys);
            // A tuple is interned in the same table and released under its own
            // name, so it is its own node over the same fields.
            self.node(FieldOwner::Shape(i), out.clone());
            self.node(FieldOwner::Tuple(i), out);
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
    fn reach(
        &self,
        t: &Ty,
        out: &mut Vec<FieldOwner>,
        seen: &mut HashSet<Ty>,
        depth: u32,
    ) {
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
            Ty::Class(c) => {
                // The field holds whichever class was constructed, so every
                // one that derives from this is reachable through it.
                for name in &self.a.class_order {
                    if crate::infer::Infer::derives_from(self.a, name, c) {
                        push(FieldOwner::Class(name.clone()), out);
                    }
                }
            }
            Ty::Shape(i) | Ty::Iface(i) => push(FieldOwner::Shape(*i), out),
            Ty::Tuple(items) => {
                if let Some(i) = self.a.tuple_shape.get(items) {
                    push(FieldOwner::Tuple(*i), out);
                }
                for x in items {
                    self.reach(x, out, seen, depth + 1);
                }
            }
            // An array owns its elements, and its payload is a run of pointers
            // the collector can walk.
            Ty::Array(e) => self.reach(e, out, seen, depth + 1),
            Ty::Union(u) => {
                if let Some(info) = self.a.unions.get(*u as usize) {
                    for (_, sh) in &info.members {
                        push(FieldOwner::Shape(*sh), out);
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

    /// The nodes that can reach themselves.
    ///
    /// Tarjan would answer the same thing; this is a reachability closure
    /// because the graph is small, the answer is wanted per node rather than
    /// per component, and a self-loop has to count as much as a cycle of two.
    fn self_reaching(&self) -> HashSet<FieldOwner> {
        let idx: HashMap<&FieldOwner, usize> =
            self.nodes.iter().enumerate().map(|(i, n)| (n, i)).collect();
        let n = self.nodes.len();
        // Row `i` is the set of nodes `i` reaches. Bit sets, because a program
        // with a few thousand layouts would otherwise be a few million hash
        // lookups per round.
        let words = n.div_ceil(64);
        let mut reach = vec![0u64; n * words];
        for (i, node) in self.nodes.iter().enumerate() {
            for e in self.edges.get(node).into_iter().flatten() {
                if let Some(j) = idx.get(e) {
                    reach[i * words + j / 64] |= 1u64 << (j % 64);
                }
            }
        }
        // Transitive closure. Monotone and bounded by the node count, so the
        // rounds terminate.
        loop {
            let mut changed = false;
            for i in 0..n {
                for j in 0..n {
                    if reach[i * words + j / 64] & (1u64 << (j % 64)) == 0 {
                        continue;
                    }
                    for w in 0..words {
                        let add = reach[j * words + w];
                        let before = reach[i * words + w];
                        if before | add != before {
                            reach[i * words + w] = before | add;
                            changed = true;
                        }
                    }
                }
            }
            if !changed {
                break;
            }
        }
        self.nodes
            .iter()
            .enumerate()
            .filter(|(i, _)| reach[i * words + i / 64] & (1u64 << (i % 64)) != 0)
            .map(|(_, node)| node.clone())
            .collect()
    }
}
